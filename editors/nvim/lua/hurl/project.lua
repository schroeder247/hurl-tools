--- Projects (folders with .hurl/), their settings, and the requests in a .hurl file.
local M = {}

local uv = vim.uv or vim.loop

-- The same list as hurl-project's `requests.rs`.
-- stylua: ignore
M.HTTP_METHODS = {
    "GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "CONNECT", "TRACE", "QUERY",
    "LINK", "UNLINK", "PURGE", "LOCK", "UNLOCK", "PROPFIND", "VIEW",
}
local METHOD_SET = {}
for _, m in ipairs(M.HTTP_METHODS) do
    METHOD_SET[m] = true
end

local function is_dir(p)
    local st = uv.fs_stat(p)
    return st and st.type == "directory"
end

--- An absolute path with symlinks resolved (macOS's /var is /private/var), so a file
--- has one name however it was opened. A path that doesn't exist yet keeps its name
--- below the deepest folder that does.
function M.real(path)
    path = vim.fs.normalize(vim.fn.fnamemodify(path, ":p"))
    local rest = {}
    local dir = path
    while dir and dir ~= "" do
        local r = uv.fs_realpath(dir)
        if r then
            table.insert(rest, 1, vim.fs.normalize(r))
            return table.concat(rest, "/")
        end
        local parent = vim.fs.dirname(dir)
        if parent == dir then
            break
        end
        table.insert(rest, 1, vim.fs.basename(dir))
        dir = parent
    end
    return path
end

--- The loaded buffer that shows exactly this file, if any. (vim.fn.bufnr(path) takes a
--- pattern: for `.env` it also finds an open `.env.local`.)
---@param path string
---@return integer|nil
function M.buffer(path)
    local want = M.real(path)
    for _, b in ipairs(vim.api.nvim_list_bufs()) do
        if vim.api.nvim_buf_is_loaded(b) and vim.bo[b].buftype == "" then
            local name = vim.api.nvim_buf_get_name(b)
            if name ~= "" and M.real(name) == want then
                return b
            end
        end
    end
end

--- Saves a file's buffer if it has changes, so what runs is what is on screen. Returns
--- false (and says why) when it can't be written.
function M.save(file)
    local buf = M.buffer(file)
    if not (buf and vim.bo[buf].modified) then
        return true
    end
    local saved, err = pcall(vim.api.nvim_buf_call, buf, function()
        vim.cmd("silent noautocmd update")
    end)
    if not saved then
        vim.notify(
            "Couldn't save " .. vim.fs.basename(file) .. ": " .. (tostring(err):match("E%d+:[^\n]*") or tostring(err)),
            vim.log.levels.ERROR,
            { title = "Hurl" }
        )
    end
    return saved
end

--- Saves what a run of project `root` reads besides its .hurl files: changed buffers of
--- hook scripts, .env files, settings and schemas in `.hurl/`, and helper files that hooks
--- run (`_login.hurl`), here and in the levels above.
function M.save_support(root)
    local levels = vim.tbl_map(M.real, M.levels(root))
    for _, b in ipairs(vim.api.nvim_list_bufs()) do
        if vim.api.nvim_buf_is_loaded(b) and vim.bo[b].modified and vim.bo[b].buftype == "" then
            local name = vim.api.nvim_buf_get_name(b)
            local path = name ~= "" and M.real(name)
            if path and M.supports(path, levels) and not M.save(path) then
                return false
            end
        end
    end
    return true
end

--- Whether a file is one that runs of a project with these `levels` read, besides the
--- .hurl file that runs: in a level's `.hurl/` (not its cache or history), or a helper.
function M.supports(path, levels)
    for _, level in ipairs(levels) do
        if path:sub(1, #level + 1) == level .. "/" then
            local rel = path:sub(#level + 2)
            if rel:match("^%.hurl/") then
                return not (rel:match("^%.hurl/cache/") or rel:match("^%.hurl/history/") or rel:match("^%.hurl/types/"))
            end
            return path:match("%.hurl$") ~= nil and M.is_library(path)
        end
    end
    return false
end

--- A panel's buffer while it is loaded. After `:bdelete` a buffer is still valid, but its
--- text, keys and options are gone: it is wiped, so the panel makes a new one.
function M.live(buf)
    if not (buf and vim.api.nvim_buf_is_valid(buf)) then
        return nil
    end
    if vim.api.nvim_buf_is_loaded(buf) then
        return buf
    end
    pcall(vim.api.nvim_buf_delete, buf, { force = true })
end

--- Closes a panel's window; when it is the last one, shows another buffer in it instead.
function M.close_window(win)
    win = win or vim.api.nvim_get_current_win()
    if not vim.api.nvim_win_is_valid(win) or pcall(vim.api.nvim_win_close, win, true) then
        return
    end
    local alt = vim.fn.bufnr("#")
    vim.api.nvim_win_call(win, function()
        if alt > 0 and vim.api.nvim_buf_is_loaded(alt) and vim.bo[alt].buftype == "" then
            vim.cmd("buffer " .. alt)
        else
            vim.cmd("enew")
        end
    end)
end

--- The project folder of a file: the nearest folder above it with a .hurl/ folder,
--- else the repository root, else the file's own folder. Runs start there, as they do
--- in VS Code, so settings, .env files and relative paths resolve the same way.
---@param file string
---@return string
function M.root(file)
    file = M.real(file)
    local dir = is_dir(file) and file or vim.fs.dirname(file)
    local home = vim.fs.normalize(uv.os_homedir() or "")
    for d in vim.fs.parents(dir .. "/x") do
        -- A folder inside .hurl/ (the scratch file's .hurl/cache/) is never a project, even
        -- when a run left a .hurl/cache/.hurl/ folder there.
        local inside = (d .. "/"):find("/.hurl/", 1, true) ~= nil
        if d ~= home and not inside and is_dir(vim.fs.joinpath(d, ".hurl")) then
            -- A file inside .hurl/ itself (a .env, a script) belongs to the folder above.
            return d
        end
        if is_dir(vim.fs.joinpath(d, ".git")) or uv.fs_stat(vim.fs.joinpath(d, ".git")) then
            break
        end
    end
    local git = vim.fs.find(".git", { path = dir, upward = true })[1]
    if git then
        return vim.fs.dirname(git)
    end
    return dir
end

--- The file the user is working on: the current buffer's, else (from the response
--- window, a health report, a terminal) the file of the shown result or the alternate
--- buffer; nil when there is none.
function M.current_file()
    local function file_of(buf)
        if not buf or buf < 1 or not vim.api.nvim_buf_is_valid(buf) then
            return nil
        end
        local name = vim.api.nvim_buf_get_name(buf)
        if name == "" or name:match("^%a[%w+.-]*://") or vim.bo[buf].buftype ~= "" then
            return nil
        end
        return name
    end
    local here = file_of(vim.api.nvim_get_current_buf())
    if here then
        return here
    end
    local shown = package.loaded["hurl.response"] and package.loaded["hurl.response"].s.result
    if shown then
        return shown.file
    end
    return file_of(vim.fn.bufnr("#"))
end

--- The project of the file the user is working on, else of the current directory.
function M.current_root()
    return M.root(M.current_file() or vim.fn.getcwd())
end

--- Whether a folder has .hurl/.
function M.has_project(root)
    return is_dir(vim.fs.joinpath(root, ".hurl"))
end

--- Whether a path is one of a project's .env files (`.hurl/.env`, `.hurl/.env.local`, …).
function M.is_env_file(path)
    path = path:gsub("\\", "/")
    return path:match("/%.hurl/%.env$") ~= nil or path:match("/%.hurl/%.env%.[^/]*$") ~= nil
end

--- Puts text in the unnamed register, and the system clipboard when there is one.
function M.copy(text)
    vim.fn.setreg('"', text)
    if vim.fn.has("clipboard") == 1 then
        pcall(vim.fn.setreg, "+", text)
    end
end

-- ---------------------------------------------------------------------------
-- Settings (JSONC)
-- ---------------------------------------------------------------------------

--- JSON with comments and trailing commas, as .hurl/settings.json allows, made plain.
function M.strip_jsonc(text)
    local out, i, n = {}, 1, #text
    while i <= n do
        local c = text:sub(i, i)
        if c == '"' then
            local j = i + 1
            while j <= n do
                local d = text:sub(j, j)
                if d == "\\" then
                    j = j + 2
                elseif d == '"' then
                    break
                else
                    j = j + 1
                end
            end
            table.insert(out, text:sub(i, j))
            i = j + 1
        elseif c == "/" and text:sub(i + 1, i + 1) == "/" then
            local j = text:find("\n", i, true) or n + 1
            i = j
        elseif c == "/" and text:sub(i + 1, i + 1) == "*" then
            local j = text:find("*/", i + 2, true)
            i = j and j + 2 or n + 1
        else
            table.insert(out, c)
            i = i + 1
        end
    end
    local plain = table.concat(out)
    -- Trailing commas before } or ].
    plain = plain:gsub(",(%s*[}%]])", "%1")
    return plain
end

--- A project's .hurl/settings.json, decoded; {} when missing or broken.
function M.settings(root)
    local path = vim.fs.joinpath(root, ".hurl", "settings.json")
    local f = io.open(path, "r")
    if not f then
        return {}
    end
    local text = f:read("*a")
    f:close()
    local ok, data = pcall(vim.json.decode, M.strip_jsonc(text), { luanil = { object = true, array = true } })
    return ok and type(data) == "table" and data or {}
end

--- The project's profiles, by name.
function M.profiles(root)
    local names = {}
    local s = M.settings(root)
    if type(s.profiles) == "table" then
        for name in pairs(s.profiles) do
            table.insert(names, name)
        end
    end
    -- Profiles also come from a workspace level above (a parent .hurl/).
    -- Levels stop at the repository root (and the home folder).
    local parent = vim.fs.dirname(root)
    if parent and parent ~= root and not uv.fs_stat(vim.fs.joinpath(root, ".git")) and s.inherit ~= false then
        local up = M.root(parent)
        if up ~= root and M.has_project(up) and #up < #root then
            for _, n in ipairs(M.profiles(up)) do
                if not vim.tbl_contains(names, n) then
                    table.insert(names, n)
                end
            end
        end
    end
    table.sort(names)
    return names
end

--- The project's levels, nearest first: its own root, then each workspace level above
--- (a parent .hurl/) up to the repository root, unless a level says `"inherit": false`.
function M.levels(root)
    local out = { root }
    local cur = root
    while true do
        local s = M.settings(cur)
        local parent = vim.fs.dirname(cur)
        if not parent or parent == cur or uv.fs_stat(vim.fs.joinpath(cur, ".git")) or s.inherit == false then
            break
        end
        local up = M.root(parent)
        if up == cur or not M.has_project(up) or #up >= #cur then
            break
        end
        table.insert(out, up)
        cur = up
    end
    return out
end

--- Secret names the project asks for (`variables.requiredSecrets`), its own and those of
--- the workspace levels above it.
function M.required_secrets(root)
    local names = {}
    for _, level in ipairs(M.levels(root)) do
        local s = M.settings(level)
        local v = type(s.variables) == "table" and s.variables or {}
        local list = v.requiredSecrets or v.required_secrets
        for _, n in ipairs(type(list) == "table" and list or {}) do
            if type(n) == "string" and not vim.tbl_contains(names, n) then
                table.insert(names, n)
            end
        end
    end
    return names
end

--- Whether a run of `files` can use secret `name`: a file names it, or a level's hook
--- scripts, the .hurl files they run (`hurl.run("_login.hurl")`) or settings (sign-in,
--- `{{name}}`) do. A run that can't use it isn't asked for it.
function M.secret_used(root, name, files)
    local function read(path)
        local buf = M.buffer(path)
        if buf then
            return table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), "\n")
        end
        local f = io.open(path, "r")
        if not f then
            return ""
        end
        -- Opening a folder works on Linux; reading it gives nil.
        local text = f:read("*a") or ""
        f:close()
        return text
    end
    local function has(text)
        return text:find(name, 1, true) ~= nil
    end
    local dirs = { root }
    for _, f in ipairs(files or {}) do
        if has(read(f)) then
            return true
        end
        table.insert(dirs, vim.fs.dirname(f))
    end
    for _, level in ipairs(M.levels(root)) do
        if read(vim.fs.joinpath(level, ".hurl", "settings.json")):find("{{" .. name .. "}}", 1, true) then
            return true
        end
        local scripts = vim.fs.joinpath(level, ".hurl", "scripts")
        for entry, kind in vim.fs.dir(scripts, { depth = 4 }) do
            local text = kind ~= "directory" and entry:match("%.m?js$") and read(vim.fs.joinpath(scripts, entry)) or ""
            if has(text) then
                return true
            end
            for called in text:gmatch("[\"'`]([^\"'`\n]+%.hurl)[\"'`]") do
                for _, dir in ipairs(vim.list_extend({ level }, dirs)) do
                    if has(read(vim.fs.joinpath(dir, called))) then
                        return true
                    end
                end
            end
        end
    end
    return false
end

-- ---------------------------------------------------------------------------
-- Requests in a .hurl file
-- ---------------------------------------------------------------------------

---@class hurl.Entry
---@field index integer 1-based, as Hurl numbers them
---@field line integer 1-based line of the request line
---@field end_line integer last line of the entry, trailing blanks excluded
---@field method string
---@field url string
---@field status_line integer|nil
---@field asserts_line integer|nil
---@field captures string[]
---@field name string|nil from `# @name x` right above

--- Whether a line is a response's `HTTP 200` (a comment may follow).
function M.is_status_line(text)
    return text:gsub("%s*#.*$", ""):match("^%s*HTTP/?[%d%.]*%s+[%d%*]+%s*$") ~= nil
end

--- The section a line opens (`[Asserts]` is "Asserts"), or nil.
function M.section_of(text)
    return (text:gsub("%s*#.*$", ""):match("^%s*%[([A-Za-z]+)%]%s*$"))
end

local function method_line(text)
    local method, target = text:match("^%s*([A-Z]+)%s+(%S.-)%s*$")
    if not method or method == "HTTP" then
        return nil
    end
    if METHOD_SET[method] or target:match("^https?://") or target:match("^{{") or target:match("^/") then
        return method, target
    end
end

--- The requests of a .hurl file, from its lines.
---@param lines string[]
---@return hurl.Entry[]
function M.entries(lines)
    local entries = {}
    local current, section = nil, ""
    local in_fence = false
    local function close(upto, next_request)
        if not current then
            return
        end
        local e = upto
        if next_request then
            -- The comments right above the next request (`# @name`, `# @before`) are its own.
            while e > current.line and vim.trim(lines[e] or ""):sub(1, 1) == "#" do
                e = e - 1
            end
        end
        while e > current.line and vim.trim(lines[e] or "") == "" do
            e = e - 1
        end
        current.end_line = e
    end
    for i, raw in ipairs(lines) do
        local trimmed = vim.trim(raw)
        local inside = in_fence
        if inside or trimmed:sub(1, 1) ~= "#" then
            -- A body starts with its fence; an assert has one after its predicate.
            local _, fences = raw:gsub("```", "")
            in_fence = in_fence ~= (fences % 2 == 1)
        end
        if inside or trimmed:sub(1, 3) == "```" or trimmed == "" or trimmed:sub(1, 1) == "#" then
            -- skip
        else
            local m, target = method_line(raw)
            if m then
                close(i - 1, true)
                current = { index = #entries + 1, line = i, end_line = i, method = m, url = target, captures = {} }
                local j = i - 1
                while j >= 1 and vim.trim(lines[j]):sub(1, 1) == "#" do
                    local name = lines[j]:match("^%s*#%s*@name%s+(.-)%s*$")
                    if name then
                        current.name = name
                        break
                    end
                    j = j - 1
                end
                table.insert(entries, current)
                section = ""
            elseif current then
                if M.is_status_line(raw) then
                    current.status_line = i
                    section = ""
                else
                    local s = M.section_of(raw)
                    if s then
                        section = s
                        if s == "Asserts" then
                            current.asserts_line = i
                        end
                    elseif section == "Captures" and current.status_line then
                        local c = raw:match("^%s*([A-Za-z_][A-Za-z0-9_%-]*)%s*:")
                        if c and not vim.tbl_contains(current.captures, c) then
                            table.insert(current.captures, c)
                        end
                    end
                end
            end
        end
    end
    close(#lines)
    return entries
end

--- The request at a 1-based line: the one it is in, or the one right below a comment
--- block it is in (`# @name`, `# @before`), or the closest one above.
---@param entries hurl.Entry[]
---@param lines string[]
---@param line integer
---@return hurl.Entry|nil
function M.entry_at(entries, lines, line)
    for _, e in ipairs(entries) do
        if e.line > line then
            local i = line
            while i < e.line and vim.trim(lines[i] or ""):sub(1, 1) == "#" do
                i = i + 1
            end
            if i == e.line then
                return e
            end
            break
        end
    end
    local found
    for _, e in ipairs(entries) do
        if e.line <= line then
            found = e
        else
            break
        end
    end
    return found
end

--- A short label such as `GET /users/{{id}}`.
function M.label(e)
    local url = e.url:gsub("^{{%s*[%w_%-]+%s*}}", ""):gsub("^https?://[^/]+", "")
    if url == "" then
        url = "/"
    end
    return (e.name and (e.name .. ": ") or "") .. e.method .. " " .. url
end

--- A string as Hurl writes it, in double quotes. Its escapes aren't JSON's: `/` stays,
--- other characters are `\u{hex}`, and `{{` would start a template.
function M.quote(s)
    local named = { ['"'] = '\\"', ["\\"] = "\\\\", ["\n"] = "\\n", ["\r"] = "\\r", ["\t"] = "\\t" }
    s = s:gsub('[%c"\\]', function(c)
        return named[c] or string.format("\\u{%x}", c:byte())
    end)
    return '"' .. s:gsub("{{", "\\u{7b}\\u{7b}") .. '"'
end

--- A Hurl regex that matches exactly this text.
function M.regex(s)
    s = s:gsub("[%c%p]", function(c)
        if c:match("%c") then
            return string.format("\\x%02x", c:byte())
        end
        return c:match("[_\"'%%,:;<>=!@`]") and c or "\\" .. c
    end)
    return "/^" .. s .. "$/"
end

--- A value written as a Hurl literal for an assert: strings quoted, numbers and booleans
--- as they are, null, and anything else as a JSON string.
function M.literal(v)
    if v == nil or v == vim.NIL then
        return "null"
    end
    local t = type(v)
    if t == "string" then
        return M.quote(v)
    elseif t == "number" or t == "boolean" then
        return tostring(v)
    end
    return M.quote(vim.json.encode(v))
end

--- The line where a response body starts below an `HTTP` line (`{`, `<`, ``` and so on),
--- or nil. Values that span lines (```) inside a section aren't bodies.
local function body_line(lines, from, to)
    local in_fence = false
    for i = from, to do
        local t = vim.trim(lines[i] or "")
        local fences = select(2, t:gsub("```", ""))
        if not in_fence and t ~= "" and t:sub(1, 1) ~= "#" and not M.section_of(t) then
            if
                t:match("^[`<%[]")
                or (t:match("^{") and not t:match("^{{"))
                or t:match("^base64,")
                or t:match("^hex,")
                or t:match("^file,")
            then
                return i
            end
        end
        if fences % 2 == 1 then
            in_fence = not in_fence
        end
    end
end

--- Where to add a line to a request's [Asserts] or [Captures]: the 0-based line to
--- insert before and the lines to insert (adds the section, and `HTTP *` if missing).
---@param lines string[]
---@param e hurl.Entry
---@param section "Asserts"|"Captures"
---@param text string
---@param status integer|nil
---@return integer at, string[] insert
function M.section_insertion(lines, e, section, text, status)
    local last = e.end_line
    -- Sections go before the response's body.
    local body = e.status_line and body_line(lines, e.status_line + 1, last)
    if body then
        last = body - 1
    end
    local floor = e.status_line or e.line
    while last > floor and (vim.trim(lines[last] or "") == "" or vim.trim(lines[last]):sub(1, 1) == "#") do
        last = last - 1
    end
    if not e.status_line then
        return last, { "HTTP " .. (status and tostring(status) or "*"), "[" .. section .. "]", text }
    end
    local header
    for i = e.status_line + 1, last do
        if M.section_of(lines[i] or "") == section then
            header = i
        end
    end
    if not header then
        return last, { "[" .. section .. "]", text }
    end
    local after = header
    for i = header + 1, last do
        if M.section_of(lines[i] or "") then
            break
        end
        if vim.trim(lines[i]) ~= "" then
            after = i
        end
    end
    return after, { text }
end

--- A file of requests for `hurl.run()`, not a test (as hurl-tools decides): its name
--- starts with `_`, or a `# @library` comment comes before its first request.
function M.is_library(file)
    if vim.fs.basename(file):sub(1, 1) == "_" then
        return true
    end
    local ok, lines = pcall(vim.fn.readfile, file, "", 200)
    if not ok then
        return false
    end
    for _, l in ipairs(lines) do
        if l:match("^%s*#%s*@library%f[%W]") then
            return true
        end
        if l:match("^%s*%u+%s+%S") then
            return false
        end
    end
    return false
end

--- Opens `file` (at `line`, 1-based) from a panel, as quickfix and netrw do: in the window
--- used before the panel, or with `how` = "split" / "vsplit" / "tab" (<C-x>, <C-v>, <C-t>
--- in the panels). 'switchbuf' is honoured: with useopen (or usetab) a window already
--- showing the file is used.
---@param file string
---@param line? integer
---@param how? "split"|"vsplit"|"tab"
function M.open_file(file, line, how)
    local here = vim.api.nvim_get_current_win()
    local sb = vim.o.switchbuf
    local found
    if not how and (sb:find("useopen", 1, true) or sb:find("usetab", 1, true)) then
        local want = M.real(file)
        local wins = sb:find("usetab", 1, true) and vim.api.nvim_list_wins() or vim.api.nvim_tabpage_list_wins(0)
        for _, w in ipairs(wins) do
            local name = vim.api.nvim_buf_get_name(vim.api.nvim_win_get_buf(w))
            if name ~= "" and M.real(name) == want then
                found = w
                break
            end
        end
    end
    if found then
        vim.api.nvim_set_current_win(found)
    elseif how == "tab" then
        vim.cmd("tabedit " .. vim.fn.fnameescape(file))
    else
        -- The window used before the panel; else any window with a normal buffer.
        vim.cmd("wincmd p")
        local function normal(w)
            return vim.bo[vim.api.nvim_win_get_buf(w)].buftype == "" and vim.api.nvim_win_get_config(w).relative == ""
        end
        if vim.api.nvim_get_current_win() == here or not normal(0) then
            for _, w in ipairs(vim.api.nvim_tabpage_list_wins(0)) do
                if normal(w) then
                    vim.api.nvim_set_current_win(w)
                    break
                end
            end
        end
        if not normal(0) then
            -- Only panels in this tab: open beside them.
            vim.api.nvim_set_current_win(here)
            vim.cmd("leftabove vsplit")
        elseif how == "split" or how == "vsplit" or (vim.bo.modified and not vim.o.hidden) then
            vim.cmd(how == "vsplit" and "vsplit" or "split")
        end
        vim.cmd("edit " .. vim.fn.fnameescape(file))
    end
    if line then
        pcall(vim.api.nvim_win_set_cursor, 0, { line, 0 })
        pcall(vim.cmd, "normal! zv")
    end
end

return M
