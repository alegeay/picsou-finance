import '@testing-library/jest-dom/vitest'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { AccountForm, type AccountFormData } from '@/components/shared/AccountForm'
import { useAppStore } from '@/stores/app-store'
import { contractPages } from '@/features/accounts/loan-contract'

const { post, get } = vi.hoisted(() => ({ post: vi.fn(), get: vi.fn().mockResolvedValue({ data: [] }) }))
const readContract = vi.hoisted(() => vi.fn())
vi.mock('@/features/accounts/loan-pdf', () => ({ readContract }))
vi.mock('@/lib/api-client', () => ({ api: { post, get } }))
vi.mock('@/features/budget/hooks', () => ({ useBudgetSettings: () => ({ data: { logoFetchEnabled: false } }) }))
vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: 'fr', resolvedLanguage: 'fr' } }),
}))

function deferred() {
  let resolve!: (value: { data: unknown }) => void
  const promise = new Promise<{ data: unknown }>(done => { resolve = done })
  return { promise, resolve }
}

function edit(values?: Partial<AccountFormData>) {
  const save = vi.fn()
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const form = (id: number) => (
    <QueryClientProvider client={client}>
      <AccountForm
        key={id}
        open
        cicLoanId={id}
        onOpenChange={vi.fn()}
        onSubmit={save}
        defaultValues={{ name: 'Crédit', type: 'LOAN', currentBalance: 8500, isManual: false, currency: 'EUR', ...values }}
      />
    </QueryClientProvider>
  )
  const { rerender } = render(form(17))
  return { save, switchLoan: () => rerender(form(18)) }
}

const read = () => fireEvent.click(screen.getByRole('button', { name: 'debt.bank.read' }))
const submit = () => fireEvent.submit(screen.getByLabelText('accounts.accountName').closest('form')!)
const field = (name: string) => screen.getByLabelText(new RegExp('debt\\.' + name))
const choosePdf = () => fireEvent.change(screen.getByLabelText('debt.bank.file'), {
  target: { files: [new File(['Test'], 'private.pdf', { type: 'application/pdf' })] },
})

afterEach(() => {
  post.mockReset()
  get.mockClear()
  readContract.mockReset()
  useAppStore.setState({ hideAmounts: false })
})

describe('CIC loan terms in the edit form', () => {
  it('lets the owner edit the lender label without looking up institutions', async () => {
    const { save } = edit({ provider: 'Crédit Mutuel', borrowedAmount: 12000 })
    fireEvent.change(field('lenderName'), { target: { value: 'Caisse locale' } })
    submit()
    await waitFor(() => expect(save).toHaveBeenCalledOnce())
    expect(save.mock.calls[0][0].provider).toBe('Caisse locale')
    expect(get).not.toHaveBeenCalled()
    expect(post).not.toHaveBeenCalled()
  })

  it('fills only missing values on demand, in local notation, and saves only after review', async () => {
    const { save } = edit({ fileFees: 0, borrowedAmount: 11000, linkedAccountId: 71 })
    expect(post).not.toHaveBeenCalled()
    const pending = deferred()
    post.mockReturnValue(pending.promise)
    read()
    await waitFor(() => expect(post).toHaveBeenCalledWith('/cic/loan-terms', { accountId: 17 }, expect.anything()))
    fireEvent.change(field('insuranceMonthly'), { target: { value: '12,30' } })
    submit()
    pending.resolve({ data: { borrowedAmount: 12000, interestRate: 0.03125, insuranceMonthly: 14.5, fileFees: 300,
      monthlyPayment: 650.25, startDate: '2021-06-15', endDate: '2041-06-15' } })
    expect(await screen.findByText('debt.bank.review')).toBeInTheDocument()
    expect(field('bank.nominal')).toHaveValue('3,125')
    expect(field('bank.wholePayment')).toHaveValue('650,25')
    expect(field('fileFees')).toHaveValue('0')
    expect(save).not.toHaveBeenCalled()
    fireEvent.change(field('bank.wholePayment'), { target: { value: '641,50' } })
    submit()
    await waitFor(() => expect(save).toHaveBeenCalledOnce())
    expect(save.mock.calls[0][0]).toMatchObject({
      type: 'LOAN', isManual: false, currentBalance: 8500, borrowedAmount: 11000, linkedAccountId: 71,
      interestRatePct: 3.125, fileFees: 0, insuranceMonthly: 12.30, monthlyPayment: 641.5,
      startDate: '2021-06-15', endDate: '2041-06-15',
    })
  })

  it('asks for the original amount before saving a partial read and keeps explicit zeros', async () => {
    const { save } = edit()
    expect(screen.queryByText('debt.bank.needAmount')).not.toBeInTheDocument()
    post.mockResolvedValue({ data: { interestRate: 0, insuranceMonthly: 0, fileFees: 80.4 } })
    read()
    await screen.findByText('debt.bank.review')
    expect(field('borrowedAmount')).toHaveValue('')
    expect(screen.getByText('debt.bank.needAmount')).toBeInTheDocument()
    submit()
    await waitFor(() => expect(field('borrowedAmount')).toHaveAttribute('aria-invalid', 'true'))
    expect(save).not.toHaveBeenCalled()
    fireEvent.change(field('borrowedAmount'), { target: { value: '13000' } })
    submit()
    await waitFor(() => expect(save).toHaveBeenCalledOnce())
    expect(save.mock.calls[0][0]).toMatchObject({ borrowedAmount: 13000, interestRatePct: 0, insuranceMonthly: 0, fileFees: 80.4 })
  })

  it('does not silently drop a custom lender before there is a debt record', async () => {
    const { save } = edit({ provider: 'Crédit Mutuel' })
    fireEvent.change(field('lenderName'), { target: { value: 'Caisse locale' } })
    submit()
    await waitFor(() => expect(field('borrowedAmount')).toHaveAttribute('aria-invalid', 'true'))
    expect(save).not.toHaveBeenCalled()
  })

  it('keeps edits on an unavailable or empty response and ignores a late reply for another loan', async () => {
    const { switchLoan } = edit({ interestRatePct: 2.85 })
    post.mockRejectedValueOnce(new Error('private upstream text')).mockResolvedValueOnce({ data: {} })
    read()
    await screen.findByText('debt.bank.unavailable')
    expect(screen.queryByText(/private upstream/)).not.toBeInTheDocument()
    read()
    await screen.findByText('debt.bank.empty')
    expect(field('bank.nominal')).toHaveValue('2,85')
    const pending = deferred()
    post.mockReturnValueOnce(pending.promise)
    read()
    await waitFor(() => expect(post).toHaveBeenCalledTimes(3))
    switchLoan()
    pending.resolve({ data: { borrowedAmount: 17000 } })
    await waitFor(() => expect(field('borrowedAmount')).toHaveValue(''))
    expect(screen.queryByText('debt.bank.review')).not.toBeInTheDocument()
  })

  it('keeps a PDF on the device, lets the user isolate one contract and cites the page', async () => {
    const { save } = edit({ fileFees: 150 })
    readContract.mockResolvedValue({ pages: contractPages([
      ['Montant du prêt 70000 EUR', 'Taux nominal 3,50 %'],
      ['Montant du prêt 90000 EUR', 'Taux nominal 2,35 %', 'Frais de dossier 350 EUR', 'Cotisation mensuelle maximum 40 EUR'],
      ['Mentions légales'],
    ]) })
    choosePdf()
    await screen.findByText('debt.bank.multiple')
    expect(field('borrowedAmount')).toHaveValue('')
    fireEvent.change(screen.getByLabelText('debt.bank.range'), { target: { value: '3-4' } })
    fireEvent.click(screen.getByRole('button', { name: 'debt.bank.applyRange' }))
    await screen.findByText('debt.bank.invalidRange')
    fireEvent.change(screen.getByLabelText('debt.bank.range'), { target: { value: '3' } })
    fireEvent.click(screen.getByRole('button', { name: 'debt.bank.applyRange' }))
    await screen.findByText('debt.bank.empty')
    fireEvent.change(screen.getByLabelText('debt.bank.range'), { target: { value: '2' } })
    expect(fireEvent.keyDown(screen.getByLabelText('debt.bank.range'), { key: 'Enter' })).toBe(false)
    await screen.findByText('debt.bank.review')
    expect(field('borrowedAmount')).toHaveValue('90000')
    expect(field('bank.nominal')).toHaveValue('2,35')
    expect(field('fileFees')).toHaveValue('150')
    expect(screen.getAllByText('debt.bank.source')).toHaveLength(2)
    expect(screen.getByText('debt.bank.variableInsurance')).toBeInTheDocument()
    expect(screen.queryByText('debt.bank.empty')).not.toBeInTheDocument()
    expect(field('insuranceMonthly')).toHaveValue('')
    expect(screen.queryByText('private.pdf')).not.toBeInTheDocument()
    expect(get).not.toHaveBeenCalled()
    expect(post).not.toHaveBeenCalled()
    expect(save).not.toHaveBeenCalled()
  })

  it('flags a different original amount before using a PDF from another loan', async () => {
    const { save } = edit({ borrowedAmount: 9500, currentBalance: 8500 })
    readContract.mockResolvedValue({ pages: contractPages([
      ['Montant du prêt 8500 EUR', 'Taux nominal 2,35 %', 'Frais de dossier 340 EUR'],
    ]) })
    choosePdf()
    const dialog = within(screen.getByRole('dialog'))
    await dialog.findByText('debt.bank.differentLoan')
    expect(field('borrowedAmount')).toHaveValue('9500')
    expect(field('bank.nominal')).toHaveValue('')
    expect(field('fileFees')).toHaveValue('')
    expect(save).not.toHaveBeenCalled()
    readContract.mockResolvedValue({ pages: contractPages([
      ['Montant du prêt 9 500,00 EUR', 'Frais de dossier 190 EUR'],
    ]) })
    choosePdf()
    await screen.findByText('debt.bank.review')
    expect(field('fileFees')).toHaveValue('190')
    expect(dialog.queryByText('debt.bank.differentLoan')).not.toBeInTheDocument()
    expect(post).not.toHaveBeenCalled()
  })

  it('explains why a variable rate stays empty', async () => {
    edit()
    readContract.mockResolvedValue({ pages: contractPages([['Taux débiteur 3 %', 'Type de taux : variable', 'Frais de dossier 75 EUR']]) })
    choosePdf()
    await screen.findByText('debt.bank.variableRate')
    expect(field('bank.nominal')).toHaveValue('')
    expect(field('fileFees')).toHaveValue('75')
  })

  it.each(['limit', 'noText', 'unreadable'])('reports %s without network or log details', async error => {
    edit({ insuranceMonthly: 11.2 })
    readContract.mockResolvedValue({ error })
    choosePdf()
    await screen.findByText('debt.bank.' + error)
    expect(field('insuranceMonthly')).toHaveValue('11,2')
    expect(post).not.toHaveBeenCalled()
  })

  it('does not request new amounts in privacy mode', () => {
    useAppStore.setState({ hideAmounts: true })
    edit()
    expect(screen.queryByText('debt.bank.read')).not.toBeInTheDocument()
    expect(screen.queryByLabelText('debt.bank.file')).not.toBeInTheDocument()
    expect(post).not.toHaveBeenCalled()
  })
})
