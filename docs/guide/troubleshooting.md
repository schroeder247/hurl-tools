# Troubleshooting

## Where to look

| Panel | Shows |
|---|---|
| **Output → Hurl** | Each run's requests and responses, hooks and errors |
| **Output → Hurl Language Server** | Completion, diagnostics and config-check errors |
| **Problems** | Failed asserts (`hurl`), configuration problems (`Hurl config`) |
| **Test Results** | The log of runs started from Test Explorer |
| **Run history → Open Run Trace** | Every step of a run, in order |

For more detail, set `hurl.logLevel` to `debug` (or `trace`) and run again. From a terminal,
add `--log-level debug`.

## Common problems

### "Variable `x` is used but not defined"

The file uses `{{x}}` and no level defines it. Hover it for the quick fixes: define it in
`.env`, in settings, or as a capture. If it's defined in another project, remember each
file only sees its own project and the [levels above it](./workspaces.md). Run **Hurl:
Show Workspace Levels** to see which ones that is.

### Send uses an old token

**Send** reuses captures from the last run of earlier requests. Use **Run to here** to run
them again first, or **Hurl: Clear Captured Values** to forget them.

### A value comes from the wrong place

Hover the `{{variable}}` to see its value and source, and check the
[precedence](./variables.md#precedence). The nearest level wins, and the active profile
(shown in the status bar) applies on top.

### Nothing runs, but editing works

The folder is in Restricted Mode. Trust it with **Workspaces: Manage Workspace Trust**. See
[Workspace Trust](./security.md#workspace-trust).

### "This Hurl project needs secrets you have not set"

Run **Hurl: Set Secret...** for each name. In CI, set `HURL_SECRET_<name>`.

### A setting is flagged in `.hurl/settings.json`

The config check found an unknown or misspelled key, often with a **did you mean** quick
fix. Run **Hurl: Check Project Configuration** to re-check, or `hurl-tools check` in a
terminal.

![A typo in settings.json with a "did you mean" fix](../images/tour-09-config-check.jpg)

### `ReferenceError` in a hook script

Plain scripts have `request`, `response`, `vars` and the rest in scope. A module script
(one with an `export`) receives them as the function's argument instead. Using `response`
in a `@before` script, or `event` outside `@onError`, fails with a message that says so.
See [Scripts and hooks](./scripts.md).

### The CLI says "No input files provided"

Pass files, or set `"files": { "patterns": ["**/*.hurl"] }` in `.hurl/settings.json`.
**Hurl: Add CI Workflow...** sets it for you.

### The language server won't start

Run **Hurl: Restart Language Server**, then check **Output → Hurl Language Server**. If
`hurl.server.path` is set, make sure it points to a working `hurl-tools` binary, or clear it
to use the bundled one.

## Still stuck?

The [FAQ](https://github.com/schroeder247/hurl-tools/wiki/FAQ) answers the most common
questions. Otherwise, [open an issue](https://github.com/schroeder247/hurl-tools/issues/new) with the Hurl output,
your VS Code version and OS. Remove secrets and hostnames you don't want public.
