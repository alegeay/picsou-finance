- **CIC and Crédit Mutuel sync with loans (#1330).** A separate “Crédits” table
  no longer blocks the import of current and savings balances. The connector
  skips loans and still rejects unknown categories containing balances.
