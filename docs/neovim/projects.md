# Projects, profiles and secrets in Neovim

A project's settings are the same files in both editors, in the terminal and in CI. The guides
explain them once, for everyone; this page is the Neovim side of each.

## At a glance

| To | In Neovim | The full guide |
|---|---|---|
| Create a project | `:Hurl init [dir]` | [Workspaces and projects](../guide/workspaces) |
| Switch between dev, staging and prod | `<LocalLeader>p` or `:Hurl profile staging` | [Profiles](../guide/workspaces#profiles) |
| See and edit every variable | `<LocalLeader>v` or `:Hurl variables` | [Variables](../guide/variables) |
| Try a value without editing a file | `:Hurl var session host http://localhost:3000` | [Variables](../guide/variables) |
| See, change or delete a cookie | `:Hurl cookies` | [Cookies](../guide/responses#cookies) |
| Set a secret | `:Hurl secret set API_KEY` | [Secrets](../guide/variables#secrets) |
| Sign in | `:Hurl auth login` | [Auth](../guide/auth) |
| Add a script to a request | `:Hurl hook after check.js` | [Scripts and hooks](../guide/scripts) |
| Generate requests from OpenAPI | `:Hurl sync openapi.yaml` | [API sync](../guide/api-sync) |
| See and change every setting | `:Hurl settings` or `<LocalLeader>,` | [Settings](../reference/settings-json) |
| Check the configuration | `:Hurl check` | [Settings](../reference/settings-json) |

## Profiles

`<LocalLeader>p` picks one of the project's profiles. Neovim remembers the choice for each
project, runs use it, and `K` on a variable shows the value it gives. `:Hurl profile none` goes
back to no profile.

Show it in your [statusline](./customize#statusline), so you never send to production by
accident.

## Settings

`:Hurl settings` opens every setting of [`.hurl/settings.json`](../reference/settings-json), with
the value runs use and where it comes from. A `●` marks what is set here, and the line under the
cursor says what the setting does.

![The settings panel: HTTP settings, with a value from the workspace](../images/nvim-settings.jpg)

- `<CR>` changes a setting: it flips `true` and `false`, offers the choices, or asks for the value.
  A list opens in a small buffer, one item per line, that `:w` saves.
- `D` resets it, which removes it from the file.
- `s` picks whose settings to show and change: the project, a level above it, or a profile.
- `o` shows only what is set, and `K` everything about one setting.
- `e` opens `settings.json` at it.

[All its keys](./reference#in-the-settings-panel). One setting is quicker to change from the
command line, which works as `:set` does and completes names and values with `<Tab>`:

| Command | Does |
|---|---|
| `:Hurl settings http.maxTime=30` | Sets it for the project |
| `:Hurl settings http.location!` | Flips `true` and `false` |
| `:Hurl settings http.headers+=X-Trace: 1` | Adds to a list; `-=` removes |
| `:Hurl settings run.retry&` | Resets it |
| `:Hurl settings run.retry?` | Shows the value, where it comes from and what it does |
| `:Hurl settings auth` | Opens the panel at a section |

In `settings.json` itself, completion offers the keys and values, `K` explains them, and mistakes are
marked as you type. If you use `jsonls`, it does this from the file's `$schema`, and the plugin
leaves it to that.

## Values for this session

`:Hurl var session host http://localhost:3000` changes a variable until you quit Neovim or run
`:Hurl var remove host`. It wins over `.env` files, settings and the profile, for runs and in the
debugger. `:Hurl var list` shows what is set.

`:Hurl var set` is the lasting one: it changes the value in the file that stores it.
A secret is the exception. It is never written to a file, only set for this session.

## Every variable, and where it comes from

`<LocalLeader>v` opens a panel with every variable the project sees, grouped by where its value
comes from: this session, the profile, the files, this project, each
[level](../guide/workspaces) above it, and the environment.

![The variables panel: a session value, the dev profile, the project's own values and a missing secret](../images/nvim-variables.jpg)

- The `↳ overrides` lines under a value show the lower levels' values it hides. Values in profiles
  you haven't picked are listed too, marked `in profile`.
- `c` changes a value where it is stored: a line of a `.env` file, or an entry of `settings.json` or
  its profile. The rest of the file stays as it is. `D` deletes it, after asking.
- `a` adds a variable, and asks which level, file or profile it goes to.
- `<CR>` goes to the line that sets a value, and `e` opens the file.
- `s` tries another value for this session only, and `x` removes it.
- The secrets your files use are at the end. `S` sets a missing one.

A value too long for the panel shows in full while the cursor is on it. The panel stays current as
you save files, run requests and switch profiles. Values set in `.hurl` files, such as captures,
are folded; `<CR>` on their heading shows them.
[All its keys](./reference#in-the-variables-panel).

## Cookies

`:Hurl cookies` lists the cookies kept between runs, by domain, with what set each one. `<CR>` goes to
that script line or request, `K` shows every detail, `c` changes the value, `a` adds a cookie and `D`
deletes one. `g?` lists the keys. A change applies from the next run.
Each profile keeps its own cookies: the panel shows those of the profile the project runs with.

## Secrets

Name the secrets a project needs in `.hurl/settings.json`:

```json
{ "variables": { "requiredSecrets": ["API_KEY"] } }
```

A run asks for the ones it uses that aren't set, from every level of the workspace. They are kept in memory until you quit Neovim,
never written to disk, and shown as `***` in responses and logs. `:Hurl secret list` shows which
are set, and `:Hurl secret remove API_KEY` forgets one.

To have one in every session, put it in the environment Neovim starts in, for example from a
password manager:

```bash
HURL_SECRET_API_KEY="$(pass show work/api)" nvim
```

CI uses the same names. VS Code keeps secrets in the system keychain, which Neovim doesn't read.

## Auth

Describe how the project signs in once, in `.hurl/settings.json`, and every request is signed:
see [Auth](../guide/auth) for the methods. Then:

| Command | Does |
|---|---|
| `:Hurl auth login` | Signs in, in a terminal split: the browser opens, or a device code shows |
| `:Hurl auth status` | The method, where it is set, and how long the token lasts |
| `:Hurl auth refresh`, `logout` | Gets a new token, or forgets it |
| `:Hurl auth claims` | What the token says, never the token itself |

## Script hooks

With the cursor in a request, `:Hurl hook after check-order` adds the comment above it and opens
the new script beside it:

```hurl
# @after check-order.js
GET {{host}}/orders/1
HTTP 200
```

```js
// .hurl/scripts/check-order.js
const order = response.json();

test("total adds up", () => {
  const sum = order.items.reduce((n, i) => n + i.price * i.quantity, 0);
  expect(order.total).toBeCloseTo(sum);
});
```

It also writes `.hurl/types/`, which describes `request`, `response`, `vars` and the rest, so a
JavaScript language server completes and checks them. With ts_ls on Neovim 0.11 or newer:

```lua
vim.lsp.config("ts_ls", {
  cmd = { "typescript-language-server", "--stdio" },
  filetypes = { "javascript", "typescript" },
  root_markers = { "jsconfig.json", "tsconfig.json", "package.json" },
})
vim.lsp.enable("ts_ls")
```

### Try a script while you write it

Stay in the script and use `:Hurl send`: it runs the last request again, or the first one that names the
script. The script is saved first, so what runs is what you see. Or turn on watch mode in the
`.hurl` file, and every `:w` in the script runs it.

A failed `test()` or an exception is a diagnostic on the script's line, and `console.log()` shows in
the response's [Log view](./responses#what-was-written-what-was-put-in). From the `.hurl` file, `gd`
anywhere on the `# @after` line opens the script.

[Scripts and hooks](../guide/scripts) has everything a script can do, and
[Loops, retries and skips](../guide/control-flow) how one decides what runs next.

## Requests from OpenAPI

`:Hurl sync` with a file or a URL shows what it would create, asks, and then writes one request
per operation, with schemas that complete the bodies. Run `:Hurl sync` with no argument to
refresh later: requests you edited are kept.
