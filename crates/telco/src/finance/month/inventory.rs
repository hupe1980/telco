//! A bounded snapshot of the files supplied for one offline month review.
use crate::input::MAX_BYTES;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};
use uuid::Uuid;

const MAX_TOTAL: u64 = 256 * 1024 * 1024;
const MAX_FILES: usize = 10_000;
const INVALID: &str = "finance.month-input";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, PartialEq, Eq)]
struct Stamp {
    volume: u64,
    index: u64,
    size: u64,
    modified: SystemTime,
    #[cfg(unix)]
    changed: (i64, i64),
}

impl Stamp {
    fn of(file: &File, directory: bool) -> Result<Self> {
        let meta = file.metadata().map_err(|_| INVALID)?;
        if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
            return Err(INVALID);
        }
        #[cfg(unix)]
        let (volume, index) = (meta.dev(), meta.ino());
        #[cfg(windows)]
        let (volume, index) = {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0
                || !winapi_util::file::typ(file).map_err(|_| INVALID)?.is_disk()
            {
                return Err(INVALID);
            }
            let info = winapi_util::file::information(file).map_err(|_| INVALID)?;
            (info.volume_serial_number(), info.file_index())
        };
        Ok(Self {
            volume,
            index,
            size: meta.len(),
            modified: meta.modified().map_err(|_| INVALID)?,
            #[cfg(unix)]
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }
}

/// Pins a directory while enumerating it or opening a direct child.
struct Directory {
    handle: File,
    #[cfg(windows)]
    path: PathBuf,
}

#[cfg(unix)]
mod platform {
    use super::{Directory, File, Path, io};
    use rustix::fs::{Dir, Mode, OFlags, open, openat};

    pub(super) fn file(parent: Option<&Directory>, path: &Path, dir: bool) -> io::Result<File> {
        let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
        if dir {
            flags |= OFlags::DIRECTORY;
        }
        let fd = match parent {
            Some(parent) => openat(&parent.handle, path, flags, Mode::empty())?,
            None => open(path, flags, Mode::empty())?,
        };
        Ok(File::from(fd))
    }

    impl Directory {
        pub(super) fn names(
            &self,
            mut visit: impl FnMut(&str) -> super::Result<()>,
        ) -> super::Result<()> {
            for entry in Dir::read_from(&self.handle).map_err(|_| super::INVALID)? {
                let entry = entry.map_err(|_| super::INVALID)?;
                let name = entry.file_name().to_str().map_err(|_| super::INVALID)?;
                if name != "." && name != ".." {
                    visit(name)?;
                }
            }
            Ok(())
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::{Directory, File, Path, io};
    use std::{
        os::windows::fs::OpenOptionsExt,
        path::{Component, Prefix},
    };

    pub(super) fn file(parent: Option<&Directory>, path: &Path, _: bool) -> io::Result<File> {
        let joined;
        let path = match parent {
            Some(parent) => {
                joined = parent.path.join(path);
                &joined
            }
            None => path,
        };
        if let Some(Component::Prefix(prefix)) = path.components().next()
            && !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        {
            return Err(io::Error::other("local disk required"));
        }
        // Open the reparse point itself. Deny write and delete sharing while examining it.
        File::options()
            .read(true)
            .share_mode(1)
            .custom_flags(0x0020_0000 | 0x0200_0000)
            .open(path)
    }

    impl Directory {
        pub(super) fn names(
            &self,
            mut visit: impl FnMut(&str) -> super::Result<()>,
        ) -> super::Result<()> {
            // Keep the delete-denying directory handle pinned while enumerating its path.
            super::Stamp::of(&self.handle, true)?;
            for entry in std::fs::read_dir(&self.path).map_err(|_| super::INVALID)? {
                let name = entry.map_err(|_| super::INVALID)?.file_name();
                visit(name.to_str().ok_or(super::INVALID)?)?;
            }
            Ok(())
        }
    }
}

impl Directory {
    fn open(parent: Option<&Self>, path: &Path) -> Result<(Self, Stamp)> {
        // A trailing slash on a symlink must not override NOFOLLOW on Unix.
        let path = path.components().as_path();
        let handle = platform::file(parent, path, true).map_err(|_| INVALID)?;
        let stamp = Stamp::of(&handle, true)?;
        Ok((
            Self {
                handle,
                #[cfg(windows)]
                path: match parent {
                    Some(parent) => parent.path.join(path),
                    None => std::fs::canonicalize(path).map_err(|_| INVALID)?,
                },
            },
            stamp,
        ))
    }
}

fn evidence_file(parent: Option<&Directory>, path: &Path) -> Result<File> {
    platform::file(parent, path.components().as_path(), false).map_err(|_| INVALID)
}

fn add_file(file: &File, total: &mut u64) -> Result<Stamp> {
    let stamp = Stamp::of(file, false)?;
    if stamp.size > MAX_BYTES as u64 || stamp.size > MAX_TOTAL - *total {
        return Err(INVALID);
    }
    *total += stamp.size;
    Ok(stamp)
}

#[derive(PartialEq, Eq)]
struct Listing {
    directory: Stamp,
    files: BTreeMap<Uuid, Stamp>,
}

struct Folder {
    directory: Directory,
    listing: Listing,
}

impl Folder {
    fn inspect(root: &Directory, name: &str, total: &mut u64) -> Result<Self> {
        let (directory, stamp) = Directory::open(Some(root), Path::new(name))?;
        let mut files = BTreeMap::new();
        directory.names(|name| {
            let stem = name.strip_suffix(".json").ok_or(INVALID)?;
            let id = Uuid::parse_str(stem).map_err(|_| INVALID)?;
            if files.len() == MAX_FILES || id.to_string() != stem {
                return Err(INVALID);
            }
            let file = evidence_file(Some(&directory), Path::new(name))?;
            if files.insert(id, add_file(&file, total)?).is_some() {
                return Err(INVALID);
            }
            Ok(())
        })?;
        Ok(Self {
            directory,
            listing: Listing {
                directory: stamp,
                files,
            },
        })
    }

    fn read(&self, id: Uuid) -> Result<Option<Vec<u8>>> {
        let Some(stamp) = self.listing.files.get(&id) else {
            return Ok(None);
        };
        let name = format!("{id}.json");
        read_exact_snapshot(
            evidence_file(Some(&self.directory), Path::new(&name))?,
            stamp,
        )
        .map(Some)
    }
}

fn read_exact_snapshot(mut file: File, expected: &Stamp) -> Result<Vec<u8>> {
    if Stamp::of(&file, false)? != *expected {
        return Err(INVALID);
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(expected.size + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() as u64 != expected.size || Stamp::of(&file, false)? != *expected {
        return Err(INVALID);
    }
    Ok(bytes)
}

pub(super) struct Inventory {
    register_path: PathBuf,
    register_stamp: Stamp,
    root_path: PathBuf,
    root_stamp: Stamp,
    // Keep the opened root pinned alongside its two children until the final inventory.
    _root: Directory,
    receipts: Folder,
    imports: Folder,
}

impl Inventory {
    pub(super) fn capture(register: &Path, root: &Path) -> Result<Self> {
        let mut total = 0;
        let register_stamp = add_file(&evidence_file(None, register)?, &mut total)?;
        let (directory, root_stamp) = Directory::open(None, root)?;
        directory.names(|name| {
            if matches!(name, "receipts" | "imports") {
                Ok(())
            } else {
                Err(INVALID)
            }
        })?;
        let receipts = Folder::inspect(&directory, "receipts", &mut total)?;
        let imports = Folder::inspect(&directory, "imports", &mut total)?;
        Ok(Self {
            register_path: register.to_owned(),
            register_stamp,
            root_path: root.to_owned(),
            root_stamp,
            _root: directory,
            receipts,
            imports,
        })
    }

    pub(super) fn ids(&self) -> BTreeSet<Uuid> {
        self.receipts
            .listing
            .files
            .keys()
            .chain(self.imports.listing.files.keys())
            .copied()
            .collect()
    }

    pub(super) fn register(&self) -> Result<Vec<u8>> {
        read_exact_snapshot(
            evidence_file(None, &self.register_path)?,
            &self.register_stamp,
        )
    }

    pub(super) fn receipt(&self, id: Uuid) -> Result<Option<Vec<u8>>> {
        self.receipts.read(id)
    }

    pub(super) fn import(&self, id: Uuid) -> Result<Option<Vec<u8>>> {
        self.imports.read(id)
    }

    pub(super) fn verify(&self) -> Result<()> {
        let now = Self::capture(&self.register_path, &self.root_path)?;
        if now.register_stamp != self.register_stamp
            || now.root_stamp != self.root_stamp
            || now.receipts.listing != self.receipts.listing
            || now.imports.listing != self.imports.listing
        {
            return Err(INVALID);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::{TempDir, tempdir};

    fn layout() -> (TempDir, PathBuf, PathBuf) {
        let dir = tempdir().unwrap();
        let root = dir.path().join("evidence");
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("receipts")).unwrap();
        fs::create_dir(root.join("imports")).unwrap();
        let register = dir.path().join("register.json");
        fs::write(&register, b"register").unwrap();
        (dir, register, root)
    }

    #[test]
    fn same_length_replacement_invalidates_the_initial_review() {
        let (dir, register, root) = layout();
        let id = Uuid::from_u128(1);
        let receipt = root.join("receipts").join(format!("{id}.json"));
        fs::write(&receipt, b"abcd").unwrap();
        let inventory = Inventory::capture(&register, &root).unwrap();
        assert_eq!(inventory.register().unwrap(), b"register");
        assert_eq!(inventory.receipt(id).unwrap().unwrap(), b"abcd");
        assert!(inventory.import(id).unwrap().is_none());
        inventory.verify().unwrap();

        fs::rename(&receipt, dir.path().join("original")).unwrap();
        fs::write(&receipt, b"abcd").unwrap();
        assert!(inventory.receipt(id).is_err());
        assert!(inventory.verify().is_err());
    }

    #[test]
    fn added_evidence_and_changed_register_invalidate_the_snapshot() {
        let (_dir, register, root) = layout();
        let inventory = Inventory::capture(&register, &root).unwrap();
        let later = root
            .join("imports")
            .join(format!("{}.json", Uuid::from_u128(2)));
        fs::write(later, b"later").unwrap();
        assert!(inventory.verify().is_err());
        let inventory = Inventory::capture(&register, &root).unwrap();
        fs::write(&register, b"new register").unwrap();
        assert!(inventory.register().is_err());
        assert!(inventory.verify().is_err());
    }

    #[test]
    fn size_limits_include_register_and_every_listed_file() {
        let (_dir, register, root) = layout();
        let file = File::options().write(true).open(&register).unwrap();
        file.set_len(MAX_BYTES as u64 + 1).unwrap();
        drop(file);
        assert!(Inventory::capture(&register, &root).is_err());
        fs::write(&register, b"x").unwrap();
        let file = File::open(&register).unwrap();
        let mut total = MAX_TOTAL - 1;
        assert!(add_file(&file, &mut total).is_ok());
        assert_eq!(total, MAX_TOTAL);
        assert!(add_file(&file, &mut total).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_links_at_each_supplied_boundary_and_nonregular_files() {
        use std::os::unix::fs::symlink;
        use std::os::unix::net::UnixListener;
        let (dir, register, root) = layout();
        let register_link = dir.path().join("register-link");
        symlink(&register, &register_link).unwrap();
        assert!(Inventory::capture(&register_link, &root).is_err());

        let root_link = dir.path().join("linked-root");
        symlink(&root, &root_link).unwrap();
        assert!(Inventory::capture(&register, &root_link.join(".")).is_err());
        let imports = root.join("imports");
        fs::remove_dir(&imports).unwrap();
        symlink(root.join("receipts"), &imports).unwrap();
        assert!(Inventory::capture(&register, &root).is_err());
        fs::remove_file(&imports).unwrap();
        fs::create_dir(&imports).unwrap();

        let input = imports.join(format!("{}.json", Uuid::from_u128(1)));
        symlink(&register, &input).unwrap();
        assert!(Inventory::capture(&register, &root).is_err());
        fs::remove_file(&input).unwrap();
        let socket = dir.path().join("sock");
        let _listener = UnixListener::bind(&socket).unwrap();
        assert!(Inventory::capture(&socket, &root).is_err());
    }
}
