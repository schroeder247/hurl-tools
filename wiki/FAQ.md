Quick answers. Each links to the full story.

## Getting it

**Is it free?**
Yes. It's open source under Apache-2.0, with no account, no paid tier and no telemetry.

**Where do I install it from?**
It isn't on the Visual Studio Marketplace or Open VSX yet. Until it is, install a preview
build: see [Getting started](https://schroeder247.github.io/hurl-tools/guide/getting-started#install).

**Do I need to install Hurl, Node or anything else?**
No. The extension bundles one binary that contains the language server, the debugger, the
runner and Hurl 8.1 itself.

**Does it work in Remote SSH, WSL, Dev Containers and Codespaces?**
Yes. It runs where your files are, with the binary for that machine. Linux needs glibc 2.28
or later (Ubuntu 20.04, Debian 11, RHEL 8 and newer); Alpine has its own build.

**Can I use it outside VS Code?**
Yes: in a terminal, in CI, in Neovim, and from AI agents. See
[Other editors](Other-editors).

## Files and projects

**Are these normal Hurl files?**
Yes. The extension adds comments such as `# @before x.js`, which plain `hurl` ignores, so a
teammate without the extension can still run them with `hurl`. Settings, profiles, secrets
and scripts need `hurl-tools run`.

**What should I commit?**
The `.hurl` files and the `.hurl/` folder. Its own `.gitignore` already keeps out what's
personal: `.env.local`, the cache, run history and generated types. See
[The .hurl/ folder](https://schroeder247.github.io/hurl-tools/reference/project-files).

**Can one repository hold tests for several APIs?**
Yes: one project per API, under one workspace that shares settings. See
[Workspaces, projects and profiles](https://schroeder247.github.io/hurl-tools/guide/workspaces).

**Can I import a Postman collection?**
Not directly. Copy requests as cURL and paste them with **Hurl: Paste cURL as Hurl**, or
generate requests from an OpenAPI description with API sync. See
[Coming from other tools](Coming-from-other-tools).

## Variables and secrets

**Which value wins when a variable is set in several places?**
The nearest one: the project over the workspace, a profile over the base settings, and
captures over everything. The full order is in
[Variables: precedence](https://schroeder247.github.io/hurl-tools/guide/variables#precedence).
Hover `{{name}}` to see where its value came from.

**Where are secrets stored?**
In your OS keychain, set with **Hurl: Set Secret**. In CI, as `HURL_SECRET_<name>`
environment variables. They never go in the repository, and they're masked as `***` in
responses, logs, reports, traces and history.

**Why is `{{name}}` underlined as undefined?**
Nothing defines it in this project or the levels above it. The quick fix offers to add it.
See [Troubleshooting](https://schroeder247.github.io/hurl-tools/guide/troubleshooting).

## Running

**Nothing runs, but editing works. Why?**
The folder isn't trusted. Requests, tests, scripts and the debugger only run once you trust
the folder (VS Code's Restricted Mode). See
[Workspace Trust](https://schroeder247.github.io/hurl-tools/guide/security#workspace-trust).

**How do I run just one request?**
**Send** above it, or <kbd>Ctrl</kbd>/<kbd>Cmd</kbd>+<kbd>Enter</kbd> with the cursor in it.
It reuses captures from the last run of the requests above. In a terminal:
`hurl-tools run --at-line 20 file.hurl`.

**Why does a folder run not see the token I captured before?**
A run of a folder or the whole project starts without saved values, so it gives the same result
every time and in CI. See
[Defaults, and why](https://schroeder247.github.io/hurl-tools/reference/defaults).

**Can requests run in parallel?**
Files can: set `"run": { "parallel": true }` in `.hurl/settings.json`. Requests within a file
always run in order, since later ones usually depend on earlier ones.

**Does it handle self-signed certificates, proxies and client certificates?**
Yes. `insecure` in a dev profile, `http.cacert` for a company CA, VS Code's proxy settings,
and `mtls` auth. See [Proxies and certificates](https://schroeder247.github.io/hurl-tools/guide/security#proxies-and-certificates).

**GraphQL? WebSockets? gRPC?**
GraphQL, yes: Hurl sends GraphQL queries as request bodies. WebSockets and gRPC, no:
Hurl doesn't support them.

## Scripts

**Do I need scripts?**
Usually not. Captures and asserts cover most flows. Scripts are for loops, retries,
conditions and checks that need logic. See [Recipes](Recipes).

**Can scripts use npm packages or call `fetch`?**
No. Scripts run in a sandbox without network, files or processes, and can import only
other files in `.hurl/scripts/`. To call another endpoint, put it in a `.hurl` file and run
it with `hurl.run()`.

**Can I debug a script?**
Yes. Set a breakpoint in the `.js` file and click **Debug** on a request that uses it.

## Help

**Where do I report a bug or ask for a feature?**
[Open an issue](https://github.com/schroeder247/hurl-tools/issues/new). Report security
problems privately, as [SECURITY.md](https://github.com/schroeder247/hurl-tools/blob/main/SECURITY.md)
describes.

**Is this the official Hurl extension?**
No. It's an independent community project, not affiliated with Orange or the Hurl project.
It builds on Hurl under the Apache-2.0 license.
