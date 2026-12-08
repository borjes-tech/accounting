# Accounting end-to-end checks

`gl_payment_e2e.py` drives `gl`, `gl_payment` and `gl_erp` over HTTP as four people and checks that the
ledger and the payment documents always agree. `multi_company_e2e.py` checks that two companies keep separate
books. Plain Python 3, no packages.

## One-time setup (the `projects/test` project)

The open-source edition has one organization, `main`, made by `--init`.

```sh
cd projects/test
A="../../aether/target/debug/aether -c aether.toml"
P=../../plugins/borjestech/accounting
$A --load-plugins $P/gl $P/gl_payment $P/gl_erp
$A --install-plugin gl_erp --org main               # pulls gl, gl_payment, number_sequence, ERP, CRM, base
for u in acct_owner acct_clerk acct_a acct_b; do
  $A --create-user --username $u --email $u@test.local --password Test-pass-123 --org main
done
for r in org_admin gl.gl_admin gl.gl_accountant company.company_owner; do $A --grant-role $r --username acct_owner --org main; done
$A --grant-role gl_payment.pay_clerk --username acct_clerk --org main
$A --grant-role gl.gl_accountant --username acct_a --org main
$A --grant-role gl.gl_accountant --username acct_b --org main
```

`acct_owner` also needs the ERP admin roles for section 9 (`erp_item.item_admin`, `erp_inventory.stock_admin`,
`erp_selling.sales_admin`, …): `org_admin` is held to a plugin's rules like any other role.

After changing a plugin: `make` in its folder, `--load-plugins` it again (development mode stores a new
revision), then `--upgrade-plugin <name> --org main`.

## Running

With the server up (`aether -c projects/test/aether.toml --serve`):

```sh
python3 plugins/borjestech/accounting/tests/gl_payment_e2e.py --org main     # -v prints every call
python3 plugins/borjestech/accounting/tests/multi_company_e2e.py
```

Every record is kept per company, so `gl_payment_e2e.py` gives its four people access to one company
(`--company`, default "Acct Test Co", made when missing) and works there. It sets up the ledger, chart,
journals, fiscal year, a term and a bank the first time, and uses fresh parties on every run, so it can be run
again and again. `multi_company_e2e.py` makes two new companies on every run (a few seconds each). Both exit 1
if any check fails.

| Section | What it checks |
|---|---|
| setup | settings, roles (a clerk cannot change them), a control account cannot be a payment method |
| 1 | an opening invoice is registered, linked to its ledger line, due by the term; registering again is a no-op; other currencies refused |
| 2 | clerk drafts, clerk cannot confirm, accountant confirms; numbered from `number_sequence`; confirming again changes nothing |
| 3 | applying more than is open is refused; an unapplied remainder stays in the ledger as an advance |
| 4 | the advance settles part of the next invoice; aging buckets |
| 5 | cancelling undoes matches and reverses the entry; voiding a paid invoice is refused |
| 6 | money out needs a second person; payable side end to end |
| 7 | a failed confirm leaves a numbered draft and no entry; cancelling voids the number (no gap); inactive methods refused |
| 8 | party statement and payment register |
| 9 | a real ERP sales invoice reaches `gl` and `gl_payment` through `gl_erp`, is paid, and the trial balance balances |

Section 9 needs the kernel to deliver plugin events (approving an invoice queues a `gl_erp.forward` job).
