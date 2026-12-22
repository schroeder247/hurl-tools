--- The Hurl language server (`hurl-tools lsp`): completion, hover, diagnostics, go to
--- definition, references, symbols, formatting and semantic highlighting, for .hurl
--- files and a project's .hurl/.env files. Needs no nvim-lspconfig.
local config = require("hurl.config")
local project = require("hurl.project")
local state = require("hurl.state")
local tool = require("hurl.tool")

local M = {}

M.name = "hurl"

local function clients(opts)
    opts = vim.tbl_extend("force", { name = M.name }, opts or {})
    if vim.lsp.get_clients then
        return vim.lsp.get_clients(opts)
    end
    return vim.lsp.get_active_clients(opts)
end
M.clients = clients

--- Commands the server's code lenses name, so `vim.lsp.codelens.run()` works.
local function register_commands()
    local commands = vim.lsp.commands
    commands["hurl.runEntry"] = function(cmd)
        local args = cmd.arguments or {}
        local file, line = args[1], args[3]
        if file and line then
            require("hurl.run").execute({ file = file, at_line = line, label = "request at line " .. line })
        end
    end
    commands["hurl.runFile"] = function(cmd)
        local file = (cmd.arguments or {})[1]
        require("hurl.run").run_file(file)
    end
    commands["hurl.debugEntry"] = function(cmd)
        local args = cmd.arguments or {}
        require("hurl.dap").debug({ file = args[1], stop_at_line = args[3] })
    end
    commands["hurl.debugFile"] = function(cmd)
        require("hurl.dap").debug({ file = (cmd.arguments or {})[1] })
    end
    -- After a header name or a script line is completed, the server asks for the next
    -- suggestions (the header's values, the scripts).
    commands["editor.action.triggerSuggest"] = function()
        vim.schedule(function()
            if vim.api.nvim_get_mode().mode:sub(1, 1) ~= "i" then
                return
            end
            if vim.lsp.completion and vim.lsp.completion.get then
                vim.lsp.completion.get()
            elseif vim.bo.omnifunc ~= "" then
                vim.api.nvim_feedkeys(vim.keycode("<C-x><C-o>"), "n", false)
            end
        end)
    end
end

local registered = false

--- What the rest of the setup says every server gets, the way vim.lsp.enable() servers
--- get it: capabilities, settings and handlers from vim.lsp.config('*') and
--- vim.lsp.config('hurl') (0.11+), and the capabilities of a loaded completion plugin
--- (blink.cmp, nvim-cmp), so its snippets and resolve work. `lsp_opts` still wins.
function M.shared_config()
    local out = { capabilities = vim.lsp.protocol.make_client_capabilities() }
    local function take(c)
        if type(c) ~= "table" then
            return
        end
        for _, k in ipairs({ "capabilities", "settings", "handlers" }) do
            if type(c[k]) == "table" then
                out[k] = vim.tbl_deep_extend("force", out[k] or {}, c[k])
            end
        end
    end
    if type(vim.lsp.config) == "table" then
        for _, name in ipairs({ "*", M.name }) do
            local ok, c = pcall(function()
                return vim.lsp.config[name]
            end)
            take(ok and c or nil)
        end
    end
    if package.loaded["blink.cmp"] then
        local ok, caps = pcall(function()
            return require("blink.cmp").get_lsp_capabilities()
        end)
        take(ok and { capabilities = caps } or nil)
    elseif package.loaded["cmp_nvim_lsp"] then
        local ok, caps = pcall(function()
            return require("cmp_nvim_lsp").default_capabilities()
        end)
        take(ok and { capabilities = caps } or nil)
    end
    return out
end

--- Starts (or reuses) the language server for a buffer.
function M.attach(buf)
    if not config.options.lsp then
        return
    end
    local name = vim.api.nvim_buf_get_name(buf)
    if name == "" or name:match("^%a+://") then
        return
    end
    local path = tool.path()
    if not path then
        tool.missing()
        return
    end
    if not registered then
        registered = true
        register_commands()
    end
    local root = project.root(name)
    local user = config.options.lsp_opts or {}
    local on_attach = user.on_attach
    local client_config = vim.tbl_deep_extend("force", M.shared_config(), {
        name = M.name,
        cmd = { path, "lsp" },
        root_dir = root,
        workspace_folders = { { uri = vim.uri_from_fname(root), name = vim.fs.basename(root) } },
        -- Run results come from this plugin (they are fresher than .hurl/cache), so the
        -- server leaves them out; hovers use the profile each project runs with.
        init_options = { runDiagnostics = false, activeProfiles = state.profiles() },
    }, user)
    client_config.on_attach = function(client, bufnr)
        if config.options.format_on_save then
            vim.api.nvim_create_autocmd("BufWritePre", {
                buffer = bufnr,
                group = vim.api.nvim_create_augroup("hurl.format." .. bufnr, { clear = true }),
                callback = function()
                    vim.lsp.buf.format({ bufnr = bufnr, id = client.id, timeout_ms = 3000 })
                end,
            })
        end
        if config.options.codelens then
            M.codelens(bufnr)
        end
        M.completion(client, bufnr)
        if on_attach then
            on_attach(client, bufnr)
        end
    end
    vim.lsp.start(client_config, {
        bufnr = buf,
        reuse_client = function(client, conf)
            return client.name == conf.name and client.config.root_dir == conf.root_dir
        end,
    })
end

--- Language servers that read a JSON file's "$schema" themselves.
local JSON_SERVERS = { "jsonls", "json-lsp", "vscode-json-language-server", "vscode-json-languageserver" }

--- Starts the server for a settings.json, and leaves it to a JSON language server when one
--- attaches, before or after.
function M.attach_settings(buf)
    local function json_server()
        for _, name in ipairs(JSON_SERVERS) do
            if #clients({ name = name, bufnr = buf }) > 0 then
                return true
            end
        end
        return false
    end
    vim.api.nvim_create_autocmd("LspAttach", {
        buffer = buf,
        group = vim.api.nvim_create_augroup("hurl.settings_json." .. buf, { clear = true }),
        callback = function()
            vim.schedule(function()
                if vim.api.nvim_buf_is_valid(buf) and json_server() then
                    for _, c in ipairs(clients({ bufnr = buf })) do
                        vim.lsp.buf_detach_client(buf, c.id)
                        vim.diagnostic.reset(vim.lsp.diagnostic.get_namespace(c.id), buf)
                    end
                end
            end)
        end,
    })
    if not json_server() then
        M.attach(buf)
    end
end

--- Shows the server's code lenses (Run, Debug) above requests, kept up to date.
function M.codelens(bufnr)
    local cl = vim.lsp.codelens
    if cl.enable then
        -- Neovim 0.12+: lenses refresh on their own.
        cl.enable(true, { bufnr = bufnr })
        return
    end
    pcall(cl.refresh, { bufnr = bufnr })
    vim.api.nvim_create_autocmd({ "BufEnter", "InsertLeave", "TextChanged" }, {
        buffer = bufnr,
        group = vim.api.nvim_create_augroup("hurl.codelens." .. bufnr, { clear = true }),
        callback = function()
            pcall(cl.refresh, { bufnr = bufnr })
        end,
    })
end

--- Tells running servers which profile a project now uses (hovers show its values).
state.on_profile(function(root, profile)
    for _, c in ipairs(clients()) do
        pcall(function()
            local params = { root = root, profile = profile or vim.NIL }
            if vim.fn.has("nvim-0.11") == 1 then
                c:notify("hurl/activeProfile", params)
            else
                c.notify("hurl/activeProfile", params)
            end
        end)
    end
end)

function M.restart()
    local bufs = {}
    for _, c in ipairs(clients()) do
        for b in pairs(c.attached_buffers or {}) do
            table.insert(bufs, b)
        end
        if vim.fn.has("nvim-0.11") == 1 then
            c:stop()
        else
            c.stop()
        end
    end
    vim.defer_fn(function()
        for _, b in ipairs(bufs) do
            if vim.api.nvim_buf_is_valid(b) then
                M.attach(b)
            end
        end
    end, 500)
end

--- Formats the current buffer through the server.
function M.format()
    vim.lsp.buf.format({ name = M.name, timeout_ms = 5000 })
end

--- Completion plugins that bring their own popup; with one loaded, the plugin stays out.
local COMPLETION_PLUGINS = { "cmp", "blink.cmp", "coq", "mini.completion", "care" }

--- Suggestions as you type with Neovim's own completion, unless a completion plugin is
--- loaded or `completion = false`: Neovim 0.12+ ('autocomplete' from the server), else 0.11
--- (after the server's trigger characters). Older versions keep <C-x><C-o>.
function M.completion(client, bufnr)
    if config.options.completion == false or not vim.lsp.completion then
        return
    end
    for _, name in ipairs(COMPLETION_PLUGINS) do
        if package.loaded[name] then
            return
        end
    end
    -- lazy.nvim loads completion plugins on InsertEnter (LazyVim, kickstart): one that is
    -- set up but not loaded yet will bring its own popup too.
    local ok, lazy = pcall(require, "lazy.core.config")
    if ok and type(lazy.plugins) == "table" then
        for _, name in ipairs({ "blink.cmp", "nvim-cmp", "coq_nvim", "mini.completion", "care.nvim" }) do
            if lazy.plugins[name] then
                return
            end
        end
    end
    local auto = vim.fn.exists("+autocomplete") == 1
    vim.lsp.completion.enable(true, client.id, bufnr, { autotrigger = not auto })
    if auto then
        -- 'complete' takes "o" only since 0.12, as 'autocomplete' does.
        vim.bo[bufnr].complete = "o"
        vim.bo[bufnr].autocomplete = true
    end
    -- A menu that doesn't take over typing; buffer-local where Neovim allows it.
    pcall(function()
        vim.bo[bufnr].completeopt = "menuone,noselect,popup,fuzzy"
    end)
end

return M
