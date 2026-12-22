---
layout: home

hero:
  name: Hurl Tools
  text: API testing that lives in your repo
  tagline: Write requests as plain-text .hurl files, send them from VS Code or Neovim, run them as tests, and run the same files in CI. Open source, no account, nothing else to install.
  image:
    src: /hero.jpg
    alt: VS Code with the Hurl sidebar, a .hurl file with pass marks on each request, and the response viewer
  actions:
    - theme: brand
      text: Start in VS Code
      link: /guide/getting-started
    - theme: brand
      text: Start in Neovim
      link: /neovim/first-request
    - theme: alt
      text: Basic to advanced
      link: /guide/learning-path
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

These steps are for VS Code. In Neovim, start with
[Your first request in Neovim](/neovim/first-request).

**1. Install.** Until the Marketplace release, download the `.vsix` for your machine from the
newest [release](https://github.com/schroeder247/hurl-tools/releases) and install it with
**Extensions: Install from VSIX...**. Hurl itself is bundled.

**2. Create a project.** **Hurl: Create Hurl Project...** in any folder, a repo of its own or
a subfolder of your app. It writes `.hurl/`, with your API's
base URL as `host`, and `dev` and `staging` profiles to point at your own servers.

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

| To | VS Code | Neovim |
|---|---|---|
| Send the request under the cursor | <kbd>Ctrl</kbd>/<kbd>Cmd</kbd>+<kbd>Enter</kbd> | `<CR>`, then `.` |
| Run everything above it first | **Run to here** | `<LocalLeader>t` |
| Run the whole file | <kbd>Ctrl</kbd>/<kbd>Cmd</kbd>+<kbd>Alt</kbd>/<kbd>Option</kbd>+<kbd>Enter</kbd> | `<LocalLeader>r` |
| Switch profile | Status bar, **Hurl: dev** | `<LocalLeader>p` |
| See a variable's value and source | Hover | `K` |
| Turn a response value into an assert or a capture | Right-click it | `A`, `C` |
| Debug up to a request | **Debug** | `<LocalLeader>d` |

Two things are the same everywhere: `# @before x.js` and `# @after x.js` above a request run a
[script](/guide/scripts), and `.hurl/` holds the settings, `.env`, scripts and schemas. Commit it;
its own `.gitignore` leaves out the cache and history.

The [learning path](/guide/learning-path) lists every page from basic to advanced. Prefer to learn by doing? The
[wiki](https://github.com/schroeder247/hurl-tools/wiki) has step-by-step tutorials against
real public APIs, recipes and an FAQ.
