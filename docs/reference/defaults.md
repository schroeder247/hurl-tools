# Defaults, and why

What Hurl Tools does when you set nothing, and the reason for each choice. Three rules decide
them:

1. **A `.hurl` file means the same here as in plain Hurl.** Options that Hurl has keep Hurl's
   default, so a file passes or fails the same with `hurl`, in the editor and in CI.
2. **Tests give the same result every time.** A run of a folder or a whole project uses nothing
   that an earlier run left.
3. **Nothing leaves your machine, or reaches another environment, unless you ask.**

Every key with its default is in [.hurl/settings.json](./settings-json.md). The settings page
(**Hurl: Open Project Settings**, or `:Hurl settings` in Neovim) shows the same, with the value
your project uses.

## Values from earlier runs

Each run saves the values it captures and the cookies it gets, in the editor, in a terminal and
in CI alike. What you run decides whether they are used:

| You run | Starts with saved values and cookies | Why |
|---|---|---|
| A request, or files you name | Yes | Log in once, then send any other request |
| A folder, a project or the workspace | No | The second run gives the same result as the first, and as CI |
| Failed tests again | Yes | The file that logs in may not be among them |

| Run a folder or project | From |
|---|---|
| `hurl-tools run`, `hurl-tools run tests/` | A terminal or CI |
| Run All Tests, or a folder or project in Test Explorer; **Hurl: Run Folder...**; **Hurl: Run All Requests in Workspace** | VS Code |
| `:Hurl run-all`, `:Hurl run-folder` | Neovim |

In a run of a folder or project, files still pass values and cookies on to the files after them.
Scripts see only this run's results in `steps`. Values in `.env` files, also those a script saved
with `vars.persist()`, are part of the project and always count. So does the sign-in of
[`auth`](../guide/auth.md), which gets a new token when the old one expires.

When a run lacks a value that an earlier run saved, it says so, and names the file that captures it.

To choose for one run:

```bash
hurl-tools run --saved-values tests/    # a folder, with the saved values
hurl-tools run --fresh orders.hurl      # a file, without them
```

To always start a folder or project with them:

```json
{ "run": { "savedValues": true } }
```

Each profile has saved values and cookies of its own, so a token from `dev` is never sent to
`prod`. See [Variables](../guide/variables.md#values-from-other-files-and-earlier-runs).

## Requests

| Setting | Default | Why | Change it when |
|---|---|---|---|
| `http.location` | `false` | As in Hurl. A test sees the redirect itself, so a login that starts sending people elsewhere doesn't pass unnoticed | You only care where the redirect ends. For one request, `location: true` in `[Options]` |
| `http.locationTrusted` | `false` | A redirect can't pass your password or token to another server | You own every server on the way |
| `http.insecure` | `false` | A wrong or expired certificate fails | A local server has its own certificate: in that profile only, or name the certificate in `http.cacert` |
| `http.connectTimeout`, `http.maxTime` | `300` seconds | As in Hurl | CI should fail sooner when a server is down: try `10` and `60` |
| `cookies.persist` | `true` | One login serves the requests you send after it | Requests must not know each other's session |

## Runs

| Setting | Default | Why | Change it when |
|---|---|---|---|
| `run.continueOnError` | `false` | As in Hurl. Later requests usually need what the failed one should have returned. Other files run either way | The requests of a file don't depend on each other |
| `run.retry` | `0` | An unstable API shows up instead of passing on the second try | Never for all requests, if you can: use `retry` in the `[Options]` of the one that polls |
| `run.parallel` | `false` | Files run in order, so a login in one reaches the next | Files don't depend on each other, and you want speed. They then share no cookies |
| `run.jobs` | CPU cores | How many files run at a time with `parallel` | The API limits how many requests it takes |
| `run.savedValues` | `false` | [See above](#values-from-earlier-runs) | A login can't be part of the run |
| `history` | Last 10 runs of each file, 50 MB | Enough to compare a failure with the last good run. Git ignores it | |

## Output

`output.color` and `output.pretty` are `true`, and apply to a terminal only. A response that goes to
a file or another program is what the server sent, without color codes or new line breaks, so
`hurl-tools run users.hurl > users.json` is safe.

## Scripts and agents

| Setting | Default | Why |
|---|---|---|
| `scripts.timeoutMs` | `30000` (30 seconds) | Enough to log in or poll a slow API with `hurl.run()`, and still stops a script that hangs |
| `scripts.maxRetries` | `2` | A handler that always asks for a retry stops |
| `scripts.maxDepth` | `16` | A file that runs itself stops |
| `mcp.hosts` | Your machine, and the hosts in the project's variables | An agent can't reach a server the project doesn't use |
| `mcp.mutating` | `"confirm"` | You approve each request that changes data |

## The editors

VS Code settings and their defaults are in the [VS Code reference](./extension.md), Neovim's
options in the [Neovim reference](../neovim/reference.md). Both open the response after a run and
show failures where they happened. The log panel comes to the front only when something fails.
Neither formats files on save unless you turn it on.
