--- Moving around requests: next/previous request, request text objects, and a picker of
--- every request in the project.
local project = require("hurl.project")

local M = {}

local function entries(buf)
    local lines = vim.api.nvim_buf_get_lines(buf or 0, 0, -1, false)
    return project.entries(lines), lines
end

--- The first line of a request with its comments (`# @name`, notes) above it.
local function start_with_comments(e, lines)
    local s = e.line
    while s > 1 and vim.trim(lines[s - 1] or ""):sub(1, 1) == "#" do
        s = s - 1
    end
    return s
end

--- Moves the cursor to the next (count > 0) or previous request, `count` times.
function M.jump(count)
    count = count or 1
    local es = entries(0)
    if #es == 0 then
        return
    end
    local line = vim.api.nvim_win_get_cursor(0)[1]
    local target
    if count > 0 then
        for _, e in ipairs(es) do
            if e.line > line then
                count = count - 1
                target = e
                if count == 0 then
                    break
                end
            end
        end
    else
        for i = #es, 1, -1 do
            local e = es[i]
            if e.line < line then
                count = count + 1
                target = e
                if count == 0 then
                    break
                end
            end
        end
    end
    if target then
        vim.cmd("normal! m'")
        vim.api.nvim_win_set_cursor(0, { target.line, 0 })
    end
end

--- Selects the request under the cursor: `inner` is the request itself (method line to
--- its last line); otherwise also its comments above and the blank lines after it.
function M.select(inner)
    local es, lines = entries(0)
    local line = vim.api.nvim_win_get_cursor(0)[1]
    local e = project.entry_at(es, lines, line)
    if not e then
        return
    end
    local s, f = e.line, e.end_line or e.line
    if not inner then
        s = start_with_comments(e, lines)
        local i = f + 1
        while i <= #lines and vim.trim(lines[i]) == "" do
            i = i + 1
        end
        f = i - 1
    end
    local mode = vim.fn.mode()
    if mode == "v" or mode == "V" or mode == "\22" then
        vim.cmd("normal! \27")
    end
    vim.api.nvim_win_set_cursor(0, { s, 0 })
    vim.cmd("normal! V")
    vim.api.nvim_win_set_cursor(0, { f, 0 })
end

--- The .hurl files of a project (not under .hurl/ or node_modules/).
function M.project_files(root)
    local files = vim.fs.find(function(name)
        return name:match("%.hurl$") ~= nil
    end, { path = root, type = "file", limit = math.huge })
    files = vim.tbl_filter(function(f)
        return not f:find("/%.hurl/") and not f:find("/node_modules/") and not f:find("/%.git/")
    end, files)
    table.sort(files)
    return files
end

local function file_lines(path)
    local b = vim.fn.bufnr(path)
    if b ~= -1 and vim.api.nvim_buf_is_loaded(b) then
        return vim.api.nvim_buf_get_lines(b, 0, -1, false)
    end
    local ok, lines = pcall(vim.fn.readfile, path)
    return ok and lines or {}
end

--- Every request of the project: { file, line, label, rel, mark }.
function M.project_requests(root)
    local results = require("hurl.results")
    local out = {}
    for _, f in ipairs(M.project_files(root)) do
        local rel = f:sub(#root + 2)
        for _, e in ipairs(project.entries(file_lines(f))) do
            local r = results.get(f, e.line)
            local mark = " "
            if r then
                mark = results.failed(r) and "✗" or "✓"
            end
            table.insert(out, { file = f, line = e.line, label = project.label(e), rel = rel, mark = mark })
        end
    end
    return out
end

--- Picks a request anywhere in the project and goes to it (vim.ui.select: Telescope,
--- fzf-lua, snacks or mini.pick show it when they replace vim.ui.select).
function M.find()
    local root = project.current_root()
    local items = M.project_requests(root)
    if #items == 0 then
        vim.notify("No requests in " .. vim.fn.fnamemodify(root, ":~"), vim.log.levels.WARN, { title = "Hurl" })
        return
    end
    local width = 0
    for _, it in ipairs(items) do
        width = math.max(width, vim.fn.strdisplaywidth(it.label))
    end
    width = math.min(width, 60)
    vim.ui.select(items, {
        prompt = "Hurl requests",
        kind = "hurl_request",
        format_item = function(it)
            local label = it.label
            if vim.fn.strdisplaywidth(label) > width then
                label = vim.fn.strcharpart(label, 0, width - 1) .. "…"
            end
            return string.format("%s %-" .. width .. "s  %s:%d", it.mark, label, it.rel, it.line)
        end,
    }, function(it)
        if not it then
            return
        end
        vim.cmd("edit " .. vim.fn.fnameescape(it.file))
        vim.api.nvim_win_set_cursor(0, { it.line, 0 })
        vim.cmd("normal! zz")
    end)
end

return M
