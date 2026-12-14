# A Hurl project is a folder with `.hurl/`

```
my-api/                 (or my-repo/api-tests/)
├── .hurl/
│   ├── settings.json   profiles, options, required secret names
│   ├── .env            shared variables (committed)
│   ├── .env.local      your overrides (ignored by git)
│   └── .gitignore      keeps per-user files out of git
└── users.hurl
```

Everything in `.hurl/` except your local files is meant to be committed, so anyone who clones
the repo and installs the extension can run the same requests. Nothing else needs installing:
Hurl is built into the extension.

A repo can hold several Hurl projects; each `.hurl` file uses the nearest `.hurl/` folder above it.
