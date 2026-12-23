--- hurl.nvim: Hurl HTTP requests in Neovim, on the hurl-tools binary (the same language
--- server, debugger and runner the VS Code extension uses).
---
--- Works without setup(); call it to change options (see :help hurl-config).
local config = require("hurl.config")

local M = {}

M._setup_done = false

--- The plugin's folder (editors/nvim).
function M.plugin_dir()
    local here = debug.getinfo(1, "S").source:sub(2)
    return vim.fs.dirname(vim.fs.dirname(vim.fs.dirname(vim.fs.normalize(here))))
end

---@param opts hurl.Opts|nil
function M.setup(opts)
    config.set(opts)
    M._setup_done = true
    -- Plugin managers that add editors/nvim to 'runtimepath' after startup (lazy.nvim's
    -- config, vim.pack) never source plugin/hurl.lua: do it here (:Hurl, autocommands).
    if not vim.g.loaded_hurl then
        local file = vim.fs.joinpath(M.plugin_dir(), "plugin", "hurl.lua")
        if vim.fn.filereadable(file) == 1 then
            vim.cmd.source(vim.fn.fnameescape(file))
        end
    end
    -- :help hurl, where the plugin manager only indexes the repository's own doc/.
    local doc = vim.fs.joinpath(M.plugin_dir(), "doc")
    if vim.fn.filereadable(vim.fs.joinpath(doc, "tags")) == 0 and vim.fn.filewritable(doc) == 2 then
        pcall(vim.cmd.helptags, vim.fn.fnameescape(doc))
    end
    if config.options.dap then
        require("hurl.dap").setup()
    end
    require("hurl.snippets").setup()
    -- Buffers opened before setup() get the new options.
    for _, b in ipairs(vim.api.nvim_list_bufs()) do
        if vim.api.nvim_buf_is_loaded(b) and vim.bo[b].filetype == "hurl" then
            M.attach(b)
        end
    end
end

--- Lazy default setup on first use, for users who never call setup().
function M.ensure()
    if not M._setup_done then
        M.setup({})
    end
end

local attached = {}

--- Everything a .hurl buffer gets: language server, tree-sitter, keymaps, results.
function M.attach(buf)
    M.ensure()
    local opts = config.options
    require("hurl.lsp").attach(buf)
    if opts.treesitter then
        -- Fails quietly when no hurl parser is installed (the server's semantic
        -- highlighting still colors the file).
        pcall(vim.treesitter.start, buf, "hurl")
    end
    if opts.folds and vim.api.nvim_get_current_buf() == buf then
        vim.opt_local.foldmethod = "expr"
        vim.opt_local.foldexpr = "v:lua.require'hurl.nav'.foldexpr(v:lnum)"
        vim.opt_local.foldlevel = 99
    end
    if not attached[buf] then
        attached[buf] = true
        M.keymaps(buf)
        vim.api.nvim_create_autocmd("BufWipeout", {
            buffer = buf,
            once = true,
            callback = function()
                attached[buf] = nil
            end,
        })
    end
    -- After the buffer is fully open: setting diagnostics while :edit runs its FileType
    -- autocommands can crash Neovim 0.12 (a redraw of a window that isn't ready).
    vim.schedule(function()
        if not vim.api.nvim_buf_is_valid(buf) then
            return
        end
        local name = vim.api.nvim_buf_get_name(buf)
        if name ~= "" then
            require("hurl.results").load_cache(name)
            require("hurl.results").render(buf)
        end
    end)
end

--- What each mapping does.
M.actions = {
    send = {
        function()
            require("hurl.run").send()
        end,
        "Send request",
    },
    run_file = {
        function()
            require("hurl.run").run_file()
        end,
        "Run all requests in file",
    },
    run_to = {
        function()
            require("hurl.run").run_to()
        end,
        "Run requests up to here",
    },
    run_all = {
        function()
            require("hurl.run").run_project()
        end,
        "Run all requests in project",
    },
    rerun = {
        function()
            require("hurl.run").rerun()
        end,
        "Rerun last",
    },
    profile = {
        function()
            M.select_profile()
        end,
        "Select profile",
    },
    response = {
        function()
            require("hurl.response").toggle()
        end,
        "Show / hide the response",
    },
    copy_curl = {
        function()
            require("hurl.run").copy_curl()
        end,
        "Copy request as cURL",
    },
    debug = {
        function()
            require("hurl.dap").debug_to_cursor()
        end,
        "Debug requests up to here",
    },
    history = {
        function()
            require("hurl.history").pick()
        end,
        "Open an earlier run",
    },
    format = {
        function()
            require("hurl.lsp").format()
        end,
        "Format file",
    },
    run_from = {
        function()
            require("hurl.run").run_from()
        end,
        "Run requests from here to the end",
    },
    find = {
        function()
            require("hurl.nav").find()
        end,
        "Find a request in the project",
    },
    watch = {
        function()
            require("hurl.run").watch()
        end,
        "Run the file on every save (toggle)",
    },
    cancel = {
        function()
            require("hurl.run").cancel()
        end,
        "Stop running requests",
    },
    outline = {
        function()
            require("hurl.nav").outline()
        end,
        "Requests of the file (location list)",
    },
    next_request = {
        function()
            require("hurl.nav").jump(vim.v.count1)
        end,
        "Next request",
    },
    prev_request = {
        function()
            require("hurl.nav").jump(-vim.v.count1)
        end,
        "Previous request",
    },
    settings = {
        function()
            require("hurl.settings").open()
        end,
        "Every setting of the project",
    },
    variables = {
        function()
            require("hurl.variables").open()
        end,
        "Every variable of the project by level, with what overrides what",
    },
    log = {
        function()
            require("hurl.log").toggle()
        end,
        "Run log: Hurl's and the hooks' output",
    },
    tests = {
        function()
            require("hurl.tests").open()
        end,
        "Every file and request of the project with its last result",
    },
    definition = {
        function()
            require("hurl.nav").definition()
        end,
        "Where a {{variable}} is set (.env, settings, a capture), or a hook's script",
    },
}

--- Text objects and the visual-mode send, which need their own modes.
local textobjects = {
    inner_request = { ":<C-u>lua require('hurl.nav').select(true)<CR>", "Request" },
    around_request = { ":<C-u>lua require('hurl.nav').select(false)<CR>", "Request with its comments" },
}
local send_selection = ":<C-u>lua require('hurl.run').run_range(vim.fn.line(\"'<\"), vim.fn.line(\"'>\"))<CR>"

--- Actions `.` repeats: the last one runs again (with the cursor where `.` is pressed).
local repeatable = { send = true, run_file = true, run_to = true, run_from = true, rerun = true }

local pending
--- 'operatorfunc' for dot-repeat: runs the action the mapping stored.
function M._repeat()
    if pending then
        -- g@_ marks the line `.` was pressed on (or the first press's line, where the
        -- column it was pressed at is kept).
        local line = vim.fn.line("'[")
        local col = pending.cursor[1] == line and pending.cursor[2] or 0
        pcall(vim.api.nvim_win_set_cursor, 0, { line, col })
        pending.cursor = { line, col }
        pending.fn()
    end
end

--- The mapping's right-hand side: a plain function, or (repeatable) an expr mapping
--- that goes through g@ so `.` sends again.
local function rhs(name, fn)
    if not repeatable[name] then
        return fn, {}
    end
    return function()
        pending = { fn = fn, cursor = vim.api.nvim_win_get_cursor(0) }
        vim.go.operatorfunc = "v:lua.require'hurl'._repeat"
        return "g@_"
    end, { expr = true }
end

local function keys(lhs)
    if type(lhs) == "table" then
        return lhs
    end
    return { lhs }
end

function M.keymaps(buf)
    -- <Plug> mappings, for your own keys: <Plug>(hurl-send) and so on.
    for name, a in pairs(M.actions) do
        local fn, extra = rhs(name, a[1])
        vim.keymap.set(
            "n",
            "<Plug>(hurl-" .. name:gsub("_", "-") .. ")",
            fn,
            vim.tbl_extend("force", { buffer = buf, desc = "Hurl: " .. a[2] }, extra)
        )
    end
    for name, t in pairs(textobjects) do
        vim.keymap.set(
            { "o", "x" },
            "<Plug>(hurl-" .. name:gsub("_", "-") .. ")",
            t[1],
            { buffer = buf, silent = true, desc = "Hurl: " .. t[2] }
        )
    end
    vim.keymap.set(
        "x",
        "<Plug>(hurl-send)",
        send_selection,
        { buffer = buf, silent = true, desc = "Hurl: Send the selected requests" }
    )
    local maps = config.options.mappings
    if not maps then
        return
    end
    for name, lhs in pairs(maps) do
        local a = M.actions[name]
        local t = textobjects[name]
        for _, key in ipairs(lhs and keys(lhs) or {}) do
            if a then
                local fn, extra = rhs(name, a[1])
                vim.keymap.set(
                    "n",
                    key,
                    fn,
                    vim.tbl_extend("force", { buffer = buf, silent = true, desc = "Hurl: " .. a[2] }, extra)
                )
            elseif t then
                vim.keymap.set({ "o", "x" }, key, t[1], { buffer = buf, silent = true, desc = "Hurl: " .. t[2] })
            end
        end
    end
    for _, key in ipairs(maps.send and keys(maps.send) or {}) do
        vim.keymap.set(
            "x",
            key,
            send_selection,
            { buffer = buf, silent = true, desc = "Hurl: Send the selected requests" }
        )
    end
    -- A "Hurl" group for the <LocalLeader> keys in which-key, when it is installed.
    local ok, wk = pcall(require, "which-key")
    if ok and type(wk.add) == "function" then
        pcall(wk.add, { { "<LocalLeader>", group = "hurl", buffer = buf } })
    end
end

--- Picks the profile the current project runs with (or none).
---@param name string|nil set it directly
function M.select_profile(name)
    local project = require("hurl.project")
    local state = require("hurl.state")
    local root = project.current_root()
    local function set(p)
        state.set_profile(root, p)
        vim.notify(p and ("Profile: " .. p) or "No profile", vim.log.levels.INFO, { title = "Hurl" })
        pcall(vim.cmd, "redrawstatus")
    end
    if name and name ~= "" then
        if name == "none" then
            return set(nil)
        end
        local known = project.profiles(root)
        if not vim.tbl_contains(known, name) then
            local list = #known > 0 and ("It has " .. table.concat(known, ", ") .. ".") or "It has none."
            vim.notify("This project has no profile " .. name .. ". " .. list, vim.log.levels.WARN, { title = "Hurl" })
            return
        end
        return set(name)
    end
    local profiles = project.profiles(root)
    if #profiles == 0 then
        vim.notify(
            'This project has no profiles (add them under "profiles" in .hurl/settings.json).',
            vim.log.levels.WARN,
            { title = "Hurl" }
        )
        return
    end
    local current = state.profile(root)
    local items = { "(none)" }
    vim.list_extend(items, profiles)
    require("hurl.pick").select(items, {
        prompt = "Hurl profile",
        format_item = function(i)
            return (i == current or (i == "(none)" and not current)) and (i .. "  ✓") or i
        end,
    }, function(choice)
        if choice then
            set(choice ~= "(none)" and choice or nil)
        end
    end)
end

--- Statusline text: "Hurl: dev" and a spinner while requests run.
function M.statusline()
    return require("hurl.run").status()
end

return M
