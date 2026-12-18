//! Resolve outstanding principal within a CIC / Crédit Mutuel overview.
//! Only a positively identified column may disambiguate several amounts.

use std::sync::LazyLock;

use regex::Regex;
use rust_decimal::Decimal;

use super::{
    AMOUNT_RE, NUMBER_RE, ROW_RE, TITLE_RE, extract_class_tokens, fold_upper, parse_amount, text_of,
};
use crate::native_sidecars::euro_info::parse_attrs;

static CELL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<(td|th)\b((?:[^>"']|"[^"]*"|'[^']*')*)>(.*?)</(td|th)\s*>"#)
        .expect("static regex")
});
static CELL_OPEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<t[dh]\b").expect("static regex"));
static HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<th\b").expect("static regex"));
static HEAD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<thead\b[^>]*>(.*?)</thead\s*>").expect("static regex"));
pub(super) static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[+-]?\s*(?:[0-9]+|[0-9]{1,3}(?:[ .][0-9]{3})+)(?:,[0-9]{1,2})?\s*(?:EUR|€)$")
        .expect("static regex")
});
static PRINCIPAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:C\.? *R\.? *D\.?|SOLDE|EN ?COURS DU PRET|",
        r"(?:CAPITAL|MONTANT|SOLDE) RESTANT (?:DU|A REMBOURSER)|RESTE A REMBOURSER)",
        r"(?: \(?(?:EN )?(?:EUR|EUROS?|€)\)?)? *:?$"
    ))
    .expect("static regex")
});
static REVOLVING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:RESERVE|RENOUVELABLE|ALLURE LIBRE)\b").expect("static regex")
});

// "Solde" alone can mean available credit on a revolving facility.
fn explicit_debt(label: &str) -> bool {
    PRINCIPAL.is_match(label) && (!label.starts_with("SOLDE") || label.starts_with("SOLDE RESTANT"))
}

static OTHER_FIGURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:MENSUALITES?|ECHEANCES?|DISPONIBLES?|PLAFOND|",
        r"(?:CAPITAL|MONTANT) (?:INITIAL|EMPRUNTE|ACCORDE|AUTORISE|FINANCE|DEBLOQUE|VERSE|DU (?:PRET|CREDIT)))\b"
    )).expect("static regex")
});

struct Cell<'a> {
    balance: bool,
    principal: Option<bool>,
    explicit_debt: bool,
    content: &'a str,
    start: usize,
    span: usize,
}

fn cells(row: &str) -> Option<Vec<Cell<'_>>> {
    let mut result = Vec::new();
    let mut end = 0;
    let mut start = 0;
    for c in CELL.captures_iter(row) {
        let whole = c.get(0)?;
        if !row[end..whole.start()].trim().is_empty()
            || !c[1].eq_ignore_ascii_case(&c[4])
            || CELL_OPEN.is_match(&c[3])
        {
            return None;
        }
        let attrs = c.get(2)?.as_str();
        let fields = parse_attrs(attrs);
        // Unsupported spans must never silently shift a monetary column.
        let lower = attrs.to_ascii_lowercase();
        if ["colspan", "rowspan"]
            .iter()
            .any(|key| lower.contains(key) && !fields.contains_key(*key))
        {
            return None;
        }
        let span: usize = fields
            .get("colspan")
            .map_or("1", String::as_str)
            .parse()
            .ok()?;
        if !(1..=64).contains(&span) || fields.get("rowspan").is_some_and(|s| s != "1") {
            return None;
        }
        // Mobile layouts can put the column name on each individual cell.
        let labels = ["data-label", "data-title", "aria-label", "title"]
            .into_iter()
            .filter_map(|key| fields.get(key))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(fold_upper);
        let explicit_debt = labels.clone().any(|label| explicit_debt(&label));
        let mut labels = labels.map(|label| PRINCIPAL.is_match(&label));
        let principal = labels
            .next()
            .map(|first| first && labels.all(|label| label));
        result.push(Cell {
            balance: extract_class_tokens(attrs)
                .iter()
                .any(|name| name == "ei_sdsf_solde"),
            principal,
            explicit_debt,
            content: c.get(3)?.as_str(),
            start,
            span,
        });
        start += span;
        end = whole.end();
    }
    row[end..].trim().is_empty().then_some(result)
}

// The compact, unlabelled layout is safe only when all other cells are
// empty or identify the contract. A new column must never silently become debt.
fn compact_balance<'a>(fields: &'a [Cell<'a>], row: &str) -> Option<&'a Cell<'a>> {
    if AMOUNT_RE.find_iter(row).count() != 1 || OTHER_FIGURE.is_match(&fold_upper(&text_of(row))) {
        return None;
    }
    let mut balance = None;
    for field in fields {
        let text = text_of(field.content);
        if text.is_empty() || TITLE_RE.is_match(field.content) || NUMBER_RE.is_match(field.content)
        {
            continue;
        }
        if field.balance && AMOUNT_RE.is_match(field.content) && balance.is_none() {
            balance = Some(field);
        } else if !PRINCIPAL.is_match(&fold_upper(&text)) {
            return None;
        }
    }
    balance
}

pub(super) fn labelled_header(row: &str) -> bool {
    HEADER.is_match(row)
        && !TITLE_RE.is_match(row)
        && !NUMBER_RE.is_match(row)
        && !AMOUNT_RE.is_match(row)
        && !super::has_money(&text_of(row), false, true)
        && CELL
            .captures_iter(row)
            .any(|c| PRINCIPAL.is_match(&fold_upper(&text_of(&c[3]))))
}

// The standard headerless layout has exactly one bank-styled balance.
// A one-cell heading can describe that balance, never several amounts.
#[derive(Clone, Copy)]
pub(super) enum Layout {
    Single {
        explicit: bool,
    },
    Column {
        start: usize,
        width: usize,
        explicit: bool,
    },
    Ambiguous,
}

impl Layout {
    pub(super) fn read(body: &str, outside_rows: &str) -> Self {
        if HEADER.is_match(outside_rows) {
            return Self::Ambiguous;
        }
        let mut heads = HEAD.captures_iter(body);
        let head = heads.next();
        if heads.next().is_some()
            || (head.is_none() && body.to_ascii_lowercase().contains("<thead"))
        {
            return Self::Ambiguous;
        }
        let mut headers = ROW_RE
            .captures_iter(head.as_ref().map_or(body, |h| &h[1]))
            .filter(|c| {
                head.is_some() || (HEADER.is_match(&c["row"]) && !TITLE_RE.is_match(&c["row"]))
            });
        let Some(row) = headers.next() else {
            return if head.is_none() {
                Self::Single { explicit: false }
            } else {
                Self::Ambiguous
            };
        };
        let Some(columns) = cells(&row["row"]) else {
            return Self::Ambiguous;
        };
        let mut labels = columns
            .iter()
            .filter(|c| PRINCIPAL.is_match(&fold_upper(&text_of(c.content))));
        let Some(column) = labels.next() else {
            return Self::Ambiguous;
        };
        if headers.next().is_some()
            || labels.next().is_some()
            || column.span != 1
            || column.principal == Some(false)
        {
            return Self::Ambiguous;
        }
        let explicit = explicit_debt(&fold_upper(&text_of(column.content)));
        if columns.len() == 1 {
            return Self::Single { explicit };
        }
        Self::Column {
            explicit,
            start: column.start,
            width: columns.iter().map(|c| c.span).sum(),
        }
    }

    pub(super) fn amount(self, row: &str, title: &str) -> Option<Decimal> {
        let title = fold_upper(title);
        if OTHER_FIGURE.is_match(&title) {
            return None;
        }
        let fields = cells(row)?;
        let mut labelled = fields.iter().filter(|c| c.principal == Some(true));
        let local = labelled.next();
        if labelled.next().is_some() {
            return None;
        }
        let (cell, explicit) = match self {
            Self::Ambiguous => return None,
            Self::Column {
                start,
                width,
                explicit,
            } => {
                if fields.iter().map(|c| c.span).sum::<usize>() != width
                    || local.is_some_and(|c| c.start != start)
                {
                    return None;
                }
                (
                    fields.iter().find(|c| c.start == start && c.span == 1)?,
                    explicit,
                )
            }
            Self::Single { explicit } => {
                (local.or_else(|| compact_balance(&fields, row))?, explicit)
            }
        };
        if cell.principal == Some(false)
            || (REVOLVING.is_match(&title) && !explicit && !cell.explicit_debt)
        {
            return None;
        }
        let text = text_of(cell.content);
        let mut amounts = AMOUNT_RE.captures_iter(cell.content);
        let amount = match amounts.next() {
            Some(m) => {
                let amount = text_of(&m["amount"]);
                let prefix = text.strip_suffix(&amount)?.trim();
                if amounts.next().is_some()
                    || (!prefix.is_empty() && !PRINCIPAL.is_match(&fold_upper(prefix)))
                {
                    return None;
                }
                amount
            }
            None => text,
        };
        let amount = amount.replace(['−', '﹣'], "-").replace("&minus;", "-");
        if !AMOUNT.is_match(&amount) {
            return None;
        }
        parse_amount(&amount).ok().map(|balance| balance.abs())
    }
}

// A missing or masked number cannot establish that a skipped loan is unrelated.
pub(super) fn number(row: &str) -> Option<String> {
    let mut numbers = NUMBER_RE.captures_iter(row);
    let text = text_of(&numbers.next()?["number"]);
    if numbers.next().is_some()
        || text.starts_with('-')
        || text.ends_with('-')
        || text.contains("--")
        || !text
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_whitespace() || c == '-')
    {
        return None;
    }
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    (!digits.is_empty() && digits.len() <= 91).then_some(digits)
}
