--- `:Hurl variables`: every variable the project sees, grouped by where its value comes
--- from (session, profile, this project, each inherited level, ...), with the values it
--- overrides below it. The language server resolves them (`hurl/variables`), exactly as
--- hover, completion and runs do; session variables and secrets come from this Neovim.
local project = require("hurl.project")
local state = require("hurl.state")

local M = {}

local ns = vim.api.nvim_create_namespace("hurl.variables")

---@type { buf: integer|nil, root: string|nil, data: table|nil, rows: table, overrides: boolean }
M.s = { rows = {}, overrides = true }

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
    local seen = {}
    for _, v in ipairs(data.variables or {}) do
        seen[v.name] = true
        local sources = v.sources or {}
        if session[v.name] ~= nil then
            put("session", "Session (:Hurl var, this Neovim only)", {
                name = v.name,
                value = session[v.name],
                where = "session",
                session = true,
                overridden = sources,
            })
        elseif #sources > 0 then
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
            add(" " .. title, { kind = "group", dir = (key ~= "session" and key:sub(1, 1) == "/") and key or nil }, {
                { 0, -1, "HurlSection" },
            })
            for _, it in ipairs(items) do
                local name = it.name .. string.rep(" ", math.max(0, width - vim.fn.strdisplaywidth(it.name)))
                local value = short(it.value)
                local text = "   " .. name .. " = " .. value
                local where = "  " .. it.where
                local line = text .. where
                local vstart = #("   " .. name .. " = ")
                add(line, { kind = "var", item = it, src = it.src }, {
                    { 3, 3 + #it.name, "Identifier" },
                    { vstart, vstart + #value, it.src and it.src.secret and "HurlMuted" or "String" },
                    { #text, -1, "HurlMuted" },
                })
                if M.s.overrides then
                    for _, o in ipairs(it.overridden or {}) do
                        local from = o.file and rel(o.file, root) or (o.source or "")
                        local t = "     ↳ overrides " .. short(o.value, 30) .. "  " .. from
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
    if #required > 0 then
        add(" Secrets (:Hurl secret, this Neovim only)", { kind = "group" }, { { 0, -1, "HurlSection" } })
        for _, name in ipairs(required) do
            local ok = state.has_secret(root, name)
            add(
                "   " .. (ok and "✓ " or "✗ ") .. name .. (ok and "" or "  missing: S sets it"),
                { kind = "secret", name = name },
                { { 3, 3 + #(ok and "✓" or "✗"), ok and "HurlPass" or "HurlFail" } }
            )
        end
        add("")
    end
    return lines, hls, rows
end

M.help = {
    { "<CR>", "go to where the value is set" },
    { "s", "set a session value (wins over every level)" },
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

function M.render()
    local buf = M.s.buf
    if not (buf and vim.api.nvim_buf_is_valid(buf) and M.s.data) then
        return
    end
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
end

--- Asks the language server again and redraws.
function M.refresh()
    local root = M.s.root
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
            M.s.data = result
            M.render()
        end)
    end)
end

local function row()
    return M.s.rows[vim.api.nvim_win_get_cursor(0)[1]] or {}
end

local function in_prev_window(fn)
    vim.cmd("wincmd p")
    if vim.bo.buftype ~= "" and vim.api.nvim_get_current_buf() == M.s.buf then
        vim.cmd("leftabove vsplit")
    end
    fn()
end

function M.goto_row()
    local r = row()
    local src = r.src
    if r.kind == "group" and r.dir then
        return M.edit_level(r.dir)
    end
    if not (src and src.file) then
        if r.item and r.item.session then
            notify("A session value (:Hurl var): x removes it.")
        end
        return
    end
    in_prev_window(function()
        vim.cmd("edit " .. vim.fn.fnameescape(src.file))
        pcall(vim.api.nvim_win_set_cursor, 0, { (src.line or 0) + 1, 0 })
        vim.cmd("normal! zv")
    end)
end

function M.edit_level(dir)
    local settings = dir .. "/.hurl/settings.json"
    local env = dir .. "/.hurl/.env"
    local target = vim.fn.filereadable(settings) == 1 and settings or env
    in_prev_window(function()
        vim.cmd("edit " .. vim.fn.fnameescape(target))
    end)
end

local function name_at()
    local r = row()
    return r.item and r.item.name or r.name
end

function M.set_session()
    local name = name_at()
    vim.ui.input(
        { prompt = "Session value" .. (name and (" for " .. name) or " (name=value)") .. ": " },
        function(input)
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
        end
    )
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
        vim.ui.input({ prompt = "Secret " .. n .. ": " }, function(v)
            if v and v ~= "" then
                state.set_secret(M.s.root, n, v)
                M.render()
            end
        end)
    end
    if name then
        return set(name)
    end
    vim.ui.input({ prompt = "Secret name: " }, function(n)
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
    local buf = M.s.buf
    if not (buf and vim.api.nvim_buf_is_valid(buf)) then
        buf = vim.api.nvim_create_buf(false, true)
        M.s.buf = buf
        vim.api.nvim_buf_set_name(buf, "hurl://variables")
        vim.bo[buf].bufhidden = "hide"
        vim.bo[buf].filetype = "hurl-variables"
        map(buf, "<CR>", M.goto_row, "go to definition")
        map(buf, "s", M.set_session, "set a session value")
        map(buf, "x", M.remove_session, "remove the session value")
        map(buf, "S", M.set_secret, "set a secret")
        map(buf, "p", function()
            require("hurl").select_profile()
        end, "pick the profile")
        map(buf, "e", function()
            local r = row()
            local dir = r.dir or (r.src and r.src.dir) or M.s.root
            M.edit_level(dir)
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
        map(buf, "q", "<Cmd>close<CR>", "close")
        map(buf, "g?", function()
            local out = {}
            for _, h in ipairs(M.help) do
                table.insert(out, string.format("  %-6s %s", h[1], h[2]))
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
        state.on_profile(function()
            later()
        end)
    end
    local win = vim.fn.win_findbuf(buf)[1]
    if win then
        vim.api.nvim_set_current_win(win)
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
