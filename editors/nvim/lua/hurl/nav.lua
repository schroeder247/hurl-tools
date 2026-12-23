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

--- `gd`: where the {{variable}} under the cursor is set. On a hook comment
--- (`# @after check.js`) the script, wherever on the line the cursor is.
function M.definition()
    local text = vim.api.nvim_get_current_line()
    local name = text:match("^%s*#%s*@before%s+(%S+)")
        or text:match("^%s*#%s*@after%s+(%S+)")
        or text:match("^%s*#%s*@onError%s+(%S+)")
    local file = name and require("hurl.scripts").path(project.root(vim.api.nvim_buf_get_name(0)), name)
    if file then
        vim.cmd("normal! m'")
        vim.cmd("edit " .. vim.fn.fnameescape(file))
        return
    end
    vim.lsp.buf.definition()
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
    local b = project.buffer(path)
    if b then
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
            table.insert(
                out,
                { file = f, line = e.line, label = project.label(e), name = e.name, rel = rel, mark = mark }
            )
        end
    end
    return out
end

--- Picks a request anywhere in the project and goes to it (vim.ui.select: Telescope,
--- fzf-lua, snacks or mini.pick show it when they replace vim.ui.select).
---@param text? string only requests with this in their name, URL or file; one goes there
function M.find(text)
    local root = project.current_root()
    local items = M.project_requests(root)
    if text and text ~= "" and #items > 0 then
        local exact = {}
        local all = items
        items = vim.tbl_filter(function(it)
            if it.name == text then
                table.insert(exact, it)
            end
            return (it.label .. " " .. it.rel):lower():find(text:lower(), 1, true) ~= nil
        end, all)
        items = #exact > 0 and exact or items
        if #items == 0 then
            vim.notify("No request matches " .. text, vim.log.levels.WARN, { title = "Hurl" })
            return
        end
    end
    local function go(it)
        if not it then
            return
        end
        vim.cmd("normal! m'")
        vim.cmd("edit " .. vim.fn.fnameescape(it.file))
        vim.api.nvim_win_set_cursor(0, { it.line, 0 })
        vim.cmd("normal! zz")
    end
    if text and text ~= "" and #items == 1 then
        return go(items[1])
    end
    if #items == 0 then
        vim.notify("No requests in " .. vim.fn.fnamemodify(root, ":~"), vim.log.levels.WARN, { title = "Hurl" })
        return
    end
    local width = 0
    for _, it in ipairs(items) do
        width = math.max(width, vim.fn.strdisplaywidth(it.label))
    end
    width = math.min(width, 60)
    require("hurl.pick").select(items, {
        prompt = "Hurl requests",
        kind = "hurl_request",
        format_item = function(it)
            local label = it.label
            if vim.fn.strdisplaywidth(label) > width then
                label = vim.fn.strcharpart(label, 0, width - 1) .. "…"
            end
            return string.format("%s %-" .. width .. "s  %s:%d", it.mark, label, it.rel, it.line)
        end,
    }, go)
end

--- The file's requests in the location list (gO, as in help and markdown files).
function M.outline()
    local buf = vim.api.nvim_get_current_buf()
    local es = entries(buf)
    if #es == 0 then
        vim.notify("No requests in this file.", vim.log.levels.WARN, { title = "Hurl" })
        return
    end
    local results = require("hurl.results")
    local file = vim.api.nvim_buf_get_name(buf)
    local items = {}
    for _, e in ipairs(es) do
        local r = file ~= "" and results.get(file, e.line) or nil
        local mark = r and (results.failed(r) and "✗ " or "✓ ") or ""
        table.insert(items, { bufnr = buf, lnum = e.line, col = 1, text = mark .. project.label(e) })
    end
    vim.fn.setloclist(0, {}, " ", { title = "Hurl requests", items = items })
    vim.cmd("lopen")
end

-- Folds: one per request (from its comments to the next request) and one per section.
local fold_cache = {}

--- 'foldexpr' for .hurl files.
function M.foldexpr(lnum)
    local buf = vim.api.nvim_get_current_buf()
    local tick = vim.api.nvim_buf_get_changedtick(buf)
    local c = fold_cache[buf]
    if not c or c.tick ~= tick then
        local lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
        local es = project.entries(lines)
        local levels = {}
        local first = es[1] and start_with_comments(es[1], lines) or math.huge
        for i = 1, #lines do
            levels[i] = i < first and "0" or "1"
        end
        for _, e in ipairs(es) do
            levels[start_with_comments(e, lines)] = ">1"
            for i = e.line + 1, e.end_line or e.line do
                local l = lines[i]
                if project.section_of(l) or project.is_status_line(l) then
                    levels[i] = ">2"
                elseif levels[i] == "1" and i > e.line then
                    levels[i] = "="
                end
            end
        end
        c = { tick = tick, levels = levels }
        fold_cache[buf] = c
    end
    return c.levels[lnum] or "="
end

--- 'indentexpr' for .hurl files: requests, `HTTP` lines, sections and headers at the
--- margin; JSON and XML bodies indent by their brackets.
function M.indentexpr(lnum)
    lnum = lnum or vim.v.lnum
    local line = vim.fn.getline(lnum)
    local t = vim.trim(line)
    if t:match("^HTTP") or t:match("^%u+%s+%S") or t:match("^%[%a+%]$") then
        return 0
    end
    local prev = vim.fn.prevnonblank(lnum - 1)
    if prev == 0 then
        return 0
    end
    local p = vim.trim(vim.fn.getline(prev))
    local sw = vim.fn.shiftwidth()
    local ind = vim.fn.indent(prev)
    local in_body = p:match("[{%[]$") or ind > 0 or p:match("^[}%]],?$")
    if not in_body then
        return 0
    end
    if p:match("[{%[]$") then
        ind = ind + sw
    end
    if t:match("^[}%]]") then
        ind = ind - sw
    end
    return math.max(ind, 0)
end

return M
