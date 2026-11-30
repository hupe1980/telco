"""Rehearse a logical checkpoint on disposable, quarantined reference services."""

import argparse
import hashlib
import json
import math
import signal
import sys
import time
from datetime import UTC, datetime
from uuid import uuid4

import recovery_finance as finance
import recovery_privacy as privacy
from recovery_estate import Estate, EstateError, resolve_image

# Only these operator-facing messages may cross the rehearsal boundary.
ACTIONS = {
    "volume-budget": (
        "Betrieb",
        "Platzbedarf des Archivs und Größenlimit des temporären Datenvolumens prüfen.",
    ),
    "time-budget": (
        "Betrieb",
        "Zeitlimit der Testinstanz und Laufzeit des unterbrochenen Schritts prüfen.",
    ),
    "outbound-subscriber": (
        "Betrieb",
        "Externe Webhook-Konfiguration im gesicherten Bestand prüfen. Ziel gesperrt lassen.",
    ),
    "network-isolation": (
        "Betrieb",
        "Netzzuordnung, Gateway-Modus und Portfreigaben des Ziels prüfen.",
    ),
    "setup": ("Betrieb", "Docker und die lokalen Dienst- und Hilfsimages prüfen."),
    "checkpoint": (
        "Betrieb",
        "Quelle anhalten und gesicherten Buchungsstand erneut aufnehmen.",
    ),
    "isolation": ("Betrieb", "Getrennte, leere Zielinstanz und Netzsperre prüfen."),
    "restore": ("Betrieb", "Archiv, freien Speicher und PostgreSQL-Version prüfen."),
    "finance.original": (
        "Finanzen",
        "Originaldateien, Belegnummern und Journal gegen den Kontrollstand prüfen.",
    ),
    "finance.delivery": (
        "Finanzen",
        "Zustellauftrag und unabhängige Buchungsquittung abgleichen.",
    ),
    "receipts": (
        "Betrieb",
        "Fehlende oder abweichende Folgequittungen beim zuständigen System beschaffen.",
    ),
    "privacy.before": (
        "Datenschutz",
        "Freigaben, Einwände und berechtigte Sichten am Sicherungspunkt prüfen.",
    ),
    "privacy.after": (
        "Datenschutz",
        "Zustellung, Aufbewahrung, Löschung und Widerruf in Belegreihenfolge prüfen.",
    ),
    "limits": (
        "Betrieb",
        "Wiederherstellungsdauer und Datenverlustfenster mit den vorgegebenen Grenzen vergleichen.",
    ),
    "refusals": (
        "Betrieb",
        "Ablehnung beschädigter Originale und unvollständiger Kontrollen prüfen.",
    ),
    "cleanup": (
        "Betrieb",
        "Nur die isolierten Ressourcen dieses Probelaufs prüfen und entfernen.",
    ),
}


class Blocked(ValueError):
    """A control found a definite discrepancy."""


def digest(data):
    canonical = json.dumps(data, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(canonical.encode()).hexdigest()


def now():
    return datetime.now(UTC).isoformat(timespec="milliseconds")


def anchor(scope, receipts):
    return {"count": len(receipts), "sha256": digest([scope, receipts])}


def check_receipts(scope, receipts, expected):
    if not receipts or any(row["seq"] != i for i, row in enumerate(receipts, start=1)):
        raise Blocked("receipts")
    if anchor(scope, receipts) != expected:
        raise Blocked("receipts")


def same(left, right):
    if left != right:
        raise Blocked("mismatch")


def limits(rpo, rto, max_rpo, max_rto):
    if rpo > max_rpo or rto > max_rto:
        raise Blocked("limits")


def expect_refusal(function, expected):
    try:
        function()
    except (RuntimeError, ValueError) as err:
        if str(err) == expected:
            return
        raise
    raise Blocked("accepted")


def mark(report, code, evidence, status="pass"):
    owner, action = ACTIONS[code]
    report["controls"].append(
        {
            "attempt": report["attempt"],
            "code": code,
            "status": status,
            "evidence_sha256": digest(evidence) if status == "pass" else None,
            "owner": owner,
            "next_action": action if status != "pass" else None,
        }
    )


def duration(start):
    return math.ceil(time.monotonic() - start)


def rehearse(args, report):
    # These controls remain with the drill controller, outside both clusters.
    run_id = report["run_id"]
    report["stage"] = "setup"
    image = resolve_image(args.image)
    report["image_id"] = image

    def estate(alias):
        return Estate(
            alias,
            image=image,
            volume_mib=args.volume_mib,
            timeout_seconds=args.timeout_seconds,
        )

    print(
        "Quelle aufbauen und synthetischen Abrechnungsmonat abschließen …",
        file=sys.stderr,
    )
    with estate(report["source"]) as source:
        source.start()
        report["stage"] = "privacy.before"
        fixture = privacy.seed(source)
        report["stage"] = "finance.original"
        pending = finance.prepare_finance(source, fixture)
        report["stage"] = "privacy.before"
        privacy.verify_checkpoint(source, fixture)
        source.stop_workers()
        report["stage"] = "checkpoint"
        finance.hold_finance_ack(source, pending)
        checkpoint = finance.finance_controls(source)
        report["checkpoint_at"] = now()
        point = time.monotonic()
        archive = source.dump()
        report["checkpoint"] = {
            "archive_sha256": archive.sha256,
            "postgres_image_id": archive.pg_image,
            "finance_sha256": digest(checkpoint),
            "invoices": checkpoint["bills"],
            "journal_rows": checkpoint["journal_rows"],
            "pending_bookings": len(checkpoint["pending"]),
        }
        print(
            "Sicherung erstellt. Spätere Buchungs- und Datenschutzquittungen erfassen …",
            file=sys.stderr,
        )
        scope = digest(
            [run_id, image, checkpoint, archive.sha256, report["checkpoint_at"]]
        )
        mark(report, "checkpoint", scope)
        report["stage"] = "isolation"
        expect_refusal(lambda: source.restore(archive), "target-identity")
        source.start(account=fixture["account"], day=privacy.CHECKPOINT_DAY)

        report["stage"] = "finance.delivery"
        confirmed = finance.replay_finance(source, checkpoint)
        receipts = [{"seq": 1, "kind": "finance", "result": confirmed}]
        report["stage"] = "privacy.after"
        for decision in privacy.decisions(fixture):
            privacy.apply(source, fixture, decision)
            receipts.append(
                {"seq": len(receipts) + 1, "kind": "privacy", "decision": decision}
            )
        privacy.verify(source, fixture)
        high_water = anchor(scope, receipts)
        report["interruption_at"] = now()
        interrupted_at = time.monotonic()
        report["data_loss_seconds"] = math.ceil(interrupted_at - point)
        report["high_water"] = high_water
        # Source stays stopped until destruction. Targets have separate databases,
        # networks and credentials and never use the source to fill gaps.
        source.stop_workers()

        for attempt in range(1, 3 if args.verify else 2):
            report["attempt"] = attempt
            alias = report["targets"][attempt - 1]
            started = interrupted_at if attempt == 1 else time.monotonic()
            report["_started"] = started
            report["stage"] = "isolation"
            print(
                f"Wiederherstellung {attempt}: Ziel isolieren, Originale und Quittungen prüfen …",
                file=sys.stderr,
            )
            with estate(alias) as target:
                report["stage"] = "restore"
                target.restore(archive)
                mark(report, "restore", scope)
                report["stage"] = "isolation"
                expect_refusal(lambda: target.restore(archive), "target-occupied")
                mark(report, "isolation", [run_id, alias, scope])
                report["stage"] = "finance.original"
                same(finance.finance_controls(target), checkpoint)
                mark(report, "finance.original", checkpoint)
                report["stage"] = "receipts"
                check_receipts(scope, receipts, high_water)
                mark(report, "receipts", high_water)
                target.start(account=fixture["account"], day=privacy.CHECKPOINT_DAY)
                report["stage"] = "privacy.before"
                privacy.verify_checkpoint(target, fixture)
                mark(report, "privacy.before", scope)
                report["stage"] = "finance.delivery"
                same(finance.replay_finance(target, checkpoint), receipts[0]["result"])
                mark(report, "finance.delivery", confirmed)
                report["stage"] = "privacy.after"
                for row in receipts[1:]:
                    privacy.apply(target, fixture, row["decision"])
                privacy.verify(target, fixture)
                mark(report, "privacy.after", high_water)
                elapsed = duration(started)
                report["elapsed_seconds"].append(elapsed)
                del report["_started"]
                report["stage"] = "limits"
                limits(
                    report["data_loss_seconds"],
                    elapsed,
                    args.rpo_seconds,
                    args.rto_seconds,
                )
                mark(report, "limits", [elapsed, report["data_loss_seconds"]])
                report["stage"] = "cleanup"

        if args.verify:
            # Damage only a third disposable restore, after the two positive runs.
            report["stage"] = "refusals"
            print(
                "Fehlerproben mit beschädigtem Beleg und fehlenden Quittungen …",
                file=sys.stderr,
            )
            with estate(report["targets"][-1]) as damaged:
                damaged.restore(archive)
                finance.corrupt_original(damaged)
                expect_refusal(
                    lambda: finance.finance_controls(damaged), "finance.original"
                )
            expect_refusal(
                lambda: check_receipts(scope, receipts[:-1], high_water), "receipts"
            )
            expect_refusal(
                lambda: check_receipts(scope, receipts[:1] + receipts[2:], high_water),
                "receipts",
            )
            rpo, rto = report["data_loss_seconds"], max(report["elapsed_seconds"])
            expect_refusal(lambda: limits(rpo, rto, rpo - 1, rto), "limits")
            expect_refusal(lambda: limits(rpo, rto, rpo, rto - 1), "limits")
            mark(report, "refusals", [scope, high_water, rpo, rto])
        report["stage"] = "cleanup"
    mark(report, "cleanup", run_id)


def nonnegative(value):
    number = int(value)
    if number < 0:
        raise argparse.ArgumentTypeError("Wert muss mindestens 0 sein.")
    return number


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--image", required=True, help="Locally built service image or immutable ID"
    )
    parser.add_argument("--rpo-seconds", type=nonnegative, required=True)
    parser.add_argument("--rto-seconds", type=nonnegative, required=True)
    parser.add_argument("--volume-mib", type=int, default=384)
    parser.add_argument("--timeout-seconds", type=int, default=600)
    parser.add_argument(
        "--verify", action="store_true", help="Restore twice and exercise refusal paths"
    )
    args = parser.parse_args()
    run_id = uuid4().hex
    tag = run_id[:12]
    report = {
        "version": 1,
        "run_id": run_id,
        "scope": "synthetic-logical-checkpoint",
        "source": "src-" + tag,
        "targets": [
            pre + tag
            for pre in (("one-", "two-", "bad-") if args.verify else ("one-",))
        ],
        "rpo_limit_seconds": args.rpo_seconds,
        "rto_limit_seconds": args.rto_seconds,
        "volume_mib": args.volume_mib,
        "timeout_seconds": args.timeout_seconds,
        "checkpoint_at": None,
        "interruption_at": None,
        "elapsed_seconds": [],
        "data_loss_seconds": None,
        "attempt": 0,
        "stage": "setup",
        "controls": [],
    }

    def interrupted(_signum, _frame):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, interrupted)
    try:
        if not __debug__:
            raise Blocked("optimized-python")
        rehearse(args, report)
    except (Exception, KeyboardInterrupt) as err:  # noqa: BLE001 -- only allowlisted diagnostics may leave the drill.
        if (started := report.pop("_started", None)) is not None:
            report["elapsed_seconds"].append(duration(started))
        known_refusal = isinstance(err, EstateError) and str(err) in ACTIONS
        if known_refusal:
            report["stage"] = str(err)
        status = "fail" if known_refusal or isinstance(err, ValueError) else "unknown"
        mark(report, report["stage"], None, status)
        report["result"] = "blocked"
        print(
            "Wiederherstellung gesperrt. " + ACTIONS[report["stage"]][1],
            file=sys.stderr,
        )
    else:
        report["result"] = "passed"
        print("Probe bestanden. Die Zielinstanz wurde entfernt.", file=sys.stderr)
    print(json.dumps(report, sort_keys=True, ensure_ascii=False))
    return int(report["result"] != "passed")


if __name__ == "__main__":
    sys.exit(main())
