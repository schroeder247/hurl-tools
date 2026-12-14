# Keep secrets out of git

Name the secrets your project needs in `.hurl/settings.json`:

```json
{ "variables": { "requiredSecrets": ["API_KEY"] } }
```

Use them like any variable: `Authorization: Bearer {{API_KEY}}`.

Each person runs **Hurl: Set Secret** once. The value is stored in the OS keychain for that
project, never in the repo, and Hurl redacts it in responses, logs and reports. In CI, set
`HURL_SECRET_API_KEY` instead.
