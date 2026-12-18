import '@testing-library/jest-dom/vitest'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { MemoryRouter } from 'react-router'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useAppStore } from '@/stores/app-store'
import { chooseSelectorOption, openSelector } from '@/test/astryx-selector'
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

const loanChoices = {
  ...choices, canFindPaymentAccount: true, needsReview: false,
  accounts: [
    accounts[0],
    { ...accounts[1], name: 'Compte courant', type: 'CHECKING', selected: false },
    { ...accounts[2], holder: undefined },
  ],
}

vi.stubGlobal('ResizeObserver', class {
  observe() {}
  unobserve() {}
  disconnect() {}
})
Object.defineProperty(document, 'elementFromPoint', { configurable: true, value: vi.fn(() => document.body) })

function mount(data = choices, session = status) {
  get.mockImplementation(async (path: string) => ({ data: path === '/cic/status' ? session : data }))
  put.mockImplementation(async (_path: string, value: { selectedIds: string[], paymentAccounts?: Record<string, string | null> }) => ({
    data: { ...data, revision: 'v2', needsReview: false, restricted: true, accounts: data.accounts.map(a => ({
      ...a, selected: value.selectedIds.includes(a.id), ...(value.paymentAccounts && { paymentAccountId: value.paymentAccounts[a.id] ?? undefined }),
    })) },
  }))
  post.mockResolvedValue({ data: status })
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } })
  render(<MemoryRouter><QueryClientProvider client={client}><CicTab /></QueryClientProvider></MemoryRouter>)
}

describe('CIC account selection', () => {
  beforeEach(() => vi.clearAllMocks())
  afterEach(() => useAppStore.getState().setHideAmounts(false))

  it('keeps unnamed deposits separate from loans to link and identifies each loan’s controls', async () => {
    const works = { ...accounts[2], id: 'e', name: 'Prêt travaux', lastDigits: '1105', holder: undefined }
    mount({ ...loanChoices, accounts: [...loanChoices.accounts, accounts[3], works] })
    const loans = await screen.findByRole('group', { name: 'sync.cic.selection.unassignedLoans' })
    const unknown = screen.getByRole('group', { name: 'sync.cic.selection.unknown' })
    expect(within(unknown).getByRole('checkbox', { name: /LDDS/ })).toBeInTheDocument()
    expect(within(unknown).queryByRole('combobox')).not.toBeInTheDocument()
    expect(within(loans).getAllByRole('checkbox')).toHaveLength(2)
    const details = within(loans).getByRole('group', { name: /Prêt travaux.*1105/ })
    post.mockResolvedValueOnce({ data: { paymentAccountId: 'b' } })
    fireEvent.click(within(details).getByRole('button', { name: 'sync.cic.selection.lookup' }))
    await within(details).findByText('sync.cic.selection.match')
    expect(post).toHaveBeenCalledWith('/cic/loan-payment-account', { revision: 'v1', loanId: 'e' }, expect.anything())
    expect(within(details).getByRole('combobox')).toHaveTextContent('Lou Test')
    const home = within(loans).getByRole('group', { name: /Prêt immobilier.*1103/ })
    expect(within(home).getByRole('combobox')).not.toHaveTextContent('Lou Test')
    expect(put).not.toHaveBeenCalled()
  })

  it('only looks up the chosen loan and saves the suggested payer without changing the selection', async () => {
    mount(loanChoices)
    const lookup = await screen.findByRole('button', { name: 'sync.cic.selection.lookup' })
    expect(post).not.toHaveBeenCalled()
    post.mockResolvedValueOnce({ data: { paymentAccountId: 'b' } })
    fireEvent.click(lookup)
    await screen.findByText('sync.cic.selection.match')
    expect(post).toHaveBeenCalledWith('/cic/loan-payment-account', { revision: 'v1', loanId: 'c' }, expect.anything())
    expect(put).not.toHaveBeenCalled()
    expect(screen.getByRole('checkbox', { name: /Lou Test/ })).not.toBeChecked()
    expect(screen.getByRole('checkbox', { name: /Prêt immobilier/ })).toBeChecked()
    fireEvent.click(screen.getByRole('button', { name: 'sync.cic.selection.save' }))
    await waitFor(() => expect(put).toHaveBeenCalledWith('/cic/selection', { revision: 'v1', selectedIds: ['a', 'c'], paymentAccounts: { c: 'b' } }))
    const group = await screen.findByRole('group', { name: 'Lou Test' })
    await waitFor(() => expect(within(group).getByRole('checkbox', { name: /Prêt immobilier/ })).toBeChecked())
    expect(within(group).getByRole('checkbox', { name: /Lou Test/ })).toBePartiallyChecked()
    expect(post).toHaveBeenCalledTimes(1)
  })

  it('allows manual linking, cancellation and unlinking while the session is expired', async () => {
    const linked = { ...loanChoices, accounts: loanChoices.accounts.map(a => a.id === 'c' ? { ...a, paymentAccountId: 'a' } : a) }
    mount(linked, { ...status, isActive: false })
    const trigger = () => screen.getByRole('combobox', { name: /^sync\.cic\.selection\.payment/ })
    await screen.findByRole('combobox')
    expect(screen.queryByText('sync.cic.selection.lookup')).not.toBeInTheDocument()
    await chooseSelectorOption(trigger, /Lou Test.*1102/)
    fireEvent.click(screen.getByRole('button', { name: 'common.cancel' }))
    expect(trigger()).toHaveTextContent('Alex Test')
    await chooseSelectorOption(trigger, 'sync.cic.selection.unlinked')
    fireEvent.click(screen.getByRole('button', { name: 'sync.cic.selection.save' }))
    await waitFor(() => expect(put).toHaveBeenCalledWith('/cic/selection', { revision: 'v1', selectedIds: ['a', 'c'], paymentAccounts: { c: null } }))
    expect(post).not.toHaveBeenCalled()
  })

  it('keeps the previous payment choice if the bank has no reliable match or is unavailable', async () => {
    mount(loanChoices)
    const lookup = await screen.findByRole('button', { name: 'sync.cic.selection.lookup' })
    const trigger = () => screen.getByRole('combobox')
    await chooseSelectorOption(trigger, /Alex Test.*1101/)
    post.mockResolvedValueOnce({ data: { paymentAccountId: null } })
    fireEvent.click(lookup)
    await screen.findByText('sync.cic.selection.noMatch')
    expect(trigger()).toHaveTextContent('Alex Test')
    post.mockRejectedValueOnce(new Error('offline'))
    fireEvent.click(lookup)
    await screen.findByText('sync.cic.selection.lookupError')
    expect(trigger()).toHaveTextContent('Alex Test')
    expect(put).not.toHaveBeenCalled()
    expect(post).toHaveBeenCalledTimes(2)
  })

  it('keeps payment options anonymous in privacy mode', async () => {
    useAppStore.getState().setHideAmounts(true)
    mount(loanChoices)
    await screen.findByRole('combobox')
    await openSelector(() => screen.getByRole('combobox'))
    expect(document.body).not.toHaveTextContent(/Alex Test|Lou Test|110[1-4]|Prêt immobilier/)
  })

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
