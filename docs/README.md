# Hurl for VS Code: user guide

This folder is the source of the docs site, published at
**https://schroeder247.github.io/hurl-tools/**. Every page is plain Markdown, so it reads
fine right here on GitHub too.

## Guide

- [Getting started](guide/getting-started.md)
- [Writing and sending requests](guide/requests.md)
- [Responses, history and diffs](guide/responses.md)
- [Workspaces, projects and profiles](guide/workspaces.md)
- [Variables and secrets](guide/variables.md)
- [Auth](guide/auth.md)
- [API sync from OpenAPI](guide/api-sync.md)
- [Test Explorer and debugging](guide/testing.md)
- [Scripts and hooks](guide/scripts.md)
- [Loops, retries and skips](guide/control-flow.md)
- [The pipeline graph](guide/graph.md)
- [CLI and CI](guide/cli-ci.md)
- [Security and enterprise use](guide/security.md)
- [Troubleshooting](guide/troubleshooting.md)

## Reference

- [Commands, settings and keys](reference/extension.md)
- [.hurl/settings.json](reference/settings-json.md)
- [The .hurl/ folder](reference/project-files.md)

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

The site is [VitePress](https://vitepress.dev). Navigation is in `.vitepress/config.mts`.
`.hurl` code blocks are highlighted with the extension's own grammar. Screenshots live in
`images/` and come from the real-VS Code test suite (`HURL_ITEST_SHOTS`).
