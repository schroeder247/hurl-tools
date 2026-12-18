# AI agents (MCP)

`hurl-tools mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server for
your Hurl projects. An agent such as GitHub Copilot, Claude Code or Cursor can read the
project, check requests and run them with your settings, profiles, secrets and auth, and
read the latest results. It works on the same files you do, so nothing is copied into a
separate tool.

The server enforces the rules itself, so they hold whatever the agent or its client does:

- Runs reach only the project's own hosts, and never cloud metadata addresses.
- Requests that change data (anything but GET, HEAD and OPTIONS) need your approval by
  default, and a profile such as `prod` can forbid them.
- Secret values, tokens, cookies and credential headers never appear in what the agent
  sees, and long bodies are cut.
- Every agent run lands in run history, marked with the agent's name.

## In VS Code

Nothing to set up. The extension offers each workspace folder to VS Code's agents as an MCP
server named **Hurl**, using the binary it bundles. It needs VS Code 1.101 or later, and a
trusted folder: Restricted Mode offers no server. Run **MCP: List Servers** to see it, and
turn it off with `hurl.mcp.enabled`.

## In other agents

Point the agent at `hurl-tools mcp` in your project folder. For Claude Code:

```sh
claude mcp add hurl -- hurl-tools mcp --root .
```

For any client that takes a JSON server list (Cursor, Copilot CLI, …):

```json
{
  "mcpServers": {
    "hurl": { "command": "hurl-tools", "args": ["mcp", "--root", "/path/to/project"] }
  }
}
```

Secrets come from `HURL_SECRET_<name>` environment variables, as in CI. `--tools read`
offers only the tools that never send a request.

## Tools

| Tool | Sends requests | What it does |
|---|---|---|
| `hurl_project` | no | Workspace levels, profiles, variables (sensitive values hidden), secret names, auth method, files, and the agent policy per profile |
| `hurl_list_requests` | no | Every request: file, line, method, URL, `# @name`, hooks, latest result |
| `hurl_check` | no | The editor's diagnostics for a file or a draft, plus `.hurl/` configuration problems |
| `hurl_last_result` | no | The cached result of a file or one request: status, failed asserts, captures, response |
| `hurl_run` | yes | Runs a file or one request (`line`, `name`, `through`), with a profile and extra variables; `dryRun` shows the plan |
| `hurl_send` | yes | Runs Hurl text the agent wrote, in a project's context, without saving a file |

Agents edit `.hurl` files with their own file tools.

## What agents may do

Set it in `.hurl/settings.json` under `mcp`, and per profile under `profiles.<name>.mcp`.
Without it, agents reach localhost and the hosts of your URL-valued variables, and ask you
before changing data.

```json
{
  "mcp": {
    "hosts": ["{{host}}", "localhost:*", "*.staging.example.com"],
    "mutating": "confirm",
    "maxBodyBytes": 65536
  },
  "profiles": {
    "dev": { "mcp": { "mutating": "allow" } },
    "prod": { "mcp": { "mutating": "deny" } }
  }
}
```

| Key | Default | Meaning |
|---|---|---|
| `hosts` | localhost and URL-valued variables | Hosts runs may reach: `api.example.com`, `api.example.com:8443`, `*.example.com`, `{{host}}` (every value that variable has in any profile or `.env`), or `*` for any |
| `mutating` | `confirm` | Requests that change data: `confirm` asks you first, `allow` sends them, `deny` never does |
| `scripts` | `true` | Run hooks in agent runs; `false` refuses files with hooks |
| `maxBodyBytes` | `65536` | The most of each response body an agent sees |
| `timeoutSeconds` | `120` | Longest an agent run may take |

### Approval

With `confirm`, the server asks you through the agent's client before it sends anything
that changes data. The question lists each such request with its method, URL, file and
line, and the profile. If the client can't ask (it has no MCP elicitation), the run is
refused with a note on how to allow it. An agent can call `hurl_run` with `dryRun: true` to
show you the plan first.

An approval covers exactly the requests you saw: if a file changes in between, the server
asks again. Hooks can't get around it: in a run you didn't approve, a hook that changes a
request's method to one that changes data fails that request.

### Hosts

Every agent run goes through a small proxy inside `hurl-tools mcp` that checks each
connection, including redirects and requests that hooks start. It resolves names itself and
refuses link-local and cloud metadata addresses (such as `169.254.169.254`) even when
`hosts` is `*`. A refused request shows as a `403` with the reason, and the run result lists
it under `blockedByGate`. Files that set `proxy` or `unix-socket` in `[Options]` can't run
from an agent, since they would go around the check.

### Limits

- Agent runs connect directly: a corporate proxy set in `http.proxy` is not used for them
  yet.
- OAuth token requests made by `auth` go to the token endpoint in your settings, outside
  the host check.
- These rules govern what goes through the server. An agent that can also run shell
  commands or edit `.hurl/settings.json` can do more than this; review what your agent is
  allowed to do in its own settings.
