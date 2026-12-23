# Hurl Tools

Language tooling for Hurl HTTP testing files: LSP server, DAP server, runner, and CLI tools.

## Git

- **Remote**: `git@github.com:schroeder247/hurl-tools.git` (SSH)
- **SSH key**: `~/.ssh/gh` (configured via `core.sshCommand`)
- **Push**: `git push` (uses SSH automatically)

## Architecture

```
hurl-tools/
├── hurl-project/      What a project's files mean: levels, settings, .env, variable order, request lines
├── hurl-runner/       Runs files with settings, hooks, auth, reports
├── hurl-lsp/          Language Server Protocol implementation
├── hurl-dap/          Debug Adapter Protocol implementation
├── hurl-mcp/          Model Context Protocol server for agents
├── hurl-script/       JavaScript hooks (V8)
├── hurl-embedded/     Hurl's own CLI, vendored
├── hurl-tools-cli/    The `hurl-tools` binary: every mode above, plus init, profiles, sync, check
├── editors/           VS Code extension and Neovim plugin
├── packaging/         Distribution packages (Homebrew, Arch, Debian)
└── scripts/           Install scripts
```

Every rule about reading a project (which value a variable has, how a `.env` line reads,
which lines start a request) belongs in `hurl-project`. Don't write a second copy in another
crate: `hurl-tools-cli/tests/same_answers.rs` checks that runs, the debugger and the editor
agree.

## Building

```bash
cargo build --release
```

Binaries output to `target/release/`:
- `hurl-lsp` - LSP server
- `hurl-dap` - DAP server
- `hurl-runner` - Config-aware runner (execution only)
- `hurl-tools` - Project tooling CLI

## hurl-tools CLI

Project scaffolding, profile management, and schema generation.

```bash
# Initialize a new Hurl project
hurl-tools init [PATH] [-u URL] [--examples]

# List available profiles
hurl-tools profiles

# Pull schemas from OpenAPI spec
hurl-tools schemas pull --from openapi.json [--output .hurl/schemas/request]

# List schemas in current project
hurl-tools schemas list
```

### OpenAPI Schema Pull

Generate `.schema.json` files from an OpenAPI 3.x specification:

```bash
hurl-tools schemas pull --from openapi.json
```

This will:
1. Parse the OpenAPI spec (JSON or YAML)
2. Extract request body schemas from each endpoint
3. Resolve `$ref` references to `#/components/schemas/...`
4. Generate `x-url` patterns from API paths (`/users/{id}` → `**/users/*`)
5. Write `.schema.json` files to `.hurl/schemas/request/`
6. Update the master `schemas.json` registry

## Performance Optimizations

All binaries are optimized for maximum performance:

### Compile-Time Optimizations (Cargo.toml)

```toml
[profile.release]
lto = "fat"           # Full link-time optimization across all crates
codegen-units = 1     # Single codegen unit for better optimization
panic = "abort"       # Smaller binaries, no unwinding overhead
opt-level = 3         # Maximum optimization level
strip = "symbols"     # Remove debug symbols from release builds
```

### Runtime Optimizations

#### 1. Jemalloc Allocator (hurl-dap, hurl-runner, hurl-tools)
```rust
#[cfg(not(target_env = "msvc"))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;
```
- Better performance than system allocator for many small allocations
- Reduced fragmentation
- Not used on Windows (MSVC doesn't support it)

#### 2. Lazy Static Initialization (once_cell)
```rust
static VAR_REGEX: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"\{\{([a-zA-Z_][a-zA-Z0-9_]*)\}\}").unwrap()
});
```
- Regex compiled once at first use, not on every call
- Pre-built completion items for LSP (HTTP methods, sections, status codes)
- Pre-serialized JSON for DAP capability responses

#### 3. SIMD String Search (memchr)
```rust
use memchr::memmem;
let finder = memmem::Finder::new("{{");
if finder.find(line.as_bytes()).is_some() { ... }
```
- Uses CPU SIMD instructions for fast byte pattern matching
- Significantly faster than `str::contains()` for hot paths

#### 4. SmallVec for Stack Allocation
```rust
use smallvec::SmallVec;
entries: SmallVec<[u32; 16]>,      // Avoids heap for <=16 entries
breakpoints: SmallVec<[u32; 16]>,
env_files: SmallVec<[PathBuf; 4]>, // Avoids heap for <=4 files
```
- Small collections stay on stack
- Falls back to heap only when exceeded

#### 5. Pre-allocated Buffers
```rust
struct ArgBuilder {
    args: Vec<String>,
}
impl ArgBuilder {
    fn with_capacity(capacity: usize) -> Self {
        Self { args: Vec::with_capacity(capacity) }
    }
}
```
- Avoid reallocations by pre-sizing vectors
- DAP uses 64KB I/O buffers

#### 6. Zero-Copy Where Possible
- Use `&'static str` for event names instead of `String`
- Return references instead of cloning where lifetime allows
- Use `Arc<str>` for shared immutable strings

## LSP Features

- **Completions**: HTTP methods, sections, status codes, headers, queries, predicates, filters, variables
- **Hover**: Variable sources, status code descriptions, query/predicate docs
- **Diagnostics**: Parse errors, undefined variable warnings, body validation (JSON/XML)
- **Go to Definition**: Navigate to variable definitions in .env, config files, [Captures]
- **Document Symbols**: Outline of HTTP entries and sections
- **Formatting**: Via hurlfmt
- **Schema Validation**: Validate request bodies against JSON Schema

## DAP Features

- **Breakpoints**: Set on HTTP entry lines
- **Step Through**: Execute entries one at a time
- **Step Into**: Hooks, the final request (editable), the response, captures and asserts filter by filter
- **Debug Console**: Send requests, try queries and asserts, set variables, run JavaScript, `save` to the file
- **Conditional Breakpoints**: Asserts or variable comparisons
- **Variable Inspection**: View captured variables at each step
- **Cookie Jar**: The kept cookies with what set each one, editable while paused
- **Response Body Tree**: Expandable JSON tree of response body in Variables pane
- **JSONPath Watch**: Evaluate JSONPath expressions in Watch pane (e.g., `$.data.users[0].name`)
- **Captured Variable Watch**: Reference captured variables by name in Watch pane

## Configuration Files

All configuration lives in the `.hurl/` directory:

```
.hurl/
├── .env              # Environment variables
├── .env.local        # Local overrides (gitignored)
├── .env.cache        # Captured variables (auto-generated), .env.cache.<profile> with a profile
├── settings.json     # Configuration (validated by settings.schema.json)
├── cache/            # Assertion results cache
│   └── *.json
└── schemas/          # JSON schemas for body validation
    ├── schemas.json          # Master schema registry ($ref index)
    ├── settings.schema.json  # Settings validation schema
    └── request/              # Request body schemas
        ├── users.schema.json
        ├── posts.schema.json
        └── todo.xsd
```

Configuration: `.hurl/settings.json`

Environment variables from:
- `.hurl/.env` - Base variables
- `.hurl/.env.local` - Local overrides (gitignored)
- `.hurl/.env.{HURL_ENV}` - Environment-specific (e.g., `.env.staging`)
- `.hurl/.env.cache` - Auto-generated capture cache; `.hurl/.env.cache.<profile>` for runs with a profile, which read only that one

## Variable Naming

**System environment variables** use Hurl's `HURL_VARIABLE_` (or `HURL_SECRET_`) prefix, stripped when loaded. Other `HURL_*` names are Hurl options and define no variable:
```bash
export HURL_VARIABLE_HOST=https://api.example.com  # Available as {{HOST}}
export HURL_SECRET_API_KEY=secret123               # Available as {{API_KEY}}, masked
```

**.env files** - variables are used as-is:
```env
host=https://api.example.com
API_KEY=abc123
```

```hurl
GET {{host}}/users
Authorization: Bearer {{API_KEY}}
```

## Profiles

Define environment-specific configurations in `.hurl/settings.json`:

```json
{
  "variables": {
    "inline": {
      "HOST": "https://api.example.com"
    }
  },
  "profiles": {
    "dev": {
      "variables": { "HOST": "http://localhost:3000" },
      "insecure": true
    },
    "staging": {
      "variables": { "HOST": "https://staging.example.com" }
    },
    "prod": {
      "variables": { "HOST": "https://api.example.com" }
    }
  }
}
```

```bash
# List available profiles
hurl-tools profiles

# Run with a profile
hurl-runner --profile dev test.hurl
```

## Capture Caching

A run passes what a file captures, or its scripts set, on to the files after it. Captures are
kept in `.hurl/.env.cache` for later runs (`.env.cache.<profile>` with a profile); `--cache-captures`,
which the editors pass, also keeps what scripts set with `vars.set()`:
```
# Hurl Capture Cache
# Written by Hurl runs. Don't edit: the next run replaces the values it captures.
TITLE="Sample Slide Show"
USER_ID=42
AUTH_TOKEN="abc123"
```

A run of a folder or the whole project starts without these, and without kept cookies and earlier
`steps` (`hurl-runner/src/start.rs`); `--saved-values`, `--fresh` and `run.savedValues` change that.
Every default and its reason is in `docs/reference/defaults.md`: update it with the default.

Benefits:
- Variables persist across runs
- Other hurl files can reference captured values
- LSP provides autocompletion for cached variables
- Captures marked `redact` are passed on within the run and never saved
- Scripts read another file's requests with `steps.from("login.hurl").login`

## Body Validation & Schema Completion

The LSP validates request bodies and provides schema-based completions.

### Syntax Validation (always active)

Bodies are always validated for correct syntax:
- **JSON**: Parse errors shown as ERROR diagnostics (e.g., missing commas, unclosed braces)
- **XML**: Well-formedness errors shown as ERROR diagnostics (e.g., unclosed tags, invalid structure)

### Schema Validation

When a schema exists and matches the request URL, bodies are validated against it:
- **JSON**: Validated against JSON Schema (ERROR for missing required fields, wrong types, etc.)
- **XML**: XSD validation (planned for future)

### Schema Naming Convention

All JSON schemas use the `.schema.json` suffix:
- `users.schema.json` (not `users.json`)
- `posts.schema.json`
- XSD files keep their `.xsd` extension

The LSP only loads files matching `*.schema.json` from the schemas directory.

### Master Schema Registry

A `schemas.json` file at `.hurl/schemas/schemas.json` acts as a registry using `$ref`:

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "Hurl Schema Registry",
  "$defs": {
    "settings": { "$ref": "settings.schema.json" },
    "posts": { "$ref": "request/posts.schema.json" },
    "users": { "$ref": "request/users.schema.json" }
  }
}
```

### Completion Behavior

**At `{` on a new line after a request** (`JsonBodyStart` context):
- Full schema snippet offered with all properties as tabstops
- Snippet uses `: ` spacing for readability

**Inside a JSON body** (`JsonBody` context):
- Only suggests property keys not yet defined in the current body
- Already-defined properties are filtered out
- Values depend on schema constraints:
  - `enum` → choice snippet: `"role": ${1|"admin","user","moderator"|}`
  - `const` → fixed value: `"type": "fixed"`
  - Otherwise → cursor: `"name": $0`

### Smart Defaults

The snippet generator uses:
- `example` or `default` fields from schema if present
- Format-aware defaults: `email` → `user@example.com`, `uri` → `https://example.com`
- Type defaults: `string` → `""`, `integer` → `0`, `boolean` → `true`
- Enum values: uses first value from `enum` array

### Schema Setup

Create schemas in `.hurl/schemas/request/`:

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "x-url": "**/api/users",
  "x-content-type": "application/json",
  "type": "object",
  "properties": {
    "name": { "type": "string" },
    "email": { "type": "string", "format": "email" },
    "age": { "type": "integer" }
  },
  "required": ["name", "email"]
}
```

**Metadata fields:**
- `x-url` - URL pattern (glob) to match. Falls back to filename if not specified.
- `x-content-type` - Content-Type to match. Defaults to `application/json`.

### Filename Fallback

If `x-url` is not specified, the filename is used as the pattern:
- `users.schema.json` matches `**/users`
- `create-user.schema.json` matches `**/create-user`

### Generating Schemas from OpenAPI

```bash
hurl-tools schemas pull --from openapi.json
```

This generates `.schema.json` files with proper `x-url` patterns derived from the API paths.

## Cache Content Hashing

The assertion cache uses content hashing to detect when entries have changed:

- Each cached entry includes a hash of its content
- When loading cache, hashes are verified against current file content
- Entries with mismatched hashes are skipped (stale cache)
- This ensures diagnostics only show for unchanged entries

## Testing

```bash
cargo test
```

## Distribution

See `DISTRIBUTION.md` for packaging and release instructions.
