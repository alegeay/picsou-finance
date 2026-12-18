- **CIC and Crédit Mutuel sync with loans (#1330).** A separate “Crédits” table
  no longer blocks the import of current and savings balances. Picsou reads
  the remaining principal separately from the original amount and monthly
  payment. If the amount is ambiguous, it keeps the previous balance and
  warns you. Repayment suggestions ignore a RIB used to disburse the loan.
