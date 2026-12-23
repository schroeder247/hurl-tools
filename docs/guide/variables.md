# Variables and secrets

Use `{{name}}` anywhere in a request: the URL, headers, bodies, asserts. This page covers
where values come from, which one wins, and how to keep secrets out of git.

## Where variables come from

| Source | Where | Committed? | Good for |
|---|---|---|---|
| `settings.json` | `"variables": { "inline": { ... } }` | yes | Shared defaults, such as `host` |
| `.env` | `.hurl/.env` | yes | Shared values in dotenv form |
| `.env.local` | `.hurl/.env.local` | no | Your own overrides |
| `.env.<name>` | `.hurl/.env.staging`, selected with `HURL_ENV=staging` | your choice | Environment files you'd rather keep apart |
| Profiles | `"profiles": { "dev": { "variables": { ... } } }` | yes | Switching environments from the status bar |
| Secrets | OS keychain, or `HURL_SECRET_<name>` | never | Tokens, passwords, API keys |
| Environment | `HURL_VARIABLE_<name>` | | Values from the shell or CI |
| Captures | `[Captures]` in an earlier request | | Values from responses |
| Scripts | `vars.set(...)` in a [hook](./scripts.md) | | Computed values |

`.env` files use plain `name=value` lines. Only the `.env` files inside `.hurl/` are read, so
an app's own `.env` is never touched.

```dotenv
# .hurl/.env
host=https://api.example.com
region=eu
```

A value that is a plain number (`42`) is one in Hurl too. Text that would change as a number,
such as `007` or `1.10`, stays text.

## Precedence

From lowest to highest; a later source overrides an earlier one:

1. `HURL_VARIABLE_<name>` environment variables.
2. Each [level](./workspaces.md), from the workspace down to the file's project. In each
   level: `.env`, then `.env.local`, then `.env.<HURL_ENV>`, then the files that
   `variables.files` in its `settings.json` names, then the variables in `settings.json`
   itself. A project's own `variables.files` replaces the workspace's list.
3. The active profile.
4. `--variable name=value` on the command line, a debug configuration's `variables`, and
   `:Hurl var session` in Neovim.
5. Secrets.
6. Captures and `vars.set()` from earlier requests in the same run.

So the nearest level wins: a project's `.env` overrides a value the workspace's
`settings.json` sets.

Captures kept from an earlier run with the same profile
([below](#values-from-other-files-and-earlier-runs)) win over the project's `.env` files and the
workspace's variables, and lose to the project's own `settings.json` and the files it names. A run,
the debugger and the editor all use this order.

Hover any `{{name}}` to see its value and where it came from. The **Variables & Profiles**
view in the sidebar lists every value by level, and you can add, edit, rename or delete
them there. **Copy {{name}}** copies a reference to paste into a request.

## The variable editor

**Hurl: Edit Variables** (also the pencil on the **Variables & Profiles** view) opens every
variable a project sees in one tab. Each is under the place its value comes from, with the
values it overrides, and the ones other profiles would give it, right below.

![The variable editor with the staging profile active](../images/variable-editor.jpg)

Change a value and press Enter, or leave the field: it saves **where that value is
stored**. Only that value changes, so comments and formatting stay. Escape puts the old
value back, and **Undo** at the top takes back your changes to files, newest first.

| Value from | In the editor |
|---|---|
| `.env` files and `settings.json`, at any level | Edit, rename, delete |
| Profiles | Edit, rename, delete, whether or not the profile is active |
| Secrets | Type a new value to set or replace it. It goes to the keychain, or to `settings.json` or the secrets file if that is where the secret already is. Values are never shown |
| Environment (`HURL_VARIABLE_*`, `HURL_SECRET_*`) | Read-only: change it in your OS or shell, then restart VS Code |
| Captured values | Read-only, but you can delete them |
| `[Options]` and `[Captures]` in `.hurl` files | Read-only: the file name opens the request |

- **Add Variable** asks for a name, a value and where to save it: a level's `.env`,
  `.env.local` or `settings.json`, a profile, or the keychain.
- **+** on an inherited value or one from the environment gives this project its own value.
- The file name beside a value opens the file at that line.
- **Project** and **Profile** at the top switch what the page shows. The profile is the
  one runs use, as in the status bar.
- A file with unsaved changes in an editor, or a `settings.json` with a syntax error, is
  not written to. The page says so.

## Values from other files and earlier runs

What one file captures, the next one can use as `{{name}}`. So can what a script sets with
`vars.set()` or `vars.persist()`.

```hurl
# 1-login.hurl
POST {{host}}/login
HTTP 200
[Captures]
token: jsonpath "$.token"
```

```hurl
# 2-orders.hurl
GET {{host}}/orders
Authorization: Bearer {{token}}
```

- **In one run**, values go from each file to the files after it: `hurl-tools run`, a folder,
  CI and Test Explorer alike. A folder runs in the order of the file names, so number them or
  name the files in order. Files that use each other's captures run one after another, also with
  `"parallel": true`.
- **Between runs**, `.hurl/.env.cache` keeps captured values, so you can log in once and then send
  any other request or file on its own. A run of a folder or the whole project starts without them,
  so it gives [the same result every time](../reference/defaults.md#values-from-earlier-runs). Values that span several lines are for the current run only.
- **What a script sets** with `vars.set()` lasts for the run. `vars.persist()` keeps a value for good. The editors keep both between sends, and so does
  `hurl-tools run --cache-captures`.
- **A capture marked `redact`** reaches the files after it, but is never saved.
- `settings.json`, the profile, `--variable` and secrets win over a value from another file.
- **Each project keeps its own values.** In a workspace with several projects, a script gets what
  another one has with `steps.from("../auth/login.hurl")`.

If a run lacks a value, it says which file captures it. Scripts can also read whole responses of
other files: see [Read other requests](./scripts.md#read-other-requests).

**Each profile keeps its own captures and cookies.** A token or session from `dev` is never
sent to `staging`: after you switch, send the login once with the new profile. A run that lacks
a value says which profile has it. `steps` in scripts follows the same rule: it holds earlier results of the
current profile only.

| Runs with | Captures | Cookies |
|---|---|---|
| No profile | `.hurl/.env.cache` | `.hurl/cache/cookies.txt` |
| Profile `dev` | `.hurl/.env.cache.dev` | `.hurl/cache/cookies.dev.txt` |

The **Variables & Profiles** view lists the captures as **Captured values**, with a button to
clear each, and the **Cookies** view shows the cookies of the profile you have selected.
Renaming a profile in the sidebar keeps both, and deleting one deletes them. Git ignores these
files: a run adds them to `.hurl/.gitignore` when no rule covers them yet.

## Secrets

Secrets never go in the repo. A project lists the names it needs, and each person stores
their own values in the OS keychain.

1. Name them in `.hurl/settings.json`:

   ```json
   { "variables": { "requiredSecrets": ["API_KEY", "password"] } }
   ```

2. Use them like any variable:

   ```hurl
   GET {{host}}/orders
   Authorization: Bearer {{API_KEY}}
   ```

3. Each person runs **Hurl: Set Secret...** once per secret. The value is stored in the OS
   keychain (macOS Keychain, Windows Credential Manager, libsecret on Linux) for that
   project. **Hurl: Remove Secret...** deletes it. On Linux with no keyring (WSL,
   containers), see [Troubleshooting](./troubleshooting.md#set-secret-says-an-os-keyring-couldn-t-be-identified).

Hurl treats them as secrets: values are replaced with `***` in responses, logs, reports,
traces and history. When you open a file of a project with a required secret you haven't
set, VS Code offers **Set Secrets** right away.

**In CI**, set `HURL_SECRET_<name>` as a masked CI variable, for example
`HURL_SECRET_API_KEY`. **Hurl: Add CI Workflow...** wires them up for you: see
[CLI and CI](./cli-ci.md).

::: warning
Don't put a secret in `.env` or `settings.json`, even temporarily: both are committed. Use
`.env.local` only for values that are private to you but not sensitive, since it is a
plain file on disk.
:::

::: tip In Neovim
`K` on a `{{variable}}` shows its value and source, and `:Hurl var session host http://localhost:3000`
changes one for this session. The first run asks for secrets that aren't set, and keeps them until
you quit; `HURL_SECRET_<name>` in your environment sets one for good. More in
[Projects, profiles and secrets](../neovim/projects.md).
:::

## Values a script saves

A hook can persist a value for future runs with `vars.persist(name, value)`, which writes
`.hurl/.env`, or `vars.persist(name, value, { local: true })` for `.hurl/.env.local`. It can
store a secret with `secrets.set(name, value)`: in the keychain when run from VS Code, for
that run only from a terminal or CI. See [Scripts and hooks](./scripts.md).
