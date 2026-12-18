**About 20 minutes.** You'll create, change and delete a record on a live API, then add
small JavaScript hooks for the three things plain Hurl can't express: fresh test data for
every run, recovering from an expected failure, and refusing to write on the wrong
environment.

The API is [TripPin](https://www.odata.org/odata-services/), the OData reference service.
Its read-write copy is free and needs no account. It keeps each session's changes apart,
which makes it a good place to practice writes.

**You need:** the first tutorial's basics ([Your first API tests](Your-first-API-tests)).
The finished project is in [`examples/public-apis/odata`](https://github.com/schroeder247/hurl-tools/tree/main/examples/public-apis/odata),
in a fuller form.

## 1. A project with one variable

Create a project in an empty folder (**Hurl: Create Hurl Project...**, any base URL), delete
`example.hurl`, and make `.hurl/settings.json` this:

```json
{
  "variables": {
    "inline": { "odata": "https://services.odata.org/V4" }
  }
}
```

## 2. Fresh data on every run: a `@before` hook

TripPin keys each session by a code in the URL, such as `.../(S(3f2a9c1b))/TripPinServiceRW`.
A new code per run means every run starts from the same clean data, and two people (or two CI
jobs) never see each other's changes. A short script builds that URL before the first request.

Create `.hurl/scripts/session.js`:

```js
// Runs before every request in the project (see "scripts" in settings.json).
// TripPin keeps each session's changes apart, keyed by a code in the URL:
// a fresh one per run means every run starts from the same clean data.
if (!vars.has("base")) {
  const key = hurl.newUuid().slice(0, 8);
  vars.set("base", `${project.variables.odata}/(S(${key}))/TripPinServiceRW`);
}
```

And attach it to every request in the project, in `.hurl/settings.json`:

```json
{
  "variables": {
    "inline": { "odata": "https://services.odata.org/V4" }
  },
  "scripts": { "before": ["session.js"] }
}
```

> **Tip:** the **Scripts** view in the Hurl sidebar creates scripts and attaches them for
> you. Everything in scope (`vars`, `hurl`, `request`, `response`...) completes as you type.

## 3. Create, rename, read

Create `crud.hurl`:

```hurl
# Create, rename and delete a person on TripPin.

# @name create
POST {{base}}/People
{
  "UserName": "adalove",
  "FirstName": "Ada",
  "LastName": "Lovelace",
  "Emails": ["ada@example.com"],
  "AddressInfo": [],
  "Gender": "Female"
}
HTTP 201
[Captures]
etag: header "ETag"

# @name rename
PATCH {{base}}/People('adalove')
If-Match: {{etag}}
{ "FirstName": "Augusta" }
HTTP 204

# @name read
GET {{base}}/People('adalove')
HTTP 200
[Asserts]
jsonpath "$.FirstName" == "Augusta"
```

Run the file. `{{base}}` comes from the hook, and the `ETag` captured from the create
request lets the rename through: TripPin refuses changes without one (`428 Precondition
Required`).

## 4. Check a response in JavaScript: `@after`

Asserts cover most checks. When one needs logic, use an `@after` script with `test()`.
Create `.hurl/scripts/created.js`:

```js
// @after the create request: check the body in JavaScript, keep a value for later.
const person = response.json();

test("echoes what we sent", () => {
  expect(person.FirstName).toBe("Ada");
  expect(person.Emails).toContain("ada@example.com");
});

vars.set("user", person.UserName);
```

Attach it with a comment above the create request, and use the new `{{user}}` variable
instead of the hard-coded name:

```hurl
# @name create
# @after created.js
POST {{base}}/People
...

# @name rename
PATCH {{base}}/People('{{user}}')
...
```

The test shows under the request in the Testing view and in the response's **Asserts** tab,
like any assert. Set a breakpoint in `created.js` and click **Debug** on the request to step
through it.

## 5. Recover from an expected failure: `@onError`

Now delete the person. The rename changed the record's ETag, so the one we captured is
stale, and TripPin will answer `412 Precondition Failed`. Rather than capture a fresh ETag
by hand before every write, let a handler deal with it.

A helper file that fetches the current ETag, `_etag.hurl` (the `_` prefix says it's not a
test on its own):

```hurl
# Helper: fetch a person's current ETag.
GET {{base}}/People('{{user}}')
HTTP 200
[Captures]
etag: header "ETag"
```

The handler, `.hurl/scripts/fresh-etag.js`:

```js
// @onError: 412 means the If-Match ETag is out of date. Fetch the current one and retry.
if (event.status === 412 && event.canRetry) {
  const etag = hurl.run("_etag.hurl", { vars: { user: vars.get("user") } }).captures.etag;
  retry({ vars: { etag } });
}
```

And the last two requests of `crud.hurl`:

```hurl
# The rename changed the ETag, so {{etag}} is stale here: TripPin answers 412,
# and fresh-etag.js fetches the current one and retries.
# @name delete
# @onError fresh-etag.js
DELETE {{base}}/People('{{user}}')
If-Match: {{etag}}
HTTP 204

# TripPin answers a read of a deleted entity with 204 No Content.
GET {{base}}/People('{{user}}')
HTTP 204
```

Run the file. The delete fails once, the handler runs, and the retry passes: the Testing view
marks it as passed after a retry. In a terminal, `hurl-tools run crud.hurl` prints the first
attempt's 412 as `retry:` (not `error:`), with the handler that retried it, then a note that
the request passed after 1 retry, and exits with 0.

To see every step in order, right-click the run in **Run history** and choose **Open Run
Trace**: the 412, the handler, the nested `_etag.hurl` run and the retry are all there.

## 6. Never write to the wrong place: profiles and `hurl.stop`

Add a `readonly` profile to `.hurl/settings.json`:

```json
"profiles": {
  "readonly": {}
}
```

And `.hurl/scripts/writes-allowed.js`:

```js
// @before: on the readonly profile, stop before the first write.
if (profile === "readonly") hurl.stop("readonly profile: no writes");
```

Attach it to the create request (`# @before writes-allowed.js` under `# @name create`).
Switch to `readonly` in the status bar and run: nothing is sent, and the run says why.
`skip("reason")` instead of `hurl.stop` skips just that one request and carries on.

## What you learned

| Need | Tool |
|---|---|
| Set things up for every request | `scripts.before` in settings, or `# @before x.js` on one request |
| Check a response with logic | `# @after x.js` with `test()` and `expect` |
| Pass a value on | `vars.set(name, value)`, then `{{name}}` |
| Recover from a failure | `# @onError x.js` with `retry()`, `skip()` or `abort()` |
| Run another file from a script | `hurl.run(file, { vars })` |
| Guard an environment | `profile`, `hurl.stop()`, `skip()` |

The `.hurl` files stay plain Hurl: the `# @...` lines are comments, so `hurl` itself can still
run them (without the hooks).

## Next

- [Recipes](Recipes): paging, polling, retries, test data, and more.
- [Run your tests in CI](Run-your-tests-in-CI).
- The full script API: [Scripts and hooks](https://schroeder247.github.io/hurl-tools/guide/scripts)
  and [Loops, retries and skips](https://schroeder247.github.io/hurl-tools/guide/control-flow).
