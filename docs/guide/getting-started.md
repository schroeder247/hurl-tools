# Getting started

Hurl for VS Code turns plain-text [Hurl](https://hurl.dev) files into a full API client:
send requests from the editor, see rich responses, run everything as tests, and run the
same files in CI. This page gets you from install to a passing test in a few minutes. Using
Neovim? Start with [Your first request in Neovim](../neovim/first-request.md).

![The Hurl sidebar, a .hurl file with pass marks on each request, and the response viewer](../images/tour-02-sidebar-and-response.jpg)

## Install

The extension bundles everything it needs: the language server, the debugger, the runner
and Hurl 8.1 itself. You don't need to install `hurl`, `hurlfmt`, Node or anything else.

::: info Pre-release
The extension is not on the Visual Studio Marketplace or Open VSX yet. Until it is, install
it from GitHub:

1. Open the newest [release](https://github.com/schroeder247/hurl-tools/releases) (a
   pre-release, for now).
2. Under **Assets**, download the `.vsix` for your machine: `hurl-darwin-arm64-…` (Apple
   silicon), `hurl-darwin-x64-…` (Intel Mac), `hurl-win32-x64-…`, `hurl-linux-x64-…`,
   `hurl-linux-arm64-…` or `hurl-alpine-x64-…`.
3. In VS Code, run **Extensions: Install from VSIX...** and pick it.

To check a download came from this repository's release build:
`gh attestation verify <file> -R schroeder247/hurl-tools`.
:::

It works in VS Code 1.91 or later, and in Remote SSH, WSL, Dev Containers and Codespaces:
the extension runs where your files are and uses the binary for that machine.

## Create a project

A Hurl project is any folder with a `.hurl/` folder in it. Run **Hurl: Create Hurl
Project...** from the Command Palette (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd>, or
<kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>P</kbd> on a Mac) and choose where it goes:

- **A repo of its own** for API tests: pick the repo's root.
- **Inside an existing app** (Node, .NET, Rust, Python...): pick a subfolder such as
  `api-tests/`. Everything Hurl needs stays in `api-tests/.hurl/`, and your app's own
  `.env`, tests and tooling are left alone.

You get this:

```text
api-tests/
├── .hurl/
│   ├── settings.json   variables, profiles, options (committed)
│   ├── .env            shared variables (committed)
│   └── .gitignore      keeps cache, history and .env.local out of git
└── example.hurl
```

The base URL you entered is saved as `host` in `.hurl/.env`, and `example.hurl` sends one
`GET {{host}}` to it. With the JSONPlaceholder URL the prompt suggests, it's a small suite of
requests and asserts to try instead.

Everything in `.hurl/` except per-user files is meant to be committed, so anyone who clones
the repo and installs the extension can run the same requests. See
[The .hurl/ folder](../reference/project-files.md) for every file.

::: tip Prefer the terminal?
`hurl-tools init api-tests --base-url https://api.example.com --examples` creates the same
layout. The extension puts `hurl-tools` on `PATH` in VS Code's integrated terminal, so it
works there with nothing to install. See [CLI and CI](./cli-ci.md).
:::

### You already have Hurl files

Create the project in their folder. Your files stay as they are, and you aren't asked for a
URL: Hurl looks at how your Makefile, scripts, CI and README run them, and sets up `.hurl/`
to match.

- **A variables file**, passed with `--variables-file` or kept beside the Hurl files as
  `something.env`, is loaded from where it is. When two files give the same names, as
  `local.env` and `qa.env` do, the one your scripts use most is loaded and the other is named
  in the output, to turn into a [profile](./variables.md).
- **Values passed as `--variable name=value`** go in `.hurl/.env`.
- **Names with no value anywhere** are listed there as comments, ready to fill in. Private
  ones belong in `.hurl/.env.local`, which git ignores.

After that, **Send** works in the editor and `hurl-tools run` needs no options.

## Send your first request

Create `users.hurl` (or run **Hurl: New Request File...**) and type:

```hurl
GET https://jsonplaceholder.typicode.com/users/1
HTTP 200
[Asserts]
jsonpath "$.name" == "Leanne Graham"
```

Put the cursor anywhere in the request and press <kbd>Ctrl</kbd>+<kbd>Enter</kbd>
(<kbd>Cmd</kbd>+<kbd>Enter</kbd> on a Mac), or click **Send** above it. The response opens
beside the file, and the request line shows its status and time, like `200 · 84 ms`.

![CodeLens above each request: Send, Run to here, Debug and Copy as cURL, with the last status inline](../images/01-codelens.jpg)

That's the whole loop. A few lines of Hurl are a request **and** a test: `HTTP 200` and
everything under `[Asserts]` are checked on every run.

## Chain requests with captures

Capture a value from one response and use it in the next with `{{name}}`:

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

**Send** on the second request reuses `token` from the last run of the first. **Run to
here** runs every request above it first, so the token is fresh. <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Enter</kbd> runs the whole file.

`{{host}}` comes from `.hurl/.env` or `.hurl/settings.json`, and `{{password}}` should be a
secret: see [Variables and secrets](./variables.md).

## Take the tour

**Hurl: Get Started with Hurl** opens a short walkthrough inside VS Code: start a project,
send a request, read the response, test it locally and in CI, variables, profiles and
secrets, script hooks, forms and OpenAPI, and a one-page cheat sheet of keys and syntax.

![The Get Started walkthrough](../images/tour-01-walkthrough.jpg)

## The Hurl sidebar

The **Hurl** icon in the Activity Bar opens five views: **Requests**, **Variables &
Profiles**, **Scripts**, **Responses** and [**Cookies**](./responses.md#cookies). The **+** at the top is one
menu for everything you can add: a request file, a pull from OpenAPI/Swagger, a variable,
profile, secret, cookie or auth, a script hook, a new project or a CI workflow. **Hurl: Add...** in
the Command Palette offers the same list. Each one goes to the project of the file you have
open, or asks which project when the workspace has several.

![The sidebar's Add menu](../images/sidebar-add-menu.jpg)

## Where to next

| I want to... | Read |
|---|---|
| Read everything in order, from basic to advanced | [Learning path](./learning-path.md) |
| Learn what a `.hurl` file can say | [Hurl from basic to advanced](./hurl-language.md) |
| Learn the editor features: completion, snippets, problems | [Writing and sending requests](./requests.md) |
| Inspect JSON, XML, images and compare runs | [Responses, history and diffs](./responses.md) |
| Switch between dev, staging and prod | [Workspaces, projects and profiles](./workspaces.md) |
| Keep tokens and passwords out of git | [Variables and secrets](./variables.md) |
| Sign in with OAuth 2, API keys or certificates | [Auth](./auth.md) |
| Generate requests from an OpenAPI spec | [API sync](./api-sync.md) |
| Run everything as tests, and debug | [Test Explorer and debugging](./testing.md) |
| Loop, retry or change requests with JavaScript | [Scripts and hooks](./scripts.md) |
| Follow a tutorial, or find a recipe for a common task | The [wiki](https://github.com/schroeder247/hurl-tools/wiki): tutorials against real APIs, recipes and an FAQ |
| Run the same files in GitHub Actions or GitLab | [CLI and CI](./cli-ci.md) |
