--- Debugging with nvim-dap (`hurl-tools dap`): breakpoints on requests, stepping
--- request by request or into one, captures and the response as variables, Hurl in the
--- REPL, and breakpoints in JavaScript hooks when a `pwa-node` adapter (js-debug) is set up.
local project = require("hurl.project")
local state = require("hurl.state")
local tool = require("hurl.tool")

local M = {}

local function notify(msg, level)
    vim.notify(msg, level or vim.log.levels.INFO, { title = "Hurl" })
end

--- The adapter's process environment: Neovim's, plus the project's secrets.
local function environment(root)
    local env = vim.fn.environ()
    for k, v in pairs(state.env(root)) do
        env[k] = v
    end
    local list = {}
    for k, v in pairs(env) do
        table.insert(list, k .. "=" .. v)
    end
    return list
end

--- Registers the `hurl` adapter and configurations with nvim-dap. Returns false when
--- nvim-dap isn't installed.
function M.setup()
    local ok, dap = pcall(require, "dap")
    if not ok then
        return false
    end
    dap.adapters.hurl = function(callback, conf)
        local path = tool.path()
        if not path then
            tool.missing()
            return
        end
        local root = conf.cwd or project.root(conf.program)
        callback({
            type = "executable",
            command = path,
            args = { "dap" },
            options = { cwd = root, env = environment(root) },
        })
    end
    -- The REPL shows a response's text on one line and then as a tree: the tree is enough.
    dap.listeners.before.evaluate["hurl.nvim"] = function(session, _, response, request)
        if session.config.type ~= "hurl" or type(response) ~= "table" or type(request) ~= "table" then
            return
        end
        if request.context == "repl" and (response.variablesReference or 0) > 0 then
            response.result = tostring(response.result or ""):match("^[^\n]*")
        end
        -- `save` wrote to the file: show it.
        if request.context == "repl" and vim.trim(request.expression or ""):match("^save%f[%W]") then
            vim.schedule(function()
                pcall(vim.cmd, "silent! checktime")
            end)
        end
    end
    local function program()
        return vim.api.nvim_buf_get_name(0)
    end
    local function profile()
        return state.profile(project.root(vim.api.nvim_buf_get_name(0))) or nil
    end
    local function cwd()
        return project.root(vim.api.nvim_buf_get_name(0))
    end
    -- Session variables (:Hurl var): nil when there are none (an empty Lua table is a list).
    local function variables()
        local vars = state.variables(project.root(vim.api.nvim_buf_get_name(0)))
        return next(vars) and vim.deepcopy(vars) or nil
    end
    local function debug_scripts()
        return dap.adapters["pwa-node"] ~= nil
    end
    dap.configurations.hurl = dap.configurations.hurl or {}
    local existing = {}
    for _, c in ipairs(dap.configurations.hurl) do
        existing[c.name] = true
    end
    local defaults = {
        {
            type = "hurl",
            request = "launch",
            name = "Debug Hurl file",
            program = program,
            cwd = cwd,
            profile = profile,
            variables = variables,
            debugScripts = debug_scripts,
        },
        {
            type = "hurl",
            request = "launch",
            name = "Debug Hurl file, stop at the first request",
            program = program,
            cwd = cwd,
            profile = profile,
            variables = variables,
            stopOnEntry = true,
            debugScripts = debug_scripts,
        },
    }
    for _, c in ipairs(defaults) do
        if not existing[c.name] then
            table.insert(dap.configurations.hurl, c)
        end
    end
    return true
end

--- Starts debugging a file; with `stop_at_line`, pauses at the request on that line.
---@param opts { file?: string, stop_at_line?: integer }|nil
function M.debug(opts)
    opts = opts or {}
    local ok, dap = pcall(require, "dap")
    if not ok then
        notify("Debugging needs nvim-dap (https://github.com/mfussenegger/nvim-dap).", vim.log.levels.WARN)
        return
    end
    M.setup()
    local file = opts.file or vim.api.nvim_buf_get_name(0)
    if not file:match("%.hurl$") then
        return notify("Open a .hurl file first.", vim.log.levels.WARN)
    end
    if not project.save(file) then
        return
    end
    local root = project.root(file)
    local vars = state.variables(root)
    local conf = {
        type = "hurl",
        request = "launch",
        name = "Debug " .. vim.fs.basename(file),
        program = file,
        cwd = root,
        profile = state.profile(root),
        variables = next(vars) and vim.deepcopy(vars) or nil,
        debugScripts = dap.adapters["pwa-node"] ~= nil,
    }
    if opts.stop_at_line then
        conf.stopAtLine = opts.stop_at_line
    end
    -- As a run does: ask for the secrets it uses that aren't set.
    require("hurl.run").ensure_secrets(root, function(ready)
        if ready then
            dap.run(conf)
        end
    end, { file })
end

--- Debugs every request up to the one under the cursor, and stops there.
function M.debug_to_cursor()
    local file, e = require("hurl.run").request_at_cursor()
    if e then
        M.debug({ file = file, stop_at_line = e.line })
    end
end

return M
