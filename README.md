# hurl-tools

[![CI](https://github.com/schroeder247/hurl-tools/actions/workflows/ci.yml/badge.svg)](https://github.com/schroeder247/hurl-tools/actions/workflows/ci.yml)
[![VS Code extension](https://github.com/schroeder247/hurl-tools/actions/workflows/vscode.yml/badge.svg)](https://github.com/schroeder247/hurl-tools/actions/workflows/vscode.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![PRs welcome](https://img.shields.io/badge/PRs-welcome-brightgreen.svg)](CONTRIBUTING.md)

**API testing that lives in your repo.** Write HTTP requests as plain-text
[Hurl](https://hurl.dev) files, send them from VS Code or
Neovim, run them as tests, and run the same files in CI. Open source, no account, no telemetry,
nothing else to install.

![VS Code with the Hurl sidebar, a .hurl file with pass marks on each request, and the response viewer](docs/public/hero.jpg)

**[User guide](https://schroeder247.github.io/hurl-tools/)** · **[Wiki: tutorials and recipes](https://github.com/schroeder247/hurl-tools/wiki)** · **[FAQ](https://github.com/schroeder247/hurl-tools/wiki/FAQ)**

## Why

- **Requests are files.** Reviewed in pull requests, versioned with your code, shared by
  cloning the repo. No collections to export, no cloud sync.
- **Requests are tests.** Asserts under each request; every file shows in Test Explorer,
  and failures land on the exact line.
- **Same run everywhere.** The editor, the terminal, CI and AI agents all use one binary,
  `hurl-tools`, so a pass in the editor is a pass in CI.
- **Grows with you.** Profiles for dev, staging and prod, secrets in the OS keychain,
  built-in auth (OAuth 2, API keys, JWT, AWS SigV4 and more), OpenAPI sync, and JavaScript
  hooks for loops, retries and skips. The `.hurl` files stay plain Hurl.

## Install

**VS Code.** The extension isn't on the Marketplace yet. Download the `.vsix` for your
platform from the newest [release](https://github.com/schroeder247/hurl-tools/releases)
and run **Extensions: Install from VSIX...**. It bundles everything, Hurl 8.1 included.

**Neovim** (0.10 or newer). With lazy.nvim, then `:Hurl install` and `:Tutor hurl`:

```lua
{ "schroeder247/hurl-tools.nvim", ft = "hurl", cmd = "Hurl", opts = {} }
```

**Terminal and CI** (Linux, macOS; Windows has a `.zip` on the release page):

```bash
curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash
```

It installs `hurl-tools` into `~/.local/bin` and checks it against the release's checksums.
Or [build it from source](https://github.com/schroeder247/hurl-tools/wiki/Building-from-source)
(`cargo build --release -p hurl-tools-cli`).

## 60-second start

1. In a folder, run **Hurl: Create Hurl Project...** and enter your API's base URL.
2. Write a request, and press <kbd>Ctrl</kbd>+<kbd>Enter</kbd> (<kbd>Cmd</kbd>+<kbd>Enter</kbd>) on it:

   ```hurl
   GET {{host}}/users/1
   HTTP 200
   [Captures]
   user_name: jsonpath "$.name"
   [Asserts]
   jsonpath "$.id" == 1
   ```

3. The response opens beside it. Right-click a value to add an assert for it.
4. Run every file from the **Testing** view, and in CI with `hurl-tools run`
   (**Hurl: Add CI Workflow** writes the pipeline).

Next: the 10-minute tutorial [Your first API tests](https://github.com/schroeder247/hurl-tools/wiki/Your-first-API-tests).

## Where to read more

| I want to... | Go to |
|---|---|
| Learn step by step, or find a recipe | The [wiki](https://github.com/schroeder247/hurl-tools/wiki): learning paths, tutorials, recipes, FAQ |
| Read everything in order, from basic to advanced | The [learning path](https://schroeder247.github.io/hurl-tools/guide/learning-path) |
| Look up a feature, command or setting | The [user guide](https://schroeder247.github.io/hurl-tools/) |
| Use Neovim | [Your first request in Neovim](https://schroeder247.github.io/hurl-tools/neovim/first-request), or `:help hurl` |
| Use the CLI, another editor or an AI agent | [Other editors](https://github.com/schroeder247/hurl-tools/wiki/Other-editors) |
| See working examples against real APIs | [`examples/public-apis`](examples/public-apis) |
| Contribute | [CONTRIBUTING.md](CONTRIBUTING.md), and [Architecture](https://github.com/schroeder247/hurl-tools/wiki/Architecture) and [Building from source](https://github.com/schroeder247/hurl-tools/wiki/Building-from-source) in the wiki |

## What's in this repository

| Path | What |
|---|---|
| `hurl-tools-cli/` | The `hurl-tools` binary: `run`, `lsp`, `dap`, `mcp`, `init`, `sync`, `check`, `auth`, `hurl`... |
| `hurl-project/`, `hurl-runner/`, `hurl-lsp/`, `hurl-dap/`, `hurl-script/`, `hurl-mcp/` | What a project's files mean, and the runner, language server, debug adapter, script engine and MCP server built on it |
| `editors/vscode/`, `editors/nvim/`, `editors/agent-plugin/` | Editor and agent integrations |
| `docs/`, `wiki/` | The user guide and the wiki's source |

## Contributing

Bug reports, ideas and pull requests are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md) and
the [Code of Conduct](CODE_OF_CONDUCT.md). Report security issues privately, as described in
[SECURITY.md](SECURITY.md).

## License

Licensed under the [Apache License, Version 2.0](LICENSE). See [NOTICE](NOTICE) for
attribution of the vendored Hurl sources.

hurl-tools is an independent, community project. It is not affiliated with, endorsed by,
or sponsored by Orange or the [Hurl](https://hurl.dev) project. "Hurl" refers to the Hurl
file format and tool, which hurl-tools builds on under the Apache-2.0 license.
