//! A closed inventory. Verification returns the exact authenticated bytes used for replay.
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::{Builder, TempDir};

pub(super) type Files = BTreeMap<String, Vec<u8>>;
const PAYLOADS: [&str; 3] = ["report.html", "review.json", "tariffs.json"];
const MANIFEST: &str = "manifest.json";
const SIGNATURE: &str = "manifest.sig";
const MIB: u64 = 1024 * 1024;
const META_LIMIT: u64 = 16 * 1024;

const READ: &str = "Reguläre, lesbare Datei innerhalb der Größenbegrenzung erforderlich.";
const INVENTORY: &str = "Dateibestand des Prüfpakets ist unzulässig oder unvollständig.";
const INVALID: &str = "Manifest, Dateigrößen oder SHA-256-Prüfsummen stimmen nicht überein.";
const SIGNER: &str = "Signatur mit unabhängig bestätigtem Hauptschlüssel erforderlich.";
const STAGING: &str = "Privates Arbeitsverzeichnis konnte nicht angelegt werden.";

#[derive(Serialize)]
struct Manifest {
    format: String,
    files: Vec<Artifact>,
}

#[derive(Serialize)]
struct Artifact {
    path: String,
    bytes: u64,
    sha256: String,
}

fn sha(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        use std::fmt::Write as _;
        write!(hex, "{b:02x}").expect("writing to a string cannot fail");
    }
    hex
}

fn limit(name: &str) -> u64 {
    match name {
        "report.html" => 2 * MIB,
        "review.json" => super::REVIEW_LIMIT,
        "tariffs.json" => super::TARIFF_LIMIT,
        _ => META_LIMIT,
    }
}

fn manifest(files: &Files) -> Result<Vec<u8>, String> {
    if !files.keys().map(String::as_str).eq(PAYLOADS) {
        return Err(INVENTORY.into());
    }
    let mut artifacts = Vec::with_capacity(files.len());
    for (name, data) in files {
        let bytes = data.len() as u64;
        if bytes == 0 || bytes > limit(name) {
            return Err(READ.into());
        }
        artifacts.push(Artifact {
            path: name.clone(),
            bytes,
            sha256: sha(data),
        });
    }
    let mut bytes = serde_json::to_vec_pretty(&Manifest {
        format: "telco.assurance.v1".into(),
        files: artifacts,
    })
    .map_err(|_| INVALID)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn read_bounded(file: File, limit: u64) -> Result<Vec<u8>, String> {
    let meta = file.metadata().map_err(|_| READ)?;
    if !meta.is_file() || meta.len() > limit {
        return Err(READ.into());
    }
    let mut data = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut data)
        .map_err(|_| READ)?;
    if data.len() as u64 > limit {
        return Err(READ.into());
    }
    Ok(data)
}

/// Open the leaf without following links. Parent directories are chosen by the caller.
pub(super) fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    read_bounded(platform::file(path).map_err(|_| READ)?, limit)
}

#[cfg(unix)]
mod platform {
    use super::{BTreeSet, File, Path, READ, io, limit, read_bounded};
    use rustix::fs::{Dir, Mode, OFlags, open, openat};

    fn flags() -> OFlags {
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC
    }

    pub(super) fn file(path: &Path) -> io::Result<File> {
        Ok(File::from(open(path, flags(), Mode::empty())?))
    }

    pub(super) struct Directory(File);
    impl Directory {
        pub(super) fn open(path: &Path) -> io::Result<Self> {
            Ok(Self(File::from(open(
                path.components().as_path(),
                flags() | OFlags::DIRECTORY,
                Mode::empty(),
            )?)))
        }

        pub(super) fn names(&self) -> io::Result<BTreeSet<String>> {
            let mut names = BTreeSet::new();
            for entry in Dir::read_from(&self.0)? {
                let entry = entry?;
                let name = entry.file_name().to_str().map_err(io::Error::other)?;
                if name != "." && name != ".." {
                    super::insert_name(&mut names, name)?;
                }
            }
            Ok(names)
        }

        pub(super) fn read(&self, name: &str) -> Result<Vec<u8>, String> {
            let file = openat(&self.0, name, flags(), Mode::empty()).map_err(|_| READ)?;
            read_bounded(File::from(file), limit(name))
        }
    }

    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    ))]
    pub(super) fn publish(stage: &Path, destination: &Path) -> io::Result<()> {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        Ok(renameat_with(
            CWD,
            stage,
            CWD,
            destination,
            RenameFlags::NOREPLACE,
        )?)
    }

    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    )))]
    pub(super) fn publish(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "rename"))
    }
}

#[cfg(windows)]
mod platform {
    use super::{BTreeSet, File, Path, fs, io, limit, read_file};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::PathBuf;

    fn open(path: &Path, dir: bool) -> io::Result<File> {
        // OPEN_REPARSE_POINT inspects the link itself. Denying delete/write sharing
        // pins the directory and prevents replacing a file while reading it.
        let mut opts = fs::OpenOptions::new();
        opts.read(true)
            .share_mode(1)
            .custom_flags(0x0020_0000 | 0x0200_0000);
        let file = opts.open(path)?;
        let meta = file.metadata()?;
        if meta.file_attributes() & 0x400 != 0 || meta.is_dir() != dir {
            return Err(io::Error::other("reparse-point"));
        }
        Ok(file)
    }

    pub(super) fn file(path: &Path) -> io::Result<File> {
        open(path, false)
    }

    pub(super) struct Directory {
        _handle: File,
        path: PathBuf,
    }
    impl Directory {
        pub(super) fn open(path: &Path) -> io::Result<Self> {
            let path = path.components().as_path();
            Ok(Self {
                _handle: open(path, true)?,
                path: fs::canonicalize(path)?,
            })
        }
        pub(super) fn names(&self) -> io::Result<BTreeSet<String>> {
            let mut names = BTreeSet::new();
            for entry in fs::read_dir(&self.path)? {
                let name = entry?
                    .file_name()
                    .into_string()
                    .map_err(|_| io::Error::other("name"))?;
                super::insert_name(&mut names, &name)?;
            }
            Ok(names)
        }
        pub(super) fn read(&self, name: &str) -> Result<Vec<u8>, String> {
            read_file(&self.path.join(name), limit(name))
        }
    }

    pub(super) fn publish(stage: &Path, destination: &Path) -> io::Result<()> {
        // On Windows persist_noclobber uses MoveFileExW without REPLACE_EXISTING.
        tempfile::TempPath::try_from_path(stage)?
            .persist_noclobber(destination)
            .map_err(Into::into)
    }
}

fn insert_name(names: &mut BTreeSet<String>, name: &str) -> io::Result<()> {
    if !(PAYLOADS.contains(&name) || [MANIFEST, SIGNATURE].contains(&name))
        || !names.insert(name.into())
    {
        return Err(io::Error::other(INVENTORY));
    }
    Ok(())
}

fn private_dir(parent: &Path) -> Result<TempDir, String> {
    let mut builder = Builder::new();
    builder.prefix(".telco-assurance-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(parent).map_err(|_| STAGING.into())
}

fn write_new(dir: &TempDir, name: &str, bytes: &[u8]) -> Result<(), String> {
    let mut file = File::create_new(dir.path().join(name)).map_err(|_| STAGING)?;
    file.write_all(bytes).map_err(|_| STAGING.into())
}

pub(super) fn prepare(out: &Path, files: &Files) -> Result<String, String> {
    let bytes = manifest(files)?;
    let occupied = "Neues Zielverzeichnis angeben. Vorhandene Pakete bleiben erhalten.";
    if out.file_name().is_none() || fs::symlink_metadata(out).is_ok() {
        return Err(occupied.into());
    }
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = private_dir(parent)?;
    for (name, data) in files {
        write_new(&stage, name, data)?;
    }
    write_new(&stage, MANIFEST, &bytes)?;
    platform::publish(stage.path(), out).map_err(|_| occupied)?;
    let _ = stage.keep();
    Ok(sha(&bytes))
}

fn valid_fingerprint(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn signed_by(status: &[u8], fingerprint: &str) -> bool {
    let mut good = 0;
    let mut valid = 0;
    for line in status.split(|b| *b == b'\n') {
        let Some(fields) = line.strip_prefix(b"[GNUPG:] ") else {
            continue;
        };
        // GOODSIG can contain a non-UTF-8 user ID; identity is taken from VALIDSIG.
        if fields.starts_with(b"GOODSIG ") {
            good += 1;
        } else if let Some(line) = fields.strip_prefix(b"VALIDSIG ") {
            let Ok(text) = std::str::from_utf8(line) else {
                return false;
            };
            let f: Vec<_> = text.split_ascii_whitespace().collect();
            if f.len() < 10
                || !f[9].eq_ignore_ascii_case(fingerprint)
                || !matches!(f[7], "8" | "9" | "10")
                || f[8] != "00"
            {
                return false;
            }
            valid += 1;
        }
    }
    good == 1 && valid == 1
}

fn authenticate(
    key: &[u8],
    fingerprint: &str,
    signature: &[u8],
    manifest: &[u8],
) -> Result<(), String> {
    // Accept one binary detached signature with definite packet length. Keep compressed
    // or embedded data away from the verifier and bound its machine-readable output.
    if !single_signature(signature) {
        return Err(SIGNER.into());
    }
    let home = private_dir(&std::env::temp_dir())?;
    write_new(&home, "trusted.gpg", key)?;
    write_new(&home, SIGNATURE, signature)?;
    write_new(&home, MANIFEST, manifest)?;
    let output = Command::new("gpgv")
        .arg("--homedir")
        .arg(home.path())
        .args([
            "--keyring",
            "./trusted.gpg",
            "--status-fd",
            "1",
            "--",
            SIGNATURE,
            MANIFEST,
        ])
        .current_dir(home.path())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| "GnuPG-Prüfprogramm gpgv konnte nicht gestartet werden.")?;
    if output.status.success() && signed_by(&output.stdout, fingerprint) {
        Ok(())
    } else {
        Err(SIGNER.into())
    }
}

fn single_signature(packet: &[u8]) -> bool {
    // OpenPGP signature packet (type 2), in current or legacy framing.
    let (body_len, header_len) = match packet {
        [0x88, len, ..] | [0xc2, len @ 0..=191, ..] => (u64::from(*len), 2),
        [0x89, a, b, ..] => (u64::from(u16::from_be_bytes([*a, *b])), 3),
        [0xc2, a @ 192..=223, b, ..] => ((u64::from(*a) - 192) * 256 + u64::from(*b) + 192, 3),
        [0x8a, a, b, c, d, ..] | [0xc2, 255, a, b, c, d, ..] => (
            u64::from(u32::from_be_bytes([*a, *b, *c, *d])),
            if packet[0] == 0x8a { 5 } else { 6 },
        ),
        _ => return false,
    };
    body_len != 0 && body_len + header_len == packet.len() as u64
}

pub(super) fn verify(
    pack: &Path,
    keyring: &Path,
    fingerprint: &str,
) -> Result<(String, Files), String> {
    if !valid_fingerprint(fingerprint) {
        return Err(SIGNER.into());
    }
    let dir = platform::Directory::open(pack).map_err(|_| INVENTORY)?;
    let names = dir.names().map_err(|_| INVENTORY)?;
    if names.len() != PAYLOADS.len() + 2 {
        return Err(INVENTORY.into());
    }
    let keypath = fs::canonicalize(keyring).map_err(|_| SIGNER)?;
    if keypath.starts_with(fs::canonicalize(pack).map_err(|_| INVENTORY)?) {
        return Err(SIGNER.into());
    }
    let key = read_file(keyring, MIB).map_err(|_| SIGNER)?;
    let bytes = dir.read(MANIFEST)?;
    let signature = dir.read(SIGNATURE)?;
    authenticate(&key, fingerprint, &signature, &bytes)?;
    // Compare to the one canonical encoding computed from the closed inventory.
    // Manifest fields never become OS paths, even when the signer is trusted.
    let mut files = Files::new();
    for name in PAYLOADS {
        files.insert(name.into(), dir.read(name)?);
    }
    if manifest(&files)? != bytes || dir.names().map_err(|_| INVENTORY)? != names {
        return Err(INVALID.into());
    }
    Ok((sha(&bytes), files))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payloads() -> Files {
        PAYLOADS
            .into_iter()
            .map(|name| (name.into(), name.as_bytes().to_vec()))
            .collect()
    }

    #[test]
    fn the_inventory_has_one_canonical_representation_and_closed_names() {
        let files = payloads();
        let encoded = manifest(&files).unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        let rows = parsed["files"].as_array().unwrap();
        assert!(
            rows.iter()
                .map(|r| r["path"].as_str().unwrap())
                .eq(PAYLOADS)
        );
        assert!(
            rows.iter()
                .all(|r| r["sha256"].as_str().unwrap().len() == 64)
        );
        assert_eq!(encoded, manifest(&files).unwrap());
        for bad in [
            "../report.html",
            "/review.json",
            "Review.json",
            "report.html/",
            "manifest.sig",
            "untrusted.gpg",
        ] {
            let mut bad_files = files.clone();
            bad_files.insert(bad.into(), vec![0]);
            assert!(manifest(&bad_files).is_err());
        }
        let mut names = BTreeSet::new();
        assert!(insert_name(&mut names, "report.html").is_ok());
        assert!(insert_name(&mut names, "report.html").is_err());
        assert!(insert_name(&mut names, "../report.html").is_err());
        let mut missing = files;
        missing.remove("tariffs.json");
        assert!(manifest(&missing).is_err());
    }

    #[test]
    fn preparation_rejects_large_inputs_and_never_replaces_a_destination() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("pack");
        let mut invalid = payloads();
        invalid.insert("review.json".into(), vec![0; 1_048_577]);
        assert!(prepare(&out, &invalid).is_err());
        let mut invalid = payloads();
        invalid.insert("tariffs.json".into(), vec![0; 65_537]);
        assert!(prepare(&out, &invalid).is_err());
        assert!(!out.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        let sample = payloads();
        let a = prepare(&out, &sample).unwrap();
        let b = prepare(&dir.path().join("second"), &sample).unwrap();
        assert_eq!(a, b);
        assert!(prepare(&out, &sample).is_err());
        assert_eq!(
            fs::read(out.join(MANIFEST)).unwrap(),
            manifest(&sample).unwrap()
        );
        assert!(!out.join(SIGNATURE).exists());
        let empty = dir.path().join("existing");
        fs::create_dir(&empty).unwrap();
        let staged = private_dir(dir.path()).unwrap();
        assert!(platform::publish(staged.path(), &empty).is_err());
        assert!(empty.is_dir() && staged.path().is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn no_symlinks_at_root_or_leaves_and_no_fifo_read() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let pack = tmp.path().join("pack");
        prepare(&pack, &payloads()).unwrap();
        let alias = tmp.path().join("alias");
        symlink(&pack, &alias).unwrap();
        assert!(platform::Directory::open(&alias).is_err());
        assert!(platform::Directory::open(&alias.join(".")).is_err());
        let dir = platform::Directory::open(&pack).unwrap();
        let path = pack.join("review.json");
        fs::remove_file(&path).unwrap();
        symlink(pack.join("report.html"), &path).unwrap();
        assert!(dir.read("review.json").is_err());
        assert!(read_file(&path, MIB).is_err());
        fs::remove_file(&path).unwrap();
        assert!(
            Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        assert!(dir.read("review.json").is_err());
        let other = tmp.path().join("large");
        fs::write(&other, b"123").unwrap();
        assert!(read_file(&other, 2).is_err());
    }

    #[test]
    fn gpg_status_must_confirm_one_binary_signature_from_the_pinned_primary() {
        let primary = "AB".repeat(20);
        let sub = "CD".repeat(20);
        let status = format!(
            "[GNUPG:] GOODSIG foo Beispiel
[GNUPG:] VALIDSIG {sub} 2026-01-01 1 0 4 0 22 8 00 {primary}
"
        );
        assert!(signed_by(status.as_bytes(), &primary.to_ascii_lowercase()));
        assert!(!signed_by(status.as_bytes(), &sub));
        assert!(!signed_by(
            status.replace("GOODSIG", "EXPKEYSIG").as_bytes(),
            &primary
        ));
        assert!(!signed_by(
            status.replace(" 8 00", " 2 00").as_bytes(),
            &primary
        ));
        assert!(!signed_by(
            status.replace(" 8 00", " 8 01").as_bytes(),
            &primary
        ));
        assert!(!signed_by(status.repeat(2).as_bytes(), &primary));
        assert!(!valid_fingerprint("1234567890ABCDEF"));
    }

    #[test]
    fn only_one_definite_signature_packet_reaches_the_verifier() {
        for packet in [
            &[0x88, 1, 1][..],
            &[0x89, 0, 1, 1],
            &[0x8a, 0, 0, 0, 1, 1],
            &[0xc2, 1, 1],
            &[0xc2, 255, 0, 0, 0, 1, 1],
        ] {
            assert!(single_signature(packet));
            assert!(!single_signature(&packet[..packet.len() - 1]));
            assert!(!single_signature(&[packet, packet].concat()));
        }
        for packet in [
            &[][..],
            &[0xc2, 0],
            &[0xc2, 224, 0],
            &[0x8b, 1, 0],
            &[0xc8, 1, 0],
        ] {
            assert!(!single_signature(packet));
        }
    }
}
