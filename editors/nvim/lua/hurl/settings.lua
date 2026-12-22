--- `:Hurl settings`: every setting of `.hurl/settings.json` with the value runs use and where
--- it comes from, to change where it is stored: the project, a level above, or a profile.
--- `hurl-tools settings` says what there is, as it does for VS Code's settings page.
local edit = require("hurl.edit")
local project = require("hurl.project")
local state = require("hurl.state")

local M = {}

local ns = vim.api.nvim_create_namespace("hurl.settings")
local ns_help = vim.api.nvim_create_namespace("hurl.settings.help")

---@type { buf: integer|nil, root: string|nil, report: table|nil, place: string, only_set: boolean|nil, rows: table[] }
M.s = { rows = {}, place = "0:" }

local function notify(msg, level)
    vim.notify(msg, level or vim.log.levels.INFO, { title = "Hurl" })
end
local function warn(msg)
    notify(msg, vim.log.levels.WARN)
end

-- ---------------------------------------------------------------------------
-- Reading
-- ---------------------------------------------------------------------------

local function args_for(root)
    local args = { "settings", "--json", "--root", root }
    local profile = state.profile(root)
    if profile then
        vim.list_extend(args, { "--profile", profile })
    end
    return args
end

local function decode(res)
    if res.code ~= 0 then
        return nil, vim.trim(res.stderr):gsub("^[Ee]rror:%s*", ""):match("[^\n]*")
    end
    local ok, doc = pcall(vim.json.decode, res.stdout, { luanil = { object = true, array = true } })
    if not ok then
        return nil, "this hurl-tools has no settings command: update it with :Hurl install"
    end
    return doc
end

--- The settings of the project at `root`, to `cb`.
function M.fetch(root, cb)
    require("hurl.tool").run(args_for(root), { cwd = root }, function(res)
        local report, err = decode(res)
        if not report then
            return notify("Settings: " .. err, vim.log.levels.ERROR)
        end
        cb(report)
    end)
end

--- The same, waited for: completion has to answer at once.
function M.fetch_sync(root)
    local res = require("hurl.tool").run_sync(args_for(root), { cwd = root }, 2000)
    return res and (decode(res)) or nil
end

local function place_id(layer)
    return layer.level .. ":" .. (layer.profile or "")
end

local function rel(layer, root)
    local file = layer.level == 0 and ".hurl/settings.json" or (vim.fs.basename(layer.dir) .. "/.hurl/settings.json")
    return file .. (layer.profile and (" (profile " .. layer.profile .. ")") or "")
end

--- A layer's short name for the panel.
local function layer_name(layer)
    if layer.profile then
        return "profile " .. layer.profile .. (layer.level > 0 and (" in " .. vim.fs.basename(layer.dir)) or "")
    end
    return layer.level == 0 and "project" or (vim.fs.basename(layer.dir) .. " (workspace)")
end

--- The index (from 1) of the layer changes go to, and the layer.
local function current(report, place)
    for i, l in ipairs(report.layers) do
        if place_id(l) == place then
            return i, l
        end
    end
    for i, l in ipairs(report.layers) do
        if l.level == 0 and not l.profile then
            return i, l
        end
    end
end

--- A value on one line.
local function show(value, hidden)
    if hidden then
        return "••••••"
    elseif value == nil then
        return ""
    elseif type(value) == "table" then
        if value.secret then
            return "secret:" .. value.secret
        elseif value.env then
            return "env:" .. value.env
        elseif #value > 0 then
            local parts = {}
            for _, v in ipairs(value) do
                table.insert(parts, type(v) == "table" and tostring(v.name or "…") or tostring(v))
            end
            return table.concat(parts, ", ")
        end
        local names = vim.tbl_keys(value)
        table.sort(names)
        return table.concat(names, ", ")
    end
    return (tostring(value):gsub("%s*\n%s*", " "))
end

--- What `s` has at layer `i`, else what holds there: { value, hidden, own, layer }.
local function seen(report, s, i)
    local here = report.layers[i]
    local first
    for _, e in ipairs(s.set or {}) do
        local at = report.layers[e.layer + 1]
        if e.layer + 1 == i then
            return { value = e.value, hidden = e.hidden, own = true, layer = at, line = e.line }
        end
        local under
        if here.profile then
            under = not at.profile or (at.profile == here.profile and at.level > here.level)
        else
            under = not at.profile and at.level > here.level
        end
        if under and not first then
            first = { value = e.value, hidden = e.hidden, layer = at, line = e.line }
        end
    end
    return first or { value = s.default, default = true }
end
M.seen = seen

local function find(report, key)
    for _, s in ipairs(report.settings) do
        if s.key == key then
            return s
        end
    end
end

-- ---------------------------------------------------------------------------
-- Values
-- ---------------------------------------------------------------------------

--- The value `text` stands for in setting `s`, or nil and why not.
function M.parse(s, text)
    local t = vim.trim(text)
    if t == "" then
        return nil, "type a value, or reset it with " .. s.key .. "&"
    end
    if s.kind == "boolean" then
        local v = ({ ["true"] = true, ["false"] = false, on = true, off = false, yes = true, no = false })[t:lower()]
        if v == nil then
            return nil, s.key .. " is true or false"
        end
        return v
    elseif s.kind == "integer" or s.kind == "number" then
        local n = t:match("^%-?%d+$") and tonumber(t)
            or (s.kind == "number" and t:match("^%-?%d+%.%d+$") and tonumber(t))
        if not n then
            return nil, s.key .. " is a " .. (s.kind == "integer" and "whole " or "") .. "number"
        elseif math.abs(n) > 2 ^ 53 then
            return nil, t .. " is too big for " .. s.key
        elseif s.minimum and n < s.minimum then
            return nil, "the lowest " .. s.key .. " is " .. s.minimum
        elseif s.maximum and n > s.maximum then
            return nil, "the highest " .. s.key .. " is " .. s.maximum
        end
        return n
    elseif s.kind == "enum" then
        if not vim.tbl_contains(s.enum, t) then
            return nil, s.key .. " is one of " .. table.concat(s.enum, ", ")
        end
        return t
    elseif s.kind == "credential" then
        local kind, name = t:match("^(%a+):(.*)$")
        if kind == "secret" or kind == "env" then
            if not name:match("^[%a_][%w_-]*$") then
                return nil, "a name has letters, digits, _ and -"
            end
            return { [kind] = name }
        end
        return t
    elseif s.kind == "list" then
        local items = {}
        for _, l in ipairs(vim.split(text, "\n", { plain = true })) do
            l = vim.trim(l)
            if l ~= "" then
                if s.key == "variables.requiredSecrets" and not l:match("^[%a_][%w_-]*$") then
                    return nil, '"' .. l .. "\" isn't a secret's name"
                end
                table.insert(items, l)
            end
        end
        return items
    elseif s.kind == "string" then
        return t
    end
    return nil, s.key .. " has parts of its own: edit it in settings.json"
end

local function json(v)
    local quote = require("hurl.json").quote
    if type(v) == "string" then
        return quote(v)
    elseif type(v) == "table" then
        local parts = {}
        if v.secret or v.env then
            return "{ " .. quote(v.secret and "secret" or "env") .. ": " .. quote(v.secret or v.env) .. " }"
        end
        for _, x in ipairs(v) do
            table.insert(parts, quote(x))
        end
        return "[" .. table.concat(parts, ", ") .. "]"
    elseif type(v) == "number" then
        return v == math.floor(v) and string.format("%d", v) or tostring(v)
    end
    return tostring(v)
end

local function path_in(s, layer)
    if not layer.profile then
        return s.path
    elseif s.profilePath then
        return vim.list_extend({ "profiles", layer.profile }, s.profilePath)
    end
end

--- The settings of one level as they are now, unsaved edits of an open buffer included.
local function stored(layer)
    local buf = project.buffer(layer.file)
    local text
    if buf then
        text = table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), "\n")
    else
        local f = io.open(layer.file, "r")
        text = f and f:read("*a") or ""
        if f then
            f:close()
        end
    end
    local ok, doc = pcall(vim.json.decode, project.strip_jsonc(text))
    return ok and type(doc) == "table" and doc or {}
end

local function at(doc, path, n)
    for i = 1, n do
        if type(doc) ~= "table" then
            return nil
        end
        doc = doc[path[i]]
    end
    return doc
end

--- Writes `value` (nil: removes it) and says where. True when it worked.
function M.write(root, s, layer, value)
    local path = path_in(s, layer)
    if not path then
        warn("A profile can't hold " .. s.key .. ".")
        return false
    end
    local doc = stored(layer)
    local ok, err
    if value ~= nil then
        -- `"auth": "none"` has no keys: the object form takes its place.
        local n, text = #path, json(value)
        for i = 1, #path - 1 do
            local v = at(doc, path, i)
            if v ~= nil and type(v) ~= "table" then
                for k = #path, i + 1, -1 do
                    text = "{ " .. json(path[k]) .. ": " .. text .. " }"
                end
                n = i
                break
            end
        end
        ok, err = edit.set_settings(layer.file, vim.list_slice(path, 1, n), text)
    else
        local n = #path
        if path[n] == "method" and type(at(doc, path, n - 1)) == "string" then
            n = n - 1
        elseif at(doc, path, n) == nil then
            notify(s.key .. " isn't set in " .. rel(layer, root) .. ".")
            return false
        end
        -- Sections this leaves empty go too, but never a profile.
        while n > (layer.profile and 3 or 1) and vim.tbl_count(at(doc, path, n - 1)) == 1 do
            n = n - 1
        end
        ok, err = edit.remove_settings(layer.file, vim.list_slice(path, 1, n))
    end
    if not ok then
        local why = tostring(err):gsub("^%S-%.lua:%d+: ", "")
        notify("Couldn't change " .. s.key .. ": " .. why, vim.log.levels.ERROR)
        return false
    end
    local literal = type(value) == "string" and s.sensitive and not value:find("{{", 1, true)
    if value ~= nil then
        notify(s.key .. " = " .. show(value, literal) .. "  (" .. rel(layer, root) .. ")")
        if literal then
            warn(s.key .. " is in plain text in a file Git commits. secret:NAME keeps it out.")
        end
    else
        notify("Reset " .. s.key .. "  (" .. rel(layer, root) .. ")")
    end
    M.refresh()
    return true
end

-- ---------------------------------------------------------------------------
-- Asking
-- ---------------------------------------------------------------------------

--- Opens settings.json at `s`, or at its top when the layer hasn't got it.
local function open_file(layer, v, how)
    if vim.fn.filereadable(layer.file) == 0 then
        return notify("No " .. layer.file .. " yet. Changing a setting creates it.")
    end
    project.open_file(layer.file, v and v.own and v.line + 1 or 1, how)
end

--- A list, one item per line, in a buffer that :w saves.
local function edit_list(root, s, layer, v)
    local items = v.own and (type(v.value) == "table" and v.value or { v.value }) or {}
    for _, item in ipairs(items) do
        if type(item) ~= "string" or item:find("\n", 1, true) then
            notify("An item of " .. s.key .. " doesn't fit on a line: edit it here.")
            return open_file(layer, v)
        end
    end
    local name = "hurl://settings/" .. s.key
    local old = vim.fn.bufnr("^" .. vim.fn.escape(name, ".*[]") .. "$")
    if old > 0 then
        pcall(vim.api.nvim_buf_delete, old, { force = true })
    end
    local buf = vim.api.nvim_create_buf(false, true)
    vim.api.nvim_buf_set_name(buf, name)
    vim.bo[buf].buftype = "acwrite"
    vim.bo[buf].bufhidden = "wipe"
    vim.bo[buf].swapfile = false
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, #items > 0 and items or { "" })
    vim.bo[buf].modified = false
    local width = math.min(80, vim.o.columns - 6)
    local win = vim.api.nvim_open_win(buf, true, {
        relative = "editor",
        width = width,
        height = math.max(5, math.min(#items + 2, 15)),
        row = math.max(0, math.floor(vim.o.lines / 3) - 3),
        col = math.floor((vim.o.columns - width) / 2),
        border = "rounded",
        style = "minimal",
        title = " " .. s.key .. ": one per line, :w saves, q closes ",
    })
    vim.keymap.set("n", "q", "<Cmd>close<CR>", { buffer = buf, nowait = true, desc = "Hurl settings: close" })
    vim.api.nvim_create_autocmd("BufWriteCmd", {
        buffer = buf,
        callback = function()
            local text = table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), "\n")
            local value, err
            if vim.trim(text) ~= "" then
                value, err = M.parse(s, text)
                if err then
                    return warn("Hurl: " .. err .. ".")
                end
            end
            if (value == nil and not v.own) or M.write(root, s, layer, value) then
                v = { own = value ~= nil }
                vim.bo[buf].modified = false
            end
        end,
    })
    return win
end

--- Asks for a new value of `s` in `layer`.
function M.ask(root, report, s, i)
    local layer = report.layers[i]
    if not path_in(s, layer) then
        return warn("A profile can't hold " .. s.key .. ".")
    end
    local v = seen(report, s, i)
    local pick = require("hurl.pick")
    local function typed(prefix, default)
        pick.input({ prompt = s.key .. " (" .. layer_name(layer) .. ") = ", default = default }, function(text)
            if not text then
                return
            end
            local value, err = M.parse(s, (prefix or "") .. text)
            if err then
                return warn("Hurl: " .. err .. ".")
            end
            M.write(root, s, layer, value)
        end)
    end
    if s.kind == "boolean" then
        return M.write(root, s, layer, v.value ~= true)
    elseif s.kind == "enum" then
        return pick.select(s.enum, {
            prompt = s.key,
            format_item = function(o)
                local note
                for n, e in ipairs(s.enum) do
                    note = e == o and (s.enumDescriptions or {})[n] or note
                end
                return o .. (v.value == o and "  ✓" or "") .. (note and ("  " .. note) or "")
            end,
        }, function(choice)
            if choice then
                M.write(root, s, layer, choice)
            end
        end)
    elseif s.kind == "list" then
        return edit_list(root, s, layer, v)
    elseif s.kind == "credential" then
        local kinds = { "secret:", "env:", "" }
        return pick.select(kinds, {
            prompt = s.key,
            format_item = function(k)
                return k == "secret:" and "A secret, by name (:Hurl secret set gives its value)"
                    or k == "env:" and "An environment variable"
                    or "Text or {{variable}}"
            end,
        }, function(k)
            if k then
                local now = type(v.value) == "table" and (v.value.secret or v.value.env) or v.value
                typed(k, v.own and now or nil)
            end
        end)
    elseif s.key == "variables.inline" then
        return require("hurl.variables").open(root)
    elseif s.kind == "map" or s.kind == "object" then
        notify(s.key .. " has parts of its own: edit it here. Suggestions list the keys.")
        return open_file(layer, v)
    end
    typed(nil, not v.hidden and v.value ~= nil and show(v.value) or nil)
end

-- ---------------------------------------------------------------------------
-- :Hurl settings http.location=true
-- ---------------------------------------------------------------------------

local function describe(report, s)
    local i = s.from and s.from + 1
    local value = i and show(s.value, s.hidden) or show(s.default)
    return s.key
        .. " = "
        .. (value ~= "" and value or "(not set)")
        .. "  ("
        .. (i and layer_name(report.layers[i]) or "default")
        .. ")\n"
        .. s.description
end

--- One setting from the command line, as `:set` does it: `key` asks, `key?` shows it,
--- `key=value` or `key value` changes it, `key!` flips it, `key&` resets it, and
--- `key+=item`, `key-=item` change a list.
function M.command(text)
    local root = project.current_root()
    if not project.has_project(root) then
        return warn("Not in a Hurl project (a folder with .hurl/).")
    end
    local key, op, value = text:match("^([%w%.]+)%s*([+-]?=)%s*(.*)$")
    if not key then
        key, value = text:match("^([%w%.]+)%s+(.+)$")
        op = key and "="
    end
    if not key then
        key, op = text:match("^([%w%.]+)([?!&]?)$")
    end
    if not key then
        return warn("Write it as :Hurl settings http.location=true (also key?, key!, key&, key+=item).")
    end
    M.fetch(root, function(report)
        local s = find(report, key)
        if not s then
            for _, x in ipairs(report.sections) do
                if x.id == key and op == "" then
                    return M.open(root, key)
                end
            end
            return warn("No setting is called " .. key .. ". :Hurl settings lists them.")
        end
        local i, layer = current(report, "0:")
        local v = seen(report, s, i)
        if op == "?" then
            return notify(describe(report, s))
        elseif op == "" then
            return M.ask(root, report, s, i)
        elseif op == "&" then
            return M.write(root, s, layer, nil)
        elseif op == "!" then
            if s.kind ~= "boolean" then
                return warn(key .. " isn't true or false, so ! can't flip it.")
            end
            return M.write(root, s, layer, v.value ~= true)
        end
        local new, err = M.parse(s, value)
        if err then
            return warn("Hurl: " .. err .. ".")
        end
        if op ~= "=" then
            if s.kind ~= "list" then
                return warn(key .. " isn't a list, so " .. op .. " can't change it.")
            end
            local items = v.own and (type(v.value) == "table" and vim.deepcopy(v.value) or { v.value }) or {}
            for _, item in ipairs(new) do
                local had = false
                for n = #items, 1, -1 do
                    if items[n] == item then
                        had = true
                        if op == "-=" then
                            table.remove(items, n)
                        end
                    end
                end
                if op == "+=" and not had then
                    table.insert(items, item)
                elseif op == "-=" and not had then
                    return warn(item .. " isn't in " .. key .. " of this project.")
                end
            end
            new = #items > 0 and items or nil
        end
        if M.write(root, s, layer, new) and layer.level == 0 and s.from and report.layers[s.from + 1].profile then
            warn(
                "Runs use the value of " .. layer_name(report.layers[s.from + 1]) .. " now: " .. show(s.value, s.hidden)
            )
        end
    end)
end

--- Suggestions for the command line: names, then the values of the one named.
function M.complete(arg)
    local root = project.current_root()
    local report = project.has_project(root) and M.fetch_sync(root)
    if not report then
        return {}
    end
    local key = arg:match("^([%w%.]+)=")
    local out = {}
    if key then
        local s = find(report, key)
        local values = s and (s.enum or (s.kind == "boolean" and { "true", "false" })) or {}
        for _, v in ipairs(values) do
            table.insert(out, key .. "=" .. v)
        end
        return out
    end
    for _, s in ipairs(report.settings) do
        table.insert(out, s.key)
    end
    return out
end

-- ---------------------------------------------------------------------------
-- The panel
-- ---------------------------------------------------------------------------

--- Whether `s` belongs in the list for layer `i`.
local function applies(report, s, i, only_set)
    local layer = report.layers[i]
    if layer.profile and not s.profilePath then
        return false
    end
    local own = seen(report, s, i).own
    if own or only_set then
        return own or false
    end
    if s.section == "auth" and s.key ~= "auth.method" then
        -- Of the method in place only.
        local method = seen(report, find(report, "auth.method"), i).value
        if not method or method == "none" then
            return false
        end
        local flow = seen(report, find(report, "auth.flow"), i).value
        return not s.methods
            or vim.tbl_contains(s.methods, method)
            or vim.tbl_contains(s.methods, method .. " " .. tostring(flow))
    end
    return true
end

--- The report as lines, highlights `{ row, from, to, group }` and what each line shows.
function M.build(report, place, only_set, width)
    local lines, hls, rows = {}, {}, {}
    local function add(chunks, r)
        local text = ""
        for _, c in ipairs(chunks) do
            local piece = c[1]:gsub("%c+", " ")
            if c[2] and piece ~= "" then
                table.insert(hls, { #lines, #text, #text + #piece, c[2] })
            end
            text = text .. piece
        end
        table.insert(lines, text)
        rows[#lines] = r or {}
    end
    local i, layer = current(report, place)
    add({
        { "Settings  ", "HurlSection" },
        { layer_name(layer), "HurlHeaderName" },
        { "  " .. rel({ level = layer.level, dir = layer.dir }) .. "  ·  g? help", "HurlMuted" },
    })
    for _, file in ipairs(report.broken) do
        add({ { "✗ " .. file .. " has a syntax error", "HurlFail" } })
    end
    local list, name_width = {}, 0
    for _, s in ipairs(report.settings) do
        if applies(report, s, i, only_set) then
            table.insert(list, s)
            name_width = math.max(name_width, #table.concat(s.path, ".", math.min(2, #s.path)))
        end
    end
    for _, sec in ipairs(report.sections) do
        local group
        for _, s in ipairs(list) do
            if s.section == sec.id then
                if group == nil then
                    add({ { "" } })
                    add({ { sec.title, "HurlSection" } }, { section = sec.id })
                    group = ""
                end
                if (s.group or "") ~= group then
                    group = s.group or ""
                    add({ { "  " .. group, "HurlMuted" } }, { group = true })
                end
                local v = seen(report, s, i)
                local name = table.concat(s.path, ".", math.min(2, #s.path))
                local from = v.layer and not v.own and layer_name(v.layer) or ""
                local used = s.from and report.layers[s.from + 1]
                if v.own and layer.active and used and s.from + 1 < i and not s.addsUp then
                    from = layer_name(used) .. " uses " .. show(s.value, s.hidden)
                end
                local value = show(v.value, v.hidden)
                local room =
                    math.max(8, width - name_width - 8 - (from ~= "" and vim.fn.strdisplaywidth(from) + 2 or 0))
                if vim.fn.strdisplaywidth(value) > room then
                    value = vim.fn.strcharpart(value, 0, room - 1) .. "…"
                end
                add({
                    { v.own and "  ● " or "    ", "HurlHeaderName" },
                    { name, "Identifier" },
                    { string.rep(" ", name_width - #name + 2) },
                    { value ~= "" and value or "-", v.default and "HurlMuted" or "String" },
                    { from ~= "" and ("  " .. from) or "", "HurlMuted" },
                }, { setting = s, seen = v })
            end
        end
    end
    if #list == 0 then
        add({ { "" } })
        add({ { "Nothing is set here. o shows every setting.", "HurlMuted" } })
    end
    return lines, hls, rows
end

local function window()
    local buf = project.live(M.s.buf)
    return buf and vim.fn.win_findbuf(buf)[1], buf
end

--- `text` in lines of at most `width` cells.
local function wrapped(text, width)
    local out, line = {}, ""
    for word in text:gmatch("%S+") do
        if line ~= "" and vim.fn.strdisplaywidth(line .. " " .. word) > width then
            table.insert(out, line)
            line = word
        else
            line = line == "" and word or (line .. " " .. word)
        end
    end
    table.insert(out, line)
    return out
end

--- What the setting under the cursor does, below it.
function M.preview()
    local win, buf = window()
    if not buf then
        return
    end
    vim.api.nvim_buf_clear_namespace(buf, ns_help, 0, -1)
    if not win then
        return
    end
    local lnum = vim.api.nvim_win_get_cursor(win)[1]
    local s = (M.s.rows[lnum] or {}).setting
    if not s then
        return
    end
    local virt = {}
    for _, l in ipairs(wrapped(s.description, math.max(30, vim.api.nvim_win_get_width(win) - 8))) do
        table.insert(virt, { { "      " .. l, "Comment" } })
    end
    vim.api.nvim_buf_set_extmark(buf, ns_help, lnum - 1, 0, { virt_lines = virt })
end

function M.render()
    local win, buf = window()
    if not (buf and M.s.report) then
        return
    end
    -- The cursor stays on its setting when lines come and go.
    local here = win and (M.s.rows[vim.api.nvim_win_get_cursor(win)[1]] or {}).setting
    local lines, hls, rows = M.build(M.s.report, M.s.place, M.s.only_set, win and vim.api.nvim_win_get_width(win) or 72)
    M.s.rows = rows
    vim.bo[buf].modifiable = true
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
    vim.bo[buf].modifiable = false
    vim.api.nvim_buf_clear_namespace(buf, ns, 0, -1)
    for _, x in ipairs(hls) do
        vim.api.nvim_buf_set_extmark(buf, ns, x[1], x[2], { end_col = x[3], hl_group = x[4] })
    end
    local want = M.s.reveal or (here and here.key)
    if win and want then
        for n, r in pairs(rows) do
            if (r.setting and r.setting.key == want) or r.section == want then
                vim.api.nvim_win_set_cursor(win, { n, 0 })
                M.s.reveal = nil
            end
        end
    end
    M.preview()
end

--- Reads the settings again and redraws, when the panel is open.
function M.refresh()
    if not project.live(M.s.buf) then
        return
    end
    local root = M.s.root
    M.fetch(root, function(report)
        if root == M.s.root then
            M.s.report = report
            M.render()
        end
    end)
end

local function row()
    return M.s.rows[vim.api.nvim_win_get_cursor(0)[1]] or {}
end

function M.change()
    local s = row().setting
    if s then
        M.ask(M.s.root, M.s.report, s, (current(M.s.report, M.s.place)))
    end
end

function M.reset()
    local r = row()
    if not r.setting then
        return
    end
    local _, layer = current(M.s.report, M.s.place)
    if not r.seen.own then
        return notify(r.setting.key .. " isn't set in " .. rel(layer) .. ".")
    end
    if r.setting.kind == "map" or r.setting.kind == "object" then
        return notify(r.setting.key .. " has parts of its own: remove them in settings.json (e).")
    end
    M.write(M.s.root, r.setting, layer, nil)
end

--- Picks where changes go: the project, a level above or a profile.
function M.pick_place()
    local layers = vim.deepcopy(M.s.report.layers)
    table.sort(layers, function(a, b)
        if (a.profile or "") ~= (b.profile or "") then
            return (a.profile or "") < (b.profile or "")
        end
        return a.level < b.level
    end)
    require("hurl.pick").select(layers, {
        prompt = "Show and change the settings of",
        format_item = function(l)
            return layer_name(l) .. (place_id(l) == M.s.place and "  ✓" or "")
        end,
    }, function(l)
        if l then
            M.s.place = place_id(l)
            M.render()
        end
    end)
end

function M.edit(how)
    local r = row()
    local _, layer = current(M.s.report, M.s.place)
    open_file(layer, r.seen, how)
end

function M.details()
    local s = row().setting
    if not s then
        return
    end
    local lines = wrapped(s.description, 70)
    table.insert(lines, "")
    if s.default ~= nil then
        table.insert(lines, "Default   " .. show(s.default))
    end
    for n, o in ipairs(s.enum or {}) do
        table.insert(lines, (n == 1 and "One of    " or "          ") .. o)
    end
    if s.example then
        table.insert(lines, "Example   " .. s.example:gsub("\n", "; "))
    end
    for _, e in ipairs(s.set or {}) do
        local l = M.s.report.layers[e.layer + 1]
        table.insert(lines, "Set       " .. show(e.value, e.hidden) .. "  " .. rel(l))
    end
    -- auth.apply.header is explained with auth.apply.
    local topic = s.key:match("^([^.]+%.[^.]+)%.") or s.key
    table.insert(lines, "Help      :help hurl-settings-" .. topic)
    for n, l in ipairs(lines) do
        lines[n] = l:gsub("%c+", " ")
    end
    vim.lsp.util.open_floating_preview(
        lines,
        "text",
        { border = "rounded", focus_id = "hurl.settings", title = " " .. s.key .. " " }
    )
end

local function jump(step)
    local n = vim.api.nvim_win_get_cursor(0)[1] + step
    while n >= 1 and n <= vim.api.nvim_buf_line_count(0) do
        if (M.s.rows[n] or {}).section then
            return vim.api.nvim_win_set_cursor(0, { n, 0 })
        end
        n = n + step
    end
end

--- Folds each section (zM shows the titles).
function M.foldexpr(lnum)
    local r = M.s.rows[lnum] or {}
    return r.section and ">1" or (r.setting or r.group) and "1" or "0"
end

M.help = {
    { "<CR>  c", "change it: flips true/false, else asks (a list opens in a buffer that :w saves)" },
    { "D", "reset it: remove it from settings.json" },
    { "s", "pick whose settings to show and change: the project, a level above, a profile" },
    { "o", "only what is set / every setting" },
    { "K", "every detail" },
    { "e", "open settings.json there (<C-x> <C-v> <C-t>: split, vsplit, tab)" },
    { "p", "pick the profile runs use" },
    { "y", "copy the setting's name" },
    { "]]  [[", "next / previous section (zM folds them all)" },
    { "R", "refresh" },
    { "q", "close" },
}

local function make()
    local buf = vim.api.nvim_create_buf(false, true)
    vim.api.nvim_buf_set_name(buf, "hurl://settings")
    vim.bo[buf].bufhidden = "hide"
    vim.bo[buf].swapfile = false
    vim.bo[buf].modifiable = false
    vim.bo[buf].filetype = "hurl-settings"
    vim.b[buf].hurl_panel = "settings"
    require("hurl.icons").register()
    local function map(lhs, fn, desc)
        vim.keymap.set("n", lhs, fn, { buffer = buf, silent = true, nowait = true, desc = "Hurl settings: " .. desc })
    end
    map("<CR>", M.change, "change it")
    map("c", M.change, "change it")
    map("D", M.reset, "reset it")
    map("s", M.pick_place, "pick whose settings")
    map("o", function()
        M.s.only_set = not M.s.only_set
        M.render()
    end, "only what is set")
    map("K", M.details, "details")
    map("e", function()
        M.edit()
    end, "open settings.json")
    for key, how in pairs({ ["<C-x>"] = "split", ["<C-v>"] = "vsplit", ["<C-t>"] = "tab" }) do
        map(key, function()
            M.edit(how)
        end, "open settings.json in a " .. how)
    end
    map("p", function()
        require("hurl").select_profile()
    end, "pick the profile")
    map("y", function()
        local s = row().setting
        if s then
            project.copy(s.key)
            notify("Copied " .. s.key .. ".")
        end
    end, "copy the name")
    map("]]", function()
        jump(1)
    end, "next section")
    map("[[", function()
        jump(-1)
    end, "previous section")
    map("R", M.refresh, "refresh")
    map("q", function()
        project.close_window()
    end, "close")
    map("g?", function()
        local out = {}
        for _, x in ipairs(M.help) do
            table.insert(out, string.format("  %-8s %s", x[1], x[2]))
        end
        vim.api.nvim_echo({ { table.concat(out, "\n") } }, false, {})
    end, "help")
    local group = vim.api.nvim_create_augroup("hurl.settings", { clear = true })
    local function shown()
        if window() then
            M.refresh()
        end
    end
    vim.api.nvim_create_autocmd("BufWritePost", { group = group, pattern = "*/.hurl/settings.json", callback = shown })
    vim.api.nvim_create_autocmd("FocusGained", { group = group, callback = shown })
    vim.api.nvim_create_autocmd("CursorMoved", { group = group, buffer = buf, callback = M.preview })
    vim.api.nvim_create_autocmd("VimResized", { group = group, callback = M.render })
    if not M.s.watching then
        M.s.watching = true
        state.on_profile(shown)
    end
    return buf
end

--- Opens (or focuses) the panel of the current project, at `key` when given.
function M.open(root, key)
    root = root or project.current_root()
    if not project.has_project(root) then
        return warn("Not in a Hurl project (a folder with .hurl/).")
    end
    if root ~= M.s.root then
        M.s.root, M.s.report, M.s.place = root, nil, "0:"
    end
    M.s.reveal = key
    if key then
        M.s.only_set = false
    end
    local win, buf = window()
    if win then
        vim.api.nvim_set_current_win(win)
    else
        buf = buf or make()
        M.s.buf = buf
        vim.cmd("botright vertical " .. math.max(40, math.min(84, math.floor(vim.o.columns / 2))) .. "split")
        win = vim.api.nvim_get_current_win()
        vim.api.nvim_win_set_buf(win, buf)
        for o, v in pairs({
            number = false,
            relativenumber = false,
            signcolumn = "no",
            wrap = false,
            winfixwidth = true,
            foldmethod = "expr",
            foldexpr = "v:lua.require'hurl.settings'.foldexpr(v:lnum)",
            foldlevel = 99,
        }) do
            vim.api.nvim_set_option_value(o, v, { scope = "local", win = win })
        end
    end
    M.refresh()
end

return M
