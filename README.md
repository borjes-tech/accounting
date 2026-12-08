<h1 align="center">Aether Accounting</h1>

<p align="center">
  <strong>A double-entry ledger that other plugins feed through events, so the books stay correct without the apps knowing about each other.</strong><br>
  4 plugins on the Aether platform. Install the ledger alone, or add the bridges you need.
</p>

---

## Why teams choose it

| | |
|---|---|
| **Entries you can trust** | Entries are written once, balance exactly, and are numbered without gaps. A SHA-256 hash chain lets you verify nothing was altered. |
| **Source documents stay put** | Payroll runs, expense reports and stock moves stay in their own plugins. They reach the ledger as events, turned into entries by versioned posting rules. |
| **Safe to retry** | Posting is idempotent per document and rule version. With no active rule, delivery fails and is retried once a rule exists. |
| **Open items and payments** | Invoices and bills, payments in and out, matched against each other, with terms, aging and statements. |
| **Modular** | `gl` never depends on HR or ERP. Bridges are optional and only forward events. |

Several companies in one organization: each keeps its own data. See [the multi-company standard](../../docs/MULTI_COMPANY.md).

## What it covers

**Ledger**
Chart of accounts, journals, fiscal periods and control-account allocations. Trial balance, income statement, balance sheet, account ledger, journal listing and chain verification. One base currency in this version. Each company keeps its own books: ledger, numbering, periods, open items and payments are separate per company, and the reports show the company you are working in.

**Posting**
Versioned posting rules decide the accounts and amounts for each event name and payload.

**Receivables and payables**
Open invoices and bills, payments in and out matched to them, payment terms, aging and statements.

**Bridges**
Payroll and expenses from HRMS (`gl_hrms`). Stock, bills and invoices from ERP (`gl_erp`).

## The plugins (4)

| Plugin | What it does | Design |
|---|---|---|
| [`gl`](./gl) | The core ledger: models, posting, reports | [design](./gl/docs/design.md) |
| [`gl_payment`](./gl_payment) | Open invoices and bills, payments in and out, aging | [design](./gl_payment/docs/design.md) |
| [`gl_hrms`](./gl_hrms) | Forwards payroll and expense events to `gl` | [design](./gl_hrms/docs/design.md) |
| [`gl_erp`](./gl_erp) | Forwards ERP stock, bill and invoice events to `gl` | [design](./gl_erp/docs/design.md) |

## How the pieces relate

```text
hr_payroll / hr_expense ──events──► gl_hrms ──call──► gl.on_posting_event
erp_inventory / erp_procurement / erp_selling ──events──► gl_erp ──call──► gl
                                                                 └──call──► gl_payment.register_document
gl_payment ──call──► gl (post_sourced_entry, allocate_lines) and number_sequence
```

- **`gl_hrms`** listens to `hr_payroll.payroll_run_approved` and `hr_expense.report_approved`.
- **`gl_erp`** listens to `erp_inventory.stock_posted` and `stock_voided`, `erp_procurement.purchase_bill_approved`, and `erp_selling.sales_invoice_approved`. It skips stock transfers.
- Upstream events are owned by the HRMS and ERP workspaces. The bridges only forward them.

## Getting started

Dependencies decide install order.

1. **`gl`** has no plugin dependencies. Load it first.
2. Upstream plugins must already be available when a bridge is installed:
   - `gl_hrms` needs `gl`, `hr_payroll`, `hr_expense`
   - `gl_payment` needs `gl`, `number_sequence` (from [base](../base))
   - `gl_erp` needs `gl`, `gl_payment`, `erp_inventory`, `erp_procurement`, `erp_selling`
3. Load bridges after `gl` and the plugins that emit their events.

The members of the workspace are declared in [`workspace.toml`](./workspace.toml).

## Documentation

- **Design:** each plugin keeps its design next to its code, in `<plugin>/docs/design.md`. Start with [`gl/docs/design.md`](./gl/docs/design.md).
- **Tests:** [`tests/`](./tests) holds the end-to-end script for `gl_payment`.
- **Changes:** see [`CHANGELOG.md`](./CHANGELOG.md).

## Status

Version 0.0.1. Licensed under the GNU AGPL v3, see [`LICENSE`](./LICENSE).
