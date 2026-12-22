# Debugging in Neovim

With [nvim-dap](https://github.com/mfussenegger/nvim-dap) installed, you can stop at a request,
look at what it captured and what came back, and step to the next one. The plugin registers
itself; there is nothing to configure.

## Stop at a request

The quickest way is `<LocalLeader>d`: it runs the file up to the request under the cursor and
stops there, before sending it.

For more control, set breakpoints and start with `:Hurl debug`:

```lua
local dap = require("dap")
vim.keymap.set("n", "<F9>", dap.toggle_breakpoint)
vim.keymap.set("n", "<F5>", dap.continue)
vim.keymap.set("n", "<F10>", dap.step_over)
vim.keymap.set("n", "<F11>", dap.step_into)
vim.keymap.set("n", "<S-F11>", dap.step_out)
```

A breakpoint on the `HTTP` line, a capture or an assert pauses there, once the response is in. On
the other lines of a request it pauses before the request.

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
- **Watches** take a JSONPath such as `$.data[0].id`, which reads the last response, a query with
  filters such as `jsonpath "$.items" count`,
  a variable (`host` or `{{host}}`), `status`, or text with variables such as
  `{{host}}/users/{{id}}` to see what would be sent.

![Stopped at a request, with a JSONPath and a variable evaluated in the REPL](../images/nvim-debug.jpg)

## Inside a request

Step into (<kbd>F11</kbd> with the keys above) follows a request piece by piece. It pauses before
each hook, on the final request before it is sent, on the response, and on each capture and
assert. On a capture or assert, once more goes through its filters one by one.

- **Request**, before it is sent: set a value there to change what goes out this time. The file
  stays as it is.
- **Wire**, once the response is in: the time for DNS, connecting, TLS and waiting, for every
  call and redirect.

Step out leaves the filters, and then the request. The
[testing guide](../guide/testing.md#inside-a-request) describes each pause.

## Pause on a condition

A breakpoint's condition is an assert, such as `status >= 400` or `$.items count == 0`, or compares
variables, such as `user_id == 7`:

```lua
vim.keymap.set("n", "<LocalLeader>B", function()
  require("dap").set_breakpoint(vim.fn.input("Pause when: "))
end)
```

## Hurl in the REPL

While paused, the REPL takes Hurl, with the variables, cookies and sign-in of the run:

| Type | To |
|---|---|
| `GET {{host}}/users/1` | send a request |
| `$.items count` | try a query with filters on the last response |
| `$.items count == 3` | try an assert |
| `token = abc` | set a variable for the requests that follow |
| `js response.status` | run JavaScript |
| `save` | add the assert or request that just worked to the file |
| `save token` | add the query that just worked as a capture named `token` |

`save` writes the file on disk. With `autoread` set, `:checktime` shows it in the buffer.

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
