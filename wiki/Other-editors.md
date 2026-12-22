VS Code gets the full experience. Everything underneath it (the language server, the debug
adapter and the runner) is one binary, `hurl-tools`, so other editors and plain terminals
get the same completions, diagnostics, runs and reports.

## The CLI on its own

`hurl-tools` runs your projects exactly as the editor does: same settings, profiles, `.env`
files, secrets, scripts and reports. Hurl 8.1 is built in, so nothing else is needed.

Install it (Windows has a `.zip` on the
[release page](https://github.com/schroeder247/hurl-tools/releases)):

```bash
# macOS and Linux: installs to ~/.local/bin (set HURL_TOOLS_INSTALL_DIR to change it)
curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash

# Homebrew
brew install schroeder247/tap/hurl-tools
```

VS Code's own terminal has the extension's `hurl-tools` on its `PATH` already
(`hurl.terminal.addToPath`). Or [build it from source](Building-from-source).

Then:

```bash
hurl-tools init api-tests -u https://api.example.com   # a new project
hurl-tools run                                         # every file in files.patterns
hurl-tools run -p staging users.hurl                   # one file, with a profile
hurl-tools --help                                      # everything else
```

All commands and options: [CLI and CI](https://schroeder247.github.io/hurl-tools/guide/cli-ci)
in the guide.

## Neovim

[hurl-tools.nvim](https://github.com/schroeder247/hurl-tools.nvim)
(`{ "schroeder247/hurl-tools.nvim", ft = "hurl", opts = {} }` with lazy.nvim) sends requests,
selections and whole files and shows results inline, has a response window (filter the body,
add asserts and captures from a value), request navigation and a project-wide request finder,
watch mode, profiles, session secrets and variables, history and diffs, the language server,
debugging with nvim-dap and the project commands (sync, check, auth, cURL). Learn it with:

- `:Tutor hurl`, ten hands-on minutes inside Neovim.
- [Your first request in Neovim](https://schroeder247.github.io/hurl-tools/neovim/first-request)
  and the pages after it, up to debugging and customizing.
- `:help hurl-tutorial`, the manual from basic to advanced, and `:help hurl` for the reference.

[Neovim](https://schroeder247.github.io/hurl-tools/guide/neovim) in the guide compares it with
VS Code.

To wire up only the language server and debugger yourself (Neovim 0.11 or newer), point
them at `hurl-tools`:

```lua
-- Language server
vim.lsp.config('hurl', {
  cmd = { 'hurl-tools', 'lsp' },
  filetypes = { 'hurl' },
  root_markers = { '.hurl', '.git' },
})
vim.lsp.enable('hurl')

-- Debugging, with nvim-dap
local dap = require('dap')
dap.adapters.hurl = { type = 'executable', command = 'hurl-tools', args = { 'dap' } }
dap.configurations.hurl = {
  { type = 'hurl', request = 'launch', name = 'Debug Hurl file', program = '${file}' },
}
```

## Any other editor

Any editor with LSP support can run `hurl-tools lsp` (stdio) for `.hurl` files, and any DAP
client can run `hurl-tools dap`. Use the folder containing `.hurl/` (or the repository
root) as the workspace root, so settings, variables and schemas are found.

## AI agents

`hurl-tools mcp` lets agents such as Claude Code, Copilot and Cursor read, check and run
your Hurl projects, limited to the project's hosts and asking before requests that change
data. See [AI agents](https://schroeder247.github.io/hurl-tools/guide/agents).
