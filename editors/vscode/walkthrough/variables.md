# Variables, profiles, secrets

**Variables** live in `.hurl/settings.json` or `.hurl/.env`.
Use them anywhere as `{{host}}`, and hover one to see its value
and where it comes from. **Edit Variables** shows them all in
one tab and saves each where it is stored.

**Profiles** switch environments. In `settings.json`:

```json
"profiles": {
  "dev":  { "variables": { "host": "…" } },
  "prod": { "variables": { "host": "…" } }
}
```

Pick one in the status bar: Send, tests and debugging use it.

**Secrets** stay out of git. Name them in `settings.json`:

```json
"variables": { "requiredSecrets": ["API_KEY"] }
```

Each person runs **Set Secret** once. The value goes to the OS
keychain and is redacted in all output. CI sets
`HURL_SECRET_API_KEY` instead.

**Auth** (OAuth 2, API key, bearer, Basic and more): run
**Configure Auth**, and every request is signed for you.
