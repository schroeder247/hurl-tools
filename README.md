# hurl-tools

[![CI](https://github.com/schroeder247/hurl-tools/actions/workflows/ci.yml/badge.svg)](https://github.com/schroeder247/hurl-tools/actions/workflows/ci.yml)
[![VS Code extension](https://github.com/schroeder247/hurl-tools/actions/workflows/vscode.yml/badge.svg)](https://github.com/schroeder247/hurl-tools/actions/workflows/vscode.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![PRs welcome](https://img.shields.io/badge/PRs-welcome-brightgreen.svg)](CONTRIBUTING.md)

Language tooling for [Hurl](https://hurl.dev) HTTP testing files: LSP server, debug adapter, runner, and project CLI.

**Using the VS Code extension?** Start with the [user guide](https://schroeder247.github.io/hurl-tools/)
([source in docs/](docs/README.md)): getting started, workspaces and profiles, scripts,
API sync, Test Explorer, and running the same files in CI.

## Components

| Binary | Description |
|--------|-------------|
| `hurl-lsp` | Language Server with completions, hover, diagnostics, go-to-definition, formatting |
| `hurl-dap` | Debug Adapter for step-through debugging of Hurl files |
| `hurl-runner` | Config-aware Hurl executor with profiles, caching, and reports |
| `hurl-tools` | All of the above in one binary (`hurl-tools lsp`, `dap`, `run`, `hurl`), plus scaffolding, profiles, and schema management |

Hurl 8.1 is built in: `hurl-tools hurl` is the full Hurl CLI, and formatting uses the
hurlfmt crate, so no separate `hurl` or `hurlfmt` install is needed. The Hurl CLI
sources are vendored in `hurl-embedded/` by `scripts/vendor-hurl-cli.sh`.

## Installation

### Install script

```bash
curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash
```

Installs pre-built binaries to `~/.local/bin`. Set `HURL_TOOLS_INSTALL_DIR` to change the install location.

### Homebrew

```bash
brew install schroeder247/tap/hurl-tools
```

### Arch Linux (AUR)

Build from the PKGBUILD in `packaging/arch/`.

### Build from source

Requires Rust 1.70+.

```bash
git clone https://github.com/schroeder247/hurl-tools.git
cd hurl-tools
cargo build --release
```

Binaries are in `target/release/`:

```bash
install -m 755 target/release/hurl-lsp ~/.local/bin/
install -m 755 target/release/hurl-dap ~/.local/bin/
install -m 755 target/release/hurl-runner ~/.local/bin/
install -m 755 target/release/hurl-tools ~/.local/bin/
```

### Static musl build

```bash
cargo build --release --target x86_64-unknown-linux-musl
```

## Editor integration

### VS Code

The extension bundles `hurl-tools` in platform-specific VSIXs, so it works with no
other install. Build one locally with `scripts/package-vsix.sh linux-x64` (see
`.github/workflows/vscode.yml` for each platform's build). Features:

- Syntax highlighting and snippets
- Ctrl+Enter to run the current file
- F5 to debug with breakpoints
- LSP-powered completions, hover, diagnostics, and go-to-definition

To use your own build, set `"hurl.server.path": "/path/to/hurl-tools"`.

### Neovim

Install via lazy.nvim from `editors/nvim/`, or configure manually:

**LSP** (via nvim-lspconfig):

```lua
local lspconfig = require('lspconfig')
local configs = require('lspconfig.configs')

configs.hurl = {
  default_config = {
    cmd = { 'hurl-lsp' },
    filetypes = { 'hurl' },
    root_dir = lspconfig.util.root_pattern('.hurl', '.git'),
  },
}

lspconfig.hurl.setup{}
```

**DAP** (via nvim-dap):

```lua
local dap = require('dap')

dap.adapters.hurl = {
  type = 'executable',
  command = 'hurl-dap',
}

dap.configurations.hurl = {
  {
    type = 'hurl',
    request = 'launch',
    name = 'Debug Hurl file',
    program = '${file}',
  },
}
```

### Zed

The [Hurl Tools](https://github.com/schroeder247/zed-hurl-tools) extension locates the binaries via `PATH`.

### AI agents (MCP)

`hurl-tools mcp` is an MCP server that lets agents (Copilot, Claude Code, Cursor) read, check
and run your Hurl projects, kept to the project's hosts, with your approval for requests that
change data. The VS Code extension offers it automatically; elsewhere install the agent
plugin (`/plugin marketplace add schroeder247/hurl-tools`) or run `claude mcp add hurl --
hurl-tools mcp`. See [AI agents](docs/guide/agents.md).

## Usage

### Project setup

```bash
# Initialize a new Hurl project
hurl-tools init my-api-tests --base-url https://api.example.com --examples

# List available profiles
hurl-tools profiles

# Pull schemas from an OpenAPI spec
hurl-tools schemas pull --from openapi.json

# List schemas in the project
hurl-tools schemas list
```

This creates a `.hurl/` directory with configuration, environment files, and optional example tests.

### Running tests

```bash
# Run a single file
hurl-runner test.hurl

# Run with a profile
hurl-runner -p dev test.hurl

# Run multiple files
hurl-runner tests/*.hurl

# Run a specific entry by line number
hurl-runner --at-line 15 test.hurl

# Verbose output
hurl-runner -v test.hurl

# Cache captured variables for reuse across files
hurl-runner --cache-captures test.hurl

# JSON output
hurl-runner -f json test.hurl

# HTML report
hurl-runner -f html -o report.html test.hurl
```

### LSP server

The LSP server runs over stdio (launched automatically by editors):

```bash
hurl-lsp
```

### Debug adapter

The DAP server runs over stdio (launched by editor debug configs):

```bash
hurl-dap
```

## Configuration

All configuration lives in `.hurl/` at the project root:

```
.hurl/
├── .env              # Base variables
├── .env.local        # Local overrides (gitignored)
├── .env.cache        # Auto-generated captured variables
├── settings.json     # Project configuration
├── cache/            # Assertion results cache
└── schemas/          # JSON schemas for body validation
    ├── schemas.json          # Master schema registry
    ├── settings.schema.json  # Settings validation schema
    └── request/              # Request body schemas
        └── *.schema.json
```

### settings.json

```json
{
  "http": {
    "insecure": false,
    "location": true,
    "maxTime": 300
  },
  "variables": {
    "inline": {
      "host": "https://api.example.com"
    }
  },
  "profiles": {
    "dev": {
      "variables": { "host": "http://localhost:3000" },
      "insecure": true
    },
    "staging": {
      "variables": { "host": "https://staging.example.com" }
    }
  }
}
```

### Environment variables

Variables are loaded from multiple sources with the following precedence (highest first):

1. CLI `--var` flags
2. `.hurl/.env.local`
3. `.hurl/.env.{HURL_ENV}` (environment-specific)
4. `.hurl/.env`
5. `.hurl/.env.cache` (auto-generated captures)
6. System environment (`HURL_` prefix stripped: `HURL_HOST` becomes `{{host}}`)

### Profiles

Switch between environments:

```bash
# Run with dev profile
hurl-runner -p dev test.hurl

# Run with staging profile
hurl-runner -p staging test.hurl

# List available profiles
hurl-tools profiles
```

## LSP features

- **Completions**: HTTP methods, sections, status codes, headers, queries, predicates, filters, variables, JSON schema properties
- **Hover**: Variable values and sources, HTTP status code descriptions, query/predicate/filter documentation, assertion results from cache, file content preview, JSON schema property docs
- **Diagnostics**: Parse errors, undefined variable warnings, JSON/XML body validation, JSON schema validation, cached assertion failures
- **Go to Definition**: Variables to `.env`, `settings.json`, or `[Captures]` sections
- **Find References**: From `.env` files to `.hurl` files using the variable
- **Document Symbols**: Outline of HTTP entries and sections
- **Formatting**: Via hurlfmt

## DAP features

- **Breakpoints**: Set on HTTP entry lines
- **Step through**: Execute entries one at a time
- **Variable inspection**: View captured variables at each step
- **Response body tree**: Expandable JSON tree in the Variables pane
- **JSONPath watch**: Evaluate expressions like `$.data.users[0].name`
- **Captured variable watch**: Reference captured variables by name

## Schema validation

Request bodies are validated against JSON schemas when a matching schema exists.

### Generating schemas from OpenAPI

```bash
hurl-tools schemas pull --from openapi.json
```

This generates `.schema.json` files with `x-url` patterns derived from API paths.

### Manual schema creation

Create schemas in `.hurl/schemas/request/`:

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "x-url": "**/api/users",
  "type": "object",
  "properties": {
    "name": { "type": "string" },
    "email": { "type": "string", "format": "email" }
  },
  "required": ["name", "email"]
}
```

The LSP provides:

- **ERROR diagnostics** for missing required fields, wrong types, and constraint violations
- **Completions** for property names with type-aware snippets and enum choices
- **Hover** showing property type, constraints, and descriptions

## Capture caching

```bash
hurl-runner --cache-captures api-tests.hurl
```

Persists captured variables to `.hurl/.env.cache` so other files and the LSP can reference them:

```env
# Hurl Capture Cache
TITLE="Sample Slide Show"
USER_ID=42
AUTH_TOKEN="abc123"
```

## Architecture

```
hurl-tools/
├── hurl-lsp/          Language Server Protocol implementation
├── hurl-dap/          Debug Adapter Protocol implementation
├── hurl-runner/       Config-aware Hurl executor
├── hurl-tools-cli/    Project tooling CLI
├── editors/
│   ├── vscode/        VS Code extension
│   └── nvim/          Neovim plugin
├── packaging/
│   ├── homebrew/      Homebrew formula
│   └── arch/          AUR PKGBUILD
└── scripts/
    └── install.sh     Install script
```

## Contributing

Contributions are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md) and the
[Code of Conduct](CODE_OF_CONDUCT.md). Report security issues privately as described
in [SECURITY.md](SECURITY.md).

## License

Licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE) for
attribution of the vendored Hurl sources.

## Disclaimer

hurl-tools is an independent, community project. It is not affiliated with, endorsed
by, or sponsored by Orange or the [Hurl](https://hurl.dev) project. "Hurl" refers to
the Hurl file format and tool, which hurl-tools builds on under the Apache-2.0 license.
