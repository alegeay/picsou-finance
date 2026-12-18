//! Selection belongs to the member and the site, independently of short-lived sessions.
//! Only the account identity governs imports. A bank-provided holder is a display hint.
//! The encrypted catalogue never stores credentials or balances.

use std::collections::HashSet;

use axum::Json as AxumJson;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{BANK, EXTERNAL_ID_PREFIX, Fetched, Site, session};
use crate::AppState;
use crate::auth::Auth;
use crate::db::{self, AsDbHandle, DbHandle};
use crate::error::{AppError, AppResult};
use crate::http::json::{Errors, Json, Validate};
use crate::ledger::accounts;
use crate::ledger::model::{Account, AccountType};

#[derive(Serialize, Deserialize)]
struct Choice {
    id: String,
    external_id: String,
    name: String,
    holder: Option<String>,
    kind: AccountType,
    selected: bool,
    // Preserve a separate decision to hide this account on the visibility tab.
    hidden_before_pause: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Catalog {
    revision: String,
    restricted: bool,
    needs_review: bool,
    loans_incomplete: bool,
    accounts: Vec<Choice>,
    #[serde(skip)]
    deleted: HashSet<String>,
}

impl Catalog {
    pub(super) async fn load(
        state: &AppState,
        conn: &mut DbHandle<'_>,
        member_id: i64,
        site: Site,
        imported: &[Account],
    ) -> AppResult<Self> {
        let encrypted: Option<String> = db::query_scalar(
            "SELECT encrypted_selection FROM cic_account_selection WHERE member_id = $1 AND bank = $2",
        )
        .bind(member_id)
        .bind(site.code().unwrap_or("CIC"))
        .fetch_optional(&mut *conn)
        .await?;
        // Never fail open to importing every account on an unreadable preference.
        let mut catalog: Self = match encrypted {
            Some(data) => serde_json::from_str(&state.crypto.decrypt(&data)?)
                .map_err(|_| AppError::internal("Unreadable CIC account selection"))?,
            None => Self::default(),
        };
        catalog.deleted =
            accounts::soft_deleted_external_ids(&mut *conn, member_id, EXTERNAL_ID_PREFIX)
                .await?
                .into_iter()
                .map(|(id, _)| id)
                .collect();
        catalog
            .accounts
            .retain(|a| !catalog.deleted.contains(&a.external_id));
        // Offer accounts imported before this feature even while the bank is offline.
        for account in imported.iter().filter(|a| !a.is_manual) {
            let Some(id) = account
                .external_account_id
                .as_ref()
                .filter(|id| id.starts_with(EXTERNAL_ID_PREFIX))
            else {
                continue;
            };
            if !catalog.accounts.iter().any(|a| a.external_id == *id) {
                catalog.accounts.push(Choice {
                    id: account.id.to_string(),
                    external_id: id.clone(),
                    name: account.name.clone(),
                    holder: None,
                    kind: account.account_type,
                    selected: true,
                    hidden_before_pause: false,
                });
            }
        }
        Ok(catalog)
    }

    pub(super) fn discover(&mut self, fetched: &Fetched, imported: &[Account]) {
        // Forget proposals that are no longer available. A missing table is
        // inconclusive, and imported accounts must still be recoverable.
        self.accounts.retain(|row| {
            !fetched.read_category(row.kind)
                || imported
                    .iter()
                    .any(|a| a.external_account_id.as_ref() == Some(&row.external_id))
                || fetched
                    .accounts
                    .iter()
                    .any(|a| a.external_id == row.external_id)
        });
        self.loans_incomplete = fetched.loans_incomplete;
        let holders: HashSet<_> = fetched
            .accounts
            .iter()
            .map(|a| a.holder.as_deref().map(str::to_uppercase))
            .collect();
        // Never guess whose accounts are personal on a delegated login. Previously
        // imported accounts retain their selection until the member changes it.
        if !self.restricted && holders.len() > 1 {
            self.restricted = true;
            self.needs_review = true;
        }
        for data in &fetched.accounts {
            if self.deleted.contains(&data.external_id) {
                continue;
            }
            if let Some(row) = self
                .accounts
                .iter_mut()
                .find(|a| a.external_id == data.external_id)
            {
                if row.selected || row.holder.is_none() {
                    row.holder.clone_from(&data.holder);
                    row.name.clone_from(&data.name);
                    row.kind = data.account_type;
                }
                continue;
            }
            self.needs_review |= self.restricted;
            self.accounts.push(Choice {
                id: Uuid::new_v4().to_string(),
                external_id: data.external_id.clone(),
                name: data.name.clone(),
                holder: data.holder.clone(),
                kind: data.account_type,
                selected: !self.restricted,
                hidden_before_pause: false,
            });
        }
    }

    pub(super) fn includes(&self, external_id: &str) -> bool {
        self.accounts
            .iter()
            .any(|a| a.external_id == external_id && a.selected)
    }

    pub(super) async fn save(
        &mut self,
        state: &AppState,
        conn: &mut DbHandle<'_>,
        member_id: i64,
        site: Site,
    ) -> AppResult<()> {
        self.revision = Uuid::new_v4().to_string();
        let data = serde_json::to_string(self).map_err(AppError::internal)?;
        db::query(
            "INSERT INTO cic_account_selection (member_id, bank, encrypted_selection, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, $4) ON CONFLICT (member_id, bank) DO UPDATE SET \
             encrypted_selection = excluded.encrypted_selection, updated_at = excluded.updated_at",
        )
        .bind(member_id)
        .bind(site.code().unwrap_or("CIC"))
        .bind(state.crypto.encrypt(&data)?)
        .bind(state.clock.now())
        .execute(&mut *conn)
        .await?;
        Ok(())
    }
}

#[serde_with::skip_serializing_none]
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: String,
    name: String,
    holder: Option<String>,
    last_digits: Option<String>,
    #[serde(rename = "type")]
    kind: AccountType,
    selected: bool,
    imported: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Selection {
    bank: &'static str,
    revision: String,
    needs_review: bool,
    restricted: bool,
    loans_incomplete: bool,
    accounts: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Replace {
    revision: String,
    selected_ids: Vec<String>,
}

impl Validate for Replace {
    fn validate(&self, errors: &mut Errors) {
        errors.not_blank("revision", Some(&self.revision)).size(
            "revision",
            Some(&self.revision),
            1,
            100,
        );
    }
}

struct Current {
    session_id: i64,
    site: Site,
    imported: Vec<Account>,
    catalog: Catalog,
}

impl Current {
    async fn read(
        state: &AppState,
        conn: &mut DbHandle<'_>,
        member: i64,
        lock: bool,
    ) -> AppResult<Self> {
        let current = if lock {
            session::find_for_update(&mut *conn, BANK, member).await?
        } else {
            session::find(&mut *conn, BANK, member).await?
        }
        .ok_or_else(|| AppError::NotFound("CIC connection not found".into()))?;
        let site = Site::of_session(state, &current)
            .ok_or_else(|| AppError::BadRequest("Unknown bank".into()))?;
        let imported =
            accounts::find_all_by_member_and_provider(&mut *conn, member, site.provider()).await?;
        let catalog = Catalog::load(state, conn, member, site, &imported).await?;
        Ok(Self {
            session_id: current.id,
            site,
            imported,
            catalog,
        })
    }

    fn revision(&self) -> String {
        format!("{}-{}", self.session_id, self.catalog.revision)
    }

    fn response(self) -> Selection {
        let revision = self.revision();
        let accounts = self
            .catalog
            .accounts
            .into_iter()
            .map(|row| {
                let digits: String = row
                    .external_id
                    .chars()
                    .filter(char::is_ascii_digit)
                    .collect();
                let last_digits = (digits.len() > 4).then(|| digits[digits.len() - 4..].to_owned());
                let name = if digits.len() > 4
                    && row
                        .name
                        .chars()
                        .filter(char::is_ascii_digit)
                        .collect::<String>()
                        .contains(&digits)
                {
                    self.site.provider().to_owned()
                } else {
                    row.name
                };
                Item {
                    id: row.id,
                    name,
                    holder: row.holder,
                    last_digits,
                    kind: row.kind,
                    selected: row.selected,
                    imported: self
                        .imported
                        .iter()
                        .any(|a| a.external_account_id.as_ref() == Some(&row.external_id)),
                }
            })
            .collect();
        Selection {
            revision,
            bank: self.site.code().unwrap_or("CIC"),
            needs_review: self.catalog.needs_review,
            restricted: self.catalog.restricted,
            loans_incomplete: self.catalog.loans_incomplete,
            accounts,
        }
    }
}

pub(super) async fn get(
    State(state): State<AppState>,
    auth: Auth,
) -> AppResult<AxumJson<Selection>> {
    let current = Current::read(&state, &mut state.db.pool_handle(), auth.member_id, false).await?;
    Ok(AxumJson(current.response()))
}

pub(super) async fn replace(
    State(state): State<AppState>,
    auth: Auth,
    Json(req): Json<Replace>,
) -> AppResult<AxumJson<Selection>> {
    let mut tx = state.db.begin().await?;
    let mut current = Current::read(&state, &mut tx.as_handle(), auth.member_id, true).await?;
    if current.revision() != req.revision {
        return Err(AppError::status(
            StatusCode::CONFLICT,
            "The account list has changed",
        ));
    }
    let ids: HashSet<_> = req.selected_ids.iter().collect();
    if ids.len() != req.selected_ids.len()
        || current
            .catalog
            .accounts
            .iter()
            .filter(|a| ids.contains(&a.id))
            .count()
            != ids.len()
    {
        return Err(AppError::BadRequest("Invalid account selection".into()));
    }
    for row in &mut current.catalog.accounts {
        let selected = ids.contains(&row.id);
        if selected == row.selected {
            continue;
        }
        row.selected = selected;
        if let Some(a) = current
            .imported
            .iter()
            .find(|a| !a.is_manual && a.external_account_id.as_ref() == Some(&row.external_id))
        {
            if !selected {
                row.hidden_before_pause = a.hidden;
            }
            db::query("UPDATE account SET hidden = $1, updated_at = $2 WHERE id = $3 AND member_id = $4 AND deleted_at IS NULL")
                .bind(!selected || row.hidden_before_pause).bind(state.clock.now()).bind(a.id).bind(auth.member_id)
                .execute(&mut tx).await?;
        }
    }
    current.catalog.restricted = true;
    current.catalog.needs_review = false;
    current
        .catalog
        .save(&state, &mut tx.as_handle(), auth.member_id, current.site)
        .await?;
    tx.commit().await?;
    Ok(AxumJson(current.response()))
}
