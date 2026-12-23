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

--- Runs `<p> --version`: its version ("?" when it didn't answer in time), or nil for a
--- hurl-tools from before there was a version, which has no `run` or `lsp` either.
local function probe(p)
    local ok, res = pcall(function()
        return vim.system({ p, "--version" }, { text = true }):wait(5000)
    end)
    if not ok then
        return nil
    end
    if res.code == 0 then
        return vim.trim(res.stdout or ""):match("(%d+%.%d+%.%d+[%w%.%-]*)") or "?"
    end
    return res.code == 124 and "?" or nil
end

--- Puts the folder of a hurl-tools found off PATH on this Neovim's PATH, so `:terminal`
--- and `:!` run the same `hurl-tools` (and `hurl-lsp`, `hurl-runner`) as the plugin.
local function share(p)
    if not p or vim.fn.exepath(exe) == p then
        return
    end
    local dir = vim.fs.dirname(p)
    local sep = vim.fn.has("win32") == 1 and ";" or ":"
    vim.env.PATH = dir .. sep .. (vim.env.PATH or "")
end

--- The hurl-tools command, and where it was found; nil when there is none.
---@return string|nil path, string|nil source
function M.path()
    local p, source = M.find()
    if p and source ~= "PATH" then
        pcall(share, p)
    end
    return p, source
end

--- Whether version `a` is newer than `b`. Unknown versions are not.
function M.newer(a, b)
    local ok, order = pcall(vim.version.cmp, a, b)
    return ok and order > 0
end

--- A hurl-tools on PATH that find() passed over because it is too old to use, for messages.
---@type string|nil
M.too_old = nil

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
    M.too_old = nil
    local on_path = vim.fn.exepath(exe)
    local installed = vim.fs.joinpath(M.install_dir(), exe)
    if executable(on_path) then
        local version = probe(on_path)
        if not version then
            M.too_old = on_path
        elseif not (executable(installed) and M.newer(probe(installed), version)) then
            cached = { on_path, "PATH" }
            return on_path, "PATH"
        end
    end
    if executable(installed) then
        cached = { installed, ":Hurl install" }
        return installed, cached[2]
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
            (
                M.too_old
                    and "The hurl-tools at " .. vim.fn.fnamemodify(M.too_old, ":~") .. " is too old for this plugin."
                or "hurl-tools not found."
            )
                .. " Run :Hurl install, put it on PATH, or set setup({ cmd = ... }). See :checkhealth hurl.",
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
