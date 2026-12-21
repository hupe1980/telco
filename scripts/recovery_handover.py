"""Closed months and their handover, for the disposable recovery rehearsal.

The account system is another estate with its own backup. What telco must bring back is
exact: every closed month, every number and every handover, and a handover whose answer
was lost is sent again byte for byte, so its receiver takes it once.
"""

import json
from decimal import Decimal
from hashlib import sha256
from uuid import UUID

# Stands in for the account system: keeps a digest of each body by its reference and
# refuses the same reference with other content.
RECEIVER = """
import hashlib, http.server, json
seen = {}
class Receiver(http.server.BaseHTTPRequestHandler):
    def answer(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def do_GET(self):
        self.answer(200, seen)
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        reference = self.headers.get("webhook-id") or self.headers.get("idempotency-key")
        digest = hashlib.sha256(body).hexdigest()
        row = seen.setdefault(reference, {"sha256": digest, "times": 0})
        if row["sha256"] != digest:
            return self.answer(422, {"code": "other-content"})
        row["times"] += 1
        self.answer(200, {})
    def log_message(self, *args):
        pass
http.server.ThreadingHTTPServer(("0.0.0.0", 8080), Receiver).serve_forever()
"""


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


def _deliver(estate):
    """Moving the clock to the day it shows makes billd deliver what waits."""
    clock = estate.call("billd", "/clock")
    estate.call("billd", "/clock", method="PUT", body={"today": clock["today"]})


def prepare(estate, fixture):
    """Every closed month has reached the receiver once. Returns the one to lose."""
    _deliver(estate)
    waiting = estate.call("billd", "/handoffs")
    _require(waiting["connected"] and waiting["items"] == [], "handover.delivery")
    received = estate.call("receiver", "/received", role=None)
    _require(
        len(received) >= 3 and all(row["times"] == 1 for row in received.values()),
        "handover.delivery",
    )
    return str(UUID(fixture["bills"][0]))


def lose_answer(estate, bill):
    """With billd stopped, model losing the answer to a handover the receiver has booked."""
    bill = str(UUID(bill))
    estate.fixture_sql(f"""
        BEGIN;
        ALTER TABLE billd.handoffs DISABLE TRIGGER handoff_delivery_only;
        UPDATE billd.handoffs SET state='waiting', accepted_on=NULL WHERE bill_id='{bill}';
        ALTER TABLE billd.handoffs ENABLE TRIGGER handoff_delivery_only;
        COMMIT;
    """)


def controls(estate):
    """Read the checkpoint without booting any worker. A charge is kept exact and rounded
    once, on its line: a consumer's month adds up the rounded lines."""
    months = _rows(
        estate,
        """
        SELECT b.id,b.billing_account_id AS account,b.period,b.number,b.gross::text,
               encode(sha256(convert_to(b.content::text,'UTF8')),'hex') AS content,b.sha256,
               (SELECT sum(round(c.amount,2))::text FROM billd.bill_charges c WHERE c.bill_id=b.id) AS charges
        FROM billd.bills b ORDER BY b.number
    """,
    )
    _require(len(months) >= 2, "months.original")
    for month in months:
        _require(
            Decimal(month["charges"]) == Decimal(month["gross"]), "months.original"
        )
    series = _rows(
        estate, "SELECT series,last FROM billd.number_series ORDER BY series"
    )
    handovers = _rows(
        estate,
        """
        SELECT reference,kind,bill_id AS bill,state,gross::text,
               encode(sha256(convert_to(batch::text,'UTF8')),'hex') AS batch
        FROM billd.handoffs ORDER BY seq
    """,
    )
    _require(
        {m["id"] for m in months} == {h["bill"] for h in handovers if h["bill"]},
        "months.original",
    )
    # Only opaque identities and digests of private values leave these checks.
    return {
        "months": _digest(months),
        "numbers": _digest(series),
        "handovers": _digest(
            [{k: v for k, v in h.items() if k != "state"} for h in handovers]
        ),
        "closed": len(months),
        "handed_over": len(handovers),
        "pending": [h["reference"] for h in handovers if h["state"] != "accepted"],
    }


def replay(estate, checkpoint):
    """Send the handover whose answer was lost again. Returns what the receiver got."""
    _require(len(checkpoint["pending"]) == 1, "handover.pending")
    reference = checkpoint["pending"][0]
    _deliver(estate)
    _require(controls(estate) == {**checkpoint, "pending": []}, "handover.duplicate")
    # A receiver that knew the reference would have refused other content for it.
    received = estate.call("receiver", "/received", role=None)
    return {"reference": reference, "sha256": received[reference]["sha256"]}


def corrupt_month(estate):
    """Change one amount in a synthetic restored month to exercise the failed control."""
    _require(
        estate.loaded and set(estate.ids) == {"postgres", "probe"},
        "months.damage-target",
    )
    estate.fixture_sql("""
        BEGIN;
        ALTER TABLE billd.bills DISABLE TRIGGER bills_append_only;
        UPDATE billd.bills SET gross=gross+0.01 WHERE number=(SELECT min(number) FROM billd.bills);
        ALTER TABLE billd.bills ENABLE TRIGGER bills_append_only;
        COMMIT;
    """)
