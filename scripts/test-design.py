#!/usr/bin/env python3
"""The design guard is seen to fail: one planted violation per rule, on a copy."""

import shutil
import subprocess
import sys
import tempfile
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from threading import Thread

ROOT = Path(__file__).resolve().parent.parent
GUARD = ROOT / "scripts/check-design.py"
CARD = "web/desk/src/views/Netz.tsx"
KIT = "web/selfcare/public/selfcare.css"


class Design(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.root = Path(self.dir.name)
        for tree in ["web/desk/src", "web/selfcare/public"]:
            shutil.copytree(ROOT / tree, self.root / tree)
        shutil.copy(ROOT / "design.sha256", self.root)

    def run_guard(self, *flags):
        return subprocess.run(
            [sys.executable, "-B", GUARD, "--root", self.root, *flags], capture_output=True, text=True
        )

    def plant(self, name, text):
        with (self.root / name).open("a") as file:
            file.write(text)

    def test_the_repository_passes(self):
        done = self.run_guard()
        self.assertEqual(done.returncode, 0, done.stderr)

    def test_each_violation_is_named(self):
        for name, text, why in [
            ("web/selfcare/public/stack.css", " ", "differs from design.sha256"),
            ("web/desk/src/design/Icon.tsx", "\n", "differs from design.sha256"),
            (CARD, '\nconst a = "bg-[#fff]";\n', "a raw colour"),
            (CARD, '\nconst a = "bg-black/40";\n', "a palette colour"),
            (CARD, '\nconst a = "divide-y divide-line";\n', "divide-line names no token"),
            (CARD, '\nconst a = "hover:bg-panel";\n', "bg-panel names no token"),
            (CARD, '\nconst a = "duration-150";\n', "a raw duration"),
            (CARD, '\nconst a = "text-sm";\n', "outside the type ramp"),
            (CARD, '\nconst a = "font-medium";\n', "a weight outside"),
            (CARD, '\nconst a = <i aria-label="Netz" />;\n', "an accessible name"),
            (CARD, "\nconst a = <i aria-label={`Netz ${1}`} />;\n", "an accessible name"),
            (KIT, "\n.x { color: #123456; }\n", "a raw colour"),
            (KIT, "\n.x { background: white; }\n", "a named colour"),
            (KIT, "\n.x { transition: opacity 90ms; }\n", "a raw duration"),
            (KIT, "\n.x { font-size: 17px; }\n", "a raw font size"),
            (KIT, "\n:root {\n  --critical: green;\n}\n", "redefines the shared token --critical"),
            (KIT, "\n:where(html) {\n  font: revert;\n}\n", "styles the operator's page"),
            (KIT, "\nbody .x {\n  margin: 0;\n}\n", "styles the operator's page"),
            (KIT, '\n@import url("stack.css");\n', "loads stack.css"),
            ("web/selfcare/public/tokens.css", " ", "differs from design.sha256"),
        ]:
            with self.subTest(text=text.strip() or name):
                before = (self.root / name).read_bytes()
                self.plant(name, text)
                done = self.run_guard()
                (self.root / name).write_bytes(before)
                self.assertEqual(done.returncode, 1)
                self.assertIn(why, done.stderr)

    def test_a_half_update_fails_even_when_recorded(self):
        path = self.root / "web/selfcare/public/icons.svg"
        path.write_text(path.read_text().replace("icons.svg ", "icons.svg 0", 1).replace(":", "", 0))
        text = path.read_text()
        stamp = text.split("icons.svg 0", 1)[1][:12]
        path.write_text(text.replace(f"0{stamp}", "0" * 12, 1))
        done = self.run_guard("--write")
        self.assertEqual(done.returncode, 1)
        self.assertIn("different versions", done.stderr)

    def test_screenshots_refuse_an_estate_without_a_test_clock(self):
        class NoClock(BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_error(404)

            def log_message(self, *_):
                pass

        server = HTTPServer(("127.0.0.1", 0), NoClock)
        Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        done = subprocess.run(
            ["bash", ROOT / "scripts/screenshots.sh"],
            capture_output=True,
            text=True,
            env={
                "PATH": "/usr/bin:/bin",
                "TELCO_DESK": f"http://127.0.0.1:{server.server_port}",
                "TELCO_SCREENSHOTS": str(self.root / "shots"),
            },
        )
        self.assertEqual(done.returncode, 1)
        self.assertIn("no test clock", done.stderr)
        self.assertFalse((self.root / "shots").exists())


if __name__ == "__main__":
    unittest.main()
