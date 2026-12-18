import type { LoanTerms } from '@/types/api'

type Field = keyof LoanTerms
type Reading = { field: Field | 'net', value: number | string }
export type ContractPage = {
  page: number
  contracts: number[]
  readings: Reading[]
  variableRate: boolean
  variableInsurance: boolean
}
export type Evidence = Partial<Record<Field, number[]>>

function clean(text: string): string {
  return text.normalize('NFKD').replace(/\p{M}/gu, '').toUpperCase().replace(/’/g, "'")
    .replace(/[():]/g, ' ').replace(/\.{2,}/g, ' ').replace(/\s+/g, ' ').trim()
}

const labels = {
  borrowedAmount: /^(?:(?:MONTANT|CAPITAL) (?:EMPRUNTE|INITIAL(?: DU (?:PRET|CREDIT))?)|MONTANT (?:TOTAL )?DU (?:PRET|CREDIT)|MONTANT ACCORDE(?: LE \d{1,2}\/\d{1,2}\/\d{4})?)$/,
  interestRate: /^TAUX (?:D'INTERET(?: (?:NOMINAL|DEBITEUR))?|DEBITEUR|NOMINAL|ANNUEL NOMINAL|DU PRET|FIXE)(?: ANNUEL(?: FIXE)?| FIXE(?: ANNUEL)?)?(?: HORS ASSURANCE)?$/,
  insuranceMonthly: /^(?:ASSURANCE(?: EMPRUNTEUR)? MENSUELLE|(?:MONTANT|COUT) MENSUEL DE L'ASSURANCE(?: EMPRUNTEUR)?|(?:MONTANT DE LA )?(?:PRIME|COTISATION) (?:MENSUELLE D'ASSURANCE(?: EMPRUNTEUR)?|D'ASSURANCE MENSUELLE))$/,
  fileFees: /^(?:MONTANT DES )?FRAIS DE DOSSIER(?: TTC)?$/,
  startDate: /^DATE DE DEBUT(?: DU (?:PRET|CREDIT)| D'AMORTISSEMENT)?$/,
  endDate: /^DATE DE (?:FIN(?: DU (?:PRET|CREDIT)| DE REMBOURSEMENT| PREVISIONNELLE)?|(?:LA )?DERNIERE ECHEANCE)$/,
}
const payment = /^(?:MONTANT (?:DE LA |DES ))?(?:MENSUALITES?|ECHEANCES? MENSUELLES?) (ASSURANCES? (?:COMPRISES?|INCLUSES?)|(?:AVEC|HORS|SANS) ASSURANCES?)$/
const euros = /^(.+?) (?:DE )?(\d{1,12}|\d{1,3}(?:[ .]\d{3}){1,3})(?:,(\d{1,2}))? *(?:EUR(?:OS?)?|€)(?: *(\/ *MOIS|PAR MOIS))?$/
const rate = /^(.+?) (?:DE )?(\d{1,3})(?:[,.](\d{1,4}))? *%(?: (?:FIXE|L'AN|PAR AN))?$/
const date = /^(.+?) (\d{2})\/(\d{2})\/(\d{4})$/
const reference = /^(?:(?:PRET|CREDIT)(?: IMMOBILIER| A LA CONSOMMATION)? (?:N[°O]|NUMERO)|(?:N[°O]|NUMERO) (?:DE|DU) (?:PRET|CREDIT)) *([A-Z0-9./-]+(?: \d+)*)/
const adjustable = /^(?:(?:NATURE|TYPE) (?:DE|DU) TAUX|TAUX(?: D'INTERET)?(?: DEBITEUR| NOMINAL)?(?: ANNUEL)?) (?:VARIABLE|REVISABLE|INDEXE)\b/
const changingPremium = /\b(?:COTISATION|ASSURANCE|PRIME)S? (?:D'ASSURANCE |EMPRUNTEUR )?(?:MENSUELLES? )?(?:MAXIMUM|MAXIMALE|MOYENNE|VARIABLE|DEGRESSIVE)/

function read(line: string): Reading | undefined {
  if (/^(?:PAS DE FRAIS DE DOSSIER|FRAIS DE DOSSIER (?:OFFERTS|NEANT|AUCUN))\.?$/.test(line)) {
    return { field: 'fileFees', value: 0 }
  }
  const pct = rate.exec(line)
  if (pct && labels.interestRate.test(pct[1])) {
    const value = Number(pct[2] + (pct[3] ?? '').padEnd(4, '0')) / 1_000_000
    if (value <= 1) return { field: 'interestRate', value }
  }
  const dated = date.exec(line)
  if (dated) {
    const [, label, day, month, year] = dated
    const value = [year, month, day].join('-')
    const parsed = new Date(Date.UTC(Number(year), Number(month) - 1, Number(day)))
    if (Number(year) >= 1900 && Number(year) <= 2200 && parsed.toISOString().startsWith(value)) {
      if (labels.startDate.test(label)) return { field: 'startDate', value }
      if (labels.endDate.test(label)) return { field: 'endDate', value }
    }
  }
  const money = euros.exec(line)
  if (!money) return
  const [, label, whole, cents, monthly] = money
  // Keep exact cents until the insurance and net installment have been reconciled.
  const value = Number(whole.replace(/[ .]/g, '') + (cents ?? '').padEnd(2, '0'))
  if (!monthly && labels.fileFees.test(label)) return { field: 'fileFees', value }
  if (labels.insuranceMonthly.test(label) ||
    (monthly && /^(?:ASSURANCE(?: EMPRUNTEUR)?|COTISATION D'ASSURANCE|MONTANT DE L'ASSURANCE)$/.test(label))) {
    return { field: 'insuranceMonthly', value }
  }
  if (!value) return
  if (!monthly && labels.borrowedAmount.test(label)) return { field: 'borrowedAmount', value }
  const prefix = payment.exec(label)?.[1]
  if (prefix) return { field: /^(HORS|SANS) /.test(prefix) ? 'net' : 'monthlyPayment', value }
}

/** Retain only typed figures, page numbers and anonymous contract ordinals in the form. */
export function contractPages(pages: string[][]): ContractPage[] {
  const ordinals = new Map<string, number>()
  return pages.map((page, index) => {
    const lines = page.map(clean).filter(Boolean)
    const contracts = new Set<number>()
    const readings: Reading[] = []
    let variableRate = false
    let variableInsurance = false
    for (const [i, line] of lines.entries()) {
      if (line.length > 200) continue
      // The first group of digits may identify a branch shared by several loans.
      const id = reference.exec(line)?.[1].replaceAll(' ', '')
      if (id) {
        if (!ordinals.has(id)) ordinals.set(id, ordinals.size)
        contracts.add(ordinals.get(id)!)
      }
      const next = lines[i + 1]
      const full = next && next.length < 60 && /^(?:\d|VARIABLE|REVISABLE|INDEXE|DEGRESSIV|OFFERTS|NEANT)/.test(next)
        ? line + ' ' + next : line
      variableRate ||= adjustable.test(full)
      variableInsurance ||= changingPremium.test(full)
        || /\b(?:1RE|1ERE|PREMIERE) (?:COTISATION|PRIME) MENSUELLE/.test(full)
      const entry = read(line) ?? (full !== line ? read(full) : undefined)
      if (entry) readings.push(entry)
    }
    return { page: index + 1, contracts: [...contracts], readings, variableRate, variableInsurance }
  })
}

/** Only combine figures from the same loan. A repeated identical figure is harmless. */
export function proposeTerms(pages: ContractPage[]) {
  const terms: LoanTerms = {}
  const sources: Evidence = {}
  const readings = pages.flatMap(({ page, readings }) => readings.map(item => ({ ...item, page })))
  const values = (field: Reading['field']) => new Set(readings.filter(r => r.field === field).map(r => r.value))
  const unique = (field: Reading['field']) => {
    const found = values(field)
    return found.size === 1 ? [...found][0] : undefined
  }
  const multiple = new Set(pages.flatMap(p => p.contracts)).size > 1 ||
    values('borrowedAmount').size > 1 || values('interestRate').size > 1
  const variableInsurance = pages.some(p => p.variableInsurance) || values('insuranceMonthly').size > 1
  const variableRate = pages.some(p => p.variableRate)
  if (multiple) return { terms, sources, multiple, variableInsurance, variableRate }
  const cite = (field: Field, ...keys: Reading['field'][]) => {
    sources[field] = [...new Set(readings.filter(r => [field, ...keys].includes(r.field)).map(r => r.page))]
  }
  for (const field of ['borrowedAmount', 'interestRate', 'insuranceMonthly', 'fileFees'] as const) {
    if (field === 'insuranceMonthly' && variableInsurance) continue
    if (field === 'interestRate' && variableRate) continue
    const value = unique(field)
    if (typeof value !== 'number') continue
    terms[field] = field === 'interestRate' ? value : value / 100
    cite(field)
  }
  const whole = unique('monthlyPayment')
  const net = unique('net')
  const insurance = variableInsurance ? undefined : unique('insuranceMonthly')
  const computed = typeof net === 'number' && typeof insurance === 'number' ? net + insurance : undefined
  const total = whole ?? computed
  if (typeof total === 'number' && total > Number(insurance ?? 0) && total < 1e14 &&
    values('monthlyPayment').size <= 1 && (computed == null || computed === total)) {
    terms.monthlyPayment = total / 100
    if (whole == null) cite('monthlyPayment', 'net', 'insuranceMonthly')
    else cite('monthlyPayment')
  }
  const start = unique('startDate')
  const end = unique('endDate')
  const month = (iso: string) => Number(iso.slice(0, 4)) * 12 + Number(iso.slice(5, 7))
  const months = typeof start === 'string' && typeof end === 'string' ? month(end) - month(start) : undefined
  if (months == null || (months > 0 && months <= 1200)) {
    if (typeof start === 'string') { terms.startDate = start; cite('startDate') }
    if (typeof end === 'string') { terms.endDate = end; cite('endDate') }
  }
  return { terms, sources, multiple, variableInsurance, variableRate }
}
