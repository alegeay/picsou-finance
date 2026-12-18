import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Button } from '@astryxdesign/core/Button'
import { CheckboxInput } from '@astryxdesign/core/CheckboxInput'
import { FieldStatus } from '@astryxdesign/core/FieldStatus'
import { Heading } from '@astryxdesign/core/Heading'
import { Text } from '@astryxdesign/core/Text'
import { accountTypeLabelKey } from '@/lib/constants'
import { useAppStore } from '@/stores/app-store'
import type { CicAccountChoice, CicSelection } from '@/types/api'

interface Props {
  data: CicSelection
  connected: boolean
  busy: boolean
  onSave: (ids: string[], sync: boolean) => void
  error?: string
}

/** A holder groups checkboxes, never permissions. Each bank account has its own id. */
export function CicAccountSelection({ data, connected, busy, onSave, error }: Props) {
  const { t } = useTranslation()
  const privacy = useAppStore(s => s.hideAmounts)
  const [selected, setSelected] = useState(() => new Set(data.accounts.filter(a => a.selected).map(a => a.id)))
  const groups = new Map<string, CicAccountChoice[]>()
  for (const account of data.accounts) {
    const key = account.holder?.toUpperCase() ?? ''
    if (!groups.has(key)) groups.set(key, [])
    groups.get(key)!.push(account)
  }
  const changed = data.accounts.some(a => selected.has(a.id) !== a.selected)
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
  const save = () => onSave(data.accounts.filter(a => selected.has(a.id)).map(a => a.id), importNew)

  return (
    <section className="flex flex-col gap-4 border-t border-border pt-5" aria-labelledby="cic-selection-title">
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
        {groups.has('') && (
          <Text type="supporting" color="secondary">{t('sync.cic.selection.missingHolder')}</Text>
        )}
      </div>
      <div className="flex flex-col gap-4">
        {[...groups.values()].map((rows, index) => {
          const holder = rows[0].holder
          const label = !holder ? t('sync.cic.selection.unknown')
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
                  return (
                    <li key={row.id} className="flex min-w-0 items-center justify-between gap-3 py-2">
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
              onClick={() => setSelected(new Set(data.accounts.filter(a => a.selected).map(a => a.id)))}
            />
          )}
          <Button
            label={t(importNew ? 'sync.cic.selection.saveAndSync' : 'sync.cic.selection.save')}
            variant="primary"
            isLoading={busy}
            onClick={save}
          />
        </div>
      )}
    </section>
  )
}
