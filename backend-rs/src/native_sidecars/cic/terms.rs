//! Contract fields from a single consultation page, never from the balance overview.
//! Return a partial proposal. Missing or contradictory terms stay blank.

use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate};
use regex::Regex;
use rust_decimal::Decimal;
use rust_decimal::serde::arbitrary_precision_option as amount;
use serde::{Deserialize, Serialize};

use super::{fold_upper, parse_amount, principal::AMOUNT, repayment::CELL, text_of, visible_html};

#[serde_with::skip_serializing_none]
#[derive(Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct LoanTerms {
    #[serde(with = "amount")]
    borrowed_amount: Option<Decimal>,
    #[serde(with = "amount")]
    interest_rate: Option<Decimal>,
    #[serde(with = "amount")]
    monthly_payment: Option<Decimal>,
    #[serde(with = "amount")]
    insurance_monthly: Option<Decimal>,
    #[serde(with = "amount")]
    file_fees: Option<Decimal>,
    start_date: Option<NaiveDate>,
    end_date: Option<NaiveDate>,
}

#[derive(Default)]
enum Reading<T> {
    #[default]
    Absent,
    Value(T),
    Ambiguous,
}

impl<T: Eq + Copy> Reading<T> {
    fn record(&mut self, next: Option<T>) {
        *self = match (&self, next) {
            (Self::Absent, Some(v)) => Self::Value(v),
            (Self::Value(known), Some(v)) if *known == v => Self::Value(v),
            _ => Self::Ambiguous,
        };
    }

    fn value(&self) -> Option<T> {
        match self {
            Self::Value(v) => Some(*v),
            _ => None,
        }
    }
}

static RATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([0-9]{1,3}(?:[.,][0-9]{1,4})?) *%(?: (?:FIXE|L'AN|PAR AN))?$")
        .expect("static regex")
});
static VARIABLE_RATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^TAUX(?: D'INTERET)?(?: DEBITEUR| NOMINAL)?(?: ANNUEL)? (?:VARIABLE|REVISABLE|INDEXE)\b",
    )
    .expect("static regex")
});
static VARIABLE_INSURANCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:COTISATION|ASSURANCE|PRIME)S? (?:D'ASSURANCE |EMPRUNTEUR )?(?:MENSUELLES? )?",
        r"(?:MAXIMUM|MAXIMALE|MOYENNE|VARIABLE|DEGRESSIVE)|",
        r"\b(?:1RE|1ERE|PREMIERE) (?:COTISATION|PRIME) MENSUELLE",
    ))
    .expect("static regex")
});
static INSTALLMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:MONTANT (?:DES )?)?(?:MENSUALITES?|ECHEANCES? MENSUELLES?) ",
        r"(ASSURANCES? (?:COMPRISES?|INCLUSES?)|(?:AVEC|HORS|SANS) ASSURANCES?)$",
    ))
    .expect("static regex")
});

fn rate(value: &str) -> Option<Decimal> {
    let percent: Decimal = RATE.captures(value)?[1].replace(',', ".").parse().ok()?;
    (percent <= Decimal::ONE_HUNDRED).then(|| (percent / Decimal::ONE_HUNDRED).normalize())
}

fn euros(value: &str) -> Option<Decimal> {
    if !AMOUNT.is_match(value) || value.starts_with('-') {
        return None;
    }
    let amount = parse_amount(value).ok()?;
    (amount < Decimal::from(1_000_000_000_000_i64)).then(|| amount.normalize())
}

fn per_month(value: &str) -> Option<&str> {
    ["/MOIS", "/ MOIS", " PAR MOIS"]
        .iter()
        .find_map(|s| value.strip_suffix(s))
        .map(str::trim_end)
}

fn date(value: &str) -> Option<NaiveDate> {
    let date = NaiveDate::parse_from_str(value, "%d/%m/%Y")
        .or_else(|_| NaiveDate::parse_from_str(value, "%Y-%m-%d"))
        .ok()?;
    (1900..=2200).contains(&date.year()).then_some(date)
}

#[derive(Default)]
struct Contract {
    borrowed: Reading<Decimal>,
    rate: Reading<Decimal>,
    whole: Reading<Decimal>,
    excluding_insurance: Reading<Decimal>,
    insurance: Reading<Decimal>,
    fees: Reading<Decimal>,
    start: Reading<NaiveDate>,
    end: Reading<NaiveDate>,
}

impl Contract {
    fn read(&mut self, label: &str, value: &str) {
        let label = label.strip_prefix("MONTANT DE LA ").unwrap_or(label);
        let monthly = per_month(value);
        if let Some(parts) = INSTALLMENT.captures(label) {
            let target = if parts[1].starts_with("HORS ") || parts[1].starts_with("SANS ") {
                &mut self.excluding_insurance
            } else {
                &mut self.whole
            };
            target.record(euros(monthly.unwrap_or(value)).filter(|n| *n > Decimal::ZERO));
            return;
        }
        match label {
            "CAPITAL EMPRUNTE"
            | "MONTANT EMPRUNTE"
            | "CAPITAL INITIAL"
            | "MONTANT INITIAL"
            | "MONTANT INITIAL DU PRET"
            | "MONTANT INITIAL DU CREDIT"
            | "MONTANT DU PRET"
            | "MONTANT TOTAL DU PRET"
            | "MONTANT TOTAL DU CREDIT"
            | "CAPITAL INITIAL DU PRET"
            | "CAPITAL INITIAL DU CREDIT"
            | "MONTANT DU CREDIT" => self
                .borrowed
                .record(euros(value).filter(|n| *n > Decimal::ZERO)),
            "TAUX NOMINAL"
            | "TAUX NOMINAL ANNUEL"
            | "TAUX ANNUEL NOMINAL"
            | "TAUX NOMINAL FIXE"
            | "TAUX DEBITEUR"
            | "TAUX DEBITEUR FIXE"
            | "TAUX DEBITEUR ANNUEL"
            | "TAUX DEBITEUR ANNUEL FIXE"
            | "TAUX D'INTERET"
            | "TAUX D'INTERET NOMINAL"
            | "TAUX D'INTERET NOMINAL ANNUEL"
            | "TAUX D'INTERET NOMINAL ANNUEL FIXE"
            | "TAUX D'INTERET FIXE ANNUEL"
            | "TAUX D'INTERET ANNUEL"
            | "TAUX D'INTERET FIXE"
            | "TAUX DU PRET"
            | "TAUX FIXE" => self.rate.record(rate(value)),
            "TYPE DE TAUX" | "NATURE DU TAUX" | "TYPE DU TAUX"
                if matches!(value, "VARIABLE" | "REVISABLE" | "INDEXE") =>
            {
                self.rate.record(None)
            }
            _ if VARIABLE_RATE.is_match(label) => self.rate.record(None),
            _ if VARIABLE_INSURANCE.is_match(label) => self.insurance.record(None),
            "FRAIS DE DOSSIER" | "FRAIS DE DOSSIER TTC" | "MONTANT DES FRAIS DE DOSSIER" => {
                self.fees.record(match value {
                    "OFFERTS" | "AUCUN" | "NEANT" => Some(Decimal::ZERO),
                    _ => euros(value),
                })
            }
            "ASSURANCE MENSUELLE"
            | "MONTANT MENSUEL DE L'ASSURANCE"
            | "MONTANT MENSUEL DE L'ASSURANCE EMPRUNTEUR"
            | "COUT MENSUEL DE L'ASSURANCE"
            | "COUT MENSUEL DE L'ASSURANCE EMPRUNTEUR"
            | "COTISATION MENSUELLE D'ASSURANCE"
            | "COTISATION MENSUELLE D'ASSURANCE EMPRUNTEUR"
            | "COTISATION D'ASSURANCE MENSUELLE"
            | "PRIME MENSUELLE D'ASSURANCE"
            | "PRIME MENSUELLE D'ASSURANCE EMPRUNTEUR"
            | "PRIME D'ASSURANCE MENSUELLE"
            | "ASSURANCE EMPRUNTEUR MENSUELLE" => {
                self.insurance.record(euros(monthly.unwrap_or(value)))
            }
            "ASSURANCE"
            | "ASSURANCE EMPRUNTEUR"
            | "COTISATION D'ASSURANCE"
            | "MONTANT DE L'ASSURANCE"
                if monthly.is_some() =>
            {
                self.insurance.record(monthly.and_then(euros))
            }
            "DATE DE DEBUT"
            | "DATE DE DEBUT DU PRET"
            | "DATE DE DEBUT DU CREDIT"
            | "DATE DE DEBUT D'AMORTISSEMENT" => self.start.record(date(value)),
            "DATE DE FIN"
            | "DATE DE FIN DU PRET"
            | "DATE DE FIN DU CREDIT"
            | "DATE DE DERNIERE ECHEANCE"
            | "DATE DE LA DERNIERE ECHEANCE"
            | "DATE DE FIN DE REMBOURSEMENT" => self.end.record(date(value)),
            _ => {}
        }
    }

    fn proposal(mut self) -> LoanTerms {
        // Picsou stores the *whole* installment. Never assume that unlisted insurance is zero.
        let insurance_monthly = self.insurance.value();
        if let Some((net, insurance)) = self.excluding_insurance.value().zip(insurance_monthly) {
            self.whole.record(
                net.checked_add(insurance)
                    .filter(|n| *n < Decimal::from(1_000_000_000_000_i64)),
            );
        }
        let (mut start_date, mut end_date) = (self.start.value(), self.end.value());
        if let Some((start, end)) = start_date.zip(end_date) {
            let months = crate::ledger::loans::months_between(start, end);
            if !(1..=i64::from(crate::ledger::loans::MAX_INSTALLMENTS)).contains(&months) {
                (start_date, end_date) = (None, None);
            }
        }
        LoanTerms {
            borrowed_amount: self.borrowed.value(),
            interest_rate: self.rate.value(),
            monthly_payment: self
                .whole
                .value()
                .filter(|n| insurance_monthly.is_none_or(|i| *n > i)),
            insurance_monthly,
            file_fees: self.fees.value(),
            start_date,
            end_date,
        }
    }
}

pub fn loan_terms(page: &str) -> LoanTerms {
    let visible = visible_html(page);
    let mut contract = Contract::default();
    let mut cells = CELL.captures_iter(&visible).peekable();
    let mut granted = false;
    while let Some(label) = cells.next() {
        let Some(tag) = label.get(1) else {
            granted = false;
            continue;
        };
        if tag.as_str().eq_ignore_ascii_case("caption") {
            granted = false;
            continue;
        }
        let Some(next) = cells.peek() else { break };
        let Some(other) = next.get(1) else { continue };
        let (tag, other) = (
            tag.as_str().to_ascii_lowercase(),
            other.as_str().to_ascii_lowercase(),
        );
        let (Some(left), Some(right)) = (label.get(0), next.get(0)) else {
            continue;
        };
        let following = visible[right.end()..].trim_start().get(..3);
        if !label[4].eq_ignore_ascii_case(&tag)
            || !next[4].eq_ignore_ascii_case(&other)
            || !matches!(
                (tag.as_str(), other.as_str()),
                ("th" | "td", "td") | ("dt", "dd")
            )
            || !visible[left.end()..right.start()].trim().is_empty()
            || following.is_some_and(|open| {
                open.eq_ignore_ascii_case("<td") || open.eq_ignore_ascii_case("<dd")
            })
        {
            continue;
        }
        let label = fold_upper(&text_of(&label[3]))
            .replace(['(', ')', ':'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        // Crédit Mutuel can label the rate simply "Taux" in the table giving
        // the amount granted. A separate insurance table can use the same label.
        // The date of the grant is not the start of amortisation.
        let value = fold_upper(&text_of(&next[3]));
        if label == "MONTANT ACCORDE"
            || label
                .strip_prefix("MONTANT ACCORDE LE ")
                .and_then(date)
                .is_some()
        {
            let amount = euros(&value).filter(|n| *n > Decimal::ZERO);
            granted = amount.is_some();
            contract.borrowed.record(amount);
        } else if granted && label == "TAUX" {
            contract.rate.record(rate(&value));
        } else {
            if label.contains("ASSURANCE") || label.contains("COTISATION") {
                granted = false;
            }
            contract.read(&label, &value);
        }
        cells.next();
    }
    contract.proposal()
}
