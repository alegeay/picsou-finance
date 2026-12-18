import type { ReactNode } from "react"
import { Bank } from '@phosphor-icons/react'
import { useTranslation } from "react-i18next"
import { SidecarSessionPanel } from "@/components/sync/SidecarSessionPanel"

interface CicPanelProps {
  successSummary?: ReactNode
  onConnected?: () => void
  /** Start the stored-credentials reconnect on arrival (the Sync-all row sent the user here for it). */
  autoReconnect?: boolean
  onAutoReconnectStarted?: () => void
}

/**
 * CIC and Crédit Mutuel use the same platform for deposits and loans. The login
 * adds the choice of site to the shared panel.
 */
export function CicPanel({ onConnected, autoReconnect, onAutoReconnectStarted, successSummary }: CicPanelProps = {}) {
  const { t } = useTranslation()
  return (
    <SidecarSessionPanel
      provider="cic"
      translationPrefix="sync.cic"
      fieldIdPrefix="cic"
      loginIcon={Bank}
      extraField={{
        id: "bank",
        label: t("sync.cic.bank"),
        defaultValue: "CIC",
        // Brand names, the same in every language.
        options: [
          { value: "CIC", label: "CIC" },
          { value: "CREDIT_MUTUEL", label: "Crédit Mutuel" },
        ],
      }}
      appPush
      otpRetryable
      autoReconnect={autoReconnect}
      onAutoReconnectStarted={onAutoReconnectStarted}
      onConnected={onConnected}
      successSummary={successSummary}
    />
  )
}
