--- Script hooks from Neovim: `:Hurl hook` adds one to the request under the cursor, and
--- scripts get the same IntelliSense as in VS Code from your JavaScript language server
--- (ts_ls, vtsls, …): `.hurl/jsconfig.json` and `.hurl/types/hurl.d.ts` describe
--- `request`, `response`, `vars`, `test`, `expect` and the rest.
local M = {}

local function notify(msg, level)
    vim.notify(msg, level or vim.log.levels.INFO, { title = "Hurl" })
end

local PHASES = { "after", "before", "onError" }

--- The same jsconfig.json the VS Code extension writes.
M.JSCONFIG = [[
{
  "compilerOptions": {
    "checkJs": true,
    "module": "ESNext",
    "target": "ES2022",
    "lib": [
      "ES2022"
    ],
    "types": [],
    "strict": false,
    "moduleDetection": "force"
  },
  "include": [
    "scripts/**/*.js",
    "types/**/*.d.ts"
  ]
}
]]

--- The script API's types: types/hurl.d.ts in the hurl-tools.nvim mirror, or the VS Code
--- extension's copy next to this plugin in the hurl-tools repository.
function M.types_path()
    local here = debug.getinfo(1, "S").source:sub(2)
    local nvim_dir = vim.fs.dirname(vim.fs.dirname(vim.fs.dirname(here)))
    local own = vim.fs.normalize(vim.fs.joinpath(nvim_dir, "types", "hurl.d.ts"))
    if vim.uv.fs_stat(own) then
        return own
    end
    return vim.fs.normalize(vim.fs.joinpath(nvim_dir, "..", "vscode", "types", "hurl.d.ts"))
end

local function read(path)
    local f = io.open(path, "r")
    if not f then
        return nil
    end
    local text = f:read("*a")
    f:close()
    return text
end

local function write(path, text)
    vim.fn.mkdir(vim.fs.dirname(path), "p")
    local f = io.open(path, "w")
    if not f then
        return false
    end
    f:write(text)
    f:close()
    return true
end

--- Writes `.hurl/jsconfig.json` (when missing) and `.hurl/types/hurl.d.ts` (when changed)
--- for project `root`, and keeps the generated types out of Git.
function M.setup_types(root)
    local dir = vim.fs.joinpath(root, ".hurl")
    local jsconfig = vim.fs.joinpath(dir, "jsconfig.json")
    if not vim.uv.fs_stat(jsconfig) then
        write(jsconfig, M.JSCONFIG)
    end
    local api = read(M.types_path())
    if api then
        local target = vim.fs.joinpath(dir, "types", "hurl.d.ts")
        if read(target) ~= api then
            write(target, api)
        end
    end
    local ignore = vim.fs.joinpath(dir, ".gitignore")
    -- A new file also covers what runs write, as `hurl-tools init` does.
    local text = read(ignore)
        or "# Per-user Hurl files (auto-generated or local overrides)\ncache/\nhistory/\n.env.cache*\n.env.local\n.env.*.local\n"
    if not text:match("\ntypes/?\n") and not text:match("^types/?\n") then
        local sep = (text ~= "" and not text:match("\n$")) and "\n" or ""
        write(ignore, text .. sep .. "# Generated script types\ntypes/\n")
    end
end

--- What a new script starts with (the same as VS Code's Add Script Hook).
function M.template(phase)
    if phase == "onError" then
        return "// Runs when the request fails. Call retry(), skip() or abort(); doing nothing goes on with the run.\n"
            .. "if (event.status === 503 && event.canRetry) retry();\n"
    elseif phase == "before" then
        return "// Runs before the request is sent. Values set with vars.set() fill {{name}} in the request.\n"
            .. 'vars.set("timestamp", Date.now());\n'
    end
    return "// Runs after the response arrives. Check it with test() and expect(), keep values with vars.set().\n"
        .. 'test("responds with 2xx", () => expect(response.status).toBeLessThan(300));\n'
end

--- The scripts of a project, relative to .hurl/scripts.
function M.list(root)
    local dir = vim.fs.joinpath(root, ".hurl", "scripts")
    local out = {}
    for name, kind in vim.fs.dir(dir, { depth = 4 }) do
        if kind == "file" and name:match("%.m?js$") then
            table.insert(out, name)
        end
    end
    table.sort(out)
    return out
end

--- Finds a script by its name in a hook comment, in the project or a level above it.
---@return string|nil
function M.path(root, name)
    for _, level in ipairs(require("hurl.project").levels(root)) do
        local f = vim.fs.joinpath(level, ".hurl", "scripts", name)
        if vim.uv.fs_stat(f) then
            return f
        end
    end
end

--- Where in a script a failed check or an exception is, and what it says without that:
--- hooks report `sign.js:4:1: TypeError: …` and `check.js:4: test 'x' failed: …`.
---@param r hurl.Result
---@param a { message?: string, test?: string, success: boolean }
---@return { file: string, line: integer, col?: integer, text: string }|nil
function M.where(r, a)
    local message = require("hurl.results").short_message(a.message)
    local name, line, col, text = message:match("^([^%s:]+%.m?js):(%d+):(%d+): (.*)$")
    if not name then
        name, line, text = message:match("^([^%s:]+%.m?js):(%d+): (.*)$")
    end
    if a.success or not r.file then
        return nil
    end
    -- A file that a hook ran: `rows.js: test '_order.hurl[42]' failed: line 6: Assert …`.
    local called = not name and a.test and a.test:gsub("%[.*%]$", ""):match("^.+%.hurl$")
    if called then
        local at, why = message:match("' failed: line (%d+): (.*)$")
        local project = require("hurl.project")
        for _, dir in ipairs(at and { vim.fs.dirname(r.file), project.root(r.file) } or {}) do
            local file = vim.fs.joinpath(dir, called)
            if vim.uv.fs_stat(file) then
                return { file = vim.fs.normalize(file), line = tonumber(at), text = "test " .. a.test .. ": " .. why }
            end
        end
    end
    if not name then
        return nil
    end
    local file = M.path(require("hurl.project").root(r.file), name)
    if not file then
        return nil
    end
    if a.test then
        local start = "test '" .. a.test .. "' failed: "
        text = "test " .. a.test .. ": " .. (text:sub(1, #start) == start and text:sub(#start + 1) or text)
    end
    return { file = file, line = tonumber(line), col = tonumber(col), text = text }
end

M.ns = vim.api.nvim_create_namespace("hurl.scripts")

--- Marks what failed in the last results on the lines of open scripts.
function M.render()
    local results = require("hurl.results")
    local open = {}
    for _, b in ipairs(vim.api.nvim_list_bufs()) do
        local name = vim.api.nvim_buf_is_loaded(b) and vim.api.nvim_buf_get_name(b) or ""
        if name:gsub("\\", "/"):find("/%.hurl/scripts/") then
            open[results.norm(name)] = { buf = b, items = {}, seen = {} }
        end
    end
    if not next(open) then
        return
    end
    for file, by_line in pairs(require("hurl.config").options.results.diagnostics and results.by_file or {}) do
        for _, r in pairs(by_line) do
            for _, a in ipairs(r.skipped and {} or r.asserts) do
                local at = not a.success and M.where(r, a)
                local script = at and open[results.norm(at.file)]
                if script and at.line <= vim.api.nvim_buf_line_count(script.buf) then
                    local key = at.line .. at.text
                    if not script.seen[key] then
                        script.seen[key] = true
                        table.insert(script.items, {
                            lnum = at.line - 1,
                            col = math.max((at.col or 1) - 1, 0),
                            severity = vim.diagnostic.severity.ERROR,
                            source = "hurl",
                            message = at.text .. " (" .. vim.fs.basename(file) .. ":" .. r.line .. ")",
                        })
                    end
                end
            end
        end
    end
    for _, script in pairs(open) do
        vim.diagnostic.set(M.ns, script.buf, script.items)
    end
end

--- A script name for the request: its `# @name`, else `<file>-<index>`.
local function suggested(e, file, phase)
    local base = e.name or (vim.fn.fnamemodify(file, ":t:r") .. "-" .. e.index)
    return base:gsub("[^%w_%-]", "-") .. "." .. phase .. ".js"
end

--- `:Hurl hook [after|before|onError] [script]`: binds a script to the request under the
--- cursor, creating it in .hurl/scripts when it is new, and opens it beside the file.
function M.add(phase, name)
    local project = require("hurl.project")
    local buf = vim.api.nvim_get_current_buf()
    local file = vim.api.nvim_buf_get_name(buf)
    if vim.bo[buf].filetype ~= "hurl" or file == "" then
        return notify("Open a .hurl file and put the cursor in a request.", vim.log.levels.WARN)
    end
    local lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
    local e = project.entry_at(project.entries(lines), lines, vim.api.nvim_win_get_cursor(0)[1])
    if not e then
        return notify("The cursor is not in a request.", vim.log.levels.WARN)
    end
    local root = project.root(file)
    local function with_name(p, n)
        if not n or vim.trim(n) == "" then
            return
        end
        n = vim.trim(n)
        if not n:match("%.m?js$") then
            n = n .. ".js"
        end
        if not n:match("^[%w%._/%-]+$") or n:find("..", 1, true) then
            return notify("Use letters, digits, ., /, - and _ in script names.", vim.log.levels.ERROR)
        end
        M.setup_types(root)
        local script = vim.fs.joinpath(root, ".hurl", "scripts", n)
        if not vim.uv.fs_stat(script) then
            write(script, M.template(p))
        end
        vim.api.nvim_buf_set_lines(buf, e.line - 1, e.line - 1, false, { "# @" .. p .. " " .. n })
        if vim.bo[buf].modified then
            pcall(vim.cmd, "silent write")
        end
        vim.cmd("vsplit " .. vim.fn.fnameescape(script))
    end
    local function with_phase(p)
        if not p then
            return
        end
        if name then
            return with_name(p, name)
        end
        local existing = M.list(root)
        local new = suggested(e, file, p)
        if #existing == 0 then
            return require("hurl.pick").input({ prompt = "New script in .hurl/scripts: ", default = new }, function(n)
                with_name(p, n)
            end)
        end
        local choices = { "+ new: " .. new }
        vim.list_extend(choices, existing)
        require("hurl.pick").select(choices, { prompt = "Script" }, function(choice, i)
            if choice then
                with_name(p, i == 1 and new or choice)
            end
        end)
    end
    if phase then
        if not vim.tbl_contains(PHASES, phase) then
            return notify("The phase is after, before or onError.", vim.log.levels.ERROR)
        end
        return with_phase(phase)
    end
    require("hurl.pick").select(PHASES, {
        prompt = "Add script hook",
        format_item = function(p)
            return ({
                after = "after: check the response, extract values",
                before = "before: compute values the request uses",
                onError = "onError: retry, skip, continue or abort",
            })[p]
        end,
    }, with_phase)
end

M.phases = PHASES

return M
