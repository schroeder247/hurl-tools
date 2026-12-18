# Hurl agent plugin

Gives an AI agent (Claude Code, GitHub Copilot) the `hurl-tools mcp` server and a skill for
writing Hurl tests the way a Hurl Tools project expects.

Needs `hurl-tools` on your PATH (Homebrew, Arch, Debian packages or the release tarballs).
In VS Code the Hurl extension already offers the server, so you only need the skill.

```sh
# Claude Code
/plugin marketplace add schroeder247/hurl-tools
/plugin install hurl@hurl-tools
```

See the user guide page [AI agents](../../docs/guide/agents.md).
