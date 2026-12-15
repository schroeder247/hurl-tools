# Auth methods (design)

Status: planned. Building starts after the workspaces work (see [CONTROL-FLOW.md](CONTROL-FLOW.md)).

## Goal

Authentication is set up once, can be inherited, and works the same in VS Code, the CLI
and CI. Credentials live in the keychain, never in files. Tokens refresh on their own,
and values are masked in every output.

## Where auth is configured

An `auth` block in `.hurl/settings.json` sets the method. It can appear at the
**workspace**, **project** or **profile** level, and the nearest level wins, like
variables. A request can still override it with its own headers or `[BasicAuth]`, or turn
it off with `# @auth none`.

```json
{
  "auth": {
    "method": "oauth2",
    "flow": "clientCredentials",
    "tokenUrl": "{{auth_host}}/oauth/token",
    "clientId": "{{client_id}}",
    "clientSecret": { "secret": "client_secret" },
    "scopes": ["orders:read"],
    "apply": { "header": "Authorization", "format": "Bearer {token}" }
  },
  "profiles": {
    "prod": { "auth": { "clientId": "{{prod_client_id}}" } }
  }
}
```

`{ "secret": "name" }` reads the value from the keychain: `HURL_SECRET_<name>` in CI.

## Methods

| Method | How the binary sends it |
|---|---|
| Basic | Hurl's `--user`, the same as `[BasicAuth]` |
| Bearer | an `Authorization: Bearer …` header, as a Hurl secret |
| API key | a header or query parameter, with a configurable name |
| OAuth 2: client credentials, password | the binary fetches the token and caches it in `.hurl/cache/auth/` (gitignored) until shortly before it expires |
| OAuth 2: authorization code + PKCE | VS Code opens the browser, and its URI handler (`vscode://schroeder247.hurl/auth`) or a loopback port receives the code. The CLI prints the URL and listens on loopback. |
| OAuth 2: device code | the code and URL are shown in a notification, or printed by the CLI, while the binary polls |
| Refresh | the refresh token is used automatically before a request whose token has expired |
| AWS SigV4 | Hurl's `--aws-sigv4`, with keys from secrets or the AWS environment |
| Digest, NTLM, Negotiate | Hurl/curl's `--digest`, `--ntlm` and `--negotiate` |
| mTLS | client certificate and key from settings or the keychain (Hurl's `--cert`/`--key`) |
| JWT | signed in the binary from a key secret with set claims (`iss`, `sub`, `aud`, expiry) |
| Custom | a `@before` hook that sets headers, with `ctx.auth` helpers to read and store tokens |

The Rust binary owns all of it: getting tokens, caching and refreshing them, and putting
them on requests. Tokens are passed to Hurl as secrets, so Hurl masks them in reports,
logs, traces and printed output.

## From OpenAPI

`hurl-tools sync` reads `securitySchemes` and the security requirements of each
operation:

- It proposes an `auth` block for the project. Endpoints and scopes are filled in, and
  credentials are left as secret names.
- Operations with no security get `# @auth none`.
- Operations that need extra scopes get a comment.

## In VS Code

- **Sidebar**: an Auth node for each level. It shows the method, where it comes from (its
  level) and the token state (valid until…, expired, or not signed in).
- **Commands**: Sign In, Refresh Token, Clear Token, Show Token Claims (decoded JWT,
  masked) and Configure Auth… (a quick-pick wizard).
- **Status bar**: the active profile and its auth state, with a warning colour when the
  token has expired.
- **Hovers**: on `{{token}}` they show the source and expiry, never the value.

## Tests

- Local mock providers in CI: an OAuth 2 server (client credentials, password, PKCE,
  device code, refresh), a SigV4-checking server, a Digest server and an mTLS server.
- A test that tokens never appear unmasked in output, reports, traces, the cache or
  history.
- The reference workspace uses several methods across its projects.
