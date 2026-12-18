//! `hurl-tools mcp`: a Model Context Protocol server over stdio for the Hurl projects in a
//! folder. Agents (Copilot, Claude Code, Cursor, …) get tools to read the project model,
//! check and run requests with the project's settings, and read cached results.
//!
//! Safety is enforced here, not left to the client: every run goes through a gate proxy
//! that allows only the project's hosts and never cloud metadata addresses; requests that
//! change data follow the project's `"mcp": {"mutating": ...}` policy (ask the person,
//! allow, or deny); credentials are masked and bodies capped in results; every run is
//! recorded in run history as coming from the agent.

pub mod audit;
pub mod gate;
mod insight;
pub mod policy;
pub mod project;
mod reference;
pub mod runs;
mod server;

use anyhow::{Context, Result};
use rmcp::ServiceExt;
use std::path::PathBuf;

/// Which tools the server offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// Reading only: project, requests, checks, cached results.
    Read,
    /// Reading and running requests.
    Run,
}

pub struct Options {
    /// The folder served; nothing outside it is read or run.
    pub root: PathBuf,
    pub tools: Tier,
    /// The `hurl-tools` executable that runs requests and checks configuration.
    pub exe: PathBuf,
}

/// Serves MCP on stdin/stdout until the client disconnects.
pub fn serve(mut opts: Options) -> Result<()> {
    opts.root = opts
        .root
        .canonicalize()
        .with_context(|| format!("{} is not a folder", opts.root.display()))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting the async runtime")?;
    runtime.block_on(async move {
        let server = server::HurlMcp::new(&opts);
        tracing::info!(target: "hurl_mcp", root = %opts.root.display(), "MCP server starting");
        let running = server
            .serve(rmcp::transport::stdio())
            .await
            .context("starting the MCP server on stdio")?;
        running.waiting().await.context("serving MCP")?;
        anyhow::Ok(())
    })
}
