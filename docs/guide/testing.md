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

The debugger steps through requests like code.

1. Click in the gutter to set a breakpoint. Any line of a request works. On the request line
   (`GET`, `POST`...) the green run arrow sits in the gutter, so press <kbd>F9</kbd> there or click
   next to the line below.
2. Press <kbd>F5</kbd>, or **Debug** above a request to run up to it.
3. Step with <kbd>F10</kbd>. Captures, cookies and variables set by hooks carry to the next
   request, exactly as in a normal run.
4. Inspect the **Variables** pane: captured values, the project's variables as the next
   request sees them (secrets show as dots), and the response with its body as a JSON tree.
5. In **Watch** and the **Debug Console**, type JSONPath such as `$.data.users[0]` for the
   current response (objects and lists expand), a variable (`host` or `{{host}}`),
   `status`, or text with variables such as `{{host}}/users/{{id}}` to see what would be sent.

A failed assert or hook pauses on its request with the reason, so you can look at the
response; the requests after it don't run, as in a normal run. With `"continueOnError": true`
under `run` in `.hurl/settings.json` the file goes on instead. **Pause** stops before the next
request, and **Restart** and **Stop** work at any time, also while paused inside a script.

Settings and the profile apply as they do in a run: HTTP options, secrets, sign-in, and the
cookies earlier runs saved. Cookies set while debugging are not saved for later runs.

When a request or one of its asserts fails, the debugger pauses there, so you can look at what came
back. The next step or continue ends the session. With `"run": { "continueOnError": true }` in
`.hurl/settings.json`, a failed assert doesn't pause it. Hook output and failed hook tests show in the **Debug Console**.

![Paused on a request with captures and the response in Variables](../images/16-debug-captures.jpg)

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
