//! Reports over the immutable lines: trial balance, income statement, balance sheet, general ledger, journal
//! listing, chain check.

use std::collections::BTreeMap;

use aether_sdk::dates::{format_date, Datelike};
use aether_sdk::db::{Figure, Filter};
use aether_sdk::decimal::Decimal;
use aether_sdk::prelude::*;

use crate::common::{account_by_code, amount_of, dec, id_of, journal_by_code, ledger, require_reader, text, today_date, Record};
use crate::rules::{canonical_for, sha256_hex, Facts, Line, GENESIS};

/// Lines a general ledger page holds.
const LEDGER_PAGE: u32 = 1000;

#[derive(Deserialize, Default)]
struct Range {
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    to: Option<String>,
}

#[derive(Deserialize)]
struct Ledger {
    account: String,
    #[serde(default)]
    party: Option<String>,
    #[serde(flatten)]
    range: Range,
}

#[derive(Deserialize)]
struct Listing {
    /// A journal code; every journal when omitted (the entries page lists them all).
    #[serde(default)]
    journal: Option<String>,
    #[serde(flatten)]
    range: Range,
}

#[derive(Deserialize, Default)]
struct Verify {
    #[serde(default)]
    after_seq: Option<i64>,
    #[serde(default)]
    limit: Option<u32>,
}

fn zero() -> Decimal {
    Decimal::zero(2)
}

fn date_filter(range: &Range) -> Result<Filter> {
    let mut filter = Filter::all();
    if let Some(from) = &range.from {
        filter = filter.and(Filter::gte("date", format_date(aether_sdk::dates::parse_date(from)?)));
    }
    if let Some(to) = &range.to {
        filter = filter.and(Filter::lte("date", format_date(aether_sdk::dates::parse_date(to)?)));
    }
    Ok(filter)
}

/// Debit and credit per account id.
type Totals = BTreeMap<String, (Decimal, Decimal)>;

fn accounts() -> Result<Vec<Record>> {
    db::find("gl_account").order_by("code").limit(1000).all()
}

/// Debit and credit per account over the lines the filter keeps, each group carrying the sum of everything under it.
fn account_totals(filter: Filter, accounts: &[Record]) -> Result<Totals> {
    let rows = db::find::<Record>("gl_line").matching(filter).aggregate(&["account"], &[("debit", Figure::sum("debit")), ("credit", Figure::sum("credit"))])?;
    let mut by_id = Totals::new();
    for row in &rows {
        let id = row["account"].as_str().unwrap_or_default().to_string();
        let entry = by_id.entry(id).or_insert((zero(), zero()));
        entry.0 = entry.0 + amount_of(&row["debit"])?;
        entry.1 = entry.1 + amount_of(&row["credit"])?;
    }
    Ok(roll_up(accounts, by_id))
}

fn roll_up(accounts: &[Record], by_id: Totals) -> Totals {
    let parent_of: BTreeMap<String, String> = accounts.iter().filter_map(|a| Some((text(a, "id")?.to_string(), text(a, "parent")?.to_string()))).collect();
    let mut rolled = by_id.clone();
    for (id, (debit, credit)) in &by_id {
        let mut current = parent_of.get(id);
        let mut steps = 0;
        while let Some(parent) = current {
            let entry = rolled.entry(parent.clone()).or_insert((zero(), zero()));
            entry.0 = entry.0 + *debit;
            entry.1 = entry.1 + *credit;
            current = parent_of.get(parent);
            steps += 1;
            if steps > 20 {
                break;
            }
        }
    }
    rolled
}

/// The accounts of one kind with their balance on the side that kind normally sits (debit for assets and expenses,
/// credit for the rest), and the total of the accounts that are not groups, so nothing is counted twice.
fn section(accounts: &[Record], totals: &Totals, kind: &str) -> Result<(Vec<Value>, Decimal)> {
    let debit_side = matches!(kind, "asset" | "expense");
    let mut rows = Vec::new();
    let mut total = zero();
    for account in accounts.iter().filter(|a| text(a, "kind") == Some(kind)) {
        let Some((debit, credit)) = totals.get(id_of(account)?) else { continue };
        let amount = if debit_side { *debit - *credit } else { *credit - *debit };
        if account.get("is_group") != Some(&json!(true)) {
            total = total + amount;
        }
        rows.push(json!({ "code": account["code"], "name": account["name"], "is_group": account["is_group"], "parent": account["parent"], "amount": amount }));
    }
    Ok((rows, total))
}

/// Every section's rows in one list, each saying which section it is in, for the page's table.
fn rows_of(sections: &[(&str, &[Value])]) -> Vec<Value> {
    sections.iter().flat_map(|(label, rows)| rows.iter().map(move |row| {
        let mut row = row.clone();
        row["section"] = json!(label);
        row
    })).collect()
}

fn income_statement_of(accounts: &[Record], totals: &Totals) -> Result<Value> {
    let (income, total_income) = section(accounts, totals, "income")?;
    let (expenses, total_expenses) = section(accounts, totals, "expense")?;
    let rows = rows_of(&[("Income", &income), ("Expenses", &expenses)]);
    Ok(json!({ "income": income, "total_income": total_income, "expenses": expenses, "total_expenses": total_expenses, "net_profit": total_income - total_expenses, "rows": rows }))
}

/// Income and expense are never closed into equity by an entry, so the profit to date is shown as its own equity
/// line; the sheet balances whenever the ledger does.
fn balance_sheet_of(accounts: &[Record], totals: &Totals) -> Result<Value> {
    let (assets, total_assets) = section(accounts, totals, "asset")?;
    let (liabilities, total_liabilities) = section(accounts, totals, "liability")?;
    let (equity, total_equity_accounts) = section(accounts, totals, "equity")?;
    let profit = section(accounts, totals, "income")?.1 - section(accounts, totals, "expense")?.1;
    let total_equity = total_equity_accounts + profit;
    let profit_row = [json!({ "code": "", "name": "Profit not yet closed to equity", "is_group": false, "amount": profit })];
    let rows = rows_of(&[("Assets", &assets), ("Liabilities", &liabilities), ("Equity", &equity), ("Equity", &profit_row)]);
    Ok(json!({
        "rows": rows,
        "assets": assets, "total_assets": total_assets,
        "liabilities": liabilities, "total_liabilities": total_liabilities,
        "equity": equity, "unclosed_profit": profit, "total_equity": total_equity,
        "total_liabilities_and_equity": total_liabilities + total_equity,
        "balanced": total_assets == total_liabilities + total_equity,
    }))
}

/// Income and expenses over a range of dates; without a start, from the first of January of this year.
fn income_statement(mut range: Range) -> Result<Value> {
    require_reader()?;
    if range.from.is_none() {
        // shortcut: the fiscal year is taken as the calendar year (true in The Gambia); read it from the periods if a client's year starts elsewhere.
        range.from = Some(format!("{}-01-01", today_date()?.year()));
    }
    let accounts = accounts()?;
    let totals = account_totals(date_filter(&range)?, &accounts)?;
    let mut out = income_statement_of(&accounts, &totals)?;
    out["from"] = json!(range.from);
    out["to"] = json!(range.to);
    Ok(out)
}

#[derive(Deserialize, Default)]
struct AsOf {
    /// The last day counted; today when omitted.
    #[serde(default)]
    as_of: Option<String>,
}

/// Assets, liabilities and equity at the end of a day, from every line up to it.
fn balance_sheet(input: AsOf) -> Result<Value> {
    require_reader()?;
    let as_of = match input.as_of {
        Some(day) => aether_sdk::dates::parse_date(&day)?,
        None => today_date()?,
    };
    let accounts = accounts()?;
    let totals = account_totals(Filter::lte("date", format_date(as_of)), &accounts)?;
    let mut out = balance_sheet_of(&accounts, &totals)?;
    out["as_of"] = json!(format_date(as_of));
    Ok(out)
}

fn trial_balance(range: Range) -> Result<Value> {
    require_reader()?;
    let accounts = accounts()?;
    let rolled = account_totals(date_filter(&range)?, &accounts)?;
    let (mut total_debit, mut total_credit) = (zero(), zero());
    let mut out = Vec::new();
    for account in &accounts {
        let id = id_of(account)?;
        let Some((debit, credit)) = rolled.get(id) else { continue };
        if account.get("is_group") != Some(&json!(true)) {
            total_debit = total_debit + *debit;
            total_credit = total_credit + *credit;
        }
        out.push(json!({
            "code": account["code"], "name": account["name"], "kind": account["kind"], "is_group": account["is_group"],
            "debit": debit, "credit": credit, "balance": *debit - *credit,
        }));
    }
    Ok(json!({ "rows": out, "total_debit": total_debit, "total_credit": total_credit, "balanced": total_debit == total_credit }))
}

fn general_ledger(input: Ledger) -> Result<Value> {
    require_reader()?;
    let account = account_by_code(&input.account)?;
    let account_id = id_of(&account)?;
    let mut base = Filter::eq("account", account_id);
    if let Some(party) = &input.party {
        base = base.and(Filter::eq("party", party.as_str()));
    }
    // What stood before the first day shown.
    let mut opening = zero();
    if let Some(from) = &input.range.from {
        let before = db::find::<Record>("gl_line")
            .matching(base.clone().and(Filter::lt("date", format_date(aether_sdk::dates::parse_date(from)?))))
            .aggregate(&[], &[("debit", Figure::sum("debit")), ("credit", Figure::sum("credit"))])?;
        if let Some(row) = before.first() {
            opening = amount_of(&row["debit"])? - amount_of(&row["credit"])?;
        }
    }
    // The closing balance is summed by the database over the whole range, so it is right even when the rows below
    // are cut off at the limit.
    let in_range = base.and(date_filter(&input.range)?);
    let mut closing = opening;
    let total = db::find::<Record>("gl_line").matching(in_range.clone()).aggregate(&[], &[("debit", Figure::sum("debit")), ("credit", Figure::sum("credit"))])?;
    if let Some(row) = total.first() {
        closing = closing + amount_of(&row["debit"])? - amount_of(&row["credit"])?;
    }
    let lines: Vec<Record> = db::find::<Record>("gl_line").matching(in_range).order_by("date").limit(LEDGER_PAGE).all()?;
    let truncated = lines.len() as u32 >= LEDGER_PAGE;
    let entry_ids: Vec<String> = lines.iter().filter_map(|l| text(l, "entry").map(str::to_string)).collect();
    let mut numbers: BTreeMap<String, (String, i64)> = BTreeMap::new();
    for chunk in entry_ids.chunks(100) {
        for entry in db::find::<Record>("gl_entry").matching(Filter::one_of("id", chunk.to_vec())).limit(100).all()? {
            numbers.insert(id_of(&entry)?.to_string(), (text(&entry, "number").unwrap_or("").to_string(), entry.get("seq").and_then(Value::as_i64).unwrap_or(0)));
        }
    }
    let mut ordered: Vec<(&Record, (String, i64))> = lines.iter().map(|l| (l, numbers.get(text(l, "entry").unwrap_or_default()).cloned().unwrap_or_default())).collect();
    ordered.sort_by(|a, b| (text(a.0, "date"), a.1 .1, a.0.get("line_no").and_then(Value::as_i64)).cmp(&(text(b.0, "date"), b.1 .1, b.0.get("line_no").and_then(Value::as_i64))));
    let mut running = opening;
    let mut rows = Vec::new();
    for (line, (number, _)) in ordered {
        running = running + dec(line, "debit")? - dec(line, "credit")?;
        rows.push(json!({
            "date": line["date"], "entry": number, "memo": line["memo"], "party": line["party"],
            "debit": line["debit"], "credit": line["credit"], "balance": running,
        }));
    }
    // When the rows were cut off, `running` stops short of `closing`: the rows shown are the first ones, in date order.
    Ok(json!({ "account": account["code"], "opening": opening, "rows": rows, "closing": closing, "truncated": truncated, "shown_to_balance": running }))
}

fn journal_listing(input: Listing) -> Result<Vec<Record>> {
    require_reader()?;
    let dates = date_filter(&input.range)?;
    let filter = match input.journal.as_deref().map(str::trim).filter(|code| !code.is_empty()) {
        Some(code) => Filter::eq("journal", id_of(&journal_by_code(code)?)?).and(dates),
        None => dates,
    };
    db::find::<Record>("gl_entry").matching(filter).order_by("seq").limit(500).all()
}

fn line_of(value: &Value) -> Result<Line> {
    let side = |name: &str| -> Result<Decimal> { serde_json::from_value(value[name].clone()).map_err(|e| Error::msg(format!("{name}: {e}"))) };
    Ok(Line {
        account: value["account"].as_str().unwrap_or_default().to_string(),
        debit: side("debit")?,
        credit: side("credit")?,
        party: value["party"].as_str().map(str::to_string),
        tax_code: value["tax_code"].as_str().map(str::to_string),
        memo: value["memo"].as_str().map(str::to_string),
    })
}

/// Replay the hash chain from the start (or after a sequence number) and report the first thing wrong.
fn verify(input: Verify) -> Result<Value> {
    require_reader()?;
    let after = input.after_seq.unwrap_or(0);
    let entries: Vec<Record> = db::find::<Record>("gl_entry").matching(Filter::gt("seq", after)).order_by("seq").limit(input.limit.unwrap_or(500).min(1000)).all()?;
    let journals: Vec<Record> = db::find("gl_journal").limit(200).all()?;
    let mut prev_hash = if after == 0 {
        GENESIS.to_string()
    } else {
        db::find::<Record>("gl_entry").filter("seq", after).first()?.and_then(|e| text(&e, "hash").map(str::to_string)).ok_or_else(|| Error::msg("there is no entry at that sequence number"))?
    };
    let mut expected_seq = after + 1;
    let mut problem: Option<String> = None;
    let mut unindexed = 0u64;
    for entry in &entries {
        let seq = entry.get("seq").and_then(Value::as_i64).unwrap_or(0);
        let number = text(entry, "number").unwrap_or("?");
        if seq != expected_seq {
            problem = Some(format!("a gap: expected entry {expected_seq}, found {seq} ({number})"));
            break;
        }
        if text(entry, "prev_hash") != Some(prev_hash.as_str()) {
            problem = Some(format!("{number} does not follow the entry before it"));
            break;
        }
        // From version 2 the code is the one stored on the entry, so renaming a journal changes nothing.
        let version = entry.get("hash_version").and_then(Value::as_i64).unwrap_or(1);
        let journal_code = text(entry, "journal_code")
            .or_else(|| journals.iter().find(|j| text(j, "id") == text(entry, "journal")).and_then(|j| text(j, "code")))
            .unwrap_or("?");
        let lines: Vec<Line> = entry["lines"].as_array().ok_or_else(|| Error::msg("an entry has no lines"))?.iter().map(line_of).collect::<Result<_>>()?;
        let pairs: Vec<(String, &Line)> = lines.iter().map(|l| (l.account.clone(), l)).collect();
        let facts = Facts {
            prev_hash: &prev_hash,
            seq,
            number,
            date: text(entry, "date").unwrap_or_default(),
            journal_code,
            currency: text(entry, "currency").unwrap_or_default(),
            reverses: text(entry, "reverses"),
            source_kind: text(entry, "source_kind"),
            source_id: text(entry, "source_id"),
            source_version: entry.get("source_version").and_then(Value::as_i64),
            reason: text(entry, "reason"),
            memo: text(entry, "memo"),
        };
        let recomputed = sha256_hex(&canonical_for(version, &facts, &pairs));
        if Some(recomputed.as_str()) != text(entry, "hash") {
            problem = Some(format!("{number} was changed after it was posted"));
            break;
        }
        if db::count("gl_line", Filter::eq("entry", id_of(entry)?))? as i64 != entry.get("line_count").and_then(Value::as_i64).unwrap_or(0) {
            unindexed += 1;
        }
        prev_hash = recomputed;
        expected_seq += 1;
    }
    // The chain can be intact up to the entry before the ones that were deleted from the end: the ledger's own
    // counter is the number of the last entry ever posted, so the walk must reach it. Only when the walk ran to
    // the end of the entries (a page that stopped at the limit has not seen the tail yet).
    let ledger_seq = ledger()?.get("seq").and_then(Value::as_i64).unwrap_or(0);
    let last_seq = expected_seq - 1;
    let reached_end = (entries.len() as u32) < input.limit.unwrap_or(500).min(1000);
    let mut missing_tail = 0;
    if problem.is_none() && reached_end && last_seq < ledger_seq {
        missing_tail = ledger_seq - last_seq;
        problem = Some(format!("the ledger counts {ledger_seq} entries but the chain ends at {last_seq}: {missing_tail} entr{} removed from the end", if missing_tail == 1 { "y was" } else { "ies were" }));
    }
    Ok(json!({
        "checked": entries.len(), "ok": problem.is_none(), "problem": problem, "last_seq": last_seq, "last_hash": prev_hash,
        "ledger_seq": ledger_seq, "missing_tail": missing_tail, "complete": reached_end,
        "entries_without_line_rows": unindexed, "as_of": format_date(today_date()?),
    }))
}

handler! {
    fn trial_balance_report(input: Option<Range>) -> Value {
        trial_balance(input.unwrap_or_default())
    }

    fn income_statement_report(input: Option<Range>) -> Value {
        income_statement(input.unwrap_or_default())
    }

    fn balance_sheet_report(input: Option<AsOf>) -> Value {
        balance_sheet(input.unwrap_or_default())
    }

    fn general_ledger_report(input: Ledger) -> Value {
        general_ledger(input)
    }

    fn journal_listing_report(input: Listing) -> Vec<Record> {
        journal_listing(input)
    }

    fn verify_chain(input: Option<Verify>) -> Value {
        verify(input.unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acct(id: &str, kind: &str, parent: &str, is_group: bool) -> Record {
        json!({ "id": id, "code": id, "name": id, "kind": kind, "parent": if parent.is_empty() { Value::Null } else { json!(parent) }, "is_group": is_group })
    }

    fn d(text: &str) -> Decimal {
        Decimal::parse(text).unwrap().with_scale(2).unwrap()
    }

    /// Capital 1000 into the bank; a 500 sale; 200 of rent; 100 of depreciation against a contra asset.
    fn ledger() -> (Vec<Record>, Totals) {
        let accounts = vec![
            acct("1", "asset", "", true),
            acct("1020", "asset", "1", false),
            acct("1590", "asset", "1", false),
            acct("3000", "equity", "", false),
            acct("4000", "income", "", false),
            acct("6200", "expense", "", false),
            acct("6700", "expense", "", false),
        ];
        let mut by_id = Totals::new();
        by_id.insert("1020".into(), (d("1500"), d("200")));
        by_id.insert("1590".into(), (d("0"), d("100")));
        by_id.insert("3000".into(), (d("0"), d("1000")));
        by_id.insert("4000".into(), (d("0"), d("500")));
        by_id.insert("6200".into(), (d("200"), d("0")));
        by_id.insert("6700".into(), (d("100"), d("0")));
        let totals = roll_up(&accounts, by_id);
        (accounts, totals)
    }

    #[test]
    fn income_statement_nets_income_against_expenses() {
        let (accounts, totals) = ledger();
        let out = income_statement_of(&accounts, &totals).unwrap();
        assert_eq!(out["total_income"], json!(d("500")));
        assert_eq!(out["total_expenses"], json!(d("300")));
        assert_eq!(out["net_profit"], json!(d("200")));
    }

    #[test]
    fn balance_sheet_balances_with_unclosed_profit_and_skips_groups_in_totals() {
        let (accounts, totals) = ledger();
        let out = balance_sheet_of(&accounts, &totals).unwrap();
        // Bank 1300 less accumulated depreciation 100; the group row shows 1200 but is not added again.
        assert_eq!(out["total_assets"], json!(d("1200")));
        assert_eq!(out["assets"][0]["amount"], json!(d("1200")));
        assert_eq!(out["unclosed_profit"], json!(d("200")));
        assert_eq!(out["total_equity"], json!(d("1200")));
        assert_eq!(out["balanced"], json!(true));
        // The page's table: the asset group and its two accounts, the capital, then the profit line.
        let rows = out["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0]["section"], json!("Assets"));
        assert_eq!(rows[4]["section"], json!("Equity"));
        assert_eq!(rows[4]["amount"], json!(d("200")));
    }
}
