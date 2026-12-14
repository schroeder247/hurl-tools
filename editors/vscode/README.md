# Hurl for VS Code

Language support for [Hurl](https://hurl.dev) HTTP testing files.

## Features

- **Syntax Highlighting** - Full syntax support for .hurl files
- **IntelliSense** - Completions for HTTP methods, headers, sections, queries, predicates
- **Hover Information** - Documentation for variables, status codes, queries
- **Diagnostics** - Real-time error checking and undefined variable warnings
- **Go to Definition** - Navigate to variable definitions in .env and config files
- **Formatting** - Format .hurl files (hurlfmt built in)
- **Debugging** - Step-through debugging with breakpoints
- **Run Tasks** - Execute .hurl files directly from the editor

## Requirements

None. The extension ships a `hurl-tools` binary for your platform (Windows, macOS,
Linux, Alpine) that contains the language server, debug adapter, runner, and
Hurl 8.1 itself, so you do not need to install `hurl` or `hurlfmt`.

To use your own build instead, set `hurl.server.path` to a `hurl-tools` binary.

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

[Apache-2.0](https://github.com/schroeder247/hurl-tools/blob/main/LICENSE). Bundles the
[Hurl](https://hurl.dev) engine (Apache-2.0, Copyright Orange); see
[NOTICE](https://github.com/schroeder247/hurl-tools/blob/main/NOTICE).

This extension is an independent, community project and is not affiliated with,
endorsed by, or sponsored by Orange or the Hurl project.
