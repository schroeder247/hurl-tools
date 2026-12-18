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

## The Hurl agent plugin

The plugin bundles the server with a **hurl-tests** skill: how to write Hurl in a Hurl Tools
project, which tools to call in which order, and what to do when a run fails. It uses the
Claude plugin format, which Claude Code, GitHub Copilot in VS Code and Copilot CLI all read.

| Agent | Install |
|---|---|
| Claude Code | `/plugin marketplace add schroeder247/hurl-tools`, then `/plugin install hurl@hurl-tools` |
| Copilot CLI | the same two `/plugin` commands in a Copilot session |
| VS Code | add `"schroeder247/hurl-tools"` to `chat.plugins.marketplaces`, then install **hurl** from the Agent Customizations view. The extension already offers the server, so the plugin adds the skill |

The plugin starts `hurl-tools mcp` from your `PATH`, in the folder the agent works in. Install
the CLI from the [releases](https://github.com/schroeder247/hurl-tools/releases) or a
package (see [CLI and CI](./cli-ci.md)).

## Without the plugin

Every agent can start the server itself. Run it in the project folder, or pass `--root`.

**Claude Code**

```sh
claude mcp add hurl -- hurl-tools mcp
```

**Cursor:** `.cursor/mcp.json` in the project. **Copilot CLI:** `.mcp.json` in the project,
`~/.copilot/mcp-config.json`, or `/mcp add`. Both take the usual server list:

```json
{
  "mcpServers": {
    "hurl": { "command": "hurl-tools", "args": ["mcp"] }
  }
}
```

Secrets come from `HURL_SECRET_<name>` environment variables, as in CI. `--tools read`
offers only the tools that never send a request, which suits an agent you don't want
sending anything.

### Working with an agent

Ask in plain words: "add a test that lists airlines and checks each has a name", "why does
`checkout.hurl` fail on staging?". A good agent run looks like this:

1. `hurl_project` to learn profiles, variables and what it may do.
2. `hurl_list_requests` to reuse the files and names you have.
3. It writes or edits the `.hurl` file, then `hurl_check` until there are no problems.
4. `hurl_run` (with `dryRun` first when requests change data; you approve those).
5. It reads `failedAsserts`, `error` and `response.json`, and fixes the test or tells you
   what the API did.

Run results are made for agents: JSON bodies arrive parsed, a failure sits on the request
it belongs to with a hint when the fix is known (for example `through: true` for a missing
capture), redirects are listed with the final URL, and what your hooks tested, logged and
set is included.

### Small results

Every token a result takes is one the agent can't spend on your code, so results are kept
small without losing what matters:

- Results are compact JSON with empty and null fields left out.
- By default a response shows its body and only the headers that usually matter
  (`Content-Type`, `Location`, `Retry-After`, `WWW-Authenticate`, `ETag`, rate limits,
  request ids), with a count of the rest. A request that failed shows every header.
- `select` takes a JSONPath (`$.items[0]`, `$..id`, `$.value[*].UserName`) and returns
  only that part of each JSON body.
- `detail: "summary"` returns status, timing, captures and failed asserts, and a response
  only for requests that failed. `detail: "full"` shows every header.
- Bodies in one result share a budget of about 48 KB. A JSON body that doesn't fit keeps
  its shape: long lists show their first items and say how many more there were.
- `hurl_list_requests` takes `filter` (text), `status` (`failed`, `passed`, `notRun`) and
  comes in pages of 100.
- The tool list is the same for the server's life, in name order, so clients can cache it
  (MCP 2026-07-28 clients are told they may, for an hour).

On a file of 8 requests that each return a 6 KB JSON list, a run result went from 130 KB to
27 KB, `hurl_run` with `select` to under 0.5 KB, and the tool list shrank by 3% while
gaining these options.

## Tools

| Tool | Sends requests | What it does |
|---|---|---|
| `hurl_project` | no | Workspace levels, profiles, variables (sensitive values hidden), secret names, auth method, files, and the agent policy per profile |
| `hurl_list_requests` | no | Requests: file, line, method, URL, `# @name`, hooks, latest result; `filter`, `status`, pages of 100 |
| `hurl_check` | no | The editor's diagnostics for a file or a draft, plus `.hurl/` configuration problems |
| `hurl_last_result` | no | The cached result of a file or one request: status, failed asserts, captures, response; `select` and `detail` |
| `hurl_run` | yes | Runs a file or one request (`line`, `name`, `through`), with a profile and extra variables; `dryRun` shows the plan and each request's route; `select` and `detail` |
| `hurl_send` | yes | Runs Hurl text the agent wrote, in a project's context, without saving a file |
| `hurl_history` | no | Past runs of a file (when, by whom, pass or fail), or what changed for one request between two runs: status, timing, headers and JSON body paths |
| `hurl_graph` | no | How data moves: per file, which request or hook produces each value and which read it, with inputs and where they are defined; per project, every variable's producers and readers, and those read but never set |
| `hurl_schema` | no | The OpenAPI operation behind a request (from `hurl-tools sync`): parameters, security, request and response schemas |
| `hurl_reference` | no | Hurl's own syntax for the version it runs: every query, predicate, filter, `[Options]` entry, function and section, with a doc line and an example |
| `hurl_sync` | no, writes files | The plan of an OpenAPI sync; with `apply` it asks you, then writes the generated requests (your edited requests are kept). A source that runs a command asks you first, even for the plan |
| `hurl_auth` | sign-in only | The auth method and token state (never the token); `login` starts a browser or device-code sign-in and gives the agent the URL and code to show you |

`--tools read` keeps only the tools that send nothing and change nothing.

### In VS Code, two more

The extension adds two editor tools for Copilot, next to the server:

| Tool | Reference in chat | What it does |
|---|---|---|
| Hurl: Current Request | `#hurlRequest` | The request under your cursor: file, line, name, its text, unsaved changes, the active profile, your selection |
| Hurl: Show Response | `#hurlShowResponse` | Opens a request's latest response in the response viewer, so you see what the agent saw. Sends nothing |

So "why does this request fail?" works without naming a file, and the agent can put the
response in front of you.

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
| `routes` | none | Per host, a corporate proxy or `direct`; see [Corporate proxies](#corporate-proxies-and-routes) |
| `audit` | `false` | `true` or a path: an [audit log](#audit-log) of agent actions |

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

OAuth token requests made by `auth`, and API descriptions `hurl_sync` downloads, go through
the same check. The token and device-code endpoints in your `auth` settings and the URLs of
your sync sources are allowed hosts, and a run that wasn't approved to change data may
still POST to your token endpoint, so signing in keeps working.

### Corporate proxies and routes

Behind a corporate proxy, the check chains to it. Each connection goes, in this order:

1. To the first entry of `mcp.routes` whose `hosts` match: a proxy, or `direct`.
2. Direct, for localhost and `127.0.0.1`/`::1` (no proxy reaches your own ports).
3. Through `http.proxy`, unless `http.noproxy` names the host.
4. Through the proxy in the environment of the editor or agent that started the server
   (`HTTPS_PROXY`, `http_proxy`, `ALL_PROXY`), unless `NO_PROXY` names it (names,
   subdomains, `*.domain` and CIDR ranges like `10.0.0.0/8`, as curl reads them).
5. Direct.

```json
{
  "mcp": {
    "hosts": ["{{host}}", "*.corp.example.com", "api.partner.com"],
    "routes": [
      { "hosts": "*.corp.example.com", "proxy": "direct" },
      { "hosts": "api.partner.com", "proxy": "http://svc-agent:{{egress_password}}@egress.corp.example.com:8080" }
    ]
  }
}
```

The host check always comes first: a route never lets a run reach a host `hosts` doesn't
allow. Credentials go in the proxy URL with a variable (keep it in `.hurl/.env.local` or a
secret), or as a `Proxy-Authorization` line in `http.proxyHeaders`; they are sent only to
the proxy, and never appear in results, the policy summary or logs. Variables used in a
proxy URL are hidden like secrets, whatever their names. A profile can have its own
`routes`, for example a production egress proxy.

`hurl_project` shows the routes and where the fallback proxy came from, and a dry run shows
each request's route (`direct`, `proxy egress.corp.example.com:8080`, or `blocked`). When a
proxy refuses or fails, the run result lists it under `proxyErrors` (a `407` says how to
give it credentials), apart from the server's own refusals in `blockedByGate`. A proxy URL
that can't be used (an `https://` or `socks5://` proxy, a variable with no value) stops
agent runs with a message saying what to fix, rather than going around the proxy.

### Audit log

With `"audit": true`, the server appends one JSON line per agent action to
`.hurl/cache/mcp-audit.jsonl` (ignored by git): runs and sends, syncs and sign-ins, with
the time, the agent's client name, the project, file and profile, the planned requests
(method, URL template, line), the outcome (`sent`, `declined`, `denied`, `refused`,
`applied`), whether data-changing requests were approved, the statuses, and anything the
check refused. Never variable values, bodies or tokens. `"audit": "<path>"` writes elsewhere.
An organization can set `HURL_TOOLS_MCP_AUDIT=/path/to/file` in the environment the server
starts in, to collect every project's actions in one place; it is added to any project
setting, never replaced by it.

```json
{"at":"2026-12-18T15:02:11.204Z","client":"Visual Studio Code","tool":"hurl_run","project":".","file":"orders.hurl","outcome":"sent","requests":["POST {{host}}/orders (line 4)"],"approvedToChangeData":true,"ok":true,"statuses":[201]}
```

### Limits

- The check chains to `http://` proxies. An `https://` or SOCKS proxy can't be used for agent
  runs yet.
- Through a proxy, names are resolved by the proxy. The server still refuses metadata names
  and addresses, and checks the addresses where this machine can resolve the name.
- These rules govern what goes through the server. An agent that can also run shell
  commands or edit `.hurl/settings.json` can do more than this; review what your agent is
  allowed to do in its own settings.
