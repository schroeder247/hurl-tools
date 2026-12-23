--- Formats JSON text for the response window, keeping the server's key order and number
--- spelling, and notes the JSONPath of the value on every line (for "copy JSONPath",
--- "add assert" and "capture").
local M = {}

--- A JSON string literal. (vim.json.encode writes `/` as `\\/` before Neovim 0.12.)
function M.quote(s)
    return (vim.json.encode(s):gsub("\\(.)", function(c)
        return c == "/" and "/" or "\\" .. c
    end))
end

-- Marks a number kept as its text: a value can't start with this by accident.
local EXACT = "\1n:"

--- Decodes JSON, keeping numbers a Lua number can't hold (ids of 16 digits and more, 1e400)
--- as `exact` strings. `M.text` writes them back as they were.
function M.decode(text, opts)
    if text:find("%d%d%d%d%d%d%d%d%d%d%d%d%d%d%d%d") or text:find("%d[eE][+-]?%d%d%d") then
        local out, pos = {}, 1
        while pos <= #text do
            local quote = text:find('"', pos, true)
            local plain = text:sub(pos, (quote or #text + 1) - 1)
            table.insert(
                out,
                (
                    plain:gsub("-?%d[%d.eE+-]*", function(num)
                        local digits = num:gsub("[eE].*", ""):gsub("%D", "")
                        if #digits >= 16 or num:find("[eE][+-]?%d%d%d") then
                            return '"\\u0001n:' .. num .. '"'
                        end
                    end)
                )
            )
            if not quote then
                break
            end
            local stop = quote + 1
            while true do
                local at = text:find('["\\]', stop)
                if not at or text:byte(at) == 34 then
                    stop = at or #text
                    break
                end
                stop = at + 2
            end
            table.insert(out, text:sub(quote, stop))
            pos = stop + 1
        end
        text = table.concat(out)
    end
    return vim.json.decode(text, opts or {})
end

--- A decoded value as text: a string as it is, anything else as JSON.
function M.text(v)
    if type(v) == "string" then
        return (v:gsub("^" .. EXACT, ""))
    end
    return (vim.json.encode(v):gsub('"\\u0001n:([^"]*)"', "%1"))
end

--- The text of a run file (.hurl/cache, .hurl/history) with each response body as a string,
--- so that decoding it keeps the server's key order and numbers. The runner indents these
--- files, and JSON strings hold no line breaks, so a body ends at the bracket below its key.
function M.keep_bodies(text)
    local out, pos = {}, 1
    while true do
        local s, e, indent, open = text:find('\n( +)"body": ([{%[])\n', pos)
        local close = s and text:find("\n" .. indent .. (open == "{" and "}" or "]"), e, true)
        if not close then
            break
        end
        local stop = close + #indent + 1
        table.insert(out, text:sub(pos, e - 2))
        table.insert(out, M.quote((text:sub(e - 1, stop):gsub("\n *", ""))))
        pos = stop + 1
    end
    table.insert(out, text:sub(pos))
    return table.concat(out)
end

local function path_key(base, key)
    if key:match("^[A-Za-z_][A-Za-z0-9_]*$") then
        return base .. "." .. key
    end
    return base .. "['" .. key:gsub("\\", "\\\\"):gsub("'", "\\'") .. "']"
end

---@class hurl.JsonLine
---@field path string JSONPath of the value that starts (or ends) on this line
---@field raw string|nil the scalar's JSON text
---@field kind "object"|"array"|nil
---@field count integer|nil members of an object or array

--- Formats `text`. Returns nil when it isn't JSON.
---@param text string
---@param indent string|nil
---@return string[]|nil lines, hurl.JsonLine[]|nil meta
function M.format(text, indent)
    indent = indent or "  "
    text = text:gsub("^\239\187\191", "")
    local pos, n = 1, #text
    local lines, meta = {}, {}

    local function ws()
        pos = text:find("[^ \t\r\n]", pos) or n + 1
    end

    local function str()
        local start = pos
        local i = pos + 1
        while i <= n do
            local c = text:byte(i)
            if c == 92 then -- backslash
                i = i + 2
            elseif c == 34 then -- quote
                break
            else
                i = i + 1
            end
        end
        if i > n then
            error("unterminated string")
        end
        pos = i + 1
        return text:sub(start, i)
    end

    local function scalar()
        local c = text:sub(pos, pos)
        if c == '"' then
            return str()
        end
        local s, e = text:find("^-?%d+%.?%d*[eE]?[-+]?%d*", pos)
        if s and e >= s then
            pos = e + 1
            return text:sub(s, e)
        end
        for _, word in ipairs({ "true", "false", "null" }) do
            if text:sub(pos, pos + #word - 1) == word then
                pos = pos + #word
                return word
            end
        end
        error("unexpected " .. c)
    end

    local value

    -- `prefix` is what goes before the value on its line (indent and key).
    local function emit(prefix, depth, path, suffix_for_last)
        ws()
        local c = text:sub(pos, pos)
        local pad = string.rep(indent, depth)
        if c == "{" or c == "[" then
            local close = c == "{" and "}" or "]"
            local kind = c == "{" and "object" or "array"
            pos = pos + 1
            ws()
            if text:sub(pos, pos) == close then
                pos = pos + 1
                table.insert(lines, prefix .. c .. close .. suffix_for_last)
                table.insert(meta, { path = path, kind = kind, count = 0 })
                return
            end
            table.insert(lines, prefix .. c)
            local open_meta = { path = path, kind = kind, count = 0 }
            table.insert(meta, open_meta)
            local i = 0
            while true do
                ws()
                local child_prefix = pad .. indent
                local child_path
                if kind == "object" then
                    if text:sub(pos, pos) ~= '"' then
                        error("expected key")
                    end
                    local key_raw = str()
                    local ok, key = pcall(vim.json.decode, key_raw)
                    if not ok then
                        key = key_raw:sub(2, -2)
                    end
                    ws()
                    if text:sub(pos, pos) ~= ":" then
                        error("expected :")
                    end
                    pos = pos + 1
                    child_prefix = child_prefix .. key_raw .. ": "
                    child_path = path_key(path, key)
                else
                    child_path = path .. "[" .. i .. "]"
                end
                -- Peek whether another member follows, for the comma.
                local before = #lines
                value(child_prefix, depth + 1, child_path)
                i = i + 1
                ws()
                local d = text:sub(pos, pos)
                if d == "," then
                    pos = pos + 1
                    lines[#lines] = lines[#lines] .. ","
                elseif d == close then
                    pos = pos + 1
                    break
                else
                    error("expected , or " .. close)
                end
                assert(#lines > before)
            end
            open_meta.count = i
            table.insert(lines, pad .. close .. suffix_for_last)
            table.insert(meta, { path = path, kind = kind, count = i })
        else
            local raw = scalar()
            table.insert(lines, prefix .. raw .. suffix_for_last)
            table.insert(meta, { path = path, raw = raw })
        end
    end

    value = function(prefix, depth, path)
        emit(prefix, depth, path, "")
    end

    local ok, err = pcall(function()
        value("", 0, "$")
        ws()
        if pos <= n then
            error("trailing text")
        end
    end)
    if not ok then
        return nil, nil, err
    end
    return lines, meta
end

--- Whether a body looks like JSON (by its first character).
function M.looks_like(text)
    local c = text:gsub("^\239\187\191", ""):match("^%s*(.)")
    return c == "{" or c == "["
end

return M
