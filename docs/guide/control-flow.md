# Loops, retries and skips

Hurl runs a file's requests in order. When you need more, such as running a request once
per item, retrying a flaky call, or skipping one on some profiles, a script decides **what
runs next** and the `hurl-tools` binary does the running. There's no new syntax in `.hurl`
files and no `goto`: loops and conditions are ordinary JavaScript.

## Run another file: `hurl.run`

`hurl.run(file, { vars, key })` runs another `.hurl` file right away, with this run's
variables, secrets and cookies plus the `vars` you pass, and returns its result. The path is
relative to the calling file, else to the project. Only `.hurl` files inside the workspace
(the Git repository, else the topmost `.hurl/` level) can run, also through a symlink.

```hurl
# users.hurl
# @after fan-out.js
GET {{host}}/users
HTTP 200
```

```hurl
# _user.hurl: a helper, run once per user
GET {{host}}/users/{{id}}
HTTP 200
[Captures]
name: jsonpath "$.name"
```

```js
// .hurl/scripts/fan-out.js  (@after)
const names = response.json().data.map((u) =>
  hurl.run("_user.hurl", { vars: { id: u.id }, key: u.id }).captures.name
);

vars.set("names", names.join(","));
test("got every user", () => expect(names).toEqual(["Ada", "Linus"]));
```

The result has `passed` and `failed` (booleans), `exitCode`, `captures` (every capture of
the file), `steps` (an array, one item per request: status, captures, failures and
retries), `tests` and `ms`.

`key` names each run, such as a user id. It shows in Test Explorer, the trace and reports,
so `_user.hurl[2]` tells you which iteration failed.

::: tip Helper files
A file meant only for `hurl.run`, like `_user.hurl`, isn't a test on its own: it needs
inputs. Start its name with `_`, or put `# @library` before its first request, and project
runs and Test Explorer leave it out. A file that a hook runs with `vars` it reads is
detected as a helper too.
:::

### Data-driven runs

Any list works, including one from a captured response or a file a previous request
downloaded:

```js
// .hurl/scripts/each-region.js  (@before, on the first request)
for (const region of ["eu", "us", "ap"]) {
  const r = hurl.run("_health.hurl", { vars: { region }, key: region });
  if (r.failed) hurl.stop(`health check failed in ${region}`);
}
```

## Skip and stop

- `skip("reason")` in a `@before` script leaves the request unsent. It shows as skipped
  (not failed) in Test Explorer and reports. Later requests still run.
- `hurl.stop("reason")` runs no more requests of this file.

```js
// .hurl/scripts/not-in-prod.js  (@before)
if (profile === "prod") skip("destructive, not run against prod");
```

## Handle failures: `@onError`

`# @onError x.js` above a request runs the script when the request fails: an assert fails,
there's no response, or a hook throws. The script reads `event` and decides:

| Call | Result |
|---|---|
| `retry()` or `retry({ vars })` | Runs the request again, optionally with changed variables |
| `skip(reason)` | Marks it skipped and goes on |
| `abort(reason)` | Stops the file |
| nothing | The failure stands: the file stops there, as Hurl does (with `"run": {"continueOnError": true}` its other requests still run) |

```hurl
# @onError retry-503.js
GET {{host}}/flaky
HTTP 200
```

```js
// .hurl/scripts/retry-503.js
if (event.status === 503 && event.canRetry) retry();
```

A handler that logs in again and retries with a fresh token:

```js
// .hurl/scripts/relogin.js  (@onError)
if (event.status === 401 && event.canRetry) {
  retry({ vars: { token: hurl.run("_login.hurl").captures.token } });
}
```

`event` has `kind` (`assertFailed`, `httpError` or `hookError`), `status`, `message`,
`failures` (line and message), `attempt`, `retries`, `retriesLeft` and `canRetry`, plus
`request` and `response` when there was one.

For every request, set handlers in `.hurl/settings.json`: `"scripts": { "onError": ["retry-503.js"] }`.

### Limits

| Setting | Default | Stops |
|---|---|---|
| `scripts.maxRetries` | 2 | A request being retried forever |
| `scripts.maxDepth` | 16 | `hurl.run` calls nesting forever, such as a file that runs itself |
| `scripts.timeoutMs` | 5000 | A hook call that hangs |

![Test Explorer with a skipped request and a request that passed on retry](../images/08-test-explorer-control.jpg)

## The run trace

Every run records one ordered trace: each request, hook, `hurl.run` call, retry, skip,
variable and cookie change, with a timestamp, its `.hurl` line and its script line. Nested
requests carry their run-time path, such as `users.hurl#1 > _user.hurl[2] > _user.hurl#1`.

- In VS Code: right-click a run in **Run history** and choose **Open Run Trace**.
- In Neovim: `:Hurl trace` opens the last run's.
- From the CLI: `hurl-tools run --trace trace.json users.hurl` writes it as JSON.
- For more detail while it runs: set `hurl.logLevel` to `debug` (every step, hook,
  variable and cookie write) or `trace` (everything), or pass `--log-level debug`.

Secrets are masked in traces and logs.
