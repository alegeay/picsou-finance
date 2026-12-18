import { afterEach, describe, expect, it, vi } from 'vitest'
import { proposeTerms } from './loan-contract'
import { readContract } from './loan-pdf'

const getDocument = vi.hoisted(() => vi.fn())
vi.mock('pdfjs-dist', () => ({ getDocument, GlobalWorkerOptions: {} }))

const controller = new AbortController()
const pdf = () => new File(['%PDF-1.6'], 'loan.pdf', { type: 'application/pdf' })
const item = (str: string, x: number, y: number, width: number) => ({ str, transform: [1, 0, 0, 1, x, y], width })
function prepare(items: ReturnType<typeof item>[], numPages = 1) {
  const page = {
    getViewport: () => ({ convertToViewportPoint: (x: number, y: number) => [x, y] }),
    getTextContent: async () => ({ items }),
    cleanup: vi.fn(),
  }
  const task = { promise: Promise.resolve({ numPages, getPage: async () => page }), destroy: vi.fn(async () => {}) }
  getDocument.mockReturnValue(task)
  return { page, task }
}

afterEach(() => {
  getDocument.mockReset()
  vi.useRealTimers()
})

describe('local loan document reader', () => {
  it('reassembles amounts split between text runs and labels drawn after the values', async () => {
    const { task, page } = prepare([
      item('3,', 420, 10, 8), item('125 %', 428, 10, 22), item('Taux nominal', 20, 11, 40),
      item('180,50 €', 424, 30, 36), item('Frais de dossier', 20, 30, 50),
    ])
    const result = await readContract(pdf(), controller.signal)
    if ('error' in result) throw new Error(result.error)
    expect(proposeTerms(result.pages).terms).toEqual({ interestRate: 0.03125, fileFees: 180.5 })
    expect(getDocument.mock.calls[0][0]).toMatchObject({ data: expect.any(Uint8Array), useWorkerFetch: false })
    expect(getDocument.mock.calls[0][0]).not.toHaveProperty('url')
    expect(page.cleanup).toHaveBeenCalledOnce()
    expect(task.destroy).toHaveBeenCalledOnce()
  })

  it('rejects a disguised or oversized file before starting a worker', async () => {
    expect(await readContract(new File(['image'], 'loan.pdf'), controller.signal)).toEqual({ error: 'unreadable' })
    const large = pdf()
    Object.defineProperty(large, 'size', { value: 21 * 1024 * 1024 })
    expect(await readContract(large, controller.signal)).toEqual({ error: 'limit' })
    expect(getDocument).not.toHaveBeenCalled()
  })

  it('returns control even when a stalled worker does not answer a shutdown request', async () => {
    vi.useFakeTimers()
    const never = new Promise<never>(() => {})
    const destroy = vi.fn(() => never)
    getDocument.mockReturnValue({ promise: never, destroy })
    const done = vi.fn()
    void readContract(pdf(), controller.signal).then(done)
    await vi.advanceTimersByTimeAsync(30_001)
    expect(destroy).toHaveBeenCalledOnce()
    expect(done).toHaveBeenCalledWith({ error: 'unreadable' })
  })

  it('releases the worker even for long agreements and scans', async () => {
    const long = prepare([], 151)
    expect(await readContract(pdf(), controller.signal)).toEqual({ error: 'limit' })
    expect(long.task.destroy).toHaveBeenCalledOnce()
    const scan = prepare([])
    expect(await readContract(pdf(), controller.signal)).toEqual({ error: 'noText' })
    expect(scan.task.destroy).toHaveBeenCalledOnce()
  })
})
