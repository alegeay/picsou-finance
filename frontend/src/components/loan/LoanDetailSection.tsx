import { useMemo } from 'react'
import { useTranslation } from 'react-i18next'
import { Card } from '@astryxdesign/core/Card'
import { Heading } from '@astryxdesign/core/Heading'
import { Link } from '@astryxdesign/core/Link'
import { MetadataList, MetadataListItem } from '@astryxdesign/core/MetadataList'
import { ValueChart } from '@/components/shared/ValueChart'
import { useAccounts, useLoanSummary } from '@/features/accounts/hooks'
import { useMoney } from '@/hooks/use-money'
import { useWidthTier } from '@/hooks/use-width-tier'
import { formatDate, formatPercent, localeFromLanguage, toDate } from '@/lib/utils'
import type { Account, LoanInstallment, LoanSummary } from '@/types/api'
import { loanDuration } from './loan-duration'

interface LoanDetailSectionProps {
  account: Pick<Account, 'id' | 'debt' | 'isCicLoan' | 'loanSituation' | 'sharePercent'>
  /** The page's clock: where "Today" stands on the schedule. */
  now: Date
}

/**
 * A loan's schedule and terms, under the page's summary. What is still owed, the monthly payment,
 * the end date, what the loan still costs and the capital repaid are that summary's figures
 * (`loanFacts`), so neither card repeats them: the old page showed the remaining capital twice,
 * once in red, and nested three cards in a fourth.
 *
 * Without original principal the lender may still provide terms. They
 * appear without a schedule. The ownership editor stays usable (issue #550).
 */
export function LoanDetailSection({ account, now }: LoanDetailSectionProps) {
  const { data } = useLoanSummary(account.id, !!account.debt)
  const situation = account.loanSituation
  if (!data && (!situation || account.debt)) return null
  return (
    <>
      {data && <LoanScheduleCard schedule={data.schedule} now={now} />}
      <LoanTermsCard summary={data?.summary} account={account} />
    </>
  )
}

/** The capital left to repay, installment by installment, from the first to the last: the page's one curve. */
function LoanScheduleCard({ schedule, now }: { schedule: LoanInstallment[]; now: Date }) {
  const { t } = useTranslation()
  const points = useMemo(
    () => schedule.map((installment) => ({ t: toDate(installment.date).getTime(), total: installment.remainingBalance })),
    [schedule],
  )
  const first = points[0]?.t
  const last = points.at(-1)?.t
  // Today is marked only inside the schedule: before the first installment or after the last,
  // the line would sit on the axis and say nothing the curve does not.
  const today = now.getTime()
  const marker = useMemo(
    () => (first != null && last != null && today >= first && today <= last ? { t: today, label: t('debt.today') } : undefined),
    [first, last, today, t],
  )

  if (points.length < 2) return null
  return (
    <Card padding={5}>
      <Heading level={2}>{t('debt.schedule')}</Heading>
      <div className="mt-4">
        <ValueChart points={points} label={t('debt.remainingBalance')} marker={marker} />
      </div>
    </Card>
  )
}

/**
 * A rate as the bank writes it: "3,2 %", "1,85 %", "4 %". A fixed decimal would read "3,20 %"
 * or round a 1.85 % rate to 1.9 %.
 */
function formatRate(rate: number, locale: string): string {
  const points = Math.round(rate * 1_000_000) / 10_000
  const fractionDigits = String(points).split('.')[1]?.length ?? 0
  return formatPercent(points, { fractionDigits }, locale)
}

/**
 * What the loan is and what it costs in all. Amounts come from the schedule, which counts the
 * member's share as the page's summary does; the rate, the start and the account it is tied to
 * are the loan's own. A cost the loan does not carry (no insurance, no fees) is left out rather
 * than written as zero, and the cost in all only when it adds two of them up: alone, it would be
 * the interest a second time.
 */
function LoanTermsCard({ summary, account }: { summary?: LoanSummary; account: LoanDetailSectionProps['account'] }) {
  const { debt, loanSituation: bank, isCicLoan: bankPrincipal } = account
  const terms = debt ?? bank?.terms
  const { t, i18n } = useTranslation()
  const money = useMoney()
  // The account a loan is tied to is the property it bought when the member linked one, or the
  // account its payments leave when a bank sync set it (Caisse d'Epargne): named for which it is,
  // and only once the list says so, which also keeps out a link to an account no longer shown.
  const { data: accounts } = useAccounts()
  const linked = debt?.linkedAccountId != null ? accounts?.find((a) => a.id === debt.linkedAccountId) : undefined
  const locale = localeFromLanguage(i18n.resolvedLanguage ?? i18n.language)
  // Two columns on a phone, three wider, as a property's characteristics.
  const [measure, tier] = useWidthTier<HTMLDivElement>()

  const costs = summary ? [summary.totalInterestCost, summary.totalInsuranceCost, summary.fileFees].filter((cost) => cost > 0) : []
  const months = summary?.totalInstallments ?? 0
  const hasCosts = summary && (!bankPrincipal || months > 0)
  const share = (account.sharePercent ?? 100) / 100
  const annualPremium = bank?.insuranceAnnual
  const hasInsuranceLink = bank?.insuranceLinked && terms?.insuranceMonthly == null && annualPremium == null
  if (!summary && !bank?.grantedOn && !hasInsuranceLink && annualPremium == null && bank?.variableRate == null && terms?.interestRate == null && !terms?.startDate
    && terms?.insuranceMonthly == null && terms?.monthlyPayment == null && terms?.fileFees == null) return null

  return (
    <Card padding={5}>
      <Heading level={2}>{t('debt.terms')}</Heading>
      <MetadataList ref={measure} columns={tier === 'narrow' ? 2 : 3} className="mt-4">
        {summary && <MetadataListItem label={t('debt.borrowedAmount')}>{money.amount(summary.totalCapitalCost)}</MetadataListItem>}
        {terms?.interestRate != null && (
          <MetadataListItem label={t('debt.interestRate')}>{formatRate(terms.interestRate, locale)}</MetadataListItem>
        )}
        {bank?.variableRate != null && (
          <MetadataListItem label={t('debt.bank.variableNow')}>{formatRate(bank.variableRate, locale)}</MetadataListItem>
        )}
        {bank?.grantedOn && (
          <MetadataListItem label={t('debt.bank.grantedOn')}>{formatDate(bank.grantedOn, locale)}</MetadataListItem>
        )}
        {terms?.startDate && (
          <MetadataListItem label={t('debt.startDate')}>{formatDate(terms.startDate, locale)}</MetadataListItem>
        )}
        {!summary && terms?.monthlyPayment != null && (
          <MetadataListItem label={t('debt.monthlyPayment')}>{money.amount(terms.monthlyPayment * share)}</MetadataListItem>
        )}
        {months > 0 && <MetadataListItem label={t('debt.duration')}>{loanDuration(months, t)}</MetadataListItem>}
        {hasCosts && <MetadataListItem label={t('debt.interest')}>{money.amount(summary.totalInterestCost)}</MetadataListItem>}
        {bankPrincipal && terms?.insuranceMonthly != null && (
          <MetadataListItem label={t('debt.insuranceMonthly')}>{money.amount(summary?.monthlyInsurance ?? terms.insuranceMonthly * share)}</MetadataListItem>
        )}
        {annualPremium != null && (
          <MetadataListItem label={t('debt.bank.insuranceAnnual')}>{money.amount(annualPremium * share)}</MetadataListItem>
        )}
        {hasInsuranceLink && <MetadataListItem label={t('debt.insurance')}>{t('debt.bank.insuranceLinked')}</MetadataListItem>}
        {summary && summary.totalInsuranceCost > 0 && (
          <MetadataListItem label={t('debt.insurance')}>{money.amount(summary.totalInsuranceCost)}</MetadataListItem>
        )}
        {summary && (summary.fileFees > 0 || (bankPrincipal && terms?.fileFees != null)) && (
          <MetadataListItem label={t('debt.fileFees')}>{money.amount(summary.fileFees)}</MetadataListItem>
        )}
        {!summary && terms?.fileFees != null && (
          <MetadataListItem label={t('debt.fileFees')}>{money.amount(terms.fileFees * share)}</MetadataListItem>
        )}
        {costs.length > 1 && (
          <MetadataListItem label={t('debt.creditCost')}>
            {money.amount(costs.reduce((sum, cost) => sum + cost, 0))}
          </MetadataListItem>
        )}
        {hasCosts && <MetadataListItem label={t('debt.paidSoFar')}>{money.amount(summary.totalRepaid)}</MetadataListItem>}
        {/* A name, often long: on a row of its own rather than wrapped into a narrow column. */}
        {linked && (
          <MetadataListItem
            label={t(linked.type === 'REAL_ESTATE' ? 'debt.financedProperty' : 'debt.paidFrom')}
            className="col-span-full"
          >
            <Link href={`/accounts/${linked.id}`}>{linked.name}</Link>
          </MetadataListItem>
        )}
      </MetadataList>
    </Card>
  )
}
