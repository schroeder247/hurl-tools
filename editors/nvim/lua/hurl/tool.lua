--- Finding and running the hurl-tools binary.
local config = require("hurl.config")

local M = {}

local uv = vim.uv or vim.loop
local is_windows = vim.fn.has("win32") == 1
local exe = is_windows and "hurl-tools.exe" or "hurl-tools"

--- Where `:Hurl install` puts the binaries.
function M.install_dir()
    return vim.fs.joinpath(vim.fn.stdpath("data"), "hurl-tools", "bin")
end

local function executable(p)
    return p and p ~= "" and vim.fn.executable(p) == 1
end

--- hurl-tools inside a VS Code (or Cursor, VSCodium) extension folder, newest first.
local function from_vscode()
    local home = uv.os_homedir()
    local found = {}
    for _, dir in ipairs({ ".vscode", ".vscode-server", ".vscode-oss", ".cursor", ".windsurf" }) do
        local pattern = vim.fs.joinpath(home, dir, "extensions", "schroeder247.hurl-*", "bin", exe)
        for _, p in ipairs(vim.fn.glob(pattern, true, true)) do
            table.insert(found, p)
        end
    end
    table.sort(found, function(a, b)
        return vim.version.cmp(a:match("hurl%-(%d+%.%d+%.%d+)") or "0.0.0", b:match("hurl%-(%d+%.%d+%.%d+)") or "0.0.0")
            > 0
    end)
    for _, p in ipairs(found) do
        if executable(p) then
            return p
        end
    end
end

local cached

--- The hurl-tools command, and where it was found; nil when there is none.
---@return string|nil path, string|nil source
--- Puts the folder of a hurl-tools found off PATH on this Neovim's PATH, so `:terminal`
--- and `:!` run the same `hurl-tools` (and `hurl-lsp`, `hurl-runner`) as the plugin.
local function share(p)
    if not p or vim.fn.exepath(exe) == p then
        return
    end
    local dir = vim.fs.dirname(p)
    local sep = vim.fn.has("win32") == 1 and ";" or ":"
    if not (sep .. (vim.env.PATH or "") .. sep):find(sep .. dir .. sep, 1, true) then
        vim.env.PATH = dir .. sep .. (vim.env.PATH or "")
    end
end

function M.path()
    local p, source = M.find()
    if p and source ~= "PATH" then
        pcall(share, p)
    end
    return p, source
end

function M.find()
    local configured = config.options.cmd
    if configured and configured ~= "" then
        local p = vim.fn.expand(configured)
        if executable(p) then
            return vim.fn.exepath(p) ~= "" and vim.fn.exepath(p) or p, "setup({ cmd })"
        end
        return nil, "setup({ cmd }) names " .. configured .. ", which isn't executable"
    end
    if cached and executable(cached[1]) then
        return cached[1], cached[2]
    end
    local candidates = {
        { vim.fn.exepath(exe), "PATH" },
        { vim.fs.joinpath(M.install_dir(), exe), ":Hurl install" },
    }
    for _, c in ipairs(candidates) do
        if executable(c[1]) then
            cached = c
            return c[1], c[2]
        end
    end
    local v = from_vscode()
    if v then
        cached = { v, "the VS Code extension" }
        return v, cached[2]
    end
    return nil, nil
end

function M.reset()
    cached = nil
end

--- Tells the user hurl-tools is missing, once per session.
local warned = false
function M.missing()
    if not warned then
        warned = true
        vim.notify(
            "hurl-tools not found. Run :Hurl install, put it on PATH, or set setup({ cmd = ... }). See :checkhealth hurl.",
            vim.log.levels.WARN,
            { title = "Hurl" }
        )
    end
end

--- The whole command line for a hurl-tools subcommand, or nil (after a warning).
---@param args string[]
---@return string[]|nil
function M.cmd(args)
    local p = M.path()
    if not p then
        M.missing()
        return nil
    end
    local out = { p }
    vim.list_extend(out, args)
    return out
end

--- Runs hurl-tools asynchronously. `on_exit` gets { code, stdout, stderr } on the main loop.
---@param args string[]
---@param opts { cwd?: string, env?: table<string,string>, stdin?: string }|nil
---@param on_exit fun(res: { code: integer, stdout: string, stderr: string })
---@return vim.SystemObj|nil
function M.run(args, opts, on_exit)
    local cmd = M.cmd(args)
    if not cmd then
        return nil
    end
    opts = opts or {}
    -- With `on_stderr`, Hurl's output also streams to it as it comes (the run log).
    local err_parts = {}
    local stderr
    if opts.on_stderr then
        stderr = function(_, data)
            if data then
                table.insert(err_parts, data)
                vim.schedule(function()
                    opts.on_stderr(data)
                end)
            end
        end
    end
    local ok, obj = pcall(
        vim.system,
        cmd,
        {
            cwd = opts.cwd,
            env = opts.env,
            stdin = opts.stdin,
            text = true,
            stderr = stderr,
        },
        vim.schedule_wrap(function(res)
            on_exit({
                code = res.code,
                stdout = res.stdout or "",
                stderr = stderr and table.concat(err_parts) or res.stderr or "",
                signal = res.signal,
            })
        end)
    )
    if not ok then
        vim.notify("Hurl: could not start hurl-tools: " .. tostring(obj), vim.log.levels.ERROR, { title = "Hurl" })
        return nil
    end
    return obj
end

--- Runs hurl-tools and waits (for short commands such as `profiles`).
---@return { code: integer, stdout: string, stderr: string }|nil
function M.run_sync(args, opts, timeout)
    local cmd = M.cmd(args)
    if not cmd then
        return nil
    end
    opts = opts or {}
    local ok, obj = pcall(vim.system, cmd, { cwd = opts.cwd, env = opts.env, stdin = opts.stdin, text = true })
    if not ok then
        return nil
    end
    local res = obj:wait(timeout or 10000)
    return { code = res.code, stdout = res.stdout or "", stderr = res.stderr or "" }
end

--- `hurl-tools --version`, e.g. "0.1.0".
function M.version()
    local res = M.run_sync({ "--version" }, nil, 5000)
    if res and res.code == 0 then
        return vim.trim(res.stdout):match("(%d+%.%d+%.%d+[%w%.%-]*)") or vim.trim(res.stdout)
    end
end

return M
