# Hurl for VS Code

Language support for [Hurl](https://hurl.dev) HTTP testing files.

## Features

- **Syntax Highlighting** - Full syntax support for .hurl files
- **IntelliSense** - Completions for HTTP methods, headers, sections, queries, predicates
- **Hover Information** - Documentation for variables, status codes, queries
- **Diagnostics** - Real-time error checking and undefined variable warnings
- **Go to Definition** - Navigate to variable definitions in .env and config files
- **Formatting** - Format .hurl files using hurlfmt
- **Debugging** - Step-through debugging with breakpoints
- **Run Tasks** - Execute .hurl files directly from the editor

## Requirements

Install the hurl-tools binaries:

```bash
# Quick install (Linux/macOS)
curl -fsSL https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh | bash

# Or via Homebrew
brew tap schroeder247/tap
brew install hurl-tools
```

This provides:
- `hurl-lsp` - Language server for IDE features
- `hurl-dap` - Debug adapter for step-through debugging
- `hurl-runner` - Config-aware Hurl executor

## Usage

### Running Files

- **Ctrl+Enter** (Cmd+Enter on Mac) - Run current file
- **Ctrl+Shift+Enter** - Run with verbose output
- Right-click context menu for more options

### Debugging

1. Set breakpoints on HTTP entry lines (GET, POST, etc.)
2. Press F5 or use Run > Start Debugging
3. Step through requests with F10
4. Inspect captured variables in the Variables panel

### Configuration

Create `hurl.settings.json` in your project root:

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

### Extension Settings

- `hurl.lsp.path` - Path to hurl-lsp (default: searches PATH)
- `hurl.dap.path` - Path to hurl-dap (default: searches PATH)
- `hurl.runner.path` - Path to hurl-runner (default: searches PATH)
- `hurl.trace.server` - LSP tracing level (off, messages, verbose)

## Snippets

| Prefix | Description |
|--------|-------------|
| `get` | GET request |
| `post` | POST request with JSON body |
| `put` | PUT request with JSON body |
| `delete` | DELETE request |
| `bearer` | Request with Bearer token |
| `basic` | Request with Basic auth |
| `captures` | Captures section |
| `asserts` | Asserts section |
| `jsonpath` | JSONPath assertion |

## License

MIT
