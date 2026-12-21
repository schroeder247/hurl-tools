# Debugging in Neovim

With [nvim-dap](https://github.com/mfussenegger/nvim-dap) installed, you can stop at a request,
look at what it captured and what came back, and step to the next one. The plugin registers
itself; there is nothing to configure.

## Stop at a request

The quickest way is `<LocalLeader>d`: it runs the file up to the request under the cursor and
stops there, before sending it.

For more control, set breakpoints on any line of a request and start with `:Hurl debug`:

```lua
local dap = require("dap")
vim.keymap.set("n", "<F9>", dap.toggle_breakpoint)
vim.keymap.set("n", "<F5>", dap.continue)
vim.keymap.set("n", "<F10>", dap.step_over)
```

Step over sends the request and stops at the next. Variables, cookies and captures carry on
exactly as in a normal run, with the profile, secrets and `:Hurl var` values of your session.

When a request or one of its asserts fails, the debugger stops there, so you can look at what came
back. The next step or continue ends the session. With `"run": { "continueOnError": true }` in
`.hurl/settings.json`, a failed assert doesn't stop it.

## Look around

`:lua require("dap").repl.open()` opens the REPL, or use
[nvim-dap-ui](https://github.com/rcarriga/nvim-dap-ui) or
[nvim-dap-view](https://github.com/igorlfs/nvim-dap-view) for panes.

- **Scopes** hold the captured variables, the project's variables with secrets as dots, the
  response with its JSON body as a tree, and the request as it was sent.
- **Watches and the REPL** take a JSONPath such as `$.data[0].id`, which reads the last response,
  a variable (`host` or `{{host}}`), `status`, or text with variables such as
  `{{host}}/users/{{id}}` to see what would be sent.

![Stopped at a request, with a JSONPath and a variable evaluated in the REPL](../images/nvim-debug.jpg)

## A configuration of your own

`:DapNew` offers "Debug Hurl file" and "Debug Hurl file, stop at the first request". Add others:

```lua
table.insert(require("dap").configurations.hurl, {
  type = "hurl",
  request = "launch",
  name = "Debug against staging",
  program = "${file}",
  profile = "staging",
  variables = { user = "ada" },
})
```

| Key | Does |
|---|---|
| `program` | The `.hurl` file |
| `cwd` | The project's folder |
| `profile` | The profile to use |
| `variables` | Extra variables, as a table |
| `envFile` | One more `.env` file |
| `insecure` | Skip TLS verification |
| `stopOnEntry` | Stop at the first request |
| `stopAtLine` | Stop at the request on this line |
| `debugScripts` | Attach to script hooks, below |

Load nvim-dap first, for example as a dependency of the plugin in lazy.nvim, so that
`configurations.hurl` exists when you add to it.

## Breakpoints in script hooks

Scripts in `.hurl/scripts/` are JavaScript, so they need a JavaScript debugger:
vscode-js-debug, which Mason installs as `js-debug-adapter`.

```lua
require("dap").adapters["pwa-node"] = {
  type = "server",
  host = "localhost",
  port = "${port}",
  executable = {
    command = "js-debug-adapter",
    args = { "${port}" },
  },
}
```

With that adapter there, set a breakpoint in a script and debug a request that uses it. Without
it, requests still debug.
