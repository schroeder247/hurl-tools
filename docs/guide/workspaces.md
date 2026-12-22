# Workspaces, projects and profiles

Real API work rarely fits in one folder with one host. Hurl Tools organizes it in three
levels, and the same words are used everywhere: in the sidebar, Test Explorer, the status
bar, hovers, scripts and these docs.

| Level | What it is | Typically holds |
|---|---|---|
| **Workspace** | The top `.hurl/` folder, usually at the repo root | Shared settings, auth, values every API uses |
| **Project** | A nested `.hurl/` folder, one per API | The API's `host`, schemas, cookies, history |
| **Profile** | A named set of overrides inside `settings.json` | `dev`, `staging`, `prod`, `ci` |

You don't need all three. A single `.hurl/` folder is a project on its own, and it works
exactly the same.

## One project

```text
my-api-tests/
├── .hurl/
│   ├── settings.json
│   └── .env
├── users.hurl
└── orders/
    └── create.hurl
```

Every `.hurl` file uses the nearest `.hurl/` folder above it.

## A workspace with several APIs

```text
platform/                      (git repo)
├── .hurl/                     workspace: shared by everything below
│   ├── settings.json          { "variables": { "inline": { "tenant": "acme" } } }
│   └── .env                   region=eu
└── apis/
    ├── pets/
    │   ├── .hurl/             project "pets"
    │   │   └── .env           host=https://pets.example.com
    │   └── list.hurl
    └── orders/
        ├── .hurl/             project "orders"
        │   └── .env           host=https://orders.example.com
        └── create.hurl
```

`list.hurl` sees `host` from `pets`, and `tenant` and `region` from the workspace.
`create.hurl` sees its own `host` and the same shared values. Neither project has to repeat
anything.

### How inheritance works

- **Levels** are every folder with a `.hurl/` from the repository root (the folder with
  `.git`) down to the file. Your home folder also stops the climb.
- **The nearest level wins**, whatever kind of value it is: a project's `.env` beats the
  workspace's `settings.json`. Within one level, `settings.json` beats `.env`.
- **Settings merge** from the top down, key by key, so a project can override one option
  and keep the rest. Hook lists (`scripts.before`, `after`, `onError`) add up instead:
  the workspace's hooks run first, then the project's.
- **Profiles** from every level are available, and the active one applies on top.
- **Scripts** a project doesn't have are found in the nearest level above, so a shared
  `auth.js` can live in the workspace's `.hurl/scripts/`.
- **A standalone project** sets `"inherit": false` in its `settings.json` to ignore the
  levels above it.

See [Variables and secrets](./variables.md#precedence) for the full order.

**Hurl: Show Workspace Levels** lists the levels the current file sees, and opens any of
them. The **Variables & Profiles** view shows each project's own values first, then
**Inherited from ...** for every level above, with overridden values marked.

### Multi-root workspaces

Each folder of a VS Code multi-root workspace is searched on its own, and every project
in it shows in the sidebar and Test Explorer under its folder. Hurl projects can sit next
to your app's folders without either noticing the other.

## Profiles

Profiles switch environments without editing files. Define them in `.hurl/settings.json`:

```json
{
  "variables": { "inline": { "host": "https://api.example.com" } },
  "profiles": {
    "dev":     { "variables": { "host": "http://localhost:3000" }, "insecure": true },
    "staging": { "variables": { "host": "https://staging.example.com" } },
    "ci":      { "variables": { "host": "http://api:8080" }, "retry": 3 }
  }
}
```

A profile can set `variables`, [`auth`](./auth.md), `insecure` (`true` skips TLS
verification, for local self-signed certificates; `false` turns it back on when the project
skips it), `retry` and [`mcp`](./agents.md). [The settings page](../reference/settings-json.md#change-them-without-the-file)
has a tab for each profile.

**Pick the active profile** from the status bar (**Hurl: default**), or with **Hurl:
Select Profile...**. The list says what each profile changes (`host → http://localhost:3000,
insecure`) and has **Add Profile...**. Each project remembers its own choice. Send, Run, Test Explorer,
notebooks, the debugger and the graph all use it. **Run with profile...** above a file runs
it once with another profile without switching.

![Picking a profile from the status bar](../images/tour-06-profile-picker.jpg)

From the terminal or CI:

```bash
hurl-tools run --profile staging
hurl-tools profiles          # list them
```

::: tip In Neovim
`<LocalLeader>p` or `:Hurl profile staging` picks one, for each project, and your statusline can
show it: see [Projects, profiles and secrets](../neovim/projects.md#profiles).
:::

You can also add, rename and delete profiles from the **Variables & Profiles** view's
context menu. The file is edited in place and stays the source of truth.

## Hurl inside another project

Hurl Tools is built to sit inside an app's repo without getting in the way:

- Only `.env` files **inside** `.hurl/` are Hurl environments. Your app's `.env` is never
  read or changed.
- The extension doesn't start in workspaces that have no `.hurl` files.
- Its tests sit under **Hurl** in the Testing view, next to your language's own.
- Its problems are labelled `hurl` and `Hurl config`.
- `.hurl` files outside any Hurl project (for example fixtures of your app's tests) are not
  treated as requests unless you want them to be: see `hurl.testing.onlyInProjects`,
  `hurl.testing.include` and `hurl.testing.exclude`.
- Every generated change, such as an API sync, can be undone. Your `launch.json`, tasks
  and CI files are only touched when you ask, with **Hurl: Add CI Workflow...**.
