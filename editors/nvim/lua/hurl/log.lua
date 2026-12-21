--- The run log: what Hurl and the hook scripts print (errors, console.log, timings), for
--- every run of this Neovim session, as it happens. `:Hurl log` shows it in a split at
--- the bottom, which follows new output while the cursor is on its last line.
local M = {}

M.max_lines = 5000
local buf

local function ensure()
    if buf and vim.api.nvim_buf_is_valid(buf) then
        return buf
    end
    buf = vim.api.nvim_create_buf(false, true)
    vim.api.nvim_buf_set_name(buf, "hurl://log")
    vim.bo[buf].bufhidden = "hide"
    vim.bo[buf].swapfile = false
    vim.bo[buf].modifiable = false
    vim.bo[buf].filetype = "hurl-log"
    vim.b[buf].hurl_panel = "log"
    local function map(lhs, fn, desc)
        vim.keymap.set("n", lhs, fn, { buffer = buf, silent = true, nowait = true, desc = "Hurl log: " .. desc })
    end
    map("q", "<Cmd>close<CR>", "close")
    map("C", M.clear, "clear")
    map("]]", function()
        vim.fn.search("^── ", "W")
    end, "next run")
    map("[[", function()
        vim.fn.search("^── ", "bW")
    end, "previous run")
    map("g?", function()
        vim.api.nvim_echo({
            { "  ]] [[  next / previous run\n  C      clear\n  q      close" },
        }, false, {})
    end, "help")
    return buf
end

--- Adds lines at the end; windows showing the log follow when they were at its end.
local function append(lines)
    local b = ensure()
    local follow = {}
    local count = vim.api.nvim_buf_line_count(b)
    for _, w in ipairs(vim.fn.win_findbuf(b)) do
        follow[w] = vim.api.nvim_win_get_cursor(w)[1] >= count
    end
    local empty = count == 1 and vim.api.nvim_buf_get_lines(b, 0, 1, false)[1] == ""
    vim.bo[b].modifiable = true
    vim.api.nvim_buf_set_lines(b, empty and 0 or -1, -1, false, lines)
    local over = vim.api.nvim_buf_line_count(b) - M.max_lines
    if over > 0 then
        vim.api.nvim_buf_set_lines(b, 0, over, false, {})
    end
    vim.bo[b].modifiable = false
    count = vim.api.nvim_buf_line_count(b)
    for w, f in pairs(follow) do
        if f and vim.api.nvim_win_is_valid(w) then
            vim.api.nvim_win_set_cursor(w, { count, 0 })
        end
    end
end

--- Starts a run's section; returns a function that takes its output as it comes.
---@param title string what runs (a file, a request)
---@param detail? string profile, …
function M.start(title, detail)
    append({
        "",
        string.format(
            "── %s  %s%s",
            os.date("%H:%M:%S"),
            title,
            detail and detail ~= "" and ("  · " .. detail) or ""
        ),
    })
    local partial = ""
    return function(data)
        local text = partial .. data
        local lines = vim.split(text, "\n", { plain = true })
        partial = table.remove(lines)
        if #lines > 0 then
            append(lines)
        end
    end, function(summary)
        if partial ~= "" then
            append({ partial })
            partial = ""
        end
        if summary then
            append({ "   " .. summary })
        end
    end
end

--- One line per request of a finished run (status, time, the request), and each failed
--- assert under it.
function M.results(list)
    local results = require("hurl.results")
    local lines = {}
    for _, r in ipairs(list or {}) do
        local status = results.summary(r)
        local call = r.calls and r.calls[#r.calls]
        local req = call and call.request or {}
        -- The `# @name` as the response bar shows it, else the method and URL.
        local ok, name = pcall(require("hurl.response").request_name, r)
        local what = (ok and name) or ((req.method or "") .. " " .. (req.url or ""))
        table.insert(lines, string.format("   %s  %s  (line %d)", status, vim.trim(what), r.line or 0))
        for _, a in ipairs(r.asserts or {}) do
            if not a.success then
                local msg = results.short_message and results.short_message(a.message) or (a.message or "")
                table.insert(lines, string.format("       line %d: %s", a.line or 0, (msg:gsub("\n", " "))))
            end
        end
    end
    if #lines > 0 then
        append(lines)
    end
end

--- A line under the run (its summary).
function M.note(text)
    append({ "   " .. text })
end

function M.clear()
    local b = ensure()
    vim.bo[b].modifiable = true
    vim.api.nvim_buf_set_lines(b, 0, -1, false, {})
    vim.bo[b].modifiable = false
end

--- Shows the log in a split at the bottom (or goes to it), at its end.
function M.open()
    local b = ensure()
    local win = vim.fn.win_findbuf(b)[1]
    if win then
        vim.api.nvim_set_current_win(win)
    else
        vim.cmd("botright 12split")
        vim.api.nvim_win_set_buf(0, b)
        win = vim.api.nvim_get_current_win()
        for o, v in pairs({ number = false, relativenumber = false, signcolumn = "no", wrap = true }) do
            vim.api.nvim_set_option_value(o, v, { scope = "local", win = win })
        end
    end
    vim.api.nvim_win_set_cursor(win, { vim.api.nvim_buf_line_count(b), 0 })
end

--- Opens the log, or closes it when it is shown.
function M.toggle()
    local win = buf and vim.api.nvim_buf_is_valid(buf) and vim.fn.win_findbuf(buf)[1]
    if win then
        vim.api.nvim_win_close(win, false)
    else
        M.open()
    end
end

return M
