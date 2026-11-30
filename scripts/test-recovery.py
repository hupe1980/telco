"""Fast regression checks for independent receipt controls and the public report."""

import contextlib
import io
import json
import runpy
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

drill = runpy.run_path(str(Path(__file__).with_name("check-recovery.py")))


class RecoveryTests(unittest.TestCase):
    def test_control_requires_the_complete_ordered_interval_for_this_checkpoint(self):
        rows = [{"seq": n, "reference": n * 10} for n in range(1, 4)]
        head = drill["anchor"]("one", rows)
        check = drill["check_receipts"]
        check("one", rows, head)
        for observed in (
            rows[:-1],
            rows[1:],
            rows[::-1],
            [*rows, rows[0]],
            [rows[0], {"seq": 2, "reference": 1}, rows[2]],
        ):
            with self.assertRaises(drill["Blocked"]):
                check("one", observed, head)
        with self.assertRaises(drill["Blocked"]):
            check("two", rows, head)

    def test_hostile_alias_is_rejected_before_contacting_docker(self):
        with (
            patch("recovery_estate.docker") as docker,
            self.assertRaisesRegex(drill["EstateError"], "estate-alias"),
        ):
            drill["Estate"]("../source", image="training")
        docker.assert_not_called()

    def test_limits_are_independent_and_inclusive(self):
        check = drill["limits"]
        check(3, 7, 3, 7)
        for rpo, rto in ((2, 7), (3, 6)):
            with self.assertRaises(drill["Blocked"]):
                check(3, 7, rpo, rto)

    def test_unexpected_failure_is_redacted_and_blocks_the_run(self):
        def failed_source(args, report):
            raise RuntimeError("private-source-url-and-credential")

        output, message = io.StringIO(), io.StringIO()
        argv = [
            "check-recovery",
            "--rto-seconds",
            "300",
            "--rpo-seconds",
            "60",
            "--image",
            "synthetic-image",
        ]
        with (
            patch.object(sys, "argv", argv),
            patch.dict(drill["main"].__globals__, rehearse=failed_source),
            patch("signal.signal"),
            contextlib.redirect_stdout(output),
            contextlib.redirect_stderr(message),
        ):
            self.assertNotEqual(drill["main"](), 0)
        report = json.loads(output.getvalue())
        self.assertEqual(report["result"], "blocked")
        self.assertEqual(report["controls"][-1]["status"], "unknown")
        self.assertNotIn("private-source", output.getvalue() + message.getvalue())


if __name__ == "__main__":
    unittest.main()
