How the pieces fit, for anyone about to change one. For how *data* moves through a
project at run time (variables, captures, cookies, scripts), read the design note
[How data flows](https://schroeder247.github.io/hurl-tools/DATA-FLOW).

## One binary, many front ends

```mermaid
flowchart LR
  subgraph Editors
    VS[VS Code extension]
    NV[Neovim]
  end
  AG[AI agents] -- MCP --> BIN
  CI[Terminal and CI] --> BIN
  VS -- "LSP, DAP, run --json" --> BIN
  NV -- LSP, DAP --> BIN
  BIN[hurl-tools] --> H[Hurl 8.1, embedded]
  BIN --> JS[V8 script sandbox]
  H --> API[(Your API)]
```

Everything that understands or runs `.hurl` files lives in the Rust binary `hurl-tools`.
The VS Code extension is a front end: it draws the UI and asks the binary to do the work.
That's why a pass in the editor is a pass in CI: both run the same code.

| `hurl-tools` mode | Used by | What it is |
|---|---|---|
| `lsp` | Every editor | Language server: completion, hover, diagnostics, definitions, formatting, schema checks |
| `dap` | Every editor | Debug adapter: breakpoints on requests, stepping, variables, watches |
| `run` | Editor, terminal, CI | The runner: settings, profiles, `.env`, secrets, auth, scripts, reports, traces. `--json` is the editor's structured output |
| `mcp` | AI agents | MCP server with guard rails (project hosts only, approval for writes, secrets hidden) |
| `hurl` | Anyone | The embedded Hurl CLI, unchanged |
| `init`, `sync`, `check`, `auth`, `import`... | Editor commands, terminal | Project tooling |

## The repository

| Path | Language | What |
|---|---|---|
| `hurl-tools-cli/` | Rust | The `hurl-tools` binary: argument parsing, and each mode wired to the crates below |
| `hurl-project/` | Rust | What a project's files mean, for every other crate: levels and merged settings, the order in which variables win, `.env` files, which lines start a request |
| `hurl-runner/` | Rust | Running files: profiles, secrets, auth, hooks, retries, reports, history, traces |
| `hurl-lsp/` | Rust | The language server, one file per feature (`completion`, `hover`, `diagnostics`, `navigation`...) over shared ones (`context`: what the cursor is in, `variables`, `schemas`, `responses`). `hurl_spec.rs` is the generated catalog of Hurl's keywords |
| `hurl-dap/` | Rust | The debug adapter |
| `hurl-script/` | Rust | The JavaScript hook engine: an embedded V8 sandbox with the `request`, `response`, `vars`, `hurl`... API |
| `hurl-mcp/` | Rust | The MCP server for agents |
| `hurl-embedded/` | Rust | Hurl's CLI, vendored by `scripts/vendor-hurl-cli.sh`. Don't edit by hand |
| `editors/vscode/` | TypeScript | The VS Code extension |
| `editors/nvim/` | Lua | The Neovim plugin |
| `editors/agent-plugin/` | | The agent plugin: the MCP server and skills, for agents such as Claude Code |
| `docs/` | Markdown | The [user guide](https://schroeder247.github.io/hurl-tools/) (VitePress) and design notes |
| `wiki/` | Markdown | This wiki, published on every merge to `main` |
| `examples/` | Hurl | Example workspaces, run in CI against public APIs |
| `packaging/`, `scripts/` | | Homebrew, Arch, install and packaging scripts |

The Neovim plugin is also published on its own, as the read-only mirror
[hurl-tools.nvim](https://github.com/schroeder247/hurl-tools.nvim), built from `editors/nvim/`.

## Inside the VS Code extension

`editors/vscode/src/` is flat; files are named for what they do. The main ones:

| File | Does |
|---|---|
| `extension.ts` | Activation: registers commands, views, providers |
| `server.ts` | Finds the binary (`hurl.server.path`, bundled, then `PATH`) and starts the language server |
| `run.ts`, `testing.ts` | Runs requests through `hurl-tools run --json`; Test Explorer |
| `response*.ts` | The response viewer (a webview) and its body, query and docs tabs |
| `sidebar.ts`, `views.ts` | The Hurl sidebar: Requests, Variables & Profiles, Scripts, Responses, Run history |
| `form*.ts` | The request form, kept in sync with the `.hurl` text |
| `pipeline*.ts`, `anatomy*.ts`, `dataFlow.ts` | The pipeline graph and request anatomy |
| `scripts.ts`, `typing.ts` | Script hooks: the Scripts view, generated types for IntelliSense |
| `secrets.ts`, `auth.ts`, `profiles.ts` | Keychain secrets, auth sign-in and status, the profile picker |
| `sync.ts`, `syncPlan.ts` | API sync from OpenAPI |
| `ci.ts`, `ciTemplates.ts` | **Add CI Workflow** |
| `mcp.ts`, `lmTools.ts` | The MCP server definition and VS Code's language-model tools |
| `*Model.ts` | Pure logic behind a view, without `vscode` imports, so it's unit tested |
| `test/`, `itest/` | Unit tests, and integration tests in a real VS Code |

## Principles worth keeping

- **The binary decides; the extension shows.** New behaviour that affects a run goes in
  Rust, so the terminal, CI and agents get it too.
- **`.hurl` files stay plain Hurl.** Extensions to the format are comments (`# @before`).
- **Nothing leaves the machine** except the requests the user runs. No telemetry.
- **Secrets are masked everywhere** they could be printed: output, logs, traces, history,
  reports.
- **Pure logic in `*Model.ts`** (or a Rust module without I/O), so it can be unit tested.

More design notes: [Control flow and tracing](https://schroeder247.github.io/hurl-tools/CONTROL-FLOW),
[Auth reference](https://schroeder247.github.io/hurl-tools/AUTH), and the
[ROADMAP](https://github.com/schroeder247/hurl-tools/blob/main/ROADMAP.md).
