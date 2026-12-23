--- `:Hurl cookies`: the cookies kept between runs with the project's profile, by domain,
--- with what set each one: a response, a script's line, or you. `hurl-tools cookies` reads
--- and writes them, so a change can't clash with a run that saves the jar.
local project = require("hurl.project")
local runlog = require("hurl.runlog")
local state = require("hurl.state")

local M = {}

local ns = vim.api.nvim_create_namespace("hurl.cookies")

---@type { buf: integer|nil, root: string|nil, cookies: table[], rows: table[] }
M.s = { cookies = {}, rows = {} }

local function notify(msg, level)
    vim.notify(msg, level or vim.log.levels.INFO, { title = "Hurl" })
end

local function domain_of(c)
    return (c.domain:gsub("^%.", "")):lower()
end

--- The jar as lines, highlights `{ row, from, to, group }` and what each line shows.
function M.build(cookies, root, profile)
    local lines, hls, rows = {}, {}, {}
    local function add(chunks, r)
        local text = ""
        for _, c in ipairs(chunks) do
            if c[2] then
                table.insert(hls, { #lines, #text, #text + #c[1], c[2] })
            end
            text = text .. c[1]
        end
        table.insert(lines, text)
        rows[#lines] = r or {}
    end
    local where = vim.fn.fnamemodify(root, ":t") .. (profile and ("  ·  profile " .. profile) or "")
    add({ { "Cookies  ", "HurlSection" }, { where .. "  ·  g? help", "HurlMuted" } })
    if #cookies == 0 then
        add({ { "" } })
        add({ { "No cookies kept. The ones a server or script sets stay between runs,", "HurlMuted" } })
        add({ { "and show here with what set them. a adds one.", "HurlMuted" } })
        return lines, hls, rows
    end
    local width = 0
    for _, c in ipairs(cookies) do
        width = math.max(width, math.min(vim.fn.strdisplaywidth(c.name), 24))
    end
    local domain
    for _, c in ipairs(cookies) do
        if domain_of(c) ~= domain then
            domain = domain_of(c)
            add({ { "" } })
            add({ { domain, "HurlHeaderName" } }, { domain = domain })
        end
        local value = c.value
        if vim.fn.strchars(value) > 40 then
            value = vim.fn.strcharpart(value, 0, 39) .. "…"
        end
        local pad = string.rep(" ", math.max(width - vim.fn.strdisplaywidth(c.name), 0))
        local notes = {}
        if c.path ~= "/" then
            table.insert(notes, c.path)
        end
        if c.expired then
            table.insert(notes, "expired")
        end
        if c.by then
            table.insert(notes, runlog.by_text(c.by))
        end
        add({
            { "  " .. c.name, c.expired and "HurlSkipped" or "Identifier" },
            { pad .. "  " },
            { value, c.expired and "HurlSkipped" or "String" },
            { #notes > 0 and ("  " .. table.concat(notes, " · ")) or "", "HurlMuted" },
        }, { domain = domain, cookie = c })
    end
    return lines, hls, rows
end

function M.render()
    local buf = project.live(M.s.buf)
    if not buf then
        return
    end
    local lines, hls, rows = M.build(M.s.cookies, M.s.root, state.profile(M.s.root))
    M.s.rows = rows
    vim.bo[buf].modifiable = true
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
    vim.bo[buf].modifiable = false
    vim.api.nvim_buf_clear_namespace(buf, ns, 0, -1)
    for _, h in ipairs(hls) do
        vim.api.nvim_buf_set_extmark(buf, ns, h[1], h[2], { end_col = h[3], hl_group = h[4] })
    end
end

--- Runs `hurl-tools cookies <args>` and shows the jar it leaves; `done()` after that.
local function exec(args, stdin, done)
    local root = M.s.root
    local profile = state.profile(root)
    local all = { "cookies", "--json", "--root", root }
    if profile then
        vim.list_extend(all, { "--profile", profile })
    end
    vim.list_extend(all, args)
    require("hurl.tool").run(all, { cwd = root, stdin = stdin or "" }, function(res)
        if res.code ~= 0 then
            local why = vim.trim(res.stderr):gsub("^error:%s*", ""):match("[^\n]*")
            return notify("Cookies: " .. why, vim.log.levels.ERROR)
        end
        local ok, doc = pcall(vim.json.decode, res.stdout, { luanil = { object = true } })
        if root ~= M.s.root or profile ~= state.profile(root) then
            return
        end
        M.s.cookies = ok and doc.cookies or {}
        table.sort(M.s.cookies, function(a, b)
            local x = { domain_of(a), a.name, a.path, a.domain }
            local y = { domain_of(b), b.name, b.path, b.domain }
            for i = 1, 4 do
                if x[i] ~= y[i] then
                    return x[i] < y[i]
                end
            end
            return false
        end)
        M.render()
        if done then
            done()
        end
    end)
end

function M.refresh(done)
    exec({ "list" }, nil, done)
end

--- Refreshes the panel when a window shows it.
local function shown()
    if project.live(M.s.buf) and #vim.fn.win_findbuf(M.s.buf) > 0 then
        M.refresh()
    end
end

state.on_profile(shown)

local function row()
    return M.s.rows[vim.api.nvim_win_get_cursor(0)[1]] or {}
end

local function set(c, value)
    exec({ "set", "--path", c.path, "--", c.domain, c.name, "-" }, value)
end

--- Changes the value of the cookie under the cursor.
function M.change()
    local c = row().cookie
    if not c then
        return M.add()
    end
    require("hurl.pick").input({ prompt = c.name .. " (" .. domain_of(c) .. ") = ", default = c.value }, function(v)
        if v and v ~= c.value then
            set(c, v)
        end
    end)
end

--- Adds a cookie: to the domain under the cursor, else asks for one.
function M.add()
    local input = require("hurl.pick").input
    local function named(domain)
        input({ prompt = "Cookie for " .. domain .. " (name=value): " }, function(text)
            if not text or text == "" then
                return
            end
            local name, value = text:match("^%s*([^=]-)%s*=(.*)$")
            if not name or name == "" then
                return notify("Write it as name=value.", vim.log.levels.WARN)
            end
            set({ domain = domain, name = name, path = "/" }, value)
        end)
    end
    local here = row().domain
    if here then
        return named(here)
    end
    input({ prompt = "Domain (such as api.example.com): " }, function(domain)
        domain = domain and vim.trim(domain) or ""
        if domain ~= "" then
            named(domain)
        end
    end)
end

--- Deletes the cookie under the cursor; on a domain's line, every cookie of it.
function M.delete()
    local r = row()
    if r.cookie then
        local c = r.cookie
        return exec({ "delete", "--domain", c.domain, "--path", c.path, "--", c.name })
    elseif r.domain then
        M.clear(r.domain)
    end
end

--- Deletes every cookie (of `domain`), after asking.
function M.clear(domain)
    require("hurl.pick").select({ "Cancel", "Delete" }, {
        prompt = "Delete every cookie of "
            .. (domain or vim.fn.fnamemodify(M.s.root, ":t"))
            .. (state.profile(M.s.root) and (" with profile " .. state.profile(M.s.root)) or "")
            .. "?",
    }, function(choice)
        if choice == "Delete" then
            exec(domain and { "clear", "--domain", domain } or { "clear" })
        end
    end)
end

--- Opens what set the cookie under the cursor: the script's line, or the request.
function M.source(how)
    local c = row().cookie
    if not c then
        return
    end
    local file, line
    if c.by and c.by.kind ~= "hand" then
        file, line = runlog.target({ root = M.s.root }, {}, c.by)
    end
    if not file then
        return notify(
            c.by and (c.name .. " was " .. runlog.by_text(c.by) .. ".") or "Nothing noted what set " .. c.name .. "."
        )
    elseif vim.fn.filereadable(file) == 0 then
        return notify(vim.fs.basename(file) .. " is not there any more.", vim.log.levels.WARN)
    end
    project.open_file(file, line, how)
end

--- Shows every fact about the cookie under the cursor, its whole value included.
function M.details()
    local c = row().cookie
    if not c then
        return
    end
    local lines = {
        "Value     " .. c.value,
        "Sent to   "
            .. domain_of(c)
            .. c.path
            .. (c.includeSubdomains and " and its subdomains" or "")
            .. (c.secure and ", HTTPS only" or ""),
        "Expires   " .. (c.expires == 0 and "never (session cookie, kept between runs)" or (os.date(
            "%Y-%m-%d %H:%M",
            c.expires
        ) .. (c.expired and " (expired, not sent)" or ""))),
    }
    if c.httpOnly then
        table.insert(lines, "HttpOnly  yes")
    end
    if c.by then
        table.insert(lines, "Set by    " .. runlog.by_text(c.by):gsub("^set by ", ""))
    end
    vim.lsp.util.open_floating_preview(
        lines,
        "text",
        { border = "rounded", focus_id = "hurl.cookies", title = " " .. c.name .. " " }
    )
end

M.help = {
    { "<CR>", "open what set the cookie (<C-x> <C-v> <C-t>: split, vsplit, tab)" },
    { "K", "every detail, and the whole value" },
    { "c", "change the value" },
    { "a", "add a cookie" },
    { "D", "delete the cookie (on a domain: all of its cookies)" },
    { "X", "delete every cookie of the project (of the profile it runs with)" },
    { "y", "copy the value" },
    { "R", "refresh" },
    { "q", "close" },
}

local function map(buf, lhs, fn, desc)
    vim.keymap.set("n", lhs, fn, { buffer = buf, silent = true, nowait = true, desc = "Hurl cookies: " .. desc })
end

local function make()
    local buf = vim.api.nvim_create_buf(false, true)
    vim.api.nvim_buf_set_name(buf, "hurl://cookies")
    vim.bo[buf].bufhidden = "hide"
    vim.bo[buf].swapfile = false
    vim.bo[buf].modifiable = false
    vim.bo[buf].filetype = "hurl-cookies"
    vim.b[buf].hurl_panel = "cookies"
    require("hurl.icons").register()
    map(buf, "<CR>", function()
        M.source()
    end, "open what set it")
    map(buf, "gd", function()
        M.source()
    end, "open what set it")
    for key, how in pairs({ ["<C-x>"] = "split", ["<C-v>"] = "vsplit", ["<C-t>"] = "tab" }) do
        map(buf, key, function()
            M.source(how)
        end, "open what set it in a " .. how)
    end
    map(buf, "K", M.details, "details")
    map(buf, "c", M.change, "change the value")
    map(buf, "a", M.add, "add a cookie")
    map(buf, "D", M.delete, "delete")
    map(buf, "X", function()
        M.clear()
    end, "delete every cookie")
    map(buf, "y", function()
        local c = row().cookie
        if c then
            project.copy(c.value)
            notify("Copied the value of " .. c.name .. ".")
        end
    end, "copy the value")
    map(buf, "R", function()
        M.refresh()
    end, "refresh")
    map(buf, "q", function()
        project.close_window()
    end, "close")
    map(buf, "g?", function()
        local out = {}
        for _, h in ipairs(M.help) do
            table.insert(out, string.format("  %-5s %s", h[1], h[2]))
        end
        vim.api.nvim_echo({ { table.concat(out, "\n") } }, false, {})
    end, "help")
    local group = vim.api.nvim_create_augroup("hurl.cookies", { clear = true })
    vim.api.nvim_create_autocmd("User", { group = group, pattern = "HurlRunPost", callback = shown })
    -- A run in a terminal changes them too.
    vim.api.nvim_create_autocmd({ "FocusGained", "BufEnter" }, {
        group = group,
        callback = function(ev)
            if ev.event == "FocusGained" or ev.buf == M.s.buf then
                shown()
            end
        end,
    })
    return buf
end

--- Opens (or goes to) the panel for the current project.
function M.open(root)
    root = root or project.current_root()
    if not project.has_project(root) then
        return notify("Not in a Hurl project (a folder with .hurl/).", vim.log.levels.WARN)
    end
    if M.s.root ~= root then
        M.s.root, M.s.cookies = root, {}
    end
    M.s.buf = project.live(M.s.buf) or make()
    M.refresh(function()
        local win = vim.fn.win_findbuf(M.s.buf)[1]
        if win then
            return vim.api.nvim_set_current_win(win)
        end
        vim.cmd("botright 15split")
        vim.api.nvim_win_set_buf(0, M.s.buf)
        win = vim.api.nvim_get_current_win()
        for o, v in pairs({ number = false, relativenumber = false, signcolumn = "no", wrap = false, cursorline = true }) do
            vim.api.nvim_set_option_value(o, v, { scope = "local", win = win })
        end
        -- On the first cookie, so the keys act at once.
        for i = 1, #M.s.rows do
            if M.s.rows[i].cookie then
                vim.api.nvim_win_set_cursor(win, { i, 0 })
                break
            end
        end
    end)
end

return M
