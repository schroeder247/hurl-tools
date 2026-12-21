-- hurl.nvim: loaded at startup. Keeps startup cheap: the modules load on first use.
if vim.g.loaded_hurl then
    return
end
vim.g.loaded_hurl = true

if vim.fn.has("nvim-0.10") == 0 then
    vim.notify("hurl.nvim needs Neovim 0.10 or newer.", vim.log.levels.WARN)
    return
end

vim.filetype.add({
    extension = { hurl = "hurl" },
})

vim.api.nvim_create_user_command("Hurl", function(opts)
    require("hurl.commands").run(opts)
end, {
    nargs = "*",
    range = true,
    desc = "Hurl: send requests, show responses, manage the project (:Hurl <Tab>)",
    complete = function(arglead, cmdline)
        return require("hurl.commands").complete(arglead, cmdline)
    end,
})

local group = vim.api.nvim_create_augroup("hurl", { clear = true })

-- Highlight groups (HurlPass, HurlFail, …): links by default, kept after a colorscheme change.
require("hurl.highlights").setup()
vim.api.nvim_create_autocmd("ColorScheme", {
    group = group,
    callback = function()
        require("hurl.highlights").setup()
    end,
})

-- A project's .env files (.hurl/.env, .hurl/.env.local, …) get the language server too:
-- completion of variable names, hover, go to definition and checks.
vim.api.nvim_create_autocmd({ "BufReadPost", "BufNewFile" }, {
    group = group,
    pattern = { "*/.hurl/.env", "*/.hurl/.env.*" },
    callback = function(ev)
        require("hurl").ensure()
        require("hurl.lsp").attach(ev.buf)
    end,
})

-- Hook scripts: the script API's types for your JavaScript language server, written
-- before it starts on the script.
vim.api.nvim_create_autocmd({ "BufReadPre", "BufNewFile" }, {
    group = group,
    pattern = { "*/.hurl/scripts/*.js", "*/.hurl/scripts/*.mjs", "*/.hurl/scripts/**/*.js" },
    callback = function(ev)
        local root = vim.fs.normalize(ev.match):match("^(.*)/%.hurl/scripts/")
        if root then
            pcall(require("hurl.scripts").setup_types, root)
        end
    end,
})

-- Results a run outside Neovim leaves in .hurl/cache/ (a terminal, a script).
vim.api.nvim_create_autocmd({ "BufEnter", "FocusGained" }, {
    group = group,
    pattern = "*.hurl",
    callback = function(ev)
        if package.loaded["hurl.results"] then
            require("hurl.results").load_cache(vim.api.nvim_buf_get_name(ev.buf))
        end
    end,
})

-- Line numbers of results move with edits: redraw marks after changes.
vim.api.nvim_create_autocmd({ "TextChanged", "InsertLeave" }, {
    group = group,
    pattern = "*.hurl",
    callback = function(ev)
        if package.loaded["hurl.results"] then
            require("hurl.results").render(ev.buf)
        end
    end,
})
