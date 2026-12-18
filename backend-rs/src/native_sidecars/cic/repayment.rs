//! Optional, read-only lookup of the current account debited for one loan.
//! The caller supplies an existing loan ID. Only the bank supplies the detail link.
//! Neither that link nor the debit reference is persisted or sent to the browser.

use std::sync::LazyLock;

use http::StatusCode;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    ACCOUNTS_PATH, DOCUMENT_END_RE, EuroInfoClient, FORMAT_CHANGED, NativeSidecarError,
    ParsedAccount, TITLE_RE, fold_upper, parse_listing, text_of, visible_html,
};
use crate::native_sidecars::euro_info::parse_attrs;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    session_state: String,
    loan_id: String,
}

pub(super) async fn lookup(
    euro: &EuroInfoClient,
    body: Value,
) -> Result<Value, NativeSidecarError> {
    let invalid = || NativeSidecarError::new(StatusCode::BAD_REQUEST, "INVALID_DATA");
    let req: Request = serde_json::from_value(body).map_err(|_| invalid())?;
    if !(2..=2_000_000).contains(&req.session_state.len())
        || req.loan_id.is_empty()
        || req.loan_id.len() > 100
        || !req.loan_id.bytes().all(|c| c.is_ascii_digit())
    {
        return Err(invalid());
    }
    let (client, jar) = euro.new_session_client()?;
    jar.restore_json(&req.session_state, "INVALID_DATA")?;
    let overview = euro.fetch_page(&client, ACCOUNTS_PATH, "Accounts").await?;
    let mut href = None;
    let (accounts, skipped, _) = parse_listing(&overview, |a, row| {
        if a.account_type == "LOAN" && a.id == req.loan_id && a.holder.is_none() {
            href = title_link(row);
        }
    })
    .map_err(|_| NativeSidecarError::new(StatusCode::BAD_GATEWAY, FORMAT_CHANGED))?;
    let no_match = json!({"paymentAccount":null});
    if skipped.iter().any(|name| name == super::LOANS_CATEGORY) {
        return Ok(no_match);
    }
    let Some(href) = href else {
        return Ok(no_match);
    };
    let base = euro.base_url().join(ACCOUNTS_PATH).map_err(|_| invalid())?;
    let Ok(url) = euro.same_origin(&base, &href) else {
        return Ok(no_match);
    };
    if !DETAIL_PATH.is_match(url.path()) || !consultation_query(&url) || url.fragment().is_some() {
        return Ok(no_match);
    }
    // A redirect, authentication challenge or partial document is never evidence.
    let page = euro.get_url(&client, url).await?;
    if page.status != StatusCode::OK
        || !euro.is_logged_in(&page)
        || !DOCUMENT_END_RE.is_match(&page.text)
    {
        return Err(NativeSidecarError::new(
            StatusCode::BAD_GATEWAY,
            "UPSTREAM_UNAVAILABLE",
        ));
    }
    let payment = payment_account(&page.text, &accounts, &req.loan_id);
    Ok(json!({"paymentAccount":payment}))
}

// Only account consultation pages reached via the title of the chosen loan.
static DETAIL_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^/(?:[a-z0-9_-]+/)?fr/banque/(?:gec9\.aspx|cr/consultation\.aspx?|",
        r"nr/nr_devbooster\.aspx|credit/operations/(?:[a-z0-9_-]+/){0,4}consultation\.aspx|",
        r"mouvements\.html)$",
    ))
    .expect("static regex")
});
static ANCHOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<a\b((?:[^>"']|"[^"]*"|'[^']*')*)>(.*?)</a\s*>"#).expect("static regex")
});

// Do not follow action links, even on an allowed path. A consultation must
// address one account. Some banks also specify the tab to open.
fn consultation_query(url: &url::Url) -> bool {
    let mut has_account = false;
    for (key, value) in url.query_pairs() {
        match key.to_ascii_lowercase().as_str() {
            "webid" | "rib" if !has_account && !value.trim().is_empty() => has_account = true,
            "tab" | "onglet"
                if matches!(value.to_ascii_lowercase().as_str(), "detail" | "details") => {}
            _ => return false,
        }
    }
    has_account
}

fn title_link(row: &str) -> Option<String> {
    let title = TITLE_RE.find(row)?;
    // The title can wrap the anchor or be inside it. Ignore neighbouring links.
    let mut candidates = ANCHOR.captures_iter(row).filter(|c| {
        c.get(0).is_some_and(|a| {
            (a.start() <= title.start() && title.end() <= a.end())
                || (title.start() <= a.start() && a.end() <= title.end())
        })
    });
    let link = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    parse_attrs(&link[1]).remove("href")
}

static CELL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)<(th|td|dt|dd)\b[^>]*>(.*?)</(th|td|dt|dd)\s*>").expect("static regex")
});

fn debit_label(raw: &str) -> bool {
    // Inline elements may put whitespace on either side of an abbreviation.
    let label = fold_upper(&text_of(raw))
        .replace('.', "")
        .replace(['(', ')', ':'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let label = label
        .strip_suffix(" RIB")
        .or_else(|| label.strip_suffix(" IBAN"))
        .unwrap_or(&label);
    let label = [
        "RIB DU ",
        "IBAN DU ",
        "NUMERO DU ",
        "NUMERO DE ",
        "N° DU ",
        "N° DE ",
        "N° ",
        "NO DU ",
        "NO DE ",
        "NO ",
    ]
    .into_iter()
    .find_map(|prefix| label.strip_prefix(prefix))
    .unwrap_or(label);
    matches!(
        label,
        "RIB"
            | "IBAN"
            | "RIB DE PRELEVEMENT"
            | "IBAN DE PRELEVEMENT"
            | "COMPTE DE PRELEVEMENT"
            | "COMPTE DE PRELEVEMENT DES ECHEANCES"
            | "COMPTE DE REMBOURSEMENT"
            | "COMPTE DE DEBIT"
            | "COMPTE DEBITE"
            | "COMPTE A DEBITER"
            | "COMPTE A PRELEVER"
            | "PRELEVEMENT SUR LE COMPTE"
    )
}

// The overview displays the five-digit branch and the entire account number.
// A domestic RIB adds the five-digit bank code and may include its two check
// digits. Never take a short suffix or strip masking characters.
fn reference(value: &str) -> Option<String> {
    let value = fold_upper(&text_of(value));
    let value = value
        .strip_prefix("IBAN")
        .or_else(|| value.strip_prefix("R.I.B."))
        .or_else(|| value.strip_prefix("RIB"))
        .or_else(|| value.strip_prefix("N°"))
        .unwrap_or(&value);
    let joined: String = value
        .trim_start_matches([' ', ':'])
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if joined.starts_with('-') || joined.ends_with('-') || joined.contains("--") {
        return None;
    }
    let joined = joined.replace('-', "");
    let rib = if let Some(fr) = joined.strip_prefix("FR") {
        if fr.len() != 25 || !fr.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let rearranged = format!("{}1527{}", &fr[2..], &fr[..2]);
        if rearranged.parse::<u128>().ok()? % 97 != 1 {
            return None;
        }
        &fr[2..]
    } else {
        &joined
    };
    if !rib.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match rib.len() {
        16 | 17 => Some(rib.to_owned()),
        21 | 22 => Some(rib[5..].to_owned()),
        23 if (1..=97).contains(&rib[21..].parse::<u8>().ok()?)
            && rib.parse::<u128>().ok()? % 97 == 0 =>
        {
            Some(rib[5..21].to_owned())
        }
        _ => None,
    }
}

/// Only a full, unambiguous reference to a named checking account can be suggested.
pub fn payment_account<'a>(
    page: &str,
    accounts: &'a [ParsedAccount],
    loan: &str,
) -> Option<&'a str> {
    let visible = visible_html(page);
    let mut number: Option<String> = None;
    // Pair adjacent cells only. A heading spanning columns must not swallow a
    // label on the next row, nor can a dangling label borrow another row's value.
    let mut cells = CELL.captures_iter(&visible);
    while let Some(label) = cells.next() {
        if !debit_label(&label[2]) {
            continue;
        }
        let value = cells.next()?;
        let gap = visible.get(label.get(0)?.end()..value.get(0)?.start())?;
        let pair = (label[1].to_ascii_lowercase(), value[1].to_ascii_lowercase());
        if !gap.trim().is_empty()
            || !label[1].eq_ignore_ascii_case(&label[3])
            || !value[1].eq_ignore_ascii_case(&value[3])
            || !matches!(
                (pair.0.as_str(), pair.1.as_str()),
                ("th" | "td", "td") | ("dt", "dd")
            )
        {
            return None;
        }
        let candidate = reference(&value[2])?;
        if number.as_ref().is_some_and(|id| id != &candidate) {
            return None;
        }
        number = Some(candidate);
    }
    let number = number?;
    if number == loan {
        return None;
    }
    let mut found = accounts
        .iter()
        .filter(|a| a.account_type == "CHECKING" && a.id == number);
    let account = found.next()?;
    (found.next().is_none() && account.holder.is_some()).then_some(account.id.as_str())
}
