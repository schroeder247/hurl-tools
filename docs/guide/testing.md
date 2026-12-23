# Test Explorer and debugging

Every request with an `HTTP` status line and asserts is already a test. The extension puts
them in VS Code's own testing surfaces, so running, filtering and re-running failures works
the way it does for any other language. Neovim shows failures as diagnostics and in the quickfix
list: see [Running, moving and editing](../neovim/running.md#results) and
[Debugging in Neovim](../neovim/debugging.md).

## Test Explorer

Open the **Testing** view (the flask icon). Under **Hurl**, every project, folder, file and
request is a test:

- Run or debug a workspace, project, folder, file or a single request. Running a single
  request runs the requests above it first, so its captures are fresh.
- Failures show inline at the failing assert's line, with expected and actual values.
- Skipped requests have their own icon; `hurl.run` iterations appear by their key.
- **Rerun Failed Tests**, filtering and the test history work as they do for any other test
  framework.

![Test Explorer with projects, files and requests](../images/07-test-explorer-tree.jpg)

Right-click a request in Test Explorer for **Show Response** and **Copy as cURL**.

**Test Results** shows the full log of each run, the same as the Hurl output channel:

![Test Results with each request, its response and the failed assert](../images/09-test-results-output.jpg)

### Run a folder or everything

- Right-click a folder in the Explorer: **Hurl: Run Folder...**.
- **Hurl: Run All Requests in Workspace** runs every project, each with its own settings
  and active profile.

A run of a folder, a project or everything starts without the captured values and cookies of
earlier runs, as `hurl-tools run` does in CI, and passes values from file to file in the order of
the file names. A file or request on its own, and **Rerun Failed Tests**, start with them. See
[Defaults, and why](../reference/defaults.md#values-from-earlier-runs).

![Running every file in the workspace](../images/20-workspace-run.jpg)

### Which files are tests

By default every `*.hurl` file inside a Hurl project is a test, except helper files (named
`_*.hurl`, marked `# @library`, or run by a hook with inputs: see
[Helper files](./control-flow.md#run-another-file-hurl-run)). To change that:

| Setting | Default | Use |
|---|---|---|
| `hurl.testing.include` | `["**/*.hurl"]` | Globs of files that are requests and tests |
| `hurl.testing.exclude` | `[]` | Globs to leave out, such as `**/fixtures/**` |
| `hurl.testing.onlyInProjects` | `auto` | Whether `.hurl` files outside a project count |

`files.exclude` and `search.exclude` also apply.

## Problems

Failed asserts also land in the **Problems** panel, on their line, labelled `hurl`. They
clear as soon as the request passes again, so Problems is a live to-do list of what's
broken.

![Failed asserts in the Problems panel](../images/04-problems.jpg)

## Debugging

The debugger steps through requests like code, and [into a request](#inside-a-request) to
follow the data down the pipe: variables, hooks, the final request, the wire, the response,
and each capture and assert.

1. Click in the gutter to set a breakpoint. Any line of a request works: one on the `HTTP`
   line, a capture or an assert pauses there, once the response is in, and the others pause
   before the request. On the request line
   (`GET`, `POST`...) the green run arrow sits in the gutter, so press <kbd>F9</kbd> there or click
   next to the line below.
2. Press <kbd>F5</kbd>, or **Debug** above a request to run up to it.
3. Step to the next request with <kbd>F10</kbd>, or into this one with <kbd>F11</kbd>. Captures, cookies and variables set by hooks carry to the next
   request, exactly as in a normal run.
4. Inspect the **Variables** pane: captured values, the project's variables as the next
   request sees them (secrets show as dots), and the response with its body as a JSON tree.
5. In **Watch** and the **Debug Console**, type JSONPath such as `$.data.users[0]` for the
   current response (objects and lists expand), a variable (`host` or `{{host}}`),
   `status`, text with variables such as `{{host}}/users/{{id}}` to see what would be sent,
   or a Hurl query with filters, such as `jsonpath "$.items" count`. The Debug Console does
   [more than that](#hurl-in-the-debug-console).

A failed assert or hook pauses on its request with the reason, so you can look at the
response; the requests after it don't run, as in a normal run. With `"continueOnError": true`
under `run` in `.hurl/settings.json` the file goes on instead. **Pause** stops before the next
request, and **Restart** and **Stop** work at any time, also while paused inside a script.

Settings and the profile apply as they do in a run: HTTP options, secrets, sign-in, and the
cookies earlier runs saved. Cookies set while debugging are not saved for later runs.

**Cookie Jar** in the Variables pane lists the cookies the next request can send, with what set each
one. Double-click a value to change it for this session, or type `js cookies.delete("sid")` in the
Debug Console.

When a request or one of its asserts fails, the debugger pauses there, so you can look at what came
back. The next step or continue ends the session. With `"run": { "continueOnError": true }` in
`.hurl/settings.json`, a failed assert doesn't pause it. Hook output and failed hook tests show in the **Debug Console**.

![Paused on a request with captures and the response in Variables](../images/16-debug-captures.jpg)

### Inside a request

<kbd>F11</kbd> (Step Into) goes through a request piece by piece. It pauses:

1. **Before each hook** of the request (`before`, `after`, `onError`). The Debug Console then
   says what the hook set.
2. **Ready to send**, with every variable filled in. **Request** in the Variables pane shows
   the method, URL, headers, query, form, cookies and body. Double-click one to change what is
   sent this time. The file stays as it is, and a new value can use `{{variables}}`.
3. **On the response**, before anything is checked. **Wire** shows each call that was made,
   redirects included: the time for the DNS lookup, connecting, the TLS handshake and waiting,
   the server's address and its certificate.
4. **On each capture and assert.** **Evaluation** shows the query, what every filter made of
   it, and the result.

<kbd>F11</kbd> on a capture or assert goes on into it, one filter at a time, with the filter
marked in the editor. <kbd>Shift+F11</kbd> (Step Out) leaves the filters, and then the
request. <kbd>F10</kbd> goes from one pause to the next without the filters.

![An assert, filter by filter, with the value of each step](../images/debug-filters.jpg)

**Used by This Request** lists the variables the request uses and where each value came from,
such as `captured by request 1, line 5`, `set by sign.js` or `.hurl/.env`. Double-click a value
under **Captured Variables** or **Project Variables** to change it for the requests that follow.

### Conditional breakpoints

Right-click a breakpoint, choose **Edit Breakpoint...** and type what has to hold:

- an assert: `jsonpath "$.status" == "failed"`, `status >= 400`, or short for the first,
  `$.status == "failed"`
- a comparison of variables: `user_id == 7`, `env != "prod"`

On the lines of the response it is checked when the response is in; on the others, before the
request, with the response before it. A condition that can't be evaluated pauses and says why.

### Hurl in the Debug Console

While paused, the Debug Console takes Hurl, with the variables, cookies, sign-in and settings
of the run:

| Type | To |
| --- | --- |
| `GET {{host}}/users/1` | send a request. <kbd>Shift+Enter</kbd> adds lines: headers, a body, `[Captures]` |
| `$.items[0].name` | read the last response |
| `jsonpath "$.items" count` or `$.items count` | try a query with filters |
| `$.items count == 3` | try an assert |
| `status == 200`, `token != abc` | compare a value or a variable |
| `token = abc` | set a variable for the requests that follow |
| `js response.json().items.length` | run JavaScript, with what a [hook](./scripts.md) has in scope |
| `save` | add the assert or request that just worked to the file |
| `save token` | add the query that just worked as a capture named `token` |
| `help` | list all this |

![A request and an assert tried in the Debug Console, then saved to the file](../images/debug-console.jpg)

Requests sent here don't disturb the one that is paused. What they capture and the cookies they
set are there for the rest of the run. `save` puts asserts and captures into the request whose
response you tried them on, and doesn't change a file that was edited since debugging started.
A saved request isn't sent again in this session. **Watch** and hovers only read: they never
send anything.

A response shows as the server sent it. If it repeats a secret, so does the Debug Console.

### Breakpoints in scripts

Set a breakpoint in a `.hurl/scripts/` file and debug a request that uses it. VS Code's
JavaScript debugger attaches to each hook as it runs, so you can step through the script
and inspect `request`, `response` and `vars`. Turn it off with `"debugScripts": false` in
the launch configuration.

### launch.json

**Debug** and <kbd>F5</kbd> work without any configuration. To keep one, add:

```json
{
  "type": "hurl",
  "request": "launch",
  "name": "Debug Hurl file",
  "program": "${file}",
  "profile": "dev",
  "stopOnEntry": false
}
```

Other options: `variables` (extra variables), `envFile`, `insecure`, `stopAtLine` and
`debugScripts`.

## Notebooks

A notebook is a friendly way to walk someone through an API. **Hurl: Open File as
Notebook** shows each request as a cell, with its status, captures and response under it.
Run cells one at a time or all at once. Saving writes plain Hurl, so the same file still
runs in Test Explorer and CI.

![A .hurl file opened as a notebook](../images/17-notebook.jpg)
