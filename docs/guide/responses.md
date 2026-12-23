# Responses, history and diffs

Every run is kept, so you can look at what came back, turn it into asserts, and compare it
with any earlier run, all without leaving VS Code. For Neovim, see
[Responses, filters and history](../neovim/responses.md).

## The response viewer

**Send** opens the response beside your file.

![The response viewer: summary bar, tabs with counts and a JSON tree](../images/response-viewer.jpg)

The bar at the top shows the **method**, the **URL** (its origin dimmed, so the path
stands out), the **status** with its reason phrase (`201 Created`: green for 2xx, blue for
3xx, red for 4xx and 5xx, grey when a hook skipped the request), the **time**, **body
size**, **HTTP version**, any `@onError` **retries**, how many **redirects** were followed,
a **TLS** link on HTTPS, and a link to the request's line.
Its buttons are **Open in Editor**, **Save Body**, **Copy as cURL** and **Pin**. When an
assert fails, a red banner shows the first failure with Hurl's actual and expected values,
and the viewer opens on **Asserts**.

| Tab | Shows |
|---|---|
| **Body** | A tree for JSON, XML and HTML (with a **Filter** box); raw text; an HTML or image preview; a hex view for binary |
| **Log** | Every step of the run, with what was written and what was put in. See [below](#what-was-written-what-was-put-in) |
| **Headers** | Response and request headers, each with a copy button |
| **Query** | The query parameters sent, when there were any |
| **Cookies** | Cookies received, with Domain, Path, Expires, Secure and HttpOnly |
| **Timings** | A waterfall of DNS lookup, TCP connect, TLS handshake, waiting (TTFB) and download |
| **Redirects** | With `location: true`, every hop Hurl followed: method, URL, status, its `Location`, and its headers |
| **TLS** | On HTTPS, the server's certificate: subject, issuer, validity (expired, or days left), serial number, alternative names and the PEM |
| **Asserts** | Every assert and script `test()` as written in the file, failures first, each linked to its line |
| **Captures** | What each capture got, with copy buttons |
| **cURL** | The request as a `curl` command |

Tab labels carry counts, and the Asserts count turns red when one failed.

![The Redirects tab: each hop with its status and Location](../images/24-response-redirects.jpg)

The **TLS** tab flags a certificate that expires within 30 days or has expired, which is what
`certificate "Expire-Date" daysAfterNow > 30` would assert.

![The TLS tab: certificate, validity, alternative names](../images/25-response-tls.jpg)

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

## What was written, what was put in

The viewer shows one response. Its **Log** tab shows the whole run: every request in the order it
ran, also those a script ran with `hurl.run()`, tries that `@onError` sent again, and requests a
hook skipped. Each has its own response. Click a step to open it.

![The Log tab: a hook changed the query, headers and body, each with a link to its line](../images/run-log.jpg)

An open step compares the request in your file with the one that was sent:

| Mark | Means |
|---|---|
| none | Written in the file, with its line |
| **+** | Added: by a script, by `auth`, or as a cookie from the jar |
| **~** | Changed, with the old and the new value. A body shows as a line diff |
| **-** | Removed |

On the right is what did it, as a link: `sign.js:4` is the line of the script, `_login.hurl#login`
the request whose response set the cookie. Below come the **variables it used**, with the file each
came from, and **what it set**: captures, variables, saved values and cookies.

- **Compare Written and Sent** opens the two requests in VS Code's diff editor.
- The globe on a step shows that step's response.
- **Hurl: Show Run Log** opens the log of the request at the cursor. It is also on each run and
  response in the **Responses** view, so runs from **Run history** have theirs.

Headers that Hurl adds to every request (`Host`, `Accept`...) are on one quiet line. Secrets show as
`***`, also where a script put them in. A run keeps up to 5,000 steps and 16 MB of the bodies that
only the log has; the log says how many more ran.

## Cookies

The **Cookies** view in the Hurl sidebar lists the cookies kept between runs, by domain, with what
set each one. Click a cookie to go to that script line or request, or hover for its value, path and
expiry. An expired cookie is marked: it isn't sent any more. Each profile keeps its own cookies: the
view shows those of the profile you have selected.

- **Edit Cookie...** changes the value, and **Delete Cookie** removes it. Try a request with an old
  session, or without one.
- **Add Cookie...** is in the **+** menu and on each domain.
- **Clear Cookies...** in the view's `...` menu starts over. On a domain, it clears that one.

A change applies from the next run of a request or file. A run of a folder or the whole project
[starts without kept cookies](../reference/defaults.md#values-from-earlier-runs). In the debugger, the **Cookie Jar** scope has the same list while
[you are paused](./testing.md#inside-a-request), and from a terminal it's
[`hurl-tools cookies`](./cli-ci.md#cookies). To keep no cookies between runs, set
`"cookies": { "persist": false }` in `.hurl/settings.json`.

## The request log

**Output → Hurl** logs each request and response of every run: headers, bodies, asserts
and captures, with secrets masked. Choose how much with `hurl.log.level`, and when the
panel comes to the front with `hurl.log.showOnRun` (by default, only when something fails).
Bodies are cut after 20 lines (`hurl.log.bodyLines`, `0` for whole bodies); the response
viewer always shows all of it.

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

Each run of a file is recorded in `.hurl/history/`: every request, response, log and trace.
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
- **Compare Runs...** on a run in Run history to compare whole files. Each run in the list
  says whether it passed (`3 requests, all passed`, `1 of 3 failed`).

These follow a request by its method and URL when lines moved since the run. **Run Again** does
too, and sends nothing when the file no longer has that request.

![Two runs of a request in VS Code's diff editor](../images/10-compare-runs.jpg)

::: tip
Pin a good run before a deploy, run again after it, and compare. You see exactly what
changed in the API, not just whether the asserts still pass.
:::
