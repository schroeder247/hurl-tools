--- Project commands that hurl-tools does on its own: new projects and requests, OpenAPI
--- sync, configuration checks, cURL import, export, auth, and installing hurl-tools.
local project = require("hurl.project")
local results = require("hurl.results")
local state = require("hurl.state")
local tool = require("hurl.tool")

local M = {}

local function notify(msg, level)
    vim.notify(msg, level or vim.log.levels.INFO, { title = "Hurl" })
end

local function current_root()
    return project.current_root()
end

--- Shows text in a scratch split.
local function show_text(name, text, ft)
    vim.cmd("botright new")
    local buf = vim.api.nvim_get_current_buf()
    vim.bo[buf].buftype = "nofile"
    vim.bo[buf].bufhidden = "wipe"
    vim.bo[buf].swapfile = false
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, vim.split(text, "\n"))
    vim.bo[buf].modifiable = false
    if ft then
        vim.bo[buf].filetype = ft
    end
    pcall(vim.api.nvim_buf_set_name, buf, name)
    vim.keymap.set("n", "q", "<cmd>close<cr>", { buffer = buf, silent = true })
    return buf
end
M.show_text = show_text

--- Runs a hurl-tools command in a terminal split (for commands that talk to a person,
--- such as signing in).
local function terminal(args, cwd)
    local cmd = tool.cmd(args)
    if not cmd then
        return
    end
    vim.cmd("botright new")
    vim.api.nvim_win_set_height(0, 14)
    -- An empty Lua table reaches jobstart() as a list, which it refuses: no env then.
    local env = state.env(cwd)
    env = next(env) and env or nil
    if vim.fn.has("nvim-0.11") == 1 then
        vim.fn.jobstart(cmd, { cwd = cwd, env = env, term = true })
    else
        vim.fn.termopen(cmd, { cwd = cwd, env = env })
    end
    vim.cmd("startinsert")
end
M.terminal = terminal

-- ---------------------------------------------------------------------------
-- New project and request
-- ---------------------------------------------------------------------------

function M.init(dir)
    local function go(path, url, adopting)
        local args = { "init", path }
        if url and url ~= "" then
            vim.list_extend(args, { "-u", url })
        end
        tool.run(args, { cwd = vim.fn.getcwd() }, function(res)
            if res.code ~= 0 then
                notify(vim.trim(res.stderr ~= "" and res.stderr or res.stdout), vim.log.levels.ERROR)
                return
            end
            path = vim.fs.normalize(path)
            notify("Created a Hurl project in " .. vim.fn.fnamemodify(path, ":~"))
            if adopting then
                -- What still needs a value is listed here.
                vim.cmd("edit " .. vim.fn.fnameescape(vim.fs.joinpath(path, ".hurl", ".env")))
                return
            end
            -- The next thing to do is write a request; the settings need no change yet.
            M.new_request(nil, path)
        end)
    end
    local function ask_url(path)
        -- Files that are already here have their own variables: init finds them.
        local found = vim.fs.find(function(name)
            return name:match("%.hurl$") ~= nil
        end, { path = path, type = "file" })
        if #found > 0 then
            return go(path, nil, true)
        end
        require("hurl.pick").input({ prompt = "API base URL (empty for an example): " }, function(url)
            if url == nil then
                return
            end
            go(path, url)
        end)
    end
    if dir and dir ~= "" then
        return ask_url(vim.fn.fnamemodify(dir, ":p"))
    end
    require("hurl.pick").input(
        { prompt = "Project folder: ", default = vim.fn.getcwd(), completion = "dir" },
        function(path)
            if path and path ~= "" then
                ask_url(vim.fn.fnamemodify(vim.fn.expand(path), ":p"))
            end
        end
    )
end

--- The project's base URL variable (`host`, `base_url`, …), if it has one.
local function base_variable(root)
    local names = {}
    local f = io.open(vim.fs.joinpath(root, ".hurl", ".env"), "r")
    if f then
        for l in f:lines() do
            local n = l:match("^%s*export%s+([%w_%-]+)%s*=") or l:match("^%s*([%w_%-]+)%s*=")
            if n then
                names[n] = true
            end
        end
        f:close()
    end
    local s = project.settings(root)
    if type(s.variables) == "table" and type(s.variables.inline) == "table" then
        for n in pairs(s.variables.inline) do
            names[n] = true
        end
    end
    for _, n in ipairs({ "host", "HOST", "base", "base_url", "baseUrl", "BASE_URL" }) do
        if names[n] then
            return n
        end
    end
end

--- Base URL variables with their values: { name = "https://…" }.
local function url_variables(root)
    local out = {}
    local f = io.open(vim.fs.joinpath(root, ".hurl", ".env"), "r")
    if f then
        for l in f:lines() do
            local n, v = l:match("^%s*([%w_%-]+)%s*=%s*(.-)%s*$")
            if n and v then
                v = v:gsub('^"(.*)"$', "%1"):gsub("^'(.*)'$", "%1")
                if v:match("^https?://") then
                    out[n] = v:gsub("/$", "")
                end
            end
        end
        f:close()
    end
    local s = project.settings(root)
    if type(s.variables) == "table" and type(s.variables.inline) == "table" then
        for n, v in pairs(s.variables.inline) do
            if type(v) == "string" and v:match("^https?://") then
                out[n] = v:gsub("/$", "")
            end
        end
    end
    return out
end

---@param name? string the file's name, or a path
---@param into? string the folder (default: the current .hurl file's, else the project)
function M.new_request(name, into)
    local here = vim.api.nvim_buf_get_name(0)
    local dir = into or (vim.bo.filetype == "hurl" and here ~= "") and vim.fs.dirname(here) or current_root()
    local function create(n)
        if not n or vim.trim(n) == "" then
            return
        end
        n = vim.trim(n):gsub("^~/", vim.pesc(vim.uv.os_homedir() or "~") .. "/")
        if not n:match("%.hurl$") then
            n = n .. ".hurl"
        end
        local path = n:match("^/") and n or vim.fs.joinpath(dir, n)
        if vim.fn.filereadable(path) == 1 then
            vim.cmd("edit " .. vim.fn.fnameescape(path))
            notify(vim.fs.basename(path) .. " already exists: opened it.")
            return
        end
        local base = base_variable(project.root(path))
        -- `:Hurl new orders` starts at /orders: the name is most often the resource's.
        local stem = vim.fs.basename(path):gsub("%.hurl$", ""):gsub("^_", "")
        local at = stem:match("^[%w%-%.]+$") and stem ~= "request" and ("/" .. stem) or "/"
        local text = { "GET " .. (base and ("{{" .. base .. "}}") or "https://example.org") .. at, "HTTP 200" }
        local made, err = pcall(function()
            vim.fn.mkdir(vim.fs.dirname(path), "p")
            vim.fn.writefile(text, path)
        end)
        if not made then
            return notify(
                "Couldn't create " .. path .. ": " .. (tostring(err):match("E%d+:.*") or err),
                vim.log.levels.ERROR
            )
        end
        vim.cmd("edit " .. vim.fn.fnameescape(path))
        vim.api.nvim_win_set_cursor(0, { 1, #text[1] })
    end
    if name and name ~= "" then
        return create(name)
    end
    require("hurl.pick").input(
        { prompt = "New request file (in " .. vim.fn.fnamemodify(dir, ":~:.") .. "): ", default = "request.hurl" },
        create
    )
end

--- A scratch file for trying requests, one per project: .hurl/cache/scratch.hurl, which
--- uses the project's settings and variables and isn't committed (.hurl/cache/ is ignored).
function M.scratch()
    local root = current_root()
    local path = vim.fs.joinpath(root, ".hurl", "cache", "scratch.hurl")
    if vim.fn.filereadable(path) == 0 then
        local base = base_variable(root)
        vim.fn.mkdir(vim.fs.dirname(path), "p")
        vim.fn.writefile({
            "# Scratch requests: try things here (it lives in .hurl/cache/, so it isn't committed).",
            "# <CR> on a request sends it (<LocalLeader>r runs the file).",
            "",
            base and ("GET {{" .. base .. "}}") or "GET https://example.org",
            "HTTP *",
        }, path)
    end
    vim.cmd("edit " .. vim.fn.fnameescape(path))
end

-- ---------------------------------------------------------------------------
-- cURL, export
-- ---------------------------------------------------------------------------

--- Hurl from cURL command lines, with the project's base URL written as its variable.
function M.tidy_imported(text, root)
    local vars = url_variables(root)
    local names = vim.tbl_keys(vars)
    table.sort(names, function(a, b)
        return #vars[a] > #vars[b]
    end)
    local out = {}
    for _, l in ipairs(vim.split(text, "\n")) do
        local method, url = l:match("^(%u+)%s+(%S+)%s*$")
        if method and url then
            for _, n in ipairs(names) do
                local v = vars[n]
                if url:sub(1, #v) == v and (url:len() == #v or url:sub(#v + 1, #v + 1):match("[/?#]")) then
                    l = method .. " {{" .. n .. "}}" .. url:sub(#v + 1)
                    break
                end
            end
        end
        table.insert(out, l)
    end
    return out
end

--- Converts cURL command lines (the clipboard, a register, or the selection) to Hurl and
--- puts them below the cursor.
---@param source string|nil register name, default "+"
function M.paste_curl(source, line1, line2)
    local text
    if line1 and line2 then
        text = table.concat(vim.api.nvim_buf_get_lines(0, line1 - 1, line2, false), "\n")
    else
        source = source or (vim.fn.has("clipboard") == 1 and "+" or '"')
        text = vim.fn.getreg(source)
        if text == "" then
            text = vim.fn.getreg('"')
        end
    end
    if not text:match("curl") then
        notify("Copy a cURL command first (the clipboard has none).", vim.log.levels.WARN)
        return
    end
    local root = current_root()
    local buf = vim.api.nvim_get_current_buf()
    local row = vim.api.nvim_win_get_cursor(0)[1]
    tool.run({ "import", "curl", "-" }, { cwd = root, stdin = text }, function(res)
        if res.code ~= 0 then
            notify(vim.trim(res.stderr), vim.log.levels.ERROR)
            return
        end
        local lines = M.tidy_imported(vim.trim(res.stdout), root)
        if line1 and line2 then
            local above = vim.api.nvim_buf_get_lines(buf, line1 - 2, line1 - 1, false)[1]
            if line1 > 1 and vim.trim(above or "") ~= "" and vim.trim(above):sub(1, 1) ~= "#" then
                table.insert(lines, 1, "")
            end
            row = line1 - 1
            vim.api.nvim_buf_set_lines(buf, line1 - 1, line2, false, lines)
        else
            local cur = vim.api.nvim_buf_get_lines(buf, row - 1, row, false)[1] or ""
            if vim.trim(cur) ~= "" then
                table.insert(lines, 1, "")
            end
            vim.api.nvim_buf_set_lines(buf, row, row, false, lines)
        end
        -- On the new request, ready to send.
        if vim.api.nvim_get_current_buf() == buf then
            pcall(vim.api.nvim_win_set_cursor, 0, { row + (lines[1] == "" and 2 or 1), 0 })
        end
        notify("Pasted " .. #lines .. " lines of Hurl.")
    end)
end

function M.export(format)
    format = format ~= "" and format or "json"
    if format ~= "json" and format ~= "html" then
        notify("Export as json or html.", vim.log.levels.WARN)
        return
    end
    local file = vim.api.nvim_buf_get_name(0)
    if vim.bo.filetype ~= "hurl" or file == "" then
        return notify("Open a .hurl file first.", vim.log.levels.WARN)
    end
    if not project.save(file) then
        return
    end
    local args = { "export", format, file }
    if format == "html" then
        table.insert(args, "--standalone")
    end
    tool.run(args, { cwd = project.root(file) }, function(res)
        if res.code ~= 0 then
            notify(vim.trim(res.stderr), vim.log.levels.ERROR)
            return
        end
        if format == "html" then
            local out = vim.fn.fnamemodify(file, ":r") .. ".html"
            require("hurl.pick").input({ prompt = "Save HTML as: ", default = out, completion = "file" }, function(p)
                if p and p ~= "" then
                    vim.fn.writefile(vim.split(res.stdout, "\n"), vim.fn.expand(p))
                    notify("Saved " .. p)
                end
            end)
        else
            show_text("hurl://export/" .. vim.fs.basename(file) .. ".json", res.stdout, "json")
        end
    end)
end

-- ---------------------------------------------------------------------------
-- Check, sync
-- ---------------------------------------------------------------------------

M.ns_check = vim.api.nvim_create_namespace("hurl.check")

--- `hurl-tools check`: problems in the project's .hurl/ configuration, in the quickfix
--- list and as diagnostics in open buffers.
function M.check(dir, quiet)
    local root = dir and dir ~= "" and vim.fn.fnamemodify(dir, ":p") or current_root()
    tool.run({ "check", "--json", "--root", root }, { cwd = root }, function(res)
        local ok, doc = pcall(vim.json.decode, res.stdout)
        if not ok or type(doc) ~= "table" then
            notify("hurl-tools check failed: " .. vim.trim(res.stderr), vim.log.levels.ERROR)
            return
        end
        local items, by_file = {}, {}
        for _, f in ipairs(doc.findings or {}) do
            local path = results.norm(vim.fs.joinpath(root, f.file))
            local sev = f.severity == "error" and "E" or (f.severity == "warning" and "W" or "I")
            table.insert(items, {
                filename = path,
                lnum = f.line + 1,
                col = f.column + 1,
                end_lnum = f.endLine and f.endLine + 1 or nil,
                end_col = f.endColumn and f.endColumn + 1 or nil,
                text = f.message,
                type = sev,
            })
            by_file[path] = by_file[path] or {}
            table.insert(by_file[path], {
                lnum = f.line,
                col = f.column,
                end_lnum = f.endLine,
                end_col = f.endColumn,
                severity = ({ E = 1, W = 2, I = 3 })[sev],
                source = "Hurl config",
                message = f.message,
                code = f.code,
                user_data = { suggestion = f.suggestion },
            })
        end
        -- Diagnostics in open buffers; cleared where the problem is gone.
        for _, b in ipairs(vim.api.nvim_list_bufs()) do
            if vim.api.nvim_buf_is_loaded(b) then
                local name = vim.api.nvim_buf_get_name(b)
                if name ~= "" and results.norm(name):sub(1, #results.norm(root)) == results.norm(root) then
                    vim.diagnostic.set(M.ns_check, b, by_file[results.norm(name)] or {})
                end
            end
        end
        vim.fn.setqflist({}, " ", { title = "Hurl: check " .. vim.fn.fnamemodify(root, ":~"), items = items })
        if #items == 0 then
            if not quiet then
                notify("The project's configuration has no problems.")
            end
        else
            notify(
                #items .. (#items == 1 and " problem" or " problems") .. " in the project's configuration.",
                vim.log.levels.WARN
            )
            if not quiet then
                vim.cmd("botright copen")
            end
        end
    end)
end

--- `hurl-tools sync`: shows the plan first (requests and schemas from OpenAPI sources),
--- then applies it when you agree.
---@param from string|nil an OpenAPI file or URL (default: the sources in settings.json)
function M.sync(from)
    local root = current_root()
    local base = { "sync", "--root", root }
    if from and from ~= "" then
        vim.list_extend(base, { "--from", from, "--save" })
    end
    local preview = vim.deepcopy(base)
    table.insert(preview, "--dry-run")
    tool.run(preview, { cwd = root }, function(res)
        local text = vim.trim(res.stdout .. (res.stderr ~= "" and ("\n" .. res.stderr) or ""))
        if res.code ~= 0 then
            notify(text, vim.log.levels.ERROR)
            return
        end
        if text:match("[Nn]othing to") or text:match("up to date") then
            notify(text)
            return
        end
        local buf = show_text("hurl://sync-plan", text, "markdown")
        -- Draw the plan before asking, so it is on screen while the question is.
        vim.schedule(function()
            vim.cmd("redraw")
            require("hurl.pick").select(
                { "Apply", "Cancel" },
                { prompt = "Apply this sync (the plan is shown)?" },
                function(choice)
                    if vim.api.nvim_buf_is_valid(buf) then
                        pcall(vim.api.nvim_buf_delete, buf, { force = true })
                    end
                    if choice ~= "Apply" then
                        return
                    end
                    tool.run(base, { cwd = root }, function(done)
                        local msg = vim.trim(done.stdout .. "\n" .. done.stderr)
                        notify(
                            msg ~= "" and msg or "Synced.",
                            done.code == 0 and vim.log.levels.INFO or vim.log.levels.ERROR
                        )
                        vim.cmd("checktime")
                    end)
                end
            )
        end)
    end)
end

-- ---------------------------------------------------------------------------
-- Auth
-- ---------------------------------------------------------------------------

M.auth_actions = { "status", "login", "refresh", "logout", "claims" }

function M.auth(action)
    action = action ~= "" and action or "status"
    if not vim.tbl_contains(M.auth_actions, action) then
        notify("Auth: " .. table.concat(M.auth_actions, ", "), vim.log.levels.WARN)
        return
    end
    local root = current_root()
    local args = { "auth", action, "--root", root }
    local p = state.profile(root)
    if p then
        vim.list_extend(args, { "--profile", p })
    end
    if action == "login" then
        -- Sign-in can open a browser or show a device code: give it a terminal.
        return terminal(args, root)
    end
    tool.run(args, { cwd = root, env = state.env(root) }, function(res)
        local text = vim.trim(res.stdout ~= "" and res.stdout or res.stderr)
        if action == "status" or action == "claims" then
            show_text("hurl://auth-" .. action, text, "json")
        else
            notify(
                text ~= "" and text or ("auth " .. action .. " done"),
                res.code == 0 and vim.log.levels.INFO or vim.log.levels.ERROR
            )
        end
    end)
end

-- ---------------------------------------------------------------------------
-- Install
-- ---------------------------------------------------------------------------

M.install_url = "https://raw.githubusercontent.com/schroeder247/hurl-tools/main/scripts/install.sh"

--- Installs hurl-tools from the newest GitHub release into Neovim's data folder (the
--- download is checked against the release's SHA256SUMS).
function M.install(version)
    if vim.fn.has("win32") == 1 then
        notify(
            "On Windows, download hurl-tools from https://github.com/schroeder247/hurl-tools/releases and put it on PATH (or set setup({ cmd = ... })).",
            vim.log.levels.WARN
        )
        return
    end
    if vim.fn.executable("curl") == 0 or vim.fn.executable("bash") == 0 then
        notify("Installing needs curl and bash.", vim.log.levels.ERROR)
        return
    end
    local dir = tool.install_dir()
    vim.fn.mkdir(dir, "p")
    notify("Installing hurl-tools into " .. vim.fn.fnamemodify(dir, ":~") .. " …")
    local env = { HURL_TOOLS_INSTALL_DIR = dir }
    if version and version ~= "" then
        env.HURL_TOOLS_VERSION = version:gsub("^v", "")
    end
    vim.system(
        { "bash", "-c", "set -o pipefail; curl -fsSL " .. M.install_url .. " | bash" },
        { env = env, text = true },
        vim.schedule_wrap(function(res)
            tool.reset()
            if res.code ~= 0 then
                notify(
                    "Install failed:\n" .. vim.trim((res.stderr or "") .. "\n" .. (res.stdout or "")),
                    vim.log.levels.ERROR
                )
                return
            end
            local v = tool.version()
            notify("Installed hurl-tools " .. (v or "") .. ". Reopen .hurl files to start the language server.")
        end)
    )
end

return M
