# Roadmap

Hurl Tools stays on 0.x until the manual checks in the 1.0 list below are done.
Items here are planned, not promised; order may change.

## Before 1.0

- **Linux glibc floor.** Build the Linux binaries against glibc 2.28 (the VS Code
  Remote floor) with a static libstdc++, so Ubuntu 20.04, Debian 11 and RHEL/Rocky
  8 and 9 work in Remote SSH, WSL and Dev Containers.
- **Manual configuration checks.** Intel Mac, Remote SSH, WSL, Dev Containers,
  Codespaces, Cursor, VSCodium, and Restricted Mode (VS Code trusts every
  workspace during extension tests, so this can't be automated).

## After the UX pass

### Visual request editor (Code view and Editor view)

A visual editor for `.hurl` files in the main editor area, for building and
reordering request steps without writing Hurl syntax. The same file has two
views, and you switch between them like VS Code's Settings or Markdown preview:

- **Code view**: the normal text editor, with the LSP, CodeLens and debugger.
- **Editor view**: a form-based view of the same file.

Design sketch:

- **One file, two views.** A `CustomTextEditorProvider` registered for `*.hurl`
  with `priority: "option"`, so the text editor stays the default and the visual
  one is offered through *Open With…*, a *Hurl: Open in Visual Editor* command,
  and an editor-title toggle. A `hurl.editor.default` setting lets teams flip
  the default.
- **The text is the source of truth.** The webview edits the `TextDocument`
  through `WorkspaceEdit`s, never its own copy, so undo/redo, dirty state, save,
  Git diffs, Live Share and the text view all stay in sync. Each change replaces
  only the lines of the entry it touches, so comments and formatting elsewhere
  are kept.
- **Model from the parser.** The webview gets a structured model of the file
  from `hurl-lsp` (a custom request that returns entries, sections and their
  source ranges, built on the Hurl crate's parser). Text the model can't
  represent is shown as an editable raw block rather than dropped.
- **Steps as cards.** Each entry is a card: method and URL, then tabs for
  headers, query, form/multipart, body (JSON/XML with schema completion),
  options, captures and asserts. Cards can be added, duplicated, reordered by
  drag, disabled, and run on their own with the result shown inline.
- **Data flow.** Captures from earlier steps show up as chips that can be
  dropped into later fields as `{{name}}`; this is the pipeline view, editable.
- **Shared surfaces.** Running, debugging, Test Explorer, Problems and the Hurl
  output channel work the same from either view. Diagnostics from the language
  server are mapped onto the card fields they belong to.
- **Familiar layout.** It should feel like the API clients people already know:
  a request bar (method, URL, Send) on top, request tabs (Params, Headers,
  Body, Auth, Captures, Asserts, Scripts) below it, and the response with Body,
  Headers, Cookies, Timeline and Tests tabs beside or under it.
- **Script data on each step.** A Scripts tab and a side panel on each card show
  the step's `@before`/`@after` hooks: what the hook received (request,
  response, variables) and what it changed (`vars.set`, request edits, logs,
  `test()` results) on the last run, with a link to the script and a Debug
  button.
- **Latest data per step and per file.** Each card shows its last status,
  time, captures and response from `.hurl/cache/`, with how old it is and the
  profile it ran under; the file header shows the file's last run as a whole.
- **Resolves against the cache.** `{{name}}` in a field shows its current value
  and where it comes from (`.env` layer, profile, secret, or a capture cached
  from an earlier run), the same resolution the runner, hooks and LSP use.
- **Accessibility and themes.** Built with VS Code's webview UI toolkit styles
  and theme variables, keyboard-only operable, with screen reader labels.

**Payload editors.** Each body and parameter type gets a basic editor in the
card, styled like the API clients people know, and each one stays in two-way sync
with the `.hurl` text (it edits only that section's lines):

- **Key/value grid** for headers, `[Query]`, `[Form]`, `[Cookies]` and
  `[BasicAuth]`: one row per pair with an enable checkbox (a disabled row becomes
  a `#` comment), `{{variable}}` completion and value preview, bulk-edit as text.
- **Multipart editor** for `[Multipart]`: rows of text fields and files, with a
  file picker that writes `file,path;` relative to the request and an optional
  content type per file.
- **JSON body**: a text editor with schema completion and validation, plus a tree
  or schema-driven form when an operation schema matches (from API sync).
- **XML body**: a text editor with well-formedness checks, a tree view, and XSD
  validation when a schema is available.
- **GraphQL**: a query editor and a JSON variables editor side by side, completed
  from a synced GraphQL schema.
- **Binary and file bodies**: a file picker for `file,path;` and a base64/hex
  viewer for inline `base64,`/`hex,` bodies, with size and content type shown.
- **Raw and text bodies**: a plain editor with a language picker for highlighting
  (multiline strings with a language hint stay as they are).

These map to what Hurl supports today; text the editors can't represent stays a
raw block.

**Notebook view to match.** Hooks show as their own cells between request
cells (a read-only "before" cell above the request and an "after" cell below,
opening the script on click), so the data flow from step to step is visible.
Their outputs (variables set, logs, tests) render under the cell.

**Cache.** The cache (`.hurl/cache/<path>.hurl.json`, format 3) already keeps
what these views need for each file and each request: the last status, time,
start and end time, asserts, captures, the request as sent, the response, the
variables used and where each came from, and what each hook did. Running one
request keeps the latest results of the others. Hurl's report has no request
body, so the sent body is not cached yet.

Open questions: whether notebooks and the visual editor share a cell model, and
how much of `[Options]` to expose as forms versus a raw block.

## Next: workspaces, control flow and tracing

See [docs/CONTROL-FLOW.md](docs/CONTROL-FLOW.md):

- **Workspace, then Project, then Profile.** Nested `.hurl/` levels have the same
  capabilities. Variables inherit, and the nearest level wins. Captures can be exported
  upward with `# @export`. Scripts can read steps across files and levels. The trees show
  every level, with each item's origin.
- **Rust-owned control flow** from hooks: `hurl.run`, keys and a run-time path, with no
  `goto` and no new DSL.
- **Event hooks**: `@onError`, `@onEvent` and `ctx.on(...)`, which can retry, skip,
  continue or abort, with limits.
- **One ordered trace per run**, which history, Test Explorer, the debugger and CI all
  read. Seeded values with `--seed` replay.
- **Tracing and typed errors across the binary**: `--log-level`, `--trace`, a log file per
  run, and the Output channel.

## Auth methods

These come after workspaces. See [docs/AUTH.md](docs/AUTH.md). Auth is set per workspace,
project or profile (and inherited), with credentials in the keychain. The methods:

- Basic, bearer and API key
- OAuth 2: client credentials, password, auth code with PKCE (VS Code URI handler), and
  device code. Tokens are cached and refreshed automatically.
- SigV4, Digest, NTLM and Negotiate
- mTLS
- JWT
- custom auth through hooks

Auth is derived from OpenAPI `securitySchemes`. VS Code gets an Auth node in the sidebar,
palette commands and a status-bar state.

## Reference workspace

This comes after workspaces and control flow land. `examples/workspace/` is a realistic
workspace that CI runs and that every Mac round uses as its benchmark. It has:

- **Several nested projects** at different levels. Each is synced from a real public
  OpenAPI spec (httpbin, PokeAPI, Petstore, GitHub read-only), plus a local mock server
  for write and auth flows.
- **Multiple profiles per project**, with auth and secrets shared at the workspace level,
  and `@export` across levels.
- **Complex scripts**: `hurl.run` loops and branches, and data-driven runs over CSV and
  JSON datasets.
- **Errors and state**: `@onError` retries, and cookies shared across files.
- **The full trace** of every run.
- **A test matrix** that runs in CI.

## Later

- One-time import from Postman, Insomnia, `.http` files and HAR (phase F; OpenAPI
  and Swagger are covered by API sync).
- Zed extension parity.

## Shelved / later

These were considered and set aside for now, not planned:

- A bridge to the app's own code (calling into the project's code from hooks).
- npm packages and OS access (file system, processes) in scripts.
- "Convert to Hurl" from client code (fetch, axios, HttpClient, ...).
- Recording traffic into `.hurl` files.
- CodeLens on route handlers that generates requests.
