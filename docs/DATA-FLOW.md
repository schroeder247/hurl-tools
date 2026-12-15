# How data flows through a Hurl project

This page lists every kind of data a run of a `.hurl` file reads or writes. For each one it says what produces it, what consumes it, and where it is kept. The **Pipeline and data flow** view (`Hurl: Show Request Pipeline and Data Flow`) draws the same links for one file.

## At a glance

```mermaid
flowchart LR
  subgraph inputs["Inputs (committed unless noted)"]
    settings[".hurl/settings.json<br/>variables, profiles, sync sources"]
    dotenv[".hurl/.env, .env.&lt;profile&gt;<br/>.env.local (gitignored)"]
    secrets["Secrets<br/>OS keychain → HURL_SECRET_*"]
    schemas[".hurl/schemas/<br/>request/response JSON Schemas"]
    specs["OpenAPI / Swagger<br/>(sync.sources)"]
  end
  subgraph run["One run of a file"]
    req["Request n<br/>{{variables}}, [Cookies]"]
    before["@before hook<br/>vars.set / steps"]
    after["@after hook<br/>vars.set / test()"]
    caps["[Captures]"]
    jar["Cookie jar<br/>(per run today; per scope: planned)"]
  end
  subgraph outputs["Outputs (gitignored)"]
    cache[".hurl/cache/&lt;file&gt;.hurl.json<br/>latest result per request"]
    envcache[".hurl/.env.cache<br/>captured values (--cache-captures)"]
    history[".hurl/history/<br/>last N runs, pins, bodies by hash"]
  end
  specs -- hurl-tools sync --> schemas
  specs -- hurl-tools sync --> gen[".hurl/generated/*.hurl"]
  settings --> req
  dotenv --> req
  secrets --> req
  before --> req --> caps --> after
  caps -- "{{var}} in later requests" --> req
  before -- "vars.set" --> req
  req <--> jar
  run --> cache
  run --> history
  caps --> envcache
  cache -- "steps.*, JSONPath completion, hook types" --> before
  cache -- "IntelliSense" --> req
  schemas -- "body completion + validation" --> req
```

## Each piece

| Data | Produced by | Read by | Stored in | Committed |
|---|---|---|---|---|
| Variables | You: `settings.json` `variables.inline`, profiles, `.env*` files; `HURL_<name>` in the environment | `{{name}}` in requests, hooks (`vars.get`) | `.hurl/settings.json`, `.hurl/.env`, `.env.<profile>`, `.env.local` | yes, except `.env.local` |
| Precedence | CLI arguments, then `settings.json`, then `.env.local`, then `.env` | | | |
| Secrets | **Hurl: Set Secret** (OS keychain); `HURL_SECRET_<name>` in CI | `{{name}}`, redacted in output, cache and history | keychain, never on disk in the project | no |
| Captures | `[Captures]` of a request | `{{name}}` in later requests of the same file; hooks (`vars`, `steps`) | the cache (`captures`), `.env.cache` with `--cache-captures` | no |
| Hook values | `vars.set("x", …)` in a `# @before` / `# @after` script | later requests and hooks | the cache (`hooks` records) | no |
| `steps` | each request's response in this run, else the cache | hooks (`steps.login.response.json()`), generated `.hurl/types/*.d.ts` | the cache | no |
| Cookies | `Set-Cookie` in responses; `[Cookies]` in a request | later requests of the same run; `cookie "name"` queries | Hurl's cookie jar for the run (`cookies.input` / `cookies.output` to persist) | no |
| Latest results | every run | response viewer, Test Explorer, IntelliSense (JSONPath, headers), hook types, diffs | `.hurl/cache/<file>.hurl.json` (one result per request) | no |
| Run history | every run (`history.maxRuns`, `history.maxSizeMb`) | **Compare with...**, **Compare Runs...**, Responses view | `.hurl/history/` (runs, `bodies/` by hash, `pins.json`) | no |
| Request/response schemas | you, or `hurl-tools sync` | body completion and validation, assert JSONPath completion | `.hurl/schemas/**/*.schema.json`, `schemas.json` registry | yes |
| Operation index | `hurl-tools sync` | drift checks, host/auth hints, IntelliSense | `.hurl/schemas/operations.json`, `.hurl/sync.lock` | yes |
| Generated requests | `hurl-tools sync` (edited ones are kept) | you, runs | `.hurl/generated/<source>/` (or `output`) | yes |

## In the pipeline view

- **Purple chips** are inputs from outside the file, each labelled with where it is defined (`.env`, `settings`, `profile dev`, `secret`). A dashed amber chip means **not defined** anywhere. Click a chip to open the line that defines it.
- **Blue edges** are captured values, **green edges** are values set by a script hook, and **dotted orange edges** are cookies that one response set and a later request sent. Click an edge to go to the capture or hook line.
- **Each request** shows what it reads and sets, the cookies it receives (←) and sends (→), and its hooks. Its tooltip shows the captured values from the last run.

Cookies and captured values come from the last run (the cache). Everything else comes from the text, so the graph updates as you type.

## Planned

- **API workspaces:** nested `.hurl/` scopes that inherit from their parent. Each synced API gets its own `host` and auth.
- **A persistent cookie jar per scope:** sessions survive across files and runs, and you can edit cookies from the sidebar.
