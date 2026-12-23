# Hurl Tools: user guide

This folder is the source of the docs site, published at
**https://schroeder247.github.io/hurl-tools/**. Every page is plain Markdown, so it reads
fine right here on GitHub too.

## Guide

Start with the [learning path](guide/learning-path.md), which lists every page from basic to
advanced, and [Hurl from basic to advanced](guide/hurl-language.md).

### VS Code and shared topics

- [Getting started](guide/getting-started.md)
- [Writing and sending requests](guide/requests.md)
- [Responses, history and diffs](guide/responses.md)
- [The request form](guide/request-form.md)
- [Workspaces, projects and profiles](guide/workspaces.md)
- [Variables and secrets](guide/variables.md)
- [Auth](guide/auth.md)
- [API sync from OpenAPI](guide/api-sync.md)
- [Schemas in the editor](guide/schemas.md)
- [Test Explorer and debugging](guide/testing.md)
- [Scripts and hooks](guide/scripts.md)
- [Loops, retries and skips](guide/control-flow.md)
- [The pipeline graph](guide/graph.md)
- [CLI and CI](guide/cli-ci.md)
- [AI agents](guide/agents.md)
- [Security and enterprise use](guide/security.md)
- [Troubleshooting](guide/troubleshooting.md)

### Neovim

- [Overview, and how it compares with VS Code](guide/neovim.md)
- [Your first request](neovim/first-request.md)
- [Running, moving and editing](neovim/running.md)
- [Responses, filters and history](neovim/responses.md)
- [Projects, profiles and secrets](neovim/projects.md)
- [Debugging](neovim/debugging.md)
- [Make it yours](neovim/customize.md)

## Reference

- [Hurl language](reference/hurl-language.md) and [snippets](reference/snippets.md) (generated)
- [VS Code commands, settings and keys](reference/extension.md)
- [Neovim commands, keys and options](neovim/reference.md)
- [.hurl/settings.json](reference/settings-json.md)
- [Defaults, and why](reference/defaults.md)
- [The .hurl/ folder](reference/project-files.md)
- [Hurl support](reference/hurl-support.md)

## Design notes

- [How data flows](DATA-FLOW.md)
- [Control flow, event hooks and tracing](CONTROL-FLOW.md)
- [Auth methods](AUTH.md)

## Working on the docs

```bash
cd docs
npm install
npm run dev      # live preview at http://localhost:5173/hurl-tools/
npm run build    # what CI runs; fails on dead links
```

`reference/hurl-language.md`, `reference/snippets.md` and two of Neovim's help files
(`editors/nvim/doc/hurl-language.txt`, `hurl-settings.txt`) are generated from the sources the
editors use:

```bash
python3 scripts/gen-docs.py           # write them
python3 scripts/gen-docs.py --check   # what CI runs: fails when one is stale, or when a command,
                                      # key, option or setting of either editor isn't documented
```

The site is [VitePress](https://vitepress.dev). Navigation is in `.vitepress/config.mts`.
`.hurl` code blocks are highlighted with the extension's own grammar. Screenshots live in
`images/` and come from the real-VS Code test suite (`HURL_ITEST_SHOTS`).
