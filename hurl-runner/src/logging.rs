//! Logging for every `hurl-tools` command, on `tracing`.
//!
//! Levels mean the same everywhere: `error` what failed, `warn` what was surprising,
//! `info` what changed (files written, variables saved), `debug` decisions (which config,
//! which hooks, which entries), `trace` data (arguments, payloads). Logs go to stderr, so
//! they never mix with the LSP and DAP protocols on stdout, or to a file.

use std::path::Path;

use tracing_subscriber::{fmt, EnvFilter};

/// Log filter for every command: a level (`debug`) or per-module directives
/// (`hurl_runner=trace,hurl_lsp=info`). Default `warn`.
pub const LOG_ENV: &str = "HURL_TOOLS_LOG";
/// `json` for one JSON object per line instead of text.
pub const LOG_FORMAT_ENV: &str = "HURL_TOOLS_LOG_FORMAT";
/// Write logs to this file (appended) instead of stderr.
pub const LOG_FILE_ENV: &str = "HURL_TOOLS_LOG_FILE";

/// The levels `--log-level` accepts.
pub const LEVELS: [&str; 6] = ["off", "error", "warn", "info", "debug", "trace"];

/// Finds `--log-level <level>` or `--log-level=<level>` anywhere in `args`, so one flag
/// works before or after the subcommand.
pub fn level_from_args<S: AsRef<std::ffi::OsStr>>(args: &[S]) -> Option<String> {
    let mut it = args
        .iter()
        .map(|a| a.as_ref().to_string_lossy().to_string());
    while let Some(a) = it.next() {
        if a == "--log-level" {
            return it.next();
        }
        if let Some(v) = a.strip_prefix("--log-level=") {
            return Some(v.to_string());
        }
    }
    None
}

/// Whether logs go to a file ([`LOG_FILE_ENV`]) rather than stderr.
static LOGS_TO_FILE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// A warning for the person running the command: one `warning: …` line on stderr. It is
/// logged too only when logs go to a file, so stderr never shows it twice (once as the
/// line, once as a timestamped `WARN` log).
pub fn warn_user(message: &str) {
    eprintln!("warning: {message}");
    if LOGS_TO_FILE.get().copied().unwrap_or(false) {
        tracing::warn!("{message}");
    } else {
        tracing::debug!("{message}");
    }
}

/// Starts logging once for the process. `level` wins over `HURL_TOOLS_LOG`. Calling it
/// again does nothing.
pub fn init(level: Option<&str>) {
    let directives = level
        .map(str::to_string)
        .or_else(|| std::env::var(LOG_ENV).ok())
        .unwrap_or_else(|| "warn".to_string());
    // Hurl's own libraries stay quiet unless asked for by name.
    let filter = EnvFilter::try_new(&directives).unwrap_or_else(|_| {
        eprintln!(
            "hurl-tools: unknown log level {directives:?}; use one of {}",
            LEVELS.join(", ")
        );
        EnvFilter::new("warn")
    });
    let json = std::env::var(LOG_FORMAT_ENV).is_ok_and(|f| f.eq_ignore_ascii_case("json"));
    let file = std::env::var_os(LOG_FILE_ENV).and_then(|p| {
        let p = Path::new(&p).to_path_buf();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&p)
            .ok()
    });
    let _ = LOGS_TO_FILE.set(file.is_some());
    let ansi = file.is_none()
        && std::env::var_os("NO_COLOR").is_none()
        && std::io::IsTerminal::is_terminal(&std::io::stderr());
    let builder = fmt()
        .with_env_filter(filter)
        .with_target(true)
        .with_ansi(ansi);
    let result = match (json, file) {
        (true, Some(f)) => builder
            .json()
            .with_writer(std::sync::Mutex::new(f))
            .try_init(),
        (true, None) => builder.json().with_writer(std::io::stderr).try_init(),
        (false, Some(f)) => builder.with_writer(std::sync::Mutex::new(f)).try_init(),
        (false, None) => builder.with_writer(std::io::stderr).try_init(),
    };
    let _ = result;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_level_anywhere() {
        assert_eq!(
            level_from_args(&["run", "--log-level", "debug", "a.hurl"]),
            Some("debug".into())
        );
        assert_eq!(
            level_from_args(&["--log-level=trace", "lsp"]),
            Some("trace".into())
        );
        assert_eq!(level_from_args(&["run", "a.hurl"]), None);
    }
}
