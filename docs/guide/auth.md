# Auth

Set auth up once, in `.hurl/settings.json`, and every request gets it: in VS Code, in a
terminal and in CI. Credentials live in the OS keychain, tokens are fetched, cached and
refreshed for you, and every token, key and password is masked as `***` in all output.

## Set it up

Run **Hurl: Configure Auth...** and pick a method. The wizard asks for what that method
needs, stores credentials in the keychain, and writes the `auth` block for the project or
for one profile.

Nothing is stored until the last question. A credential gets a new name when another profile or
request already uses the usual one, so theirs stays as it is.

![Configure Auth: pick a method](../images/auth-8-configure.jpg)

Or write it yourself. An OAuth 2 client-credentials setup looks like this:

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

Your requests need no `Authorization` header: the token is added to each one.

### Where credentials come from

| In settings | Read from |
|---|---|
| `"text"` | The value itself. `{{name}}` reads variables and secrets |
| `{ "secret": "name" }` | The keychain (**Hurl: Set Secret**), or `HURL_SECRET_<name>` in CI |
| `{ "env": "NAME" }` | An environment variable |

Never put a real password or client secret as plain text: `settings.json` is committed.

### Workspace, project and profile

An `auth` block can sit at any [level](./workspaces.md), and the nearest one wins, like
variables:

- A profile or lower level with the **same** method changes only the keys it sets, so
  `prod` above swaps just `clientId`.
- One with **another** method replaces the block.
- `"auth": "none"` turns auth off at that level.

## Methods

| `method` | Settings | Sent as |
|---|---|---|
| `basic` | `username`, `password` | Basic auth |
| `bearer` | `token` | `Authorization: Bearer <token>` |
| `apiKey` | `value`, `in` (`header` or `query`), `name` (default `X-API-Key` or `api_key`) | A header or query parameter |
| `oauth2` | `flow` and the fields [below](#oauth-2) | `Authorization: Bearer <token>` |
| `jwt` | `algorithm` (`HS256` default, `HS384`, `HS512`, `RS256`, `RS384`, `RS512`), `secret` (HMAC secret or RSA private key), `claims`, `expiresIn` (seconds, default 300), `keyId` | A JWT signed for each run, with `iat` and `exp` set |
| `awsSigv4` | `region`, `service`; `accessKeyId`, `secretAccessKey`, `sessionToken` (default: the `AWS_*` environment) | AWS Signature V4 |
| `digest`, `ntlm` | `username`, `password` | Digest or NTLM |
| `negotiate` | `username` (optional) | Negotiate (Kerberos) |
| `mtls` | `certificate` | A client certificate only |

**Client certificates** work with any method:
`"certificate": { "cert": "certs/client.pem", "key": { "secret": "client_key" }, "password": … }`.
`cert` and `key` are file paths, or PEM text from a secret.

**Somewhere other than `Authorization`?** `"apply": { "header": "X-Token", "format": "Token {token}" }`
or `"apply": { "query": "access_token" }` moves a bearer, OAuth 2 or JWT token.

### OAuth 2

| `flow` | Needs | Sign-in |
|---|---|---|
| `clientCredentials` (default) | `tokenUrl`, `clientId`, `clientSecret` | None |
| `password` | `tokenUrl`, `clientId`, `username`, `password` | None |
| `authorizationCode` | `authorizationUrl`, `tokenUrl`, `clientId` | In the browser, with PKCE |
| `deviceCode` | `deviceAuthorizationUrl`, `tokenUrl`, `clientId` | A code to enter on another device |
| `refreshToken` | `tokenUrl`, `clientId`, `refreshToken` | None; good for CI |

Optional: `scopes`, `audience`, `clientAuth` (`basic`, the default, or `body`), `pkce`
(default `true`), `tokenParams` and `authParams` for extra parameters such as `resource`
or `prompt`. The authorization-code redirect comes back to
`http://127.0.0.1:<port>/callback` (set `redirectPort` or `redirectUri` to match your app
registration).

Tokens are cached in `.hurl/cache/auth/` (private, never committed), without client secrets
or passwords. A token is reused until a minute before it expires, then refreshed.

## Signing in

Flows with a sign-in (authorization code, device code) never open a browser in the middle
of a run. When a token is needed, the status bar turns to a warning and VS Code offers
**Sign In**:

![Signing in with a device code](../images/auth-2-device-code.jpg)

Once signed in, the status bar shows the method and how long the token has left:

![Signed in: the token's time left in the status bar](../images/auth-3-signed-in.jpg)

The **Variables & Profiles** view has an **Auth** node in each project with the same state
and a context menu for every command:

![The Auth node in the sidebar](../images/auth-7-sidebar.jpg)

| Command | Does |
|---|---|
| Configure Auth... | The setup wizard |
| Sign In | Signs in now (browser or device code) |
| Refresh Token | Gets a new token even if the cached one is valid |
| Sign Out (Clear Token) | Forgets the cached token |
| Show Token Claims | The decoded JWT header and claims in a read-only editor (never the token) |

![Token claims, decoded](../images/auth-4-claims.jpg)

The debugger, Test Explorer and notebooks all use the same auth as a run.

## Per request

A request keeps its own auth when it has one: an `Authorization` header, the API key's
header or query parameter, `[BasicAuth]`, or a header a `@before` hook sets.

To send a request **without** auth, such as a health check or the login endpoint itself:

```hurl
# @auth none
GET {{host}}/health
HTTP 200
```

Where settings can't describe the placement, such as a token in a body field, use
`{{hurl_auth_token}}`. It is a secret, so it's masked too:

```hurl
POST {{host}}/graphql
{ "token": "{{hurl_auth_token}}", "query": "{ me { id } }" }
```

## In a terminal and CI

```bash
hurl-tools auth status   [--profile P] [--json]   # method, where it's set, token state
hurl-tools auth login    [--profile P]            # sign in now (browser or device code)
hurl-tools auth refresh  [--profile P]            # a new token
hurl-tools auth logout   [--profile P]            # forget the cached token
hurl-tools auth claims   [--profile P]            # the token's JWT header and claims
```

In a terminal, `hurl-tools run` signs in on the spot when a flow needs it. In CI, use a flow
without a sign-in (`clientCredentials`, `password`, `refreshToken`, or a static method) and
provide each `{ "secret": "name" }` as `HURL_SECRET_<name>`.

## Other ways

Auth settings cover most APIs. For anything else, such as HMAC request signing, use a
`@before` script: it can read the method, URL, headers and body, sign them with a secret,
and set headers. `hurl.hmac()` and the standard `crypto.subtle` do the signing (see
[Sign a request](./scripts.md#sign-a-request)):

```js
// .hurl/scripts/sign.js  (# @before sign.js above the request)
const timestamp = String(Math.floor(Date.now() / 1000));
request.headers.set("X-Timestamp", timestamp);
request.headers.set("X-Signature",
  hurl.hmac("sha256", secrets.get("API_SECRET"), `${timestamp}.${request.body.text()}`, "base64"));
```

You can also log in with an ordinary request and capture the token:

```hurl
POST {{host}}/login
{ "user": "ada", "password": "{{password}}" }
HTTP 200
[Captures]
token: jsonpath "$.token"
```

For the design and what's still to come (auth from OpenAPI `securitySchemes`, auth helpers
in scripts), see the [auth reference](../AUTH.md).
