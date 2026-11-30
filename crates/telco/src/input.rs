//! Bounded regular-file input for CLI commands.

use serde::{Deserialize, Deserializer, Serialize, de};
use std::{fmt, fs::File, io::Read, path::Path};

pub(crate) const MAX_BYTES: usize = 16 * 1024 * 1024;

pub(crate) enum ReadError {
    Unreadable,
    NotRegularOrTooLarge,
    TooLarge,
}

pub(crate) fn read_bounded(path: &Path) -> Result<Vec<u8>, ReadError> {
    read_with_limit(path, MAX_BYTES)
}

pub(crate) fn read_with_limit(path: &Path, limit: usize) -> Result<Vec<u8>, ReadError> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Inspect the opened handle without blocking on a pipe supplied as input.
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed());
    }
    let file = options.open(path).map_err(|_| ReadError::Unreadable)?;
    let metadata = file.metadata().map_err(|_| ReadError::Unreadable)?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Err(ReadError::NotRegularOrTooLarge);
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ReadError::Unreadable)?;
    if bytes.len() > limit {
        return Err(ReadError::TooLarge);
    }
    Ok(bytes)
}

// Serde structs also accept positional arrays. The evidence formats require named JSON fields.
#[derive(Serialize)]
#[serde(transparent)]
pub(crate) struct Object<T>(pub(crate) T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        struct NamedFields<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> de::Visitor<'de> for NamedFields<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("JSON-Objekt")
            }
            fn visit_map<M: de::MapAccess<'de>>(self, fields: M) -> Result<Self::Value, M::Error> {
                T::deserialize(de::value::MapAccessDeserializer::new(fields)).map(Object)
            }
        }
        de.deserialize_map(NamedFields(std::marker::PhantomData))
    }
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        let _ = write!(hex, "{b:02x}");
    }
    hex
}
