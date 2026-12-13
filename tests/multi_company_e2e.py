#!/usr/bin/env python3
"""Two companies in one organization: each keeps its own books (docs/MULTI_COMPANY.md).

Makes two new companies, then checks that each got its ledger without anyone setting it up, that an entry
made in one is not in the other, that each numbers its entries from its own series, that both balance
sheets balance, and that a person given only the first company cannot switch to the second.

Usage: python3 multi_company_e2e.py [--base http://localhost:7890] [--org main] [-v]
Needs the users of gl_payment_e2e.py: acct_owner (gl.gl_admin) and acct_a (gl.gl_accountant).
"""

import argparse, json, secrets, sys, time, urllib.error, urllib.request
from concurrent.futures import ThreadPoolExecutor
from decimal import Decimal

ap = argparse.ArgumentParser()
ap.add_argument("--base", default="http://localhost:7890")
ap.add_argument("--org", default="main")
ap.add_argument("--password", default="Test-pass-123")
ap.add_argument("-v", action="store_true")
args = ap.parse_args()
RUN = secrets.token_hex(3)
Y = time.gmtime().tm_year  # the ledger seed opens this year's periods


class Failed(Exception):
    def __init__(self, status, data):
        super().__init__(f"{status}: {json.dumps(data)[:400]}")
        self.status, self.data = status, data


class Session:
    """A logged-in person: cookies kept by hand, the CSRF token is double-submitted."""

    def __init__(self, username):
        self.cookies = {"aether_csrf": secrets.token_hex(16)}
        self.name = username
        self.send("/api/auth/login", {"username": username, "password": args.password})
        try:
            self.send("/api/auth/org", {"org": args.org})
        except Failed as failure:
            if failure.status != 404:  # a single-organization server has no organization to choose
                raise

    def send(self, path, body, method="POST"):
        request = urllib.request.Request(args.base + path, data=json.dumps(body).encode(), method=method)
        request.add_header("content-type", "application/json")
        request.add_header("origin", args.base)
        request.add_header("x-csrf-token", self.cookies["aether_csrf"])
        request.add_header("cookie", "; ".join(f"{k}={v}" for k, v in self.cookies.items()))
        try:
            response = urllib.request.urlopen(request)
            status, raw, headers = response.status, response.read(), response.headers
        except urllib.error.HTTPError as error:
            status, raw, headers = error.code, error.read(), error.headers
        for cookie in headers.get_all("set-cookie") or []:
            name, _, rest = cookie.partition("=")
            self.cookies[name.strip()] = rest.split(";")[0]
        data = json.loads(raw) if raw else None
        if status >= 400:
            raise Failed(status, data)
        return data

    def call(self, plugin, function, body=None):
        answer = self.send(f"/api/plugins/{plugin}/{function}", body or {})
        if args.v:
            print(f"    {self.name} {plugin}.{function} -> {json.dumps(answer)[:300]}")
        return answer

    def work_in(self, company):
        for attempt in range(60):
            try:
                return self.send("/api/ui/company", {"id": company["id"]}, method="PUT")
            except Failed:  # a new company's database is still being made
                if attempt == 59:
                    raise
                time.sleep(1)


results = []


def check(name, condition, detail=""):
    results.append(bool(condition))
    print(("  ok    " if condition else "  FAIL  ") + name + ("" if condition else f"  [{detail}]"))


owner, accountant = Session("acct_owner"), Session("acct_a")
members = {m["display_name"]: m["id"] for m in owner.call("company", "list_company_members")}

print("1. two new companies get their books set up on their own")
a = owner.call("company", "create_company", {"name": f"Alpha {RUN}", "currency_code": "USD"})
b = owner.call("company", "create_company", {"name": f"Beta {RUN}", "currency_code": "USD"})
for company in (a, b):
    owner.work_in(company)
    ledger, deadline = None, time.time() + 60
    while ledger is None and time.time() < deadline:  # the setup runs as a background job
        try:
            ledger = owner.call("gl", "get_ledger")
        except Failed:
            time.sleep(1)
    check(f"{company['name']} has a ledger", ledger is not None)
    check(f"{company['name']} has the seeded chart", any(x["code"] == "1010" for x in owner.call("gl", "list_accounts")))


def post(amount, memo):
    return owner.call("gl", "post_sourced_entry", {
        "journal": "GEN", "date": f"{Y}-03-01", "memo": memo,
        "lines": [{"account": "1010", "debit": amount}, {"account": "3000", "credit": amount}],
        "source": {"kind": "multi_company_e2e", "id": f"{memo} {RUN}"},
    })


print("2. an entry stays in the company it was made in, numbered from that company's series")
owner.work_in(a)
first_a, second_a = post("100.00", "first"), post("50.00", "second")
owner.work_in(b)
first_b = post("70.00", "first")
check("each company starts its own series", first_a["number"] == first_b["number"], (first_a["number"], first_b["number"]))
check("the series goes on within a company", first_a["number"] != second_a["number"])
expected = {a["id"]: Decimal("150.00"), b["id"]: Decimal("70.00")}
for company in (a, b):
    owner.work_in(company)
    bs = owner.call("gl", "balance_sheet_report", {"as_of": f"{Y}-12-31"})
    check(f"{company['name']}'s cash is only its own entries", Decimal(str(bs["total_assets"])) == expected[company["id"]], bs["total_assets"])
    check(f"{company['name']}'s balance sheet balances", bs["balanced"])

print("3. a person given one company cannot work in the other")
owner.call("company", "assign_company_user", {"company": a["id"], "user": members["acct_a"]})
accountant.work_in(a)
check("they work in the company they were given", accountant.send("/api/ui/company", {}, method="GET")["current"]["id"] == a["id"])
try:
    accountant.work_in(b)
    check("switching to the other company is refused", False, "was allowed")
except Failed as failure:
    check("switching to the other company is refused", failure.status in (403, 404), failure)

# Stock events arrive together, so entries are posted at the same moment: none may be lost to a number clash.
owner.work_in(a)


def attempt(n):
    try:
        return post("1.00", f"at once {n}")
    except Failed as failure:
        return failure


with ThreadPoolExecutor(12) as pool:
    answers = list(pool.map(attempt, range(12)))
lost = [str(x.data) for x in answers if isinstance(x, Failed)]
check("twelve entries posted at once are all posted", not lost, f"{len(lost)} lost, first: {lost[:1]}")
numbers = [x["number"] for x in answers if not isinstance(x, Failed)]
check("and no two have the same number", len(set(numbers)) == len(numbers), numbers)

print(f"{sum(results)}/{len(results)} checks passed (run {RUN})")
sys.exit(0 if all(results) else 1)
