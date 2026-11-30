"""Run the destructive-target refusal cases only against private synthetic estates."""

import argparse
import os
import signal
from dataclasses import replace
from unittest import TestCase
from unittest.mock import patch

from recovery_estate import LABEL, Estate, EstateError, docker

check = TestCase()


def removed(estate):
    label = "label=" + LABEL + "=" + estate.token
    check.assertEqual(docker("ps", "-aq", "--filter", label), b"")
    check.assertEqual(docker("network", "ls", "-q", "--filter", label), b"")


def interrupted_setup(image):
    # Interrupt after the engine has created the container but before its ID
    # reaches the caller. Cleanup must still find the owned resources.
    estate = Estate("interrupted", image=image)
    run = estate.run

    def cancel(*args, **kwargs):
        result = run(*args, **kwargs)
        if args[0] == "create":
            os.kill(os.getpid(), signal.SIGTERM)
        return result

    def interrupt(_sig, _frame):
        raise KeyboardInterrupt

    previous = signal.signal(signal.SIGTERM, interrupt)
    try:
        with (
            patch.object(estate, "run", cancel),
            check.assertRaises(KeyboardInterrupt),
            estate,
        ):
            check.fail("Setup wurde trotz Unterbrechung fortgesetzt.")
    finally:
        signal.signal(signal.SIGTERM, previous)
    removed(estate)


def resource_limits(image):
    for options, code in (
        ({"volume_mib": 16}, "postgres-start"),
        ({"timeout_seconds": 0.01}, "time-budget"),
    ):
        estate = Estate("limited", image=image, **options)
        with check.assertRaisesRegex(EstateError, "^" + code + "$"), estate:
            check.fail("Die Instanz überschreitet das vorgegebene Budget.")
        removed(estate)


def quarantined_restore(image):
    with Estate("source", image=image) as source:
        # Only the endpoint column and one row are needed to prove the worker gate.
        source.fixture_sql("""
            CREATE SCHEMA billd;
            CREATE TABLE billd.webhooks (name text, url text);
            INSERT INTO billd.webhooks VALUES ('alt','https://billing.example.invalid/inbox')
        """)
        snapshot = source.dump()
        with Estate("target", image=image, volume_mib=64) as target:
            before = target.sql("SELECT count(*) FROM pg_namespace")
            # Attach the probe to a second disposable, internal network. The target
            # owns both networks so interruption here uses normal label cleanup.
            extra = (
                docker(
                    "network",
                    "create",
                    "--internal",
                    "--label",
                    LABEL + "=" + target.token,
                    target.network + "-extra",
                )
                .decode()
                .strip()
            )
            docker("network", "connect", extra, target.ids["probe"])
            with check.assertRaisesRegex(EstateError, "^network-isolation$"):
                target.restore(snapshot)
            docker("network", "disconnect", extra, target.ids["probe"])
            target.fixture_sql("CREATE TABLE public.kept_control (id int)")
            with check.assertRaisesRegex(EstateError, "^target-occupied$"):
                target.restore(snapshot)
            check.assertEqual(
                target.sql("SELECT to_regclass('public.kept_control')"), "kept_control"
            )
            target.fixture_sql("DROP TABLE public.kept_control")
            with check.assertRaisesRegex(EstateError, "^archive-digest$"):
                target.restore(replace(snapshot, sha256="0" * 64))
            oversized = replace(
                snapshot, content=bytes(target.volume_mib * 1024**2 + 1)
            )
            with check.assertRaisesRegex(EstateError, "^volume-budget$"):
                target.restore(oversized)
            check.assertEqual(target.sql("SELECT count(*) FROM pg_namespace"), before)
            with check.assertRaisesRegex(EstateError, "^outbound-subscriber$"):
                target.restore(snapshot)
            with check.assertRaisesRegex(EstateError, "^outbound-subscriber$"):
                target.start()
            check.assertEqual(set(target.ids), {"postgres", "probe"})
        removed(target)
        check.assertEqual(source.sql("SELECT count(*) FROM billd.webhooks"), "1")
    removed(source)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--image", required=True)
    image = cli.parse_args().image
    interrupted_setup(image)
    resource_limits(image)
    quarantined_restore(image)
    print("Isolationsprüfung bestanden. Alle Testinstanzen wurden entfernt.")
