"""Verify one opted-in call through the packaged services on an isolated Compose project."""
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4


def request(origin, path, token, method="GET", body=None, *, status=None):
    data = json.dumps(body).encode() if body is not None else None
    req = Request(origin + path, data=data, method=method, headers={
        "Authorization": "Bearer " + token, "Content-Type": "application/json",
    })
    try:
        response = urlopen(req, timeout=30)
    except HTTPError as err:
        if err.code != status:
            raise RuntimeError(f"{method} {path}: {err.code} {err.read()[:250]!r}") from err
        return None
    with response:
        assert status is None or status == response.status, (path, response.status)
        content = response.read()
        if response.headers.get_content_type() == "application/pdf":
            return content
        return json.loads(content) if content else None


def journey(compose, env):
    ports = {"contractd": 9401, "billd": 9402, "usaged": 9403, "portald": 9406}
    operator = "dev-token-0123456789"
    switch = "dev-switch-token-0123456789"
    customer_key = secrets.token_hex(24)

    def origin(service):
        addr = compose("port", service, str(ports[service])).strip()
        return "http://" + addr

    def clocks(day):
        for service in ("contractd", "billd", "usaged"):
            request(origin(service), "/clock", operator, "PUT", {"today": day})

    crm = origin("contractd")
    def create(path, **data):
        return request(crm, path, operator, "POST", data)

    customer = create("/customers", name="Erika Beispiel", street="Testweg 1",
                      postcode="12345", city="Berlin", consumer=True, salutation="sie")["id"]
    account = create("/billing-accounts", customer=customer, invoice_email="test@example.org")["id"]
    contract = create("/contracts", customer=customer, billing_account=account, start="2026-10-01",
                      initial_months=24, notice_months=1, renews=True, summary_before_conclusion=False)["id"]
    create(f"/contracts/{contract}/approval", approved_on="2026-10-03")
    sub = create(f"/contracts/{contract}/subscriptions", product="Glasfaser 1000", plan="glasfaser-1000",
                 book_version="example-fibre@2026-11")["id"]
    create(f"/subscriptions/{sub}/activation", on="2026-10-05")
    env["TELCO_CUSTOMER_KEY"] = f"fixture customer:{account} {customer_key}"
    compose("up", "-d", "--wait", "portald")
    usage, billing, portal = (origin(name) for name in ("usaged", "billd", "portald"))
    clocks("2026-10-05")
    preference = request(usage, f"/evn/preferences/{sub}", operator, "PUT", {
        "mode": "shortened", "declaration": "household_informed", "evidence_ref": str(uuid4())})
    assert preference["effective_on"] == "2026-11-01"
    clocks("2026-11-30")
    batch = f"/voice-batches/{uuid4()}"
    calls = {"records": [{"subscription": sub, "call_id": "fixture-call", "destination": "+491511234567",
                         "answered_at": "2026-11-20T08:30:00+01:00", "seconds": 61}]}
    receipt = request(usage, batch, switch, "PUT", calls)
    assert receipt["counts"] == {"accepted": 1}, receipt
    assert "fixture-call" not in json.dumps(receipt) and "491511234567" not in json.dumps(receipt)
    assert request(usage, f"/voice-batches/{uuid4()}", switch, "PUT", calls)["counts"] == {"duplicate": 1}
    events = request(usage, "/usage/events", operator)["events"]
    assert len(events) == 2
    assert all(event["type"] == "de.telco.usage.batch-reconciled" for event in events)
    assert sum(event["data"] == {"id": batch.rsplit("/", 1)[-1]} for event in events) == 1
    clocks("2026-12-01")
    bills = request(billing, f"/billing-accounts/{account}/bills", operator)
    bill = max(bills, key=lambda b: b["number"])["id"]
    itemisation = f"/api/v1/portal/bills/{bill}/itemisation"
    body = request(portal, itemisation, customer_key)
    assert len(body["calls"]) == 1, body
    call = body["calls"][0]
    assert call["seconds"] == 61 and call["billed_units"] == 120 and call["amount"] == "0.38", call
    assert "491511234567" not in json.dumps(body)
    pdf = request(portal, itemisation + "?format=pdf", customer_key)
    assert pdf.startswith(b"%PDF-")
    if output := os.environ.get("TELCO_EVN_PROOF_OUT"):
        Path(output).write_bytes(pdf)
    request(billing, f"/invoice-dispatches/{bill}", operator, "PUT",
            {"dispatched_on": "2026-12-01", "reference": "fixture-delivery"})
    clocks("2027-06-02")
    request(usage, "/evn/purge", operator, "POST")
    request(portal, itemisation, customer_key, status=404)
    request(billing, f"/bill-replays/{bill}", operator, status=410)
    assert request(usage, batch, switch, "PUT", calls) == receipt
    request(portal, itemisation, customer_key, status=404)
    print("Verified one charge, shortened itemisation, PDF, dispatch, purge and replay.")


def main():
    with tempfile.TemporaryDirectory(prefix="telco-usage-") as directory:
        folder = Path(directory)
        protected = folder / "protected.toml"
        protected.write_text('reviewed_on = "2026-10-01"\ndestinations = ["+493012345678"]\n')
        protected.chmod(0o644)
        services = {name: {"ports": [f"127.0.0.1::{port}"]} for name, port in
                    (("contractd", 9401), ("billd", 9402), ("usaged", 9403))}
        services["usaged"].update(environment={"TELCO_EVN_PROTECTED_FILE": "/fixture/list.toml"},
                                  volumes=[f"{protected}:/fixture/list.toml:ro"])
        override = folder / "compose.json"
        override.write_text(json.dumps({"services": services}))
        env = {**os.environ, "TELCO_PORTAL_PORT": "0", "TELCO_CLOCK": "test:2026-10-01",
               "TELCO_CUSTOMER_KEY": ""}
        command = ["docker", "compose", "-p", "telco-voice-" + secrets.token_hex(5),
                   "-f", "compose.yaml", "-f", str(override)]

        def compose(*args):
            return subprocess.check_output(command + list(args), env=env, text=True)

        try:
            compose("build", "contractd")
            compose("up", "-d", "--wait", "portald")
            journey(compose, env)
        finally:
            compose("down", "-v", "--remove-orphans")


if __name__ == "__main__":
    main()
