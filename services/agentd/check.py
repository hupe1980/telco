"""Exercise the reply drafter over HTTP with a scripted billd, a scripted model and a temporary journal."""
import argparse
import concurrent.futures
import json
import os
import socket
import subprocess
import tempfile
import threading
import time
import uuid
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

DESK = "operator-test-secret"
BILLING = "billing-test-secret"


def send(url, method="GET", token=DESK):
    try:
        with urlopen(Request(url, method=method, headers={"Authorization": "Bearer " + token}), timeout=15) as answer:
            assert "no-store" in answer.headers["Cache-Control"]
            return answer.status, json.load(answer)
    except HTTPError as error:
        return error.code, json.load(error)


def until(fetch, predicate, timeout=200):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        try:
            value = fetch()
            if predicate(value):
                return value
        except (URLError, ConnectionError):
            pass
        time.sleep(.15)
    raise AssertionError("Timed out waiting for state")


@contextmanager
def daemon(binary, env):
    with subprocess.Popen([binary], env=env) as proc:
        try:
            yield
        finally:
            proc.terminate()
            proc.wait(timeout=10)


def briefing(line, confirmed=True):
    claims = [dict(kind="price", values={"amount": "43.54"}, text="„Glasfaser 1000“ kostet 43,54 €.",
                   cites=[dict(type="rule", book="example-fibre@2026-11", fingerprint="sha256:" + "f" * 64,
                               rule="plan.glasfaser-1000.recurring.base")]),
              dict(kind="proration", values={"active": "27", "of": "31", "from": "2026-10-05", "to": "2026-10-31"},
                   text="Anteilig für 27 von 31 Tagen (05.10.2026–31.10.2026), weil der Vertrag am 05.10.2026 beginnt.",
                   cites=[dict(type="contract", subscription=SUBSCRIPTION, event="start", date="2026-10-05")])]
    verdict = {"status": "confirmed"} if confirmed else {"status": "unknown", "missing": {"reason": "record"}}
    return dict(line=line, item="base", kind="recurring", label="Glasfaser 1000", amount="43.54",
                from_="2026-10-05", to="2026-10-31", verdict=verdict, claims=claims if confirmed else [])


SUBSCRIPTION = "subscription-private-7"
GOOD = "Guten Tag, Ihr Vertrag begann am 05.10.2026. Deshalb berechnen wir 27 von 31 Tagen: 43,54 €."
BAD = "Guten Tag, wir berechnen 28 von 31 Tagen: 43,54 €."


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("--live-url", help="Compatible /v1 endpoint with native JSON Schema support")
    parser.add_argument("--model", default="qwen3:8b")
    args = parser.parse_args()
    ids = [str(uuid.uuid4()) for _ in range(5)]
    calls, reads = [], []
    gate = threading.Event()
    entered = threading.Event()
    state = {"slow": False, "text": GOOD}

    class Peer(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def reply(self, body, status=200):
            data = json.dumps(body).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            try:
                self.wfile.write(data)
            except BrokenPipeError:
                pass  # The test can stop the process during a provider call.

        def do_GET(self):
            assert self.headers["Authorization"] == "Bearer " + BILLING
            _, prefix, bill, resource = self.path.split("/")
            assert (prefix, resource) == ("bills", "explanation")
            reads.append(bill)
            if bill not in ids:
                return self.reply({}, 404)
            lines = [briefing(1, confirmed=bill != ids[1]), briefing(2)]
            for line in lines:
                line["from"] = line.pop("from_")
            self.reply({"number": "RE-PRIVATE", "lines": lines})

        def do_POST(self):
            assert self.path == "/v1/chat/completions"
            raw = self.rfile.read(int(self.headers["Content-Length"]))
            for private in [*ids, DESK, BILLING, SUBSCRIPTION, "RE-PRIVATE", "sha256:"]:
                assert private.encode() not in raw, private
            body = json.loads(raw)
            assert body["model"] == args.model
            calls.append(body["messages"])
            if state["slow"]:
                entered.set()
                gate.wait(timeout=10)
            content = json.dumps({"text": state["text"]})
            self.reply(dict(id="synthetic", object="chat.completion", model=args.model,
                            choices=[dict(index=0, finish_reason="stop", message=dict(role="assistant", content=content))],
                            usage=dict(prompt_tokens=20, completion_tokens=5, total_tokens=25)))

    with ThreadingHTTPServer(("127.0.0.1", 0), Peer) as peer, tempfile.TemporaryDirectory() as tmp:
        threading.Thread(target=peer.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{peer.server_port}"
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        env = dict(os.environ, AGENTD_TOKEN=DESK, AGENTD_BILLD_TOKEN=BILLING, AGENTD_BILLD_URL=base,
                   AGENTD_LISTEN=f"127.0.0.1:{port}", AGENTD_JOURNAL=tmp+"/runs.redb",
                   AGENTD_MODEL=args.model, AGENTD_MODEL_URL=args.live_url or base)
        url = lambda i, line=1: f"http://127.0.0.1:{port}/drafts/{ids[i]}/{line}"
        def read(i, method="GET", line=1):
            status, value = send(url(i, line), method)
            assert status == 200, (status, value)
            return value

        with daemon(args.binary, env):
            first = until(lambda: read(0), lambda r: r["status"] == "ready")
            assert first["briefing"]["claims"][1]["values"]["active"] == "27"
            requests = len(reads)
            assert send(url(0), token="wrong")[0] == 401 and len(reads) == requests
            assert send(url(0, 3))[0] == 404
            assert send(f"http://127.0.0.1:{port}/drafts/{ids[0]}/0")[0] == 400
            assert send(f"http://127.0.0.1:{port}/drafts/{uuid.uuid4()}/1")[0] == 404
            for method in ("GET", "PUT", "DELETE"):
                assert read(1, method)["status"] == "unavailable"
            assert not calls, "an unconfirmed line asked the model"
            with concurrent.futures.ThreadPoolExecutor(2) as workers:
                list(workers.map(lambda _: read(0, "PUT"), range(2)))
            result = until(lambda: read(0), lambda r: r["status"] != "running")
            if args.live_url:
                assert result["status"] in ("completed", "withheld"), result
                print("Live draft:", result.get("draft") or f"withheld at {result.get('value')}")
                peer.shutdown()
                return
            assert result["status"] == "completed" and result["draft"] == GOOD, result
            assert len(calls) == 1, "concurrent starts made more than one model call"
            state["text"] = BAD
            read(0, "PUT", line=2)
            withheld = until(lambda: read(0, line=2), lambda r: r["status"] != "running")
            assert withheld == {"status": "withheld", "value": "28", "briefing": withheld["briefing"]}, withheld
            state.update(slow=True, text=GOOD)
            read(2, "PUT")
            assert entered.wait(timeout=5)
            read(2, "DELETE")
            gate.set()
            cancelled = until(lambda: read(2), lambda r: r["status"] != "running")
            assert cancelled["status"] == "cancelled", cancelled
            count = len(calls)
        env["AGENTD_MODEL"] = "different-deployment-default"
        with daemon(args.binary, env):
            # The model is part of the draft's identity: a new default starts fresh.
            assert until(lambda: read(0), lambda r: True)["status"] == "ready"
        env["AGENTD_MODEL"] = args.model
        with daemon(args.binary, env):
            restored = until(lambda: read(0), lambda r: r["status"] == "completed")
            assert restored == result and len(calls) == count
        gate.clear()
        entered.clear()
        with daemon(args.binary, env):
            until(lambda: read(3), lambda r: r["status"] == "ready")
            read(3, "PUT")
            assert entered.wait(timeout=5)
        gate.set()
        state["slow"] = False
        with daemon(args.binary, env):
            recovered = until(lambda: read(3), lambda r: r["status"] not in ("ready", "running"))
            assert recovered["status"] == "completed", recovered
        print("Drafts checked: shown, withheld, unavailable without a model call, once under concurrency, stopped, resumed.")
        peer.shutdown()


if __name__ == "__main__":
    main()
