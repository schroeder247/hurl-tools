//! Hurl Tools CLI - Project tooling for Hurl HTTP testing
//!
//! Provides commands for project initialization, profile management,
//! and schema generation. Separated from hurl-runner to keep the
//! runner focused on execution.

#[cfg(not(target_env = "msvc"))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

mod config;
mod init;
mod profiles;
mod schemas;

use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "hurl-tools")]
#[command(about = "Hurl project tooling: init, profiles, schema management")]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand, Debug)]
enum Command {
    /// Initialize a new Hurl project with config files and examples
    Init {
        /// Project directory (default: current directory)
        #[arg(default_value = ".")]
        path: PathBuf,

        /// API base URL for the project
        #[arg(short = 'u', long, default_value = "https://api.example.com")]
        base_url: String,

        /// Include example test files
        #[arg(short, long)]
        examples: bool,
    },
    /// List available profiles from settings.json
    Profiles,
    /// Manage JSON schemas for body validation
    Schemas {
        #[command(subcommand)]
        action: SchemasCommand,
    },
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
    let args = Args::parse();

    match args.command {
        Command::Init { path, base_url, examples } => {
            init::init_project(&path, &base_url, examples)
        }
        Command::Profiles => {
            profiles::list_profiles()
        }
        Command::Schemas { action } => match action {
            SchemasCommand::Pull { from, output } => {
                schemas::pull_schemas(&from, &output)
            }
            SchemasCommand::List => {
                schemas::list_schemas()
            }
        },
    }
}
