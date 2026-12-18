import { useCallback } from "react"
import { useTranslation } from "react-i18next"
import { useSearchParams } from "react-router"
import { Button } from "@astryxdesign/core/Button"
import { Text } from "@astryxdesign/core/Text"
import { toast } from "sonner"
import { useCicSelection } from "@/features/sync/hooks"
import { ConnectorNote } from "@/components/sync/ConnectorControls"
import { CicAccountSelection } from "@/components/sync/CicAccountSelection"
import { CicPanel } from "@/components/sync/CicPanel"
import { getErrorStatus } from "@/lib/errors"

/**
 * `?reconnect=1` comes from the Sync-all row of a lapsed session: the panel starts the
 * stored-credentials reconnect at once, then the flag is dropped so a reload does not
 * send another confirmation request to the phone.
 */
export function CicTab() {
  const { t } = useTranslation()
  const { selection, save, sync, connected, enabled } = useCicSelection()
  const data = enabled ? selection.data : undefined
  const [searchParams, setSearchParams] = useSearchParams()
  const autoReconnect = searchParams.get("reconnect") === "1"
  const dropReconnectFlag = useCallback(() => {
    setSearchParams(params => {
      params.delete("reconnect")
      return params
    }, { replace: true })
  }, [setSearchParams])
  const review = data?.needsReview
  const pending = data?.accounts.some(a => a.selected && !a.imported)
  const stale = getErrorStatus(save.error) === 409
  const showSuccess = !stale && !selection.isError && !data?.loansIncomplete && data?.accounts.some(a => a.selected)
  const reload = () => {
    save.reset()
    void selection.refetch()
  }
  return (
    <div className="flex max-w-2xl flex-col gap-6">
      <CicPanel
        autoReconnect={autoReconnect}
        onAutoReconnectStarted={dropReconnectFlag}
        successSummary={review || pending
          ? <ConnectorNote>{t(review ? "sync.cic.selection.review" : "sync.cic.selection.pending")}</ConnectorNote>
          : showSuccess ? undefined : false}
      />
      {enabled && (selection.isError || stale) && (
        <div className="flex flex-wrap items-center justify-between gap-2" role="alert">
          <Text>{t(stale ? "sync.cic.selection.stale" : "sync.cic.selection.loadError")}</Text>
          <Button label={t("common.retry")} variant="secondary" onClick={reload} />
        </div>
      )}
      {data && !stale && !selection.isError && data.accounts.length > 0 && (
        <CicAccountSelection
          key={data.revision}
          data={data}
          connected={connected}
          busy={save.isPending || sync.isPending || selection.isFetching}
          error={save.isError ? t("sync.cic.selection.saveError") : undefined}
          onSave={(selectedIds, syncNow, paymentAccounts) => {
            save.mutate({ revision: data.revision, selectedIds, ...(paymentAccounts && { paymentAccounts }) }, {
              onSuccess: () => {
                toast.success(t("sync.cic.selection.saved"))
                if (syncNow) sync.mutate(undefined, {
                  onError: () => toast.error(t("sync.cic.selection.syncError")),
                })
              },
            })
          }}
        />
      )}
    </div>
  )
}
