# VS Code: commands, settings and keys

Every feature has a **Hurl:** command in the Command Palette
(<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd>, or <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd>
on a Mac). Type `Hurl:` to browse them.

![The Command Palette filtered to Hurl commands](../images/tour-07-command-palette.jpg)

## Keyboard shortcuts

| Command | Windows / Linux | macOS |
|---|---|---|
| Send Request (the one under the cursor) | <kbd>Ctrl</kbd>+<kbd>Enter</kbd> | <kbd>Cmd</kbd>+<kbd>Enter</kbd> |
| Run All Requests in File | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Enter</kbd> | <kbd>Cmd</kbd>+<kbd>Option</kbd>+<kbd>Enter</kbd> |
| Run File in Terminal (Verbose) | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> | <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> |
| Start debugging | <kbd>F5</kbd> | <kbd>F5</kbd> |

Change them in **Preferences: Open Keyboard Shortcuts** by searching for `hurl`.

## Commands

### Run and send

| Command | Does |
|---|---|
| Send Request | Runs the request under the cursor and opens its response |
| Run Requests up to Here | Runs every request from the top through this one |
| Debug Requests up to Here | The same, in the debugger |
| Run All Requests in File | Runs the file |
| Run All Requests in File with Profile... | Runs the file once with another profile |
| Run File in Terminal (Verbose) | Runs the file with Hurl's verbose output in a terminal |
| Run Folder... | Runs every file in a folder |
| Run All Requests in Workspace | Runs every project |
| Rerun Last Request | Runs whatever you ran last again |
| Run Again | From a response, a file or a run in the Responses view |
| Copy Request as cURL | Copies the request as a `curl` command |
| Paste cURL as Hurl | Turns the `curl` command on the clipboard into a request (pasting on an empty line does too) |
| Export File as JSON / Export File as HTML | Opens the file as Hurl's JSON model, or as highlighted HTML to share, in a new editor |
| Edit Request as Form | Opens the [request form](../guide/request-form.md) for the request under the cursor |

### Responses and history

| Command | Does |
|---|---|
| Show Last Response | Opens the response viewer |
| Show Response | From a request in Test Explorer: opens its last response |
| Open Response in Editor | From the Responses view: the body as a read-only document |
| Open Hurl File | From the Responses view: the file a response or run came from |
| Show Request Log | Opens the Hurl output channel |
| Add Assert for This Value / Capture as Variable... | From a value in the response tree |
| Copy JSONPath / Copy XPath / Copy Value | From a value in the response tree |
| Save Response Body As... / Open Response Body in Editor | Keep or inspect the body |
| Compare with Previous Response / Compare with Another Response... / Compare Runs... | Diffs in VS Code's diff editor |
| Pin Run / Unpin Run / Delete Recorded Results... | Manage run history |
| Open Run Trace | The ordered trace of a run |
| Show Run Log | Every step of the run, with [what was written and what was put in](../guide/responses.md#what-was-written-what-was-put-in) |
| Clear Session History / Clear Response Cache / Clear Run History | Forget results |

### Cookies

Without a cookie selected in the [Cookies view](../guide/responses.md#cookies), each asks which one.

| Command | Does |
|---|---|
| Show Cookies | Opens the Cookies view |
| Add Cookie... / Edit Cookie... / Delete Cookie | Changes the cookies kept between runs |
| Copy Cookie Value | Copies the whole value |
| Open What Set the Cookie | Goes to the script line, or the request whose response set it |
| Clear Cookies... | Deletes every cookie of the project, or of a domain |
| Refresh Cookies | Reads the cookies again |

### Projects, variables and secrets

| Command | Does |
|---|---|
| Add... | One menu for everything you can add: a request file, variable, profile, secret, cookie, auth, script hook, project, OpenAPI pull or CI workflow (also the **+** in the sidebar) |
| Create Hurl Project... | Sets up `.hurl/` in a folder |
| New Request File... | Creates a `.hurl` file |
| New Scratch Request | Opens a request to try things in, outside Git and test runs |
| Select Profile... | Picks the active profile (also in the status bar) |
| Use Profile | From the Variables & Profiles view: makes a profile the active one |
| Add Profile... / Rename Profile... / Delete Profile | Edit profiles in `settings.json` |
| Edit Variables | Opens the [variable editor](../guide/variables.md#the-variable-editor): every value, saved where it's stored |
| Add Variable... / Edit Value... / Rename Variable... / Delete Variable | Edit variables where they're defined |
| Copy {{name}} | From the Variables & Profiles view: copies a reference to paste into a request |
| Set Secret... / Remove Secret... | Keychain secrets for this project |
| Clear Captured Values | Forgets cached captures |
| Open Project Settings | Opens the [settings page](./settings-json.md#change-them-without-the-file): every setting of `.hurl/settings.json`, for the project, a workspace level or a profile |
| Show Workspace Levels | Lists the `.hurl/` levels a file sees |
| Check Project Configuration | Re-checks `.hurl/` files |
| Add CI Workflow... | GitHub Actions, GitLab CI or an npm script |

### Auth

| Command | Does |
|---|---|
| Configure Auth... | Sets up the project's or a profile's auth, with credentials in the keychain |
| Sign In / Refresh Token / Sign Out (Clear Token) | Manage the cached token |
| Show Token Claims | The decoded JWT header and claims (never the token) |

### Scripts, sync and views

| Command | Does |
|---|---|
| Add Script Hook... | Adds `# @before`/`# @after`/`# @onError` and creates the script |
| New Script Hook... / Attach to Request... / Delete Script | From the Scripts view |
| Pull from OpenAPI/Swagger... | Generates requests from a description |
| Sync API Schemas | Refreshes every sync source |
| Show Request Pipeline and Data Flow | Opens the [graph](../guide/graph.md) |
| Copy Request Pipeline as Mermaid | The graph as a Mermaid diagram |
| Open in Editor / Reveal in Explorer | From an item in the graph: goes to its line, or to its file in the Explorer |
| Open File as Notebook | Each request as a runnable cell |
| Format File | Formats with Hurl's formatter |
| Get Started with Hurl | Opens the walkthrough |
| Refresh Requests / Refresh Variables | The ⟳ button of the Requests and Variables & Profiles views |
| Restart Language Server | Restarts completion and diagnostics |

## Settings

These are VS Code settings (**Preferences: Open Settings**, search `hurl`). Project settings
that should be shared with your team live in [`.hurl/settings.json`](./settings-json.md)
instead, and have a page of their own: **Hurl: Open Project Settings**.

### Editor

| Setting | Default | Description |
|---|---|---|
| `hurl.codeLens.enabled` | `true` | Show Send, Run to Here, Debug and Copy as cURL above each request. |
| `hurl.form.codeLens` | `true` | Show **Edit as Form** above `[Query]`, `[Form]` and `[Multipart]` sections. |
| `hurl.editor.anatomy` | `true` | Draw a faint line between requests in `.hurl` files. |

### Runs and Responses

| Setting | Default | Description |
|---|---|---|
| `hurl.response.showAfterRun` | `true` | Open the response viewer after **Run All Requests in File**, on the first failure or else the last response. |
| `hurl.log.level` | `"full"` | How much of each run the **Hurl** output channel logs. Secrets are redacted. One of `off`, `summary`, `headers`, `full`. |
| `hurl.log.bodyLines` | `20` | With `full`, how many lines of each response body the output channel logs (JSON pretty-printed); `0` logs whole bodies. The response viewer always shows all of it. |
| `hurl.log.showOnRun` | `"onFailure"` | When to bring the **Hurl** output channel to the front after a run. One of `never`, `onFailure`, `always`. |

### Testing

| Setting | Default | Description |
|---|---|---|
| `hurl.testing.include` | `["**/*.hurl"]` | Globs of the `.hurl` files that are requests and tests. |
| `hurl.testing.exclude` | `[]` | Globs of `.hurl` files to leave out, for example `**/fixtures/**`. `files.exclude` and `search.exclude` also apply. |
| `hurl.testing.onlyInProjects` | `"auto"` | Whether `.hurl` files outside Hurl projects (such as fixtures of the app's own tests) count as requests and tests. One of `auto`, `always`, `never`. |

### Project Checks and API Sync

| Setting | Default | Description |
|---|---|---|
| `hurl.configCheck.enabled` | `true` | Check each project's own configuration (.hurl/settings.json, .env files, schemas, sync lock, cache) and show problems, such as unknown settings, missing files or malformed .env lines, in Problems. The same check runs in CI as `hurl-tools check`. |
| `hurl.sync.enabled` | `true` | Generate and refresh requests from OpenAPI and Swagger descriptions (`sync.sources` in .hurl/settings.json), and report requests that changed upstream in Problems. Turn off to hide the commands and stop the background checks. |
| `hurl.sync.previewChanges` | `false` | Review the files an API sync writes in the Refactor Preview before applying them. Every change starts ticked; untick the ones to skip. Off: the sync applies them as one edit that Undo reverts. |

### AI Agents

| Setting | Default | Description |
|---|---|---|
| `hurl.mcp.enabled` | `true` | Offer this workspace's Hurl projects to AI agents in VS Code (such as Copilot agent mode) as an MCP server, `hurl-tools mcp`. Agents can read the project, check requests and run them, limited to the project's hosts, with your approval for requests that change data. Set the rules in `.hurl/settings.json` under `"mcp"`. Not offered in Restricted Mode. See [AI agents](../guide/agents.md). |

### Tools and Diagnostics

| Setting | Default | Description |
|---|---|---|
| `hurl.server.path` | `""` | Path to a `hurl-tools` binary to use instead of the one bundled with the extension. Leave empty to use the bundled binary. |
| `hurl.terminal.addToPath` | `true` | Put the `hurl-tools` the extension uses on `PATH` in the integrated terminal (new terminals). A `hurl.server.path` from a folder's own settings is not put there. |
| `hurl.logLevel` | `"warn"` | How much `hurl-tools` logs to the Hurl output and the language server log: `warn` shows problems only, `debug` every step, hook, variable and cookie change, `trace` everything. Applies to runs right away and to the language server and debugger after a restart. One of `off`, `error`, `warn`, `info`, `debug`, `trace`. |
| `hurl.trace.server` | `"off"` | Trace communication between VS Code and the Hurl language server. One of `off`, `messages`, `verbose`. |
| `hurl.lsp.path`, `hurl.dap.path`, `hurl.runner.path` | `""` | Deprecated: standalone `hurl-lsp`, `hurl-dap` and `hurl-runner` binaries. Use `hurl.server.path`. |

## Snippets

Type a prefix such as `get`, `post`, `crud`, `graphql` or `retry` in a `.hurl` file and press
<kbd>Tab</kbd>. The [snippets page](./snippets.md) lists every one.

## In Neovim

The [Neovim reference](../neovim/reference.md) is this page for hurl-tools.nvim.
