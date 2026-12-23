# Scripts and hooks

Most requests need no code: captures, asserts and variables cover them. When you do need
logic, such as setting a header, computing a value, or checking something asserts can't
express, attach a JavaScript **hook** to the request.

Hooks run inside the `hurl-tools` binary on an embedded V8 engine, not in VS Code, so they
behave the same in the editor, the terminal and CI. Your `.hurl` files stay plain Hurl:
the official `hurl` CLI still runs them, just without the hooks.

## Your first hook

1. Right-click a request and choose **Hurl: Add Script Hook...** (or run it from the
   Command Palette). Pick **before** or **after** and a name.
2. The extension adds the comment above the request and creates the script in
   `.hurl/scripts/`:

```hurl
# @before bearer.js
GET {{host}}/me
HTTP 200
```

```js
// .hurl/scripts/bearer.js
request.headers.set("Authorization", `Bearer ${vars.get("token")}`);
```

::: tip In Neovim
`:Hurl hook before bearer` adds the comment to the request under the cursor and opens the script.
:::

That's a whole script. It runs top to bottom, with `request`, `response`, `vars` and the
rest already in scope. There's nothing to import or export.

## When a script runs

The comment above the request decides:

| Comment | Runs | Can use |
|---|---|---|
| `# @before x.js` | before the request is sent | `request` (editable), `skip()` |
| `# @after x.js` | after the response arrives | `request` (as sent), `response` |
| `# @onError x.js` | when the request fails | `event`, `retry()`, `skip()`, `abort()` |

A request can have several, and they run in order. Using `response` in a `@before` script
fails with a message that says why.

**Hooks for every request** go in `.hurl/settings.json`:

```json
{
  "scripts": {
    "before": ["auth.js"],
    "after": ["log.js"],
    "onError": ["retry-503.js"],
    "timeoutMs": 30000
  }
}
```

Scripts are found in the project's `.hurl/scripts/`, then in the
[levels above it](./workspaces.md), so a workspace can share one `auth.js` with every
project. These lists add up across levels: a project's own `"before"` runs after the
workspace's, it doesn't replace it. A project with `"inherit": false` gets only its own.

To see what a script changed, open the [Log tab](./responses.md#what-was-written-what-was-put-in) of
the response: each header, parameter, cookie or body it put in links to the line that did it.

## What a script can use

| Name | Read | Change |
|---|---|---|
| `request` | method, url, headers, query, cookies, body (`text()`, `json()`, `bytes()`) | in `@before`: `headers.set/add/delete`, `query.set/add/delete`, `body.set(obj or text)`, `method`, `url` |
| `response` | status, version, url, `headers.get/getAll`, cookies, `text()`, `json()`, `bytes()`, timings, redirects, certificate | read-only |
| `vars` | `get`, `has`, `all`, `source` | `set` (this run), `persist(name, value, { local })` (saved to `.hurl/.env` or `.env.local`) |
| `secrets` | `get`, `has`, `names` | `set`: to the keychain from VS Code, this run only elsewhere |
| `cookies` | the project's cookie jar: `get`, `find`, `all` | `set`, `delete`, `clear` |
| `project` | `project.variables.host`, `project.sources.host`, root, scope, profile | assigning `project.variables.x` is `vars.set` |
| `workspace` | `workspace.variables.x`: the workspace level's own values | |
| `steps` | the file's other requests, by position or `# @name`; another file's with `steps.from("login.hurl")` | |
| `hurl` | `newUuid()`, `newDate()`, `getEnv(name)`, `version`, `hash(algorithm, data)`, `hmac(algorithm, key, data)` | `run(file, options)`, `stop(reason)` |
| `run` | id, file, phase, os, arch, ci, startedAt, versions | |
| `profile` | the active profile's name | |
| `test`, `expect` | | record checks, see below |
| `console` | | `log`, `info`, `warn`, `error` go to the Hurl output |
| standard globals | `crypto` (`subtle.digest`, HMAC `importKey`/`sign`/`verify`, `getRandomValues`, `randomUUID`), `TextEncoder`, `TextDecoder`, `btoa`, `atob`, `URL`, `URLSearchParams`, `structuredClone`, `setTimeout`, `setInterval` | |

A script ends when its timers have run, so `await new Promise((r) => setTimeout(r, 500))` waits
half a second. That time counts toward `scripts.timeoutMs`. To send a request again after a
wait, use [`retry({ wait })`](./control-flow.md#handle-failures-onerror), which doesn't.

Secrets are masked as `***` in everything a script logs. What a script logged before it failed
is kept, so `console.log` finds a bug in it.

### Change the request

```js
// .hurl/scripts/sign.js  (@before)
request.headers.set("X-Request-Id", hurl.newUuid());
request.headers.set("Authorization", `Bearer ${secrets.get("API_KEY")}`);
request.query.set("region", project.variables.region ?? "eu");
request.body.set({ ...request.body.json(), sentAt: hurl.newDate() });
```

### Sign a request

Many APIs want a signature of the request in a header: an HMAC of the body, or of the
method, path and a timestamp, made with a shared secret. `hurl.hmac(algorithm, key, data,
encoding)` does it in one line, and `hurl.hash(algorithm, data, encoding)` gives a digest.
Text is used as UTF-8; the result is hex unless you ask for `"base64"`, `"base64url"` or
`"bytes"`. The algorithms are SHA-1, SHA-256, SHA-384 and SHA-512 (`"sha256"` and
`"SHA-256"` both work).

```js
// .hurl/scripts/sign.js  (@before)
const timestamp = Math.floor(Date.now() / 1000);
const { pathname, search } = new URL(request.url);
const payload = `${timestamp}.${request.method}.${pathname}${search}.${request.body.text()}`;
request.headers.set("X-Timestamp", String(timestamp));
request.headers.set("X-Signature", hurl.hmac("sha256", secrets.get("API_SECRET"), payload, "base64"));
request.headers.set("X-Content-SHA256", hurl.hash("sha256", request.body.text()));
```

`request.body.text()` is the body as it is sent: with variables filled in, and for a
` ```graphql ` body the JSON with `query` and `variables` that Hurl makes of it. A function
such as `{{newUuid}}` only gets its value when the request goes out, so set such a value in
the script when it has to be part of the signature.

Code written for browsers, Node or Deno works too: scripts have the standard Web Crypto
calls a signature needs, computed natively, not in JavaScript.

```js
const enc = new TextEncoder();
const key = await crypto.subtle.importKey(
  "raw", enc.encode(secrets.get("API_SECRET")), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
const signature = await crypto.subtle.sign("HMAC", key, enc.encode(payload));
```

Only digests and HMAC are there: other `crypto.subtle` calls, such as `encrypt` or RSA
signing, reject with `NotSupportedError`. For a signed JWT use the `jwt`
[auth method](./auth.md).

### Check the response

`test()` records a named check. It shows like an assert: in the response's Asserts tab,
under the request in Test Explorer, in the output, and in Problems on the script's line when
it fails.

```js
// .hurl/scripts/check-order.js  (@after)
const order = response.json();

test("total matches the items", () => {
  const sum = order.items.reduce((s, i) => s + i.price * i.qty, 0);
  expect(order.total).toBe(sum);
});

vars.set("order_id", order.id);   // {{order_id}} in later requests
```

`expect` has `toBe`, `toEqual`, `toContain`, `toMatch`, `toHaveLength`, `toHaveProperty`,
`toBeTruthy`, `toBeFalsy`, `toBeDefined`, `toBeUndefined`, `toBeNull`, `toBeGreaterThan`,
`toBeLessThan` (and the `OrEqual` forms), `toMatchObject` (a partial, deep match),
`toBeCloseTo` and `toBeNaN`, each with a `.not` form. `toHaveProperty` takes a dotted path
(`"data.items.0.id"`) and an optional value to compare.

### Read other requests

`steps` holds the file's other requests, by position from 1 (`steps[1]` is the first
request) or by `# @name`. Each has its latest request, response and captures: from this run
if it already ran, otherwise from the last run cached in `.hurl/cache/` (`step.fromCache`
says which). So sending one request on its own still sees what the earlier ones returned.

```hurl
# @name login
POST {{host}}/login
{ "user": "ada" }

# @before use-token.js
GET {{host}}/me
```

```js
// .hurl/scripts/use-token.js
vars.set("token", steps.login.response.json().token);
```

`steps.from(file)` gives the requests of another file in the same way: from this run if that file
ran earlier in it, otherwise from the cache. The path is relative to the running file or to the
project folder.

```js
const login = steps.from("auth/login.hurl").login;
request.headers.set("X-User", login.response.json().user.id);
```

A request that never ran is `undefined`, so a script can run what is missing. This logs in once
for all files of a `hurl-tools run`, and again when the token has expired:

```js
// .hurl/scripts/ensure-login.js  (@before)
if (!vars.get("token")) vars.set("token", hurl.run("_login.hurl").captures.token);
```

```js
// .hurl/scripts/renew-login.js  (@onError)
if (event.status === 401 && event.canRetry) {
  retry({ vars: { token: hurl.run("_login.hurl").captures.token } });
}
```

### Skip a request

```js
// .hurl/scripts/only-on-staging.js  (@before)
if (profile !== "staging") skip("only runs on staging");
```

A skipped request isn't sent. It shows as skipped in Test Explorer, and later requests
still run. `hurl.stop(reason)` ends the file instead.

## IntelliSense and debugging

Everything in scope is typed, so completion works with no setup. The extension generates
`.hurl/types/` and `.hurl/jsconfig.json` for VS Code's own JavaScript service (they are
gitignored). Types follow your project: `vars.get` and `secrets.get` complete your variable
and secret names, and after a run
`steps.login.response.json()` is typed from the real cached body, so `.token` completes and a
typo is flagged. `steps.from("` completes the files that ran.

![Completion on response in a hook script](../images/tour-04-hook-intellisense.jpg)

**Breakpoints work in scripts.** Set one in `.hurl/scripts/x.js`, then **Debug** a request
that uses it: VS Code's JavaScript debugger attaches to the hook as it runs, with the full
context in Variables. See [Debugging](./testing.md#debugging).

::: tip In Neovim
The same types serve any JavaScript language server, such as ts_ls or vtsls:
[Script hooks](../neovim/projects.md#script-hooks). Breakpoints need nvim-dap and
vscode-js-debug: [Debugging](../neovim/debugging.md#breakpoints-in-script-hooks).
:::

The **Scripts** view in the Hurl sidebar lists every script and the requests that use it.
From there you can create one, attach it to a request or delete it.

## What scripts can't do

Scripts run in a sandbox, on purpose:

- They can `import` other files in `.hurl/scripts/`, including JSON and text files such as
  [a list of test cases](./control-flow.md#data-driven-runs), but not npm packages. Hashing and
  HMAC are built in ([Sign a request](#sign-a-request)), so `crypto-js` isn't needed.
- Apart from those imports, they have no file system, network or process access. To call
  another endpoint, put it in a `.hurl` file and use [`hurl.run`](./control-flow.md).
- Each call has a time limit (`scripts.timeoutMs`, default 30 seconds), which includes the
  files it runs with `hurl.run`.
- In a folder VS Code doesn't trust (Restricted Mode), scripts don't run at all.

## Module scripts

A script can also be an ES module that exports one function per phase. Use it when one file
serves several phases. Any file with an `export` is a module script; one without is a plain
script.

```js
// .hurl/scripts/orders.js
/** @param {HurlBeforeContext} ctx */
export function before({ request, secrets }) {
  request.headers.set("Authorization", `Bearer ${secrets.get("API_KEY")}`);
}

/** @param {HurlErrorContext} ctx */
export function onError({ event }) {
  return event.status === 503 && event.canRetry ? "retry" : "continue";
}
```

The functions receive the same names as one context object. An `onError` function returns
its decision: `"retry"`, `{ action: "retry", vars }`, `"skip"`, `"continue"` or `"abort"`.
The `@param` line types the context; **Add Hurl types** adds it for you.

Next: [loops, retries and skips](./control-flow.md).
