"""Let konto issue the demo year's invoices, month by month, and check them against telco.

`just demo` and `just invoices` run it. telco has handed every closed month to konto; here
a clerk of konto reviews and confirms each invoice through konto's own API, on its test
clock. Development only: the token is in konto.env.
"""

import argparse
import datetime
import json
import os
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from decimal import Decimal

CLERK = "dev-konto-clerk-0123456789"
# billd sends closed months in the background; right after the seed some are still on the way.
PATIENCE = 120
PORTAL = "dev-konto-portal-0123456789"


def call(url, token, method="GET", body=None, refusal_code=None):
    """The answer; None when the service refuses with `refusal_code`."""
    request = urllib.request.Request(
        url,
        method=method,
        data=None if body is None else json.dumps(body).encode(),
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            return json.loads(response.read() or b"null")
    except urllib.error.HTTPError as error:
        refusal = error.read().decode()
        if refusal_code and f":{refusal_code}\"" in refusal:
            return None
        sys.exit(f"✗ {method} {urllib.parse.urlsplit(url).path}: {error.code} {refusal[:400]}")
    except urllib.error.URLError as error:
        sys.exit(f"✗ {url}: {error.reason}")


def next_month(day):
    return (day + datetime.timedelta(days=32)).replace(day=1)


def accounts(contractd, token):
    """The accounts of the customers `telco demo` signs up."""
    found = {}
    for name in ("Demo", "Stadtverwaltung"):
        for customer in call(f"{contractd}/customers?q={name}", token)["items"]:
            for account in customer["accounts"]:
                found[account["id"]] = customer["name"]
    return found


def handed_over(billd, token, bill, deadline):
    """The bill's handover once konto accepted it; a reason if it does not by the deadline."""
    while True:
        handed = call(f"{billd}/bills/{bill['id']}/handoff", token)
        if handed["state"] == "accepted":
            return handed
        if time.monotonic() > deadline:
            sys.exit(f"✗ {bill['number']} has not reached konto after {PATIENCE} s: {handed.get('reason') or handed['state']}")
        time.sleep(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--edge", help="the Desk's address; default: the services of just dev")
    parser.add_argument("--konto", default=f"http://127.0.0.1:{os.environ.get('TELCO_KONTO_PORT', '9409')}")
    options = parser.parse_args()
    token = os.environ.get("TELCO_TOKEN", "dev-token-0123456789")
    contractd = f"{options.edge}/api/contractd" if options.edge else "http://127.0.0.1:9401"
    billd = f"{options.edge}/api/billd" if options.edge else "http://127.0.0.1:9402"

    # What telco closed, by the day it closed it: one konto invoice per account and day.
    due = {}
    deadline = time.monotonic() + PATIENCE
    names = accounts(contractd, token)
    for account in names:
        for bill in call(f"{billd}/billing-accounts/{account}/bills", token):
            handed = handed_over(billd, token, bill, deadline)
            day = datetime.date.fromisoformat(bill["sealed_on"])
            due.setdefault((day, account), []).append(Decimal(handed["gross"]))
    if not due:
        sys.exit("✗ no closed month: run just seed first")

    issued = 0
    latest, invoiced = {}, {}
    for (day, account), amounts in sorted(due.items()):
        clock = f"{options.konto}/api/v1/dev/clock"
        now = call(clock, CLERK)["now"]
        if now[:10] < day.isoformat():
            call(clock, CLERK, "PUT", {"now": f"{day}T06:00:00Z"})
        first = day.replace(day=1)
        base = f"{options.konto}/v1/accounts/{account}/bills"
        ask = {
            "series": f"R-{day.year}",
            "period": {
                "start": (first - datetime.timedelta(days=1)).replace(day=1).isoformat(),
                "end": first.isoformat(),
            },
            "charges_end": next_month(first).isoformat(),
            "issue_date": day.isoformat(),
            "due_date": (day + datetime.timedelta(days=14)).isoformat(),
        }
        review = call(f"{base}/review", CLERK, "POST", ask, refusal_code="nothing_to_bill")
        if review is None:
            continue  # everything up to that day is on an invoice already
        invoiced[account] = invoiced.get(account, 0) + Decimal(review["bill"]["computed"]["gross_total"])
        call(f"{base}/confirm", CLERK, "POST", {**ask, "number": review["number"], "review": review["review"]})
        issued += 1
        latest[account] = review["number"]
    if not issued:
        print("🧾 konto: alles Übergebene steht schon auf Rechnungen")
        return
    # The whole year is in konto's inbox already, so a call may be on an earlier invoice than
    # the month telco closed it in: the year is compared, not each month.
    for account, total in invoiced.items():
        amounts = [a for (_, one), day in due.items() if one == account for a in day]
        if total != sum(amounts):
            sys.exit(f"✗ {names[account]}: konto {total}, telco {sum(amounts)}")
    print(f"🧾 konto: {issued} Rechnungen, je Konto die Summe von telco auf den Cent")
    for account in latest:
        print(f"   {names[account]:<28} {options.konto}/portal/#token={PORTAL}&account={account}")


if __name__ == "__main__":
    main()
