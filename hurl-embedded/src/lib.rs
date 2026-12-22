//! The Hurl command line, running in-process.
//!
//! The `hurl` crate publishes its engine as a library, but its command-line front end
//! (option parsing, env vars, reports, summary) only exists in the `hurl` binary. We
//! vendor those sources unchanged under `src/vendor` (see `scripts/vendor-hurl-cli.sh`)
//! so `hurl-tools` behaves exactly like the matching Hurl release without requiring a
//! separate `hurl` install.

#![allow(clippy::all, dead_code, unused_imports)]

#[path = "vendor/cli/mod.rs"]
mod cli;
#[path = "vendor/run.rs"]
mod run;

pub mod inspect;

// The binary's `main.rs` defines items (`HurlRun`, exit codes) that `run.rs` reaches
// through `crate::`, so it is included at the crate root.
include!("vendor/entry.rs");

/// The Hurl version this crate embeds.
pub const HURL_VERSION: &str = include_str!("vendor/HURL_VERSION");

/// Runs the Hurl CLI with `args` (the first item is the program name) and returns its
/// exit code: 0 success, 1 command line, 2 parsing, 3 runtime, 4 assert error.
pub fn run_cli<I, T>(args: I) -> std::process::ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    main_with_args(args)
}

/// Environment variable naming a file whose text Hurl runs in place of its input file's,
/// while messages and reports keep the input file's name. hurl-tools sets it when a hook
/// changed a request, so errors point at `api.hurl:12`, not at a temporary copy.
pub const INPUT_TEXT_FROM_ENV: &str = "HURL_TOOLS_INPUT_TEXT_FROM";

thread_local! {
    static INPUT_TEXT_FROM: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs the Hurl CLI in-process like [`run_cli`], reading the input file's text from
/// `text_from` (see [`INPUT_TEXT_FROM_ENV`], which does the same for a child process).
/// Not with `--parallel`: Hurl's workers read their files themselves.
pub fn run_cli_with_text_from<I, T>(args: I, text_from: &std::path::Path) -> std::process::ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    INPUT_TEXT_FROM.with(|t| *t.borrow_mut() = Some(text_from.to_path_buf()));
    let code = run_cli(args);
    INPUT_TEXT_FROM.with(|t| *t.borrow_mut() = None);
    code
}

/// Runs the Hurl CLI in-process like [`run_cli`] (or [`run_cli_with_text_from`] when
/// `text_from` is given), and returns what it wrote to standard error instead of letting
/// it through, so the caller can decide how to show it: hurl-tools holds back the error
/// of an attempt that an `@onError` handler then retries, and shows it as a retry.
///
/// Standard error is redirected at the process level for the duration of the call, so
/// call it from one thread at a time. Where that isn't supported the text goes straight
/// through and the returned string is empty.
pub fn run_cli_capturing_stderr<I, T>(
    args: I,
    text_from: Option<&std::path::Path>,
) -> (std::process::ExitCode, String)
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    let run = move || match text_from {
        Some(p) => run_cli_with_text_from(args, p),
        None => run_cli(args),
    };
    match stderr_capture::Capture::start() {
        Some(capture) => {
            let code = run();
            (code, capture.finish())
        }
        None => (run(), String::new()),
    }
}

/// What a run captured, with the real values. Hurl redacts secrets in its reports and in
/// the cookie jar it writes; a caller that runs a file one request at a time needs the
/// values themselves for the next request.
#[derive(Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Captured {
    /// Name and value of each capture, in order.
    pub captures: Vec<(String, serde_json::Value)>,
    /// Names of the captures that are secret (marked `redact`).
    pub redacted: Vec<String>,
    /// Names of the captures whose value differs in the report, because it is or contains
    /// a secret.
    pub hidden: Vec<String>,
    /// Every secret value of the run, given or captured.
    pub secrets: Vec<String>,
    /// The cookies in the Netscape format, when the written jar has some redacted.
    pub cookies: Option<String>,
    /// The body of every request, as it went out: Hurl's reports have none.
    #[serde(skip)]
    pub sent: Vec<SentBodies>,
}

/// The bodies a request of a file sent, one for each call (a redirect is a call too).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SentBodies {
    /// The file, as Hurl's report names it.
    pub file: String,
    pub calls: Vec<SentBody>,
}

/// One body that was sent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SentBody {
    /// Its start, at most [`SENT_BODY_LIMIT`] bytes; `None` when it is not text.
    pub text: Option<String>,
    /// The size of all of it, in bytes.
    pub size: usize,
}

impl SentBody {
    fn of(bytes: &[u8]) -> Self {
        let kept = &bytes[..bytes.len().min(SENT_BODY_LIMIT)];
        let text = match std::str::from_utf8(kept) {
            Ok(text) => Some(text),
            // Cut inside a character.
            Err(e) if e.error_len().is_none() && kept.len() < bytes.len() => {
                std::str::from_utf8(&kept[..e.valid_up_to()]).ok()
            }
            Err(_) => None,
        };
        Self {
            text: text.map(str::to_string),
            size: bytes.len(),
        }
    }
}

/// The most of a sent body that is kept.
pub const SENT_BODY_LIMIT: usize = 64 * 1024;

thread_local! {
    static CAPTURED: std::cell::RefCell<Captured> = std::cell::RefCell::default();
}

/// Takes what the last run on this thread captured.
pub fn take_captured() -> Captured {
    CAPTURED.with(|c| c.take())
}

/// Called by the CLI when its files have run.
fn keep_captured(runs: &[HurlRun]) {
    let mut out = Captured::default();
    let mut cookies = String::new();
    for run in runs {
        let result = &run.hurl_result;
        for capture in result.entries.iter().flat_map(|e| &e.captures) {
            let value = capture.value.to_json(&[]);
            let secret = result.variables.get(&capture.name);
            if secret.is_some_and(|v| v.is_secret()) {
                out.redacted.push(capture.name.clone());
            }
            out.captures.push((capture.name.clone(), value));
        }
        out.secrets.extend(result.variables.secrets());
        cookies.push_str(&result.cookie_store.to_netscape());
        out.sent.extend(result.entries.iter().map(|e| {
            SentBodies {
                file: run.filename.to_string(),
                calls: e
                    .calls
                    .iter()
                    .map(|c| SentBody::of(&c.request.body))
                    .collect(),
            }
        }));
    }
    out.secrets.sort();
    out.secrets.dedup();
    let secrets: Vec<&str> = out.secrets.iter().map(String::as_str).collect();
    out.hidden = runs
        .iter()
        .flat_map(|r| &r.hurl_result.entries)
        .flat_map(|e| &e.captures)
        .filter(|c| c.value.to_json(&secrets) != c.value.to_json(&[]))
        .map(|c| c.name.clone())
        .collect();
    out.cookies = (cookies.redact(&secrets) != cookies).then_some(cookies);
    CAPTURED.with(|c| c.replace(out));
}

/// Points the process's standard error at a temporary file, and back.
mod stderr_capture {
    use std::io::{Read, Seek, Write};

    pub struct Capture {
        file: std::fs::File,
        #[cfg(any(unix, windows))]
        restored: bool,
        #[cfg(unix)]
        saved: libc::c_int,
        #[cfg(windows)]
        saved: windows_sys::Win32::Foundation::HANDLE,
    }

    impl Capture {
        #[cfg(unix)]
        pub fn start() -> Option<Self> {
            use std::os::fd::AsRawFd;
            let file = tempfile::tempfile().ok()?;
            let _ = std::io::stderr().flush();
            // SAFETY: plain descriptor calls; the saved copy is restored in `finish`.
            unsafe {
                let saved = libc::dup(libc::STDERR_FILENO);
                if saved < 0 {
                    return None;
                }
                if libc::dup2(file.as_raw_fd(), libc::STDERR_FILENO) < 0 {
                    libc::close(saved);
                    return None;
                }
                Some(Self {
                    file,
                    saved,
                    restored: false,
                })
            }
        }

        #[cfg(windows)]
        pub fn start() -> Option<Self> {
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::System::Console::{
                GetStdHandle, STD_ERROR_HANDLE, SetStdHandle,
            };
            let file = tempfile::tempfile().ok()?;
            let _ = std::io::stderr().flush();
            // SAFETY: swaps the standard error handle; Rust's stderr looks it up on each
            // write, and `finish` puts the saved one back.
            unsafe {
                let saved = GetStdHandle(STD_ERROR_HANDLE);
                if SetStdHandle(STD_ERROR_HANDLE, file.as_raw_handle() as _) == 0 {
                    return None;
                }
                Some(Self {
                    file,
                    saved,
                    restored: false,
                })
            }
        }

        #[cfg(not(any(unix, windows)))]
        pub fn start() -> Option<Self> {
            None
        }

        /// Restores standard error and returns what was written to it meanwhile.
        pub fn finish(mut self) -> String {
            let _ = std::io::stderr().flush();
            self.restore();
            let mut bytes = Vec::new();
            let _ = self.file.seek(std::io::SeekFrom::Start(0));
            let _ = self.file.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        }

        #[cfg(unix)]
        fn restore(&mut self) {
            if !self.restored {
                self.restored = true;
                // SAFETY: `saved` is the descriptor `start` duplicated.
                unsafe {
                    libc::dup2(self.saved, libc::STDERR_FILENO);
                    libc::close(self.saved);
                }
            }
        }

        #[cfg(windows)]
        fn restore(&mut self) {
            use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, SetStdHandle};
            if !self.restored {
                self.restored = true;
                // SAFETY: `saved` is the handle `start` replaced.
                unsafe { SetStdHandle(STD_ERROR_HANDLE, self.saved) };
            }
        }

        #[cfg(not(any(unix, windows)))]
        fn restore(&mut self) {}
    }

    impl Drop for Capture {
        // A panic while capturing still gives standard error back.
        fn drop(&mut self) {
            self.restore();
        }
    }
}

/// Reads a Hurl input, or the file [`run_cli_with_text_from`] or [`INPUT_TEXT_FROM_ENV`]
/// names in its place.
fn read_input(input: &hurl_core::input::Input) -> std::io::Result<String> {
    let from = INPUT_TEXT_FROM
        .with(|t| t.borrow().clone())
        .or_else(|| std::env::var_os(INPUT_TEXT_FROM_ENV).map(Into::into));
    match from {
        Some(path) if matches!(input.kind(), hurl_core::input::InputKind::File(_)) => {
            std::fs::read_to_string(path)
        }
        _ => input.read_to_string(),
    }
}

/// Hidden first argument that makes any hurl-tools binary act as the Hurl CLI.
pub const SELF_HURL_ARG: &str = "__hurl";

/// Returns a `Command` that runs the embedded Hurl CLI in a child process, using the
/// current executable. Use this where Hurl's stdout must not mix with ours, such as
/// the debug adapter, whose stdout carries the protocol.
pub fn self_command() -> std::io::Result<std::process::Command> {
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    cmd.arg(SELF_HURL_ARG);
    Ok(cmd)
}

/// Call first thing in `main`: when the process was started by [`self_command`], runs
/// the Hurl CLI with the remaining arguments and exits with its code.
pub fn dispatch_self_hurl() {
    let mut args = std::env::args_os();
    let program = args.next();
    if args.next().as_deref() == Some(std::ffi::OsStr::new(SELF_HURL_ARG)) {
        let _ = program;
        inspect::observe_if_asked();
        let code = run_cli(std::iter::once(std::ffi::OsString::from("hurl")).chain(args));
        inspect::report_captured(&take_captured());
        // ExitCode has no accessor; flush and exit through the std conversion.
        std::process::exit(exit_code_to_i32(code));
    }
}

/// Converts an exit code returned by [`run_cli`] to its numeric value.
pub fn exit_code_to_i32(code: std::process::ExitCode) -> i32 {
    // ExitCode is opaque; compare against the codes Hurl returns.
    for c in [0u8, 1, 2, 3, 4, 127] {
        if code == std::process::ExitCode::from(c) {
            return c as i32;
        }
    }
    1
}

/// Checks that Hurl's command line accepts `args` (the first item is the program name),
/// without running anything: no config file, no environment. Returns Hurl's message when
/// it refuses them.
pub fn check_args<I, T>(args: I) -> Result<(), String>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString>,
{
    use cli::options::{EnvVars, RunContext};
    let env_vars = EnvVars::new(std::collections::HashMap::new());
    let ctx = RunContext::new(&env_vars, false, false, false);
    cli::options::parse(args.into_iter().map(Into::into), &ctx, &env_vars)
        .map(|_| ())
        .map_err(|e| format!("{e:?}"))
}
