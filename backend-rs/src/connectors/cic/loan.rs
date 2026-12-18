//! Complete a selected bank loan, keeping the overview authoritative for valuation.

use crate::db::{self, DbHandle};
use crate::error::AppResult;
use crate::ledger::model::{Account, Debt};
use crate::ledger::valuation::SnapshotContext;
use crate::ledger::{liabilities, loans};
use crate::native_sidecars::cic::LoanTerms;

pub(super) async fn complete(
    conn: &mut DbHandle<'_>,
    ctx: &SnapshotContext<'_>,
    account: &Account,
    terms: &LoanTerms,
) -> AppResult<()> {
    if terms.is_empty() {
        return Ok(());
    }
    let existing = liabilities::debt_of_account(&mut *conn, account.id).await?;
    let mut debt = match &existing {
        Some(row) if row.member_id == account.member_id => row.clone(),
        Some(_) => return Ok(()),
        None => {
            // Neither the outstanding principal nor a credit limit is the original amount.
            let Some(borrowed_amount) = terms.borrowed_amount else {
                return Ok(());
            };
            Debt {
                id: 0,
                account_id: account.id,
                member_id: account.member_id,
                borrowed_amount,
                linked_account_id: None,
                lender_name: None,
                interest_rate: None,
                monthly_payment: None,
                insurance_monthly: None,
                file_fees: None,
                start_date: None,
                end_date: None,
            }
        }
    };
    debt.interest_rate = debt.interest_rate.or(terms.interest_rate);
    debt.file_fees = debt.file_fees.or(terms.file_fees);
    let start = debt.start_date.or(terms.start_date);
    let end = debt.end_date.or(terms.end_date);
    if start.zip(end).is_none_or(|(s, e)| {
        (1..=i64::from(loans::MAX_INSTALLMENTS)).contains(&loans::months_between(s, e))
    }) {
        debt.start_date = start;
        debt.end_date = end;
    }
    let monthly = debt.monthly_payment.or(terms.monthly_payment);
    let insurance = debt.insurance_monthly.or(terms.insurance_monthly);
    if monthly
        .zip(insurance)
        .is_none_or(|(payment, premium)| payment > premium)
    {
        debt.monthly_payment = monthly;
        debt.insurance_monthly = insurance;
    }
    if existing.as_ref() == Some(&debt) || loans::try_compute(&debt, ctx.today).is_err() {
        return Ok(());
    }

    // Repeat the null-only rule at write time: a concurrent edit, including
    // an explicit zero, wins. Never touch links, lender names or principal.
    db::query(
        "INSERT INTO debt (account_id, member_id, borrowed_amount, interest_rate, monthly_payment, \
         start_date, end_date, insurance_monthly, file_fees, created_at, updated_at) \
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$10) ON CONFLICT (account_id) DO UPDATE SET \
         interest_rate = COALESCE(debt.interest_rate, EXCLUDED.interest_rate), \
         monthly_payment = COALESCE(debt.monthly_payment, EXCLUDED.monthly_payment), \
         start_date = COALESCE(debt.start_date, EXCLUDED.start_date), \
         end_date = COALESCE(debt.end_date, EXCLUDED.end_date), \
         insurance_monthly = COALESCE(debt.insurance_monthly, EXCLUDED.insurance_monthly), \
         file_fees = COALESCE(debt.file_fees, EXCLUDED.file_fees), updated_at = EXCLUDED.updated_at \
         WHERE debt.member_id = EXCLUDED.member_id",
    )
    .bind(account.id)
    .bind(account.member_id)
    .bind(debt.borrowed_amount)
    .bind(debt.interest_rate)
    .bind(debt.monthly_payment)
    .bind(debt.start_date)
    .bind(debt.end_date)
    .bind(debt.insurance_monthly)
    .bind(debt.file_fees)
    .bind(ctx.now)
    .execute(&mut *conn)
    .await?;
    Ok(())
}
