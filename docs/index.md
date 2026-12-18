---
layout: home

hero:
  name: Hurl for VS Code
  text: API testing that lives in your repo
  tagline: Write requests as plain-text .hurl files, send them with Ctrl+Enter, run them as tests, and run the same files in CI. Open source, no account, nothing else to install.
  image:
    src: /hero.jpg
    alt: VS Code with the Hurl sidebar, a .hurl file with pass marks on each request, and the response viewer
  actions:
    - theme: brand
      text: Get started
      link: /guide/getting-started
    - theme: alt
      text: Your first request in 2 minutes
      link: /guide/getting-started#send-your-first-request
    - theme: alt
      text: GitHub
      link: https://github.com/schroeder247/hurl-tools

features:
  - icon: ⚡
    title: Send from the editor
    details: Send, Run to here, Debug and Copy as cURL sit above every request. Results show inline, and the response opens beside your file.
    link: /guide/requests
  - icon: 🧪
    title: Requests are tests
    details: Every file and request shows in Test Explorer. Failed asserts land in Problems on the exact line, and the debugger steps through requests.
    link: /guide/testing
  - icon: 🗂️
    title: Workspaces, projects, profiles
    details: Nested .hurl/ folders inherit settings and variables. Switch dev, staging and prod from the status bar. Secrets stay in the OS keychain.
    link: /guide/workspaces
  - icon: 🧩
    title: Scripts when you need them
    details: JavaScript hooks before and after a request, with typed IntelliSense, breakpoints, loops, retries and skips. The .hurl files stay plain Hurl.
    link: /guide/scripts
  - icon: 🔄
    title: Synced from OpenAPI
    details: Pull an OpenAPI or Swagger description into one request per endpoint, with body schemas for completion and checks. Re-sync keeps your edits.
    link: /guide/api-sync
  - icon: 🚀
    title: Same files in CI
    details: hurl-tools run runs the project exactly like the editor, with JUnit, HTML and TAP reports. Hurl Add CI Workflow writes the pipeline for you.
    link: /guide/cli-ci
---

## Quick start

**1. Install.** Until the Marketplace release, grab the `vsix-<platform>` artifact from the
latest [VS Code extension build](https://github.com/schroeder247/hurl-tools/actions/workflows/vscode.yml?query=branch%3Amain+is%3Asuccess)
and install it with **Extensions: Install from VSIX**. Hurl itself is bundled.

**2. Create a project.** **Hurl: Create Hurl Project...** in any folder, a repo of its own or
a subfolder of your app. It writes `.hurl/settings.json` with a `host` and profiles.

**3. Write and send.** In `users.hurl`, press <kbd>Ctrl</kbd>+<kbd>Enter</kbd>
(<kbd>Cmd</kbd>+<kbd>Enter</kbd>) on a request:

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

**4. Keep secrets out of git.** Name it under `variables.requiredSecrets` in `.hurl/settings.json` and run
**Hurl: Set Secret**. In CI, set `HURL_SECRET_password`.

**5. Run it everywhere.** The Testing view runs every file and request. In CI,
`hurl-tools run` runs the same files, and **Hurl: Add CI Workflow** writes the pipeline.

## The essentials

| Where | What it does |
|---|---|
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd>+<kbd>Enter</kbd> | Send the request under the cursor |
| <kbd>Ctrl</kbd>/<kbd>Cmd</kbd>+<kbd>Alt</kbd>/<kbd>Option</kbd>+<kbd>Enter</kbd> | Run the whole file |
| **Send · Run to here · Debug** | CodeLens above every request |
| Status bar **Hurl: dev** | Switch profile |
| `{{` | Complete any variable; hover to see its value and source |
| Right-click a response value | Add an assert or capture for it |
| `# @before x.js`, `# @after x.js` | Run a [script](/guide/scripts) around a request |
| `.hurl/` | Settings, `.env`, scripts and schemas: commit it, except cache and history |

New here? Read [Getting started](/guide/getting-started), then
[Workspaces, projects and profiles](/guide/workspaces). Prefer to learn by doing? The
[wiki](https://github.com/schroeder247/hurl-tools/wiki) has step-by-step tutorials against
real public APIs, recipes and an FAQ.
