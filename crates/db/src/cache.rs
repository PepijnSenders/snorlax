//! Hash-keyed digest cache at `~/.local/share/snorlax/schema/<profile>.digest`.
//!
//! A hit means no migrations landed since the last launch and startup skips introspection
//! entirely.

use std::path::{Path, PathBuf};

use snorlax_core::{SchemaDigest, SchemaHash};

use crate::error::DbError;

/// Directory holding cached digests. `snorlax-store` owns the base data dir; this takes it as an
/// argument so `db` stays free of `dirs`.
#[must_use]
pub fn cache_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("schema")
}

/// Path of one profile's cached digest.
#[must_use]
pub fn cache_path(data_dir: &Path, profile: &str) -> PathBuf {
    cache_dir(data_dir).join(format!("{profile}.digest"))
}

/// Load a cached digest, but only when its hash matches `expected`.
///
/// Returns `Ok(None)` for a miss, a stale hash, or an unreadable/corrupt file — never an error,
/// because every one of those cases just means "rebuild it".
pub fn load(data_dir: &Path, profile: &str, expected: &SchemaHash) -> Option<SchemaDigest> {
    let _ = (data_dir, profile, expected);
    todo!("read the file, deserialize, compare hashes")
}

/// Write a digest to the cache, creating the directory if needed.
pub fn store(data_dir: &Path, digest: &SchemaDigest) -> Result<(), DbError> {
    let _ = (data_dir, digest);
    todo!("create the dir, serialize the digest, write atomically via a temp file + rename")
}

/// Delete a profile's cached digest (`ctrl+s` / `/schema` with a forced rebuild).
pub fn invalidate(data_dir: &Path, profile: &str) -> Result<(), DbError> {
    let _ = (data_dir, profile);
    todo!("remove the cache file, ignoring NotFound")
}
