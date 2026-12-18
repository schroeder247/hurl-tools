# Auth

Status: built. Basic, Bearer, API key, OAuth 2 (client credentials, password, authorization
code with PKCE, device code, refresh token), JWT, AWS SigV4, Digest, NTLM, Negotiate and
client certificates (mTLS). Still to come: proposing auth from OpenAPI `securitySchemes`
during `hurl-tools sync`, `auth` helpers for hooks, and a VS Code URI handler for the
authorization-code redirect (the loopback redirect works today).

## Goal

Authentication is set up once, can be inherited, and works the same in VS Code, the CLI
and CI. Credentials live in the keychain, never in files. Tokens refresh on their own,
and values are masked in every output.

## Where auth is configured

An `auth` block in `.hurl/settings.json` sets the method. It can appear at the
**workspace**, **project** or **profile** level, and the nearest level wins, like
variables. A nearer level or profile with the **same** method changes keys one by one (a
profile can swap only `clientId`); one with **another** method replaces the block, and
`"auth": "none"` turns auth off there.

```json
{
  "auth": {
    "method": "oauth2",
    "flow": "clientCredentials",
    "tokenUrl": "{{auth_host}}/oauth/token",
    "clientId": "{{client_id}}",
    "clientSecret": { "secret": "client_secret" },
    "scopes": ["orders:read"]
  },
  "profiles": {
    "prod": { "auth": { "clientId": "{{prod_client_id}}" } }
  }
}
```

A credential is one of:

| Shape | Read from |
|---|---|
| `"text"` | the value itself; `{{name}}` reads variables (env files, settings, profile) and secrets |
| `{ "secret": "name" }` | the keychain (Hurl: Set Secret), or `HURL_SECRET_<name>` in CI |
| `{ "env": "NAME" }` | an environment variable |

**On each request.** A request keeps its own `Authorization` header (or the API key's
header or query parameter, or `[BasicAuth]`), also one a `before` hook sets. `# @auth none`
in the comments above a request sends it without auth:

```hurl
# @auth none
GET {{host}}/health
```

Files with such requests run request by request, so each one gets what it asked for;
other files run in one Hurl call with auth on every request.

**Masking.** Every token, key and password is passed to Hurl as a secret, so it shows as
`***` in output, `--verbose`, reports, traces, the results cache, history and copied cURL
commands. The token itself is also a secret variable, `{{hurl_auth_token}}`, for a
placement settings can't describe (a body field, a WebSocket subprotocol).

## Methods

| `method` | Settings | Sent as |
|---|---|---|
| `basic` | `username`, `password` | Hurl's `--user` (a request's own `Authorization` wins) |
| `bearer` | `token` | `Authorization: Bearer <token>` |
| `apiKey` | `value` (or `key`), `in`: `header` (default) or `query`, `name` (default `X-API-Key` / `api_key`) | a header (`apply.format` such as `"Key {token}"`) or a query parameter |
| `oauth2` | `flow` and the fields below | `Authorization: Bearer <token>`, or `apply` |
| `jwt` | `algorithm` (`HS256` default, `HS384`, `HS512`, `RS256`, `RS384`, `RS512`), `secret` (HMAC secret, or RSA private key PEM text or file), `claims`, `expiresIn` (s, default 300), `keyId` | a JWT signed for each run, with `iat` and `exp` set |
| `awsSigv4` | `region`, `service`; `accessKeyId`, `secretAccessKey`, `sessionToken` (default: the `AWS_*` environment) | Hurl's `--aws-sigv4` |
| `digest`, `ntlm` | `username`, `password` | Hurl's `--digest` / `--ntlm` with `--user` |
| `negotiate` | `username` (optional) | Hurl's `--negotiate` |
| `mtls` | `certificate` | the client certificate only |

`certificate: { "cert": …, "key": …, "password": … }` adds a client certificate to any
method. `cert` and `key` are file paths, or PEM text from a secret (written to a private
temporary file for the run).

`apply: { "header": "X-Token", "format": "Token {token}" }` or `apply: { "query":
"access_token" }` moves a bearer, OAuth 2 or JWT token elsewhere.

### OAuth 2

| `flow` | Needs | Sign-in |
|---|---|---|
| `clientCredentials` (default) | `tokenUrl`, `clientId`, `clientSecret` | none |
| `password` | `tokenUrl`, `clientId`, `username`, `password` | none |
| `authorizationCode` | `authorizationUrl`, `tokenUrl`, `clientId` | browser, PKCE S256; the redirect comes to `http://127.0.0.1:<port>/callback` (`redirectPort`, `redirectUri`) |
| `deviceCode` | `deviceAuthorizationUrl`, `tokenUrl`, `clientId` | a code to enter on another device |
| `refreshToken` | `tokenUrl`, `clientId`, `refreshToken` | none (CI: the refresh token is a secret) |

Also: `scopes`, `audience`, `clientAuth` (`basic`, the default, or `body`), `pkce`
(default true), `tokenParams` and `authParams` (extra form or sign-in parameters, such
as `resource` or `prompt`).

Tokens are cached in `.hurl/cache/auth/` under the workspace's top level (private files,
ignored by git), one per provider, client, flow, scopes and user, with no client secret or
password. A token is reused until a minute before it expires, then refreshed with its
refresh token, or fetched again. Runs never open a browser by themselves in an editor or
CI: a run whose flow needs a sign-in stops with "not signed in" and VS Code offers **Sign
In**. In a terminal, a run signs in on the spot.

Only `http(s)` token and sign-in URLs are accepted, a token response is read up to 1 MiB,
and a token with a line break is refused, so a token server can't add headers.

## CLI

```bash
hurl-tools auth status   [--profile P] [--json]   # method, where it is set, token state
hurl-tools auth login    [--profile P] [--json]   # sign in now (browser / device code)
hurl-tools auth refresh  [--profile P]            # new token even if the cached one is valid
hurl-tools auth logout   [--profile P]            # forget the cached token
hurl-tools auth claims   [--profile P]            # the token's JWT header and claims
```

With `--json`, sign-in steps are printed as JSON lines (`{"event":"open","url":…}`,
`{"event":"device","userCode":…,"url":…}`), then `{"event":"result","result":…}` or
`{"event":"error","message":…}`. The token itself is never printed.

## In VS Code

- **Configure Auth…**: a quick-pick wizard for every method. Credentials go to the
  keychain and settings get `{ "secret": "…" }`. It writes the project's `auth` or one
  profile's.
- **Sign In**, **Refresh Token**, **Sign Out (Clear Token)**, **Show Token Claims** (the
  decoded claims in a read-only editor, never the token).
- **Status bar**: beside the profile, the method and how long the token has left, with a
  warning colour when a sign-in is needed.
- **Sidebar**: an Auth node in each project of the Variables view, with the same state and
  a context menu for the commands.
- The debugger uses the same auth as a run.

## Tests

- `hurl-tools-cli/tests/auth_e2e.rs`: a local OAuth 2 provider. Client credentials fetched
  once and cached, password flow refreshed when expired, profiles switching methods, API
  keys in the query, authorization code with PKCE through the loopback redirect, device
  code polling, and no token anywhere in output, the results cache or history.
- `hurl-tools-cli/tests/auth_adversarial.rs`: a hostile token server and settings. Line
  breaks in tokens, login pages and empty tokens, endless responses, absurd expiry
  values, braces in tokens, `file://` token URLs, bad header names, missing secrets, a
  corrupt or unwritable token cache, runs racing for a token, and junk, forged state and
  script injection on the redirect listener.
- `hurl-runner/tests/hooks_e2e.rs`: request-by-request runs (the debugger's path) with
  `# @auth none` and a request's own header.
- The VS Code "every command" suite runs each auth command.
