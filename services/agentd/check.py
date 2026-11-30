"""Exercise the investigator over HTTP using synthetic bills and a temporary journal."""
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary")
    parser.add_argument("--live-url", help="Compatible /v1 endpoint with native JSON Schema support")
    parser.add_argument("--model", default="qwen3:8b")
    args = parser.parse_args()
    ids = [str(uuid.uuid4()) for _ in range(10)]
    calls, reads, withdrawn = [], [], set()
    gate = threading.Event()
    entered = threading.Event()
    slow = False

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
            assert (prefix, resource) == ("bills", "investigation-evidence")
            reads.append(bill)
            if bill not in ids:
                return self.reply({}, 404)
            evidence = dict(current=bill, previous="00112233-4455-6677-8899-aabbccddeeff",
                            number="RE-SYNTHETIC", previous_number="RE-PRIOR", prices="gross",
                            seal="a"*64, previous_seal="b"*64, gross_delta="12.34", refusal=None,
                            changes=[dict(kind="discount" if bill == ids[0] else "recurring",
                                          label="Private synthetic label", before="-12.34", after="0",
                                          delta="12.34", old_lines=[1], new_lines=[], final_discount=bill == ids[0])])
            if bill == ids[0]:
                evidence["changes"].insert(0, dict(kind="recurring", label="Synthetic base fee",
                    before="10.00", after="30.00", delta="20.00", old_lines=[2], new_lines=[1], final_discount=False))
                evidence["gross_delta"] = "32.34"
            else:
                evidence["changes"][0].update(before="10.00", after="22.34", new_lines=[1])
            evidence["reconciliation"] = dict(previous_gross="100.00",
                current_gross="132.34" if bill == ids[0] else "112.34",
                position_delta=evidence["gross_delta"], additional_vat_delta=None)
            if bill == ids[5]:
                evidence.update(prices="net", changes=[], gross_delta="-0.30",
                    reconciliation=dict(previous_gross="11.90", current_gross="11.60",
                                        position_delta="0", additional_vat_delta="-0.30"))
            if bill == ids[6]:
                evidence["changes"][0]["delta"] = "12.33"
            if bill == ids[7]:
                evidence["reconciliation"]["current_gross"] = "120.34"
            if bill == ids[8]:
                evidence["changes"][0]["before"] = "10.001"
            if bill == ids[9]:
                evidence["reconciliation"]["additional_vat_delta"] = "0.00"
            if bill in withdrawn:
                evidence.update(refusal="retention", changes=[])
            if bill == ids[4]:
                evidence["current"] = ids[1]
            self.reply(evidence)

        def do_POST(self):
            assert self.path == "/v1/chat/completions"
            raw = self.rfile.read(int(self.headers["Content-Length"]))
            for private in [*ids, DESK, BILLING, "Private synthetic", "RE-SYNTHETIC", "12.34"]:
                assert private.encode() not in raw
            body = json.loads(raw)
            assert body["model"] == args.model
            calls.append(body["messages"])
            if slow:
                entered.set()
                gate.wait(timeout=10)
            shape = body["response_format"]["json_schema"]["schema"]["properties"]
            value = {"index": shape["index"]["maximum"]} if "index" in shape else {"claim": "last_discount_month"}
            self.reply(dict(id="synthetic", object="chat.completion", model=args.model,
                            choices=[dict(index=0, finish_reason="stop", message=dict(role="assistant", content=json.dumps(value)))],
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
        urls = [f"http://127.0.0.1:{port}/investigations/{bill}" for bill in ids]
        def read(i, method="GET"):
            status, value = send(urls[i], method)
            assert status == 200, (status, value)
            return value

        with daemon(args.binary, env):
            until(lambda: read(0), lambda r: r["status"] == "ready")
            assert send(urls[4])[0] == 502
            for method in ("GET", "PUT", "DELETE"):
                assert read(5, method)["status"] == "tax-only"
            for invalid in (6, 7, 8, 9):
                assert send(urls[invalid], "PUT")[0] == 502
            assert not calls
            requests = len(reads)
            assert send(urls[0], token="wrong")[0] == 401 and len(reads) == requests
            with concurrent.futures.ThreadPoolExecutor(2) as workers:
                list(workers.map(lambda _: read(0, "PUT"), range(2)))
            result = until(lambda: read(0), lambda r: r["status"] != "running")
            assert result.get("finding") == {"index": 1, "claim": "last_discount_month"}, result
            read(1, "PUT")
            other = until(lambda: read(1), lambda r: r["status"] != "running")
            if args.live_url:
                assert other.get("finding", {}).get("claim") == "change_only" or other["status"] == "handoff", other
            else:
                assert other["status"] == "handoff" and len(calls) == 4, (other, len(calls))
                slow = True
                read(2, "PUT")
                assert entered.wait(timeout=5)
                read(2, "DELETE")
                gate.set()
                cancelled = until(lambda: read(2), lambda r: r["status"] != "running")
                assert cancelled["status"] == "cancelled", cancelled
            count = len(calls)
        env["AGENTD_MODEL"] = "different-deployment-default"
        with daemon(args.binary, env):
            restored = until(lambda: read(0), lambda r: r["status"] == "completed")
            assert restored == result and len(calls) == count
            withdrawn.add(ids[0])
            assert read(0) == {"status": "handoff", "reason": "retention"}
        if not args.live_url:
            env["AGENTD_MODEL"] = args.model
            gate.clear()
            entered.clear()
            with daemon(args.binary, env):
                until(lambda: read(3), lambda r: r["status"] == "ready")
                read(3, "PUT")
                assert entered.wait(timeout=5)
            gate.set()
            slow = False
            with daemon(args.binary, env):
                recovered = until(lambda: read(3), lambda r: r["status"] not in ("ready", "running"))
                assert recovered["status"] == "handoff" and len(calls) == count + 3, (recovered, len(calls) - count)
                print("Interrupted selection resumed and unsupported claim withheld.")
        peer.shutdown()
        print(f"{args.model if args.live_url else 'Scripted provider'}: {result['finding']['claim']}, "
              f"{other['status']}, journal reopen and evidence withdrawal passed")


if __name__ == "__main__":
    main()
