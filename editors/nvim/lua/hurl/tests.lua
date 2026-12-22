--- `:Hurl tests`: every .hurl file of the project and its requests with their last
--- results, in a side window (VS Code's Test Explorer, the Neovim way). Folds per file,
--- runs from where the cursor is, and follows runs as they finish.
local M = {}

local project = require("hurl.project")
local results = require("hurl.results")
local anchor = require("hurl.anchor")

local ns = vim.api.nvim_create_namespace("hurl.tests")

M.s = { buf = nil, root = nil, rows = {}, failed_only = false }

local function notify(msg, level)
    vim.notify(msg, level or vim.log.levels.INFO, { title = "Hurl" })
end

--- The project's test files: .hurl files outside .hurl/ and node_modules, helpers left out.
function M.files(root)
    local files = vim.fs.find(function(name)
        return name:match("%.hurl$") ~= nil
    end, { path = root, type = "file", limit = math.huge })
    files = vim.tbl_filter(function(f)
        return not f:find("/%.hurl/") and not f:find("/node_modules/") and not project.is_library(f)
    end, files)
    table.sort(files)
    return files
end

--- A request's row label, kept short for the narrow panel: its `# @name` (with the
--- method), else the method and path, without the query string.
local function short_label(e)
    if e.name then
        return e.name .. " · " .. e.method
    end
    local label = project.label(e)
    local cut = label:find("?", 1, true)
    return cut and (label:sub(1, cut - 1) .. "?…") or label
end

local function result_of(file, e)
    return results.get(file, e.line)
end

--- The workspace a project belongs to: the outermost folder above it (itself included)
--- that has .hurl/, without crossing a repository root or the home folder.
function M.workspace(root)
    local top = root
    local home = vim.fs.normalize(vim.uv.os_homedir() or "")
    local d = root
    while true do
        if vim.uv.fs_stat(d .. "/.git") then
            break
        end
        local parent = vim.fs.dirname(d)
        if not parent or parent == d or parent == home then
            break
        end
        d = parent
        if project.has_project(d) then
            top = d
        end
    end
    return top
end

--- The view's lines: one per file (with its tally) and one per request below it. With
--- `workspace`, the files of every project under `root` are grouped under their project.
function M.build(root, failed_only, workspace)
    local lines, rows, marks = {}, {}, {}
    local totals = { passed = 0, failed = 0, skipped = 0, none = 0, unchecked = 0 }
    local function add_file(f, base, pad, sum)
        local file = results.norm(f)
        pcall(results.load_cache, file)
        local ok, text = pcall(vim.fn.readfile, f)
        local entries = ok and project.entries(text) or {}
        local anchors = ok and anchor.all(file, text) or {}
        local items, passed, failed, skipped, unchecked = {}, 0, 0, 0, 0
        for _, e in ipairs(entries) do
            local r = result_of(file, e)
            local status, hl
            if r then
                status, hl = results.summary(r)
                if r.skipped then
                    skipped = skipped + 1
                elseif results.failed(r) then
                    failed = failed + 1
                elseif hl == "HurlWarn" then
                    -- An error status that no HTTP line checks: not a pass.
                    unchecked = unchecked + 1
                else
                    passed = passed + 1
                end
            else
                status, hl = "○", "HurlMuted"
                totals.none = totals.none + 1
            end
            if not failed_only or (r and results.failed(r)) then
                table.insert(items, { e = e, status = status, hl = hl })
            end
        end
        totals.passed = totals.passed + passed
        totals.failed = totals.failed + failed
        totals.skipped = totals.skipped + skipped
        totals.unchecked = totals.unchecked + unchecked
        if sum then
            sum.passed = sum.passed + passed
            sum.failed = sum.failed + failed
            sum.unchecked = sum.unchecked + unchecked
            sum.total = sum.total + #entries
        end
        if not failed_only or failed > 0 then
            local mark = failed > 0 and "✗"
                or unchecked > 0 and "●"
                or (passed + skipped == #entries and passed > 0) and "✓"
                or "○"
            local hl = failed > 0 and "HurlFail"
                or mark == "●" and "HurlWarn"
                or mark == "✓" and "HurlPass"
                or "HurlMuted"
            local rel = file:sub(#results.norm(base) + 2)
            local tally = string.format("%d/%d", passed, #entries)
            if skipped > 0 then
                tally = tally .. " · " .. skipped .. " skipped"
            end
            if unchecked > 0 then
                tally = tally .. " · " .. unchecked .. " unchecked"
            end
            table.insert(lines, string.format("%s%s %s  %s", pad, mark, rel, tally))
            table.insert(rows, { file = file })
            table.insert(marks, { #lines, hl, #pad + #mark })
            for _, it in ipairs(items) do
                local mk = it.status:match("^(%S+)")
                local rest = it.status:sub(#mk + 2)
                table.insert(
                    lines,
                    string.format("%s  %s %s%s", pad, mk, short_label(it.e), rest ~= "" and ("  " .. rest) or "")
                )
                table.insert(rows, { file = file, line = it.e.line, anchor = anchors[it.e.line] })
                table.insert(marks, { #lines, it.hl, #pad + 2 + #mk })
            end
        end
    end
    local nprojects = 0
    if workspace then
        -- Files by the project they belong to (the nearest .hurl/ above them).
        local by, order = {}, {}
        for _, f in ipairs(M.files(root)) do
            local pr = results.norm(project.root(f))
            if not by[pr] then
                by[pr] = {}
                table.insert(order, pr)
            end
            table.insert(by[pr], f)
        end
        table.sort(order)
        nprojects = #order
        local parent = vim.fs.dirname(results.norm(root))
        for _, pr in ipairs(order) do
            local at = #lines + 1
            local sum = { passed = 0, failed = 0, unchecked = 0, total = 0 }
            table.insert(lines, "")
            table.insert(rows, { project = pr })
            local before = #lines
            for _, f in ipairs(by[pr]) do
                add_file(f, pr, "  ", sum)
            end
            if failed_only and #lines == before then
                table.remove(lines)
                table.remove(rows)
            else
                local mark = sum.failed > 0 and "✗"
                    or sum.unchecked > 0 and "●"
                    or sum.total > 0 and sum.passed == sum.total and "✓"
                    or "○"
                local hl = mark == "✗" and "HurlFail"
                    or mark == "●" and "HurlWarn"
                    or mark == "✓" and "HurlPass"
                    or "HurlMuted"
                local name = pr == results.norm(root) and (pr:sub(#parent + 2) .. " (workspace)") or pr:sub(#parent + 2)
                lines[at] = string.format("%s %s  %d/%d", mark, name, sum.passed, sum.total)
                table.insert(marks, { at, hl, #mark })
            end
        end
    else
        for _, f in ipairs(M.files(root)) do
            add_file(f, root, "")
        end
    end
    local head = string.format(
        "%s%d passed · %d failed · %d skipped%s · %d not run%s",
        workspace and string.format("Workspace · %d projects · ", nprojects) or "",
        totals.passed,
        totals.failed,
        totals.skipped,
        totals.unchecked > 0 and (" · " .. totals.unchecked .. " unchecked") or "",
        totals.none,
        failed_only and " · failures only (x shows all)" or ""
    )
    table.insert(lines, 1, head)
    table.insert(rows, 1, {})
    for _, m in ipairs(marks) do
        m[1] = m[1] + 1
    end
    return lines, rows, marks
end

function M.render()
    local buf = M.s.buf
    if not (buf and vim.api.nvim_buf_is_valid(buf)) then
        return
    end
    local ws = M.s.workspace and M.workspace(M.s.root) or nil
    local lines, rows, marks = M.build(ws or M.s.root, M.s.failed_only, ws ~= nil)
    M.s.rows = rows
    vim.bo[buf].modifiable = true
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
    vim.bo[buf].modifiable = false
    vim.api.nvim_buf_clear_namespace(buf, ns, 0, -1)
    vim.api.nvim_buf_set_extmark(buf, ns, 0, 0, { end_col = #lines[1], hl_group = "HurlMuted" })
    for _, m in ipairs(marks) do
        local row, hl, width = m[1] - 1, m[2], m[3]
        local text = lines[row + 1]
        local indent = text:match("^%s*")
        vim.api.nvim_buf_set_extmark(buf, ns, row, #indent, { end_col = math.min(#text, width), hl_group = hl })
    end
end

local function row()
    return M.s.rows[vim.api.nvim_win_get_cursor(0)[1]] or {}
end

--- Opens the file of the row under the cursor (at its request) in the previous window.
function M.open_row(how)
    local r = row()
    if r.project then
        -- A project in the workspace tree: show only its files.
        M.s.root, M.s.workspace = r.project, false
        return M.render()
    end
    if not r.file then
        return
    end
    project.open_file(r.file, r.line, how)
end

--- Runs the request, the file or (on the first line) the project under the cursor.
function M.run_row()
    local r = row()
    local run = require("hurl.run")
    if r.line then
        -- The file may have changed since this list was drawn.
        local line = anchor.line(r.anchor)
        if not line then
            notify("That request changed: the list is up to date now, pick it again.", vim.log.levels.WARN)
            return M.render()
        end
        run.execute({ file = r.file, at_line = line, label = "request at line " .. line })
    elseif r.file then
        run.run_file(r.file)
    elseif r.project then
        run.run_project(r.project)
    else
        run.run_project(M.s.root)
    end
end

local function map(buf, lhs, fn, desc)
    vim.keymap.set("n", lhs, fn, { buffer = buf, silent = true, nowait = true, desc = "Hurl tests: " .. desc })
end

M.help = {
    { "<CR>", "open the file at the request (on a project: show only it)" },
    { "<C-x> <C-v> <C-t>", "open it in a split, a vertical split, a tab" },
    { "r", "run the request, the file, or (top line) the project" },
    { "a", "run the whole project" },
    { "w", "the whole workspace, by project / this project" },
    { "x", "only failures / everything" },
    { "zc / zo", "fold a file's requests" },
    { "]f / [f", "next / previous failure" },
    { "P", "every problem in the quickfix list" },
    { "R", "refresh" },
    { "q", "close" },
}

local function jump_failure(dir)
    local n = vim.api.nvim_buf_line_count(0)
    local at = vim.api.nvim_win_get_cursor(0)[1]
    for i = 1, n do
        local l = ((at - 1 + dir * i) % n) + 1
        local text = vim.api.nvim_buf_get_lines(0, l - 1, l, false)[1] or ""
        -- Not a [✗●] class: Lua matches bytes, and ✓ shares some with them.
        if text:match("^%s+✗") or text:match("^%s+●") then
            vim.api.nvim_win_set_cursor(0, { l, 0 })
            return
        end
    end
    notify("No failures.")
end

--- Every problem of the project's last results, open or not: failed asserts and errors,
--- and error statuses that no HTTP line checks (as warnings).
function M.problem_items(root)
    local items = {}
    for _, f in ipairs(M.files(root)) do
        local file = results.norm(f)
        pcall(results.load_cache, file)
        local ok, text = pcall(vim.fn.readfile, f)
        for _, e in ipairs(ok and project.entries(text) or {}) do
            local r = result_of(file, e)
            if r and not r.skipped then
                local seen = {}
                for _, a in ipairs(r.asserts) do
                    local key = (a.line or e.line) .. (a.message or "")
                    if not a.success and not seen[key] then
                        seen[key] = true
                        table.insert(items, {
                            filename = f,
                            lnum = a.line or e.line,
                            type = "E",
                            text = (a.test and ("test " .. a.test .. ": ") or "")
                                .. results.short_message(a.message or "failed"),
                        })
                    end
                end
                local summary, hl = results.summary(r)
                if hl == "HurlWarn" then
                    table.insert(items, { filename = f, lnum = e.line, type = "W", text = summary:gsub("^● ", "") })
                end
            end
        end
        for _, err in ipairs(results.errors[file] or {}) do
            if err.line then
                table.insert(items, { filename = f, lnum = err.line, col = err.col, type = "E", text = err.message })
            end
        end
    end
    return items
end

--- The quickfix list of every problem in the project (`:Hurl problems`).
function M.problems(root)
    root = root or project.current_root()
    local items = M.problem_items(root)
    vim.fn.setqflist({}, " ", { title = "Hurl problems", items = items })
    if #items == 0 then
        notify("No problems in the last results.")
        return
    end
    vim.cmd("botright copen")
end

--- Opens (or focuses) the view for the current project.
function M.open(root)
    root = root or project.current_root()
    M.s.root = root
    local buf = project.live(M.s.buf)
    if not buf then
        buf = vim.api.nvim_create_buf(false, true)
        M.s.buf = buf
        vim.api.nvim_buf_set_name(buf, "hurl://tests")
        vim.bo[buf].bufhidden = "hide"
        vim.bo[buf].filetype = "hurl-tests"
        vim.b[buf].hurl_panel = "tests"
        require("hurl.icons").register()
        vim.bo[buf].shiftwidth = 2
        map(buf, "<CR>", function()
            M.open_row()
        end, "open")
        for key, how in pairs({ ["<C-x>"] = "split", ["<C-v>"] = "vsplit", ["<C-t>"] = "tab" }) do
            map(buf, key, function()
                M.open_row(how)
            end, "open in a " .. how)
        end
        map(buf, "r", M.run_row, "run")
        map(buf, "a", function()
            require("hurl.run").run_project(M.s.root)
        end, "run the project")
        map(buf, "x", function()
            M.s.failed_only = not M.s.failed_only
            M.render()
        end, "only failures")
        map(buf, "w", function()
            M.s.workspace = not M.s.workspace
            M.render()
        end, "workspace")
        map(buf, "R", M.render, "refresh")
        map(buf, "P", function()
            M.problems(M.s.root)
        end, "problems")
        map(buf, "]f", function()
            jump_failure(1)
        end, "next failure")
        map(buf, "[f", function()
            jump_failure(-1)
        end, "previous failure")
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
        vim.api.nvim_create_autocmd("User", {
            pattern = "HurlRunPost",
            group = vim.api.nvim_create_augroup("hurl.tests", { clear = true }),
            callback = function()
                if M.s.buf and vim.api.nvim_buf_is_valid(M.s.buf) and #vim.fn.win_findbuf(M.s.buf) > 0 then
                    vim.schedule(M.render)
                end
            end,
        })
    end
    local win = vim.fn.win_findbuf(buf)[1]
    if win then
        vim.api.nvim_set_current_win(win)
        -- Other panels may have squeezed it since.
        if vim.api.nvim_win_get_width(win) < 30 then
            vim.api.nvim_win_set_width(win, math.min(50, math.floor(vim.o.columns / 2)))
        end
    else
        vim.cmd("topleft vertical 50split")
        vim.api.nvim_win_set_buf(0, buf)
        win = vim.api.nvim_get_current_win()
        vim.wo[win][0].number = false
        vim.wo[win][0].relativenumber = false
        vim.wo[win][0].signcolumn = "no"
        vim.wo[win][0].wrap = false
        vim.wo[win][0].cursorline = true
        vim.wo[win][0].foldmethod = "indent"
        vim.wo[win][0].foldlevel = 99
        vim.wo[win][0].winbar = "%#HurlSection# Hurl tests%* %#HurlMuted#g? help%*"
    end
    M.render()
end

return M
