# Control flow, event hooks and tracing (design)

Status: the design that the work followed. Most of it is shipped; the
[scripts guide](./guide/scripts.md) says what works today. These parts are not built:
`# @data`, `hurl.parallel`, `@onEvent`, `# @export` and per-level secrets.

## Rules

1. **`.hurl` files stay plain Hurl.** No new DSL and no new syntax in `.hurl` files. A
   file runs the same in `hurl` itself, except that it has no hooks.
2. **The Rust binary owns execution.** `hurl-tools` runs every request, and records the
   trace, cache, history and cookies. JavaScript only decides what runs next, through ops
   that the binary exposes to the embedded V8. The VS Code extension only displays
   results. The CLI, CI, the debugger and the editor all behave the same way.
3. **Everything is traced.** Every step can be found again: when it happened, where it was
   in the call path, and which `.hurl` line and JS line caused it.
4. **Hook errors never crash the runner.** They are caught, attributed, and then the run
   continues or aborts, as the options say.

## Data model

The data model has three levels:

- **Workspace**: the VS Code workspace, or the root `.hurl/`. It holds shared settings,
  auth and secrets.
- **Project**: each nested `.hurl/`, one per API. It holds the host, schemas, cookies and
  history.
- **Profile**: a profile inside a project.

Variables and `.env` files inherit up the directory tree, and the nearest one wins.
Scripts read either level explicitly: `workspace.variables.x` or `project.variables.x`,
plus `profile`. `sources` and hovers say which level a value came from.

Every `.hurl/` level has the same capabilities: settings, profiles, env, secrets, schemas,
scripts, cookies and history. A level differs only in where it sits in the tree.

### What is built

- Levels: every folder with `.hurl/` from the repository root (`.git`) down; the home
  folder and `"inherit": false` stop the climb.
- Settings merge from the top down (objects key by key; an upper level's relative
  `variables.files` resolve from its own folder). Profiles of every level are available.
- `.env`, `.env.local` and `.env.<HURL_ENV>` of each level apply in that order, upper
  levels first.
- Runner, LSP (completion, undefined variables), hook types, the Variables view
  (**Inherited from …**, overrides marked) and **Hurl: Show Workspace Levels** follow it.
- Scripts: `workspace.variables`, `workspace.sources`, `project.scope`.
- The nearest level wins whatever the kind of value: a project's `.env` beats a
  workspace's `settings.json`. Within one level, settings beat `.env`.
- Hooks: a script a project does not have is taken from the nearest level above.
- Helper files that hooks run with `hurl.run(file, { vars })`, and that read a passed
  variable, are left out of project and workspace runs and Test Explorer.
- Values that a file captures, or its scripts set, reach the files after it in the run. Captures
  also reach later runs, through `.hurl/.env.cache`. `steps.from("login.hurl")` reads another file's requests.
- Not built yet: `# @export`, secrets per level.

### Steps across files and levels

- Scripts can read the steps of any file in the same scope or a scope above it, for
  example `steps.from("../auth/login.hurl").login` or `workspace.steps["auth/login"].login`.
- A step's data comes from this run if that file ran, and otherwise from the cache, with
  `fromCache` set.
- These references are typed and complete in the editor.
- `.hurl` files stay plain Hurl, so for them the bridge is variables. A capture can be
  exported to its project or workspace scope with a comment such as `# @export token`.
  Lower files then use `{{token}}` through normal inheritance.

### Trees show every level

The Hurl sidebar (variables, profiles, scripts, cookies) and Test Explorer show every level.
At each lower level, inherited items are visible and marked with the level they come from,
and overrides are flagged.

## Running other files from a hook: `hurl.run`

```js
// .hurl/scripts/each-user.js, bound with # @after each-user.js
for (const user of response.json().users) {
  const r = hurl.run("users/get.hurl", { vars: { id: user.id }, key: `user=${user.id}` });
  if (r.failed) break;
}
```

- `hurl.run(file, { vars, key })` is a Rust op. The binary runs the file as a sub-run, with
  the caller's variables, secrets and cookie jar, and returns a typed result: exit code,
  captures, each step's status and failures, and hook tests. (Built; running a file under
  another profile is not.)
- There is deliberately no `goto` and no `setNextRequest`. Loops, conditionals and
  data-driven runs (over CSV or JSON loaded by a hook) are ordinary JavaScript around
  `hurl.run`. A small `skip(reason)` and `hurl.stop(reason)` cover the rest.
- Declarative options come first where they are enough: `# @data users.csv` above a
  request, and skip conditions.
- Runs are sequential unless the hook asks for `hurl.parallel([...])`.
- Limits: call depth 16, a cap on instances per step, a recursion check and an overall
  timeout. Each limit has a setting.
- The LSP infers each file's inputs (the variables it reads and does not define) and
  outputs (its captures). That gives `hurl.run("x.hurl", { vars: { … } })` completion, a
  warning for a missing input, and a typed result. A target that is not a literal gets a
  warning, because it can't be checked.

## Two identities per request

- **Static id: file plus `# @name`, or file plus index.** The cache, types and IntelliSense
  use it. The cache keeps the latest result for each static id, which is what
  `steps.login` reads.
- **Run-time path: the call path plus a key.** For example
  `checkout#main > orders.hurl#create[order=42]`. The key comes from `hurl.run(…, { key })`,
  or else from the position, with a hint to add a key. Every instance of a run is kept:
  `steps.create.all` and `steps.create.get("order=42")`. The number kept per key has a
  limit.

## One ordered trace

Each run writes a single ordered trace. History, Test Explorer, the debugger, notebooks,
CI reports (JUnit names use the run-time path) and the Output log all read it.

Every event in the trace has:

- `ts`: an RFC 3339 timestamp in microseconds, and `seq`
- `path`: the run-time path
- `kind`: one of `run.start/end`, `step.start/end`, `hook.enter/exit`, `call.start/return`
  (for `hurl.run`), `var.set/persist`, `cookie.set/delete/clear`, `secret.set` (the name
  only), `branch.taken`, `step.skipped` (with a reason), `retry`, `error`
- `hurl`: the `.hurl` file and line, and `js`: the script file and line (taken from the V8
  stack and mapped to the source)
- `data`: a small payload for the kind. Secrets are masked.

Skipped steps are recorded with their reason. Branches record only what ran.
`hurl.random()` and `hurl.now()` are seeded, and their values go into the trace, so
`--seed <n>` replays a run exactly.

Each surface shows the trace this way:

- **Test Explorer**: a nested tree, with iterations as children named by their key.
- **Pipeline graph**: loops drawn as stacked nodes.
- **Debugger**: the real call stack (file, then `hurl.run`, then the entry, then the hook).
- **History**: the full trace is stored with each run.

## Event hooks

Scripts can react to what happens during a run. For example, a script can run a call a
different way, or change a variable, after an error.

```hurl
# @onError retry-login.js
GET {{host}}/orders
```

```js
// .hurl/scripts/retry-login.js
if (event.status === 401) {
  retry({ vars: { token: hurl.run("login.hurl").captures.token } });
}
```

- **Kinds**: `@onError` and `@onEvent`. They can be bound to one request (a comment above
  it), to a file (settings) or to a project.
- **Handlers can also be registered from inside a hook**:
  `ctx.on("assertFailed" | "httpError" | "timeout" | "hookError", fn)`.
- **What a handler receives**: a typed event with its kind, the trace path, the `.hurl`
  and JS file:line, the error, and the request and response.
- **What a handler decides**: one decision, by calling `retry()`, `skip()` or `abort()` (doing
  nothing continues), or in a module script by returning it. The binary carries it out:
  - `retry`, optionally with changed variables, or after a wait
  - `skip`
  - `continue`
  - `abort`
  - or `hurl.run(...)`, to run another file

  The binary dispatches handlers and applies their decisions. Retries are limited
  (`maxRetries`, `maxDepth`). Every handler call and every decision is traced and logged.

### What is built

- `# @onError x.js` above a request, and `scripts.onError` in settings for every request.
- The event: `kind` (`hookError`, `httpError`, `assertFailed`), `attempt` (1 for the first
  try), `maxRetries`, `retries`, `retriesLeft`, `canRetry`, `status`, `message`, `failures`, `path`, `line`; plus the request and response.
- Decisions: `retry` (with `vars`), `skip` (counts as passed, marked skipped in the report,
  cache and Test Explorer), `continue`, `abort` (stops the file). A bare string works too.
- `scripts.maxRetries` (default 2) and `scripts.maxDepth` (default 16) bound retries and
  `hurl.run` nesting. A retried attempt leaves no result of its own; the report entry records `retries`.
- Trace events: `call.start`, `call.return`, `error.handled`, `retry`, `step.skipped`,
  `run.stop`. Nested requests carry their run-time path, such as
  `main.hurl#1 > items/get.hurl[2] > items/get.hurl#1`.
- Not built yet: `@onEvent`, `ctx.on`, `timeout` as its own kind, a changed request on retry.

## Logging and errors across the binary

This layer comes first, and control flow builds on it.

- **`tracing` spans and events everywhere**: runner, sync, LSP, DAP, hooks, cache, history
  and cookies. Levels are used the same way throughout:
  - `error`: what failed
  - `warn`: what was surprising
  - `info`: what changed
  - `debug`: decisions
  - `trace`: data
- **CLI flags**:
  - `--log-level <error|warn|info|debug|trace>`
  - `--trace <file.json>` exports the run's trace as JSON.
  - `--otel` sends the trace to an OpenTelemetry collector when one is configured. This
    is optional and only if it is cheap to add.
- **Typed errors**: each has a context chain saying where, when and with what inputs. On
  user paths there are no panics and no `unwrap`. Each error gives a clear message, the
  trace path, a JS stack mapped to the source, and the failing request and response.
- **Log files and surfaces**:
  - A log file is written for every run, in history next to the run.
  - In VS Code, logs go to the Output channel, with a level setting.
  - Errors also go to Problems, at the right line, and to Test Explorer.

## Order of work

1. Logging and typed errors across the binary, and `--log-level` / `--trace`.
2. The trace format and its writer, and history storing traces.
3. `hurl.run`, keys and the run-time path, with Test Explorer nesting.
4. Event hooks (`@onError`, `@onEvent`, `ctx.on`) and the retry limits.
5. Seeded values and `--seed` replay, and `@data`.
6. The LSP inferring file inputs and outputs, for typed `hurl.run` calls.
