# Neovim

hurl.nvim brings the same projects to Neovim. It runs on `hurl-tools`, the binary the VS Code
extension uses, so both editors (and the CLI, and CI) read the same `.hurl/` folder and write
the same cache and history. A team can mix editors.

![A run in Neovim: marks on each request, a failed assert as a diagnostic, the response window](../images/nvim-run.jpg)

## Install

Neovim 0.10 or newer. The plugin is the `editors/nvim` folder of the repository; with
lazy.nvim:

```lua
{
  "schroeder247/hurl-tools",
  ft = "hurl",
  config = function(plugin)
    vim.opt.rtp:append(plugin.dir .. "/editors/nvim")
    require("hurl").setup({})
  end,
}
```

Then `:Hurl install` downloads `hurl-tools` (Linux and macOS), or install it as in
[CLI and CI](./cli-ci). `:checkhealth hurl` checks the setup. vim.pack and manual installs are
in the [plugin's README](https://github.com/schroeder247/hurl-tools/tree/main/editors/nvim).

## What works the same as in VS Code

| | VS Code | Neovim |
| --- | --- | --- |
| Send a request, run a file, up to here, a folder, the project | CodeLens, Test Explorer | `<leader>hs`, `hr`, `ht`, `:Hurl run-folder`, `ha` |
| Results on each request | Gutter and Test Explorer | Marks at the end of request lines |
| Failed asserts | Problems | Diagnostics, quickfix for folder runs |
| Response viewer | Tabs: Body, Headers, Request, Asserts, Captures, Timings, Redirects, TLS | The same views in one window (`<Tab>`) |
| Add assert, capture, copy JSONPath from a value | Context menu | `A`, `C`, `yp` in the response window |
| Profiles | Status bar | `<leader>hp`, `require("hurl").statusline()` |
| Secrets | OS keychain | This session only, or `HURL_SECRET_<name>` in your environment |
| History and diffs | Responses view, diff editor | `:Hurl history`, `:Hurl compare` (diff mode) |
| Language server (completion, hover, diagnostics, definitions, formatting) | Yes | Yes, without nvim-lspconfig |
| Debugging | Yes | With nvim-dap; hook breakpoints with a `pwa-node` adapter |
| Sync from OpenAPI, check config, auth, paste cURL, export | Commands | `:Hurl sync`, `check`, `auth`, `paste-curl`, `export` |
| Test Explorer, sidebar, request form, notebooks, pipeline graph | Yes | No (they need a GUI) |

Every command, key and option is in `:help hurl`.
