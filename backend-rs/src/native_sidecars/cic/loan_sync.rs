//! Optional consultations in the same session and from the very same overview.
//! Neither HTML, consultation links nor debit references leave the native reader.

use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::{Instant, timeout_at};
use url::Url;

use super::{AccountPayload, EuroInfoClient, ParsedAccount, principal, repayment, terms};
use crate::ledger::providers::CIC_LOAN_PREFIX;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LoanScope {
    pub selected: HashSet<String>,
    // Only on a connection without an explicit allowlist. Includes deletions.
    pub automatic_except: Option<HashSet<String>>,
}

pub(crate) fn multiple_holders<'a>(holders: impl Iterator<Item = Option<&'a str>>) -> bool {
    let mut keys = holders.map(|s| s.map(str::to_uppercase));
    let Some(first) = keys.next() else {
        return false;
    };
    keys.any(|v| v != first)
}

#[derive(Default)]
pub(super) struct Links {
    by_id: HashMap<String, Url>,
    seen: HashSet<String>,
    repeated: HashSet<String>,
    uncertain: HashSet<String>,
    ambiguous: bool,
}

fn target(url: &Url) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k.eq_ignore_ascii_case("webid") || k.eq_ignore_ascii_case("rib"))
        .map(|(_, v)| v.into_owned())
}

// A direct, read-only policy page reached from the selected loan. Never
// follow redirects or actions, including a form that selects a policy.
static POLICY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^/(?:[a-z0-9_-]+/)?fr/assurances/consultation/ASSEMPR\.aspx$")
        .expect("static regex")
});

fn insurance_url(euro: &EuroInfoClient, loan: &Url, href: &str) -> Option<Url> {
    let url = euro.same_origin(loan, href).ok()?;
    if !POLICY.is_match(url.path()) || url.fragment().is_some() {
        return None;
    }
    if url.query().is_some() {
        let mut query = url.query_pairs();
        let (key, value) = query.next()?;
        if !key.eq_ignore_ascii_case("webid") || value.trim().is_empty() || query.next().is_some() {
            return None;
        }
    }
    Some(url)
}

impl Links {
    pub(super) fn observe(
        &mut self,
        euro: &EuroInfoClient,
        loan: Option<&ParsedAccount>,
        row: &str,
    ) {
        let Some(loan) = loan else {
            if let Some(id) = principal::number(row).filter(|n| matches!(n.len(), 16 | 17)) {
                self.uncertain.insert(id);
            } else {
                self.ambiguous = true;
            }
            return;
        };
        let Some(url) =
            repayment::title_link(row).and_then(|href| repayment::consultation_url(euro, &href))
        else {
            return;
        };
        let Some(key) = target(&url) else { return };
        if !self.seen.insert(key.clone()) {
            self.repeated.insert(key);
        }
        self.by_id.insert(loan.id.clone(), url);
    }

    pub(super) async fn enrich(
        self,
        scope: LoanScope,
        accounts: &mut [AccountPayload],
        euro: &EuroInfoClient,
        client: &reqwest::Client,
        started: Instant,
    ) {
        if self.ambiguous || self.by_id.is_empty() {
            return;
        }
        let delegated = multiple_holders(accounts.iter().map(|a| a.holder.as_deref()));
        // Leave headroom under the listing timeout. Optional reads cannot
        // discard balances, retry a login or delay the next loan indefinitely.
        let deadline =
            (started + Duration::from_secs(50)).min(Instant::now() + Duration::from_secs(20));
        for account in accounts {
            if Instant::now() >= deadline {
                break;
            }
            let Some(id) = account.external_id.strip_prefix(CIC_LOAN_PREFIX) else {
                continue;
            };
            let automatic = !delegated
                && scope
                    .automatic_except
                    .as_ref()
                    .is_some_and(|excluded| !excluded.contains(&account.external_id));
            if (!automatic && !scope.selected.contains(&account.external_id))
                || self.uncertain.contains(id)
            {
                continue;
            }
            let Some(url) = self.by_id.get(id) else {
                continue;
            };
            if target(url).is_none_or(|key| self.repeated.contains(&key)) {
                continue;
            }
            let until = deadline.min(Instant::now() + Duration::from_secs(5));
            let read = repayment::consultation(euro, client, url.clone());
            let Ok(Ok(page)) = timeout_at(until, read).await else {
                continue;
            };
            if !repayment::matches_contract(&page, id) {
                continue;
            }
            let Some(mut contract) = terms::verified_contract(&page, account.balance_eur) else {
                continue;
            };
            if let Some(policy) = contract
                .insurance_link()
                .and_then(|href| insurance_url(euro, url, href))
                && let Ok(Ok(insurance)) =
                    timeout_at(until, repayment::consultation(euro, client, policy)).await
            {
                contract.read_policy(&insurance);
            }
            account.loan_situation = contract.situation();
        }
    }
}
