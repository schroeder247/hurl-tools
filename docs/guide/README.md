# Hurl for VS Code: user guide

How the extension's pages and editors work, from sending a first request to driving
requests from schemas. The `.hurl` file is always the source of truth: every page reads
it and edits it, and everything works as plain Hurl on the command line and in CI.

| Page | What it covers |
|---|---|
| [Response viewer](response-viewer.md) | Status, timings, bodies of every type, asserts and captures |
| [Request form](request-form.md) | Headers, query, form and multipart rows that edit the `.hurl` text |
| [Schemas in the editor](schemas.md) | How schemas drive completion, checks, the form and body snippets |
| [How data flows](../DATA-FLOW.md) | Captures, hooks, cookies and the pipeline graph |
| [Control flow](../CONTROL-FLOW.md) | Loops, retries and skips from script hooks |
| [Authentication](../AUTH.md) | Tokens, OAuth and signing |

## Design rules

These rules apply to every page the extension adds:

- **Native first.** Results go to VS Code's own surfaces (Problems, Test Explorer, Output,
  diff editor) before a custom page. Webviews are only for what VS Code has no view for:
  the response viewer, the request form and the pipeline graph.
- **Text is the truth.** Pages never hold state of their own. The form writes one line of
  the `.hurl` file per change, so Undo, Git and code review see ordinary edits.
- **Looks like VS Code.** Pages use the theme's colors, fonts and codicons, so they follow
  light, dark and high-contrast themes, and every control works with the keyboard.
- **Quiet by default.** Lenses and panels appear where they help and can be turned off
  (`hurl.codeLens.enabled`, `hurl.form.codeLens`, `hurl.response.showAfterRun`).
