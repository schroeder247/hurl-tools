--- Writes variables where they are stored: a line of a dotenv file, or a value in a
--- settings.json (JSON with comments), changing only that value so the rest of the file
--- keeps its formatting and comments.
local M = {}

local quote = require("hurl.json").quote

--- A dotenv value, quoted when it would not survive unquoted.
function M.dotenv_value(value)
    -- Runs read a value as written: no escapes, surrounding quotes make it a string, and a
    -- bare value is typed (007 would be the number 7, 1e5 100000.0). So: bare when it reads back the same,
    -- else in double quotes, as is. A value can't span lines.
    if value:find("[\r\n]") then
        return nil, "a .env value can't span lines"
    end
    local number = tonumber(value)
    if value:match("^[%w_./:@+%-]*$") and (not number or tostring(number) == value) then
        return value
    end
    return '"' .. value .. '"'
end

--- The lines of `name` in dotenv lines (`export name=` too), skipping comments.
local function dotenv_lines(lines, name)
    local found = {}
    for i, l in ipairs(lines) do
        local t = vim.trim(l):gsub("^export%s+", "")
        if t:sub(1, 1) ~= "#" then
            local k = t:match("^([^=]-)%s*=")
            if k and vim.trim(k) == name then
                table.insert(found, i)
            end
        end
    end
    return found
end

local function split(text)
    local eol = text:find("\r\n", 1, true) and "\r\n" or "\n"
    local lines = text == "" and {} or vim.split(text:gsub("\r?\n$", ""), "\r?\n")
    return lines, eol
end

--- Sets `name` in dotenv text: replaces the line that counts (the last, as in a run),
--- keeping its `export`, or appends one. Line endings stay as they were.
function M.dotenv_set(text, name, value)
    local v, err = M.dotenv_value(value)
    if not v then
        return nil, err
    end
    local lines, eol = split(text)
    local found = dotenv_lines(lines, name)
    local i = found[#found]
    if i then
        local export = lines[i]:match("^%s*export%s+") or ""
        lines[i] = export .. name .. "=" .. v
    else
        table.insert(lines, name .. "=" .. v)
    end
    return table.concat(lines, eol) .. eol
end

--- Removes `name` from dotenv text (every line of it, so no earlier one comes back).
function M.dotenv_remove(text, name)
    local lines, eol = split(text)
    local found = dotenv_lines(lines, name)
    for k = #found, 1, -1 do
        table.remove(lines, found[k])
    end
    if #lines == 0 or (#lines == 1 and lines[1] == "") then
        return ""
    end
    return table.concat(lines, eol) .. eol
end

--- A typed value: JSON numbers, booleans and null stay typed, anything else is a string.
function M.typed(input)
    local t = vim.trim(input)
    if
        t:match("^%-?0$")
        or t:match("^%-?[1-9]%d*$")
        or t:match("^%-?0%.%d+$")
        or t:match("^%-?[1-9]%d*%.%d+$")
        or t == "true"
        or t == "false"
        or t == "null"
    then
        return t
    end
    return quote(input)
end

-- ---------------------------------------------------------------------------
-- A JSONC scanner that records where each value is.
-- ---------------------------------------------------------------------------

--- Every object and value of `text`, by path ("a\0b\0c"): { from, to } byte ranges
--- (inclusive), and for objects the position of their `{`.
local function scan(text)
    local pos, n = 1, #text
    local spans = {}
    local function skip()
        while pos <= n do
            local c = text:sub(pos, pos)
            if c:match("%s") then
                pos = pos + 1
            elseif text:sub(pos, pos + 1) == "//" then
                pos = (text:find("\n", pos, true) or n) + 1
            elseif text:sub(pos, pos + 1) == "/*" then
                pos = (select(2, text:find("*/", pos + 2, true)) or n) + 1
            else
                return
            end
        end
    end
    local function str()
        local start = pos
        pos = pos + 1
        while pos <= n do
            local c = text:sub(pos, pos)
            if c == "\\" then
                pos = pos + 2
            elseif c == '"' then
                pos = pos + 1
                return text:sub(start, pos - 1)
            else
                pos = pos + 1
            end
        end
        error("unterminated string")
    end
    local value
    local function object(path)
        local open = pos
        pos = pos + 1
        while true do
            skip()
            local c = text:sub(pos, pos)
            if c == "}" then
                pos = pos + 1
                return open
            elseif c == "," then
                pos = pos + 1
            elseif c == '"' then
                local key_at = pos
                local key = vim.json.decode(str())
                skip()
                if text:sub(pos, pos) ~= ":" then
                    error("expected : at " .. pos)
                end
                pos = pos + 1
                skip()
                local p = path == "" and key or (path .. "\0" .. key)
                local from = pos
                value(p)
                spans[p] = spans[p] or {}
                spans[p].from, spans[p].to, spans[p].key = from, pos - 1, key_at
            else
                error("unexpected " .. c .. " at " .. pos)
            end
        end
    end
    local function array(path)
        pos = pos + 1
        local i = 0
        while true do
            skip()
            local c = text:sub(pos, pos)
            if c == "]" then
                pos = pos + 1
                return
            elseif c == "," then
                pos = pos + 1
            else
                value(path .. "\0#" .. i)
                i = i + 1
            end
        end
    end
    value = function(path)
        local c = text:sub(pos, pos)
        if c == "{" then
            spans[path] = spans[path] or {}
            spans[path].open = pos
            object(path)
        elseif c == "[" then
            array(path)
        elseif c == '"' then
            str()
        else
            local s, e = text:find("^[%w%.%+%-]+", pos)
            if not s then
                error("unexpected " .. c .. " at " .. pos)
            end
            pos = e + 1
        end
    end
    skip()
    if text:sub(pos, pos) ~= "{" then
        error("settings.json isn't an object")
    end
    spans[""] = { open = pos, from = pos }
    object("")
    spans[""].to = pos - 1
    return spans
end

local function line_indent(text, at)
    local line_start = at
    while line_start > 1 and text:sub(line_start - 1, line_start - 1) ~= "\n" do
        line_start = line_start - 1
    end
    return text:sub(line_start):match("^[ \t]*")
end

--- Sets the value at `path` (a list of keys) to `json` (JSON text) in JSONC `text`,
--- creating the objects on the way when missing. Returns the new text, or nil and an
--- error.
function M.json_set(text, path, json)
    if vim.trim(text) == "" then
        text = "{}\n"
    end
    local ok, spans = pcall(scan, text)
    if not ok then
        return nil, tostring(spans)
    end
    local key = table.concat(path, "\0")
    local at = spans[key]
    if at and at.from then
        return text:sub(1, at.from - 1) .. json .. text:sub(at.to + 1)
    end
    -- The deepest object that exists: the rest goes into it as new members.
    local depth = #path - 1
    while depth > 0 and not (spans[table.concat(vim.list_slice(path, 1, depth), "\0")] or {}).open do
        depth = depth - 1
    end
    -- Something else is there (`"variables": 5`): don't write the key twice.
    local taken = spans[table.concat(vim.list_slice(path, 1, depth + 1), "\0")]
    if depth + 1 < #path and taken and taken.from then
        return nil, table.concat(vim.list_slice(path, 1, depth + 1), ".") .. " isn't an object"
    end
    local parent = spans[table.concat(vim.list_slice(path, 1, depth), "\0")]
    if not (parent and parent.open) then
        return nil, "can't place " .. table.concat(path, ".")
    end
    -- What goes in: `"k": {"k2": ... value}` for the missing levels.
    local value = json
    for i = #path, depth + 2, -1 do
        value = "{" .. quote(path[i]) .. ": " .. value .. "}"
    end
    -- An object written on one line gets the new member on that line too.
    if parent.to and not text:sub(parent.open, parent.to):find("\n") then
        local member = quote(path[depth + 1]) .. ": " .. value
        local after = text:sub(parent.open + 1)
        local empty = after:match("^%s*}") ~= nil
        return text:sub(1, parent.open)
            .. " "
            .. member
            .. (empty and " " or ",")
            .. after:gsub("^%s*", empty and "" or " ", 1)
    end
    local outer = line_indent(text, parent.open)
    local unit = text:match("\n(\t)") and "\t" or "  "
    local inner = outer .. unit
    local formatted = require("hurl.json").format(value, unit)
    if formatted then
        for i = 2, #formatted do
            formatted[i] = inner .. formatted[i]
        end
        value = table.concat(formatted, "\n")
    end
    local member = quote(path[depth + 1]) .. ": " .. value
    local after = text:sub(parent.open + 1)
    local empty = after:match("^%s*}") ~= nil
    local insert
    if empty then
        insert = "\n" .. inner .. member .. "\n" .. outer
        after = after:gsub("^%s*", "", 1)
    else
        insert = "\n" .. inner .. member .. ","
    end
    return text:sub(1, parent.open) .. insert .. after
end

--- Removes the member at `path` from JSONC `text` (with its comma).
function M.json_remove(text, path)
    local ok, spans = pcall(scan, text)
    if not ok then
        return nil, tostring(spans)
    end
    local at = spans[table.concat(path, "\0")]
    if not (at and at.from) then
        return text
    end
    -- Back to the key's opening quote and the start of its line.
    local from = at.key
    while from > 1 and text:sub(from - 1, from - 1):match("[ \t]") do
        from = from - 1
    end
    local to = at.to
    local rest = text:sub(to + 1)
    local comma = rest:match("^%s*,")
    if comma then
        to = to + #comma
    else
        -- The last member: take the comma before it instead.
        local before = text:sub(1, from - 1)
        local c = before:match(".*(),%s*$")
        if c then
            from = c
        end
    end
    local out = text:sub(1, from - 1) .. text:sub(to + 1)
    return (out:gsub("\n[ \t]*\n([ \t]*[}\n])", "\n%1", 1))
end

local function read(path)
    -- An open file as it is on screen, so unsaved edits are kept.
    local buf = require("hurl.project").buffer(path)
    if buf then
        local lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
        return #lines == 1 and lines[1] == "" and "" or table.concat(lines, "\n") .. "\n"
    end
    local f = io.open(path, "r")
    if not f then
        return ""
    end
    local t = f:read("*a")
    f:close()
    return t
end

local function write(path, text)
    local made, mkdir_err = pcall(vim.fn.mkdir, vim.fs.dirname(path), "p")
    if not made then
        return nil, mkdir_err
    end
    -- Through a loaded buffer when the file is open, so it isn't changed under it.
    local buf = require("hurl.project").buffer(path)
    if buf then
        local lines = vim.split(text:gsub("\n$", ""), "\n")
        vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
        local saved, save_err = pcall(vim.api.nvim_buf_call, buf, function()
            vim.cmd("silent noautocmd write")
        end)
        if not saved then
            return nil, tostring(save_err):match("E%d+:[^\n]*") or save_err
        end
        -- The language server and panels watch saves.
        vim.api.nvim_exec_autocmds("BufWritePost", { buffer = buf })
        return true
    end
    local f, err = io.open(path, "w")
    if not f then
        return nil, err
    end
    f:write(text)
    f:close()
    return true
end

--- Sets a variable in a dotenv file.
function M.set_env(file, name, value)
    local out, err = M.dotenv_set(read(file), name, value)
    if not out then
        return nil, err
    end
    return write(file, out)
end

function M.remove_env(file, name)
    return write(file, M.dotenv_remove(read(file), name))
end

--- Sets a value at `path` in a settings.json; `json` is JSON text.
function M.set_settings(file, path, json)
    local out, err = M.json_set(read(file), path, json)
    if not out then
        return nil, err
    end
    return write(file, out)
end

function M.remove_settings(file, path)
    local out, err = M.json_remove(read(file), path)
    if not out then
        return nil, err
    end
    return write(file, out)
end

return M
