# Hurl for VS Code

Language support for [Hurl](https://hurl.dev) HTTP testing files.

**[Read the user guide](https://schroeder247.github.io/hurl-tools/)** for a tour of every feature, with examples.

## Features

- **Syntax Highlighting** - Full syntax support for .hurl files
- **IntelliSense** - Completions for HTTP methods, headers, sections, queries, predicates
- **Hover Information** - Documentation for variables, status codes, queries
- **Diagnostics** - Real-time error checking and undefined variable warnings
- **Go to Definition** - Navigate to variable definitions in .env and config files
- **Formatting** - Format .hurl files (hurlfmt built in)
- **Debugging** - Step-through debugging with breakpoints
- **Run Tasks** - Execute .hurl files directly from the editor
- **CodeLens** - Send, Run to here, Debug and Copy as cURL above every request, with inline status and timing after a run
- **Test Explorer** - Every file and request is a test; failures point at the failing assert line
- **Response viewer** - A summary bar (method, URL, status, time, size) and tabs for Body (JSON and XML/HTML trees with a filter, raw, HTML and image preview, hex for binary, Open in Editor, Save Body), Headers, Cookies, a Timings waterfall, Asserts, Captures and cURL; pin a response to keep it open. See the [guide](https://github.com/schroeder247/hurl-tools/blob/main/docs/guide/responses.md)
- **Request form** - **Edit as Form** shows a request's headers, query parameters and form or multipart body as rows that edit the `.hurl` text as you type (Undo works, comments stay). Schemas add types, required fields, drop-downs and missing-field chips, and **Insert JSON body** writes a schema snippet you Tab through. See the [guide](https://github.com/schroeder247/hurl-tools/blob/main/docs/guide/request-form.md)
- **Right-click actions** - Add an assert or capture from any JSON value or XML/HTML node in the response, copy its JSONPath or XPath, run a folder from the Explorer
- **Pipeline and data flow** - A graph of each file's requests and the data between them: captures, values set by script hooks, cookies, `hurl.run` calls, and inputs grouped in boxes by the workspace level and profile that define them. Hover to trace a value's lineage, click anything to open where it is defined, right-click to reveal it in the Explorer; export as Mermaid. See [How data flows](https://github.com/schroeder247/hurl-tools/blob/main/docs/DATA-FLOW.md)
- **Notebooks** - Open a .hurl file as a notebook with each request as a runnable cell; it saves back as plain Hurl
- **Profiles** - Pick a profile from `.hurl/settings.json` in the status bar; each project remembers its own
- **Secrets** - Projects list the secret names they need; each person stores values in the OS keychain with **Hurl: Set Secret**, and Hurl redacts them in all output
- **Projects anywhere** - **Hurl: New Project** sets up `.hurl/` at a repo's root or in a subfolder of an existing repo; multi-root workspaces and several projects per repo work
- **Script hooks** - Run JavaScript before or after a request with `# @before sign.js` / `# @after check.js`; scripts get typed IntelliSense for your project's variables and secrets, and run sandboxed on V8
- **API sync** - **Hurl: Pull from OpenAPI/Swagger...** turns an OpenAPI 3 or Swagger 2 file or URL into one request per endpoint, with body schemas; **Hurl: Sync API Schemas** refreshes them and keeps your edits
- **Get Started** walkthrough - **Hurl: Get Started** tours the main workflows

## Requirements

None. The extension ships a `hurl-tools` binary for your platform (Windows, macOS,
Linux, Alpine) that contains the language server, debug adapter, runner, and
Hurl 8.1 itself, so you do not need to install `hurl` or `hurlfmt`.

To use your own build instead, set `hurl.server.path` to a `hurl-tools` binary.

## Usage

### Two ways to use it

- **An API-testing project of its own.** Run **Hurl: Create Hurl Project...** in an empty
  folder: `.hurl/` holds settings, profiles, environments, scripts and schemas, and the
  **Hurl** view in the Activity Bar lists every request.
- **Inside another project** (a Node, .NET, Rust... repo). Create the project in a
  subfolder such as `api-tests/`; everything Hurl needs stays in `api-tests/.hurl/`.
  The app's own `.env`, tests and tooling are left alone: Hurl only treats `.env` files
  inside `.hurl/` as its environments, its tests sit under **Hurl** in the Testing view
  next to the language's own, its problems are labelled `hurl`, and the extension does
  not start in workspaces without `.hurl` files.

### Running requests

| Action | Windows / Linux | macOS |
|---|---|---|
| Send the request under the cursor and open the response | Ctrl+Enter | Cmd+Enter |
| Run every request in the file (also ▷ in the editor title) | Ctrl+Alt+Enter | Cmd+Option+Enter |
| Run the file in a terminal with Hurl's verbose output | Ctrl+Shift+Enter | Cmd+Shift+Enter |

**Send** and **Run to here** also sit above every request, and **Rerun Last Request**
is in the Command Palette. Captures from earlier requests are reused.
- The **Testing** view runs files, folders or single requests.

### The Hurl sidebar

The **Hurl** icon in the Activity Bar opens:
- **Requests**: each project's files and requests with their last status; send or run inline.
- **Variables & Profiles**: shared and per-profile variables (`settings.json`), `.env`
  files, keychain secrets and captured values. Add, edit, rename or delete from the
  context menu; the files are updated in place and stay the source of truth.
- **Scripts**: hook scripts and the requests that use them; create one or attach it.
- **Responses**: this session's runs, the cached last results, and **Run history** (the
  last 10 runs of each file, kept in `.hurl/history/` and never committed). Right-click a
  response to open it, open its body in a read-only editor, compare it with the previous
  response or any other run of the same request, or run it again. Right-click a run to run
  the file again, compare it with another run, pin it (pinned runs are kept until unpinned)
  or delete it. `history` in `.hurl/settings.json` sets `maxRuns` and `maxSizeMb`
  (default 50), or turns it off with `"enabled": false`.

### Where results show

- **Response viewer**: body, headers, cookies, timings, asserts, captures and cURL.
- **Output → Hurl**: each request and response, with headers, bodies, asserts and
  captures (`hurl.log.level`, `hurl.log.showOnRun`).
- **Problems**: failed asserts and errors on their line.
- **Test Results**: the same log for runs from the Testing view.
- CodeLens above each request shows its last status and time.

### Debugging

1. Set breakpoints on HTTP entry lines (GET, POST, etc.)
2. Press F5 or use Run > Start Debugging
3. Step through requests with F10; captures, cookies and hook variables carry to the next request
4. Inspect captured variables and the response (as a JSON tree) in the Variables panel, and
   evaluate JSONPath in the Watch panel
5. Hook output and failed hook tests appear in the Debug Console
6. Breakpoints in `.hurl/scripts` stop inside hooks: VS Code's JavaScript debugger attaches to
   each hook as it runs (turn off with `"debugScripts": false` in the launch configuration)

### Script hooks

Put scripts in `.hurl/scripts/` and bind them to a request with a comment above it:

```hurl
# @before sign.js
# @after check.js
POST {{host}}/orders
```

```js
// .hurl/scripts/sign.js
vars.set("signature", sign(request.url, secrets.get("API_KEY")));
```

```js
// .hurl/scripts/check.js
test("created", () => expect(response.status).toBe(201));
```

A script is plain JavaScript that runs top to bottom. `request`, `response`, `vars`,
`secrets`, `test`, `expect` and the rest are already in scope, and the `# @before`,
`# @after` or `# @onError` comment decides when it runs, so there is nothing to export.
Using `response` in a `@before` script gives an error that says why.

Variables a hook sets are available to later requests as `{{signature}}`. Failed `test()`s are
reported on the hook's line like a failed assert. **Hurl: Add Script Hook** (right-click a
request) creates both the comment and the script. Hooks for every request go in settings:
`"scripts": { "before": ["auth.js"], "timeoutMs": 5000 }`. Scripts run in a sandbox: they can
import only other files in `.hurl/scripts/`, and have no file system or network access.

Hooks can read the file's other requests through `steps`, by position (`steps[1]`) or by a
`# @name` comment. Each step has its latest response and captures: from this run if it already
ran, otherwise from the last run cached in `.hurl/cache/` (`step.fromCache` says which), so
running one request on its own still sees what earlier ones returned:

```hurl
# @name login
POST {{host}}/login

# @before use-token.js
GET {{host}}/me
```

```js
// .hurl/scripts/use-token.js
vars.set("token", steps.login.response.json().token);
```

#### What a hook can read and change

| In scope | Read | Change |
|---|---|---|
| `request` | method, url, headers, query, cookies, body (`text()`, `json()`, `bytes()`); after sending, what Hurl actually sent | in `before`: `headers.set/add/delete`, `query.set/add/delete`, `body.set(obj or text)`, `method`, `url` |
| `response` (after) | status, version, url, `headers.get/getAll`, cookies, `text()`/`json()`/`bytes()`, timings, redirects, certificate | read-only: it is what the server sent |
| `project` | `project.variables.host` (current value), `project.sources.host` (where it comes from), root, scope, profile | assigning `project.variables.x` is `vars.set` |
| `vars` | `get`, `has`, `all`, `source` | `set` (this run), `persist(name, value, { local })` (saved to `.hurl/.env` or `.env.local`) |
| `secrets` | `get`, `has`, `names` (values are masked in logs, reports and output) | `set`: saved to the keychain when run from VS Code, this run only from a terminal or CI |
| `cookies` | the project's jar: `get`, `find`, `all` | `set`, `delete`, `clear` (used by the next request, kept in `.hurl/cache/cookies.txt`) |
| `hurl` | `newUuid()`, `newDate()`, `getEnv(name)`, `version` | `run(file, { vars, key })` runs another file; `stop(reason)` ends this one |
| `run` | id, file, phase, os, arch, ci, startedAt, Hurl and tools versions | |
| `steps` | other requests of the file: request, response, captures | |

```js
request.headers.set("X-Request-Id", hurl.newUuid());
request.headers.set("Authorization", `Bearer ${secrets.get("API_KEY")}`);
request.query.set("region", project.variables.region ?? "eu");
request.body.set({ ...request.body.json(), sentAt: hurl.newDate() });
```

Every `test()` shows as a check, passed or failed: in the response's Asserts tab, under the
request in Test Explorer, in the Output log and, when it fails, in Problems on the hook's line.
Saved variables and secrets are logged in the Output view. Response history and the cache are
never changed by hooks.

Everything in scope is typed, so it completes with no setup. After a run, `steps.login.response.json()` is typed from the cached body, so `.token` completes
and a wrong type is flagged. In `.hurl` files, `jsonpath "$.`, `xpath "/` and `header "` in
asserts and captures complete from the request's last cached response.

#### Control flow: loops, retries and skips

The `.hurl` files stay plain Hurl; the runner does the running and hooks decide what runs
next.

- `hurl.run("items/get.hurl", { vars: { id }, key: id })` runs another file now, with this
  run's variables, secrets and cookies, and returns its captures, steps and tests. Loops and
  conditions are ordinary JavaScript around it.
- `skip("reason")` in a `@before` script leaves the request unsent; it shows as skipped in
  Test Explorer. `hurl.stop("reason")` runs no more requests of the file.
- `# @onError retry.js` above a request runs the script when the request fails. It reads
  `event` and calls `retry()` (or `retry({ vars })`), `skip(reason)` or `abort(reason)`;
  doing nothing continues the run. Retries stop at `scripts.maxRetries` (2), nesting at
  `scripts.maxDepth` (16).

```js
// .hurl/scripts/retry.js
if (event.status === 503 && event.canRetry) retry();
```

Every call, retry and skip is in the run's trace, under its run-time path.

#### Module scripts

A script can also be an ES module that exports one function per phase:
`export function before(ctx)`, `after(ctx)` and `onError(ctx)`, where `ctx` holds the same
names. Use it when one file serves several phases. An `onError` function returns its
decision: `"retry"`, `{ action: "retry", vars }`, `"skip"`, `"continue"` or `"abort"`. Type
the context with `/** @param {HurlBeforeContext} ctx */` (or `HurlAfterContext`,
`HurlErrorContext`); **Add Hurl types** adds it. Any file with an `export` is a module
script; one without is a plain script.

### Logs and run traces

Set `hurl.logLevel` to `debug` to see each step, hook, request change, variable and cookie
write in the Hurl output (`trace` shows everything). On the command line:
`hurl-tools run --log-level debug --trace run.json api.hurl`. Each run in history keeps its
trace (`<run>.trace.jsonl`): right-click a run in Run history, **Open Run Trace**.

### API sync (OpenAPI and Swagger)

**Hurl: Pull from OpenAPI/Swagger...** (Command Palette, the Requests view menu, or right-click
an `openapi`/`swagger` file in the Explorer) asks for a description in the workspace, a file
elsewhere or a URL. It writes one request per operation to `.hurl/generated/<name>/<tag>/`,
request and response schemas to `.hurl/schemas/generated/`, an index of every operation to
`.hurl/schemas/operations.json`, and records the source in `.hurl/settings.json`:

```json
{ "sync": { "sources": [ { "name": "petstore", "from": "specs/petstore.yaml" } ] } }
```

A source can also be a URL, or a `command` that prints or exports the description (run only in
trusted folders). **Hurl: Sync API Schemas** refreshes every source. All changes show in the
Refactor Preview first and can be undone. A request you edited is never overwritten: when its
operation changes upstream it shows in Problems with **Compare with Upstream**, **Take Upstream
Version** and **Keep My Version**, and operations removed upstream offer **Delete This Request**.
Local description files are rechecked when they change; URLs are only fetched when you sync.

The base URL comes from the description's first server, resolved against the description's
own URL when it is relative (petstore3's `/api/v3` becomes
`https://petstore3.swagger.io/api/v3`); sync offers to set it as `{{host}}` when the project has
none. A description behind auth takes `headers`, with `{{name}}` read from a secret stored by
**Hurl: Set Secret** (or `HURL_SECRET_<name>` in CI), `.hurl/.env.local` or `.hurl/.env`:

```json
{ "name": "internal", "from": "https://api.internal/openapi.json",
  "headers": { "Authorization": "Bearer {{spec_token}}" } }
```

From a terminal or CI:

```bash
hurl-tools sync --from https://petstore3.swagger.io/api/v3/openapi.json --save   # add a source
hurl-tools sync                                                                  # refresh all
hurl-tools sync --check                                                          # exit 1 on drift
hurl-tools sync --from https://api.internal/openapi.json -H "Authorization: Bearer {{spec_token}}"
```

`--check` exits 1 when requests or schemas would change (and names the schema files), and 2
when a description can't be read, so CI can tell drift from an unreachable server.

`.hurl/sync.lock` records what sync wrote; commit it with the requests. Turn the feature off
with `hurl.sync.enabled`.

### Secrets

List the secrets a project needs in `.hurl/settings.json`, and use them like any variable:

```json
{ "variables": { "requiredSecrets": ["API_KEY"] } }
```

Each person runs **Hurl: Set Secret** once; the value is kept in the OS keychain for that
project, never in the repo, and passed to Hurl as a secret so it is redacted in responses,
logs and reports. In CI, set `HURL_SECRET_API_KEY` instead.

### Security, privacy and enterprise use

- **No telemetry.** The extension collects and sends nothing; the only network traffic is the
  requests you run.
- **Offline.** Everything runs from the bundled `hurl-tools` binary; nothing is downloaded at
  install or run time. API sync fetches a description URL only when you pull or sync it.
- **Workspace Trust.** In Restricted Mode you can edit, complete and lint `.hurl` files, but
  requests, tests, notebooks, scripts and the debugger only run once the folder is trusted,
  since a `.hurl` file can send local files to any server. `hurl.server.path` is ignored in
  untrusted folders.
- **Proxies and certificates.** Runs use VS Code's `http.proxy` and `http.noProxy` unless
  `HTTPS_PROXY` / `NO_PROXY` are already set. Use `http.cacert`, `http.cert` and `http.key` in
  `.hurl/settings.json` for a corporate CA or client certificates (mTLS).
- **Remote development.** The extension runs where your files are, so Remote - SSH, WSL, Dev
  Containers and Codespaces install the binary for that machine.
- **Verifiable releases.** Each GitHub release carries the VSIXs, CycloneDX SBOMs for the
  binary and the extension, SHA-256 checksums, and signed build provenance:
  `gh attestation verify hurl-*.vsix -R schroeder247/hurl-tools`.

### Workspaces and projects

Every folder with a `.hurl/` is a level: a workspace at the top, a project per API below
it, profiles inside each. A project inherits the settings, profiles and `.env` files of the
levels above it, up to the repository root, and the nearest level wins. So `host` can live
once in the workspace and `token` in each project.

- The Variables view shows each project's own groups, then **Inherited from …** for every
  level above, with overridden values marked.
- **Hurl: Show Workspace Levels** lists the levels a file sees and opens one.
- Scripts read `project.variables.x` (the value in effect) or `workspace.variables.x` (the
  workspace's own), and `project.scope` says where the project sits, like `apis/pets`.
- `"inherit": false` in a project's settings makes it standalone.

### Configuration

Project settings live in `.hurl/settings.json` (created by **Hurl: New Project**, validated
with IntelliSense from a published schema):

```json
{
  "variables": {
    "inline": {
      "host": "https://api.example.com"
    }
  },
  "profiles": {
    "dev": {
      "variables": { "host": "http://localhost:3000" }
    }
  }
}
```

Every file under `.hurl/` is checked: `settings.json`, the `.env` files, body schemas and
their registry, the sync lock and the cache. Problems show in the Problems panel as
"Hurl config", with quick fixes for typos and an unreachable `$schema`. Run the same check
in CI with:

```bash
hurl-tools check          # every project below the current folder; exit 1 on an error
hurl-tools check --json   # machine-readable findings
```

### Extension Settings

- `hurl.server.path` - A `hurl-tools` binary to use instead of the bundled one
- `hurl.codeLens.enabled` - Show Send, Run to Here, Debug and Copy as cURL above each request
- `hurl.trace.server` - LSP tracing level (off, messages, verbose)
- `hurl.configCheck.enabled` - Check each project's `.hurl/` configuration and show problems
- `hurl.sync.enabled` - API sync commands and the upstream-change checks in Problems
- `hurl.sync.previewChanges` - Review API sync changes in the Refactor Preview, ticking the ones to write (off by default: a sync applies as one edit that Undo reverts)

## Snippets

| Prefix | Description |
|--------|-------------|
| `get` | GET request |
| `post` | POST request with JSON body |
| `put` | PUT request with JSON body |
| `delete` | DELETE request |
| `bearer` | Request with Bearer token |
| `basic` | Request with Basic auth |
| `captures` | Captures section |
| `asserts` | Asserts section |
| `jsonpath` | JSONPath assertion |

## License

[Apache-2.0](https://github.com/schroeder247/hurl-tools/blob/main/LICENSE). Bundles the
[Hurl](https://hurl.dev) engine (Apache-2.0, Copyright Orange); see
[NOTICE](https://github.com/schroeder247/hurl-tools/blob/main/NOTICE).

This extension is an independent, community project and is not affiliated with,
endorsed by, or sponsored by Orange or the Hurl project.
