# Start a project

A project is any folder with a `.hurl/` folder in it:

```
my-api/
├── .hurl/
│   ├── settings.json
│   ├── .env
│   └── .env.local
└── users.hurl
```

| File | Holds | Git |
|---|---|---|
| `settings.json` | profiles, auth, options | ✓ |
| `.env` | shared variables | ✓ |
| `.env.local` | your own overrides | ✗ |

Use it as a whole repo for API tests, or as a subfolder
(`api-tests/`) of the app it tests. Each `.hurl` file uses the
nearest `.hurl/` above it.

Hurl is built in: anyone who clones the repo and has the
extension can run everything. Nothing else to install.
