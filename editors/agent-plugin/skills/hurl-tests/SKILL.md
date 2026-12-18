---
name: hurl-tests
description: Write, fix or run Hurl HTTP tests (.hurl files) in a project that uses Hurl Tools (.hurl/ folder). Use it when asked to add API tests, call an endpoint, check a response, or debug a failing .hurl request.
---

# Writing Hurl tests with Hurl Tools

A `.hurl` file is plain text: requests, each followed by the response it expects. Hurl
Tools adds a project folder, `.hurl/`, with settings, profiles, `.env` files, secrets,
scripts and schemas. The `hurl` MCP server (`hurl-tools mcp`) reads all of it for you.

## Work in this order

1. **Learn the project:** call `hurl_project`. It lists profiles, variable names (use
   `{{host}}` and friends, never hard-coded URLs), secret names, auth and what agents
   may do (hosts, whether requests that change data need approval).
2. **Find what exists:** call `hurl_list_requests` before writing. Add to an existing
   file when the endpoint belongs there; reuse its `# @name` and capture style.
3. **Write the request** with your file tools, then call `hurl_check` with the `file`
   (or with `text` for a draft). Fix every problem before running.
4. **Run it** with `hurl_run` (`name` or `line` for one request; add `through: true`
   when it needs captures from requests above it). Use `dryRun: true` first when the
   file has requests that change data, and tell the person what will be sent.
5. **Read the result:** `ok`, then each entry's `success`, `error`, `failedAsserts`
   and `response.json`. `blockedByGate` means the host isn't allowed for agents: tell
   the person and point to `"mcp": {"hosts": [...]}` in `.hurl/settings.json`. Don't
   edit that setting yourself unless asked.
6. **Earlier results** are in `hurl_last_result`, without sending anything again, and
   `hurl_history` compares runs ("what changed since it last passed?").
7. **Writing against an API description:** `hurl_schema` gives the operation, parameters
   and JSON schemas behind a request, so bodies and asserts match the API. Synced
   requests live in `.hurl/generated/`; `hurl_sync` shows what a re-sync would change.
8. **Unsure of Hurl syntax?** `hurl_reference` with a keyword (`jsonpath`, `isIsoDate`,
   `toDate`, `retry`, `[Captures]`) gives its syntax and an example for the Hurl version
   in use. Check there before inventing a filter or option.
9. **Where does a value come from?** `hurl_graph` with the file shows which request or
   hook produces each variable and where outside inputs are defined; without a file,
   `variable` lists every producer and reader across the project.

## Auth

If the project has `auth` in `.hurl/settings.json`, runs add credentials on their own.
`hurl_auth` shows whether a token is ready. When a sign-in is needed, `hurl_auth` with
`action: "login"` returns a URL (and a code) for the person: show it, wait, check
`status`. You never see tokens or secret values, and you should never ask for them in chat.

## Hurl in one screen

```hurl
# @name login
POST {{host}}/api/login
Content-Type: application/json
{
  "user": "{{user}}",
  "password": "{{password}}"
}
HTTP 200
[Captures]
token: jsonpath "$.token"

# @name me
GET {{host}}/api/me
Authorization: Bearer {{token}}
HTTP 200
[Asserts]
jsonpath "$.name" == "{{user}}"
jsonpath "$.roles" count > 0
header "Content-Type" contains "json"
duration < 1000
```

- A request is a method and URL, then headers, then an optional body. `HTTP <status>`
  starts the expected response. Without it, any status passes.
- Sections after the request: `[Query]`, `[Form]`, `[Multipart]`, `[Cookies]`,
  `[BasicAuth]`, `[Options]`. After `HTTP`: `[Captures]` and `[Asserts]`.
- Queries: `jsonpath "$.a"`, `xpath "//b"`, `header "X"`, `cookie "c"`, `body`,
  `status`, `url`, `duration`, `regex "..."`, `variable "v"`.
- Predicates: `==`, `!=`, `>`, `>=`, `<`, `<=`, `contains`, `startsWith`, `endsWith`,
  `matches`, `exists`, `isString`, `isInteger`, `isEmpty`, `isUuid`, `isIsoDate`; prefix
  `not` to negate. `count` is a filter: `jsonpath "$.items" count == 3`.
- Built-ins: `{{newUuid}}`, `{{newDate}}`.
- `# @name x` above a request names it for tools, the editor and scripts.

## Project conventions

- **Never put secrets in files.** Use a variable such as `{{api_key}}` and tell the
  person to add it as a secret (VS Code: **Hurl: Set Secret**; CI: `HURL_SECRET_api_key`).
- Hosts come from variables (`{{host}}`) so profiles (`dev`, `staging`, `prod`) can
  switch them. Don't hard-code a host that a variable already gives.
- One file per resource or flow. Requests that depend on each other go in one file, in
  order, passing values with `[Captures]`.
- Prefer asserts on fields that matter over whole-body comparisons, and use
  `isString`/`isInteger`/`exists` for values that change each run (ids, dates).
- Logic that asserts can't express goes in a script hook (`# @before x.js` /
  `# @after x.js` above the request, files in `.hurl/scripts/`). Keep scripts short; see
  the project's existing scripts first.
- Requests that change data (POST, PUT, PATCH, DELETE) may need the person's approval.
  Say what you are about to send and why before running them.

## When a run fails

| Result | Usual cause | Fix |
|---|---|---|
| `error: Undefined variable` with a hint | A capture from an earlier request | Run with `through: true` |
| `failedAsserts` with an actual value | The API answered differently | Check whether the test or the API is wrong before changing the assert |
| `blockedByGate` | Host not allowed for agents | Ask the person; don't widen `hosts` on your own |
| `redirectNote` | A 301/302 re-sent a POST as GET | Send to `finalUrl`, or turn off `location` |
| Refused, needs approval | The person declined or the client can't ask | Explain; offer `dryRun` |
| `warnings` about `[Options]` | The file sets that variable itself, which wins | Edit the `variable:` line, or ask |
