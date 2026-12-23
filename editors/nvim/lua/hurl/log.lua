--- The run log: what Hurl and the hook scripts print (errors, console.log, timings), for
--- every run of this Neovim session, as it happens. `:Hurl log` shows it in a split at
--- the bottom, which follows new output while the cursor is on its last line.
local M = {}

M.max_lines = 5000
local buf

local function ensure()
    buf = require("hurl.project").live(buf)
    if buf then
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
    map("q", function()
        require("hurl.project").close_window()
    end, "close")
    map("C", M.clear, "clear")
    map("<CR>", function()
        local file, line = M.target()
        if file then
            require("hurl.project").open_file(file, line)
        end
    end, "open the request")
    map("]]", function()
        vim.fn.search("^── ", "W")
    end, "next run")
    map("[[", function()
        vim.fn.search("^── ", "bW")
    end, "previous run")
    map("g?", function()
        vim.api.nvim_echo({
            {
                "  <CR>   open the request (or Hurl's --> file:line)\n  ]] [[  next / previous run\n  C      clear\n  q      close",
            },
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

local ns = vim.api.nvim_create_namespace("hurl.log")
-- Rows' targets for <CR>: extmark id -> { file, line }.
local targets = {}

--- Adds lines made of `{ text, group }` chunks, colored with extmarks (badges, marks);
--- a chunk's third field is a `{ file, line }` that <CR> on that row opens.
local function append_chunks(rows)
    local texts = {}
    for i, chunks in ipairs(rows) do
        for _, c in ipairs(chunks) do
            c[1] = c[1]:gsub("\r?\n", " ")
        end
        local t = {}
        for _, c in ipairs(chunks) do
            table.insert(t, c[1])
        end
        texts[i] = table.concat(t)
    end
    append(texts)
    local b = ensure()
    local first = vim.api.nvim_buf_line_count(b) - #rows
    for i, chunks in ipairs(rows) do
        local row, col = first + i - 1, 0
        if row >= 0 then
            for _, c in ipairs(chunks) do
                if c[2] and #c[1] > 0 then
                    vim.api.nvim_buf_set_extmark(b, ns, row, col, {
                        end_col = col + #c[1],
                        hl_group = c[2],
                        -- Gone with its line, once the log is full and old lines are cut.
                        invalidate = true,
                        undo_restore = false,
                    })
                end
                if c[3] then
                    local id = vim.api.nvim_buf_set_extmark(
                        b,
                        ns,
                        row,
                        0,
                        { end_col = #texts[i], invalidate = true, undo_restore = false }
                    )
                    targets[id] = c[3]
                end
                col = col + #c[1]
            end
        end
    end
end

--- Starts a run's section; returns a function that takes its output as it comes.
---@param title string what runs (a file, a request)
---@param detail? string profile, …
function M.start(title, detail)
    append({ "" })
    local head =
        { { "── ", "HurlLogRule" }, { os.date("%H:%M:%S"), "HurlMuted" }, { "  " }, { title, "HurlLogTitle" } }
    if detail and detail ~= "" then
        table.insert(head, { "  · " .. detail, "HurlMuted" })
    end
    append_chunks({ head })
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
            append_chunks({ { { "   " }, { summary, "HurlMuted" } } })
        end
    end
end

local method_badges = {
    GET = "HurlBadgeGet",
    HEAD = "HurlBadgeGet",
    POST = "HurlBadgePost",
    PUT = "HurlBadgePut",
    PATCH = "HurlBadgePatch",
    DELETE = "HurlBadgeDelete",
}

--- One line per request of a finished run, colored like the response window's bar:
--- the mark, the status and method as blocks, the name (or URL), the time; each failed
--- assert under it. <CR> on a line opens the request.
function M.results(list)
    local results = require("hurl.results")
    local rows = {}
    for _, r in ipairs(list or {}) do
        local call = r.calls and r.calls[#r.calls]
        local req = call and call.request or {}
        local resp = results.response(r)
        local ok_m, m, u = pcall(require("hurl.response").request_of, r)
        local method = req.method or (ok_m and m) or nil
        local ok, name = pcall(require("hurl.response").request_name, r)
        name = ok and name or nil
        local what = name or req.url or (ok_m and u) or ""
        local target = r.file and { r.file, r.line or 1 } or nil
        local row = { { "   " } }
        if r.skipped then
            vim.list_extend(row, { { "⊘", "HurlSkipped", target }, { "  skipped  ", "HurlSkipped" } })
        elseif not resp then
            vim.list_extend(row, { { "✗", "HurlFail", target }, { "  no response  ", "HurlFail" } })
        else
            local failed = results.failed(r)
            local code = tonumber(resp.status)
            local class = code and math.floor(code / 100) or 0
            vim.list_extend(row, {
                { failed and "✗" or "✓", failed and "HurlFail" or "HurlPass", target },
                { " " },
                {
                    " " .. tostring(resp.status) .. " ",
                    class >= 2 and class <= 5 and ("HurlBadge" .. class .. "xx") or "HurlBadgeOther",
                },
                { " " },
            })
        end
        if method then
            vim.list_extend(row, { { " " .. method .. " ", method_badges[method] or "HurlBadgeOther" }, { " " } })
        end
        table.insert(row, { vim.trim(what), name and "HurlHeaderName" or "HurlHeaderUrl" })
        local _, _, ms = (results.summary(r) or ""):find("(%d[%d.]* m?s)")
        if ms and not r.skipped then
            table.insert(row, { "  " .. ms, "HurlLogTime" })
        end
        vim.list_extend(row, { { "  " }, { "line " .. (r.line or 0), "HurlLogLink" } })
        table.insert(rows, row)
        for _, a in ipairs(r.asserts or {}) do
            if not a.success then
                local at = require("hurl.scripts").where(r, a)
                local msg = at and at.text or results.short_message(a.message)
                local place = at and (vim.fs.basename(at.file) .. ":" .. at.line) or ("line " .. (a.line or 0))
                table.insert(rows, {
                    { "       " },
                    { place, "HurlLogLink", at and { at.file, at.line } or r.file and { r.file, a.line or 1 } or nil },
                    { "  " },
                    { (msg:gsub("\n", " ")), "HurlFail" },
                })
            end
        end
    end
    if #rows > 0 then
        append_chunks(rows)
    end
end

--- Where <CR> on the cursor's row goes: a result's request, or Hurl's `--> file:line`.
function M.target()
    local b = ensure()
    local row = vim.api.nvim_win_get_cursor(0)[1] - 1
    for _, m in ipairs(vim.api.nvim_buf_get_extmarks(b, ns, { row, 0 }, { row, -1 }, {})) do
        if targets[m[1]] then
            return targets[m[1]][1], targets[m[1]][2]
        end
    end
    local text = vim.api.nvim_buf_get_lines(b, row, row + 1, false)[1] or ""
    local file, line = text:match("%-%->%s+(.-):(%d+)")
    if not file then
        file, line = text:match("^note: (.-%.hurl):(%d+)")
    end
    if file then
        return file, tonumber(line)
    end
end

--- A line under the run (its summary).
function M.note(text)
    local failed = text:find("failed") and not text:find(", all passed")
    append_chunks({ { { "   " }, { failed and "✗ " or "✓ ", failed and "HurlFail" or "HurlPass" }, { text } } })
end

function M.clear()
    local b = ensure()
    vim.bo[b].modifiable = true
    vim.api.nvim_buf_set_lines(b, 0, -1, false, {})
    vim.bo[b].modifiable = false
    vim.api.nvim_buf_clear_namespace(b, ns, 0, -1)
    targets = {}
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
        require("hurl.project").close_window(win)
    else
        M.open()
        if vim.api.nvim_buf_line_count(buf) == 1 and vim.api.nvim_buf_get_lines(buf, 0, 1, false)[1] == "" then
            vim.notify("The run log is empty: nothing has run since Neovim started.", vim.log.levels.INFO)
        end
    end
end

return M
