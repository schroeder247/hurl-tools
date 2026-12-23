--- Earlier runs, from .hurl/history/ (hurl-tools keeps the last runs of every file):
--- open one, compare two in a diff, open a run's trace.
local json = require("hurl.json")
local project = require("hurl.project")
local results = require("hurl.results")

local M = {}

local function notify(msg, level)
    vim.notify(msg, level or vim.log.levels.INFO, { title = "Hurl" })
end

--- A file's runs, newest first: { path, doc }.
function M.runs(file)
    file = results.norm(file)
    local root = project.root(file)
    local rel = file:sub(#results.norm(root) + 2)
    local dir = vim.fs.joinpath(root, ".hurl", "history", rel)
    local out = {}
    for name, kind in vim.fs.dir(dir) do
        if kind == "file" and name:match("%.json$") and not name:match("%.trace%.") then
            table.insert(out, vim.fs.joinpath(dir, name))
        end
    end
    table.sort(out, function(a, b)
        return a > b
    end)
    local runs = {}
    for _, p in ipairs(out) do
        local doc = results.read_json(p)
        if doc and type(doc.entries) == "table" then
            table.insert(runs, { path = p, doc = doc, root = root })
        end
    end
    return runs
end

--- A body kept in .hurl/history/bodies/, as text (JSON keeps the server's key order).
function M.body(root, ref)
    local f = io.open(vim.fs.joinpath(root, ".hurl", "history", "bodies", ref .. ".json"), "r")
    if not f then
        return nil
    end
    local text = f:read("*a")
    f:close()
    if text:sub(1, 1) == '"' then
        local ok, s = pcall(vim.json.decode, text)
        if ok then
            return s
        end
    end
    return text
end

--- A run's results, for the response window.
function M.results_of(run, file)
    local out = {}
    for _, e in ipairs(run.doc.entries) do
        local r = results.from_stored(e, "history", run.doc.timestamp, function(ref)
            return M.body(run.root, ref)
        end)
        r.file = results.norm(file)
        r.profile = run.doc.profile
        table.insert(out, r)
    end
    local runlog = require("hurl.runlog")
    local log = runlog.read(run.path, function(ref)
        return M.body(run.root, ref)
    end)
    if log then
        runlog.build(results.norm(file), run.root, log, out)
    end
    return out
end

local function outcome(doc)
    local n, failed = #doc.entries, 0
    for _, e in ipairs(doc.entries) do
        if e.success == false then
            failed = failed + 1
        end
    end
    local s = failed > 0 and string.format("✗ %d of %d failed", failed, n)
        or string.format("✓ %d request%s passed", n, n == 1 and "" or "s")
    if doc.profile and doc.profile ~= vim.NIL then
        s = s .. " · " .. doc.profile
    end
    if doc.origin and doc.origin ~= vim.NIL then
        s = s .. " · " .. doc.origin
    end
    return s
end

--- An RFC 3339 time (UTC) as local time, "Dec 21 14:52:03"; else the text as it is.
function M.local_time(ts)
    local y, mo, d, h, mi, sec = tostring(ts or ""):match("^(%d+)-(%d+)-(%d+)[T ](%d+):(%d+):(%d+)")
    if not y then
        return ts
    end
    local t = os.time({ year = y, month = mo, day = d, hour = h, min = mi, sec = sec, isdst = false })
    local now = os.time()
    local offset = os.difftime(now, os.time(os.date("!*t", now)))
    return os.date("%b %d %H:%M:%S", t + offset)
end

--- What a run sent: the request's name or method and path when it was one request.
local function what(doc)
    local entries = doc.entries or {}
    if #entries ~= 1 then
        return nil
    end
    local e = entries[1]
    if type(e.name) == "string" then
        return e.name
    end
    local method, url = tostring(e.request or ""):match("^(%S+)%s+(%S+)")
    if not method then
        return nil
    end
    return method .. " " .. (url:match("^%a[%w+.-]*://[^/]+(/.*)$") or url)
end

local function label(run)
    local at = run.doc.timestamp and M.local_time(run.doc.timestamp) or vim.fn.fnamemodify(run.path, ":t:r")
    local sent = what(run.doc)
    return at .. "  " .. (sent and (sent .. "  ") or "") .. outcome(run.doc)
end

M.label = label

--- Picks an earlier run of the current file and shows its result for the request under
--- the cursor (or its first failure).
function M.pick()
    local file = vim.api.nvim_buf_get_name(0)
    if vim.bo.filetype ~= "hurl" then
        notify("Open a .hurl file first.", vim.log.levels.WARN)
        return
    end
    local runs = M.runs(file)
    if #runs == 0 then
        notify("No runs recorded for this file yet (.hurl/history/).", vim.log.levels.WARN)
        return
    end
    local lines = vim.api.nvim_buf_get_lines(0, 0, -1, false)
    local at = project.entry_at(project.entries(lines), lines, vim.api.nvim_win_get_cursor(0)[1])
    require("hurl.pick").select(
        runs,
        { prompt = "Hurl: runs of " .. vim.fn.fnamemodify(file, ":t"), format_item = label },
        function(run)
            if not run then
                return
            end
            local rs = M.results_of(run, file)
            local pick
            for _, r in ipairs(rs) do
                if at and r.line == at.line then
                    pick = r
                end
            end
            if not pick then
                for _, r in ipairs(rs) do
                    if results.failed(r) then
                        pick = pick or r
                    end
                end
            end
            pick = pick or rs[1]
            if pick then
                require("hurl.response").show(pick)
            end
        end
    )
end

--- A result as text for a diff: status, headers and the formatted body.
function M.as_text(r)
    local resp = results.response(r)
    if not resp then
        return { "(no response)" }
    end
    local out = { "HTTP " .. tostring(resp.status) }
    local headers = {}
    for _, h in ipairs(resp.headers or {}) do
        local n = h.name:lower()
        -- Headers that change on every call only add noise to a comparison.
        if n ~= "date" and n ~= "age" and n ~= "x-request-id" and n ~= "set-cookie" then
            table.insert(headers, h.name .. ": " .. h.value)
        end
    end
    table.sort(headers)
    vim.list_extend(out, headers)
    table.insert(out, "")
    local text = require("hurl.response").body_of(resp)
    if text then
        local formatted = json.looks_like(text) and json.format(text)
        vim.list_extend(out, formatted or vim.split(text, "\r?\n"))
    else
        table.insert(out, "(binary body)")
    end
    return out
end

local function scratch(name, lines, ft)
    local buf = vim.api.nvim_create_buf(false, true)
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
    vim.bo[buf].bufhidden = "wipe"
    vim.bo[buf].modifiable = false
    vim.bo[buf].filetype = ft or "json"
    -- The status line and headers above the body aren't JSON: keep them out of its errors.
    vim.api.nvim_buf_call(buf, function()
        vim.cmd([[silent! syntax region hurlCompareHead start="\%1lHTTP" end="^$" keepend]])
    end)
    pcall(vim.api.nvim_buf_set_name, buf, name)
    return buf
end

--- Opens two results side by side in diff mode.
function M.diff(left, right, left_name, right_name)
    if vim.deep_equal(M.as_text(left), M.as_text(right)) then
        notify("No differences: same status, headers and body.")
        return false
    end
    M.diff_lines(M.as_text(left), M.as_text(right), left_name, right_name)
end

--- Opens two texts side by side in diff mode, in a new tab.
function M.diff_lines(left, right, left_name, right_name)
    vim.cmd("tabnew")
    local lbuf = scratch("hurl://compare/" .. left_name, left)
    vim.api.nvim_win_set_buf(0, lbuf)
    vim.cmd("diffthis")
    vim.cmd("vertical rightbelow new")
    local rbuf = scratch("hurl://compare/" .. right_name, right)
    local tmp = vim.api.nvim_get_current_buf()
    vim.api.nvim_win_set_buf(0, rbuf)
    if vim.api.nvim_buf_is_valid(tmp) and tmp ~= rbuf then
        pcall(vim.api.nvim_buf_delete, tmp, { force = true })
    end
    vim.cmd("diffthis")
end

--- Compares a result (default: the response window's) with the same request in an
--- earlier run you pick.
function M.compare(r)
    if not r then
        local file, e = require("hurl.run").request_at_cursor()
        if not e then
            return
        end
        r = results.get(file, e.line)
        if not r then
            notify("This request has no result yet: send it first.", vim.log.levels.WARN)
            return
        end
    end
    local choices = {}
    for _, run in ipairs(M.runs(r.file)) do
        for _, old in ipairs(M.results_of(run, r.file)) do
            if old.line == r.line then
                table.insert(choices, { run = run, result = old })
            end
        end
    end
    -- The newest run is usually the one on screen: skip it when it is.
    if #choices > 0 and r.source == "run" and choices[1].run.doc.timestamp then
        local only_one = #choices == 1
        if not only_one then
            table.remove(choices, 1)
        end
    end
    if #choices == 0 then
        notify("No earlier run of this request to compare with.", vim.log.levels.WARN)
        return
    end
    require("hurl.pick").select(choices, {
        prompt = "Hurl: compare with",
        format_item = function(c)
            local text = results.summary(vim.tbl_extend("force", c.result, { source = "run" }))
            local profile = c.run.doc.profile
            if type(profile) == "string" then
                text = text .. " · " .. profile
            end
            return M.local_time(c.run.doc.timestamp or "?") .. "  " .. text
        end,
    }, function(c)
        if c then
            local name = vim.fn.fnamemodify(r.file, ":t") .. ":" .. r.line
            M.diff(c.result, r, name .. "@" .. (c.run.doc.timestamp or "earlier"):gsub("[^%w]", ""), name .. "@latest")
        end
    end)
end

--- Opens the newest run's trace (every step, hook, variable and error, in order).
function M.trace()
    local file = vim.api.nvim_buf_get_name(0)
    local runs = M.runs(file)
    for _, run in ipairs(runs) do
        local trace = run.path:gsub("%.json$", ".trace.jsonl")
        if vim.fn.filereadable(trace) == 1 then
            vim.cmd("tabedit " .. vim.fn.fnameescape(trace))
            vim.bo.filetype = "json"
            vim.bo.readonly = true
            return
        end
    end
    notify("No trace recorded for this file yet.", vim.log.levels.WARN)
end

--- Removes this file's history (or every file's, with `all`).
function M.clear(all)
    local file = project.current_file()
    local root = project.current_root()
    local target = vim.fs.joinpath(root, ".hurl", "history")
    if not all and not file then
        notify("Open a .hurl file first (or :Hurl clear-history all).", vim.log.levels.WARN)
        return
    end
    if not all then
        local rel = results.norm(file):sub(#results.norm(root) + 2)
        target = vim.fs.joinpath(target, rel)
    end
    if vim.fn.isdirectory(target) == 0 then
        notify("No history to clear.")
        return
    end
    local name = vim.fn.fnamemodify(target, ":~:.")
    require("hurl.pick").select({ "Cancel", "Delete" }, { prompt = "Delete " .. name .. "?" }, function(choice)
        if choice == "Delete" then
            vim.fn.delete(target, "rf")
            notify("Cleared " .. name)
        end
    end)
end

return M
