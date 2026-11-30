"""Financial controls for the disposable reference-estate recovery rehearsal."""

import json
from collections import defaultdict
from decimal import Decimal
from hashlib import sha256
from pathlib import Path
from uuid import UUID
from xml.etree import ElementTree


def _digest(value):
    return sha256(
        json.dumps(value, sort_keys=True, separators=(",", ":")).encode()
    ).hexdigest()


def _require(condition, code):
    if not condition:
        raise ValueError(code)


def _rows(estate, select):
    # ORDER BY inside the supplied fixture query fixes the order of the control sheet.
    return json.loads(
        estate.sql(f"SELECT COALESCE(json_agg(x), '[]') FROM ({select}) x")
    )


def _cents(value):
    scaled = Decimal(value) * 100
    _require(scaled == int(scaled), "finance.precision")
    return int(scaled)


def prepare_finance(estate, fixture):
    """Receive every sealed original through billd and match one synthetic CAMT credit."""
    bill_id = str(UUID(fixture["bills"][0]))
    clock = estate.call("billd", "/clock")
    estate.call("billd", "/clock", method="PUT", body={"today": clock["today"]})
    bills = _rows(estate, "SELECT id,number FROM billd.bills ORDER BY number")
    _require(len(bills) >= 2, "finance.invoices")
    originals = {}
    for bill in bills:
        content = estate.call("billd", f"/bills/{UUID(bill['id'])}/pdf")
        _require(
            isinstance(content, bytes) and content.startswith(b"%PDF-"),
            "finance.original",
        )
        originals[bill["id"]] = sha256(content).hexdigest()
    stored = _rows(
        estate, "SELECT bill_id AS id,sha256 FROM billd.bill_files WHERE format='pdf'"
    )
    _require(originals == {r["id"]: r["sha256"] for r in stored}, "finance.original")

    (doc,) = _rows(
        estate, f"SELECT rf,gross::text FROM accountingd.documents WHERE id='{bill_id}'"
    )
    _require(_cents(doc["gross"]) > 0, "finance.payment")
    sample = Path(__file__).resolve().parents[1] / "samples/bank/payment-camt053.xml"
    tree = ElementTree.parse(sample)
    namespace = tree.getroot().tag.split("}")[0][1:]
    ElementTree.register_namespace("", namespace)
    for amt in tree.findall(".//{*}Amt"):
        amt.text = format(Decimal(doc["gross"]), ".2f")
    tree.find(".//{*}CdtrRefInf/{*}Ref").text = doc["rf"]
    tree.find(".//{*}AcctSvcrRef").text = "rehearsal-payment"
    for day in tree.findall(".//{*}Dt"):
        if not len(day):
            day.text = clock["today"]
    bank_file = ElementTree.tostring(tree.getroot(), encoding="utf-8")
    result = estate.call(
        "accountingd",
        "/bank-imports",
        method="POST",
        body=bank_file,
        content_type="application/xml",
    )
    _require(result["matched"] == 1, "finance.payment")
    return bill_id


def hold_finance_ack(estate, bill_id):
    """With the sender stopped, model losing the reply to an already committed booking."""
    bill_id = str(UUID(bill_id))
    estate.fixture_sql(f"""
        UPDATE billd.booking_drafts d SET state='open'
        FROM accountingd.documents a
        WHERE d.bill_id=a.id AND d.bill_id='{bill_id}' AND d.state='posted'
    """)
    _require(
        estate.sql(
            "SELECT count(*) FROM billd.booking_drafts WHERE state='open'"
        ).strip()
        == "1",
        "finance.pending",
    )


def _ledger_queries(estate):
    # The service image prints doubleentry's own read-only recovery queries for its schema.
    if estate.image not in _LEDGER_QUERIES:
        printed = estate.run(
            "run",
            "--rm",
            "--pull=never",
            "--network",
            "none",
            "--read-only",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--entrypoint",
            "/usr/local/bin/accountingd",
            estate.image,
            "recovery-sql",
        )
        _LEDGER_QUERIES[estate.image] = json.loads(printed)
    return _LEDGER_QUERIES[estate.image]


_LEDGER_QUERIES = {}


def _journal(estate):
    queries = _ledger_queries(estate)
    _require(_rows(estate, queries["balance_check"]) == [], "finance.journal")
    rows = _rows(estate, queries["turnover"])
    turnover = defaultdict(lambda: [0, 0])
    for row in rows:
        _require(
            row["currency"] == "EUR"
            and row["layer"] == "settled"
            and 2 <= row["scale"] <= 18,
            "finance.posting",
        )
        for side, units in enumerate((row["debit_units"], row["credit_units"])):
            _require(type(units) is int, "finance.precision")
            cents, residual = divmod(units, 10 ** (row["scale"] - 2))
            _require(residual == 0 and cents >= 0, "finance.posting")
            turnover[row["path"]][side] += cents
    debit, credit = (sum(sides[i] for sides in turnover.values()) for i in (0, 1))
    _require(debit > 0 and debit == credit, "finance.journal")
    return rows, turnover


def finance_controls(estate):
    """Read the checkpoint without booting any worker or rendering a replacement original."""
    files = _rows(
        estate,
        """
        SELECT b.id,b.number,b.billing_account_id AS account,b.gross::text,f.format,encode(sha256(f.bytes),'hex') AS actual,f.sha256
        FROM billd.bills b LEFT JOIN billd.bill_files f ON f.bill_id=b.id
        ORDER BY b.number,f.format
    """,
    )
    _require(
        bool(files) and all(f["actual"] and f["actual"] == f["sha256"] for f in files),
        "finance.original",
    )
    series = _rows(
        estate, "SELECT series,last FROM billd.number_series ORDER BY series"
    )
    balances = _rows(
        estate,
        """
        SELECT id,account,number,gross::text,credits::text,paid::text
        FROM accountingd.settlement ORDER BY number
    """,
    )

    def invoice_identity(row):
        return row["id"], row["account"], row["number"], _cents(row["gross"])

    sealed = {invoice_identity(row) for row in files if row["format"] == "pdf"}
    booked = {invoice_identity(row) for row in balances}
    _require(sealed == booked and len(booked) >= 2, "finance.documents")
    postings, turnover = _journal(estate)
    paid, outstanding, receivables = 0, 0, defaultdict(int)
    for row in balances:
        due = _cents(row["gross"]) + _cents(row["credits"]) - _cents(row["paid"])
        receivables["Assets:Receivables:A" + UUID(row["account"]).hex] += due
        paid += int(due == 0 and _cents(row["paid"]) > 0)
        outstanding += int(due > 0)
    _require(paid == 1 and outstanding > 0, "finance.settlement")
    for account, due in receivables.items():
        debit, credit = turnover[account]
        _require(debit - credit == due, "finance.balance")
    receipts = _rows(
        estate,
        """
        SELECT id,invoice,amount::text,booked_on,reason FROM accountingd.receipts ORDER BY id
    """,
    )
    _require(
        len(receipts) == 1 and receipts[0]["reason"] == "matched", "finance.payment"
    )
    _require(
        turnover["Assets:Bank"] == [_cents(receipts[0]["amount"]), 0], "finance.bank"
    )
    outstanding_posts = estate.sql(
        "SELECT count(*) FROM accountingd.postings WHERE journal_entry IS NULL"
    )
    _require(int(outstanding_posts) == 0, "finance.journal-pending")
    drafts = _rows(
        estate,
        """
        SELECT id,bill_id,state,entry FROM billd.booking_drafts WHERE state <> 'posted' ORDER BY id
    """,
    )
    log = _rows(
        estate,
        """
        SELECT position,kind,encode(sha256(bytes),'hex') AS sha256
        FROM ledger.leaves ORDER BY position
    """,
    )
    # Only opaque identities and digests of private values leave these checks.
    return {
        "originals": _digest(files),
        "numbers": _digest(series),
        "settlements": _digest(balances),
        "receipts": _digest(receipts),
        "postings": _digest(postings),
        "journal": _digest(log),
        "turnover": _digest(turnover),
        "bills": len({f["id"] for f in files}),
        "journal_rows": sum(row["postings"] for row in postings),
        "pending": [
            {
                "id": d["id"],
                "bill": d["bill_id"],
                "state": d["state"],
                "command": _digest(d["entry"]),
            }
            for d in drafts
        ],
    }


def replay_finance(estate, checkpoint):
    """Deliver a lost acknowledgment, then repeat the same command at the real receiver."""
    _require(len(checkpoint["pending"]) == 1, "finance.pending")
    pending = checkpoint["pending"][0]
    _require(pending["state"] == "open", "finance.pending")
    bill_id = str(UUID(pending["bill"]))
    clock = estate.call("billd", "/clock")
    estate.call("billd", "/clock", method="PUT", body={"today": clock["today"]})
    body = json.loads(
        estate.sql(f"SELECT booking FROM accountingd.documents WHERE id='{bill_id}'")
    )
    _require(
        body["bill"] == bill_id and _digest(body["draft"]) == pending["command"],
        "finance.command",
    )
    estate.call("accountingd", "/bookings", role="booking", method="POST", body=body)
    result = finance_controls(estate)
    _require(result == {**checkpoint, "pending": []}, "finance.duplicate")
    return _digest(result)


def corrupt_original(estate):
    """Flip one byte in a synthetic restored PDF to exercise the failed integrity control."""
    _require(
        estate.loaded and set(estate.ids) == {"postgres", "probe"},
        "finance.damage-target",
    )
    estate.fixture_sql("""
        BEGIN;
        ALTER TABLE billd.bill_files DISABLE TRIGGER bill_files_append_only;
        UPDATE billd.bill_files SET bytes=set_byte(bytes,0,get_byte(bytes,0) # 1)
        WHERE format='pdf' AND bill_id=(SELECT min(bill_id::text)::uuid FROM billd.bill_files WHERE format='pdf');
        ALTER TABLE billd.bill_files ENABLE TRIGGER bill_files_append_only;
        COMMIT;
    """)
