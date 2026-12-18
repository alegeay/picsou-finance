import { describe, expect, it } from 'vitest'
import { contractPages, proposeTerms } from './loan-contract'

const terms = (...lines: string[]) => proposeTerms(contractPages([lines])).terms

describe('French loan offers extracted in the browser', () => {
  it('finds labelled figures and their source pages, keeping the annual rate as a ratio', () => {
    const pages = contractPages([
      ['PRÊT IMMOBILIER N° 01', 'Capital emprunté : 142\u202f300,00 EUR', 'Taux d’intérêt nominal annuel fixe : 3,125 %',
        'TAEG : 3,95 %', 'Date de début du prêt 15/05/2021'],
      ['Prêt immobilier n° 01', 'Coût mensuel de l’assurance : 26,20 €/mois', 'Mensualité (hors assurance) : 787,32 €',
        'Frais de dossier .......... 235 euros', 'Date de dernière échéance', '15/05/2041'],
    ])
    const result = proposeTerms(pages)
    expect(result.terms).toEqual({ borrowedAmount: 142300, interestRate: 0.03125, insuranceMonthly: 26.2,
      fileFees: 235, monthlyPayment: 813.52, startDate: '2021-05-15', endDate: '2041-05-15' })
    expect(result.sources.interestRate).toEqual([1])
    expect(result.sources.fileFees).toEqual([2])
    expect(JSON.stringify(pages)).not.toContain('IMMOBILIER')
  })

  it('reads the situation labels without converting one payment or the approval date into loan terms', () => {
    expect(terms('Taux débiteur (hors assurance) 2,375 % fixe', 'Montant initial 6 000 EUR',
      'Date de fin prévisionnelle 12/02/2030', 'Montant prochaine échéance 152,70 EUR',
      'Accordé le 24/09/2026', 'Assurance souscrite Assurance emprunteur associée',
      'Échéances restantes 21')).toEqual({ borrowedAmount: 6000, interestRate: 0.02375, endDate: '2030-02-12' })
    expect(terms('Taux débiteur (hors assurance) 4,25 % variable', 'TAEG 5 %')).toEqual({})
  })

  it('never invents the initial capital, a nominal rate or a monthly amount from other charges', () => {
    expect(terms('TAEG fixe : 4,25 %', 'Taux annuel effectif global 3,80 %', 'Taux de l’assurance 0,25 %',
      'Capital restant dû 36 500 EUR', 'Frais de garantie 500,00 €', "Coût total de l'assurance 3 400,00 €",
      'Assurance : 5 400,00 EUR', 'Taux nominal variable : 3,30 %', 'Mensualité hors assurance 590,20 €',
      'Mensualité 123 €', "Date de première échéance 12/12/2027", 'Date de fin 31/02/2040',
      'Frais de dossier: 3 4 5,00 €', 'Frais de dossier 90,00 CHF', 'Taux fixe 125 %',
      'Taux débiteur 3 % puis 4 %', 'Frais de dossier : -800 EUR', 'Taux débiteur : 3,5 % variable',
      "Exemple : frais de dossier 800 euros")).toEqual({})
  })

  it('accepts explicit zeros and whole payments and never adds insurance twice', () => {
    expect(terms('Montant initial du crédit 36.000,00 €', 'Taux débiteur fixe de 0,000 %', 'Assurance mensuelle : 0,00 EUR',
      'Mensualité assurance comprise : 600 EUR', 'Frais de dossier 0 €')).toEqual({
      borrowedAmount: 36000, interestRate: 0, insuranceMonthly: 0, monthlyPayment: 600, fileFees: 0,
    })
    expect(terms('Mensualité assurance incluse 350 €', 'Cotisation mensuelle d’assurance 20 €',
      'Mensualité hors assurance 330 €')).toEqual({ monthlyPayment: 350, insuranceMonthly: 20 })
    expect(terms('Mensualité assurance incluse 355 €', 'Assurance mensuelle 20 €',
      'Mensualité hors assurance 330 €')).toEqual({ insuranceMonthly: 20 })
  })

  it('does not fix a variable rate or treat a first, maximum or average premium as constant', () => {
    const result = proposeTerms(contractPages([[
      'Nature du taux : révisable', 'Taux débiteur : 3,50 %', 'Première cotisation mensuelle : 12 EUR',
      'Cotisation mensuelle maximum : 18,50 euros', 'Assurance mensuelle moyenne 16 EUR',
      'Frais de dossier offerts', 'Mensualité hors assurances : 780 EUR',
    ]]))
    expect(result.terms).toEqual({ fileFees: 0 })
    expect(result.variableInsurance).toBe(true)
    expect(terms('Pas de frais de dossier.', 'Taux d’intérêt fixe annuel de 3,15 %', 'Mensualité (assurances comprises) 599,13 euros'))
      .toEqual({ interestRate: 0.0315, fileFees: 0, monthlyPayment: 599.13 })
  })

  it('recognises grant amounts but never substitutes grant dates or total cost for contract terms', () => {
    expect(terms('Montant accordé le 3/7/2020 : 80 000,00 EUR', 'Coût total du crédit 12 604,00 €',
      'Frais de dossier (TTC) : 180,50 €', 'Prime mensuelle d’assurance emprunteur 14,25 €',
      'Montant des échéances mensuelles hors assurance 435,01 euros', 'Taux 0,25 %'))
      .toEqual({ borrowedAmount: 80000, fileFees: 180.5, insuranceMonthly: 14.25, monthlyPayment: 449.26 })
    expect(terms('Montant total du crédit : 20 000 €', 'Montant total dû : 23 800 €',
      "Montant de la cotisation mensuelle d'assurance", '30,00 euros')).toEqual({ borrowedAmount: 20000, insuranceMonthly: 30 })
  })

  it('withholds rates and premiums marked variable in a separate row', () => {
    const proposal = proposeTerms(contractPages([[
      'Taux nominal annuel 2,35 %', 'Type de taux', 'Indexé', 'Assurance mensuelle 21,00 EUR',
      'Cotisation d’assurance dégressive', 'Mensualité hors assurance 900 €', 'Frais de dossier 340 EUR',
    ]]))
    expect(proposal).toMatchObject({ variableRate: true, variableInsurance: true, terms: { fileFees: 340 } })
    expect(proposal.terms).toEqual({ fileFees: 340 })
    expect(terms('Taux nominal 3,30 %', 'Taux d’intérêt nominal variable : 3,30 %')).toEqual({})
  })

  it('separates references with a common branch prefix without retaining their numbers', () => {
    const pages = contractPages([
      ['PRÊT N° 99999 00001 9876543', 'Capital initial : 90000 €'],
      ['Prêt n° 99999 00001 9876544', 'Taux nominal 3,00 %'],
    ])
    expect(proposeTerms(pages)).toMatchObject({ multiple: true, terms: {} })
    expect(JSON.stringify(pages)).not.toContain('98765')
    expect(proposeTerms(contractPages([
      ['Numéro du prêt : 99999 00001 9876543', 'Capital initial : 90000 €'],
      ['PRÊT N° 99999000019876543', 'Taux nominal 3,00 %'],
    ])).terms).toEqual({ borrowedAmount: 90000, interestRate: 0.03 })
  })

  it('drops conflicting fees, dates and multiple insurance contributions', () => {
    expect(terms('Frais de dossier 300,00 €', 'Frais de dossier : 250 €', 'Assurance mensuelle 17,00 €',
      'Assurance mensuelle 12,00 €', 'Taux nominal 3,0555 %', 'Date de début 20/05/2031',
      'Date de fin du crédit 15/04/2008')).toEqual({ interestRate: 0.030555 })
  })

  it('refuses to combine loans, including contracts that share a rate, and lets the user isolate pages', () => {
    const pages = contractPages([
      ['Prêt n° 123456789', 'Montant du prêt : 150 000 €', 'Taux débiteur 2,8 %'],
      ['Frais de dossier 400 €'],
      ['Prêt n° 000002', 'Taux nominal 2,80 %', 'Assurance emprunteur 14,00 EUR par mois'],
    ])
    expect(JSON.stringify(pages)).not.toContain('123456789')
    expect(proposeTerms(pages)).toMatchObject({ multiple: true, terms: {} })
    expect(proposeTerms(pages.slice(0, 2)).terms).toEqual({ borrowedAmount: 150000, interestRate: 0.028, fileFees: 400 })
    expect(proposeTerms(pages.slice(2)).sources.insuranceMonthly).toEqual([3])
    expect(terms('Montant emprunté 5000 EUR', 'Taux nominal 2 %', 'Montant emprunté 9000 EUR')).toEqual({})
    expect(terms('Taux nominal 1,95 %', 'Taux nominal 3 %', 'Assurance mensuelle 40,00 €')).toEqual({})
  })
})
