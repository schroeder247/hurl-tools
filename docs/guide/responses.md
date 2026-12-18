# Responses, history and diffs

Every run is kept, so you can look at what came back, turn it into asserts, and compare it
with any earlier run, all without leaving VS Code.

## The response viewer

**Send** opens the response beside your file. Its tabs:

| Tab | Shows |
|---|---|
| **Body** | A tree for JSON, XML and HTML; raw text; an HTML or image preview; a hex view for binary |
| **Headers** | Response headers |
| **Cookies** | Cookies received and sent |
| **Timings** | DNS lookup, TCP connect, TLS handshake, waiting (TTFB), download and total, as bars |
| **Asserts** | Every assert and script `test()`, passed or failed |
| **Captures** | What each capture got |
| **cURL** | The request as a `curl` command |

![The response viewer showing an XML tree](../images/03-response-xml.jpg)

**Pin** keeps a response open while you send others. **Open in Editor** opens the body as a
read-only document with the right language mode, so you can search, fold and use any VS Code
extension on it; **Save As...** gives you an editable copy. **Save Body...** writes the raw
bytes to a file, which is the way to keep images, PDFs and other downloads.

![An image response rendered in place](../images/03-response-png.jpg)

Very large bodies show their first part, and **Save Body...** keeps the whole thing.

### Turn a response into asserts

Right-click any value in a JSON tree, or any node in an XML or HTML tree:

- **Add Assert for This Value** writes `jsonpath "$.name" == "Ada"` (or the matching
  `xpath`) under the request's `[Asserts]`.
- **Capture as Variable...** adds a `[Captures]` line, so later requests can use the value.
- **Copy JSONPath**, **Copy XPath** or **Copy Value**.

This is the fastest way to write tests: send once, then click the values you care about.
XML with a default namespace gets Hurl's `_:` prefix for you.

## The request log

**Output → Hurl** logs each request and response of every run: headers, bodies, asserts
and captures, with secrets masked. Choose how much with `hurl.log.level`, and when the
panel comes to the front with `hurl.log.showOnRun` (by default, only when something fails).

![The Hurl output channel with a run's requests and responses](../images/16-request-log.jpg)

## Responses in the sidebar

The **Responses** view in the Hurl sidebar has three groups:

- **This session**: every run since VS Code started.
- **Last results (cache)**: the latest result of every request, kept in `.hurl/cache/`.
  This is what **Send** reuses for captures, what JSONPath completion reads, and what
  scripts see as `steps`. It's rewritten on each run.
- **Run history**: the last runs of each file, kept in `.hurl/history/`.

Right-click a response to open it, open its body in an editor, compare it, or run it again.

## Run history

Each run of a file is recorded in `.hurl/history/`: every request, response and trace.
By default the last 10 runs of each file are kept, up to 50 MB in total, oldest first out.
Identical bodies are stored once.

- **Pin Run** keeps a run until you unpin it, such as a known-good baseline.
- **Delete Recorded Results...** and **Hurl: Clear Run History** remove runs.
- **Open Run Trace** shows the run's ordered trace: every step, hook, variable and cookie
  change, with timestamps. See [Loops, retries and skips](./control-flow.md#the-run-trace).

History is per user and never committed (`.hurl/.gitignore` covers it). Change the limits
in `.hurl/settings.json`:

```json
{ "history": { "maxRuns": 20, "maxSizeMb": 100 } }
```

or turn it off with `"history": { "enabled": false }`.

## Compare runs

Any two runs of the same request open in VS Code's own diff editor, headers and body side
by side:

- **Compare with Previous Response** on a response.
- **Compare with Another Response...** to pick any other run of that request.
- **Compare Runs...** on a run in Run history to compare whole files.

![Two runs of a request in VS Code's diff editor](../images/10-compare-runs.jpg)

::: tip
Pin a good run before a deploy, run again after it, and compare. You see exactly what
changed in the API, not just whether the asserts still pass.
:::
