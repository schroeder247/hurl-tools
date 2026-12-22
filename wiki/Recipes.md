Short answers to "how do I...". Each recipe here was run against a live API or a local echo
server, with the `hurl-tools` built from `main`. For the full API behind them, see
[Scripts and hooks](https://schroeder247.github.io/hurl-tools/guide/scripts) and
[Loops, retries and skips](https://schroeder247.github.io/hurl-tools/guide/control-flow) in
the guide.

**Requests**
- [Bring in a request from cURL or the browser](#bring-in-a-request-from-curl-or-the-browser)
- [Upload a file](#upload-a-file)
- [Generate unique test data](#generate-unique-test-data)
- [Sign a request with HMAC](#sign-a-request-with-hmac)

**Flows**
- [Log in once and send the token everywhere](#log-in-once-and-send-the-token-everywhere)
- [Page through a list](#page-through-a-list)
- [Run the same request for a list of inputs](#run-the-same-request-for-a-list-of-inputs)
- [Wait until something is ready](#wait-until-something-is-ready)
- [Retry rate limits and flaky services](#retry-rate-limits-and-flaky-services)

**Environments**
- [Never run a request against production](#never-run-a-request-against-production)
- [Keep a value between runs](#keep-a-value-between-runs)
- [See what changed between two runs or two environments](#see-what-changed-between-two-runs-or-two-environments)
- [Test your own app in CI](Run-your-tests-in-CI#testing-your-own-app): start it, wait for its port, run, keep its log

---

## Bring in a request from cURL or the browser

In the browser's dev tools, right-click a request and choose **Copy as cURL**. In a `.hurl`
file, run **Hurl: Paste cURL as Hurl**: the request is written at the cursor, with its
method, headers and body.

In a terminal, `hurl-tools import curl` reads commands from a file or from stdin:

```bash
echo "curl -X POST https://api.example.com/users -H 'Content-Type: application/json' -d '{\"name\":\"Ada\"}'" \
  | hurl-tools import curl
```

````hurl
POST https://api.example.com/users
Content-Type: application/json
```
{"name":"Ada"}
```
````

Most tools, Postman and Insomnia included, can copy a request as cURL, so this works for
them too. Replace the host with `{{host}}` afterwards.

## Upload a file

Plain Hurl does it with `[Multipart]`. Paths are relative to the `.hurl` file:

```hurl
POST {{host}}/upload
[Multipart]
title: Quarterly numbers
file: file,data.json; application/json
HTTP 200
```

For a raw body from a file, put `file,data.json;` on the line after the headers instead.
More in Hurl's [request body](https://hurl.dev/docs/request.html#body) docs.

## Generate unique test data

Hurl has built-in `newUuid` and `newDate` variables, a new value at each use:

```hurl
POST {{host}}/users
{ "id": "{{newUuid}}", "email": "test-{{newUuid}}@example.com", "createdAt": "{{newDate}}" }
HTTP 201
```

For anything else, set a variable in a `@before` script. It's ordinary JavaScript:

```js
// .hurl/scripts/test-user.js  (@before)
const n = Math.floor(Math.random() * 1e6);
vars.set("username", `test-user-${n}`);
```

## Sign a request with HMAC

Many APIs want a signature header: an HMAC of the method, path, a timestamp and the body,
made with a shared secret. A `@before` hook computes it with `hurl.hmac`:

```js
// .hurl/scripts/sign.js  (@before): sign the method, path, timestamp and body.
const timestamp = String(Math.floor(Date.now() / 1000));
const path = request.url.replace(/^https?:\/\/[^/]+/, "").split("?")[0];
const payload = [request.method, path, timestamp, request.body.text()].join("\n");

request.headers.set("X-Timestamp", timestamp);
request.headers.set("X-Signature", hurl.hmac("sha256", secrets.get("api_secret"), payload, "hex"));
```

```hurl
# @before sign.js
POST {{host}}/orders
{ "item": "book", "qty": 1 }
HTTP 200
```

Keep `api_secret` in the keychain (**Hurl: Set Secret**, and list it under
`variables.requiredSecrets`), or in `HURL_SECRET_api_secret` in CI. Change the payload's
parts and order to match your API's spec, and use `"base64"` if it wants base64. To sign
every request in a project, list `sign.js` under `scripts.before` in settings instead.

`hurl.hash("sha256", data)` gives a plain digest, and `crypto.subtle` works too, so
signing code written for browsers or Node carries over. See
[Sign a request](https://schroeder247.github.io/hurl-tools/guide/scripts#sign-a-request).

## Log in once and send the token everywhere

First check whether [built-in auth](https://schroeder247.github.io/hurl-tools/guide/auth)
covers your API (bearer, API keys, OAuth 2, JWT, AWS SigV4 and more): then it's settings
only, with no script. For a custom login endpoint, put the login in a helper file and a
project-wide hook:

```hurl
# _login.hurl
POST {{host}}/login
{ "user": "ada", "password": "{{password}}" }
HTTP 200
[Captures]
token: jsonpath "$.token"
```

```js
// .hurl/scripts/login.js: runs before every request (see settings below)
if (!request.url.endsWith("/login")) {
  if (!vars.has("token")) vars.set("token", hurl.run("_login.hurl").captures.token);
  request.headers.set("Authorization", `Bearer ${vars.get("token")}`);
}
```

```json
"scripts": { "before": ["login.js"] },
"variables": { "requiredSecrets": ["password"] }
```

It logs in once for each file that runs, and every request gets the header. When tokens
expire mid-run, add an `@onError` handler that logs in again on a 401; see
[Handle failures](https://schroeder247.github.io/hurl-tools/guide/control-flow#handle-failures-onerror).

## Page through a list

Run the first page as a normal request, then follow the "next" link in an `@after` script,
running a helper file once per page. This one follows GitLab's `X-Next-Page` header:

```hurl
# tags.hurl
# @after all-pages.js
GET {{gitlab}}/projects/gitlab-org%2Fgitlab-runner/repository/tags
[Query]
per_page: 20
HTTP 200
```

```hurl
# _tags-page.hurl: one page
GET {{gitlab}}/projects/gitlab-org%2Fgitlab-runner/repository/tags
[Query]
per_page: 20
page: {{page}}
HTTP 200
[Captures]
names: jsonpath "$[*].name"
next_page: header "X-Next-Page"
```

```js
// .hurl/scripts/all-pages.js  (@after): follow X-Next-Page, up to 3 more pages.
const names = response.json().map((t) => t.name);
let next = response.headers.get("X-Next-Page");
for (let i = 0; next && i < 3; i++) {
  const page = hurl.run("_tags-page.hurl", { vars: { page: next }, key: `page ${next}` });
  names.push(...page.captures.names);
  next = page.captures.next_page;
}
test("read 4 pages of tags", () => expect(names).toHaveLength(80));
```

Each page shows as its own run (`_tags-page.hurl[page 2]`) in Test Explorer and the trace.
For a cursor in the body, capture it with `jsonpath` instead of `header`. Keep a page limit:
`scripts.maxDepth` stops runaway nesting, but not a long loop.

## Run the same request for a list of inputs

`hurl.run` with `vars` and a `key` per item. This checks the latest version of three npm
packages:

```hurl
# _npm.hurl
GET https://registry.npmjs.org/{{package}}/latest
HTTP 200
[Captures]
version: jsonpath "$.version"
```

```js
// .hurl/scripts/each-package.js  (@before, on any request in versions.hurl)
const versions = {};
for (const pkg of ["vitepress", "typescript", "esbuild"]) {
  versions[pkg] = hurl.run("_npm.hurl", { vars: { package: pkg }, key: pkg }).captures.version;
}
console.log(versions);
test("every package has a version", () => expect(Object.values(versions)).not.toContain(undefined));
```

The list can come from anywhere a script can read: a previous response
(`steps.list.response.json()`), a variable, or a JSON or CSV file in `.hurl/scripts/` that it
imports: see [Data-driven runs](https://schroeder247.github.io/hurl-tools/guide/control-flow#data-driven-runs).

## Wait until something is ready

For "poll until the job is done", plain Hurl is enough: asserts plus `retry`. The request is
sent again until every assert passes or the retries run out:

```hurl
GET {{host}}/jobs/{{job_id}}
[Options]
retry: 10
retry-interval: 2s
HTTP 200
[Asserts]
jsonpath "$.state" == "done"
```

## Retry rate limits and flaky services

For a single request, `[Options] retry` as above. For a whole project (or workspace), one
`@onError` handler in settings retries only the failures worth retrying:

```js
// .hurl/scripts/retry-busy.js
const busy = [429, 502, 503, 504];
if (event.canRetry && (event.kind === "httpError" || busy.includes(event.status))) {
  console.warn(`${event.status ?? event.message}, retrying (${event.retriesLeft} left)`);
  retry();
}
```

```json
"scripts": { "onError": ["retry-busy.js"], "maxRetries": 3 }
```

Assert failures with other statuses still fail, as they should. This is the handler the
[public API examples](https://github.com/schroeder247/hurl-tools/tree/main/examples/public-apis)
use against GitLab's rate limits.

## Never run a request against production

```js
// .hurl/scripts/not-in-prod.js  (@before)
if (profile === "prod") skip("writes data: not run against prod");
```

```hurl
# @before not-in-prod.js
DELETE {{host}}/users/{{user_id}}
HTTP 204
```

The request shows as skipped, not failed, and the rest of the file runs. `hurl.stop(reason)`
stops the whole file instead. To guard every write in a project, put the check in a
settings-level `before` hook and test `request.method !== "GET"`.

## Keep a value between runs

`vars.persist` writes a variable to the project's `.env` (shared) or `.env.local` (yours,
not committed):

```js
// .hurl/scripts/remember.js  (@after)
vars.persist("last_user_id", response.json().id, { local: true });
```

The next run, and every other file in the project, can use `{{last_user_id}}`. For values
that only need to last until the next request, captures and `vars.set` are enough, and
**Send** on a single request reuses captures from the last run automatically.

## See what changed between two runs or two environments

Every run is kept in **Run history** (the Hurl sidebar). To compare:

- one response with the previous one: **Compare with Previous Response** on the response;
- two whole runs, such as before and after a deploy, or `staging` and `prod`: run the file
  once per profile, then **Compare Runs...** on a run in Run history.

**Pin Run** keeps a known-good run as a baseline. See
[Compare runs](https://schroeder247.github.io/hurl-tools/guide/responses#compare-runs).

---

Have a recipe to share? Open a pull request adding it to
[`wiki/Recipes.md`](https://github.com/schroeder247/hurl-tools/blob/main/wiki/Recipes.md).
