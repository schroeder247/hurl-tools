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
- **Accessibility and themes.** Built with VS Code's webview UI toolkit styles
  and theme variables, keyboard-only operable, with screen reader labels.

Open questions: whether notebooks and the visual editor share a cell model, and
how much of `[Options]` to expose as forms versus a raw block.

## Later

- Import from Postman, Insomnia and OpenAPI collections (deliberately not a
  priority).
- Zed extension parity.
