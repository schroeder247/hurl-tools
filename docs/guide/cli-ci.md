# CLI and CI

The extension is a front end for one binary, `hurl-tools`. The same binary runs your
requests in a terminal and in CI, with the same settings, profiles, `.env` files, secrets,
scripts and results as the editor. If it passes in
VS Code or Neovim, it passes in CI.

## Install the CLI

**In VS Code's terminal there is nothing to install**: the extension puts the `hurl-tools` it
uses (the bundled binary, or `hurl.server.path`) on `PATH` in the integrated terminal. Open a
new terminal and run `hurl-tools --version`. Set `hurl.terminal.addToPath` to `false` to turn
that off. Elsewhere, install it:

```bash
# macOS and Linux: installs to ~/.local/bin (set HURL_TOOLS_INSTALL_DIR to change it)
curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash

# Homebrew
brew install schroeder247/tap/hurl-tools
```

Or build it from source with `cargo build --release` in the
[repository](https://github.com/schroeder247/hurl-tools). The binary includes Hurl 8.1, so
nothing else is needed.

## Run requests

```bash
hurl-tools run users.hurl                 # one file
hurl-tools run tests/                     # every test in a folder, without helper files
hurl-tools run                            # every file of the project (see below)
hurl-tools run --profile staging          # with a profile
hurl-tools run --to-line 20 users.hurl    # the requests up to line 20
hurl-tools run --at-line 20 users.hurl    # only the request at line 20
hurl-tools run --secret API_KEY=... users.hurl
```

With no files, `run` runs every `.hurl` file under the project's folder. To run only some,
set `files.patterns` in `.hurl/settings.json`:

```json
{ "files": { "patterns": ["smoke/**/*.hurl"] } }
```

Helper files (`_*.hurl`, `# @library`) are left out. When the files belong to several
projects, each project's files run with that project's own settings, and reports and
`--trace` cover them all.

With more than one file, `run` prints a line per file and the totals instead of response
bodies, so a CI log reads as a test report:

```text
  ✓ users.hurl: passed (3 requests, 120 ms)
  ✗ orders.hurl: failed (2 requests, 80 ms, line 14)
2 files, 5 requests: 1 passed, 1 failed (210 ms)
```

A run of a folder or the whole project starts without the values and cookies that earlier runs
saved, so it does the same on your machine as in CI. Files that you name start with them:
`hurl-tools run login.hurl`, then `hurl-tools run orders.hurl`. `--saved-values` and `--fresh`
choose the other way for one run. See [Defaults, and why](../reference/defaults.md).

Hurl's own error report for each failure comes before it. With one file, `run` prints the
last response body, like `hurl`.

The exit code is `0` when everything passed, and non-zero when a request or assert failed,
so a pipeline fails on a broken API.

### Reports

```bash
hurl-tools run --format junit --output results.xml    # JUnit, for CI test tabs
hurl-tools run --format html  --output report/        # an HTML report folder
hurl-tools run --format tap   --output results.tap
hurl-tools run --format json  --output results.json
```

Or set them once in settings: `"reports": { "junit": "results.xml", "html": "report/" }`.

### Logs and traces

```bash
hurl-tools run --log-level debug users.hurl        # every step, hook, variable and cookie
hurl-tools run --trace trace.json users.hurl       # the run's ordered trace as JSON
hurl-tools run -v users.hurl                       # Hurl's verbose request/response output
```

`HURL_TOOLS_LOG=debug` does the same as `--log-level` for any command.

The results of `hurl-tools run --json` have a `log` for each file: every step of the run, and for each
part of its request whether it was written in the file or what put it in.

## Cookies

```bash
hurl-tools cookies                                 # the kept cookies, and what set each one
hurl-tools cookies --profile dev                   # each profile keeps its own
hurl-tools cookies set api.example.com theme dark  # add or change one; - reads the value from stdin
hurl-tools cookies delete theme
hurl-tools cookies clear --domain api.example.com
```

Add `--json` for scripts, and `--root <folder>` for another project.

## Secrets and variables in CI

Secrets come from `HURL_SECRET_<name>` environment variables, and are masked in all
output. Any variable can be set with `HURL_VARIABLE_<name>`. Pick a profile with
`--profile`. See [Variables and secrets](./variables.md#precedence) for the order they apply
in.

## Add a CI workflow

**Hurl: Add CI Workflow...** (Command Palette, or the Requests view's menu) writes one for
the project you pick:

- **GitHub Actions**: `.github/workflows/api-tests-<project>.yml` (or `<project>.yml` when
  the project's own name already starts with `api-tests`)
- **GitLab CI**: a job appended to `.gitlab-ci.yml`, unless it is already there
- **npm**: a `test:api` script in the nearest `package.json`

It also sets `files.patterns` if the project has none, and passes each required secret as
`HURL_SECRET_<name>`, so you only add the secret values in your CI's settings. The GitHub
workflow looks like this:

```yaml
name: API tests (my-api)

on:
  push:
  pull_request:

jobs:
  hurl:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - name: Install hurl-tools
        run: curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash && echo "$HOME/.local/bin" >> "$GITHUB_PATH"
      - name: Run the requests as tests
        working-directory: api-tests
        env:
          HURL_SECRET_API_KEY: ${{ secrets.API_KEY }}
        run: hurl-tools run
```

Add `--profile ci` and `--format junit --output results.xml` to taste.

### Recommended checks

| Step | Command | Fails when |
|---|---|---|
| Configuration and syntax | `hurl-tools check` | `.hurl/` files have errors (unknown settings, bad schemas), or a `.hurl` file doesn't parse |
| API drift | `hurl-tools sync --check` | The OpenAPI description changed since the last sync |
| Tests | `hurl-tools run` | A request or assert fails |

## All commands

| Command | Does |
|---|---|
| `hurl-tools init [PATH] [-u URL] [--examples]` | Creates a project: `.hurl/settings.json`, `.env`, `.gitignore`. [Fits Hurl files that are already there](./getting-started.md#you-already-have-hurl-files) |
| `hurl-tools run [FILES]` | Runs requests with settings, profiles, `.env`, secrets and scripts |
| `hurl-tools sync` | Generates and refreshes requests from OpenAPI or Swagger. See [API sync](./api-sync.md) |
| `hurl-tools check [--root DIR] [--json]` | Checks every project's `.hurl/` configuration and parses its `.hurl` files, without sending anything |
| `hurl-tools auth status\|login\|refresh\|logout\|claims` | Auth state and tokens. See [Auth](./auth.md#in-a-terminal-and-ci) |
| `hurl-tools cookies list\|set\|delete\|clear` | The cookies kept between runs. See [Cookies](#cookies) |
| `hurl-tools profiles` | Lists profiles |
| `hurl-tools settings [FILTER] [--all] [--profile NAME] [--json]` | What `.hurl/settings.json` sets and in which file, or what the settings named `FILTER` do. See [Settings](../reference/settings-json.md) |
| `hurl-tools schemas pull --from FILE` / `schemas list` | Writes body schemas from an OpenAPI file or URL, or lists them |
| `hurl-tools import curl` | Converts a `curl` command to Hurl |
| `hurl-tools export json\|html [FILE]` | Prints a `.hurl` file as Hurl's JSON model or highlighted HTML |
| `hurl-tools hurl ...` | The embedded Hurl CLI, exactly like `hurl` |
| `hurl-tools lsp`, `hurl-tools dap` | The language server and debug adapter, for other editors |
| `hurl-tools mcp [--root DIR] [--tools run\|read]` | An MCP server for AI agents. See [AI agents](./agents.md) |

`hurl-tools <command> --help` lists every option.

::: tip Plain Hurl still works
`.hurl` files are plain Hurl, so `hurl users.hurl` (or `hurl-tools hurl users.hurl`) runs
them without settings, profiles or scripts. Use `hurl-tools run` to get those.
:::
