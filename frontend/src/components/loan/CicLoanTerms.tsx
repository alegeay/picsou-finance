import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@astryxdesign/core/Button'
import { FieldStatus } from '@astryxdesign/core/FieldStatus'
import { Text } from '@astryxdesign/core/Text'
import { TextInput } from '@astryxdesign/core/TextInput'
import { proposeTerms, type ContractPage, type Evidence } from '@/features/accounts/loan-contract'
import { useCicLoanTerms } from '@/features/sync/hooks'
import { getErrorStatus } from '@/lib/errors'
import type { LoanTerms } from '@/types/api'

export type LoanFillResult = 'review' | 'unchanged' | 'differentLoan'

interface Props {
  accountId: number
  disabled: boolean
  onBusy: (busy: boolean) => void
  onFill: (terms: LoanTerms, sources: Evidence) => LoanFillResult
}

/** Each consultation is explicit. No bulk import, no persistence before the form is saved. */
export function CicLoanTerms({ accountId, disabled, onBusy, onFill }: Props) {
  const { t } = useTranslation()
  const bank = useCicLoanTerms()
  const file = useRef<HTMLInputElement>(null)
  const controller = useRef<AbortController | null>(null)
  const [message, setMessage] = useState('')
  const [error, setError] = useState('')
  const [pages, setPages] = useState<ContractPage[]>([])
  const [range, setRange] = useState('')
  const [reading, setReading] = useState(false)
  const [variableInsurance, setVariableInsurance] = useState(false)
  const [variableRate, setVariableRate] = useState(false)
  const busy = disabled || reading || bank.isPending
  useEffect(() => () => {
    controller.current?.abort()
    onBusy(false)
  }, [onBusy])

  function begin() {
    setError('')
    setMessage('')
    setPages([])
    setRange('')
    setVariableInsurance(false)
    setVariableRate(false)
    onBusy(true)
  }

  function apply(terms: LoanTerms, sources: Evidence = {}) {
    setError('')
    if (!Object.keys(terms).length) {
      // Let the member correct an empty range without choosing the file again.
      setMessage(t('debt.bank.empty'))
      return
    }
    const result = onFill(terms, sources)
    if (result === 'differentLoan') {
      setError(t('debt.bank.differentLoan'))
      return
    }
    setPages([])
    setMessage(t(result === 'review' ? 'debt.bank.review' : 'debt.bank.unchanged'))
  }

  function consult() {
    begin()
    bank.mutate(accountId, {
      onSuccess: terms => apply(terms),
      onError: err => setError(t(getErrorStatus(err) === 429 ? 'common.errors.tooManyRequests' : 'debt.bank.unavailable')),
      onSettled: () => onBusy(false),
    })
  }

  function review(selected: ContractPage[]) {
    const { multiple, terms, sources, variableInsurance, variableRate } = proposeTerms(selected)
    setMessage('')
    setVariableInsurance(!multiple && variableInsurance)
    setVariableRate(!multiple && variableRate)
    if (multiple) {
      setError(t('debt.bank.multiple'))
      return
    }
    apply(terms, sources)
  }

  function applyRange() {
    const match = /^(\d{1,3})(?:\s*[-–]\s*(\d{1,3}))?$/.exec(range.trim())
    const first = Number(match?.[1])
    const last = Number(match?.[2] ?? first)
    if (!match || first < 1 || last < first || last > pages.length) {
      setError(t('debt.bank.invalidRange'))
      return
    }
    review(pages.slice(first - 1, last))
  }

  async function choose(selected: File) {
    if (busy) return
    begin()
    const request = new AbortController()
    controller.current = request
    setReading(true)
    try {
      const { readContract } = await import('@/features/accounts/loan-pdf')
      if (request.signal.aborted) return
      const result = await readContract(selected, request.signal)
      if (request.signal.aborted) return
      if ('error' in result) {
        setError(t(`debt.bank.${result.error}`))
      } else {
        setPages(result.pages)
        review(result.pages)
      }
    } catch {
      if (!request.signal.aborted) setError(t('debt.bank.unreadable'))
    } finally {
      if (!request.signal.aborted) {
        setReading(false)
        onBusy(false)
      }
    }
  }

  return (
    <div className="flex flex-col gap-2">
      <Text weight="medium">{t('debt.bank.title')}</Text>
      <Text type="supporting" color="secondary">{t('debt.bank.local')}</Text>
      <div className="flex flex-col gap-2 sm:flex-row sm:flex-wrap">
        <Button type="button" label={t('debt.bank.pdf')} variant="secondary" isDisabled={busy}
          isLoading={reading} onClick={() => file.current?.click()} />
        <input ref={file} type="file" accept=".pdf,application/pdf" className="hidden"
          aria-label={t('debt.bank.file')} disabled={busy} onChange={event => {
            const selected = event.target.files?.[0]
            event.target.value = ''
            if (selected) void choose(selected)
          }} />
        <Button type="button" label={t('debt.bank.read')} variant="secondary" isDisabled={busy}
          isLoading={bank.isPending} onClick={consult} />
      </div>
      {error && <FieldStatus type="error" variant="detached" message={error} />}
      {pages.length > 1 && (
        <div className="flex flex-col gap-2 sm:flex-row sm:items-end">
          <TextInput label={t('debt.bank.range')} value={range} onChange={setRange} autoComplete="off" onKeyDown={event => {
            if (event.key !== 'Enter') return
            event.preventDefault()
            if (!busy) applyRange()
          }}
            placeholder={t('debt.bank.rangeExample', { total: pages.length })} />
          <Button type="button" label={t('debt.bank.applyRange')} variant="secondary" onClick={applyRange} isDisabled={busy} />
        </div>
      )}
      {message && <span role="status"><Text type="supporting">{message}</Text></span>}
      {variableRate && <Text type="supporting">{t('debt.bank.variableRate')}</Text>}
      {variableInsurance && <Text type="supporting">{t('debt.bank.variableInsurance')}</Text>}
    </div>
  )
}
