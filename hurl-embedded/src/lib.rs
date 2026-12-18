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
        let code = run_cli(std::iter::once(std::ffi::OsString::from("hurl")).chain(args));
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
