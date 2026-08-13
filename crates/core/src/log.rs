//! File logging.
//!
//! The TUI owns the terminal, so `eprintln!` is invisible (or worse, corrupts the screen). Every
//! diagnostic goes to a file instead. Logging is off until [`init`] is called and never fails
//! loudly: a broken log must not take the session down.
//!
//! Level comes from `SNORLAX_LOG` (`error`, `warn`, `info`, `debug`, `trace`), defaulting to
//! `info`. `debug` adds per-command tracing; `trace` adds full LLM request and response bodies,
//! which are large and may contain row data.

use std::fmt::Display;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// How much detail reaches the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Level {
    /// Something failed.
    Error = 1,
    /// Something looks wrong but the session continues.
    Warn = 2,
    /// The narrative of the session: connect, sync, prompt, run.
    Info = 3,
    /// Per-command tracing.
    Debug = 4,
    /// Full LLM bodies and row-level detail.
    Trace = 5,
}

impl Level {
    /// Parse a `SNORLAX_LOG` value; unrecognised text falls back to `Info`.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "error" => Self::Error,
            "warn" | "warning" => Self::Warn,
            "debug" => Self::Debug,
            "trace" => Self::Trace,
            _ => Self::Info,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN ",
            Self::Info => "INFO ",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }
}

static SINK: OnceLock<Mutex<File>> = OnceLock::new();
static PATH: OnceLock<PathBuf> = OnceLock::new();
static LEVEL: AtomicU8 = AtomicU8::new(Level::Info as u8);

/// Start logging to `path`, truncating any previous run's file.
///
/// Returns the path on success so the caller can show it. An error here is not fatal — the
/// session simply runs without a log.
///
/// # Errors
/// If the file cannot be created.
pub fn init(path: &Path, level: Level) -> std::io::Result<PathBuf> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = File::create(path)?;
    LEVEL.store(level as u8, Ordering::Relaxed);
    // A second init is a programming error, not a runtime one: keep the first sink.
    let _ = SINK.set(Mutex::new(file));
    let _ = PATH.set(path.to_path_buf());
    Ok(path.to_path_buf())
}

/// Where the log is being written, once [`init`] has run.
#[must_use]
pub fn path() -> Option<&'static Path> {
    PATH.get().map(PathBuf::as_path)
}

/// Whether a level would be recorded. Use to skip building expensive messages.
#[must_use]
pub fn enabled(level: Level) -> bool {
    SINK.get().is_some() && (level as u8) <= LEVEL.load(Ordering::Relaxed)
}

/// Write one line. Silently does nothing when logging is off or the level is too fine.
///
/// `target` is a short subsystem tag (`db`, `llm`, `tui`) that makes the log greppable.
pub fn log(level: Level, target: &str, message: impl Display) {
    if !enabled(level) {
        return;
    }
    let Some(sink) = SINK.get() else { return };
    let Ok(mut file) = sink.lock() else { return };
    // Deliberately not using a date library: seconds since epoch plus millis is enough to
    // correlate with the transcript, and it keeps `core` dependency-free.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    // Redact at the sink rather than at each call site: a credential reaches the log through
    // whichever line the author forgot, so the guarantee has to live where every line passes.
    let _ = writeln!(
        file,
        "{}.{:03} {} [{target}] {}",
        now.as_secs(),
        now.subsec_millis(),
        level.label(),
        redact_secrets(&message.to_string())
    );
    let _ = file.flush();
}

/// Log an error.
pub fn error(target: &str, message: impl Display) {
    log(Level::Error, target, message);
}

/// Log a warning.
pub fn warn(target: &str, message: impl Display) {
    log(Level::Warn, target, message);
}

/// Log a session-narrative line.
pub fn info(target: &str, message: impl Display) {
    log(Level::Info, target, message);
}

/// Log per-command detail.
pub fn debug(target: &str, message: impl Display) {
    log(Level::Debug, target, message);
}

/// Log a full body. Callers should check [`enabled`] first when building the message is costly.
pub fn trace(target: &str, message: impl Display) {
    log(Level::Trace, target, message);
}

/// Strip the password from a connection string so it is safe to log.
///
/// `postgres://user:secret@host/db` becomes `postgres://user:***@host/db`. Anything that does
/// not parse as a URL with credentials is returned unchanged, so this never invents a value.
#[must_use]
pub fn redact_dsn(dsn: &str) -> String {
    let Some((scheme, rest)) = dsn.split_once("://") else {
        return dsn.to_string();
    };
    let Some((credentials, host)) = rest.split_once('@') else {
        return dsn.to_string();
    };
    match credentials.split_once(':') {
        Some((user, _password)) => format!("{scheme}://{user}:***@{host}"),
        None => dsn.to_string(),
    }
}

/// Mask every password that appears inside a larger string.
///
/// [`redact_dsn`] handles a string that *is* a DSN; this one handles a `Debug` dump that happens
/// to contain one, which is how a credential would otherwise reach the log unnoticed.
#[must_use]
pub fn redact_secrets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(scheme_end) = rest.find("://") {
        let after_scheme = scheme_end + 3;
        // Credentials end at the first `@`, and must not run past the end of this URL.
        let authority_end = rest[after_scheme..]
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
            .map_or(rest.len(), |i| after_scheme + i);
        let Some(at) = rest[after_scheme..authority_end].find('@') else {
            out.push_str(&rest[..after_scheme]);
            rest = &rest[after_scheme..];
            continue;
        };
        let credentials = &rest[after_scheme..after_scheme + at];
        out.push_str(&rest[..after_scheme]);
        match credentials.split_once(':') {
            Some((user, _password)) => out.push_str(&format!("{user}:***")),
            None => out.push_str(credentials),
        }
        rest = &rest[after_scheme + at..];
    }

    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_masked_inside_a_debug_dump() {
        let dumped =
            r#"Connect { dsn: "postgresql://postgres:example-password@127.0.0.1:5432/appdb" }"#;
        let clean = redact_secrets(dumped);
        assert!(!clean.contains("example-password"), "{clean}");
        assert!(
            clean.contains("postgres:***@127.0.0.1:5432/appdb"),
            "{clean}"
        );
    }

    #[test]
    fn redacting_handles_several_urls_and_leaves_plain_ones_alone() {
        let text = "a=postgres://u:p@h/db b=http://127.0.0.1:8317/v1/messages c=postgres://h/db";
        let clean = redact_secrets(text);
        assert!(clean.contains("postgres://u:***@h/db"), "{clean}");
        // No credentials in these two, so they must survive byte for byte.
        assert!(
            clean.contains("http://127.0.0.1:8317/v1/messages"),
            "{clean}"
        );
        assert!(clean.contains("postgres://h/db"), "{clean}");
    }

    #[test]
    fn redacting_is_a_no_op_without_urls() {
        assert_eq!(redact_secrets("run [Read] select 1"), "run [Read] select 1");
    }

    #[test]
    fn level_parsing_falls_back_to_info() {
        assert_eq!(Level::parse("debug"), Level::Debug);
        assert_eq!(Level::parse("  TRACE "), Level::Trace);
        assert_eq!(Level::parse("warning"), Level::Warn);
        assert_eq!(Level::parse("nonsense"), Level::Info);
        assert_eq!(Level::parse(""), Level::Info);
    }

    #[test]
    fn levels_order_from_coarse_to_fine() {
        assert!(Level::Error < Level::Info);
        assert!(Level::Info < Level::Trace);
    }

    #[test]
    fn redaction_hides_the_password_and_keeps_everything_else() {
        assert_eq!(
            redact_dsn("postgresql://postgres:example-password@127.0.0.1:5432/appdb"),
            "postgresql://postgres:***@127.0.0.1:5432/appdb"
        );
    }

    #[test]
    fn redaction_leaves_credential_free_strings_alone() {
        for dsn in [
            "postgres://localhost/db",
            "postgres://user@localhost/db",
            "not a dsn at all",
        ] {
            assert_eq!(redact_dsn(dsn), dsn);
        }
    }

    #[test]
    fn logging_before_init_is_a_no_op() {
        // No sink is configured in this test binary, so nothing is enabled and nothing panics.
        assert!(!enabled(Level::Error));
        error("test", "this must not panic or write anywhere");
    }
}
