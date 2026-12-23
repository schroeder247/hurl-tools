# Make it yours

Everything is optional. Set options in `vim.g.hurl` before the plugin loads, or pass them to
`require("hurl").setup()`, which is what lazy.nvim's `opts` does. The
[reference](./reference#options) lists all of them.

These options are about Neovim. What a run does, such as timeouts, proxies and retries, belongs
to the project in [`.hurl/settings.json`](../reference/settings-json), so that it is the same for
everyone. `:Hurl settings` [changes those](./projects#settings).

A misspelled option or a value of the wrong type is reported when the plugin loads, and in
`:checkhealth hurl`.

## Keys

Give an action another key, several, or none. The names are in the
[reference](./reference#keys):

```lua
vim.g.hurl = {
  mappings = {
    send = { "<CR>", "<C-CR>" },  -- also Ctrl+Enter, as in VS Code
    run_file = "<F5>",
    watch = false,
  },
}
```

`mappings = false` sets no keys at all. Every action also has a `<Plug>` mapping:

```lua
vim.g.hurl = { mappings = false }

vim.api.nvim_create_autocmd("FileType", {
  pattern = "hurl",
  callback = function(ev)
    local function map(lhs, rhs)
      vim.keymap.set("n", lhs, rhs, { buffer = ev.buf })
    end
    map("<C-CR>", "<Plug>(hurl-send)")
    map("<Leader>rf", "<Plug>(hurl-run-file)")
  end,
})
```

`<C-CR>` needs a terminal that sends it as its own key, which most do with the kitty keyboard
protocol. which-key shows the keys under a "hurl" group.

## The response window

```lua
vim.g.hurl = {
  response = {
    position = "float",   -- "auto", "right", "below", "tab" or "float"
    open_on_run = false,  -- only with <LocalLeader>o
  },
}
```

## Layouts and icons

The plugin opens plain windows and leaves the layout to you. Each one sets `b:hurl_panel` to
`"response"`, `"tests"`, `"variables"`, `"cookies"`, `"settings"` or `"log"`, for edgy.nvim or a statusline condition:

```lua
require("edgy").setup({
  left = {
    {
      title = "Hurl tests",
      ft = "hurl-tests",
      filter = function(buf) return vim.b[buf].hurl_panel == "tests" end,
    },
  },
})
```

Files opened from a panel follow `switchbuf`. The panels have icons in nvim-web-devicons and
mini.icons, unless you set your own.

## Popups

Choices and prompts, such as the asserts for a value or a missing secret, open in a small popup at
the cursor. In a prompt, `<CR>` takes the text and `<Esc>` cancels.

If you use a plugin that replaces `vim.ui`, such as Telescope's ui-select, dressing, snacks, fzf-lua
or mini.pick, it is used instead, except for secrets, which stay hidden in the plugin's own popup. For Neovim's own command line:

```lua
vim.g.hurl = { ui = "vim" }
```

## Statusline

`require("hurl").statusline()` returns `Hurl: dev`, with `(watch)` in watch mode and a spinner
while requests run.

::: code-group

```lua [lualine]
require("lualine").setup({
  sections = {
    lualine_x = {
      {
        function() return require("hurl").statusline() end,
        cond = function() return vim.bo.filetype == "hurl" end,
      },
    },
  },
})
```

```lua [plain]
vim.o.statusline = "%f %m%=%{v:lua.require'hurl'.statusline()} %l:%c"
```

:::

## Colors

Groups such as `HurlPass` and `HurlFail` link to standard ones, so colorschemes work as they are.
Set one to change it:

```lua
vim.api.nvim_set_hl(0, "HurlPass", { fg = "#7fb069", bold = true })
```

`.hurl` files are colored by the plugin's syntax file, or by tree-sitter when its Hurl parser is
installed (`:TSInstall hurl`). The language server adds the variables, queries, filters and
predicates. `:Inspect` names the groups under the cursor.

## Language server

The server gets what you set for every server with `vim.lsp.config("*")`, or for this one with
`vim.lsp.config("hurl")`, on Neovim 0.11 and newer. The capabilities of blink.cmp and nvim-cmp are
added by themselves. `lsp_opts` is merged in last:

```lua
{
  "schroeder247/hurl-tools.nvim",
  ft = "hurl",
  cmd = "Hurl",
  opts = {
    lsp_opts = {
      on_attach = function(client, buf)
        -- your own LSP keys
      end,
    },
    codelens = true,        -- Run and Debug above each request
    format_on_save = true,
  },
}
```

The server also attaches to `.hurl/settings.json`, for completion, `K` and checks. When `jsonls`
attaches there, the plugin steps back, since both would say the same.

## React to runs

Runs fire `User` autocommands. This one tells you when something failed:

```lua
vim.api.nvim_create_autocmd("User", {
  pattern = "HurlRunPost",
  callback = function(ev)
    if (ev.data.failed or 0) > 0 then
      vim.notify(ev.data.failed .. " failed", vim.log.levels.WARN)
    end
  end,
})
```

## Run requests from your own Lua

```lua
-- Is staging up? Without opening the response window.
vim.keymap.set("n", "<Leader>uh", function()
  require("hurl.run").execute({
    file = vim.fn.expand("~/code/api/health.hurl"),
    profile = "staging",
    show = false,
  }, function(_, code)
    vim.notify(code == 0 and "healthy" or "down")
  end)
end, { desc = "API health" })
```

## Ready-made setups

Only the language server, with no keys, marks or window:

```lua
vim.g.hurl = {
  mappings = false,
  folds = false,
  results = { virtual_text = false, from_cache = false },
  response = { open_on_run = false },
}
```

A profile for one project, in a `.nvim.lua` at its root (with `exrc` set):

```lua
require("hurl").select_profile("staging")
```

The project's tests from any buffer:

```lua
vim.keymap.set("n", "<Leader>ta", "<Cmd>Hurl run-all<CR>", { desc = "API tests" })
```
