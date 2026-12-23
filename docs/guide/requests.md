# Writing and sending requests

A `.hurl` file is a list of requests, each optionally followed by the response it expects.
The extension adds what you'd want from an API client on top of that text: run buttons,
completion from your schemas and from real responses, and problems flagged as you type.

What to write in the file is in [Hurl from basic to advanced](./hurl-language.md). This page
covers what VS Code does with it. For Neovim, see
[Running, moving and editing](../neovim/running.md).

## Run requests

| Action | Windows / Linux | macOS |
|---|---|---|
| Send the request under the cursor and open the response | <kbd>Ctrl</kbd>+<kbd>Enter</kbd> | <kbd>Cmd</kbd>+<kbd>Enter</kbd> |
| Run every request in the file (also ▷ in the editor title) | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Enter</kbd> | <kbd>Cmd</kbd>+<kbd>Option</kbd>+<kbd>Enter</kbd> |
| Run the file in a terminal with Hurl's verbose output | <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> | <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd> |

To try something without naming a file, run **Hurl: New Scratch Request** (also under
**File > New File...**). It opens `.hurl/cache/scratch.hurl`, which Git ignores and test runs
leave out; without a Hurl project it is kept outside your folder. Sending from an unsaved Hurl
tab keeps its text in a scratch file as well. **Save As** puts one in your project.

Above every request, CodeLens offers:

- **Send**: runs this request only. Captures from earlier requests are reused from their
  last run, so you don't have to re-run a login every time. One marked `redact` is never saved: use
  **Run to here** for a request that needs it.
- **Run to here**: runs every request from the top of the file through this one, so
  captures are fresh.
- **Debug**: the same, but stops at breakpoints. See [Debugging](./testing.md#debugging).
- **Copy as cURL**: the request as a `curl` command, with variables filled in.

A request you are still writing doesn't stop the others: **Send** and **Run to here** leave out
requests with a syntax error outside what they run, and the log says which. A run of the whole
file still stops at the error, as in Hurl.

After a run, each request line gets a ✓ or ✗. A run of the whole file (or up to a request)
that stops at a failure clears the marks of the requests it didn't reach, so an old ✓ never
reads as part of this run. The outcome shows in the status bar until the next run. A run
in a terminal (`hurl-tools run`, **Run File in Terminal**) updates the marks, the response
viewer and Test Explorer too.

The other way round, paste a cURL command (a browser's "Copy as cURL", a snippet from API docs)
on an empty line of a `.hurl` file and it becomes a Hurl request. Undo, or the paste menu
beside it, gives the text itself. **Hurl: Paste cURL as Hurl** does it from anywhere, into the
scratch file when no `.hurl` file is open. It reads commands copied for bash, PowerShell or
cmd.exe, with forms, uploads and cookies, turns `$TOKEN` into `{{TOKEN}}`, and names an option
that Hurl has no equivalent for in a comment.
On the command line it is `hurl-tools import curl`.

It also fits the request to your project: a URL that starts with a base URL variable's value
uses the variable (`GET {{host}}/users`), `location: true` is left out when your settings
already follow redirects, and each request gets a response line (`HTTP 200` for reads,
`HTTP *` for writes, to tighten once you know the status).

**Hurl: Export File as JSON** opens Hurl's JSON model of the file (`hurlfmt --out json`),
for scripts and other tools to read; **Export File as HTML** opens it as a highlighted HTML
page (`hurlfmt --out html`) to publish. Both are in the editor's Hurl menu, and on the command
line as `hurl-tools export json|html FILE`.

At the top of the file, **Run file** runs everything and **Run with profile...** picks a
profile for one run. **Hurl: Rerun Last Request** repeats whatever you ran last, from any
file. Turn CodeLens off with `hurl.codeLens.enabled`.

After a run, each request line shows its result (`200 · 4 ms`), and a pass or fail mark in
the gutter.

::: tip Name your requests
A `# @name login` comment above a request gives it a stable name. Scripts read it as
`steps.login`, the [graph](./graph.md) shows it, and Test Explorer uses it as the test name.
:::

## Reading a request

Colors stay calm and consistent: all keys (header names, query and form keys, options,
capture names) share one color, all values share another, and `{{variables}}` stand out
inside them. On assert lines the query and filters share a color and the predicate stays
quiet. The scheme was measured across 24 popular themes, including both High Contrast themes;
see [syntaxes/README.md](https://github.com/schroeder247/hurl-tools/blob/main/editors/vscode/syntaxes/README.md)
for the scopes and how to restyle any of them.

The editor also marks each request's parts: a faint line between requests, and folding by request, by part (headers, each section, body,
response) and inside JSON and XML bodies. Turn the line off with `hurl.editor.anatomy`.

## IntelliSense

Completion works throughout the file:

- HTTP methods, sections (`[Asserts]`, `[Captures]`, `[Options]`...), headers and status codes.
- Every query, filter, predicate and option of Hurl, in the place it can go: an assert line
  offers queries first, then filters and predicates (only predicates after `not`), and nothing
  while a query or filter still needs its argument. Arguments are snippet placeholders, so
  `split` inserts `split ","` with the separator selected.
- `[Options]` values: `true`/`false`, `brief`/`verbose`/`debug` for `verbosity`, TLS versions,
  duration units.
- `{{` completes every variable the file can see: from settings, `.env` files, profiles,
  secret names and earlier captures, across [workspace levels](./workspaces.md).
- **Endpoints.** After a method, the API's own endpoints for that method, once you have
  [synced its description](./api-sync.md). `GET ` lists paths such as `/users/{id}` with their
  summaries. Picking one adds the host variable and leaves the path parameter ready to fill in.
- **From the last response.** In `[Asserts]` and `[Captures]`, `jsonpath "$.`, `xpath "/` and
  `header "` complete from the request's last cached response, so you pick real keys instead
  of guessing them.
- **From schemas.** JSON bodies complete property names and enum values from the body schema
  that matches the request's URL, whether you wrote it or [synced it from OpenAPI](./api-sync.md).
  Type `{` on the line after a request to get the whole body as a snippet. `[Form]` and
  `[Multipart]` fields complete the same way.

![JSONPath completion offering the keys of the last real response](../images/11-jsonpath-completion.jpg)

Hover a variable to see its current value and where it comes from. Hover a status code, a
section, a query, filter, predicate or option, a function like `{{newUuid}}` or a ```` ```graphql ````
block for its documentation from the Hurl manual, with a link to hurl.dev. A word is read in
its place, so `regex` after a query is the filter, and `location` in `[Options]` is the option. <kbd>F12</kbd> on a variable goes to where it is
defined: the `.env` line, the settings key or the capture.

![Hover on a variable: its value and where it comes from](../images/tour-03-hover-variable.jpg)

## Snippets

Type a prefix at the start of a line and press <kbd>Tab</kbd>. The ones you'll use most:

| Prefix | Inserts |
|---|---|
| `get`, `post`, `put`, `patch`, `delete` | A request, with a body where it needs one |
| `bearer`, `basic`, `apikey` | A request with that kind of auth |
| `capture`, `captureid` | A capture, or a create-then-read pair |
| `assertjson`, `asserterror` | Asserts for a JSON answer, or for an error |
| `crud` | Create, read, update and delete, chained |
| `form`, `upload`, `graphql` | A form, a file upload, a GraphQL query |

[All snippets](../reference/snippets.md).

![A snippet with placeholders to tab through](../images/12-snippet.jpg)

## Problems while you type

The language server checks each file as you edit, and puts findings in the Problems panel
with quick fixes where it can:

- Syntax errors, with Hurl's own message.
- **Undefined variables**, with three ways to define one: in `.env`, in settings or as a
  capture.
- **Bodies**: JSON and XML must be well formed. When a schema matches the URL, the JSON body
  is checked against it (missing required fields, wrong types, unknown enum values).
- **Variables in XML**: Hurl sends an XML body exactly as written, so a `{{name}}` in it isn't filled
  in. Put the XML between a line of ` ```xml ` and one of ` ``` `, and it is.
- **Files**: a `file,data.json;` body or multipart file that doesn't exist. Paths resolve
  from the `.hurl` file's folder, or `files.root` when set, the same rule Hurl uses.
- **URLs**: a variable whose value can't go in a URL as-is, such as one with a space.

![Mistakes flagged while typing: a missing file, an undefined variable and an unencoded URL value](../images/13-authoring-problems.jpg)

Problems from the extension are labelled `hurl` (requests) or `Hurl config` (files under
`.hurl/`), so they never mix with your app's own linters.

## Bodies and payloads

Hurl supports every body type, and the editor helps with each:

| Body | In the request | Editor help |
|---|---|---|
| JSON | a `{...}` or `[...]` block | Schema completion and checks, `{` snippet |
| XML | a `<...>` block, or ` ```xml ` when it has variables | Well-formedness checks, a warning on variables Hurl won't fill in |
| Form | `[Form]` section | Field completion from the schema |
| Multipart | `[Multipart]` with `field: file,photo.png;` | Field completion, missing-file checks |
| GraphQL | a ` ```graphql ` block | Sent as Hurl's GraphQL request |
| Text | a ` ``` ` multiline string, optionally with a language hint | Kept as written |
| File or bytes | `file,data.bin;`, `base64,...;`, `hex,...;` | Missing-file checks |

![Requests with JSON, XML, form, multipart and file bodies after a run](../images/02-bodies-run.jpg)

## Formatting

**Format Document** (<kbd>Shift</kbd>+<kbd>Alt</kbd>+<kbd>F</kbd>) formats `.hurl` files with
Hurl's own formatter, built in, and then lays out JSON and XML bodies: JSON with two spaces, XML with
one tag per line. Key order and `{{variables}}` stay as they are, and so do bodies between lines of
three backticks.

## Notebooks

**Hurl: Open File as Notebook** opens a `.hurl` file with each request as a runnable cell
and its response under it. Running a cell runs every request in it. Saving writes plain Hurl
back, with Markdown cells as comments, so the file stays diffable and runs the same in CI.

![A .hurl file opened as a notebook, with status and capture chips on each cell](../images/17-notebook.jpg)
