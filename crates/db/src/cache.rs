//! Hash-keyed digest cache at `~/.local/share/snorlax/schema/<profile>.digest`.
//!
//! A hit means no migrations landed since the last launch and startup skips introspection
//! entirely.

use std::fs;
use std::io::ErrorKind;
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
    let bytes = fs::read(cache_path(data_dir, profile)).ok()?;
    let digest: SchemaDigest = serde_json::from_slice(&bytes).ok()?;
    (&digest.hash == expected).then_some(digest)
}

/// Write a digest to the cache, creating the directory if needed.
pub fn store(data_dir: &Path, digest: &SchemaDigest) -> Result<(), DbError> {
    let dir = cache_dir(data_dir);
    fs::create_dir_all(&dir)?;

    let path = cache_path(data_dir, &digest.profile);
    let tmp = dir.join(format!("{}.digest.tmp", digest.profile));

    let bytes = serde_json::to_vec_pretty(digest).map_err(|e| DbError::Cache(e.to_string()))?;
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, &path)?;
    Ok(())
}

/// Delete a profile's cached digest (`ctrl+s` / `/schema` with a forced rebuild).
pub fn invalidate(data_dir: &Path, profile: &str) -> Result<(), DbError> {
    match fs::remove_file(cache_path(data_dir, profile)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_digest(profile: &str, hash: &str) -> SchemaDigest {
        SchemaDigest {
            profile: profile.to_string(),
            database: "appdb".to_string(),
            hash: SchemaHash(hash.to_string()),
            generated_at: 0,
            tables: vec![],
            enums: vec![],
        }
    }

    #[test]
    fn store_then_load_round_trips_on_a_matching_hash() {
        let dir = tempdir();
        let digest = sample_digest("dev", "abc123");
        store(dir.path(), &digest).expect("store");

        let loaded = load(dir.path(), "dev", &SchemaHash("abc123".into()));
        assert_eq!(loaded, Some(digest));
    }

    #[test]
    fn load_misses_on_a_stale_hash() {
        let dir = tempdir();
        let digest = sample_digest("dev", "abc123");
        store(dir.path(), &digest).expect("store");

        let loaded = load(dir.path(), "dev", &SchemaHash("different".into()));
        assert_eq!(loaded, None);
    }

    #[test]
    fn load_misses_on_a_missing_file_without_erroring() {
        let dir = tempdir();
        assert_eq!(load(dir.path(), "nope", &SchemaHash("abc".into())), None);
    }

    #[test]
    fn invalidate_is_idempotent() {
        let dir = tempdir();
        let digest = sample_digest("dev", "abc123");
        store(dir.path(), &digest).expect("store");

        invalidate(dir.path(), "dev").expect("first remove");
        invalidate(dir.path(), "dev").expect("second remove is a no-op, not NotFound");
        assert_eq!(
            load(dir.path(), "dev", &SchemaHash("abc123".into())),
            None
        );
    }

    /// Minimal temp-dir helper so the test doesn't need a `tempfile` dev-dependency.
    struct TempDir(PathBuf);

    impl TempDir {
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tempdir() -> TempDir {
        let mut path = std::env::temp_dir();
        let unique = format!(
            "snorlax-db-cache-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        );
        path.push(unique);
        fs::create_dir_all(&path).expect("create temp dir");
        TempDir(path)
    }
}
