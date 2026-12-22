--- `:Hurl variables`: every variable the project sees, grouped by where its value comes
--- from (session, profile, this project, each inherited level, ...), with the values it
--- overrides below it. The language server resolves them (`hurl/variables`), exactly as
--- hover, completion and runs do; session variables and secrets come from this Neovim.
local project = require("hurl.project")
local state = require("hurl.state")

local M = {}

local ns = vim.api.nvim_create_namespace("hurl.variables")
local ns_full = vim.api.nvim_create_namespace("hurl.variables.full")

---@type { buf: integer|nil, root: string|nil, data: table|nil, rows: table, overrides: boolean }
M.s = { rows = {}, overrides = true, show_files = false, width = 64 }

local function notify(msg, level)
    vim.notify(msg, level or vim.log.levels.INFO, { title = "Hurl" })
end

-- The outermost level's parent: paths are shown from there.
local base_dir

--- `dir` relative to the outermost level's parent (else the root's), for display.
local function rel(dir, root)
    local base = base_dir or vim.fs.dirname(root)
    if dir == base then
        return vim.fn.fnamemodify(dir, ":t")
    end
    if dir:sub(1, #base + 1) == base .. "/" then
        return dir:sub(#base + 2)
    end
    return vim.fn.fnamemodify(dir, ":~")
end

local function short(v, n)
    v = tostring(v or ""):gsub("\n", "⏎")
    n = n or 40
    if vim.fn.strchars(v) > n then
        return vim.fn.strcharpart(v, 0, n - 1) .. "…"
    end
    return v
end

--- The group a variable belongs to: where the value runs use comes from.
local function group_of(src, root, levels)
    if src.kind == "selected-profile" then
        return "profile", src.source:gsub("^profile: ", "Profile ")
    elseif src.kind == "option" or src.kind == "capture" then
        return "files", "Set in .hurl files ([Options], [Captures])"
    elseif src.dir then
        if src.dir == root then
            return src.dir, "This project · " .. rel(root, root) .. "/.hurl"
        end
        local last = levels[#levels] == src.dir
        return src.dir, "Inherited from " .. rel(src.dir, root) .. "/.hurl" .. (last and " (workspace)" or "")
    elseif src.kind == "system" then
        return "system", "Environment (HURL_VARIABLE_*)"
    elseif src.kind == "profile" then
        return "other-profiles", "Only in profiles not selected"
    end
    return "other", "Other"
end

--- The panel's lines, highlights and row actions for the data of `hurl/variables`.
function M.build(data, root, session)
    local lines, hls, rows = {}, {}, {}
    local function add(text, row, hl)
        table.insert(lines, text)
        rows[#lines] = row or {}
        if hl then
            for _, h in ipairs(hl) do
                table.insert(hls, { #lines - 1, h[1], h[2], h[3] })
            end
        end
    end
    local profile = state.profile(root)
    local head = " " .. vim.fn.fnamemodify(root, ":t") .. "  ·  profile: " .. (profile or "none")
    add(head, { kind = "profile" }, { { 0, -1, "Title" } })
    local levels = data.levels or { root }
    base_dir = vim.fs.dirname(levels[#levels])
    local chain = {}
    for i, d in ipairs(levels) do
        table.insert(chain, rel(d, root) .. (i == #levels and #levels > 1 and " (workspace)" or ""))
    end
    add(" Levels, nearest first: " .. table.concat(chain, " → "), {}, { { 0, -1, "HurlMuted" } })
    add("")

    -- Groups in precedence order.
    local order = { "session", "profile", "files" }
    for _, d in ipairs(levels) do
        table.insert(order, d)
    end
    vim.list_extend(order, { "system", "other-profiles", "other" })
    local groups, titles = {}, {}
    local function put(key, title, item)
        groups[key] = groups[key] or {}
        titles[key] = titles[key] or title
        table.insert(groups[key], item)
    end
    local seen, secret_names = {}, {}
    for _, v in ipairs(data.variables or {}) do
        seen[v.name] = true
        local sources = {}
        for _, src in ipairs(v.sources or {}) do
            for k, x in pairs(src) do
                if x == vim.NIL then
                    src[k] = nil
                end
            end
            -- HURL_SECRET_<name> from the shell is a secret too (the LSP masks its value).
            if src.secret or (src.kind == "system" and src.value == "<secret>") then
                secret_names[v.name] = true
            else
                table.insert(sources, src)
            end
        end
        if session[v.name] ~= nil then
            put("session", "Session (:Hurl var, this Neovim only)", {
                name = v.name,
                value = session[v.name],
                where = "session",
                session = true,
                overridden = sources,
            })
        elseif #sources > 0 and not secret_names[v.name] then
            local key, title = group_of(sources[1], root, levels)
            put(key, title, {
                name = v.name,
                value = sources[1].value,
                where = sources[1].file and rel(sources[1].file, root) or sources[1].source,
                src = sources[1],
                overridden = vim.list_slice(sources, 2),
            })
        end
    end
    for name, value in pairs(session) do
        if not seen[name] then
            put("session", "Session (:Hurl var, this Neovim only)", {
                name = name,
                value = value,
                where = "session",
                session = true,
                overridden = {},
            })
        end
    end
    local width = 8
    for _, items in pairs(groups) do
        for _, it in ipairs(items) do
            width = math.max(width, math.min(24, vim.fn.strdisplaywidth(it.name)))
        end
    end
    for _, key in ipairs(order) do
        local items = groups[key]
        if items then
            table.sort(items, function(a, b)
                return a.name:lower() < b.name:lower()
            end)
            local title = titles[key]
            local folded = key == "files" and not M.s.show_files
            if folded then
                title = title .. " · " .. #items .. "  (<CR> shows them)"
            end
            add(
                " " .. title,
                { kind = "group", key = key, dir = (key ~= "session" and key:sub(1, 1) == "/") and key or nil },
                {
                    { 0, -1, "HurlSection" },
                }
            )
            -- One value column per group so sources line up: as wide as the longest value,
            -- but leaving room for a source. A cut value shows in full under the cursor.
            local room = M.s.width - width - 8
            local vcol = 0
            for _, it in ipairs(items) do
                vcol = math.max(vcol, vim.fn.strchars((tostring(it.value or ""):gsub("\n", "⏎"))))
            end
            vcol = math.max(math.min(vcol, room - 14), math.min(vcol, 24))
            for _, it in ipairs(folded and {} or items) do
                local name = it.name .. string.rep(" ", math.max(0, width - vim.fn.strdisplaywidth(it.name)))
                local value = short(it.value, vcol)
                local cut = value ~= tostring(it.value or ""):gsub("\n", "⏎")
                value = value .. string.rep(" ", vcol - vim.fn.strdisplaywidth(value))
                local wh = it.where
                if vim.fn.strdisplaywidth(wh) > room - vcol then
                    wh = vim.fn.fnamemodify(wh, ":t")
                end
                if vim.fn.strdisplaywidth(wh) > room - vcol + 4 then
                    wh = ""
                end
                local text = "   " .. name .. " = " .. value
                local where = wh ~= "" and ("  " .. wh) or ""
                local line = (text .. where):gsub("%s+$", "")
                local vstart = #("   " .. name .. " = ")
                add(line, { kind = "var", item = it, src = it.src, cut = cut }, {
                    { 3, 3 + #it.name, "Identifier" },
                    { vstart, vstart + #value, it.src and it.src.secret and "HurlMuted" or "String" },
                    { #text, -1, "HurlMuted" },
                })
                if M.s.overrides then
                    for _, o in ipairs(it.overridden or {}) do
                        local from = o.file and rel(o.file, root) or (o.source or "")
                        local t
                        if o.kind == "profile" then
                            -- Another profile's value: it would apply only with that profile.
                            local p = (o.source or ""):match("^profile: (.-) %(") or "?"
                            t = "     · in profile " .. p .. ": " .. short(o.value, math.max(36, M.s.width - 30))
                        else
                            t = "     ↳ overrides "
                                .. short(o.value, math.max(36, M.s.width - 24 - vim.fn.strdisplaywidth(from)))
                                .. "  "
                                .. from
                        end
                        add(t, { kind = "source", src = o, item = it }, { { 0, -1, "HurlMuted" } })
                    end
                end
            end
            add("")
        end
    end
    if not next(groups) then
        add(" No variables yet: add them to .hurl/.env or .hurl/settings.json", {}, { { 0, -1, "HurlMuted" } })
    end
    -- Secrets the project's files use: set or missing in this session.
    local required = project.required_secrets(root)
    for name in pairs(secret_names) do
        if not vim.tbl_contains(required, name) then
            table.insert(required, name)
        end
    end
    table.sort(required)
    if #required > 0 then
        add(" Secrets (:Hurl secret, this Neovim only)", { kind = "group" }, { { 0, -1, "HurlSection" } })
        for _, name in ipairs(required) do
            local ok = state.has_secret(root, name)
            local note = "  missing: S sets it"
            if ok then
                local here = (state.secrets and state.secrets(root) or {})[name] ~= nil
                note = (not here and (vim.env["HURL_SECRET_" .. name] or vim.env["HURL_VARIABLE_" .. name]))
                        and "  from the shell"
                    or ""
            end
            add(
                "   " .. (ok and "✓ " or "✗ ") .. name .. note,
                { kind = "secret", name = name },
                { { 3, 3 + #(ok and "✓" or "✗"), ok and "HurlPass" or "HurlFail" } }
            )
        end
        add("")
    end
    return lines, hls, rows
end

M.help = {
    { "<CR>", "go to where the value is set (on a folded group: show it)" },
    { "<C-x> <C-v> <C-t>", "the same in a split, a vertical split, a tab" },
    { "c", "change the value where it is stored (.env, settings.json, profile)" },
    { "a", "add a variable: pick the file and level" },
    { "D", "delete the value from where it is stored" },
    { "s", "set a session-only value (wins over every level)" },
    { "x", "remove the session value" },
    { "S", "set a secret for this session" },
    { "p", "pick the profile" },
    { "e", "open the level's settings or .env" },
    { "y", "copy the value" },
    { "o", "show / hide what each value overrides" },
    { "R", "refresh" },
    { "q", "close" },
}

local function client_for(root)
    local lsp = require("hurl.lsp")
    local all = lsp.clients()
    for _, c in ipairs(all) do
        if c.config.root_dir == root then
            return c
        end
    end
    return all[1]
end

local function request(client, method, params, handler)
    if vim.fn.has("nvim-0.11") == 1 then
        return client:request(method, params, handler)
    end
    return client.request(method, params, handler)
end

--- A value cut short in the list shows in full under it while the cursor is on it.
function M.preview()
    local buf = M.s.buf
    if not (buf and vim.api.nvim_buf_is_valid(buf)) then
        return
    end
    vim.api.nvim_buf_clear_namespace(buf, ns_full, 0, -1)
    local win = vim.fn.win_findbuf(buf)[1]
    if not win then
        return
    end
    local lnum = vim.api.nvim_win_get_cursor(win)[1]
    local r = M.s.rows[lnum] or {}
    if not (r.cut and r.item) then
        return
    end
    local v = tostring(r.item.value or "")
    local w = math.max(20, vim.api.nvim_win_get_width(win) - 8)
    local virt = {}
    for _, l in ipairs(vim.split(v, "\n", { plain = true })) do
        repeat
            local part = vim.fn.strcharpart(l, 0, w)
            table.insert(virt, { { "     " .. part, "String" } })
            l = vim.fn.strcharpart(l, w)
        until l == ""
    end
    vim.api.nvim_buf_set_extmark(buf, ns_full, lnum - 1, 0, { virt_lines = virt })
end

function M.render()
    local buf = M.s.buf
    if not (buf and vim.api.nvim_buf_is_valid(buf) and M.s.data) then
        return
    end
    local win = vim.fn.win_findbuf(buf)[1]
    M.s.width = win and vim.api.nvim_win_get_width(win) or 64
    local lines, hls, rows = M.build(M.s.data, M.s.root, state.variables(M.s.root))
    M.s.rows = rows
    vim.bo[buf].modifiable = true
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
    vim.bo[buf].modifiable = false
    vim.api.nvim_buf_clear_namespace(buf, ns, 0, -1)
    for _, h in ipairs(hls) do
        local text = lines[h[1] + 1] or ""
        pcall(vim.api.nvim_buf_set_extmark, buf, ns, h[1], h[2], {
            end_col = h[3] == -1 and #text or math.min(h[3], #text),
            hl_group = h[4],
        })
    end
    M.preview()
end

--- The language server's view of a project's variables (`hurl/variables`), to `cb`.
function M.fetch(root, cb)
    local client = root and client_for(root)
    if not client then
        notify("The language server isn't running: open a .hurl file of the project first.", vim.log.levels.WARN)
        return
    end
    request(client, "hurl/variables", { root = root }, function(err, result)
        vim.schedule(function()
            if err then
                notify("Variables: " .. (err.message or vim.inspect(err)), vim.log.levels.ERROR)
                return
            end
            cb(result)
        end)
    end)
end

--- Asks the language server again and redraws.
function M.refresh()
    M.fetch(M.s.root, function(result)
        M.s.data = result
        M.render()
    end)
end

-- ---------------------------------------------------------------------------
-- Writing values where they are stored
-- ---------------------------------------------------------------------------

local function clean(src)
    for k, x in pairs(src or {}) do
        if x == vim.NIL then
            src[k] = nil
        end
    end
    return src
end

--- Where a source's value is stored, as edit can write it: a dotenv file, or a path in
--- a settings.json. nil for values no file holds (environment, captures).
function M.target_of(src, name, root)
    src = clean(src)
    if not (src and src.file) then
        return nil
    end
    local label = rel(src.file, root or M.s.root or src.file)
    if src.kind == "env" or src.kind == "cache" or src.kind == "file" then
        return { file = src.file, env = true, label = label }
    end
    local path
    if src.kind == "settings" then
        path = { "variables", "inline", name }
    elseif src.kind == "secret" or src.secret then
        -- Never written to a file from here: a secret named in requiredSecrets, a
        -- secrets file or settings would land in plain text in a committed file.
        return nil
    elseif src.kind == "selected-profile" or src.kind == "profile" then
        local p = (src.source or ""):gsub("%s+%(not selected%)$", ""):match("^profile: (.+)$")
        if p then
            path = { "profiles", p, "variables", name }
            label = label .. " (profile " .. p .. ")"
        end
    end
    return path and { file = src.file, path = path, label = label } or nil
end

--- Writes `name = value` to `target` (from target_of, or one picked for a new variable).
function M.write(target, name, value)
    local edit = require("hurl.edit")
    local ok, err
    if target.session then
        state.set_variable(target.root, name, value)
        ok = true
    elseif target.env then
        ok, err = edit.set_env(target.file, name, value)
    else
        ok, err = edit.set_settings(target.file, target.path, edit.typed(value))
    end
    if not ok then
        notify("Couldn't write " .. name .. ": " .. tostring(err), vim.log.levels.ERROR)
        return false
    end
    notify(name .. " = " .. (target.secret and "••••••" or value) .. "  (" .. target.label .. ")")
    if M.s.buf and vim.api.nvim_buf_is_valid(M.s.buf) then
        M.render()
        vim.defer_fn(M.refresh, 200)
    end
    return true
end

--- Places a new variable can go: each level's .env, .env.local and settings.json (and
--- its profiles), nearest first, then this session only.
function M.targets(root, levels)
    local out = {}
    for i, dir in ipairs(levels or { root }) do
        local where = i == 1 and "this project" or ("inherited level " .. rel(dir, root))
        local hurl = dir .. "/.hurl/"
        table.insert(out, { file = hurl .. ".env", env = true, label = rel(hurl .. ".env", root) .. " · " .. where })
        table.insert(out, {
            file = hurl .. ".env.local",
            env = true,
            label = rel(hurl .. ".env.local", root) .. " · " .. where .. ", not committed",
        })
        table.insert(out, {
            file = hurl .. "settings.json",
            path = { "variables", "inline" },
            label = rel(hurl .. "settings.json", root) .. " · " .. where,
        })
        if i == 1 then
            for _, p in ipairs(project.profiles(root)) do
                table.insert(out, {
                    file = hurl .. "settings.json",
                    path = { "profiles", p, "variables" },
                    label = rel(hurl .. "settings.json", root) .. " · profile " .. p,
                })
            end
        end
    end
    table.insert(out, { session = true, root = root, label = "this Neovim session only" })
    return out
end

--- Asks where a new variable goes, then writes it.
function M.add(root, levels, name, value)
    local pick = require("hurl.pick")
    local function place(n, v)
        pick.select(M.targets(root, levels), {
            prompt = "Where should " .. n .. " go?",
            format_item = function(t)
                return t.label
            end,
        }, function(t)
            if t then
                if t.path then
                    t = vim.tbl_extend("force", t, { path = vim.list_extend(vim.deepcopy(t.path), { n }) })
                end
                M.write(t, n, v)
            end
        end)
    end
    local function ask_value(n)
        if not n or n == "" then
            return
        end
        if value then
            return place(n, value)
        end
        require("hurl.pick").input({ prompt = n .. " = " }, function(v)
            if v then
                place(n, v)
            end
        end)
    end
    if name then
        return ask_value(name)
    end
    require("hurl.pick").input({ prompt = "New variable name: " }, ask_value)
end

--- Sets a variable where its value comes from now; a new one asks where it goes.
--- `:Hurl var set`.
function M.set_stored(root, name, value)
    M.fetch(root, function(data)
        local found
        for _, v in ipairs(data.variables or {}) do
            if v.name == name then
                found = v
            end
        end
        local first = found and found.sources and found.sources[1]
        if first and (first.secret or first.kind == "secret") then
            -- A secret is set for this session only, never written to a file.
            local function put(v)
                if v and v ~= "" then
                    state.set_secret(root, name, v)
                    notify("Secret " .. name .. " is set for this Neovim session.")
                    if M.s.buf and vim.api.nvim_buf_is_valid(M.s.buf) then
                        M.render()
                    end
                end
            end
            if value then
                return put(value)
            end
            return require("hurl.pick").input(
                { prompt = "Secret " .. name .. " (this session only): ", secret = true },
                put
            )
        end
        local session = state.variables(root)[name] ~= nil
        local target = session and { session = true, root = root, label = "this Neovim session only" }
            or (found and M.target_of(found.sources and found.sources[1], name, root))
        if not target then
            return M.add(root, data.levels, name, value)
        end
        local function go(v)
            if v then
                M.write(target, name, v)
            end
        end
        if value then
            return go(value)
        end
        local current = found and found.sources and found.sources[1] or {}
        require("hurl.pick").input({
            prompt = name .. " (" .. target.label .. ") = ",
            default = not current.secret and current.value or nil,
        }, go)
    end)
end

local function row()
    return M.s.rows[vim.api.nvim_win_get_cursor(0)[1]] or {}
end

function M.goto_row(how)
    local r = row()
    local src = r.src
    if r.kind == "group" and r.key == "files" then
        M.s.show_files = not M.s.show_files
        return M.render()
    end
    if r.kind == "group" and r.dir then
        return M.edit_level(r.dir, how)
    end
    if not (src and src.file) then
        if r.item and r.item.session then
            notify("A session value (:Hurl var): x removes it.")
        end
        return
    end
    project.open_file(src.file, (src.line or 0) + 1, how)
end

function M.edit_level(dir, how)
    local settings = dir .. "/.hurl/settings.json"
    local env = dir .. "/.hurl/.env"
    local target = vim.fn.filereadable(settings) == 1 and settings or env
    project.open_file(target, nil, how)
end

local function name_at()
    local r = row()
    return r.item and r.item.name or r.name
end

--- Changes the value under the cursor where it is stored.
function M.change()
    local r = row()
    local it = r.item
    if not it then
        return M.add(M.s.root, M.s.data and M.s.data.levels)
    end
    if it.session and r.kind ~= "source" then
        return M.set_session()
    end
    local src = r.src or it.src
    local target = M.target_of(src, it.name)
    if not target then
        notify(
            it.name
                .. " comes from "
                .. ((src and src.source) or "outside the project's files")
                .. ": s sets a session value instead.",
            vim.log.levels.WARN
        )
        return
    end
    require("hurl.pick").input({
        prompt = it.name .. " (" .. target.label .. ") = ",
        default = not (src and src.secret) and tostring(src and src.value or "") or nil,
    }, function(v)
        if v then
            M.write(target, it.name, v)
        end
    end)
end

--- Deletes the value under the cursor from where it is stored.
function M.delete()
    local r = row()
    local it = r.item
    if not it then
        return
    end
    if it.session and r.kind ~= "source" then
        return M.remove_session()
    end
    local target = M.target_of(r.src or it.src, it.name)
    if not target then
        return
    end
    require("hurl.pick").select({ "Cancel", "Delete" }, {
        prompt = "Delete " .. it.name .. " from " .. target.label .. "?",
    }, function(choice)
        if choice ~= "Delete" then
            return
        end
        local edit = require("hurl.edit")
        local ok, err
        if target.env then
            ok, err = edit.remove_env(target.file, it.name)
        else
            ok, err = edit.remove_settings(target.file, target.path)
        end
        if not ok then
            notify("Couldn't delete " .. it.name .. ": " .. tostring(err), vim.log.levels.ERROR)
        end
        vim.defer_fn(M.refresh, 200)
    end)
end

function M.set_session()
    local name = name_at()
    local r = row()
    local current = name and state.variables(M.s.root)[name]
    if current == nil and r.item and not (r.item.src and r.item.src.secret) then
        current = r.item.value
    end
    require("hurl.pick").input({
        prompt = "Session value" .. (name and (" for " .. name) or " (name=value)") .. ": ",
        default = current ~= nil and tostring(current) or nil,
    }, function(input)
        if not input or input == "" then
            return
        end
        local n, v = name, input
        if not n then
            n, v = input:match("^([%w_%-]+)=(.*)$")
            if not n then
                notify("Write it as name=value.", vim.log.levels.WARN)
                return
            end
        end
        state.set_variable(M.s.root, n, v)
        M.render()
    end)
end

function M.remove_session()
    local name = name_at()
    if name and state.variables(M.s.root)[name] ~= nil then
        state.remove_variable(M.s.root, name)
        M.render()
    else
        notify("No session value here.")
    end
end

function M.set_secret()
    local name = name_at()
    local function set(n)
        require("hurl.pick").input({ prompt = "Secret " .. n .. ": ", secret = true }, function(v)
            if v and v ~= "" then
                state.set_secret(M.s.root, n, v)
                M.render()
            end
        end)
    end
    if name then
        return set(name)
    end
    require("hurl.pick").input({ prompt = "Secret name: " }, function(n)
        if n and n ~= "" then
            set(n)
        end
    end)
end

local function map(buf, lhs, fn, desc)
    vim.keymap.set("n", lhs, fn, { buffer = buf, silent = true, nowait = true, desc = "Hurl variables: " .. desc })
end

--- Opens (or focuses) the panel for the current project.
function M.open(root)
    root = root or project.current_root()
    if not project.has_project(root) then
        notify("Not in a Hurl project (a folder with .hurl/).", vim.log.levels.WARN)
        return
    end
    M.s.root = root
    local buf = project.live(M.s.buf)
    if not buf then
        buf = vim.api.nvim_create_buf(false, true)
        M.s.buf = buf
        vim.api.nvim_buf_set_name(buf, "hurl://variables")
        vim.bo[buf].bufhidden = "hide"
        vim.bo[buf].filetype = "hurl-variables"
        vim.b[buf].hurl_panel = "variables"
        require("hurl.icons").register()
        map(buf, "<CR>", function()
            M.goto_row()
        end, "go to definition")
        for key, how in pairs({ ["<C-x>"] = "split", ["<C-v>"] = "vsplit", ["<C-t>"] = "tab" }) do
            map(buf, key, function()
                M.goto_row(how)
            end, "go to definition in a " .. how)
        end
        map(buf, "c", M.change, "change the value where it is stored")
        map(buf, "a", function()
            M.add(M.s.root, M.s.data and M.s.data.levels)
        end, "add a variable")
        map(buf, "D", M.delete, "delete the value where it is stored")
        map(buf, "s", M.set_session, "set a session-only value")
        map(buf, "x", M.remove_session, "remove the session value")
        map(buf, "S", M.set_secret, "set a secret")
        map(buf, "p", function()
            require("hurl").select_profile()
        end, "pick the profile")
        map(buf, "e", function()
            local r = row()
            if r.src and r.src.file then
                return project.open_file(r.src.file, (r.src.line or 0) + 1)
            end
            M.edit_level(r.dir or M.s.root)
        end, "open the level")
        map(buf, "y", function()
            local r = row()
            local v = r.src and r.src.value or (r.item and r.item.value)
            if v and not (r.src and r.src.secret) then
                project.copy(tostring(v))
                notify("Copied.")
            end
        end, "copy the value")
        map(buf, "o", function()
            M.s.overrides = not M.s.overrides
            M.render()
        end, "overrides")
        map(buf, "R", M.refresh, "refresh")
        map(buf, "q", function()
            project.close_window()
        end, "close")
        map(buf, "g?", function()
            local out = {}
            for _, h in ipairs(M.help) do
                table.insert(out, string.format("  %-17s %s", h[1], h[2]))
            end
            vim.api.nvim_echo({ { table.concat(out, "\n") } }, false, {})
        end, "help")
        local group = vim.api.nvim_create_augroup("hurl.variables", { clear = true })
        local function later()
            if M.s.buf and vim.api.nvim_buf_is_valid(M.s.buf) and #vim.fn.win_findbuf(M.s.buf) > 0 then
                vim.defer_fn(M.refresh, 150)
            end
        end
        vim.api.nvim_create_autocmd("BufWritePost", {
            group = group,
            pattern = { "*/.hurl/.env*", "*/.hurl/settings.json", "*.hurl" },
            callback = later,
        })
        vim.api.nvim_create_autocmd("User", { group = group, pattern = "HurlRunPost", callback = later })
        vim.api.nvim_create_autocmd("CursorMoved", { group = group, buffer = buf, callback = M.preview })
        state.on_profile(function()
            later()
        end)
    end
    local win = vim.fn.win_findbuf(buf)[1]
    if win then
        vim.api.nvim_set_current_win(win)
        -- Other panels may have squeezed it since.
        if vim.api.nvim_win_get_width(win) < 30 then
            vim.api.nvim_win_set_width(win, math.min(64, math.floor(vim.o.columns / 2)))
        end
    else
        vim.cmd("botright vertical 64split")
        vim.api.nvim_win_set_buf(0, buf)
        win = vim.api.nvim_get_current_win()
        for o, v in pairs({
            number = false,
            relativenumber = false,
            signcolumn = "no",
            wrap = false,
            winfixwidth = true,
        }) do
            vim.api.nvim_set_option_value(o, v, { scope = "local", win = win })
        end
    end
    -- Start the language server when no .hurl file is open yet.
    if not client_for(root) then
        local file = vim.fs.find(function(n)
            return n:match("%.hurl$") ~= nil
        end, { path = root, type = "file", limit = 1 })[1]
        if file then
            local b = vim.fn.bufadd(file)
            vim.fn.bufload(b)
            require("hurl.lsp").attach(b)
            vim.wait(3000, function()
                return client_for(root) ~= nil and client_for(root).initialized
            end)
        end
    end
    M.refresh()
end

return M
