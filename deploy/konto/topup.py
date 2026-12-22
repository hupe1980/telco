"""Top up a demo balance at the bank, then have the bank return it as fraud.

`just demo` and `just topup` run it after the invoices. Anna Demo's line goes prepaid; konto
reads a bank statement with a 20 € transfer under the balance's RF reference and tells telco
(`payment-outcome@1`, booked); a second statement returns it with reason FRAD (returned).
telco's balance goes to 20 € and back to 0 €, the return named in words. Development only:
the tokens are in konto.env.
"""

import argparse
import datetime
import json
import os
import sys
import time
import urllib.error
import urllib.request

from invoices import CLERK, call

AMOUNT = "20.00"
PATIENCE = 120
REASON = "Von der Bank zurückgebucht: Verdacht auf Betrug (FRAD)"
# konto.env: the creditor's own account, where the customer transfers to.
IBAN = "DE02120300000000202051"
PAYER = "DE89370400440532013000"


def statement(file, day, credit, e2e, rf=None, reason=None):
    """A camt.053 with one entry: money in under `rf`, or out again with `reason`."""
    side = "CRDT" if credit else "DBIT"
    party = "Dbtr" if credit else "Cdtr"
    opening, closing = ("0.00", AMOUNT) if credit else (AMOUNT, "0.00")
    remittance = (
        f"<Strd><CdtrRefInf><Tp><CdOrPrtry><Cd>SCOR</Cd></CdOrPrtry></Tp><Ref>{rf}</Ref></CdtrRefInf></Strd>"
        if rf
        else "<Ustrd>Rueckbuchung</Ustrd>"
    )
    returned = f"<RtrInf><Rsn><Cd>{reason}</Cd></Rsn></RtrInf>" if reason else ""

    def balance(code, value):
        return (
            f'<Bal><Tp><CdOrPrtry><Cd>{code}</Cd></CdOrPrtry></Tp><Amt Ccy="EUR">{value}</Amt>'
            f"<CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>{day}</Dt></Dt></Bal>"
        )

    return (
        '<?xml version="1.0" encoding="UTF-8"?>'
        '<Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.053.001.08"><BkToCstmrStmt>'
        f"<GrpHdr><MsgId>{file}</MsgId><CreDtTm>{day}T06:00:00</CreDtTm></GrpHdr>"
        f"<Stmt><Id>{file}-1</Id><Acct><Id><IBAN>{IBAN}</IBAN></Id></Acct>"
        f"{balance('OPBD', opening)}{balance('CLBD', closing)}"
        f'<Ntry><Amt Ccy="EUR">{AMOUNT}</Amt><CdtDbtInd>{side}</CdtDbtInd><Sts><Cd>BOOK</Cd></Sts>'
        f"<BookgDt><Dt>{day}</Dt></BookgDt><ValDt><Dt>{day}</Dt></ValDt><AcctSvcrRef>{file}</AcctSvcrRef>"
        "<BkTxCd><Domn><Cd>PMNT</Cd><Fmly><Cd>RCDT</Cd><SubFmlyCd>ESCT</SubFmlyCd></Fmly></Domn></BkTxCd>"
        f"<NtryDtls><TxDtls><Refs><EndToEndId>{e2e}</EndToEndId></Refs>"
        f'<Amt Ccy="EUR">{AMOUNT}</Amt><CdtDbtInd>{side}</CdtDbtInd>'
        f"<RltdPties><{party}><Pty><Nm>Anna Demo</Nm></Pty></{party}><{party}Acct><Id><IBAN>{PAYER}</IBAN></Id></{party}Acct></RltdPties>"
        f"<RmtInf>{remittance}</RmtInf>{returned}</TxDtls></NtryDtls></Ntry></Stmt></BkToCstmrStmt></Document>"
    )


def upload(konto, xml):
    request = urllib.request.Request(
        f"{konto}/v1/bank/files",
        method="POST",
        data=xml.encode(),
        headers={"Authorization": f"Bearer {CLERK}", "Content-Type": "application/xml"},
    )
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            return json.loads(response.read() or b"null")
    except urllib.error.HTTPError as error:
        sys.exit(f"✗ konto liest den Kontoauszug nicht: {error.code} {error.read().decode()[:400]}")


def wait(what, check, deadline):
    while True:
        found = check()
        if found:
            return found
        if time.monotonic() > deadline:
            sys.exit(f"✗ {what}: nach {PATIENCE} s nicht")
        time.sleep(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--edge", help="the Desk's address; default: the services of just dev")
    parser.add_argument("--konto", default=f"http://127.0.0.1:{os.environ.get('TELCO_KONTO_PORT', '9409')}")
    options = parser.parse_args()
    token = os.environ.get("TELCO_TOKEN", "dev-token-0123456789")
    api = (lambda s, port: f"{options.edge}/api/{s}" if options.edge else f"http://127.0.0.1:{port}")
    contractd, billd, chargingd = api("contractd", 9401), api("billd", 9402), api("chargingd", 9405)
    deadline = time.monotonic() + PATIENCE

    customer = call(f"{contractd}/customers?q=Anna%20Demo", token)["items"][0]
    account = customer["accounts"][0]["id"]
    contract = call(f"{contractd}/billing-accounts/{account}/contracts", token)[0]["id"]
    line = call(f"{contractd}/contracts/{contract}", token)["subscriptions"][0]["id"]
    call(f"{billd}/prepaid/enrollments", token, "POST", {"account": account, "subscriptions": [line], "cap_cents": 0})

    def wallet():
        """The balance, None until billd has opened it."""
        request = urllib.request.Request(
            f"{chargingd}/prepaid/wallets/{account}", headers={"Authorization": f"Bearer {token}"}
        )
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                return json.loads(response.read())
        except urllib.error.HTTPError as error:
            if error.code == 404:
                return None
            sys.exit(f"✗ chargingd: {error.code} {error.read().decode()[:400]}")

    rf = wait("Guthaben mit RF-Referenz", lambda: (wallet() or {}).get("rf"), deadline)
    wait(
        "RF-Referenz bei konto",
        lambda: not any(h["billing_account"] == account for h in call(f"{billd}/handoffs", token)["items"]),
        deadline,
    )
    if any(m.get("reason") == REASON for m in wallet()["movements"]):
        print("💶 Prepaid: Anna Demo ist schon aufgeladen und zurückgebucht")
        return

    day = call(f"{options.konto}/api/v1/dev/clock", CLERK)["now"][:10]
    e2e = f"DEMO-{datetime.date.fromisoformat(day):%Y%m%d}-ANNA"
    upload(options.konto, statement(f"DEMO-IN-{day}", day, True, e2e, rf=rf))
    wait("Gutschrift im Guthaben", lambda: wallet()["balance_cents"] == 2000, deadline)
    upload(options.konto, statement(f"DEMO-BACK-{day}", day, False, e2e, reason="FRAD"))
    back = wait("Rückbuchung im Guthaben", lambda: (w := wallet())["balance_cents"] == 0 and w, deadline)
    reasons = [m.get("reason") for m in back["movements"]]
    if REASON not in reasons:
        sys.exit(f"✗ die Rückbuchung nennt keinen Grund: {reasons}")
    print(f"💶 Prepaid: {spaced(rf)} 20,00 € aufgeladen und von der Bank zurückgebucht (FRAD), Guthaben 0,00 €")


def spaced(rf):
    """An RF reference in groups of four, as a customer types it."""
    return " ".join(rf[i : i + 4] for i in range(0, len(rf), 4))


if __name__ == "__main__":
    main()
