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
    jar["Cookie jar<br/>(.hurl/cache/cookies.txt, cookies.‹profile›.txt)"]
  end
  subgraph outputs["Outputs (gitignored)"]
    cache[".hurl/cache/&lt;file&gt;.hurl.json<br/>latest result per request"]
    envcache[".hurl/.env.cache, .env.cache.‹profile›<br/>captured values"]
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
| Variables | You: `settings.json` `variables.inline`, profiles, `.env*` files; `HURL_VARIABLE_<name>` in the environment | `{{name}}` in requests, hooks (`vars.get`) | `.hurl/settings.json`, `.hurl/.env`, `.env.<profile>`, `.env.local` | yes, except `.env.local` |
| Precedence | CLI arguments, then `settings.json`, then `.env.local`, then `.env` | | | |
| Secrets | **Hurl: Set Secret** (OS keychain); `HURL_SECRET_<name>` in CI | `{{name}}`, redacted in output, cache and history | keychain, never on disk in the project | no |
| Captures | `[Captures]` of a request | `{{name}}` in later requests of the file and in the files after it; hooks (`vars`, `steps`) | the cache (`captures`), `.env.cache` (`.env.cache.<profile>` with a profile); one marked `redact` is saved nowhere | no |
| Hook values | `vars.set("x", …)` in a `# @before` / `# @after` script | later requests and hooks | the cache (`hooks` records) | no |
| `steps` | each request's response in this run, else the cache | hooks (`steps.login.response.json()`; another file's with `steps.from("login.hurl")`), generated `.hurl/types/*.d.ts` | the cache | no |
| Cookies | `Set-Cookie` in responses; `[Cookies]` in a request | later requests of the project, in this run and later ones; `cookie "name"` queries | the project's jar, `.hurl/cache/cookies.txt`, or `cookies.<profile>.txt` with a profile (`cookies.persist: false` keeps them within a run) | no |
| Latest results | every run | response viewer, Test Explorer, IntelliSense (JSONPath, headers), hook types, diffs | `.hurl/cache/<file>.hurl.json` (one result per request) | no |
| Run history | every run (`history.maxRuns`, `history.maxSizeMb`) | **Compare with...**, **Compare Runs...**, Responses view | `.hurl/history/` (runs, `bodies/` by hash, `pins.json`) | no |
| Request/response schemas | you, or `hurl-tools sync` | body completion and validation, assert JSONPath completion | `.hurl/schemas/**/*.schema.json`, `schemas.json` registry | yes |
| Operation index | `hurl-tools sync` | drift checks, host/auth hints, IntelliSense | `.hurl/schemas/operations.json`, `.hurl/sync.lock` | yes |
| Generated requests | `hurl-tools sync` (edited ones are kept) | you, runs | `.hurl/generated/<source>/` (or `output`) | yes |

## In the pipeline view

The graph is quiet at rest and shows detail when you ask for it.

- **Requests** run top to bottom. Values passed between them run down **trunks on the right**, one per producing request, with a dot where each consumer peels off.
- **Sources** come from the workspace levels and the project, drawn as nested boxes. Each level starts folded to one count chip (`5 values · 1 not defined ▸`); click it to list the values. Each level has **one trunk on the left**, with a stub at each request that reads from it. Levels the file takes nothing from are left out.
- **Called files** (`hurl.run`) sit beside the file, folded to a step count. The call goes out to the file and its captures come back to the hook that called it (`×n name → names`). ↻ marks a loop.
- **Hover** over a request, a value, a stub or an edge to light up its whole path in colour and dim the rest. The labels above each request show what comes in from sources (left) and from earlier requests (right). **Click a stub** to pin a path; press Escape to let go.
- **Toolbar:**
  - **Data flow**, **Calls** and **Sources** turn each layer on or off.
  - The level menu shows one level's sources.
  - **Labels** shows every label.
  - **File** / **Workspace** switches between the file alone and the nested boxes.
  - **Profile** switches the project's profile.
- **Click** anything to open what defines it. A box opens that level's `settings.json`, a value opens its `.env` or settings line, a secret opens the Variables view, and a call opens the `hurl.run` line. **Right-click** for **Open in Editor** and **Reveal in Explorer**.
- Hooks that set cookies (`cookies.set`) or save values (`vars.persist`, shown as `saves x → .env`) count too.

A run of a folder or the whole project reads none of what earlier runs left: captured values, cookies and `steps` (`run.savedValues`; see [Defaults](reference/defaults.md#values-from-earlier-runs)).

Cookies and captured values come from the last run (the cache). Everything else comes from the text, so the graph updates as you type.

## Planned

