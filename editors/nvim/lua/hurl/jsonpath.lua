--- A JSONPath subset for filtering response bodies, close to what Hurl's `jsonpath`
--- query accepts: `$`, `.name`, `['name']`, `[0]`, `[-1]`, `[0,2]`, `[1:3]`, `[*]`, `.*`,
--- `..name` (anywhere below) and filters such as `[?(@.price > 1)]`, `[?(@.id)]` or
--- `[?(@.name == 'Ada')]`.
local M = {}

local NULL = vim.NIL

local function is_array(v)
    return type(v) == "table" and next(v) ~= nil and (vim.islist or vim.tbl_islist)(v)
end

local function children(v)
    local out = {}
    if type(v) == "table" then
        if is_array(v) then
            for _, c in ipairs(v) do
                table.insert(out, c)
            end
        else
            local keys = vim.tbl_keys(v)
            table.sort(keys, function(a, b)
                return tostring(a) < tostring(b)
            end)
            for _, k in ipairs(keys) do
                table.insert(out, v[k])
            end
        end
    end
    return out
end

local function descendants(v, out)
    table.insert(out, v)
    for _, c in ipairs(children(v)) do
        descendants(c, out)
    end
    return out
end

--- Splits a path into steps: { kind = "key"|"index"|"slice"|"union"|"all"|"deep"|"filter", ... }.
local function parse(path)
    path = vim.trim(path)
    if path:sub(1, 1) == "$" then
        path = path:sub(2)
    elseif path ~= "" and path:sub(1, 1) ~= "." and path:sub(1, 1) ~= "[" then
        path = "." .. path
    end
    local steps, i = {}, 1
    while i <= #path do
        local c = path:sub(i, i)
        if path:sub(i, i + 1) == ".." then
            table.insert(steps, { kind = "deep" })
            i = i + 2
            if path:sub(i, i) == "[" then
                goto continue
            end
            c = "."
            i = i - 1
        end
        if c == "." then
            local name = path:match("^[^.%[]+", i + 1)
            if not name then
                return nil, "a name is missing after '.'"
            end
            table.insert(steps, name == "*" and { kind = "all" } or { kind = "key", key = name })
            i = i + 1 + #name
        elseif c == "[" then
            local close
            if path:sub(i + 1, i + 2) == "?(" then
                local depth, j = 0, i + 2
                while j <= #path do
                    local ch = path:sub(j, j)
                    if ch == "(" then
                        depth = depth + 1
                    elseif ch == ")" then
                        depth = depth - 1
                        if depth == 0 then
                            break
                        end
                    end
                    j = j + 1
                end
                if path:sub(j + 1, j + 1) ~= "]" then
                    return nil, "a filter isn't closed with ')]'"
                end
                table.insert(steps, { kind = "filter", expr = path:sub(i + 3, j - 1) })
                i = j + 2
            else
                -- The `]` that closes it, not one inside quotes.
                local quote
                for j = i + 1, #path do
                    local ch = path:sub(j, j)
                    if quote then
                        quote = ch ~= quote and quote or nil
                    elseif ch == "'" or ch == '"' then
                        quote = ch
                    elseif ch == "]" then
                        close = j
                        break
                    end
                end
                if not close then
                    return nil, "a '[' isn't closed"
                end
                local inner = vim.trim(path:sub(i + 1, close - 1))
                local quoted = inner:match("^'([^']*)'$") or inner:match('^"([^"]*)"$')
                if quoted then
                    table.insert(steps, { kind = "key", key = quoted })
                elseif inner:match("^['\"].*,.*['\"]$") then
                    local names = {}
                    for q, n in inner:gmatch("(['\"])(.-)%1") do
                        table.insert(names, q and n)
                    end
                    table.insert(steps, { kind = "names", names = names })
                elseif inner == "*" then
                    table.insert(steps, { kind = "all" })
                elseif inner:match("^%-?%d*:%-?%d*$") then
                    local a, b = inner:match("^(%-?%d*):(%-?%d*)$")
                    table.insert(steps, { kind = "slice", from = tonumber(a), to = tonumber(b) })
                elseif inner:match("^%-?%d+$") then
                    table.insert(steps, { kind = "index", index = tonumber(inner) })
                elseif inner:match("^[%-%d%s,]+$") then
                    local idx = {}
                    for n in inner:gmatch("%-?%d+") do
                        table.insert(idx, tonumber(n))
                    end
                    table.insert(steps, { kind = "union", indexes = idx })
                else
                    return nil, "can't read [" .. inner .. "]"
                end
                i = close + 1
            end
        else
            return nil, "unexpected '" .. c .. "'"
        end
        ::continue::
    end
    return steps
end

local function literal(s)
    s = vim.trim(s)
    local q = s:match("^'(.*)'$") or s:match('^"(.*)"$')
    if q then
        return q
    end
    if s == "true" then
        return true
    elseif s == "false" then
        return false
    elseif s == "null" then
        return NULL
    end
    return tonumber(s)
end

local test_all

--- Evaluates a filter expression on one item: `&&` binds tighter than `||`.
local function test(expr, item)
    for _, part in ipairs(vim.split(expr, "||", { plain = true })) do
        if test_all(part, item) then
            return true
        end
    end
    return false
end

--- Comparisons joined by `&&`: `@.a.b op value`, or `@.a` for "exists".
function test_all(expr, item)
    for _, part in ipairs(vim.split(expr, "&&", { plain = true })) do
        local lhs, op, rhs = part:match("^%s*(@[^=!<>~]*)%s*(=~)%s*(.-)%s*$")
        if not lhs then
            lhs, op, rhs = part:match("^%s*(@[^=!<>~]*)%s*([=!<>]=?)%s*(.-)%s*$")
        end
        if not lhs then
            lhs = vim.trim(part)
        end
        local got = M.query(item, "$" .. lhs:sub(2))
        if not op then
            if #got == 0 or got[1] == NULL or got[1] == false then
                return false
            end
        else
            local v, want = got[1], literal(rhs)
            if #got == 0 then
                return false
            end
            local ok
            if op == "==" then
                ok = v == want
            elseif op == "!=" then
                ok = v ~= want
            elseif op == "=~" then
                local pat = tostring(rhs):match("^/(.*)/$") or tostring(want)
                local good, re = pcall(vim.regex, pat)
                ok = good and type(v) == "string" and re:match_str(v) ~= nil
            elseif type(v) == "number" and type(want) == "number" then
                ok = (op == "<" and v < want)
                    or (op == "<=" and v <= want)
                    or (op == ">" and v > want)
                    or (op == ">=" and v >= want)
            else
                ok = false
            end
            if not ok then
                return false
            end
        end
    end
    return true
end

--- Every value `path` selects in `doc` (decoded JSON), in document order.
---@return any[] matches, string|nil error
function M.query(doc, path)
    local steps, err = parse(path)
    if not steps then
        return {}, err
    end
    local cur = { doc }
    for _, s in ipairs(steps) do
        local nxt = {}
        if s.kind == "deep" then
            for _, v in ipairs(cur) do
                descendants(v, nxt)
            end
        else
            for _, v in ipairs(cur) do
                if s.kind == "names" then
                    for _, name in ipairs(s.names) do
                        if type(v) == "table" and not is_array(v) and v[name] ~= nil then
                            table.insert(nxt, v[name])
                        end
                    end
                elseif s.kind == "key" then
                    if type(v) == "table" and not is_array(v) and v[s.key] ~= nil then
                        table.insert(nxt, v[s.key])
                    end
                elseif s.kind == "all" then
                    vim.list_extend(nxt, children(v))
                elseif is_array(v) then
                    local n = #v
                    local function at(k)
                        k = k < 0 and n + k or k
                        if k >= 0 and k < n then
                            table.insert(nxt, v[k + 1])
                        end
                    end
                    if s.kind == "index" then
                        at(s.index)
                    elseif s.kind == "union" then
                        for _, k in ipairs(s.indexes) do
                            at(k)
                        end
                    elseif s.kind == "slice" then
                        local a = s.from or 0
                        local b = s.to or n
                        a = a < 0 and math.max(n + a, 0) or math.min(a, n)
                        b = b < 0 and math.max(n + b, 0) or math.min(b, n)
                        for k = a, b - 1 do
                            table.insert(nxt, v[k + 1])
                        end
                    elseif s.kind == "filter" then
                        for _, item in ipairs(v) do
                            if test(s.expr, item) then
                                table.insert(nxt, item)
                            end
                        end
                    end
                elseif s.kind == "filter" and type(v) == "table" then
                    for _, item in ipairs(children(v)) do
                        if test(s.expr, item) then
                            table.insert(nxt, item)
                        end
                    end
                end
            end
        end
        cur = nxt
    end
    return cur
end

--- Whether a path can select more than one value (wildcards, slices, filters...).
function M.is_definite(path)
    local steps = parse(path)
    if not steps then
        return false
    end
    for _, s in ipairs(steps) do
        if s.kind ~= "key" and s.kind ~= "index" then
            return false
        end
    end
    return true
end

return M
