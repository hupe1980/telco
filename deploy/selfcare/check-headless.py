"""File an objection, record the operator's answer and retrieve it in a seeded local demo."""
import argparse
import http.client
import json
import os
import uuid


def request(port, path, method="GET", *, token=None, body=None, status=200):
    headers = {}
    if token is not None:
        headers["Authorization"] = "Bearer " + token
    if body is not None:
        headers["Content-Type"] = "application/json"
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=15)
    try:
        conn.request(method, path, json.dumps(body) if body is not None else None, headers)
        response = conn.getresponse()
        payload = response.read()
        assert response.status == status, (method, path, response.status, status)
        return payload
    finally:
        conn.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--portal-port", default=9406, type=int)
    parser.add_argument("--operator-port", default=9400, type=int)
    parser.add_argument("--operator-prefix", default="/api/billd")
    args = parser.parse_args()
    base = "/api/v1/portal"
    customer = os.environ["TELCO_SELFCARE_TOKEN"]

    def api(path, method="GET", **kwargs):
        raw = request(args.portal_port, path, method, token=customer, **kwargs)
        return json.loads(raw) if raw else None

    assert b"openapi:" in request(args.portal_port, base + "/openapi.yaml")
    request(args.portal_port, base + "/overview", status=401)
    request(args.portal_port, base + "/overview", token="dev-token-0123456789", status=403)
    overview = api(base + "/overview")
    assert overview["unavailable"] == []
    bill = next(b for b in overview["billing"]["bills"] if b["kind"] == "invoice")
    invoice = base + "/bills/" + bill["id"]
    assert api(invoice)["number"] == bill["number"]
    case = str(uuid.uuid4())
    path = f"{invoice}/objections/{case}"
    objection = {"line": 0, "reason": "Bitte erläutern Sie den abgerechneten Zeitraum."}
    receipt = api(path, "PUT", body=objection)
    assert receipt["id"] == case and api(path, "PUT", body=objection) == receipt

    def mailbox_entry():
        mailbox = api(base + "/mailbox")
        assert mailbox["unavailable"] == []
        return next(d for d in mailbox["documents"] if d["data"]["id"] == case)

    received = mailbox_entry()
    assert received["data"]["status"] == "received" and received["data"]["read_on"] is None
    api(received["read_path"], "PUT", status=204)
    answer = "Die Position umfasst die auf der Rechnung angegebenen Leistungstage."
    request(args.operator_port, f"{args.operator_prefix}/billing-objections/{case}/decision", "PUT",
            token="dev-token-0123456789", body={"answer": answer}, status=204)
    answered = mailbox_entry()
    assert answered["ref"] == received["ref"] and answered["read_path"] != received["read_path"]
    assert answered["data"]["answer"] == answer and answered["data"]["read_on"] is None
    api(answered["read_path"], "PUT", status=204)
    assert mailbox_entry()["data"]["read_on"]
    print("Headless portal passed scoped invoice, replayed objection, answer and versioned read receipt.")


if __name__ == "__main__":
    main()
