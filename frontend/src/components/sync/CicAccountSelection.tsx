import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@astryxdesign/core/Button'
import { CheckboxInput } from '@astryxdesign/core/CheckboxInput'
import { FieldStatus } from '@astryxdesign/core/FieldStatus'
import { Heading } from '@astryxdesign/core/Heading'
import { Selector } from '@astryxdesign/core/Selector'
import { Text } from '@astryxdesign/core/Text'
import { useCicPaymentAccount } from '@/features/sync/hooks'
import { accountTypeLabelKey } from '@/lib/constants'
import { getErrorStatus } from '@/lib/errors'
import { useAppStore } from '@/stores/app-store'
import type { CicAccountChoice, CicSelection } from '@/types/api'

interface Props {
  data: CicSelection
  connected: boolean
  busy: boolean
  onSave: (ids: string[], sync: boolean, paymentAccounts?: Record<string, string | null>) => void
  error?: string
}

const unassignedLoans = Symbol('unassignedLoans')
const withoutBorrower = (row: CicAccountChoice) => row.type === 'LOAN' && !row.holder

/** A holder groups checkboxes, never permissions. Each bank account has its own id. */
export function CicAccountSelection({ data, connected, busy: saving, onSave, error }: Props) {
  const { t } = useTranslation()
  const privacy = useAppStore(s => s.hideAmounts)
  const [selected, setSelected] = useState(() => new Set(data.accounts.filter(a => a.selected).map(a => a.id)))
  const lookup = useCicPaymentAccount()
  const busy = saving || lookup.isPending
  const [changes, setChanges] = useState(() => new Map<string, string | null>())
  const payers = data.accounts.filter(a => a.type === 'CHECKING' && a.holder)
  const canLink = payers.length > 0 && data.accounts.some(withoutBorrower)
  // Regroup after saving, so a loan stays under the cursor while editing its payer.
  const groups = new Map<string | symbol, CicAccountChoice[]>()
  const holderFor = (row: CicAccountChoice) => row.holder ?? payers.find(a => a.id === row.paymentAccountId)?.holder
  for (const account of data.accounts) {
    const key = holderFor(account)?.toUpperCase() ?? (canLink && withoutBorrower(account) ? unassignedLoans : '')
    if (!groups.has(key)) groups.set(key, [])
    groups.get(key)!.push(account)
  }
  const options = payers.map((a, index) => ({
    value: a.id,
    label: privacy ? t('sync.cic.selection.privateAccount', { number: index + 1 })
      : [a.holder, a.lastDigits && '•• ' + a.lastDigits].filter(Boolean).join(' · '),
  }))
  const changePayment = (row: CicAccountChoice, id: string | null) => {
    setChanges(previous => {
      const next = new Map(previous)
      if (id === (row.paymentAccountId ?? null)) next.delete(row.id)
      else next.set(row.id, id)
      return next
    })
  }
  const findPayment = (row: CicAccountChoice) => {
    lookup.mutate({ revision: data.revision, loanId: row.id }, {
      onSuccess: ({ paymentAccountId }) => {
        if (paymentAccountId && payers.some(a => a.id === paymentAccountId)) changePayment(row, paymentAccountId)
      },
    })
  }
  const changed = changes.size > 0 || data.accounts.some(a => selected.has(a.id) !== a.selected)
  const importNew = connected && data.accounts.some(a => !a.imported && selected.has(a.id))
  const toggle = (rows: CicAccountChoice[], checked: boolean) => {
    setSelected(previous => {
      const next = new Set(previous)
      for (const row of rows) {
        if (checked) next.add(row.id)
        else next.delete(row.id)
      }
      return next
    })
  }
  const save = () => onSave(
    data.accounts.filter(a => selected.has(a.id)).map(a => a.id),
    importNew,
    changes.size > 0 ? Object.fromEntries(changes) : undefined,
  )
  const cancel = () => {
    setSelected(new Set(data.accounts.filter(a => a.selected).map(a => a.id)))
    setChanges(new Map())
    lookup.reset()
  }

  return (
    <section className="@container flex flex-col gap-4 border-t border-border pt-5" aria-labelledby="cic-selection-title">
      <div className="flex flex-col gap-1">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <Heading level={2} id="cic-selection-title">{t('sync.cic.selection.title')}</Heading>
          <Text type="supporting" hasTabularNumbers>
            <span aria-live="polite">
              {t('sync.cic.selection.count', { selected: selected.size, total: data.accounts.length })}
            </span>
          </Text>
        </div>
        <Text type="supporting" color="secondary">{t('sync.cic.selection.explain')}</Text>
        {!data.restricted && <Text type="supporting" color="secondary">{t('sync.cic.selection.future')}</Text>}
        {data.loansIncomplete && <Text type="supporting">{t('sync.cic.selection.loansIncomplete')}</Text>}
        {canLink && <Text type="supporting" color="secondary">{t('sync.cic.selection.explainPayment')}</Text>}
        {groups.has('') && (
          <Text type="supporting" color="secondary">{t('sync.cic.selection.missingHolder')}</Text>
        )}
      </div>
      <div className="flex flex-col gap-4">
        {[...groups].map(([key, rows], index) => {
          const holder = holderFor(rows[0])
          const unknown = key === unassignedLoans ? 'sync.cic.selection.unassignedLoans' : 'sync.cic.selection.unknown'
          const label = !holder ? t(unknown)
            : privacy ? t('sync.cic.selection.privateHolder', { number: index + 1 }) : holder
          const all = rows.every(row => selected.has(row.id))
          const some = rows.some(row => selected.has(row.id))
          return (
            <div key={rows[0].id} role="group" aria-label={label} className="flex min-w-0 flex-col gap-2 wrap-anywhere">
              {holder ? (
                <CheckboxInput
                  label={label}
                  value={all ? true : some ? 'indeterminate' : false}
                  onChange={value => toggle(rows, value)}
                  isDisabled={busy}
                />
              ) : <Text weight="semibold">{label}</Text>}
              <ul className="flex min-w-0 flex-col divide-y divide-border border-l border-border pl-4">
                {rows.map((row, i) => {
                  const type = t(accountTypeLabelKey(row.type))
                  const suffix = row.lastDigits ? ` · •• ${row.lastDigits}` : ''
                  const name = privacy ? `${type} · ${i + 1}` : row.name + suffix
                  const details = !row.selected && row.imported ? t('sync.cic.selection.paused')
                    : !row.imported ? t('sync.cic.selection.new') : undefined
                  const lookingHere = lookup.variables?.loanId === row.id
                  const linked = changes.has(row.id) ? changes.get(row.id) : row.paymentAccountId
                  return (
                    <li key={row.id} className="flex min-w-0 flex-col gap-2 py-2">
                      <div className="flex min-w-0 items-center justify-between gap-3">
                        <div className="min-w-0">
                          <CheckboxInput
                            label={name}
                            description={!privacy && row.name.toLowerCase() !== type.toLowerCase() ? type : undefined}
                            value={selected.has(row.id)}
                            onChange={value => toggle([row], value)}
                            isDisabled={busy}
                          />
                        </div>
                        {details && <Text type="supporting" color="secondary" className="shrink-0">{details}</Text>}
                      </div>
                      {canLink && withoutBorrower(row) && (
                        <div role="group" aria-label={name} className="flex min-w-0 flex-col items-start gap-2 @sm:pl-8">
                          <Selector
                            id={`cic-payment-${row.id}`}
                            label={t('sync.cic.selection.payment')}
                            options={[{ value: 'none', label: t('sync.cic.selection.unlinked') }, ...options]}
                            value={linked ?? 'none'}
                            onChange={value => {
                              lookup.reset()
                              changePayment(row, value === 'none' ? null : value)
                            }}
                            isDisabled={busy}
                            presentation="adaptive"
                            width="100%"
                          />
                          {connected && data.canFindPaymentAccount && (
                            <Button
                              label={t('sync.cic.selection.lookup')}
                              variant="secondary"
                              isDisabled={busy}
                              isLoading={lookingHere && lookup.isPending}
                              onClick={() => findPayment(row)}
                            />
                          )}
                          {lookingHere && lookup.isSuccess && (
                            <span role="status">
                              <Text type="supporting">{t(lookup.data.paymentAccountId ? 'sync.cic.selection.match' : 'sync.cic.selection.noMatch')}</Text>
                            </span>
                          )}
                          {lookingHere && lookup.isError && (
                            <FieldStatus type="error" variant="detached" message={t(
                              getErrorStatus(lookup.error) === 409 ? 'sync.cic.selection.stale' : 'sync.cic.selection.lookupError',
                            )} />
                          )}
                        </div>
                      )}
                    </li>
                  )
                })}
              </ul>
            </div>
          )
        })}
      </div>
      {selected.size === 0 && <Text type="supporting">{t('sync.cic.selection.none')}</Text>}
      {error && <FieldStatus type="error" variant="detached" message={error} />}
      {(changed || data.needsReview || !data.restricted || importNew) && (
        <div className="flex flex-wrap items-center justify-end gap-2">
          {changed && (
            <Button
              label={t('common.cancel')}
              variant="secondary"
              isDisabled={busy}
              onClick={cancel}
            />
          )}
          <Button
            label={t(importNew ? 'sync.cic.selection.saveAndSync' : 'sync.cic.selection.save')}
            variant="primary"
            isLoading={saving}
            isDisabled={lookup.isPending}
            onClick={save}
          />
        </div>
      )}
    </section>
  )
}
