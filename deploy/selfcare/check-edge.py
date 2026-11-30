"""Exercise the published Caddyfile with the local identity adapter, headless portal and public upstreams."""
import contextlib
import http.client
import json
from pathlib import Path
import subprocess
import uuid
import time

BASE = Path(__file__).resolve().parent
NODE = "node:22-alpine@sha256:1314fb30ec37592d5845e5a160d522c0e680972aa534549940b8d73bde88481a"
CADDY = "caddy:2-alpine@sha256:003a97808e781aa9f7e75cc2f43d34d461099031faf5e20faefb9f61126836f0"
ACCOUNT = str(uuid.uuid4())
TOKEN = "private-customer-" + uuid.uuid4().hex
PASSWORD = "local-example-" + uuid.uuid4().hex
ORIGIN = "https://customer.example"
PEER = """
require('node:http').createServer((req,res)=>{
  res.setHeader('Content-Type','application/json');
  res.setHeader('Cache-Control','public, max-age=60');
  res.end(JSON.stringify({peer:process.env.PEER,path:req.url,auth:req.headers.authorization??null,
    cookie:req.headers.cookie??null,adapter:req.headers['x-telco-customer-authorization']??null}));
}).listen(8080)
"""


def docker(*args):
    return subprocess.check_output(["docker", *args], text=True).strip()


def check():
    with contextlib.ExitStack() as resources:
        network = "telco-portal-check-" + uuid.uuid4().hex[:12]
        docker("network", "create", network)
        resources.callback(docker, "network", "rm", network)

        def run(alias, *args):
            cid = docker("run", "-d", "--network", network, "--network-alias", alias, *args)
            resources.callback(docker, "rm", "-f", cid)
            return cid

        run("identity", "-v", f"{BASE}/dev-session.mjs:/adapter.mjs:ro",
            "-e", f"TELCO_SELFCARE_ACCOUNT={ACCOUNT}", "-e", f"TELCO_SELFCARE_TOKEN={TOKEN}",
            "-e", f"TELCO_SELFCARE_PASSWORD={PASSWORD}", NODE, "node", "/adapter.mjs")
        for alias in ("headless", "billing", "contracts"):
            run(alias, "-e", f"PEER={alias}", NODE, "node", "-e", PEER)
        edge = run("portal", "-p", "127.0.0.1::8090", "-v", f"{BASE}/Caddyfile:/etc/caddy/Caddyfile:ro",
                   "-e", "SELFCARE_AUTH=http://identity:8080", "-e", "BILLD_URL=http://billing:8080",
                   "-e", "PORTALD_URL=http://headless:8080",
                   "-e", "CONTRACTD_URL=http://contracts:8080", "-e", f"SELFCARE_ORIGIN={ORIGIN}", CADDY)
        port = int(docker("port", edge, "8090/tcp").split(":")[-1])

        def request(method, path, expected, headers=None, body=None):
            connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
            try:
                connection.request(method, path, body=body, headers=headers or {})
                r = connection.getresponse()
                data = r.read().decode()
                assert r.status == expected, (method, path, r.status, expected)
                return dict(r.getheaders()), data
            finally:
                connection.close()

        # Container startup is asynchronous. Wait for the signed-out route.
        for attempt in range(50):
            try:
                request("GET", "/session", 401)
                break
            except (OSError, AssertionError):
                if attempt == 49:
                    raise
                time.sleep(0.1)
        forged = {"Authorization": "Bearer external", "X-Telco-Customer-Authorization": "Bearer external"}
        incident = f"subscriptions/{uuid.uuid4()}/outages/{uuid.uuid4()}"
        receipt = str(uuid.uuid4())
        claim = f"/api/v1/portal/{incident}/claims/{receipt}"
        signed_out, _ = request("GET", claim, 401, forged)
        assert signed_out["Cache-Control"] == "private, no-store"
        request("GET", "/api/v1/portal/overview", 401, forged)
        request("GET", "/api/billd/selfcare/billing", 404, forged)
        request("GET", "/api/billd/bills", 404)
        request("GET", "/api/contractd/selfcare/cancellations", 404)
        request("GET", "/session", 421, {"Host": "unrelated.example"})
        request("POST", "/login", 403, {"Origin": "https://unrelated.example"})
        request("POST", "/login", 403, {"Origin": "https://unrelated.example", "Sec-Fetch-Site": "same-origin"})
        request("POST", "/login", 403, {"Origin": "null", "Sec-Fetch-Site": "same-origin"})
        request("POST", "/kuendigen", 403, {"Origin": "null"})
        request("POST", "/login", 415, {"Sec-Fetch-Site": "same-origin"})
        invoice = str(uuid.uuid4())
        login_headers, login = request("GET", "/login?bill=" + invoice, 200)
        assert login_headers["Referrer-Policy"] == "strict-origin"
        assert f'name="bill" value="{invoice}"' in login
        _, plain = request("GET", "/login?bill=https://unrelated.example", 200)
        assert 'name="bill"' not in plain
        post_form = {"Origin": ORIGIN, "Content-Type": "application/x-www-form-urlencoded"}
        _, retry = request("POST", "/login", 401, post_form, "password=wrong&bill=" + invoice)
        assert 'aria-describedby="login-error"' in retry and invoice in retry
        invalid, _ = request("POST", "/login", 303, post_form, "password=" + PASSWORD + "&bill=//unrelated.example")
        assert invalid["Location"] == "/"
        headers, _ = request("POST", "/login", 303, post_form, "password=" + PASSWORD + "&bill=" + invoice)
        assert headers["Location"] == "/?bill=" + invoice
        cookie = headers["Set-Cookie"].split(";", 1)[0]
        browser = {"Cookie": cookie, **forged}
        h, body = request("GET", "/session", 200, browser)
        assert json.loads(body) == {"account": ACCOUNT} and TOKEN not in str(h)
        for route in ("overview", f"bills/{invoice}?lang=en", "mailbox", incident, f"{incident}/claims/{receipt}"):
            path = "/api/v1/portal/" + route
            response, body = request("GET", path, 200, browser)
            assert response["Cache-Control"] == "private, no-store"
            assert json.loads(body) == {"path": path, "peer": "headless", "auth": "Bearer " + TOKEN,
                                       "cookie": None, "adapter": None}
        request("GET", f"/api/contractd/outage-claims/{receipt}", 404, browser)
        request("PUT", claim, 403, browser, "{}")
        request("PUT", claim, 403, {**browser, "Origin": "https://unrelated.example"}, "{}")
        _, body = request("PUT", claim, 200, {**browser, "Origin": ORIGIN, "Content-Type": "application/json"}, "{}")
        assert json.loads(body) == {"path": claim, "peer": "headless", "auth": "Bearer " + TOKEN,
                                    "cookie": None, "adapter": None}
        for route, peer in (("/kuendigen", "contracts"), ("/nachrechnen/example/bundle", "billing"),
                            ("/api/v1/portal/openapi.yaml", "headless")):
            headers, body = request("GET", route, 200, browser)
            assert headers["Referrer-Policy"] == ("no-referrer" if peer == "billing" else "strict-origin"), (route, headers["Referrer-Policy"])
            assert json.loads(body) == {"path": route, "peer": peer, "auth": None, "cookie": None, "adapter": None}
        request("POST", "/logout", 403, browser)
        request("POST", "/logout", 303, {**browser, "Origin": ORIGIN})
        request("GET", "/api/v1/portal/overview", 401, browser)
        request("GET", claim, 401, browser)
        print("Customer edge passed session, sign-out, origin, public evidence and private routing checks.")


if __name__ == "__main__":
    check()
