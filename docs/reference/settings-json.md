# .hurl/settings.json

Each `.hurl/` level has an optional `settings.json`. It's committed with the project, so the
whole team runs with the same options. VS Code validates it against a published schema, with
completion, hovers and "did you mean" fixes, and `hurl-tools check` validates it in CI.

Like VS Code's own `settings.json`, it is JSONC: `//` and `/* */` comments and trailing
commas are fine, in the editor, at run time and in `hurl-tools check`.

Nothing here is required. [Defaults, and why](./defaults.md) explains what happens without it.

Settings merge from the workspace level down to the project, key by key; see
[Workspaces](../guide/workspaces.md#how-inheritance-works).

## Change them without the file

Every setting is also on a page, with its default, the value runs use and where that value
comes from: this project, a [workspace level](../guide/workspaces.md) above it, or the profile
in use.

![The settings page: tabs for the project, the workspace and each profile, and the HTTP settings](../images/settings-page.jpg)

- **VS Code:** run **Hurl: Open Project Settings**, or use the gear on `settings.json` and on
  the **Variables & Profiles** view. The tabs choose what a change is saved to. The search finds
  settings by name or description, **Only what is set** hides the rest, and **Undo** takes back
  changes one by one.
- **Neovim:** `:Hurl settings` opens [the same list](../neovim/projects.md#settings), and
  `:Hurl settings http.maxTime=30` changes one.
- **Terminal:** `hurl-tools settings` prints what is set and in which file. Add part of a name,
  such as `hurl-tools settings retry`, to read what those settings do, or `--profile dev` to see
  what a profile makes of them.

A change edits only that value. Comments and the rest of the file stay as they are, and a file
with a syntax error is left alone. A password or token written in the file is never shown: the
page offers to keep it as a [secret](../guide/variables.md#secrets) instead.

## Example

```json
{
  "$schema": "./schemas/settings.schema.json",
  "variables": {
    "inline": { "host": "https://api.example.com" },
    "requiredSecrets": ["API_KEY"]
  },
  "http": { "maxTime": 30 },
  "files": { "patterns": ["**/*.hurl"] },
  "scripts": { "before": ["auth.js"], "onError": ["retry-503.js"] },
  "reports": { "junit": "results.xml" },
  "profiles": {
    "dev": { "variables": { "host": "http://localhost:3000" }, "insecure": true },
    "ci": { "retry": 3 }
  },
  "sync": { "sources": [{ "name": "api", "from": "openapi.yaml" }] }
}
```

Paths are relative to the folder that holds `.hurl/`. Values are passed to Hurl as they are:
`{{variables}}` aren't expanded here, except in `sync.sources[].headers`.

## Keys

### `inherit`

Whether this project inherits settings, profiles and .env files from the .hurl/ folders above it (up to the repository root). Set false for a standalone project.

Type: boolean, default `true`.

### `http`

HTTP request options

| Key | Type | Default | Description |
|---|---|---|---|
| `awsSigv4` | string |  | AWS Signature V4 authentication. Format: PROVIDER1[:PROVIDER2[:REGION[:SERVICE]]] |
| `cacert` | string |  | CA certificate file path to verify peer against (PEM format) |
| `cert` | string |  | Client certificate file and optional password. Format: CERTIFICATE[:PASSWORD] |
| `compressed` | boolean | `false` | Request compressed response (deflate or gzip) |
| `connectTimeout` | integer | `300` | Longest time to connect, in seconds, as in Hurl. A lower one, such as 10, makes a run fail sooner when a server is down. |
| `connectTo` | string or array |  | Connect to another host and port instead of the URL's (--connect-to). One string or a list. Format: HOST1:PORT1:HOST2:PORT2 |
| `digest` | boolean | `false` | Use HTTP Digest authentication, with `user` (--digest). |
| `headers` | array |  | Custom headers to pass to server |
| `httpVersion` | string |  | HTTP version to use. "2-prior-knowledge" sends HTTP/2 over plain HTTP without the Upgrade request (--http2-prior-knowledge). One of `1.0`, `1.1`, `2`, `2-prior-knowledge`, `3`. |
| `insecure` | boolean | `false` | Skip the check of TLS certificates. Off by default, so that a wrong or expired certificate fails. For a local server with its own certificate, turn it on in that profile only, or name the certificate in `cacert`. |
| `ipv4` | boolean | `false` | Use IPv4 addresses only |
| `ipv6` | boolean | `false` | Use IPv6 addresses only |
| `key` | string |  | Private key file path for client certificate |
| `limitRate` | integer |  | Maximum transfer rate in bytes/second (0 = unlimited) |
| `location` | boolean | `false` | Follow HTTP redirects. Off by default, as in Hurl: a test then sees the redirect itself (`HTTP 302` and its `Location`). For one request, use `location: true` in its [Options]. |
| `locationTrusted` | boolean | `false` | Follow redirects and send credentials to every host they lead to. Off by default, so that a redirect can't pass a password or token to another server. |
| `maxFilesize` | integer |  | Maximum file size to download in bytes (0 = unlimited) |
| `maxRedirs` | integer | `50` | Maximum number of redirects (-1 = unlimited) |
| `maxTime` | integer | `300` | Longest time for one request and its response, in seconds, as in Hurl. |
| `negotiate` | boolean | `false` | Use Negotiate (SPNEGO) authentication |
| `noHeaders` | array |  | Headers to remove from every request, by name (--no-header). |
| `noproxy` | string |  | Hosts that should bypass proxy (comma-separated) |
| `ntlm` | boolean | `false` | Use NTLM authentication |
| `pathAsIs` | boolean | `false` | Don't normalize /../ or /./ in URLs |
| `pinnedpubkey` | string |  | Pin public key for SSL verification (hash) |
| `proxy` | string |  | Proxy server URL. Format: [PROTOCOL://]HOST[:PORT] |
| `proxyHeaders` | array |  | Headers sent only to the proxy, never to the server (--proxy-header). |
| `resolve` | string or array |  | Custom address for a host and port (--resolve). One string or a list. Format: HOST:PORT:ADDR |
| `sslNoRevoke` | boolean | `false` | (Windows) Disable certificate revocation checks |
| `tlsMax` | string |  | Highest TLS version allowed (--tls-max). One of `default`, `1.0`, `1.1`, `1.2`, `1.3`. |
| `tlsMin` | string |  | Lowest TLS version allowed (--tls-min). One of `default`, `1.0`, `1.1`, `1.2`, `1.3`. |
| `unixSocket` | string |  | Connect through Unix domain socket path |
| `user` | string |  | Basic authentication credentials. Format: USER:PASSWORD |
| `userAgent` | string |  | User-Agent string |

### `output`

Output formatting options

| Key | Type | Default | Description |
|---|---|---|---|
| `color` | boolean | `true` | Color the output on a terminal. Output that goes to a file or another program never has color codes. |
| `curlExport` | string |  | Export requests to curl commands file path |
| `errorFormat` | string | `"short"` | Error message format. One of `short`, `long`. |
| `failWithBody` | boolean | `false` | Print the last response body even when the run fails (--fail-with-body). |
| `includeHeaders` | boolean | `false` | Include HTTP headers in output |
| `json` | boolean | `false` | Output results as JSON |
| `noOutput` | boolean | `false` | Suppress response body output |
| `noPretty` | boolean | `false` | Don't prettify JSON responses |
| `outputFile` | string |  | Output file path (instead of stdout) |
| `pretty` | boolean | `true` | Format JSON responses on a terminal. A response that goes to a file or another program stays as the server sent it. |
| `progressBar` | boolean | `true` | Show a progress bar in test mode, on a terminal and not in CI. |
| `verbose` | boolean | `false` | Verbose output (show request/response headers) |
| `verbosity` | string |  | How much --verbose prints: brief, verbose, or debug (like veryVerbose) (--verbosity). One of `brief`, `verbose`, `debug`. |
| `veryVerbose` | boolean | `false` | Very verbose output (includes libcurl debug info) |

### `run`

Execution options

| Key | Type | Default | Description |
|---|---|---|---|
| `continueOnError` | boolean | `false` | Run a file's remaining requests after one fails. Off by default, as in Hurl: later requests usually need what the failed one should have returned. The other files run either way. |
| `delay` | integer | `0` | Delay before each request in milliseconds |
| `fromEntry` | integer |  | Start execution from entry number (1-based) |
| `ignoreAsserts` | boolean | `false` | Skip every assert: run the requests only (--no-assert). |
| `jobs` | integer |  | How many files run at the same time with `parallel` (or `test`). By default, as many as the computer has CPU cores. |
| `noJsonpathCoercion` | boolean | `false` | Compare JSONPath results as they are, without coercing a one-item list to its item (--no-jsonpath-coercion). |
| `parallel` | boolean | `false` | Run files at the same time. Off by default, so that files run in order and a login in one reaches the next. Turn it on when the files don't depend on each other: they then share no cookies. Files that use each other's captures, or scripts, run in order all the same. |
| `repeat` | integer | `1` | Repeat execution N times (-1 = infinite) |
| `retry` | integer | `0` | How many times to try a request again when it fails or an assert does not hold (-1 = until it passes). None by default, so an unstable API shows up instead of passing on the second try. For one request that polls, use `retry` in its [Options]. |
| `retryInterval` | integer | `1000` | Interval between retries in milliseconds |
| `savedValues` | boolean | `false` | Start a run of a folder or the whole project with the captured values and cookies that earlier runs saved. Off by default, so that it gives the same result every time and in CI. A file or request that you run by name always starts with them. For one run, use --saved-values or --fresh. |
| `test` | boolean | `false` | Run in Hurl's test mode: a summary per file instead of the last response body, and files run at the same time, as with `parallel`. |
| `toEntry` | integer |  | Stop execution at entry number (1-based) |

### `variables`

Variable definitions

| Key | Type | Default | Description |
|---|---|---|---|
| `files` | array |  | Additional variable files to load (beyond auto-discovered .env files) |
| `inline` | object |  | Inline variable definitions |
| `secrets` | object |  | Secret variables (values hidden in verbose output) |
| `secretsFile` | string |  | Path to secrets file |
| `requiredSecrets` | array |  | Names of secrets this project needs. Values never go in the repo: each user sets them with 'Hurl: Set Secret' (kept in the OS keychain) or as `HURL_SECRET_<name>` environment variables. Hurl redacts them in all output. |

### `auth`

How requests authenticate: a `method` (`basic`, `bearer`, `apiKey`, `oauth2`, `jwt`,
`awsSigv4`, `digest`, `ntlm`, `negotiate`, `mtls`) and its keys, or `"none"`. It can also go
in a profile. See [Auth](../guide/auth.md) for every method and key.

### `reports`

Report generation options

| Key | Type | Default | Description |
|---|---|---|---|
| `html` | string |  | Generate HTML report in this directory |
| `json` | string |  | Generate JSON report in this directory |
| `junit` | string |  | Generate JUnit XML report file path |
| `tap` | string |  | Generate TAP (Test Anything Protocol) report file path |

### `cookies`

Cookie handling options

| Key | Type | Default | Description |
|---|---|---|---|
| `enabled` | boolean | `true` | false turns Hurl's cookie engine off: requests share no cookies and none are kept; input, output and persist are then ignored (--no-cookie-store). |
| `input` | string |  | Read cookies from this file before requests |
| `output` | string |  | Write cookies to this file after requests |
| `persist` | boolean | `true` | Keep cookies in the project's jar (.hurl/cache/cookies.txt) between requests, files and runs, so one login serves every request you send after it. Each profile has a jar of its own, so a session of one environment never reaches another. A run of a folder or the whole project starts without the kept ones (see `run.savedValues`). Ignored when input or output names a file. |

### `files`

File handling options

| Key | Type | Default | Description |
|---|---|---|---|
| `root` | string |  | Root directory for file imports in .hurl files |
| `patterns` | array |  | Glob patterns for input files |

### `netrc`

Netrc authentication options

| Key | Type | Default | Description |
|---|---|---|---|
| `enabled` | boolean | `false` | Use .netrc for authentication |
| `file` | string |  | Custom .netrc file path |
| `optional` | boolean | `false` | Make .netrc optional (don't fail if missing) |

### `scripts`

JavaScript hooks in .hurl/scripts that run for every request. Bind a hook to one request with a `# @before name.js`, `# @after name.js` or `# @onError name.js` comment above it.

| Key | Type | Default | Description |
|---|---|---|---|
| `before` | array |  | Scripts whose exported before() runs before every request, in order. |
| `after` | array |  | Scripts whose exported after() runs after every request, in order. |
| `timeoutMs` | integer | `30000` | Time limit for one hook call, in milliseconds, including files it runs with `hurl.run()`. 30 seconds is enough to log in or poll a slow API, and still stops a script that hangs. |
| `onError` | array |  | Scripts whose exported onError() runs when any request fails. It returns "retry", "skip", "continue" or "abort". Bind one to a request with `# @onError name.js`. |
| `maxRetries` | integer | `2` | How many times onError handlers may run one request again, so a handler that always asks for a retry stops. |
| `maxDepth` | integer | `16` | How deep hurl.run() calls may nest, so a file that runs itself stops. |

### `profiles`

Named profiles for different environments. Each profile can set `variables` (an object),
`auth` (overrides the project's auth), `insecure` (boolean), `retry` (integer) and `mcp` (the agent policy), and is picked from the status bar or with
`--profile`. See [Profiles](../guide/workspaces.md#profiles).

Type: object.

### `history`

Run history in .hurl/history/: the last runs of each file, to compare responses. Never commit it.

| Key | Type | Default | Description |
|---|---|---|---|
| `enabled` | boolean | `true` | Record each run, to compare it with later ones. Git ignores the folder. |
| `maxRuns` | integer | `10` | Runs kept per .hurl file (pinned runs come on top). |
| `maxSizeMb` | number | `50` | Size cap for the whole history, in MB; the oldest unpinned runs go first. |

### `mcp`

What AI agents may do through `hurl-tools mcp`; see [AI agents](../guide/agents.md#what-agents-may-do).
A profile can override it under `profiles.<name>.mcp`.

| Key | Type | Default | Description |
|---|---|---|---|
| `hosts` | array |  | Hosts agent runs may reach, replacing the default (localhost and the hosts of URL-valued variables): `api.example.com`, `api.example.com:8443`, `host:*`, `*.example.com`, `{{host}}`, or `*` for any host. Cloud metadata addresses are never reachable. |
| `mutating` | string | `"confirm"` | Requests that change data: `confirm` asks the person first, `allow` sends them, `deny` never sends them. The default asks, because an agent can misread a task and a deleted record stays deleted. |
| `scripts` | boolean | `true` | Run JavaScript hooks in agent runs. When false, agent runs of files with hooks are refused. |
| `maxBodyBytes` | integer | `65536` | The most of each response body an agent sees; longer bodies are cut. |
| `timeoutSeconds` | integer | `120` | Longest an agent run may take before it is stopped. |

### `sync`

See [API sync](../guide/api-sync.md#sources). Each entry of `sources` has a `name` and either
`from` (a file or URL) or `command`, plus optional `headers`.

API descriptions (OpenAPI 3 or Swagger 2) that `hurl-tools sync` turns into requests and schemas. Run Hurl: Sync API Schemas or `hurl-tools sync` to refresh them; hand edits to generated requests are kept.

| Key | Type | Default | Description |
|---|---|---|---|
| `sources` | array |  | One entry per API description. |
