import '@testing-library/jest-dom/vitest'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useAppStore } from '@/stores/app-store'
import { CicTab } from './CicTab'

const { get, put, post } = vi.hoisted(() => ({ get: vi.fn(), put: vi.fn(), post: vi.fn() }))
vi.mock('@/lib/api-client', () => ({ api: { get, post, put, delete: vi.fn() } }))
vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}))

const status = { isActive: true, canReconnect: true, syncStatus: 'SUCCESS', lastSyncCompletedAt: '2026-01-15T10:00:00Z' }
const accounts = [
  { id: 'a', name: 'Compte courant', type: 'CHECKING', holder: 'Alex Test', lastDigits: '1101', imported: true, selected: true },
  { id: 'b', name: 'Livret bleu', type: 'LIVRET_A', holder: 'Lou Test', lastDigits: '1102', imported: true, selected: true },
  { id: 'c', name: 'Prêt immobilier', type: 'LOAN', holder: 'Lou Test', lastDigits: '1103', imported: true, selected: true },
  { id: 'd', name: 'LDDS', type: 'LDDS', lastDigits: '1104', imported: false, selected: false },
]
const choices = { bank: 'CREDIT_MUTUEL', revision: 'v1', needsReview: true, restricted: true, loansIncomplete: false, accounts }

function mount(data = choices, session = status) {
  get.mockImplementation(async (path: string) => ({ data: path === '/cic/status' ? session : data }))
  put.mockImplementation(async (_path: string, value: { selectedIds: string[] }) => ({
    data: { ...data, revision: 'v2', needsReview: false, restricted: true, accounts: accounts.map(a => ({ ...a, selected: value.selectedIds.includes(a.id) })) },
  }))
  post.mockResolvedValue({ data: status })
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } })
  render(<MemoryRouter><QueryClientProvider client={client}><CicTab /></QueryClientProvider></MemoryRouter>)
}

describe('CIC account selection', () => {
  beforeEach(() => vi.clearAllMocks())
  afterEach(() => useAppStore.getState().setHideAmounts(false))

  it('can pause one holder, keep one of their accounts and save without a bank request', async () => {
    mount()
    const lou = await screen.findByRole('checkbox', { name: /Lou Test/ })
    fireEvent.click(lou)
    expect(screen.getByRole('checkbox', { name: /Prêt immobilier/ })).not.toBeChecked()
    fireEvent.click(screen.getByRole('checkbox', { name: /Livret bleu/ }))
    expect(lou).toBePartiallyChecked()
    fireEvent.click(screen.getByRole('button', { name: 'sync.cic.selection.save' }))
    await waitFor(() => expect(put).toHaveBeenCalledWith('/cic/selection', { revision: 'v1', selectedIds: ['a', 'b'] }))
    expect(post).not.toHaveBeenCalled()
  })

  it('allows local choices while the bank session has expired without starting a reconnect', async () => {
    const expired = { ...status, isActive: false, syncStatus: 'FAILED', lastSyncError: 'SESSION_EXPIRED' }
    mount(choices, expired)
    await screen.findByRole('button', { name: 'sync.cic.reconnect' })
    fireEvent.click(await screen.findByRole('checkbox', { name: /Lou Test/ }))
    fireEvent.click(screen.getByRole('checkbox', { name: /LDDS/ }))
    expect(screen.queryByRole('button', { name: 'sync.cic.selection.saveAndSync' })).not.toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: 'sync.cic.selection.save' }))
    await waitFor(() => expect(put).toHaveBeenCalledWith('/cic/selection', { revision: 'v1', selectedIds: ['a', 'd'] }))
    await waitFor(() => expect(screen.getAllByText('sync.cic.selection.paused')).toHaveLength(2))
    expect(post).not.toHaveBeenCalled()
  })

  it('only requests a fresh sync when the member chooses to import new accounts', async () => {
    mount()
    fireEvent.click(await screen.findByRole('checkbox', { name: /LDDS/ }))
    fireEvent.click(screen.getByRole('button', { name: 'sync.cic.selection.saveAndSync' }))
    await waitFor(() => expect(post).toHaveBeenCalledWith('/cic/sync'))
    expect(put).toHaveBeenCalledWith('/cic/selection', { revision: 'v1', selectedIds: ['a', 'b', 'c', 'd'] })
  })

  it('hides identifying details in privacy mode and reports an incomplete loan list', async () => {
    useAppStore.getState().setHideAmounts(true)
    mount({ ...choices, needsReview: false, loansIncomplete: true })
    await screen.findByText('sync.cic.selection.loansIncomplete')
    expect(screen.queryByText('sync.cic.syncSuccess')).not.toBeInTheDocument()
    expect(document.body).not.toHaveTextContent(/Lou Test|Alex Test|110[1-4]|Prêt immobilier/)
  })

  it('discards an outdated selection on conflict and only retries the local read', async () => {
    mount()
    put.mockRejectedValueOnce({ response: { status: 409 } })
    fireEvent.click(await screen.findByRole('checkbox', { name: /LDDS/ }))
    fireEvent.click(screen.getByRole('button', { name: 'sync.cic.selection.saveAndSync' }))
    await screen.findByText('sync.cic.selection.stale')
    expect(screen.queryAllByRole('checkbox')).toHaveLength(0)
    fireEvent.click(screen.getByRole('button', { name: 'common.retry' }))
    await waitFor(() => expect(screen.getByRole('checkbox', { name: /LDDS/ })).not.toBeChecked())
    expect(get.mock.calls.filter(([url]) => url === '/cic/selection')).toHaveLength(2)
    expect(put).toHaveBeenCalledTimes(1)
    expect(post).not.toHaveBeenCalled()
  })

  it('offers opt-in for future accounts and never claims a paused selection is synced', async () => {
    mount({ ...choices, needsReview: false, restricted: false })
    expect(await screen.findByText('sync.cic.selection.future')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('checkbox', { name: /Alex Test/ }))
    fireEvent.click(screen.getByRole('checkbox', { name: /Lou Test/ }))
    fireEvent.click(screen.getByRole('button', { name: 'sync.cic.selection.save' }))
    await waitFor(() => expect(put).toHaveBeenCalledWith('/cic/selection', { revision: 'v1', selectedIds: [] }))
    expect(await screen.findByText('sync.cic.selection.none')).toBeInTheDocument()
    expect(screen.queryByText('sync.cic.syncSuccess')).not.toBeInTheDocument()
    expect(post).not.toHaveBeenCalled()
  })

  it('keeps unsaved choices after an error and never syncs a rejected change', async () => {
    mount()
    put.mockRejectedValueOnce(new Error('offline'))
    fireEvent.click(await screen.findByRole('checkbox', { name: /LDDS/ }))
    fireEvent.click(screen.getByRole('button', { name: 'sync.cic.selection.saveAndSync' }))
    await screen.findByText('sync.cic.selection.saveError')
    expect(screen.getByRole('checkbox', { name: /LDDS/ })).toBeChecked()
    expect(post).not.toHaveBeenCalled()
  })
})
