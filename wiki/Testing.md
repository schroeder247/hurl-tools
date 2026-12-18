What to run before a pull request, and how the real-VS Code tests and screenshots work.
CI runs all of it on every pull request.

## Before every pull request

```bash
cargo test --workspace            # Rust: runner, language server, scripts, MCP...
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check

cd editors/vscode
npm ci
npm test                          # extension unit tests (pure logic, no VS Code)
```

Unit tests cover the `*Model.ts` files and other pure logic. When you add a feature, put
its logic where a unit test can reach it.

## Integration tests in a real VS Code

`npm run test:integration` downloads VS Code, starts it with the extension and a test
workspace, and drives it: commands, views, runs, the response viewer, Test Explorer. Each
**scenario** is one VS Code launch with its own workspace in `src/itest/`:

| Scenario | Workspace | Covers |
|---|---|---|
| single folder | `fixture` | The basics: language features, send, run, settings |
| multi-root | `multiroot` | Embedded and standalone projects side by side |
| a project without Hurl | `plain` | Nothing breaks in an unrelated folder |
| every command | `commands` | Every contributed command runs |
| authoring with IntelliSense | `authoring` | Completion, hovers, quick fixes |
| automating with scripts | `scripts` | Hooks, `hurl.run`, retries, skips, the trace |
| realistic workflows | `regression` | End-to-end flows against an in-process mock API (`mockApi.ts`) |
| scripting against public APIs | `examples/public-apis` | The examples against live APIs (needs `HURL_ITEST_NETWORK=1`) |
| syntax colors | `colors` | Token scopes and semantic tokens across themes |
| start page and sidebar | `regression` | The walkthrough and every sidebar view |
| AI agents (MCP) | `agents` | The MCP server definition and language-model tools |

Run it against your local binary:

```bash
cargo build -p hurl-tools-cli
cd editors/vscode
HURL_TOOLS_PATH=../../target/debug/hurl-tools npm run test:integration
```

| Variable | Does |
|---|---|
| `HURL_TOOLS_PATH` | Use this `hurl-tools` instead of the bundled one |
| `HURL_ITEST_SCENARIO` | Run only scenarios whose suite starts with this, such as `regression` |
| `HURL_ITEST_GREP` | Run only tests whose name matches |
| `HURL_ITEST_NETWORK=1` | Include scenarios that call public APIs |
| `HURL_ITEST_SHOTS=<dir>` | Save screenshots (X11 with ImageMagick's `import`) |
| `HURL_ITEST_VSCODE` | Use this VS Code executable instead of downloading one |

**On a headless Linux machine**, wrap it in a virtual display:

```bash
xvfb-run -a -s "-screen 0 1680x1050x24" npm run test:integration
```

The sidebar suite also needs `xdotool`, to open native menus.

## Screenshots for the docs

The guide's screenshots come from the integration tests, so they show the real extension.
Run a suite with `HURL_ITEST_SHOTS`, then crop the 1680x1050 shots to the VS Code window. See
[Writing docs](Writing-docs#screenshots).

## The examples

`.github/workflows/examples.yml` runs
[`examples/public-apis`](https://github.com/schroeder247/hurl-tools/tree/main/examples/public-apis)
daily against TripPin, GitLab, npm, PyPI and JSR. A failure there is either a regression or a
service being down: the run log says which.
