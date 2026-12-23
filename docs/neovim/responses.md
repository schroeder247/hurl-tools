# Responses, filters and history in Neovim

The response opens after a run. `<LocalLeader>o` shows and hides it, and after a run of several
requests it shows the first failure, or else the last request. The bar at the top has the method, the
request's `# @name` (or its path), the status, the outcome, the time and the size. The outcome is
`✓`, `✗ 1 failed`, or `● unchecked` for an error status that no `HTTP` line checks. The
profile comes last, when the project runs with one.

The full URL and the views are on the lines below the bar. Once you scroll past them, the bar names
the current view. In a window under 60 columns the view names are short, such as `Hdrs` and `Asrt`.

## Views

| Key | View | Shows |
|---|---|---|
| `1` | Body | Formatted JSON, XML, HTML or text |
| `2` | Headers | Status, headers, cookies set, the TLS certificate |
| `3` | Request | What was sent, each redirect, and the cURL command |
| `4` | Asserts | Every assert and script test, with the actual value |
| `5` | Captures | The captured values |
| `6` | Timings | DNS, connect, TLS, first byte and total |
| `7` | Log | Every step of the run: [what was written, what was put in](#what-was-written-what-was-put-in) |

`<Tab>` and `<S-Tab>` go through them. `]r` and `[r` show the next and previous request's result,
and `<CR>` goes to the request in its file. In the Asserts view `<CR>` goes to the assert, or to the
script line that failed.

When the status is wrong, the Asserts view shows the start of the body too, since that is where an API
says why. A request that wasn't sent says the reason in every view, and which earlier request captures
a variable that is missing.

## What was written, what was put in

The other views show one request. The Log view, on `7` or with `:Hurl steps`, shows the whole run:
every request in the order it ran, also those a script ran with `hurl.run()`, tries that were sent
again, and requests a hook skipped.

![The Log view: what a hook changed, with the script line of each change](../images/nvim-run-steps.jpg)

What scripts write with `console.log()` is here too, under the request they ran for.

`+` was added, `~` changed and `-` removed, compared with the request in your file. After the `←` is
what did it: a script and its line, `auth`, a file with variables, or the request whose response set
a cookie. Secrets show as `***`.

| Key | Does |
|---|---|
| `<CR>` | On a step, opens or closes it. On a change, goes to what made it |
| `o` | Shows the step's response |
| `d` | Compares the request as written with the one sent, in diff mode |
| `zR`, `zM` | Open and close every step |
| `yv` | Copies the value |

Runs from the history have their log too.

## Write tests from what came back

With the cursor on a value:

| Key | Does |
|---|---|
| `A` | Lists the asserts that fit it, and adds the one you pick |
| `C` | Captures it as a variable |
| `yp` | Copies its JSONPath |
| `yv` | Copies the value |

![The asserts that fit a value, in a menu at the cursor](../images/nvim-assert.jpg)

`A` puts the likeliest assert first: `==` on a value, `exists` on a key or an object, `count ==` on
an array. After it come `not exists`, `contains`, `matches`, type checks, bounds for numbers and
more. So `A<CR>` adds the likeliest one, and `1` to `9` pick another. A picker plugin shows its own list instead.

`A` and `C` work on JSON values, on the elements and attributes of an XML body, and on the status, headers and
cookies in the Headers view. `yp` and `yv` are for JSON bodies.

## Filter a large body

Press `f` and type a JSONPath (the prompt starts one with `$.`), with the same syntax as Hurl's `jsonpath` query:

| JSONPath | Finds |
|---|---|
| `$.items[0].name` | One value |
| `$.items[-1]`, `$.items[0:2]` | The last one, the first two |
| `$.items[*].id`, `$..id` | Every `id` of the list, or at any depth |
| `$.items[?(@.price > 10)]` | The ones that match: `==`, `!=`, `<`, `<=`, `>`, `>=`, `&&`, `=~ /regex/` |

![The body filtered with a JSONPath](../images/nvim-filter.jpg)

With [jq](https://jqlang.org) installed, a jq program such as `.items | length` works too. The
filter stays while you send the same request again, which is handy while you wait for something to
change. `F` shows everything again.

## Keep a body

`S` saves it to a file, which is the way to keep images and other downloads. `E` opens it as an
ordinary buffer, to search or edit.

## Compare with an earlier run

Every run of a file is kept in `.hurl/history/`, the last ten by default. Press `D` in the
response window, or run `:Hurl compare`, and pick a run. The two responses open side by side in
Neovim's diff mode, so `]c` goes to the next change. Headers that change on every call, such as
`Date`, are left out.

![Two runs of a request in diff mode](../images/nvim-compare.jpg)

- `<LocalLeader>h` opens an earlier run of the file.
- `:Hurl trace` opens everything the last run did, in order: requests, scripts, retries and
  every variable that changed.
- `:Hurl clear-history` deletes the file's history, and `:Hurl clear-history all` the project's.

How many runs are kept is a [project setting](../reference/settings-json).

## The run log

`<LocalLeader>L`, or `:Hurl log`, shows and hides a log at the bottom of the screen. It has every run
of the session as it happens: Hurl's own output, what scripts printed with `console.log`, and each
request's result with its failed asserts.

![The run log under a file and its response](../images/nvim-log.jpg)

It follows new output while the cursor is on its last line. `<CR>` on a result, a failed assert or
an error's `--> file:line` opens it. `]]` and `[[` go to the next and previous run, `C` clears the
log, and `q` closes it.

## Where the window goes

It opens on the right when Neovim is at least 140 columns wide, else below. Set
`response.position` to `right`, `below`, `tab` or `float`, or `response.open_on_run` to `false` to
open it only when you ask: see [Make it yours](./customize).
