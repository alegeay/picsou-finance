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
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct LoanTerms {
    #[serde(with = "amount")]
    pub(crate) borrowed_amount: Option<Decimal>,
    #[serde(with = "amount")]
    pub(crate) interest_rate: Option<Decimal>,
    #[serde(with = "amount")]
    pub(crate) monthly_payment: Option<Decimal>,
    #[serde(with = "amount")]
    pub(crate) insurance_monthly: Option<Decimal>,
    #[serde(with = "amount")]
    pub(crate) file_fees: Option<Decimal>,
    pub(crate) start_date: Option<NaiveDate>,
    pub(crate) end_date: Option<NaiveDate>,
}

impl LoanTerms {
    pub(crate) fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// A dated installment and a grant are observations, never a recurring
/// payment or a start date for amortisation. No reference or link is retained.
#[serde_with::skip_serializing_none]
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct LoanSituation {
    #[serde(skip_serializing_if = "LoanTerms::is_empty")]
    pub(crate) terms: LoanTerms,
    pub(crate) granted_on: Option<NaiveDate>,
    pub(crate) next_payment_date: Option<NaiveDate>,
    #[serde(with = "amount")]
    pub(crate) next_payment_amount: Option<Decimal>,
    pub(crate) remaining_installments: Option<u32>,
    pub(crate) insurance_linked: Option<bool>,
    #[serde(with = "amount")]
    pub(crate) variable_rate: Option<Decimal>,
    #[serde(with = "amount")]
    pub(crate) insurance_annual: Option<Decimal>,
}

impl LoanSituation {
    pub(crate) fn non_empty(self) -> Option<Self> {
        (self != Self::default()).then_some(self)
    }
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
pub(super) struct Contract {
    insurance_link: Option<String>,
    insurance_annual: Option<Decimal>,
    principal: Reading<Decimal>,
    granted: Reading<NaiveDate>,
    next_date: Reading<NaiveDate>,
    next_amount: Reading<Decimal>,
    remaining: Reading<u32>,
    insured: Reading<bool>,
    borrowed: Reading<Decimal>,
    rate: Reading<Decimal>,
    adjustable: Reading<bool>,
    whole: Reading<Decimal>,
    excluding_insurance: Reading<Decimal>,
    insurance: Reading<Decimal>,
    fees: Reading<Decimal>,
    start: Reading<NaiveDate>,
    end: Reading<NaiveDate>,
}

impl Contract {
    fn nominal(&mut self, label: &str, value: &str) {
        let variable = [" VARIABLE", " REVISABLE", " INDEXE"];
        let suffix = variable.iter().find_map(|s| value.strip_suffix(s));
        if label.contains(" FIXE") || value.ends_with(" FIXE") {
            self.adjustable.record(Some(false));
        }
        if suffix.is_some() || variable.iter().any(|s| label.ends_with(s)) {
            self.adjustable.record(Some(true));
        }
        self.rate.record(rate(suffix.unwrap_or(value)));
    }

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
        let label = if label.starts_with("TAUX ") {
            label.strip_suffix(" HORS ASSURANCE").unwrap_or(label)
        } else {
            label
        };
        match label {
            "CAPITAL RESTANT DU" | "CAPITAL RESTANT A REMBOURSER" => self.principal.record(euros(
                value.strip_prefix(['-', '−']).unwrap_or(value).trim_start(),
            )),
            "ACCORDE LE" | "DATE D'OCTROI" | "DATE D'ACCORD" => self.granted.record(date(value)),
            "MONTANT PROCHAINE ECHEANCE" | "PROCHAINE ECHEANCE" | "PROCHAIN TERME DE FRANCHISE" => {
                self.next_amount.record(euros(value))
            }
            "DATE PROCHAINE ECHEANCE"
            | "DATE DE LA PROCHAINE ECHEANCE"
            | "DATE DE PROCHAINE ECHEANCE"
            | "DATE DE PROCHAIN TERME DE FRANCHISE" => self.next_date.record(date(value)),
            "ECHEANCES RESTANTES"
            | "NOMBRE D'ECHEANCES RESTANTES"
            | "NOMBRE D'ECHEANCES RESTANT A PAYER" => self
                .remaining
                .record(value.parse().ok().filter(|n| *n <= 100_000)),
            "ASSURANCE SOUSCRITE" if monthly.is_some() => {
                self.insurance.record(monthly.and_then(euros));
            }
            "ASSURANCE SOUSCRITE" => self.insured.record(match value {
                "ASSURANCE EMPRUNTEUR ASSOCIEE" | "ASSURANCE EMPRUNTEUR" | "OUI" => Some(true),
                "AUCUNE" | "NON" | "NEANT" => Some(false),
                _ => None,
            }),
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
            | "TAUX FIXE" => self.nominal(label, value),
            "TYPE DE TAUX" | "NATURE DU TAUX" | "TYPE DU TAUX" => {
                self.adjustable.record(match value {
                    "FIXE" => Some(false),
                    "VARIABLE" | "REVISABLE" | "INDEXE" => Some(true),
                    _ => None,
                })
            }
            _ if VARIABLE_RATE.is_match(label) => {
                self.adjustable.record(Some(true));
                if matches!(
                    label.split_whitespace().last(),
                    Some("VARIABLE" | "REVISABLE" | "INDEXE")
                ) {
                    self.nominal(label, value);
                } else {
                    self.rate.record(None);
                }
            }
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
            | "DATE DE FIN PREVISIONNELLE"
            | "DATE DE FIN DU PRET"
            | "DATE DE FIN DU CREDIT"
            | "DATE DE DERNIERE ECHEANCE"
            | "DATE DE LA DERNIERE ECHEANCE"
            | "DATE DE FIN DE REMBOURSEMENT" => self.end.record(date(value)),
            _ => {}
        }
    }

    pub(super) fn insurance_link(&self) -> Option<&str> {
        if self.insured.value() != Some(true) || !matches!(self.insurance, Reading::Absent) {
            return None;
        }
        self.insurance_link.as_deref()
    }

    /// Only a single policy with a monetary premium and an explicit
    /// frequency. Do not retain the policy reference or divide annual costs.
    pub(super) fn read_policy(&mut self, page: &str) {
        let mut references = 0;
        let mut premiums = 0;
        let mut periods = 0;
        let mut amount = None;
        let mut frequency = None;
        let mut variable = false;
        visit_fields(&visible_html(page), |section, label, value, _| {
            variable |= VARIABLE_INSURANCE.is_match(label);
            match label {
                "REFERENCE DE VOTRE CONTRAT" | "REFERENCE DU CONTRAT" if !value.is_empty() => {
                    references += 1
                }
                "PERIODICITE" | "PERIODICITE DE LA COTISATION" => {
                    periods += 1;
                    frequency = match value {
                        "MENSUELLE" => Some((section, true)),
                        "ANNUELLE" => Some((section, false)),
                        _ => None,
                    }
                }
                "MONTANT" | "MONTANT DE LA COTISATION" | "MONTANT DE LA PRIME" => {
                    premiums += 1;
                    amount = euros(value).map(|v| (section, v));
                }
                _ => {}
            }
        });
        if variable || (references, premiums, periods) != (1, 1, 1) {
            return;
        }
        if let Some(((a, money), (b, monthly))) = amount.zip(frequency)
            && a == b
        {
            if monthly {
                self.insurance.record(Some(money));
            } else {
                self.insurance_annual = Some(money);
            }
        }
    }

    pub(super) fn situation(self) -> Option<LoanSituation> {
        let remaining_installments = self.remaining.value();
        let next_payment_date = self
            .next_date
            .value()
            .filter(|_| remaining_installments != Some(0));
        LoanSituation {
            granted_on: self.granted.value(),
            remaining_installments,
            next_payment_date,
            next_payment_amount: next_payment_date.and(self.next_amount.value()),
            insurance_linked: self.insured.value(),
            insurance_annual: self.insurance_annual,
            variable_rate: self
                .adjustable
                .value()
                .filter(|v| *v)
                .and(self.rate.value()),
            terms: self.proposal(),
        }
        .non_empty()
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
            interest_rate: match self.adjustable {
                Reading::Absent | Reading::Value(false) => self.rate.value(),
                _ => None,
            },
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
    contract(&visible_html(page)).proposal()
}

pub(super) fn verified_contract(page: &str, balance: Decimal) -> Option<Contract> {
    let contract = contract(&visible_html(page));
    // A consultation can silently open a different loan.
    (matches!(contract.principal, Reading::Absent)
        || contract.principal.value() == Some(balance.abs()))
    .then_some(contract)
}

fn contract(visible: &str) -> Contract {
    let mut contract = Contract::default();
    let mut granted = None;
    visit_fields(visible, |section, label, value, raw| {
        // Crédit Mutuel can label the rate simply "Taux" in the table giving
        // the amount granted. A separate insurance table can use the same label.
        // The date of the grant is not the start of amortisation.
        if label == "MONTANT ACCORDE"
            || label
                .strip_prefix("MONTANT ACCORDE LE ")
                .and_then(date)
                .is_some()
        {
            let amount = euros(value).filter(|n| *n > Decimal::ZERO);
            if let Some(raw) = label.strip_prefix("MONTANT ACCORDE LE ") {
                contract.granted.record(date(raw));
            }
            granted = amount.map(|_| section);
            contract.borrowed.record(amount);
        } else if granted == Some(section) && label == "TAUX" {
            contract.nominal(label, value);
        } else {
            if label.contains("ASSURANCE") || label.contains("COTISATION") {
                granted = None;
            }
            if label == "ASSURANCE SOUSCRITE" {
                contract.insurance_link = if matches!(contract.insured, Reading::Absent) {
                    super::repayment::insurance_link(raw)
                } else {
                    None
                };
            }
            contract.read(label, value);
        }
    });
    contract
}

/// Only adjacent label/value cells. Advance the section at each table or heading.
fn visit_fields(visible: &str, mut visit: impl FnMut(usize, &str, &str, &str)) {
    let mut cells = CELL.captures_iter(visible).peekable();
    let mut section = 0;
    while let Some(label) = cells.next() {
        let Some(tag) = label.get(1) else {
            section += 1;
            continue;
        };
        if tag.as_str().eq_ignore_ascii_case("caption") {
            section += 1;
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
        let value = fold_upper(&text_of(&next[3]));
        visit(section, &label, &value, &next[3]);
        cells.next();
    }
}
