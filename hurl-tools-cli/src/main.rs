//! Hurl Tools CLI - Project tooling for Hurl HTTP testing
//!
//! Provides commands for project initialization, profile management,
//! and schema generation. Separated from hurl-runner to keep the
//! runner focused on execution.

#[cfg(not(target_env = "msvc"))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

mod adopt;
mod check;
mod config;
mod cookies;
mod curl;
mod export;
mod import;
mod init;
mod profiles;
mod schemas;
mod settings;
mod sync;

use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "hurl-tools")]
#[command(about = "Hurl tooling: language server, debug adapter, runner, and project commands")]
#[command(version)]
struct Args {
    /// Log level for this command: off, error, warn (default), info, debug or trace; or
    /// module directives such as `hurl_runner=trace`. Also HURL_TOOLS_LOG.
    #[arg(long, global = true, value_name = "LEVEL")]
    log_level: Option<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand, Debug)]
enum Command {
    /// Create a Hurl project. In a folder that already has Hurl files it picks up the
    /// variable files and values your scripts and CI pass to them
    Init {
        /// Project directory (default: current directory)
        #[arg(default_value = ".")]
        path: PathBuf,

        /// API base URL for the project
        #[arg(short = 'u', long, default_value = init::NO_URL)]
        base_url: String,

        /// Include example test files
        #[arg(short, long)]
        examples: bool,
    },
    /// List available profiles from settings.json
    Profiles,
    /// Start the Hurl language server on stdio
    Lsp {
        /// Accepted for editor clients (VS Code's language client passes it); stdio is the
        /// only transport.
        #[arg(long)]
        stdio: bool,
        /// Accepted for editor clients; not used.
        #[arg(long = "clientProcessId", alias = "client-process-id")]
        client_process_id: Option<String>,
    },
    /// Start the Hurl debug adapter on stdio
    Dap,
    /// Start a Model Context Protocol server on stdio, for AI agents (Copilot, Claude Code,
    /// Cursor, …): project info, checks, cached results, and runs limited to the project's
    /// hosts, with approval for requests that change data ("mcp" in .hurl/settings.json)
    Mcp {
        /// Folder to serve; nothing outside it is read or run (default: current folder)
        #[arg(long)]
        root: Option<PathBuf>,
        /// Tools to offer: `run` (read and run, default) or `read` (never sends requests)
        #[arg(long, default_value = "run", value_parser = ["run", "read"])]
        tools: String,
    },
    /// Run .hurl files with .hurl/settings.json, profiles and .env files (see `run --help`)
    #[command(disable_help_flag = true)]
    Run {
        /// Arguments passed to the runner
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// Run the embedded Hurl CLI directly, exactly like `hurl` (see `hurl --help`)
    #[command(disable_help_flag = true)]
    Hurl {
        /// Arguments passed to Hurl
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// Generate and refresh .hurl requests from OpenAPI or Swagger descriptions.
    ///
    /// Syncs the sources under "sync.sources" in .hurl/settings.json, or the one given with
    /// --from. Requests you edited are kept; changes are reported instead.
    Sync {
        /// An OpenAPI 3.x or Swagger 2.0 file or http(s) URL, JSON or YAML
        #[arg(long)]
        from: Option<String>,
        /// Name for the --from source (default: from the file name)
        #[arg(long, requires = "from")]
        name: Option<String>,
        /// Save the --from source in .hurl/settings.json for later syncs
        #[arg(long, requires = "from")]
        save: bool,
        /// Change nothing; exit 1 if a sync would change requests (for CI)
        #[arg(long)]
        check: bool,
        /// Change nothing; print what a sync would do
        #[arg(long)]
        dry_run: bool,
        /// Print the plan as JSON (with file contents)
        #[arg(long)]
        json: bool,
        /// Project folder (default: the nearest folder with .hurl/)
        #[arg(long)]
        root: Option<PathBuf>,
        /// Keep your version of a request that changed upstream (repeatable)
        #[arg(long, value_name = "REQUEST")]
        accept: Vec<String>,
        /// Skip URL and command sources; check only local files
        #[arg(long)]
        offline: bool,
        /// Header for downloading --from, e.g. "Authorization: Bearer {{spec_token}}"
        /// (repeatable; {{name}} reads a secret or .hurl/.env variable)
        #[arg(
            long = "header",
            short = 'H',
            value_name = "NAME: VALUE",
            requires = "from"
        )]
        headers: Vec<String>,
    },
    /// Check the project's configuration under .hurl/ (settings.json, .env files,
    /// schemas, sync lock, cache) and report problems. Exits 1 on an error (for CI).
    Check {
        /// Folder to check, with every project below it (default: current folder)
        #[arg(long)]
        root: Option<PathBuf>,
        /// Print findings as JSON
        #[arg(long)]
        json: bool,
    },
    /// Sign in and manage the auth of .hurl/settings.json ("auth"): OAuth 2 tokens are
    /// cached in .hurl/cache/auth/ and refreshed on their own.
    Auth {
        #[command(subcommand)]
        action: AuthCommand,
        /// Profile whose auth to use
        #[arg(short, long, global = true)]
        profile: Option<String>,
        /// Project folder (default: the nearest folder with .hurl/)
        #[arg(long, global = true)]
        root: Option<PathBuf>,
        /// Print JSON: sign-in steps as JSON lines, then {"event":"result",...}
        #[arg(long, global = true)]
        json: bool,
    },
    /// The cookies kept between runs (.hurl/cache/cookies.txt) and what set each one:
    /// list, set or delete them
    Cookies {
        #[command(subcommand)]
        action: Option<cookies::Action>,
        /// The cookies of runs with this profile: each keeps its own
        #[arg(short, long, global = true)]
        profile: Option<String>,
        /// Project folder (default: the nearest folder with .hurl/)
        #[arg(long, global = true)]
        root: Option<PathBuf>,
        /// Print the cookies as JSON (after a change, as they are then)
        #[arg(long, global = true)]
        json: bool,
    },
    /// Every setting of .hurl/settings.json with the value runs use and where it comes from:
    /// the ones that are set, or the ones whose name contains FILTER with what they do
    Settings {
        /// Part of a setting's name, such as `retry` or `http.`
        filter: Option<String>,
        /// Also list the ones that have their default
        #[arg(short, long)]
        all: bool,
        /// Print the JSON schema of settings.json, for an editor's JSON support
        #[arg(long)]
        schema: bool,
        /// Print everything as JSON (used by the editors' settings pages)
        #[arg(long)]
        json: bool,
        /// Project folder (default: the nearest folder with .hurl/)
        #[arg(long)]
        root: Option<PathBuf>,
        /// Values with this profile selected
        #[arg(short, long)]
        profile: Option<String>,
    },
    /// Convert other formats to Hurl and print it: `import curl [FILE]` reads cURL command
    /// lines (one per line, `\` continues a line) from FILE or stdin.
    Import {
        #[command(subcommand)]
        from: ImportCommand,
    },
    /// Print a Hurl file in another format, as `hurlfmt --out json|html` does
    Export {
        /// json: Hurl's JSON model of the file; html: the file as highlighted HTML
        #[arg(value_enum)]
        format: export::Format,
        /// The .hurl file; `-` or nothing reads stdin
        file: Option<PathBuf>,
        /// html only: a whole page with its stylesheet, not just the fragment
        #[arg(long)]
        standalone: bool,
    },
    /// Manage JSON schemas for body validation
    Schemas {
        #[command(subcommand)]
        action: SchemasCommand,
    },
}

#[derive(clap::Subcommand, Debug)]
enum ImportCommand {
    /// cURL command lines, like a browser's "Copy as cURL"
    Curl {
        /// File with the commands; `-` or nothing reads stdin
        file: Option<PathBuf>,
    },
}

#[derive(clap::Subcommand, Debug, Clone, Copy)]
enum AuthCommand {
    /// Show the method, where it is set and the token's state (never the token)
    Status,
    /// Sign in now (browser or device code for those flows) and cache the token
    Login,
    /// Get a new token even if the cached one is still valid
    Refresh,
    /// Forget the cached token
    Logout,
    /// Show the token's decoded JWT header and claims (not the token)
    Claims,
}

#[derive(clap::Subcommand, Debug)]
enum SchemasCommand {
    /// Pull schemas from an OpenAPI/Swagger specification
    Pull {
        /// Path or URL to OpenAPI spec (JSON or YAML)
        #[arg(long)]
        from: String,

        /// Output directory for generated schemas
        #[arg(long, default_value = ".hurl/schemas/request")]
        output: PathBuf,
    },
    /// List schemas in the current project
    List,
}

fn main() -> Result<()> {
    hurl_embedded::dispatch_self_hurl();
    let argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    hurl_runner::logging::init(hurl_runner::logging::level_from_args(&argv).as_deref());
    tracing::debug!(args = ?argv.iter().skip(1).collect::<Vec<_>>(), version = env!("CARGO_PKG_VERSION"), "hurl-tools started");
    let args = Args::parse();

    match args.command {
        Command::Init {
            path,
            base_url,
            examples,
        } => init::init_project(&path, &base_url, examples),
        Command::Profiles => profiles::list_profiles(),
        Command::Lsp { .. } => {
            hurl_lsp::settings_file::set_checker(check::settings_diagnostics);
            hurl_lsp::main();
            Ok(())
        }
        Command::Dap => hurl_dap::main(),
        Command::Mcp { root, tools } => hurl_mcp::serve(hurl_mcp::Options {
            root: match root {
                Some(r) => r,
                None => std::env::current_dir()?,
            },
            tools: if tools == "read" {
                hurl_mcp::Tier::Read
            } else {
                hurl_mcp::Tier::Run
            },
            exe: std::env::current_exe()?,
        }),
        Command::Run { args } => {
            hurl_runner::main_with_args(std::iter::once("hurl-tools run".into()).chain(args))
        }
        Command::Hurl { args } => {
            let code = hurl_embedded::run_cli(
                std::iter::once(std::ffi::OsString::from("hurl")).chain(args),
            );
            std::process::exit(hurl_embedded::exit_code_to_i32(code));
        }
        Command::Sync {
            from,
            name,
            save,
            check,
            dry_run,
            json,
            root,
            accept,
            offline,
            headers,
        } => {
            let code = sync::run(sync::Options {
                root,
                from,
                name,
                save,
                check,
                dry_run,
                json,
                accept,
                offline,
                headers,
            })?;
            std::process::exit(code);
        }
        Command::Check { root, json } => check::run(root, json),
        Command::Cookies {
            action,
            profile,
            root,
            json,
        } => cookies::run(action, root, profile, json),
        Command::Settings {
            filter,
            all,
            schema,
            json,
            root,
            profile,
        } => settings::run(filter, all, schema, json, root, profile),
        Command::Import {
            from: ImportCommand::Curl { file },
        } => import::run(file.as_deref()),
        Command::Export {
            format,
            file,
            standalone,
        } => export::run(format, file.as_deref(), standalone),
        Command::Auth {
            action,
            profile,
            root,
            json,
        } => {
            let action = match action {
                AuthCommand::Status => hurl_runner::AuthAction::Status,
                AuthCommand::Login => hurl_runner::AuthAction::Login,
                AuthCommand::Refresh => hurl_runner::AuthAction::Refresh,
                AuthCommand::Logout => hurl_runner::AuthAction::Logout,
                AuthCommand::Claims => hurl_runner::AuthAction::Claims,
            };
            match hurl_runner::auth_command(action, root.as_deref(), profile.as_deref(), json) {
                Ok(code) => std::process::exit(code),
                Err(e) if json => {
                    println!(
                        "{}",
                        serde_json::json!({"event": "error", "message": format!("{e:#}")})
                    );
                    std::process::exit(1);
                }
                Err(e) => Err(e),
            }
        }
        Command::Schemas { action } => match action {
            SchemasCommand::Pull { from, output } => schemas::pull_schemas(&from, &output),
            SchemasCommand::List => schemas::list_schemas(),
        },
    }
}
