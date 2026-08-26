# hurl.nvim

Neovim plugin for [Hurl](https://hurl.dev) HTTP testing files.

## Features

- **LSP Integration** - Full language server support via hurl-lsp
  - Completions (methods, headers, sections, queries, variables)
  - Hover documentation
  - Diagnostics and error checking
  - Go to definition for variables
  - Formatting via hurlfmt
- **DAP Integration** - Debug adapter for step-through debugging
- **Tree-sitter** - Syntax highlighting, folding, indentation
- **Commands** - Run Hurl files directly from Neovim

## Requirements

Install the hurl-tools binaries:

```bash
# Quick install (Linux/macOS)
curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash

# Or via Homebrew
brew tap schroeder247/tap
brew install hurl-tools
```

### Neovim Dependencies

- [nvim-lspconfig](https://github.com/neovim/nvim-lspconfig) - LSP configuration
- [nvim-dap](https://github.com/mfussenegger/nvim-dap) - Debug adapter (optional)
- [nvim-treesitter](https://github.com/nvim-treesitter/nvim-treesitter) - Syntax highlighting (optional)

## Installation

### lazy.nvim

```lua
{
    "schroeder247/hurl-tools",
    config = function()
        require("hurl").setup({
            -- Options (all optional)
            lsp_path = nil,        -- Path to hurl-lsp (uses PATH by default)
            dap_path = nil,        -- Path to hurl-dap
            runner_path = nil,     -- Path to hurl-runner
            auto_attach = true,    -- Auto-attach LSP to .hurl files
            format_on_save = false, -- Format on save
        })
    end,
    ft = { "hurl" },
}
```

### packer.nvim

```lua
use {
    "schroeder247/hurl-tools",
    config = function()
        require("hurl").setup()
    end,
    ft = { "hurl" },
}
```

### Manual

Clone to your Neovim packages directory:

```bash
git clone https://github.com/schroeder247/hurl-tools ~/.local/share/nvim/site/pack/plugins/start/hurl-tools
```

Add to your `init.lua`:

```lua
require("hurl").setup()
```

## Tree-sitter Grammar

To enable tree-sitter highlighting, add the hurl parser:

```lua
-- In your nvim-treesitter config
require("nvim-treesitter.configs").setup({
    ensure_installed = { "hurl" },
    highlight = { enable = true },
})
```

If the hurl parser isn't available in nvim-treesitter yet, you can add it manually:

```lua
local parser_config = require("nvim-treesitter.parsers").get_parser_configs()
parser_config.hurl = {
    install_info = {
        url = "https://github.com/pfeiferj/tree-sitter-hurl",
        files = { "src/parser.c" },
        branch = "main",
    },
    filetype = "hurl",
}
```

## Usage

### Commands

| Command | Description |
|---------|-------------|
| `:HurlRun [args]` | Run current file with optional arguments |
| `:HurlRunVerbose` | Run with verbose output |
| `:HurlRunProfile <name>` | Run with a specific profile |
| `:HurlFormat` | Format current file |

### Default Keymaps (in .hurl files)

| Keymap | Description |
|--------|-------------|
| `<leader>hr` | Run current file |
| `<leader>hv` | Run with verbose output |
| `<leader>hp` | Run with profile (prompts for name) |
| `<leader>hf` | Format file |

### Debugging

If you have `nvim-dap` installed, you can debug Hurl files:

1. Set breakpoints with `:lua require("dap").toggle_breakpoint()`
2. Start debugging with `:lua require("dap").continue()`
3. Step through with `:lua require("dap").step_over()`

Or use your preferred DAP UI plugin (nvim-dap-ui, etc.).

## Configuration

### LSP Settings

The LSP reads configuration from these files (searched upward from .hurl file):

- `hurl.settings.json` (JSON format, recommended)
- `hurl.config` (TOML format)

Example `hurl.settings.json`:

```json
{
  "variables": {
    "inline": {
      "host": "https://api.example.com"
    }
  },
  "profiles": {
    "dev": {
      "variables": { "host": "http://localhost:3000" }
    }
  }
}
```

### Environment Files

Variables are automatically loaded from:
- `.env`
- `.env.local`
- `.env.{HURL_ENV}` (when HURL_ENV is set)

## License

MIT
