//! Selection belongs to the member and the site, independently of short-lived sessions.
//! Only the account identity governs imports. A bank-provided holder is a display hint.
//! The encrypted catalogue never stores credentials or balances.

use std::collections::{HashMap, HashSet};

use axum::Json as AxumJson;
use axum::extract::State;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    ACCOUNTS_TIMEOUT, BANK, EXTERNAL_ID_PREFIX, Fetched, SYNC_RATE_LIMITED, SidecarSession,
    SidecarSyncStatus, Site, client, consume, session,
};
use crate::AppState;
use crate::auth::Auth;
use crate::db::{self, AsDbHandle, DbHandle};
use crate::error::{AppError, AppResult};
use crate::http::client_ip::ClientIp;
use crate::http::json::{Errors, Json, Validate};
use crate::http::rate_limit::policies;
use crate::ledger::accounts;
use crate::ledger::model::{Account, AccountType};
use crate::ledger::providers::{CIC_LOAN_PREFIX, is_cic_loan};
use crate::native_sidecars::cic::{LoanScope, LoanSituation, LoanTerms, multiple_holders};
use crate::native_sidecars::is_native_url;
use serde_json::Map;

#[derive(Serialize, Deserialize)]
struct Choice {
    id: String,
    external_id: String,
    name: String,
    holder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    situation: Option<LoanSituation>,
    // Optional local grouping, never an assertion of legal ownership or sync consent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    payment_account_id: Option<String>,
    kind: AccountType,
    selected: bool,
    // Preserve a separate decision to hide this account on the visibility tab.
    hidden_before_pause: bool,
}

impl Choice {
    fn can_link(&self) -> bool {
        self.kind == AccountType::Loan && self.holder.is_none()
    }
    fn can_pay(&self) -> bool {
        self.kind == AccountType::Checking && self.holder.is_some()
    }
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
        let mut catalog = Self::stored(state, conn, member_id, site).await?;
        catalog.populate(conn, member_id, imported).await?;
        Ok(catalog)
    }

    async fn stored(
        state: &AppState,
        conn: &mut DbHandle<'_>,
        member_id: i64,
        site: Site,
    ) -> AppResult<Self> {
        let encrypted: Option<String> = db::query_scalar(
            "SELECT encrypted_selection FROM cic_account_selection WHERE member_id = $1 AND bank = $2",
        )
        .bind(member_id)
        .bind(site.code().unwrap_or("CIC"))
        .fetch_optional(&mut *conn)
        .await?;
        // Never fail open to importing every account on an unreadable preference.
        match encrypted {
            Some(data) => serde_json::from_str(&state.crypto.decrypt(&data)?)
                .map_err(|_| AppError::internal("Unreadable CIC account selection")),
            None => Ok(Self::default()),
        }
    }

    async fn populate(
        &mut self,
        conn: &mut DbHandle<'_>,
        member_id: i64,
        imported: &[Account],
    ) -> AppResult<()> {
        self.deleted =
            accounts::soft_deleted_external_ids(&mut *conn, member_id, EXTERNAL_ID_PREFIX)
                .await?
                .into_iter()
                .map(|(id, _)| id)
                .collect();
        self.accounts
            .retain(|a| !self.deleted.contains(&a.external_id));
        // Offer accounts imported before this feature even while the bank is offline.
        for account in imported.iter().filter(|a| !a.is_manual) {
            let Some(id) = account
                .external_account_id
                .as_ref()
                .filter(|id| id.starts_with(EXTERNAL_ID_PREFIX))
            else {
                continue;
            };
            if !self.accounts.iter().any(|a| a.external_id == *id) {
                self.accounts.push(Choice {
                    id: account.id.to_string(),
                    external_id: id.clone(),
                    name: account.name.clone(),
                    holder: None,
                    situation: None,
                    payment_account_id: None,
                    kind: account.account_type,
                    selected: true,
                    hidden_before_pause: false,
                });
            }
        }
        self.prune_links();
        Ok(())
    }

    pub(super) async fn loan_scope(
        state: &AppState,
        member_id: i64,
        site: Site,
    ) -> AppResult<LoanScope> {
        let mut conn = state.db.pool_handle();
        let imported =
            accounts::find_all_by_member_and_provider(&mut conn, member_id, site.provider())
                .await?;
        let catalog = Self::load(state, &mut conn, member_id, site, &imported).await?;
        let selected = catalog
            .accounts
            .into_iter()
            .filter(|a| a.selected && a.kind == AccountType::Loan)
            .map(|a| a.external_id)
            .collect();
        Ok(LoanScope {
            selected,
            automatic_except: (!catalog.restricted).then(|| {
                catalog
                    .deleted
                    .into_iter()
                    .filter(|id| id.starts_with(CIC_LOAN_PREFIX))
                    .collect()
            }),
        })
    }

    fn prune_links(&mut self) {
        let candidates: HashSet<_> = self
            .accounts
            .iter()
            .filter(|a| a.can_pay())
            .map(|a| a.id.clone())
            .collect();
        for row in &mut self.accounts {
            if !row.can_link()
                || row
                    .payment_account_id
                    .as_ref()
                    .is_some_and(|id| !candidates.contains(id))
            {
                row.payment_account_id = None;
            }
        }
    }

    fn link_payments(&mut self, changes: HashMap<String, Option<String>>) -> AppResult<()> {
        for (loan, payment) in changes {
            if payment
                .as_ref()
                .is_some_and(|id| !self.accounts.iter().any(|a| &a.id == id && a.can_pay()))
            {
                return Err(invalid_link());
            }
            self.accounts
                .iter_mut()
                .find(|a| a.id == loan && a.can_link())
                .ok_or_else(invalid_link)?
                .payment_account_id = payment;
        }
        Ok(())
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
        let delegated = multiple_holders(fetched.accounts.iter().map(|a| a.holder.as_deref()));
        // Never guess whose accounts are personal on a delegated login. Previously
        // imported accounts retain their selection until the member changes it.
        if !self.restricted && delegated {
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
                // A paused account can still be the payer of a selected loan.
                // Keep its identity current without writing to the ledger.
                row.holder.clone_from(&data.holder);
                row.name.clone_from(&data.name);
                row.kind = data.account_type;
                if row.selected {
                    row.situation.clone_from(&data.loan_situation);
                }
                continue;
            }
            self.needs_review |= self.restricted;
            self.accounts.push(Choice {
                id: Uuid::new_v4().to_string(),
                external_id: data.external_id.clone(),
                name: data.name.clone(),
                holder: data.holder.clone(),
                situation: data.loan_situation.clone().filter(|_| !self.restricted),
                payment_account_id: None,
                kind: data.account_type,
                selected: !self.restricted,
                hidden_before_pause: false,
            });
        }
        self.prune_links();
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
    payment_account_id: Option<String>,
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
    can_find_payment_account: bool,
    accounts: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Replace {
    revision: String,
    selected_ids: Vec<String>,
    #[serde(default)]
    payment_accounts: HashMap<String, Option<String>>,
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
    session: SidecarSession,
    can_read_details: bool,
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
            can_read_details: current.active
                && !matches!(
                    current.sync_status,
                    SidecarSyncStatus::Queued | SidecarSyncStatus::Running
                )
                && is_native_url(state.connectors.base_url(BANK.service_name())),
            session: current,
            site,
            imported,
            catalog,
        })
    }

    fn revision(&self) -> String {
        format!("{}-{}", self.session.id, self.catalog.revision)
    }

    fn check_revision(&self, revision: &str) -> AppResult<()> {
        if self.revision() != revision {
            return Err(AppError::status(
                StatusCode::CONFLICT,
                "The account list has changed",
            ));
        }
        Ok(())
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
                    payment_account_id: row.payment_account_id,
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
            can_find_payment_account: self.can_read_details,
            accounts,
        }
    }
}

/// A local read only, including while disconnected. Never expose a second
/// member's catalogue, a paused loan, or a stale next payment on a closed loan.
pub(crate) async fn loan_situation(
    state: &AppState,
    conn: &mut DbHandle<'_>,
    account: &Account,
    member: i64,
    share: rust_decimal::Decimal,
    has_debt: bool,
) -> AppResult<Option<LoanSituation>> {
    if member != account.member_id || !is_cic_loan(account) || account.currency != "EUR" {
        return Ok(None);
    }
    let site = if account.provider.as_deref() == Some(Site::Cic.provider()) {
        Site::Cic
    } else {
        Site::CreditMutuel
    };
    let catalog = Catalog::stored(state, conn, member, site).await?;
    let Some(mut data) = catalog
        .accounts
        .into_iter()
        .find(|a| {
            a.selected
                && a.kind == AccountType::Loan
                && Some(&a.external_id) == account.external_account_id.as_ref()
        })
        .and_then(|a| a.situation)
    else {
        return Ok(None);
    };
    // Persisted debt takes precedence. Partial terms without initial capital
    // are still useful and must never manufacture a principal in the ledger.
    if has_debt {
        data.terms = LoanTerms::default();
    }
    if account.current_balance.is_zero() {
        data.next_payment_date = None;
        data.next_payment_amount = None;
        data.remaining_installments = None;
    }
    // The next debit is a summary figure. Like the debt form, partial
    // contract terms describe the full loan before any ownership split.
    data.next_payment_amount = data
        .next_payment_amount
        .map(|v| crate::ledger::access::weigh(v, share));
    Ok(data.non_empty())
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
    current.check_revision(&req.revision)?;
    current.catalog.link_payments(req.payment_accounts)?;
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Lookup {
    revision: String,
    loan_id: String,
}

impl Validate for Lookup {
    fn validate(&self, errors: &mut Errors) {
        errors.not_blank("revision", Some(&self.revision)).size(
            "revision",
            Some(&self.revision),
            1,
            100,
        );
        errors
            .not_blank("loanId", Some(&self.loan_id))
            .size("loanId", Some(&self.loan_id), 1, 100);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeMatch {
    payment_account: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Suggestion {
    payment_account_id: Option<String>,
}

/// Explicit, read-only suggestion. No reauthentication, queue or changes to the ledger.
pub(super) async fn lookup(
    State(state): State<AppState>,
    auth: Auth,
    ip: ClientIp,
    Json(req): Json<Lookup>,
) -> AppResult<AxumJson<Suggestion>> {
    let current = Current::read(&state, &mut state.db.pool_handle(), auth.member_id, false).await?;
    current.check_revision(&req.revision)?;
    let loan = current
        .catalog
        .accounts
        .iter()
        .find(|a| a.id == req.loan_id && a.can_link())
        .and_then(|a| a.external_id.strip_prefix(CIC_LOAN_PREFIX))
        .ok_or_else(invalid_link)?;
    let (latest, response) = current
        .read_detail::<NativeMatch>(&state, &ip, loan, "/accounts/loan-payment")
        .await?;
    let payment_account_id = response.payment_account.and_then(|number| {
        let external_id = format!("{EXTERNAL_ID_PREFIX}{number}");
        latest
            .catalog
            .accounts
            .into_iter()
            .find(|a| a.can_pay() && a.external_id == external_id)
            .map(|a| a.id)
    });
    Ok(AxumJson(Suggestion { payment_account_id }))
}

fn invalid_link() -> AppError {
    AppError::BadRequest("Invalid loan payment account".into())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct TermsRequest {
    account_id: i64,
}

impl Validate for TermsRequest {
    fn validate(&self, errors: &mut Errors) {
        errors.min("accountId", Some(self.account_id), 1);
    }
}

/// Preview only. Confirmation uses the ordinary member-scoped PUT on the debt.
pub(super) async fn terms(
    State(state): State<AppState>,
    auth: Auth,
    ip: ClientIp,
    Json(req): Json<TermsRequest>,
) -> AppResult<AxumJson<LoanTerms>> {
    let current = Current::read(&state, &mut state.db.pool_handle(), auth.member_id, false).await?;
    let number = current.selected_loan(req.account_id)?;
    let (latest, terms) = current
        .read_detail(&state, &ip, number, "/accounts/loan-terms")
        .await?;
    if latest.selected_loan(req.account_id)? != number {
        return Err(AppError::status(
            StatusCode::CONFLICT,
            "The account list has changed",
        ));
    }
    Ok(AxumJson(terms))
}

impl Current {
    fn selected_loan(&self, id: i64) -> AppResult<&str> {
        self.imported
            .iter()
            .find(|a| a.id == id && is_cic_loan(a) && a.currency == "EUR")
            .and_then(|a| a.external_account_id.as_deref())
            .filter(|external| self.catalog.includes(external))
            .and_then(|external| external.strip_prefix(CIC_LOAN_PREFIX))
            .ok_or_else(|| AppError::NotFound("Loan not found".into()))
    }

    async fn read_detail<T: serde::de::DeserializeOwned>(
        &self,
        state: &AppState,
        ip: &ClientIp,
        loan: &str,
        path: &'static str,
    ) -> AppResult<(Self, T)> {
        if !self.can_read_details {
            return Err(AppError::BadRequest("Loan lookup unavailable".into()));
        }
        consume(state, &policies::SYNC, ip, SYNC_RATE_LIMITED)?;
        let mut body = Map::new();
        body.insert(
            "sessionState".into(),
            state.crypto.decrypt(&self.session.session_state)?.into(),
        );
        body.insert("loanId".into(), loan.into());
        self.site.tag(&mut body);
        let response = client(state)
            .post(
                path,
                &body,
                ACCOUNTS_TIMEOUT,
                "Could not read the loan details",
                None,
            )
            .await?;
        // Never return a result for a replaced session or a changed account selection.
        let latest = Self::read(
            state,
            &mut state.db.pool_handle(),
            self.session.member_id,
            false,
        )
        .await?;
        latest.check_revision(&self.revision())?;
        if !latest.can_read_details
            || latest.site != self.site
            || latest.session.session_state != self.session.session_state
        {
            return Err(AppError::status(
                StatusCode::CONFLICT,
                "The connection has changed",
            ));
        }
        Ok((latest, response))
    }
}
