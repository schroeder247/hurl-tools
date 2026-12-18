# Response viewer

**Send** (Ctrl+Enter / Cmd+Enter) opens the response beside your file. One panel is
reused for each new response, like VS Code's preview editors. **Pin** keeps a response
open in its own tab.

## Summary bar

The top of the panel shows:

- the **method** and **URL** (the origin is dimmed, so the path stands out),
- the **status** with its reason phrase (`201 Created`): green for 2xx, blue for 3xx, red
  for 4xx and 5xx, grey when a hook skipped the request,
- **time**, **body size**, **HTTP version** and, after `@onError` retries, how many there were,
- a link to the request's line in the `.hurl` file,
- actions: **Open in Editor** (a read-only editor in the body's language, with search,
  folding and Save As), **Save Body**, **Copy as cURL** and **Pin**.

When an assert fails, a red banner shows the first failure with Hurl's actual and
expected values, and the panel opens on the **Asserts** tab.

## Tabs

| Tab | Shows |
|---|---|
| Body | The body, in the view that fits its type (below) |
| Headers | Response and request headers, each with a copy button |
| Query | The query parameters sent, when there were any |
| Cookies | Cookies the response set, with Domain, Path, Expires, Secure and HttpOnly |
| Timings | A waterfall of DNS, TCP, TLS, waiting (TTFB) and download times |
| Asserts | Every assert as written in the file, failures first, each linked to its line |
| Captures | The variables the request captured, with copy buttons |
| cURL | The equivalent `curl` command |

Tab labels carry counts, and the Asserts count turns red when one failed.

## Bodies

| Content | Views |
|---|---|
| JSON | **Tree** (collapsible, with a filter box) and **Raw** (pretty-printed) |
| XML | **Tree**, with each node's XPath (Hurl's `_:` default namespace), and **Raw** |
| HTML | **Tree**, **Raw** and a sandboxed **Preview** |
| Images | The image on a checkerboard |
| Other binary | A hex dump of the first 4 KB, and **Save Body** |
| Very large bodies | The first part as text; Open in Editor or Save Body has the rest |

Right-click a value in a JSON or XML tree for **Add Assert for This Value**,
**Capture as Variable**, **Copy JSONPath** (or XPath) and **Copy Value**. The assert and
capture are written into the request in the `.hurl` file.

## Comparing runs

Each run is kept in `.hurl/history/` (last 10 per file by default). Pick any two runs of
a request in the Responses view to open them in VS Code's diff editor.
