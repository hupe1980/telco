"""Exercise the public evidence CLI with an ephemeral OpenPGP signer and an offline reviewer."""

import argparse
import hashlib
import json
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def run(*command, expected=0):
    result = subprocess.run(command, capture_output=True, check=False, timeout=60)
    if result.returncode != expected:
        raise RuntimeError(
            f"{Path(command[0]).name}: expected {expected}, received {result.returncode}: "
            + result.stdout.decode(errors="replace")[:350]
            + result.stderr.decode(errors="replace")[:350]
        )
    return result.stdout


def exercise(binary, work):
    home = work / "gnupg"
    home.mkdir(mode=0o700)
    gpg = [
        "gpg",
        "--no-options",
        "--homedir",
        home,
        "--batch",
        "--yes",
        "--pinentry-mode",
        "loopback",
        "--passphrase",
        "",
    ]
    try:
        run(
            *gpg,
            "--quick-generate-key",
            "Telco Synthetic Review",
            "ed25519",
            "cert",
            "1d",
        )
        fingerprint = next(
            line.split(":")[9]
            for line in run(*gpg, "--with-colons", "--list-keys").decode().splitlines()
            if line.startswith("fpr:")
        )
        run(*gpg, "--quick-add-key", fingerprint, "ed25519", "sign", "1d")
        keyring = work / "reviewer.gpg"
        keyring.write_bytes(run(*gpg, "--export", fingerprint))
        verify_fixture(binary, work, gpg, keyring, fingerprint)
    finally:
        subprocess.run(["gpgconf", "--homedir", home, "--kill", "all"], check=False)


def verify_fixture(binary, work, gpg, keyring, fingerprint):
    source = ROOT / "samples/assurance"
    review = source / "review.json"
    tariffs = source / "tariffs.json"

    def cli(*args, expected=0):
        return json.loads(run(binary, "evidence", *args, expected=expected))

    def sign(folder, signer=fingerprint):
        run(
            *gpg,
            "--local-user",
            signer,
            "--detach-sign",
            "--output",
            folder / "manifest.sig",
            folder / "manifest.json",
        )

    def verify(folder, expected, pin=fingerprint):
        return cli(
            "verify",
            folder,
            "--keyring",
            keyring,
            "--fingerprint",
            pin,
            expected=expected,
        )

    cases = cli("tariff-check", tariffs)
    assert cases["tariff_cases"] == 6 and all(
        model["passed"] for model in cases["models"]
    )
    pack = work / "pack"
    repeat = work / "repeat"
    prepared = cli("prepare", review, tariffs, "--out", pack, expected=1)
    assert prepared["integrity"] == "unsigned" and prepared["gaps"] == 1
    assert prepared == cli("prepare", review, tariffs, "--out", repeat, expected=1)
    assert all((repeat / f.name).read_bytes() == f.read_bytes() for f in pack.iterdir())
    assert (
        cli("prepare", review, tariffs, "--out", pack, expected=2)["coverage"]
        == "unknown"
    )
    assert verify(pack, 2)["integrity"] == "invalid"
    sign(pack)
    verified = verify(pack, 1)
    assert verified == {**prepared, "integrity": "verified"}
    assert verify(pack, 2, "0" * 40)["coverage"] == "unknown"

    complete_review = json.loads(review.read_bytes())
    evidence = {
        "criterion": "time-standard",
        "source": 11,
        "owner": 2,
        "issuer": 8,
        "period": {"from": "2026-01-01", "until": "2026-10-01"},
        "issued_on": "2026-11-02",
        "original_sha256": "c" * 64,
    }
    complete_review["references"].append(evidence)
    revised = work / "revised.json"
    revised.write_text(json.dumps(complete_review))
    complete = work / "complete"
    closed = cli("prepare", revised, tariffs, "--out", complete)
    assert closed["gaps"] == 0 and closed["coverage"] == "complete"
    sign(complete)
    assert verify(complete, 0) == {**closed, "integrity": "verified"}
    wrong_tariffs = json.loads(tariffs.read_bytes())
    wrong_tariffs["models"][0]["expected_cents"]["sixty_one_seconds"] += 1
    wrong_price = work / "wrong-price.json"
    wrong_price.write_text(json.dumps(wrong_tariffs))
    assert not all(
        m["passed"] for m in cli("tariff-check", wrong_price, expected=1)["models"]
    )
    assert (
        cli("prepare", revised, wrong_price, "--out", work / "price-gap", expected=1)[
            "gaps"
        ]
        > 0
    )
    evidence["period"]["from"] = "2026-02-01"
    revised.write_text(json.dumps(complete_review))
    assert (
        cli("prepare", revised, tariffs, "--out", work / "date-gap", expected=1)["gaps"]
        == 1
    )

    run(*gpg, "--quick-generate-key", "Telco Other Fixture", "ed25519", "sign", "1d")
    other = next(
        line.split(":")[9]
        for line in run(*gpg, "--with-colons", "--list-keys", "Telco Other Fixture")
        .decode()
        .splitlines()
        if line.startswith("fpr:")
    )
    keyring.write_bytes(run(*gpg, "--export", fingerprint, other))
    sign(repeat, other)
    assert verify(repeat, 1, other)["integrity"] == "verified"
    assert verify(repeat, 2)["integrity"] == "invalid"

    # A trusted signer can still send an incorrect report. Repeat verification after
    # authenticating a manifest which correctly records the changed file.
    altered = work / "changed"
    shutil.copytree(pack, altered)
    (altered / "report.html").write_bytes(b"<p>Unzutreffend</p>")
    assert verify(altered, 2)["integrity"] == "invalid"
    manifest = json.loads((altered / "manifest.json").read_bytes())
    entry = next(f for f in manifest["files"] if f["path"] == "report.html")
    content = (altered / "report.html").read_bytes()
    entry.update(bytes=len(content), sha256=hashlib.sha256(content).hexdigest())
    (altered / "manifest.json").write_bytes(
        (json.dumps(manifest, indent=2) + "\n").encode()
    )
    sign(altered)
    assert "Neuberechnung" in verify(altered, 2)["message"]
    manifest["files"].append(entry.copy())
    (altered / "manifest.json").write_bytes(
        (json.dumps(manifest, indent=2) + "\n").encode()
    )
    sign(altered)
    assert verify(altered, 2)["integrity"] == "invalid"
    (altered / "manifest.json").write_bytes((pack / "manifest.json").read_bytes())
    (altered / "manifest.sig").write_bytes((pack / "manifest.sig").read_bytes())
    (altered / "report.html").unlink()
    assert verify(altered, 2)["integrity"] == "invalid"
    (altered / "report.html").write_bytes((pack / "report.html").read_bytes())
    (altered / "unexpected").touch()
    assert verify(altered, 2)["integrity"] == "invalid"
    bad_input = work / "invalid.json"
    forbidden = {
        **json.loads(review.read_bytes()),
        "destination": "private-input-marker",
    }
    bad_input.write_text(json.dumps(forbidden))
    refused = cli("prepare", bad_input, tariffs, "--out", work / "refused", expected=2)
    assert not (work / "refused").exists() and "private-input-marker" not in json.dumps(
        refused
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    binary = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="telco-qa-") as directory:
        exercise(binary, Path(directory))
    print(
        "Offline evidence pack, signing subkey, independent replay and refusals verified."
    )
