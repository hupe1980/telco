"""Disposable, network-isolated PostgreSQL 17 estates for the recovery rehearsal."""

import base64
import hashlib
import json
import math
import re
import secrets
import subprocess
import tempfile
import time
from dataclasses import dataclass, field
from datetime import date
from pathlib import Path
from uuid import UUID

from recovery_handover import RECEIVER

PORTS = {
    "contractd": 9401,
    "billd": 9402,
    "usaged": 9403,
    "chargingd": 9405,
    "portald": 9406,
}
# Stands in for the account system; the probe can ask what it received.
RECEIVER_PORT = 8080
LABEL = "dev.telco.recovery.owner"
DATA = "/var/lib/postgresql/data"
ISOLATED = "com.docker.network.bridge.gateway_mode_ipv4"
ROOT = Path(__file__).resolve().parents[1]
# The extensions init.sql installs; a restore target gets them from the dump instead.
EXTENSION = re.compile(r"^CREATE EXTENSION IF NOT EXISTS [a-z_]+;\n?", re.M)
HTTP_PROBE = """
import base64, json, sys, urllib.request, urllib.error
p = json.load(sys.stdin)
body = None if p['body'] is None else base64.b64decode(p['body'])
req = urllib.request.Request(p['url'], data=body, headers=p['headers'], method=p['method'])
# A response cannot redirect the probe's credential to another origin.
class Local(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args): return None
client = urllib.request.build_opener(urllib.request.ProxyHandler({}), Local())
try:
    res = client.open(req, timeout=15)
except urllib.error.HTTPError as err:
    res = err
with res:
    data = res.read(8 * 1024 * 1024 + 1)
    if len(data) > 8 * 1024 * 1024: sys.exit(2)
    print(json.dumps([res.status,res.headers.get_content_type(),base64.b64encode(data).decode()]))
"""


class EstateError(RuntimeError):
    """Only stable stage names leave the Docker adapter."""


def docker(*args, data=None, timeout=30):
    try:
        result = subprocess.run(
            ["docker", *args],
            input=data,
            capture_output=True,
            timeout=timeout,
            check=True,
        )
    except subprocess.TimeoutExpired:
        raise EstateError("time-budget") from None
    except (OSError, subprocess.SubprocessError):
        raise EstateError("docker-command") from None
    return result.stdout


def resolve_image(image):
    if not isinstance(image, str) or not re.fullmatch(
        r"[a-zA-Z0-9][a-zA-Z0-9_./:@-]{0,254}", image
    ):
        raise EstateError("image-name")
    identifier = (
        docker("image", "inspect", "--format", "{{.Id}}", image).decode().strip()
    )
    if not re.fullmatch(r"sha256:[a-f0-9]{64}", identifier):
        raise EstateError("image-identity")
    return identifier


@dataclass(frozen=True)
class Archive:
    source: str
    cluster: str
    service_image: str
    pg_image: str
    content: bytes = field(repr=False)
    sha256: str


class Estate:
    def __init__(self, alias, *, image, volume_mib=256, timeout_seconds=300):
        if not isinstance(alias, str) or not re.fullmatch(
            r"[a-z][a-z0-9-]{0,31}", alias
        ):
            raise EstateError("estate-alias")
        if type(volume_mib) is not int or not 16 <= volume_mib <= 1024:
            raise EstateError("volume-budget")
        if not math.isfinite(timeout_seconds) or not 0 < timeout_seconds <= 3600:
            raise EstateError("time-budget")
        self.alias = alias
        self.image = resolve_image(image)
        self.pg_image = resolve_image("postgres:17")
        self.helper_image = resolve_image("python:3.13-slim")
        self.volume_mib = volume_mib
        self.timeout_seconds = timeout_seconds
        self.deadline = 0
        self.token = secrets.token_hex(12)
        self.network = "telco-drill-" + self.token
        self.network_id = None
        self.ids = {}
        self.roles = {
            name: secrets.token_hex(24)
            for name in (
                "operator",
                "booking",
                "switch",
                "mediation",
                "customer",
                "reviewer",
                "reply-delivery",
                "charging",
                "charging-client",
                "outage-receipt",
                "handoff",
                "inbox",
                "webhook",
            )
        }
        self.account = None
        self.day = "2026-10-01"
        self.passwords = {
            svc + suffix: secrets.token_hex(24)
            for svc in PORTS
            if svc != "portald"
            for suffix in ("_owner", "_app")
        }
        self.tmp = None
        self.loaded = False

    def run(self, *args, data=None):
        left = self.deadline - time.monotonic()
        if left <= 0:
            raise EstateError("time-budget")
        return docker(*args, data=data, timeout=left)

    def __enter__(self):
        try:
            self.deadline = time.monotonic() + self.timeout_seconds
            self.tmp = tempfile.TemporaryDirectory(prefix="telco-rehearsal-")
            self._protection_file(self.day)
            self.network_id = (
                self.run(
                    "network",
                    "create",
                    "--internal",
                    "--ipv6=false",
                    "--opt",
                    ISOLATED + "=isolated",
                    "--label",
                    LABEL + "=" + self.token,
                    self.network,
                )
                .decode()
                .strip()
            )
            self._isolation()
            self._create(
                "postgres",
                self.pg_image,
                [
                    "POSTGRES_USER=telco_owner",
                    "POSTGRES_DB=telco",
                    "POSTGRES_PASSWORD=" + secrets.token_hex(24),
                ],
                ["postgres", "-c", "max_connections=200"],
                ["--tmpfs", DATA + f":rw,nosuid,nodev,size={self.volume_mib}m"],
            )
            self._create(
                "probe", self.helper_image, [], ["sleep", "infinity"], ["--read-only"]
            )
            self._wait_db()
            init = (ROOT / "deploy/postgres/init.sql").read_text()
            # Extensions and all domain objects come from the dump on restore.
            init = EXTENSION.sub("", init)
            for role, password in self.passwords.items():
                init = init.replace(
                    "PASSWORD '" + role + "'", "PASSWORD '" + password + "'"
                )
            self.fixture_sql(init)
            self.cluster = self.sql("SELECT system_identifier FROM pg_control_system()")
            self._isolation()
            return self
        except BaseException:
            self.close()
            raise

    def __exit__(self, exc_type, exc, tb):
        self.close()

    def close(self):
        # A terminated create client can lose an ID that the engine already allocated.
        # The randomly generated owner label is private to this Estate instance.
        selector = "label=" + LABEL + "=" + self.token
        try:
            containers = (
                docker("ps", "-aq", "--no-trunc", "--filter", selector).decode().split()
            )
            if containers:
                docker("rm", "-f", "-v", *containers, timeout=60)
            self.ids.clear()
            networks = (
                docker("network", "ls", "-q", "--no-trunc", "--filter", selector)
                .decode()
                .split()
            )
            if networks:
                docker("network", "rm", *networks)
            self.network_id = None
        finally:
            if self.tmp:
                self.tmp.cleanup()
                self.tmp = None

    def _create(self, name, image, env, cmd, options=()):
        if name in self.ids:
            raise EstateError("occupied-service")
        args = [
            "create",
            "--name",
            self.network + "-" + name,
            "--label",
            LABEL + "=" + self.token,
            "--network",
            self.network,
            "--network-alias",
            name,
            "--pull=never",
            "--log-opt",
            "max-size=1m",
            "--log-opt",
            "max-file=2",
            *options,
        ]
        for item in env:
            args.extend(["--env", item])
        self.ids[name] = self.run(*args, image, *cmd).decode().strip()
        self.run("start", self.ids[name])

    def _isolation(self):
        n = json.loads(self.run("network", "inspect", self.network_id))[0]
        if (
            n["Id"] != self.network_id
            or n["Name"] != self.network
            or not n["Internal"]
            or n["EnableIPv6"]
            or n["Options"].get(ISOLATED) != "isolated"
            or n["Labels"].get(LABEL) != self.token
            or set(n["Containers"] or {}) - set(self.ids.values())
        ):
            raise EstateError("network-isolation")
        if self.ids:
            inspected = json.loads(self.run("inspect", *self.ids.values()))
            for c in inspected:
                host = c["HostConfig"]
                if (
                    c["Config"]["Labels"].get(LABEL) != self.token
                    or host["Privileged"]
                    or host.get("PortBindings")
                    or host.get("PublishAllPorts")
                    or set(c["NetworkSettings"]["Networks"]) != {self.network}
                ):
                    raise EstateError("network-isolation")
                if c["Id"] == self.ids.get("postgres"):
                    mount = host["Tmpfs"].get(DATA, "")
                    if f"size={self.volume_mib}m" not in mount.split(","):
                        raise EstateError("volume-budget")

    def _wait_db(self):
        # TCP becomes available only after the entrypoint's temporary init server stops.
        while True:
            cid = self.ids["postgres"]
            if (
                self.run("inspect", "--format", "{{.State.Running}}", cid).strip()
                != b"true"
            ):
                raise EstateError("postgres-start")
            try:
                self.run(
                    "exec",
                    cid,
                    "pg_isready",
                    "-h",
                    "127.0.0.1",
                    "-U",
                    "telco_owner",
                    "-d",
                    "telco",
                )
                return
            except EstateError:
                time.sleep(0.15)

    def _sql(self, sql, readonly):
        args = ["exec", "-i"]
        if readonly:
            args.extend(["-e", "PGOPTIONS=-c default_transaction_read_only=on"])
        args.extend(
            [
                self.ids["postgres"],
                "psql",
                "-X",
                "-qAt",
                "-v",
                "ON_ERROR_STOP=1",
                "-U",
                "telco_owner",
                "-d",
                "telco",
            ]
        )
        return self.run(*args, data=sql.encode()).decode().strip()

    def sql(self, query):
        return self._sql(query, True)

    def fixture_sql(self, query):
        """Setup and fault injection for private synthetic fixtures."""
        return self._sql(query, False)

    def _protection_file(self, day):
        reviewed = date.fromisoformat(day)
        path = Path(self.tmp.name) / "protected.toml"
        path.write_text(
            f'reviewed_on = "{reviewed}"\ndestinations = ["+493012345678"]\n'
        )
        path.chmod(0o644)
        return path

    def protection(self, day):
        self._protection_file(day)
        if "usaged" in self.ids:
            self.stop_worker("usaged")
            self.start_worker("usaged", day=day)

    def _subscriber_check(self):
        # Dynamic endpoints and credentials are never inherited by rehearsal workers.
        for schema in ("contractd", "billd"):
            table = schema + ".webhooks"
            if (
                self.sql(f"SELECT to_regclass('{table}')")
                and self.sql(f"SELECT count(*) FROM {table}") != "0"
            ):
                raise EstateError("outbound-subscriber")

    def start(self, account=None, day="2026-10-01"):
        if any(s in self.ids for s in PORTS):
            raise EstateError("occupied-service")
        self._isolation()
        self._subscriber_check()
        if account is not None:
            self.account = str(UUID(str(account)))
        self.day = date.fromisoformat(day).isoformat()
        self._protection_file(self.day)
        if not self.loaded:
            self.fixture_sql(
                "".join(EXTENSION.findall((ROOT / "deploy/postgres/init.sql").read_text()))
            )
        if "receiver" not in self.ids:
            self._create(
                "receiver",
                self.helper_image,
                [],
                ["python", "-c", RECEIVER],
                ["--read-only", "--cap-drop", "ALL"],
            )
        for svc in PORTS:
            self.start_worker(svc)

    def stop_worker(self, name):
        if name not in PORTS or name not in self.ids:
            raise EstateError("unknown-service")
        cid = self.ids[name]
        self.run("rm", "-f", "-v", cid)
        del self.ids[name]

    def stop_workers(self):
        for svc in reversed(PORTS):
            if svc in self.ids:
                self.stop_worker(svc)

    def start_worker(self, name, *, day=None):
        if name not in PORTS:
            raise EstateError("unknown-service")
        self._isolation()
        self._subscriber_check()
        env = self._env(name, day or self.day)
        opts = [
            "--read-only",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--entrypoint",
            "/usr/local/bin/" + name,
        ]
        if name == "usaged":
            path = Path(self.tmp.name).resolve() / "protected.toml"
            opts += ["--mount", f"type=bind,src={path},dst=/protected.toml,readonly"]
        self._create(name, self.image, [k + "=" + v for k, v in env.items()], [], opts)
        while True:
            cid = self.ids[name]
            if (
                self.run("inspect", "--format", "{{.State.Running}}", cid).strip()
                != b"true"
            ):
                raise EstateError(name + "-start")
            try:
                self.run("exec", cid, "/usr/local/bin/" + name, "healthcheck")
                return
            except EstateError:
                time.sleep(0.15)

    def _env(self, name, day):
        listen = "0.0.0.0:" + str(PORTS[name])
        base = {"TELCO_ENVIRONMENT": "development", "TELCO_LISTEN": listen}
        if name == "portald":
            return dict(
                base,
                TELCO_BILLD_URL="http://billd:9402",
                TELCO_USAGED_URL="http://usaged:9403",
                TELCO_CONTRACTD_URL="http://contractd:9401",
            )

        def db(role):
            return (
                "postgres://"
                + role
                + ":"
                + self.passwords[role]
                + "@postgres:5432/telco"
            )

        r = self.roles
        roles = {
            "contractd": ["booking"],
            "billd": ["mediation", "reviewer", "reply-delivery", "charging", "outage-receipt"],
            "usaged": ["switch"],
            "chargingd": ["charging-client", "booking"],
        }[name]
        api = [f"desk operator {r['operator']}"] + [
            f"{role} {role} {r[role]}" for role in roles
        ]
        if self.account and name in ("contractd", "billd", "usaged"):
            api.append(f"fixture customer:{self.account} {r['customer']}")
        base.update(
            TELCO_API_KEYS="; ".join(api),
            TELCO_WEBHOOK_KEY=r["webhook"],
            TELCO_CLOCK="test:" + day,
            TELCO_DATABASE_URL=db(name + "_app"),
            TELCO_MIGRATION_URL=db(name + "_owner"),
        )
        if name == "contractd":
            base.update(
                TELCO_OPERATOR="deploy/operator.example.toml",
                TELCO_BILLD_URL="http://billd:9402",
                TELCO_BILLD_TOKEN=r["outage-receipt"],
                TELCO_SUBSCRIBERS="billd=http://billd:9402/inbox",
                TELCO_SUBSCRIBER_BILLD_SECRET=r["inbox"],
            )
        if name == "billd":
            base.update(
                TELCO_CHARGING_URL="http://chargingd:9405",
                TELCO_HANDOFF_URL=f"http://receiver:{RECEIVER_PORT}/v1",
                TELCO_HANDOFF_SECRET="whsec_"
                + base64.b64encode(bytes.fromhex(r["handoff"])).decode(),
                TELCO_HANDOFF_TOKEN=r["handoff"],
                TELCO_BOOKING_TOKEN=r["booking"],
                TELCO_SOURCE_URL="http://contractd:9401",
                TELCO_SOURCE_TOKEN=r["operator"],
                TELCO_INBOX_SECRETS=r["inbox"],
                TELCO_PRICEBOOKS="pricebooks",
                TELCO_PUBLIC_REPLAY_BOOKS="example-fibre@2026-11",
                TELCO_SELFCARE_ORIGIN="http://127.0.0.1:9407",
            )
        if name == "usaged":
            base.update(
                TELCO_BILLD_URL="http://billd:9402",
                TELCO_MEDIATION_TOKEN=r["mediation"],
                TELCO_VOICE_PLAN="samples/voice/numbering.toml",
                TELCO_EVN_PROTECTED_FILE="/protected.toml",
            )
        if name == "chargingd":
            base.update(
                TELCO_BILLD_URL="http://billd:9402",
                TELCO_CHARGING_TOKEN=r["charging"],
                TELCO_PRICEBOOKS="pricebooks",
            )
        return base

    def customer(self, account):
        account = str(UUID(str(account)))
        if self.account == account:
            return
        self.account = account
        for svc in ("contractd", "billd", "usaged"):
            if svc in self.ids:
                day = self.call(svc, "/clock")["today"]
                self.stop_worker(svc)
                self.start_worker(svc, day=day)

    def call(
        self,
        service,
        path,
        role="operator",
        method="GET",
        body=None,
        status=None,
        *,
        content_type="application/json",
    ):
        port = RECEIVER_PORT if service == "receiver" else PORTS.get(service)
        if port is None or not path.startswith("/") or path.startswith("//"):
            raise EstateError("http-path")
        if body is not None and not isinstance(body, bytes):
            body = json.dumps(body).encode()
        headers = {"Content-Type": content_type}
        if role is not None:
            headers["Authorization"] = "Bearer " + self.roles[role]
        args = {
            "url": f"http://{service}:{port}{path}",
            "method": method,
            "headers": headers,
            "body": None if body is None else base64.b64encode(body).decode(),
        }
        raw = self.run(
            "exec",
            "-i",
            self.ids["probe"],
            "python",
            "-c",
            HTTP_PROBE,
            data=json.dumps(args).encode(),
        )
        code, mime, encoded = json.loads(raw)
        accepted = (
            200 <= code < 300
            if status is None
            else code in ((status,) if isinstance(status, int) else status)
        )
        if not accepted:
            raise EstateError(f"http-{service}-{code}")
        content = base64.b64decode(encoded)
        if not content:
            return None
        return json.loads(content) if mime.endswith("json") else content

    def _stopped(self):
        if any(s in self.ids for s in PORTS):
            raise EstateError("target-in-use")
        self._isolation()

    def dump(self):
        self._stopped()
        cid = self.ids["postgres"]
        filename = DATA + "/rehearsal.dump"
        self.run(
            "exec", cid, "pg_dump", "-U", "telco_owner", "-Fc", "-f", filename, "telco"
        )
        try:
            data = self.run("exec", cid, "cat", filename)
        finally:
            self.run("exec", cid, "rm", "-f", filename)
        return Archive(
            self.alias,
            self.cluster,
            self.image,
            self.pg_image,
            data,
            hashlib.sha256(data).hexdigest(),
        )

    def restore(self, archive):
        self._stopped()
        if (
            not isinstance(archive, Archive)
            or archive.source == self.alias
            or archive.cluster == self.cluster
            or archive.service_image != self.image
            or archive.pg_image != self.pg_image
        ):
            raise EstateError("target-identity")
        if (
            self.sql(
                "SELECT count(*) FROM pg_database WHERE datname NOT IN ('postgres','template0','template1','telco')"
            )
            != "0"
        ):
            raise EstateError("target-occupied")
        if (
            self.sql(
                "SELECT count(*) FROM pg_stat_activity WHERE datname='telco' AND pid<>pg_backend_pid() "
                "AND backend_type='client backend'"
            )
            != "0"
        ):
            raise EstateError("target-in-use")
        if (
            self.loaded
            or self.sql("""
            SELECT count(*) FROM pg_namespace WHERE nspname NOT IN ('public','information_schema')
                AND nspname !~ '^pg_'
            """)
            != "0"
            or self.sql(
                "SELECT count(*) FROM pg_depend WHERE refclassid='pg_namespace'::regclass "
                "AND refobjid='public'::regnamespace"
            )
            != "0"
        ):
            raise EstateError("target-occupied")
        if len(archive.content) > self.volume_mib * 1024**2:
            raise EstateError("volume-budget")
        if hashlib.sha256(archive.content).hexdigest() != archive.sha256:
            raise EstateError("archive-digest")
        self.run(
            "exec",
            "-i",
            self.ids["postgres"],
            "pg_restore",
            "--single-transaction",
            "-U",
            "telco_owner",
            "-d",
            "telco",
            data=archive.content,
        )
        self.loaded = True
        self._subscriber_check()
