# Example workspace: scripting against public APIs

A Hurl **workspace** with three **projects**, each talking to a free public API with no
sign-up. Every scripting feature runs here against a real service, and CI runs it daily
(`.github/workflows/examples.yml`).

```
public-apis/
├── .hurl/                     workspace: shared variables, files.patterns, hooks for every request
│   └── scripts/identify.js    sets User-Agent and X-Request-Id on every request (@before)
│   └── scripts/retry-busy.js  retries 429/502/503/504 and connection errors (@onError)
├── odata/                     TripPin OData v4 sample service: create, update, delete
├── gitlab/                    GitLab's public REST API: paging, query edits, skip without a token
└── registries/                npm, PyPI and JSR: one helper run per package, persisted values
```

## Run it

Open this folder in VS Code and use the Testing view, or from a terminal:

```bash
export HURL_SECRET_demo_key=anything   # odata's API-key auth (any value; TripPin ignores it)
hurl-tools run                          # every project, each with its own settings
hurl-tools run odata/crud.hurl          # one file
hurl-tools run -p readonly odata/crud.hurl     # stops before writing
hurl-tools run -p offline registries/versions.hurl
hurl-tools run -f junit -o results.xml  # one JUnit report for all projects
```

In VS Code, set the secret with **Hurl: Set Secret** instead of the environment variable.

## What each file shows

| File | Features |
|---|---|
| `odata/crud.hurl` | `@before` from settings at two levels (workspace `identify.js`, project `session.js`), `@after` with `test()`/`expect`, `@onError` that calls a helper with `hurl.run()` and retries with new variables (`precondition.js` fetches an ETag after a 428 or 412), `steps.create` read from a later request, `hurl.stop()` per profile, API-key auth from a secret, masked in every output |
| `gitlab/tags.hurl` | `request.query.set()` in `@before`, a cursor loop over `X-Next-Page` with `hurl.run()` and a helper's captures, `skip()` when `secrets.has()` is false |
| `registries/versions.hurl` | a data-driven loop over three registries with `hurl.run(file, { vars, key })`, `vars.set()`/`vars.persist()` (to `.hurl/.env.local`), `steps.npm` and `steps[1]`, `hurl.stop()` on the `offline` profile |

Files that start with `_` are helpers: hooks run them, project runs leave them out.

## The services

- [TripPin](https://www.odata.org/odata-services/) (`services.odata.org`): the OData
  reference service. Its read-write copy keeps your changes per session key in the URL;
  `session.js` makes a fresh key per run.
- [GitLab REST API](https://docs.gitlab.com/api/rest/): public projects need no token.
  Unauthenticated calls are rate-limited, which `retry-busy.js` handles.
- [npm](https://registry.npmjs.org), [PyPI JSON API](https://pypi.org/pypi/requests/json),
  [JSR](https://jsr.io): package metadata.

These are third-party services: a run can fail when one of them is down.
