// Loaded only after a member chooses a local file. No PDF, file name or text goes to an API.
import { getDocument, GlobalWorkerOptions } from 'pdfjs-dist'
import worker from 'pdfjs-dist/build/pdf.worker.min.mjs?url'
import { contractPages, type ContractPage } from './loan-contract'

GlobalWorkerOptions.workerSrc = worker

type Part = { x: number, y: number, width: number, text: string }

/** Statements often draw the label and amount in separate columns, in either reading order. */
function rows(parts: Part[]): string[] {
  const groups: Part[][] = []
  for (const part of parts.sort((a, b) => a.y - b.y)) {
    const row = groups.at(-1)
    if (row && part.y - row[0].y <= 2) row.push(part)
    else groups.push([part])
  }
  return groups.map(row => {
    let right = 0
    return row.sort((a, b) => a.x - b.x).map(({ x, width, text }) => {
      const prefix = x > right + 1 ? ' ' : ''
      right = x + width
      return prefix + text
    }).join('').trim()
  })
}

export type PdfResult = { pages: ContractPage[] } | { error: 'limit' | 'noText' | 'unreadable' }

/** Text extraction only, with bounded input and a dedicated local worker released on close. */
export async function readContract(file: File, signal: AbortSignal): Promise<PdfResult> {
  if (file.size > 20 * 1024 * 1024) return { error: 'limit' }
  const bytes = new Uint8Array(await file.arrayBuffer())
  if (String.fromCharCode(...bytes.subarray(0, 5)) !== '%PDF-') return { error: 'unreadable' }
  signal.throwIfAborted()
  const task = getDocument({
    data: bytes, disableFontFace: true, useSystemFonts: false, useWorkerFetch: false, useWasm: false,
    stopAtErrors: true, verbosity: 0,
  })
  async function extract(): Promise<PdfResult> {
    const document = await task.promise
    if (document.numPages > 150) return { error: 'limit' }
    const pages: string[][] = []
    let characters = 0
    for (let i = 1; i <= document.numPages; i++) {
      signal.throwIfAborted()
      const page = await document.getPage(i)
      const viewport = page.getViewport({ scale: 1 })
      const content = await page.getTextContent()
      const parts: Part[] = []
      for (const item of content.items) {
        if (!('str' in item) || !item.str) continue
        characters += item.str.length
        if (characters > 1_500_000 || parts.length > 25_000) return { error: 'limit' }
        const [x, y] = viewport.convertToViewportPoint(item.transform[4], item.transform[5])
        parts.push({ x, y, width: item.width, text: item.str })
      }
      pages.push(rows(parts))
      page.cleanup()
    }
    if (!pages.some(lines => lines.some(line => /\d/.test(line)))) return { error: 'noText' }
    return { pages: contractPages(pages) }
  }

  // A stuck worker might never finish its own shutdown. Leave the form usable anyway.
  let stop!: () => void
  const interrupted = new Promise<PdfResult>(resolve => { stop = () => resolve({ error: 'unreadable' }) })
  signal.addEventListener('abort', stop, { once: true })
  const timer = window.setTimeout(stop, 30_000)
  try {
    return await Promise.race([extract(), interrupted])
  } finally {
    signal.removeEventListener('abort', stop)
    window.clearTimeout(timer)
    void task.destroy().catch(() => {})
  }
}
