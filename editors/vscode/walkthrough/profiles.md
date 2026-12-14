# Switch environments with profiles

```json
{
  "variables": { "inline": { "host": "https://api.example.com" } },
  "profiles": {
    "dev": { "variables": { "host": "http://localhost:3000" }, "insecure": true },
    "staging": { "variables": { "host": "https://staging.example.com" } }
  }
}
```

Pick the active profile from the status bar. Each project remembers its own choice, and
Send, tests, notebooks and debugging all use it.
