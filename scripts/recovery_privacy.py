"""Synthetic customer and switch evidence for the quarantined recovery drill."""

from uuid import UUID, uuid4, uuid5

CHECKPOINT_DAY = "2027-07-02"
EXPIRY_DAY = "2027-07-03"
PORTAL = "/api/v1/portal/bills"


def require(condition, control):
    if not condition:
        raise RuntimeError(control)


def clocks(estate, day):
    for service in ("contractd", "accountingd", "billd", "usaged"):
        estate.call(service, "/clock", method="PUT", body={"today": day})


def portal(estate, bill, suffix, **kwargs):
    return estate.call(
        "portald", f"{PORTAL}/{bill}/{suffix}", role="customer", **kwargs
    )


def only_call(estate, bill):
    rows = portal(estate, bill, "itemisation")["calls"]
    require(
        len(rows) == 1
        and rows[0]["seconds"] == 61
        and rows[0]["billed_units"] == 120
        and rows[0]["amount"] == "0.38",
        "privacy.itemisation",
    )
    return rows[0]


def object_to_line(estate, bill, case, line):
    receipt = portal(
        estate,
        bill,
        f"objections/{case}",
        method="PUT",
        body={"line": line, "reason": "Gesprächsposition prüfen."},
    )
    require(
        receipt["id"] == case and receipt["bill"] == bill and receipt["line"] == line,
        "privacy.objection",
    )


def switch_body(subscription, month):
    return {
        "records": [
            {
                "subscription": subscription,
                "call_id": f"rehearsal-{month}",
                "destination": "+491511234567",
                "seconds": 61,
                "answered_at": f"2026-{month}-20T08:30:00+01:00",
            }
        ]
    }


def submit_batch(estate, batch, body):
    return estate.call(
        "usaged", f"/voice-batches/{batch}", role="switch", method="PUT", body=body
    )


def seed(estate):
    """Seal two monthly invoices and keep the first call under an unresolved objection."""

    def create(path, **body):
        return estate.call("contractd", path, method="POST", body=body)

    customer = create(
        "/customers",
        name="Erika Beispiel",
        street="Testweg 1",
        postcode="12345",
        city="Berlin",
        consumer=True,
        salutation="sie",
    )["id"]
    account = create(
        "/billing-accounts", customer=customer, invoice_email="test@example.org"
    )["id"]
    contract = create(
        "/contracts",
        customer=customer,
        billing_account=account,
        start="2026-10-01",
        initial_months=24,
        notice_months=1,
        renews=True,
        summary_before_conclusion=False,
    )["id"]
    create(f"/contracts/{contract}/approval", approved_on="2026-10-03")
    sub = create(
        f"/contracts/{contract}/subscriptions",
        product="Glasfaser 1000",
        plan="glasfaser-1000",
        book_version="example-fibre@2026-11",
    )["id"]
    create(f"/subscriptions/{sub}/activation", on="2026-10-05")
    estate.customer(account)
    clocks(estate, "2026-10-05")
    election = estate.call(
        "usaged",
        f"/evn/preferences/{sub}",
        method="PUT",
        body={
            "mode": "shortened",
            "declaration": "household_informed",
            "evidence_ref": str(uuid4()),
        },
    )
    require(election["effective_on"] == "2026-11-01", "privacy.election")

    bills = []
    batches = []
    receipts = []
    case = str(uuid4())
    for month, month_end, seal in (
        ("11", "2026-11-30", "2026-12-01"),
        ("12", "2026-12-31", "2027-01-01"),
    ):
        clocks(estate, month_end)
        batch = str(uuid4())
        receipt = submit_batch(estate, batch, switch_body(sub, month))
        require(receipt["counts"] == {"accepted": 1}, "privacy.switch")
        receipts.append(receipt)
        batches.append(batch)
        clocks(estate, seal)
        invoices = estate.call("billd", f"/billing-accounts/{account}/bills")
        bill = max(invoices, key=lambda row: row["number"])["id"]
        require(bill not in bills, "privacy.seal")
        bills.append(bill)
        if month == "11":
            object_to_line(estate, bill, case, only_call(estate, bill)["lines"][0])

    # Both invoices still lack dispatch evidence. The checkpoint predates the external
    # handoff receipts. Review the protected list before reading the eligible details.
    estate.protection(CHECKPOINT_DAY)
    clocks(estate, CHECKPOINT_DAY)
    held_line = only_call(estate, bills[1])["lines"][0]
    share = portal(estate, bills[0], "verification", method="POST")["path"]
    return {
        "account": account,
        "subscription": sub,
        "bills": bills,
        "case": case,
        "held_line": held_line,
        "share": share,
        "batches": batches,
        "receipts": receipts,
    }


def verify_checkpoint(estate, fixture):
    for bill in fixture["bills"]:
        only_call(estate, bill)
        require(
            estate.call("billd", f"/bill-replays/{bill}")["format"]
            == "telco.bill-replay.v1",
            "privacy.original-replay",
        )
    require(
        estate.call("billd", fixture["share"] + "/bundle", role=None)["op"] == "verify",
        "privacy.live-share",
    )
    cases = estate.call("billd", "/billing-objections")
    require(
        any(case["id"] == fixture["case"] for case in cases), "privacy.initial-hold"
    )


def decisions(fixture):
    """Opaque external receipts in observed order, including the authoritative tail."""
    expired, held = fixture["bills"]
    records = [
        {"kind": "dispatch", "bill": expired, "on": "2026-12-01"},
        {"kind": "dispatch", "bill": held, "on": "2027-01-02"},
        {"kind": "hold", "bill": held, "line": fixture["held_line"]},
        {"kind": "revoke", "bill": expired},
        {"kind": "resolve", "case": fixture["case"]},
        {"kind": "expire", "on": EXPIRY_DAY},
    ]
    for number, record in enumerate(records, start=1):
        record["reference"] = str(
            uuid5(UUID(fixture["account"]), f"privacy-receipt-{number}")
        )
    return records


def denied_share(estate, fixture):
    for suffix in ("", "/bundle", "/qr.svg"):
        estate.call("billd", fixture["share"] + suffix, role=None, status=404)


def apply(estate, fixture, record):
    require(record in decisions(fixture), "privacy.unknown-receipt")
    kind = record["kind"]
    ref = record["reference"]
    if kind == "dispatch":
        estate.call(
            "billd",
            f"/invoice-dispatches/{record['bill']}",
            method="PUT",
            status=204,
            body={"dispatched_on": record["on"], "reference": ref},
        )
    elif kind == "hold":
        object_to_line(estate, record["bill"], ref, record["line"])
    elif kind == "revoke":
        portal(estate, record["bill"], "verification", method="DELETE", status=204)
        # Check revocation while the invoice still has a live replay and the link
        # would otherwise still be within its seven-day lifetime.
        denied_share(estate, fixture)
    elif kind == "resolve":
        estate.call(
            "billd",
            f"/billing-objections/{record['case']}/resolution",
            method="PUT",
            status=204,
            body={"reference": ref},
        )
    elif kind == "expire":
        clocks(estate, record["on"])
        estate.call("usaged", "/evn/purge", method="POST")


def verify(estate, fixture):
    expired, held = fixture["bills"]
    body = switch_body(fixture["subscription"], "11")
    original = submit_batch(estate, fixture["batches"][0], body)
    require(original == fixture["receipts"][0], "privacy.retry")
    other = submit_batch(estate, str(uuid4()), body)
    require(other["counts"] == {"duplicate": 1}, "privacy.duplicate")
    for suffix in ("", "?format=pdf"):
        portal(estate, expired, "itemisation" + suffix, status=404)
        estate.call(
            "usaged", f"/evn/bills/{expired}{suffix}", role="customer", status=404
        )
    estate.call("billd", f"/bill-replays/{expired}", status=410)
    portal(estate, expired, "verification", method="POST", status=410)
    denied_share(estate, fixture)
    only_call(estate, held)
    pdf = portal(estate, held, "itemisation?format=pdf")
    require(pdf.startswith(b"%PDF-"), "privacy.held-original")
    require(
        estate.call("billd", f"/bill-replays/{held}")["format"]
        == "telco.bill-replay.v1",
        "privacy.held-replay",
    )
    # The fixture has one expired and one held call. Check physical erasure too,
    # including the classified source that could otherwise reconstruct the detail.
    retained = estate.sql("""
        SELECT (SELECT count(*) FROM usaged.evn_calls),
               (SELECT count(*) FROM billd.usage WHERE usage_id LIKE 'voice:%'),
               (SELECT count(*) FROM billd.voice_replays),
               (SELECT count(*) FROM billd.voice_dedup),
               (SELECT count(*) FROM billd.bill_verification_links)
    """)
    require(retained == "1|1|1|2|0", "privacy.erasure")
