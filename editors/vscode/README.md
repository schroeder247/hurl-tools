# Hurl for VS Code

Send, test and debug HTTP requests written as plain-text [Hurl](https://hurl.dev) files,
and commit them with your code. An open-source, text-first alternative to Postman,
with Hurl built in.

**[User guide](https://schroeder247.github.io/hurl-tools/)** · **Hurl: Get Started with Hurl** in the Command Palette for the in-editor tour

## Quick start

1. Run **Hurl: Create Hurl Project...** in a folder (or open a folder that has `.hurl` files).
2. Open `example.hurl` and press **Ctrl+Enter** (**Cmd+Enter** on Mac) in a request,
   or click **Send** above it. The response opens beside the file.
3. Right-click a value in the response and choose **Add Assert for This Value**.
4. Open the **Testing** view and run everything. Commit `.hurl/` and your `.hurl` files:
   anyone with the extension can run them, and CI can too (**Hurl: Add CI Workflow...**).

```hurl
POST {{host}}/login
{ "user": "ada", "password": "{{password}}" }
HTTP 200
[Captures]
token: jsonpath "$.token"

GET {{host}}/me
Authorization: Bearer {{token}}
HTTP 200
[Asserts]
jsonpath "$.name" == "Ada"
```

## Features

**Write**
- IntelliSense for methods, headers, sections, asserts, filters and `{{variables}}`, plus JSONPath from your last response and fields from JSON schemas
- Hover docs, go to definition for variables, diagnostics, formatting (hurlfmt built in, with JSON and XML bodies laid out)
- **Edit as Form** for headers, query, form and multipart bodies, synced with the text ([guide](https://schroeder247.github.io/hurl-tools/guide/request-form))
- **Pull from OpenAPI/Swagger** generates one request per operation, with schemas, and keeps them in sync

**Run and inspect**
- **Send**, **Run to Here** and **Debug** above every request, status and time inline after a run
- Response viewer: JSON/XML trees with filter, HTML and image preview, hex, headers, cookies, timings, asserts, captures, cURL; right-click a value to assert or capture it
- Run history with diffs between any two runs, pipeline graph of how data flows between requests, notebooks

**Test and automate**
- Every file and request is a test in the Testing view; failures land on the assert line and in Problems
- **Project settings**: every setting of `.hurl/settings.json` on one page, for the project, a workspace level or a profile, with where each value comes from ([guide](https://schroeder247.github.io/hurl-tools/reference/settings-json#change-them-without-the-file))
- **Edit Variables**: every variable in one tab, with where its value comes from and what it overrides; each edit saves to the `.env`, `settings.json`, profile or keychain it's stored in ([guide](https://schroeder247.github.io/hurl-tools/guide/variables#the-variable-editor))
- Profiles (dev, staging, ...), secrets in the OS keychain, built-in auth (OAuth 2, API keys, JWT, AWS SigV4, Basic, Digest, NTLM, mTLS)
- JavaScript script hooks (`# @before sign.js`) with IntelliSense and breakpoints, control flow with retries and skips
- A run log that marks what was written and what a script, auth or cookie put in, down to the script line
- Same results in CI with `hurl-tools run`

**The Hurl sidebar** lists requests, variables and profiles, scripts, responses and cookies. Its
**+** button opens one menu for everything you can add: a request file, variable,
profile, secret, auth, script hook, project or CI workflow (also **Hurl: Add...**).

## Requirements

None. The extension ships a `hurl-tools` binary for your platform (Windows, macOS,
Linux, Alpine) that contains the language server, debug adapter, runner, and
Hurl 8.1 itself, so you do not need to install `hurl` or `hurlfmt`.

To use your own build instead, set `hurl.server.path` to a `hurl-tools` binary. Either
way, `hurl-tools` is on `PATH` in the integrated terminal (`hurl.terminal.addToPath`).

## A look around

![A .hurl file with Send, Run to here and Debug above each request, and the response viewer](https://raw.githubusercontent.com/schroeder247/hurl-tools/main/docs/images/tour-02-sidebar-and-response.jpg)

![Every file and request in the Testing view, with a skipped request and one that passed on retry](https://raw.githubusercontent.com/schroeder247/hurl-tools/main/docs/images/08-test-explorer-control.jpg)

![The request form beside the .hurl text it edits](https://raw.githubusercontent.com/schroeder247/hurl-tools/main/docs/images/request-form.jpg)

## Learn more

| | |
|---|---|
| **[Learning path](https://schroeder247.github.io/hurl-tools/guide/learning-path)** | The guide from basic to advanced, in order |
| **[Hurl from basic to advanced](https://schroeder247.github.io/hurl-tools/guide/hurl-language)** | Everything you can write in a `.hurl` file |
| **[User guide](https://schroeder247.github.io/hurl-tools/)** | Every feature, command and setting, with search |
| **[Tutorials and recipes](https://github.com/schroeder247/hurl-tools/wiki)** | Step-by-step learning against real public APIs, and short "how do I" answers |
| **[FAQ](https://github.com/schroeder247/hurl-tools/wiki/FAQ)** | Quick answers |
| **[Coming from Postman or REST Client](https://github.com/schroeder247/hurl-tools/wiki/Coming-from-other-tools)** | How your collections, environments and scripts map over |

## Privacy and security

No telemetry: nothing leaves your machine except the requests you run. Secrets live in
the OS keychain and are masked as `***` everywhere. In an untrusted folder you can edit
`.hurl` files, but nothing runs until you trust it. Works in Remote SSH, WSL, Dev Containers
and Codespaces. More in [Security and enterprise](https://schroeder247.github.io/hurl-tools/guide/security).

## Settings

The extension needs no configuration. Projects are configured in `.hurl/settings.json`
([reference](https://schroeder247.github.io/hurl-tools/reference/settings-json)), and the
extension's own settings are listed in
[Commands, settings and keys](https://schroeder247.github.io/hurl-tools/reference/extension).

## License

[Apache-2.0](https://github.com/schroeder247/hurl-tools/blob/main/LICENSE). Bundles the
[Hurl](https://hurl.dev) engine (Apache-2.0, Copyright Orange); see
[NOTICE](https://github.com/schroeder247/hurl-tools/blob/main/NOTICE).

This extension is an independent, community project and is not affiliated with,
endorsed by, or sponsored by Orange or the Hurl project.
