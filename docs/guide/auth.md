# Auth

Most APIs need credentials. This page shows how to send them today, with each credential
kept in the OS keychain rather than in the repo.

::: info Built-in auth is on the way
An `auth` block in `.hurl/settings.json` is being built: OAuth 2 (client credentials,
password, authorization code with PKCE, device code) with tokens cached and refreshed for
you, plus API keys, set once per workspace, project or profile. See the
[design](../AUTH.md). Until it lands, the patterns below cover the same ground.
:::

## Bearer tokens and API keys

Store the token as a [secret](./variables.md#secrets) and send it as a header:

```jsonc
// .hurl/settings.json
{ "variables": { "requiredSecrets": ["API_KEY"] } }
```

```hurl
GET {{host}}/orders
Authorization: Bearer {{API_KEY}}
# or, for an API key header:
# X-API-Key: {{API_KEY}}
```

To add it to **every** request without repeating the header, use a hook for the project:

```json
{ "scripts": { "before": ["auth.js"] } }
```

```js
// .hurl/scripts/auth.js
request.headers.set("Authorization", `Bearer ${secrets.get("API_KEY")}`);
```

## Log in, then reuse the token

Capture a token from a login request and use it in the next ones:

```hurl
POST {{host}}/oauth/token
[Form]
grant_type: client_credentials
client_id: {{client_id}}
client_secret: {{client_secret}}
HTTP 200
[Captures]
token: jsonpath "$.access_token"

GET {{host}}/orders
Authorization: Bearer {{token}}
HTTP 200
```

**Send** on a later request reuses the token from the last login, so you don't log in each
time. To share one login across files, put it in `_login.hurl` and let a hook run it when
needed, retrying on a `401`:

```js
// .hurl/scripts/relogin.js  (# @onError relogin.js, or scripts.onError for all)
if (event.status === 401 && event.canRetry) {
  retry({ vars: { token: hurl.run("_login.hurl").captures.token } });
}
```

Session cookies need nothing at all: the project keeps a cookie jar
(`.hurl/cache/cookies.txt`), so a login in one file serves the others. Turn that off with
`"cookies": { "persist": false }`.

## Basic auth

```hurl
GET {{host}}/admin
[BasicAuth]
{{user}}: {{password}}
```

or with `user: {{user}}:{{password}}` under the request's `[Options]`.

## Client certificates (mTLS) and custom CAs

```json
{
  "http": {
    "cacert": "certs/corp-ca.pem",
    "cert": "certs/client.pem",
    "key": "certs/client.key"
  }
}
```

Keep private keys out of git: put them in a gitignored folder, or set the paths in a
profile that each person defines locally.

## AWS, NTLM, Negotiate and .netrc

Hurl's libcurl handles these directly. Put them in the request's `[Options]`, where
variables and secrets work:

```hurl
GET https://abc123.execute-api.eu-west-1.amazonaws.com/prod/orders
[Options]
aws-sigv4: aws:amz:eu-west-1:execute-api
user: {{aws_access_key}}:{{aws_secret_key}}
HTTP 200
```

| Method | In `[Options]` | Or for every request, in `.hurl/settings.json` |
|---|---|---|
| AWS Signature V4 | `aws-sigv4:` and `user:` | `"http": { "awsSigv4": "aws:amz:eu-west-1:execute-api" }` |
| NTLM | `ntlm: true` and `user:` | `"http": { "ntlm": true }` |
| Negotiate (Kerberos) | `negotiate: true` | `"http": { "negotiate": true }` |
| `.netrc` | `netrc: true` | `"netrc": { "enabled": true }` |

Settings values are passed to Hurl as they are, so keep credentials in `[Options]` with
`{{secret}}` references rather than in `settings.json`.

## Custom signing

Anything else, such as HMAC request signing, is a `@before` script: it can read the method,
URL, headers and body, compute a signature with `secrets`, and set headers. See
[Scripts and hooks](./scripts.md#change-the-request).
