# Feature: CIC and Crédit Mutuel online banking, delegated accounts and loans

> Last updated: 2026-12-18

## Context

Enable Banking can return a CIC current account while missing savings accounts such as a
Livret A, LDDS or PEL. Picsou reads current and savings balances directly from the CIC or
Crédit Mutuel customer site. Native sync also reads outstanding principal and available
terms for selected loans. It imports no transaction history.
One login can include accounts held by other people under a delegation.

## Choosing accounts

Open **CIC / Crédit Mutuel** on `/sync?tab=cic`. On upgrade, the member can already
pause previously imported accounts using their names and last four digits. The next
successful sync adds any available holder labels and discovers loans.

- Each named holder has a checkbox that selects or clears their group. Members can
  then choose individual accounts. Accounts with no known holder start ungrouped.
  Privacy mode masks holder names, account names and digits, including repayment choices.
- On a first read with several holder labels, new accounts wait for review. A mixture
  of named and unnamed rows also requires review. Previously imported accounts stay
  selected until the member changes them. A single group syncs automatically until the
  member saves a selection. From then on, each new account requires explicit approval.
- Saving hides excluded accounts from net worth and stops their balance updates and
  closure snapshots, including during scheduled syncs. Their history is retained.
  Reselecting them restores their previous visibility. The ordinary
  [visibility setting](account-visibility.md) on its own still allows updates.
- The bank serves the entire overview in one response. Picsou applies the selection
  locally and never requests a separate statement for a paused account. Saving a
  selection alone makes no bank request. When adding a new account with a live session,
  **Save and sync** explicitly requests a fresh overview after saving. Otherwise the
  balance arrives on the next successful sync.

### Loans without a named borrower

When at least one current account has a named holder, **Unlinked loans** appears
separately from deposits with no known holder. Each loan has its own
**Repayment account** selector, which also works offline. **Look up at bank**
asks the native connector for a suggestion using the active session. It reads a fresh
overview and opens only the chosen loan's consultation link on the same bank.
The link must identify a single account (`webid` or `rib`) on an allowed path.
This lookup never submits a form or starts a new login. Ordinary and scheduled syncs
can read selected loans for terms. They leave repayment links and groupings untouched.

The reader checks the full branch and account number in an explicitly labelled debit
field. A generic RIB or French IBAN on a loan page needs a repayment heading in
the same table. A capital disbursement account alone cannot identify the payer.
An unreadable amount on a different, fully identified loan does not prevent lookup.
A missing, masked or repeated loan number prevents an uncertain lookup.
The reader validates check digits when supplied. A masked number,
conflicting references, a savings account or an unavailable page leave the choice
unchanged. The last four digits are display hints only. The bank's detail URL and
repayment reference stay in memory for this request.

Review the proposal and save. Picsou groups the loan with the payer's accounts.
The payer may differ from the borrower. Linking leaves all checkboxes and balances
as they were. Clear the link by choosing **Not specified**. A bank-provided borrower
takes precedence if one appears later. The catalogue refreshes the payer's identity
from the overview even when its balance is paused. A removed or ineligible payer
clears the link.

### Completing loan terms

Native sync automatically completes empty fields on new and existing selected loans.
It uses the same overview and session as the balances. The product name does not need
to match a list. A delegated connection keeps its existing choices. It waits for the
member to select new loans. The catalogue is checked again inside the import transaction.
Already entered amounts, including zero, dates and links are preserved.

Only the native listing receives a loan scope. For each eligible row it can consult
one same-site title link. Ambiguous numbers, repeated targets, actions, redirects,
mismatched contract references or conflicting principal amounts prevent enrichment.
Each loan gets up to five seconds including insurance, with a shared 20-second budget
inside the listing timeout. Failure leaves the other loans and balance import independent.
The older HTTP sidecar keeps its balance-only request and response format.

When a loan identifies the associated borrower insurance, a direct link to the same bank's
[policy consultation](https://gitlab.com/woob/woob/-/blob/master/modules/creditmutuel/browser.py#L202)
can supply a single premium and its [frequency](https://gitlab.com/woob/woob/-/blob/master/modules/creditmutuel/pages.py#L1503-1542).
The reader uses GET only. It never submits a policy selector, follows a redirect, downloads
a PDF or saves a policy reference. A plain link cannot supply a monthly cost.

For missing terms, the owner can choose **Edit** and then **Read PDF agreement**.
The [loan form](loans.md#contract-terms-for-synced-loans) shows the page numbers beside
suggestions. The file stays in the browser. **Fill from the bank** is a separate,
optional consultation if the bank shows these terms on the loan detail page.
These two optional actions fill empty fields for review. **Save** records those edits.

`POST /api/cic/loan-terms` accepts only `{accountId}` with the local account ID.
It requires an imported, selected EUR loan of the authenticated member at the connected
site, a native connector and an active session with no pending sync. The same
consultation safeguards as for a repayment account apply, including a fresh overview
and a single bank-supplied link. This action works with or without a named borrower.
After the read, the server checks the session, catalogue revision and selected loan
again. It returns only the recognised amounts, annual nominal rate as a ratio and
ISO dates. An empty proposal is `{}`. The response omits loan numbers, names and URLs.

### Storage and API

`GET /api/cic/selection` returns the current member's choices for the connected site,
a revision, and the `needsReview`, `restricted`, `loansIncomplete` and `canFindPaymentAccount`
flags. The response uses local choice IDs and account suffixes. It omits balances and
bank IDs. `POST /api/cic/loan-payment-account` takes `{revision, loanId}` and returns
`{paymentAccountId}` with a local ID or `null`. The server verifies the revision both
before and after the lookup. It accepts no client-provided bank link.

`PUT /api/cic/selection` accepts `{revision, selectedIds}` plus an optional `paymentAccounts`
map from loan choice ID to current account choice ID. Unmentioned links are preserved.
A `null` entry removes one link. An empty list of selected IDs pauses all
accounts. A stale revision returns 409. Unknown or repeated IDs return 400.
Both writes and sync commits take the session lock, so a change made during the
bank request applies to that import. Changing bank or member cannot transfer a choice.

PostgreSQL V173 and SQLite V20 add `cic_account_selection`, keyed by member and bank.
Its encrypted catalogue holds account identities, display labels, consent, prior
visibility, review state, optional repayment links and the last loan observations.
The account detail response includes optional `loanSituation` for the owner of the
selected loan only. The selection API omits these observations. Balances and recorded
debt terms stay in the ledger. The catalogue survives
session renewal and disconnection. A corrupt catalogue fails the import. Soft-deleted
accounts stay excluded. Proposed accounts disappear if a complete listing for their
category no longer includes them.

## Deployment and upgrades

`CIC_AUTH_URL` defaults to `native://cic-auth` in production and development. Docker,
Helm and Desktop use the same Rust connector, even with `APP_NATIVE_SIDECARS=false`.
No separate service, Compose profile or sidecar key is needed for either bank.

Remove the `cic` profile and any URL pointing at the removed service. An explicit
`CIC_AUTH_URL` still takes precedence if you run a compatible sidecar yourself. The
session format is unchanged. The native connector reads the existing encrypted cookie
jar and uses the stored bank for unattended re-login. A bank may still require a new
confirmation. Employee savings (`cmes-auth`) has a separate session and still uses
`services/base/euro_information` when deployed as a Python container.

## How it works

- **Native connector** (`backend-rs/src/native_sidecars/cic.rs`) shares the
  Euro-Information login and session client (`euro_info.rs`) with native CMES.
  CIC and Crédit Mutuel share an account parser and have separate `Site` configurations.
  The connector submits `bloc_ident` on `/fr/authentification.html`. The second factor
  on `/fr/banque/validation.aspx` is either a mobile confirmation (polled on
  `/fr/banque/async/otp/SOSD_OTP_GetTransactionState.htm`, woob's documented path, when the page
  script names none) or an SMS code posted with the form's `_FID_CheckOrDeliverBackup` button. On
  re-login the previous session's whole cookie jar is replayed, as woob does. The "Gestion des pouvoirs"
  notice is postponed with its `_FID_DoStopPaciAndRemind` button, as woob does.
- **Accounts**: `/fr/banque/comptes-et-contrats.html`, one `table.ei_comptescontrats` per category,
  captioned "Liste des comptes liés à la catégorie : …". "Comptes courants" rows are `CHECKING`;
  "Livrets et comptes d'épargne" rows are typed from their label (Livret A, LDDS, LEP, Livret Jeune,
  PEL, CEL, else `SAVINGS`). Product labels ignore accents and typographic apostrophes. Category
  names accept straight and typographic apostrophes.
  The native connector recognizes the exact category "Crédits" after HTML decoding
  and case normalization. It requires one product title and one readable loan number.
  When several amounts appear, the reader matches the outstanding principal heading
  (for example `Capital restant dû` or `CRD`) to the corresponding euro amount.
  The row and heading must align. On narrow layouts a cell's own label can identify
  the amount. Unknown, contradictory or repeated balance headings are ambiguous.
  An unlabelled overview must have a single marked euro amount in an unambiguous
  `ei_sdsf_solde` cell. Payments, initial and disbursed amounts,
  limits and available credit cannot substitute for the remaining debt. Revolving credit
  needs an explicit outstanding debt label even when it has a single balance.
  A skipped row sets `loansIncomplete` and withholds `LOAN`
  from `categoriesRead` so a missing loan keeps its previous balance. A nested table,
  a second caption or account data outside a complete row fails the whole page.
  A single unambiguous `nowrap` or `ei_sdsf_titulaire` span between the product
  and the number supplies the optional holder. It is a display hint. The selection
  matches accounts by external ID, even if a label changes.
  Other categories are skipped only when their rows contain no account-number markers
  or balance data. A product title alone, such as "Vos contrats et nos offres", can be a
  contract or offer link without a balance, including when accompanied by an empty `ei_sdsf_solde` cell.
  An actual `doux` account-number
  marker or any visible non-whitespace text in an `ei_sdsf_solde` element fails closed, including
  bare numeric balances without a currency. Product-title text requires decimal punctuation,
  a currency symbol, or a whole number with grouped thousands (at least four digits) to count as
  money. A name such as "Contrat 2024 USD" is not a balance, while nested text such as
  "1 234 EUR" or "1 234,56 EUR" is. Amount markers
  still count even inside titles. Balance elements can be cells, spans, divs, or other
  containers. Unbalanced title markup cannot suppress balances in following cells;
  an unterminated title is also scanned for whole-number balances, even if an enclosing end tag
  or a new `td` or `th` implicitly closes it. Empty balance cells remain
  account markers in supported
  tables and unrecognized table or row blocks, preserving strict completeness checks.
  An unnamed or unrecognized table with a balance fails the whole page. Its error names the
  normalized category, truncated to 60 characters. Skipped-category log entries use the same
  60-character limit. Product titles are omitted because they
  can contain holder names and balances that must stay out of logs. Balance
  detection collects element class tokens, balance-element text, and text with and without
  titles in one HTML parse per fragment. Unknown rows also fail on visible French decimal
  amounts (a comma and two decimal digits) or a numeric amount followed by the whole currency
  word `euro` or `euros` (case-insensitive) outside the title,
  even without a currency symbol or balance class. Other plain-text money requires an uppercase ISO currency code
  (except `EUR`, which remains case-insensitive) or a `€`, `$`, or `£` symbol on either side of the amount,
  including whole-number amounts. Numeric runs are tokenized once so long text without a
  currency does not trigger quadratic regex retries.
  Balance-free offer text such as "Découvrez nos offres en Europe" or "Montants en euros"
  remains skippable; `1 EURO` and `1 234,56 euros` still fail closed.
  Explicit percentages such as "À partir de 2,99 % TAEG" or "Taux annuel : 3,50 %"
  are excluded only from the bare-decimal fallback, with or without whitespace before `%`.
  Account markers, populated balance elements, currency amounts, and other bare monetary
  decimals in the same row still fail closed, including a balance before a percentage.
  The percentage exclusion applies to each decimal token, even when text from separate cells
  joins into one numeric run.
  Outside supported contract tables, the ambiguous currency prefixes `TOP`, `ALL`, and `SOS`
  require decimal punctuation or at least four digits in the amount. Uppercase prose such as
  `TOP 3`, `ALL 4 YOU`, or `SOS 112` therefore preserves the accounts in layout tables,
  unknown-category captions, and offer subtitles. Other recognized currency prefixes count
  even for small whole-number balances such as `EUR 0`, `EUR 12`, `eur 999`, and `USD 500`.
  Number-first amounts and currency symbols still fail closed, as do decimal amounts such as
  `EUR 12,34` and larger whole-number balances such as `ARS 2026` or `EUR 1 234`.
  Supported contract tables retain strict whole-number prefix detection. Class-marked account
  numbers, amounts, and nonempty balance elements fail closed regardless of these text rules.
  Arbitrary visible text outside a title remains allowed so help text does not block imports.
  Alphabetic currency prefixes must be whole words, so a date such as `31 mars 2026`
  in a layout table is not mistaken for an `ARS` balance. Lowercase words such as
  `ils`, `top`, `mur`, or `all` are not currency tokens. A number immediately
  followed by a unit, as in `SOS 24h/24`, is not a balance.
  Alphabetic currency tokens must belong to the local ISO 4217 code set, taken from
  [SIX List One](https://www.six-group.com/dam/download/financial-information/data-center/iso-currrency/lists/list-one.xml)
  published on 2026-09-17. Ordinary text such as `© 2026 CIC` does not count as money. Scanning
  continues after nonmonetary text, so a later visible balance still fails the page.
  An HTML parser identifies comments and script and style bodies before table discovery and
  marker detection, preserving the remaining source markup. A fake `<script>` or `<style>`
  opening inside a comment or quoted attribute cannot consume visible contract tables up to
  a later closing tag. Account parsing and category discovery use the same preprocessing. JavaScript
  replacement strings such as `"$1"`, `"$1$2"`, and `"$1 $2"`, CSS selectors, and markup inside these
  bodies cannot be mistaken for accounts or balances. Account titles, account numbers, and balances
  are detected in leftover `<table>` or `<tr>` blocks through parsed element class tokens. Marker
  names in text, unrelated attributes, partial class names, or comments do not count as element classes.
  Plain-text balances are read from parsed HTML text nodes, excluding comments, attribute values,
  and script and style bodies. A `>` inside a quoted attribute cannot expose a hidden amount as text.
  Visible balances and actual account markers in those leftover table or row blocks still fail
  the page. Summary amounts, promotions, and grey-text (`doux`) elements outside tables or rows
  are ignored, as are unrelated tables without account data.
  Before certifying `snapshotComplete`, the page must end with an explicit `</html>` tag and
  every recognized contract table must have a closing tag, even an empty one. Account data
  outside a complete row within a contract table also fails with `UPSTREAM_FORMAT_CHANGED`.
  Cuts between tables, inside table openings, or within account rows cannot certify a partial
  snapshot. Current and savings accounts require exactly one title, number, and readable euro balance
  per account row, including when only a title remains. A missing row end cannot merge two accounts
  into one. Header and action rows without account or balance markers
  are skipped. A complete checking-only page remains valid.
  `/accounts/listing` returns the accounts and `categoriesRead` (`CHECKING` / `SAVINGS` / `LOAN`),
  distinguishing a present empty table from a missing category. This evidence is returned only
  after parsing succeeds. Both account endpoints collect categories during account validation,
  preprocessing the full page once instead of parsing it again for category discovery.
  `/accounts` keeps its existing bare-list response for older backends.
  Deposits retain `cic_<account number digits>`. Loans use `cic_loan_<account number digits>`
  to avoid collisions. Their [outstanding balance](loans.md) is stored positive and deducted
  once from net worth. No rate, payment, dates or amortization schedule are inferred.
- **Backend** (`backend-rs/src/connectors/cic/mod.rs`) serves `/api/cic/*`, stores
  encrypted credentials and imports balance snapshots under the daily source `cic`.
  Migration V121 created `cic_session` and V142 folded it into `sidecar_session`.
  `/auth/initiate` and `/auth/reconnect` share 5 password checks per IP per 15 min; `/auth/complete`
  has its own 10, so retyped SMS codes do not use them up. An account a complete fetch no longer
  lists is closed at zero (balance 0, zero snapshot), not soft-deleted, so it can come back; only
  when its table (current, savings or loan) was completely read and it is selected.
  `/accounts/listing` answers `{accounts, categoriesRead, loansIncomplete}`.
  `categoriesRead` names the in-scope tables that the connector could fully read, an
  empty one included: closing the last livret leaves an empty savings table and closes the account,
  while a table missing from the page leaves its accounts as they were. Page validation completes
  before `/accounts/listing` reports any accounts or categories. A structurally incomplete page
  returns `UPSTREAM_FORMAT_CHANGED` without a partial listing. `/accounts` still serves
  the bare list for backends that predate it, and the adapter falls back to that list when an older
  sidecar answers 404 on `/accounts/listing`; without the tables, a category counts as read when
  another account of it came back.
  Savings labels are typed with accents and typographic apostrophes folded.
- **Frontend**: `CicPanel` (`SidecarSessionPanel` + app push / SMS), tab `cic` on `/sync`. While
  the user approves the push in the CIC app, iOS drops Safari's pending `/auth/complete` request; the
  backend finishes regardless: `http::finish_login_completions` runs the completion as its own task,
  since axum drops a handler whose client left. A
  completion lost without an answer (network error, 502/504) keeps the waiting card and polls the
  session status for up to 150 s instead of reporting a failure.

## Crédit Mutuel

Crédit Mutuel's customer site (`www.creditmutuel.fr`) is the same platform as CIC's on another
host: same login form, same second factor, same accounts page. The connector serves both, and the
login says which site it is for.

- **Login**: `POST /api/cic/auth/initiate` takes an optional `bank`, `CIC` (the default) or
  `CREDIT_MUTUEL`, by its exact name; another value is refused (422) before the login budget and
  the sidecar. `CicPanel` adds the choice to the login form (`sync.cic.bank`).
- **Stored with the credentials**: the encrypted credentials are `{login, password}` for CIC, as
  before, and `{login, password, bank: "CREDIT_MUTUEL"}` for Crédit Mutuel. No schema change. A
  reconnection and the unattended re-login of a sync read the site there, so stored credentials
  only ever go back to the site they were typed for; credentials naming another site are
  unreadable: nothing is sent, and a sync of that session fails with `SESSION_EXPIRED`. A session
  without stored credentials reads as CIC. A login at one site does not replay the session stored
  for the other.
- **Site selection** applies to `/initiate`, `/complete`, `/accounts/listing`, `/accounts/loan-payment` and `/accounts/loan-terms`.
  Requests for Crédit Mutuel include `bank: "CREDIT_MUTUEL"`. CIC requests omit `bank`.
  Each site has a separate client and pending second factors. A confirmation started at one site
  cannot be completed at the other. Tests override the hosts with `CIC_BASE_URL` and
  `CREDIT_MUTUEL_BASE_URL`.
- **Accounts**: a `LIVRET BLEU`, the name Crédit Mutuel gives its Livret A, is typed `LIVRET_A`.
  `account.provider` is `Crédit Mutuel`, which also names the connection
  (`connectionLabel`); the external id keeps the connector's `cic_` prefix. A sync only closes unlisted accounts of its own site: accounts imported from the
  other site by an earlier connection are left as they were. A number already associated with
  the other site fails the import with `INVALID_DATA` to protect its history. The provider is the only record
  of an account's site, so editing a synced `cic_` account keeps it, unless the edit converts the
  account to an SCPI or a peer loan. An unlisted account relabelled before that rule is closed once
  its provider is set back to the site's name; one labelled with the other site's name cannot be set
  back, and is deleted by hand. A manual account is never closed, but only while the site no
  longer lists it: one the site still lists is synced again and stops being manual.
- **Going back to an older version**: a version that predates this ignores the stored `bank` and
  would replay Crédit Mutuel credentials at `www.cic.fr` on its next unattended re-login. A member
  connected to Crédit Mutuel disconnects before the downgrade.
- **One connection per member**: a member is connected to CIC or to Crédit Mutuel, not both, as a
  Banque Populaire member is connected to one regional bank.
- **Not covered**: the federations whose customer space lives under a sub-path of
  `www.creditmutuel.fr` instead of `/fr/banque/`, and Crédit Mutuel Arkéa (Bretagne, Sud-Ouest),
  which runs another platform.

## Connection lifecycle

Deleting the member's last `cic_` account removes the stored session and encrypted credentials.
Another live CIC account keeps the shared connection. CMES accounts belong to a separate connection.
Disconnect also revokes pending logins. A completion requires the same member's unexpired pending
attempt, and checks revocation and expiry again after the bank answers. Session writes and
disconnects share a lock, so an approval arriving after disconnect cannot recreate the connection.
A stored-credentials reconnect captures the cancellation generation before reading or decrypting
the credentials and keeps it through initiation and completion. Disconnect therefore also revokes
a reconnect paused before its request to the bank. A new login started after disconnect can create
a new connection.

A rejected stored password is forgotten and makes the session inactive with `INVALID_CREDENTIALS`,
including rejection during an explicit reconnect. That reconnect clears credentials in a locked
transaction only if they still match the rejected value and the connection has not been removed
since it started. A newer login's credentials survive an older rejection. The member must enter
new credentials after rejection. `SESSION_EXPIRED` also makes the session inactive but keeps the
credentials for reconnect. Other sync failures leave the session active for retry.

Pending second factors hold plaintext credentials in memory for ten minutes. A task runs every
minute to remove expired entries even without another login. Completing an expired attempt also
removes its credentials immediately. Unexpired attempts remain available for SMS correction.

An incorrect SMS code keeps the attempt and code form available, so the member can correct it
without another login. An expired session stays in **Sync all** even when its first import created
no accounts. Its reconnect action uses stored credentials when available.

MCP `get_sync_status` reports CIC alongside full synchronization, including queued, running,
completed, and failed imports. `SESSION_EXPIRED` and `INVALID_CREDENTIALS` report `NEEDS_REAUTH`.
Transient upstream failures report `FAILED` without requiring another login.

Terminal phone-confirmation polling failures withdraw the confirmation request. HTTP 429 and 5xx
report `UPSTREAM_UNAVAILABLE`. Redirects and authentication errors report `AUTH_ATTEMPT_EXPIRED`.
Unexpected responses or states report `UPSTREAM_FORMAT_CHANGED`.

**Daily sync limit**: CIC asks its customers to confirm on the phone again every 24 hours, with
no remembered device. The daily 08:00 re-login therefore only gets through within a day of the
last confirmation; otherwise it withdraws the request at once (no notification left on the phone)
and the session turns inactive until the customer reconnects. Savings balances move rarely, so
reconnecting now and then is enough. Crédit Mutuel, observed on one account: a re-login 8 minutes
after a confirmation was asked for a new one, and the scheduled sync 16 hours after another
confirmation ended as expired too, so its daily sync may need a reconnection every time.

**Confirmation polling and closed connections**: the phone confirmation is polled every 2 s, and
CIC closes a keep-alive connection after about 2 s idle, so a poll regularly goes out on a
connection the bank is closing (hyper's `IncompleteMessage`; httpx, which the Python sidecar
used, checks a pooled connection before reusing it). The in-process connector sends a failed poll,
and the withdrawal, again once on a fresh connection (`euro_info::post_resending_once`), but not a
timed-out one. A login or SMS-code submission is never sent twice; after the long idle of typing a
code the closed connection is already out of the pool, so only the 2 s poll cadence races it.

The current account also comes from Enable Banking when that connection exists: hide one of the
two in Settings → Accounts.

## Regression coverage

- `backend-rs/tests/integration/native_sidecars_a.rs` exercises first login and account
  imports through the default configuration, site isolation, second factors, remembered
  devices, renewal of a Python-format session and scheduled reuse the next day.
  Both simulated banks include a loan between the checking and savings tables. The tests
  also cover incomplete pages, ambiguous loan tables, hidden markup, unknown balances
  and privacy of parser errors. Repayment tests cover identical suffixes, bad check
  digits, hidden or damaged markup, off-site links, redirects and stale revisions.
  Loan tests cover selective automatic reads, fixed and variable rates, monthly and
  annual insurance, incomplete contracts, duplicate links and existing manual fields.
- `backend-rs/tests/integration/connectors/cic.rs` uses an explicit HTTP override.
  It covers legacy listing fallback, category-aware closure, failed imports, login
  quotas, member isolation, session revocation, expired revisions, visibility restoration,
  unreadable preferences and a selection changed during a bank request.
- `frontend/src/pages/sync/CicTab.test.tsx` covers group and individual choices,
  privacy mode, errors, a stale revision and the explicit sync after opting in.
  It also checks manual and suggested payment links and cancellation offline.
- `backend-rs/tests/integration/admin.rs` checks that a native CIC session causes
  no missing-container alert. A custom HTTP sidecar still needs a `/health` endpoint
  reporting the `sidecar-python` base.
