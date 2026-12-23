# Neovim

hurl-tools.nvim brings the same projects to Neovim. It runs on `hurl-tools`, the binary the VS Code
extension uses, so both editors (and the CLI, and CI) read the same `.hurl/` folder and write
the same cache and history. A team can mix editors.

![A run in Neovim: marks on each request, a failed assert as a diagnostic, the response window](../images/nvim-run.jpg)

## Where to start

| | |
|---|---|
| New to Hurl or the plugin | [Your first request in Neovim](../neovim/first-request.md), or `:Tutor hurl` for the same steps inside Neovim |
| Everyday use | [Running, moving and editing](../neovim/running.md), [Responses, filters and history](../neovim/responses.md), [Projects, profiles and secrets](../neovim/projects.md) |
| Going further | [Debugging](../neovim/debugging.md), [Make it yours](../neovim/customize.md) |
| Looking something up | [Neovim reference](../neovim/reference.md), or `:help hurl` |

`:help hurl-tutorial` is a manual to read from start to finish, and `:help hurl-language` has
every Hurl keyword, offline.

## Install

Neovim 0.10 or newer. Install [hurl-tools.nvim](https://github.com/schroeder247/hurl-tools.nvim)
with your plugin manager; with lazy.nvim:

```lua
{ "schroeder247/hurl-tools.nvim", ft = "hurl", cmd = "Hurl", opts = {} }
```

Then `:Hurl install` downloads `hurl-tools` (Linux and macOS), or install it as in
[CLI and CI](./cli-ci.md). `:checkhealth hurl` checks the setup. Other plugin managers are in
[Your first request](../neovim/first-request.md#install). The plugin's code lives in
`editors/nvim` of this repository; hurl-tools.nvim is its read-only mirror, tagged with each
release.

## What works the same as in VS Code

| | VS Code | Neovim |
| --- | --- | --- |
| Send a request, run a file, up to here, a folder, the project | CodeLens, Test Explorer | `<CR>` (and `.` to repeat), `<LocalLeader>r`, `t`, `:Hurl run-folder`, `<LocalLeader>a`; code lenses with `codelens = true` |
| Run a selection of requests, from here to the end, on every save | Test Explorer | `<CR>` in Visual mode, `<LocalLeader>e`, `:Hurl watch` |
| Go to any request of the project | Requests view | `:Hurl find` (`<LocalLeader>g`), `]r`/`[r`, text objects `ir`/`ar`, `gO`, a fold per request |
| Filter a JSON body | Response filter | `f` in the response window: JSONPath, or jq when installed |
| Results on each request | Gutter | Marks at the end of request lines |
| Every request of the project with its result | Test Explorer | `:Hurl tests` (`<LocalLeader>T`) |
| Failed asserts | Problems | Diagnostics, quickfix for folder runs |
| Response viewer | Tabs: Body, Headers, Request, Asserts, Captures, Timings, Redirects, TLS | The same views in one window (`<Tab>`) |
| Add assert, capture, copy JSONPath from a value | Context menu | `A`, `C`, `yp` in the response window |
| Profiles | Status bar | `<LocalLeader>p`, `require("hurl").statusline()` |
| Secrets | OS keychain | This session only, or `HURL_SECRET_<name>` in your environment |
| Override a variable for a while | Variables view | `:Hurl var session name value` |
| History and diffs | Responses view, diff editor | `:Hurl history`, `:Hurl compare` (diff mode) |
| Language server (completion, hover, diagnostics, definitions, formatting) | Yes | Yes, without nvim-lspconfig |
| Debugging | Yes | With nvim-dap, stepping inside requests and Hurl in its REPL included; hook breakpoints with a `pwa-node` adapter |
| Add a script hook, completion in scripts | Add Script Hook, built-in JavaScript service | `:Hurl hook`; ts_ls or vtsls read the generated `.hurl/types/` |
| Colors, events | Themes | Highlight groups `HurlPass`, `HurlFail`, …; `User HurlRunPre` / `HurlRunPost` |
| Sync from OpenAPI, check config, auth, paste cURL, export | Commands | `:Hurl sync`, `check`, `auth`, `paste-curl`, `export` |
| Sidebar, request form, notebooks, pipeline graph | Yes | No (they need a GUI) |

Keys are buffer-local under `<LocalLeader>` (`\` by default), so they leave your `<Leader>`
keys alone. Every command, key and option is in `:help hurl`.
