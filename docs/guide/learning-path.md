# Learning path

Every page of this guide, from basic to advanced. Read each stage when you need it: the first
takes about fifteen minutes, and it covers most days.

## 1. Basic: send and check requests

You can send a request, read the answer and turn it into a test.

| | VS Code | Neovim |
|---|---|---|
| Install and send a first request | [Getting started](./getting-started) | [Your first request](../neovim/first-request), or `:Tutor hurl` |
| Run requests, and get help while writing | [Writing and sending requests](./requests) | [Running, moving and editing](../neovim/running) |
| Read responses and make asserts from them | [Responses, history and diffs](./responses) | [Responses, filters and history](../neovim/responses) |

For both: the [Basics](./hurl-language#basics) of the Hurl language.

## 2. Everyday: a project your team can use

You can chain requests, switch between environments, and keep secrets out of Git.

1. [Everyday requests](./hurl-language#everyday-requests): parameters, bodies, forms, captures.
2. [Workspaces, projects and profiles](./workspaces): one set of requests for dev, staging and
   prod.
3. [Variables and secrets](./variables): where values come from, which one wins, and
   the variable editor that shows them all.
4. [Auth](./auth): sign in once for every request.
5. The editor's side: [Test Explorer](./testing) and [the request form](./request-form) in VS
   Code, [projects, profiles and secrets](../neovim/projects) in Neovim.

## 3. Intermediate: tests you can trust

You can test the shape of an API, find out why something failed, and run it all in CI.

1. [Stronger tests](./hurl-language#stronger-tests): filters, shapes, redirects, certificates.
2. [API sync from OpenAPI](./api-sync) and [Schemas in the editor](./schemas): let the
   description write requests and check bodies.
3. Debug step by step, in [VS Code](./testing#debugging) or in [Neovim](../neovim/debugging).
4. [CLI and CI](./cli-ci): the same run in a terminal and a pipeline, with reports.

## 4. Advanced: flows, scripts and agents

You can sign requests, loop over data, recover from failures, and let an agent use your tests.

1. [Options, polling and fresh values](./hurl-language#advanced) in plain Hurl.
2. [Scripts and hooks](./scripts): change requests and check responses with JavaScript.
3. [Loops, retries and skips](./control-flow): decide what runs next.
4. [The pipeline graph](./graph): see how values flow between requests (VS Code).
5. [AI agents](./agents): let an agent read, check and run the project, within limits you set.
6. [Security and enterprise](./security): trust, proxies, certificates and data handling.
7. [Make it yours](../neovim/customize): keys, colors, events and Lua (Neovim).

## Look things up

| Looking for | Go to |
|---|---|
| A Hurl query, filter, predicate or option | [Hurl language](../reference/hurl-language) |
| A key of `.hurl/settings.json` | [.hurl/settings.json](../reference/settings-json) |
| What happens when you set nothing | [Defaults, and why](../reference/defaults) |
| A file in `.hurl/` | [The .hurl/ folder](../reference/project-files) |
| A VS Code command, setting or key | [VS Code reference](../reference/extension) |
| A Neovim command, option or key | [Neovim reference](../neovim/reference), or `:help hurl` |
| A snippet | [Snippets](../reference/snippets) |
| Why something doesn't work | [Troubleshooting](./troubleshooting) |

Prefer to learn by doing? The [wiki](https://github.com/schroeder247/hurl-tools/wiki) has
tutorials against real public APIs, recipes and an FAQ.
