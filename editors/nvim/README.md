# hurl-tools.nvim

Write, send and test HTTP requests in [Hurl](https://hurl.dev) files from Neovim. It runs on
`hurl-tools`, the binary behind the VS Code extension, so a run in Neovim, in VS Code, in a
terminal and in CI reads the same `.hurl/` project (settings, profiles, `.env` files, secrets,
scripts, auth) and gives the same result.

![A run in Neovim: marks on each request, a failed assert as a diagnostic, the response window](https://raw.githubusercontent.com/schroeder247/hurl-tools/main/docs/images/nvim-run.jpg)

> This is the Neovim plugin of [hurl-tools](https://github.com/schroeder247/hurl-tools).
> `schroeder247/hurl-tools.nvim` is a read-only mirror of its `editors/nvim` folder:
> issues and pull requests go to hurl-tools.

## What you get

- **Send a request, a visual selection of requests, a file, everything up to or from the
  cursor, a folder or the whole project**, or turn on watch mode to run the file on every
  save. Each request line gets a mark (`✓ 200 · 12 ms`, `✗ 500 · 1 assert failed`), failed asserts
  and connection errors become diagnostics, and folder runs fill the quickfix list.
- **A response window** with Body (formatted JSON that keeps the server's key order), Headers,
  Request (every redirect, and the cURL command), Asserts, Captures and Timings. Put the
  cursor on a value and press `A` to pick an assert for it, `C` to capture it, `yp` to copy its
  JSONPath. Press `f` to filter the body with a JSONPath (`$.items[?(@.price > 10)].id`) or,
  when jq is installed, a jq program.
- **Move around requests**: `]r`/`[r`, the text objects `ir`/`ar` (`dar` deletes a request,
  `yir` copies one), and `:Hurl find` to jump to any request of the project (through
  Telescope, fzf-lua, snacks or mini.pick when they replace `vim.ui.select`).
- **Session variables** (`:Hurl var session host http://localhost:3000`) that win over `.env` and
  settings until you remove them, and a **scratch file** per project for quick tries.
- **Profiles** (dev, staging, …) per project, shown in your statusline, and **secrets** kept for
  the session only, passed to Hurl so it redacts them.
- **History and diffs**: open an earlier run, or diff a response with an earlier one in
  Neovim's diff mode.
- **The language server**, with no nvim-lspconfig: completion of methods, headers, sections,
  queries, predicates, filters, variables and JSONPath from cached responses, hovers that
  say where a variable comes from, diagnostics, go to definition, references, symbols,
  formatting, semantic highlighting and quick fixes (`gra`:
  a misspelled `{{variable}}`, an older filter name). It serves `.hurl/.env` files too.
- **Debugging** with nvim-dap: breakpoints (with conditions) on requests and asserts, step
  request by request or into one, filter by filter, change a request before it is sent, and
  Hurl in the REPL.
- **Project commands**: create a project, generate requests from OpenAPI, check the
  configuration, sign in (OAuth 2 and more), paste cURL as Hurl, export as JSON or HTML.
- **Script hooks**: `:Hurl hook` adds a JavaScript hook to a request and writes the script
  API's types, so ts_ls or vtsls complete `request`, `response`, `vars`, `expect`, ….
  `:Hurl send` in a script tries it on the last request; what fails is marked on the script's
  line, and what it logs shows with the response.
- `:checkhealth hurl`, and the VS Code extension's snippets for LuaSnip.

## Learn it

| | |
| --- | --- |
| `:Tutor hurl` | Ten hands-on minutes, inside Neovim |
| `:help hurl-tutorial` | The manual, from a first request to script hooks and CI |
| `:help hurl` | The reference: commands, keys, options, Lua, recipes, troubleshooting |
| `:help hurl-project` | Projects, variables, secrets, auth, scripts, OpenAPI |
| `:help hurl-language` | Every section, query, filter, predicate and option of Hurl, such as `:help hurl-filter-regex` |
| `:help hurl-settings` | Every key of `.hurl/settings.json` |
| [The guide](https://schroeder247.github.io/hurl-tools/neovim/first-request) | The same with pictures, on the web |

## Install

You need Neovim 0.10 or newer. No `setup()` call is needed: options can go in `vim.g.hurl`
(or `setup(opts)`, as you like).

**lazy.nvim**

```lua
{ "schroeder247/hurl-tools.nvim", ft = "hurl", cmd = "Hurl", opts = {} }
```

**vim.pack** (Neovim 0.12)

```lua
vim.pack.add({ "https://github.com/schroeder247/hurl-tools.nvim" })
```

**mini.deps, packer, paq, or by hand**: add `schroeder247/hurl-tools.nvim` the usual way, or
clone it into `~/.local/share/nvim/site/pack/hurl/start/`.

Releases are tagged on the mirror with hurl-tools' versions (`version = "*"` in lazy.nvim
follows them).

Then get `hurl-tools` (Hurl 8 is built in, nothing else to install):

- `:Hurl install` downloads the newest release into Neovim's data folder (Linux and macOS,
  checked against the release's checksums), or
- `curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash`
  puts it in `~/.local/bin`, or
- download it from [Releases](https://github.com/schroeder247/hurl-tools/releases) (Windows
  too) and put it on your `PATH`.

If you have the VS Code extension, its bundled binary is found too. `:checkhealth hurl` shows
what was found.

Optional: [nvim-dap](https://github.com/mfussenegger/nvim-dap) for debugging,
[LuaSnip](https://github.com/L3MON4D3/LuaSnip) for snippets, and a tree-sitter parser
(`:TSInstall hurl` with nvim-treesitter). Without a parser, the plugin's own syntax file colors
`.hurl` files.

## Sixty seconds

```vim
:Hurl init                " a .hurl/ project: asks for the base URL and a first request file
:Hurl new users           " another file, starting with GET {{host}}/users
```

Put the cursor on a request and press `<CR>` to send it, and `.` to send it again. The
response opens beside the file; `1`…`6` or `<Tab>` switch views. Press `<LocalLeader>r` to run
the whole file, `<LocalLeader>p` to pick a
profile.

## Keys

Keys are buffer-local, under `<LocalLeader>` (`\` unless you set `maplocalleader`), the
key Vim keeps for filetype plugins: nothing lands on your `<Leader>` keys (gitsigns' and
kickstart's `<leader>hs` keeps staging hunks). The keys that send and run requests repeat
with `.`.

| Key | Does |
| --- | --- |
| `<CR>`, `<LocalLeader>s` | Send the request under the cursor; in Visual mode, every request selected |
| `<LocalLeader>r` / `t` / `e` | Run the file / up to the cursor / from the cursor to the end |
| `<LocalLeader>a` | Run the project (`files.patterns`) |
| `<LocalLeader>l` / `x` | Rerun the last run / stop running requests |
| `<LocalLeader>w` | Watch: run the file when it, or a script or `.env` file it uses, is saved (again: stop) |
| `<LocalLeader>o` | Show the response of the request under the cursor (again: hide it) |
| `<LocalLeader>p` | Pick the project's profile |
| `<LocalLeader>g` | Find a request in the project |
| `<LocalLeader>T` | The tests panel: every request of the project with its last result |
| `<LocalLeader>L` | The run log: Hurl's output and what scripts logged, for every run |
| `<LocalLeader>v` | The variables panel: every value, where it comes from and what it overrides |
| `<LocalLeader>,` | The settings panel: every setting of the project and where its value comes from |
| `gd` | Go to where a `{{variable}}` is set, or to a hook's script |
| `<LocalLeader>c` | Copy the request as cURL |
| `<LocalLeader>d` | Debug up to the request under the cursor |
| `<LocalLeader>h` | Open an earlier run |
| `<LocalLeader>f` | Format the file |
| `]r` / `[r` | Next / previous request (with a count) |
| `ir` / `ar` | Text objects: the request / with its comments and the blank lines after (`dar`, `yir`, `var`) |
| `gO` | The file's requests, with results, in the location list |
| `zM`, `zR`, `za` | Folds: one per request, one per section inside it |

In the response window:

| Key | Does |
| --- | --- |
| `1`…`6`, `<Tab>`/`<S-Tab>` | Body, Headers, Request, Asserts, Captures, Timings |
| `]r` / `[r` | The next / previous request's result |
| `<CR>`, `gd` | Go to the request in its file |
| `f` / `F` | Filter the body (JSONPath, or jq) / clear the filter |
| `yp` / `yv` | Copy the JSONPath / the value under the cursor |
| `A` / `C` | Pick an assert for the value, header or cookie and add it / capture it |
| `R`, `D`, `S`, `E` | Send again, compare with an earlier run, save the body, open it in a buffer |
| `q`, `g?` | Close, help |

Every action also has a `<Plug>(hurl-…)` mapping (`:help hurl-mappings`) for keys of your own.

## Commands

`:Hurl` alone lists them all. The main ones:

| Command | Does |
| --- | --- |
| `:[range]Hurl send`, `run [file]`, `run-to`, `run-from`, `run-folder [dir]`, `run-all`, `rerun [failed]`, `cancel` | Run requests |
| `:Hurl watch` | Run the file when it, or a script or `.env` file it uses, is saved (again: stop) |
| `:Hurl tests` | Every file and request of the project with its last result, to run from |
| `:Hurl problems` | Every failure and error of the last results, in the quickfix list |
| `:Hurl find [text]`, `scratch` | Jump to any request of the project; the project's scratch file |
| `:Hurl hook [after\|before\|onError] [script]` | Add a script hook to the request under the cursor (and the script's types for ts_ls/vtsls) |
| `:Hurl var set [name] [value]` | Change a variable where it is stored (`.env`, settings or profile), or add one |
| `:Hurl var session\|remove\|list [name] [value]` | Variables for this session (win over `.env` and settings) |
| `:Hurl variables` | See and edit every variable of the project, where its value comes from and what it overrides |
| `:Hurl settings [key=value]` | Every setting of `.hurl/settings.json`, with where its value comes from, to change them; with `key=value`, `key!`, `key&` or `key+=item`, change one as `:set` does |
| `:Hurl steps` | Every step of the last run: what was written, what scripts put in, and which line did it |
| `:Hurl cookies` | The cookies kept between runs, with what set each one: change, add and delete them |
| `:Hurl response [view]`, `log [clear]` | The response window; the log of every run, as it happens |
| `:Hurl profile [name\|none]` | The project's profile |
| `:Hurl secret set\|remove\|list [name]` | Secrets for this session |
| `:Hurl history`, `compare`, `trace`, `clear-history [all]` | Earlier runs |
| `:Hurl debug`, `debug-to` | Debug with nvim-dap |
| `:Hurl init [dir]`, `new [name]` | A project, a request file |
| `:Hurl sync [openapi file or URL]` | Requests and schemas from OpenAPI (shows the plan first) |
| `:Hurl check` | Problems in `.hurl/` configuration, to the quickfix list |
| `:Hurl auth status\|login\|refresh\|logout\|claims` | The project's auth |
| `:[range]Hurl paste-curl [register]`, `copy-curl` | cURL in and out |
| `:Hurl export json\|html` | Hurl's JSON model of the file, or highlighted HTML |
| `:Hurl install [version]`, `health`, `format`, `restart-lsp` | Setup |

Each one is described in `:help hurl-commands`.

## Configuration

All optional; the defaults. Set them in `vim.g.hurl` before the plugin loads (a table, or a
function that returns one), or pass them to `setup()` (lazy.nvim's `opts`):

```lua
vim.g.hurl = {
  cmd = nil,              -- path to hurl-tools (nil: PATH, :Hurl install's folder, VS Code's)
  lsp = true,
  lsp_opts = {},          -- merged into vim.lsp.start's config (on_attach, capabilities, ...)
  dap = true,
  format_on_save = false,
  treesitter = true,
  mappings = { send = { "<CR>", "<LocalLeader>s" }, run_file = "<LocalLeader>r" }, -- ... or false
  folds = true,           -- a fold per request (and per section)
  codelens = false,       -- the server's ▶ Run / Debug lenses above requests
  completion = true,      -- suggestions as you type (0.11+), unless nvim-cmp/blink.cmp is loaded
  results = { virtual_text = true, diagnostics = true, from_cache = true },
  response = { position = "auto", open_on_run = true, stay = true },
  prompt_secrets = true,
  ui = "float", -- choices and prompts in popups at the cursor; "vim" uses vim.ui instead
}
```

Colors: the plugin's highlight groups (`HurlPass`, `HurlFail`, `HurlSkipped`, …) link to
standard groups, so set any of them to restyle it (`:help hurl-highlights`). Runs fire
`User HurlRunPre` and `User HurlRunPost` autocommands with the results (`:help hurl-events`).

Statusline: `require("hurl").statusline()` gives `Hurl: dev`, `(watch)` in watch mode, and a
spinner while requests run. With lualine:

```lua
sections = { lualine_x = { { function() return require("hurl").statusline() end,
  cond = function() return vim.bo.filetype == "hurl" end } } }
```

## How it compares with the VS Code extension

Both run the same language server, debugger and runner, read the same project files and
write the same cache and history, so a team can mix editors. VS Code adds things that need a
GUI: the sidebar, the request form, notebooks and the pipeline graph.
Secrets in VS Code live in the OS keychain; in Neovim they last for the session (or come from
`HURL_SECRET_<name>` in your environment).

## Tests

In the hurl-tools repository:

```bash
cargo build -p hurl-tools-cli
cd editors/nvim
HURL_TOOLS_PATH=$PWD/../../target/debug/hurl-tools nvim --headless -u NONE -S tests/run.lua
```

The tests run a small HTTP server inside the test Neovim, so they need no network. With
`NVIM_DAP=/path/to/nvim-dap`, the debugger is tested too. CI runs them on Neovim 0.10 and the
newest release ([workflow](https://github.com/schroeder247/hurl-tools/blob/main/.github/workflows/nvim.yml)).

## License

Apache-2.0, as the rest of hurl-tools.
