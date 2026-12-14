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

**Notebook view to match.** Hooks show as their own cells between request
cells (a read-only "before" cell above the request and an "after" cell below,
opening the script on click), so the data flow from step to step is visible.
Their outputs (variables set, logs, tests) render under the cell.

**Cache work this needs.** The v2 cache (`.hurl/cache/<path>.hurl.json`) already
keeps the latest result per file and per entry: status, time, asserts,
captures, response and a content hash, plus the profile; runs, hooks and the LSP
already read captured variables from `.hurl/.env.cache`. Gaps to close first:

1. Running one request or "run to here" rewrites the file's cache with only the
   entries that ran, so other steps lose their latest data. Merge by entry
   instead, keeping entries whose content hash still matches.
2. Hook data is not cached: variables a hook set, request changes, logs and
   `test()` results.
3. Only `METHOD url` of the request is kept, not the resolved request that was
   sent (URL, headers, body, with secrets redacted).
4. Timestamps are per file, not per entry; variables used and the layer each
   came from are not recorded yet.

Open questions: whether notebooks and the visual editor share a cell model, and
how much of `[Options]` to expose as forms versus a raw block.

## Later

- Import from Postman, Insomnia and OpenAPI collections (deliberately not a
  priority).
- Zed extension parity.
