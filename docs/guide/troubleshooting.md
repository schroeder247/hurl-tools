# Troubleshooting

For Neovim, start with `:checkhealth hurl`, then see `:help hurl-troubleshooting` or
[In Neovim](#in-neovim) below. The rest of this page applies to both editors where it is about
projects, variables and runs.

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

### A folder run says a variable is undefined, but Send works

**Send** uses values that earlier runs captured. A run of a folder or the whole project
[starts without them](../reference/defaults.md#values-from-earlier-runs), as CI does. The run names
the file that captures the value: give it a name that sorts before the files that need it, or put both in
the folder you run.

### A value comes from the wrong place

Hover the `{{variable}}` to see its value and source, and check the
[precedence](./variables.md#precedence). The nearest level wins, and the active profile
(shown in the status bar) applies on top.

### Nothing runs, but editing works

The folder is in Restricted Mode. Trust it with **Workspaces: Manage Workspace Trust**. See
[Workspace Trust](./security.md#workspace-trust).

### "This Hurl project needs secrets you have not set"

Run **Hurl: Set Secret...** for each name. In CI, set `HURL_SECRET_<name>`.

Secrets are not in the repository, so every fresh clone asks once: they are stored per
machine and per project folder (a second clone or worktree of the same repository asks
again). A secret that `auth` reads with `{ "secret": "name" }` counts as needed even when
`variables.requiredSecrets` doesn't list it, and **Add CI Workflow** passes it to the job.

### Browser sign-in never finishes over Remote SSH, WSL or a container

The browser opens on your computer, but `hurl-tools` waits for the redirect on
`127.0.0.1` of the remote machine. The extension forwards that port for you; if VS Code
can only forward it to a different local port, the sign-in can't finish and Hurl says so.
Set `redirectPort` in the auth settings to a fixed free port (and register
`http://127.0.0.1:<port>/callback` with your identity provider), or use
`"flow": "deviceCode"`, which needs no redirect. In Codespaces in the browser, use the
device code flow.

### Set Secret says "An OS keyring couldn't be identified"

Secrets go to the OS keychain through VS Code, and on Linux that needs a keyring service
(GNOME Keyring or KWallet). WSL, containers, remote desktops and minimal window managers
often have none. Either:

- Install and unlock a keyring (`gnome-keyring` with `libsecret`), or tell VS Code which one
  to use: run **Preferences: Configure Runtime Arguments**, add
  `"password-store": "gnome-libsecret"` (or `"kwallet5"`, `"kwallet6"`) and restart VS Code.
- Or, where no keyring is possible, add `"password-store": "basic"` there. VS Code then keeps
  secrets in its own storage with weaker protection than a keyring, so use it only on a
  machine you trust.

Without the keychain, a secret can also come from the environment VS Code starts in, as in
CI: `export HURL_SECRET_API_KEY=...` before `code .`.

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

The folder has no Hurl project (`.hurl/`), so there is nothing to choose files from. Pass
files or a folder, or run the command in the project's folder.

### The language server won't start

Run **Hurl: Restart Language Server**, then check **Output → Hurl Language Server**. If
`hurl.server.path` is set, make sure it points to a working `hurl-tools` binary, or clear it
to use the bundled one.

### macOS says "hurl-tools" can't be opened

The release binaries aren't signed by Apple yet, and macOS blocks a program a browser
downloaded. `install.sh`, `:Hurl install` in Neovim and the VS Code extension's bundled copy
aren't affected. For a release archive you downloaded in a browser, clear the download mark
once:

```bash
xattr -d com.apple.quarantine hurl-tools hurl-lsp hurl-dap hurl-runner
```

## In Neovim

| Problem | Try |
|---|---|
| "hurl-tools not found" | `:Hurl install`, or set the `cmd` option. A program your shell finds may not be on Neovim's `PATH`: check `:echo exepath("hurl-tools")` |
| `:Hurl` isn't a command | lazy.nvim loads the plugin with the first `.hurl` file. Add `cmd = "Hurl"` to have it before |
| `<CR>` or `<LocalLeader>` keys do nothing | `:verbose nmap <buffer> <CR>` shows what the key does, `:echo maplocalleader` the local leader. Set `maplocalleader` before plugins load |
| No completion or diagnostics | `:checkhealth vim.lsp` lists running servers and their log. Try `:Hurl restart-lsp`. Completion plugins need their LSP source |
| A run fails and you can't see why | `:Hurl log` has Hurl's own output, `:Hurl trace` every step |

## Still stuck?

The [FAQ](https://github.com/schroeder247/hurl-tools/wiki/FAQ) answers the most common
questions. Otherwise, [open an issue](https://github.com/schroeder247/hurl-tools/issues/new) with the Hurl output,
your editor's version and OS. Remove secrets and hostnames you don't want public.
