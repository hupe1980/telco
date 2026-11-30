"""Prove that the publication gate detects a mixed build and a missing download."""

import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
with tempfile.TemporaryDirectory() as temp:
    public = Path(temp) / "public"
    shutil.copytree(ROOT / "target/site", public)
    for artifact, diagnostic in [
        ("search_index.en.js", "Search index"),
        ("docs/voice-imports.md", "Markdown alternate"),
    ]:
        path = public / artifact
        original = path.read_bytes()
        if path.suffix == ".js":
            path.write_bytes(original.replace(b"://", b"://preview.invalid/"))
        else:
            path.unlink()
        result = subprocess.run(
            [sys.executable, ROOT / "scripts/check-site.py", public],
            check=False,
            capture_output=True,
            text=True,
        )
        if result.returncode == 0 or diagnostic not in result.stderr:
            sys.exit(f"Expected the gate to refuse {artifact}: {result.stderr}")
        path.write_bytes(original)
print("Publication regressions passed.")
