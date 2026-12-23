--- The run log: every step a run took (requests, those hooks ran with hurl.run(), tries
--- sent again), and where each part of it came from: written in the file, or put in by a
--- script, `auth`, a cookie or Hurl itself. hurl-tools gives it as `log` of each file of
--- `run --json`, and keeps it next to a recorded run as `<stamp>.log.jsonl`.
local json = require("hurl.json")
local project = require("hurl.project")

local M = {}

---@class hurl.LogNode
---@field step table the step as hurl-tools writes it
---@field result hurl.Result|nil
---@field depth integer 0 for the file's own requests, 1 for those its hooks ran...

---@class hurl.RunLog
---@field file string
---@field root string
---@field nodes hurl.LogNode[]
---@field dropped integer steps that were not kept

local function str(v)
    if v == nil or v == vim.NIL then
        return nil
    end
    return type(v) == "string" and v or vim.json.encode(v)
end

local function absolute(root, file)
    if file:match("^/") or file:match("^%a:[/\\]") then
        return file
    end
    return vim.fs.joinpath(root, file)
end

--- Notes which step of which log a result is. It goes in the result's metatable: a log holds
--- its results, and results go out with the HurlRunPost event, which can't take a table that
--- contains itself.
local function attach(r, run, step)
    setmetatable(r, { hurl_log = run, hurl_step = step })
end

--- The log a result came with and its step's id, or nil.
function M.attached(r)
    local mt = getmetatable(r)
    return mt and mt.hurl_log, mt and mt.hurl_step
end

--- Puts a file's log together with its results; `of(result)` finds it from there.
---@param log table { steps, dropped }
---@param entries hurl.Result[] the file's results, in the report's order
function M.build(file, root, log, entries)
    local results = require("hurl.results")
    local run = { file = file, root = root, nodes = {}, dropped = tonumber(log.dropped) or 0 }
    local depth = {}
    for _, step in ipairs(log.steps or {}) do
        local d = step.parent and (depth[step.parent] or 0) + 1 or 0
        depth[step.id] = d
        local r = step.result and entries[step.result + 1]
        if step.entry then
            r = results.from_run({ entries = { step.entry } })[1]
            r.file = results.norm(absolute(root, step.file))
            r.line = r.line or step.line
            r.name = step.name
        end
        table.insert(run.nodes, { step = step, result = r or nil, depth = d })
        if r then
            attach(r, run, step.id)
        end
    end
    return run
end

--- The log next to a recorded run, or nil. `body_of(ref)` reads a body kept on its own.
function M.read(path, body_of)
    local f = io.open((path:gsub("%.json$", ".log.jsonl")), "r")
    if not f then
        return nil
    end
    local log = { steps = {} }
    for line in f:lines() do
        -- A torn line is left out: the others still say what happened.
        local ok, doc = pcall(vim.json.decode, line, { luanil = { object = true } })
        if ok and type(doc) == "table" then
            if doc.dropped then
                log.dropped = doc.dropped
            elseif doc.sent then
                for _, call in ipairs(doc.entry and doc.entry.calls or {}) do
                    local ref = call.response and call.response.body_ref
                    if ref then
                        call.response.bodyText = body_of(ref)
                    end
                end
                table.insert(log.steps, doc)
            end
        end
    end
    f:close()
    return #log.steps > 0 and log or nil
end

--- A result's log, and the id of its step there. One read from the cache (a run in a terminal, or an earlier session)
--- finds it in the recorded run it is of: the same request, status and time.
function M.of(r)
    local log, id = M.attached(r)
    if log or r.source ~= "cache" then
        return log, id
    end
    local history = require("hurl.history")
    local results = require("hurl.results")
    local status = (results.response(r) or {}).status
    for i, run in ipairs(history.runs(r.file)) do
        if i > 5 then
            break
        end
        for _, old in ipairs(history.results_of(run, r.file)) do
            local its_log, its_step = M.attached(old)
            if
                its_log
                and old.index == r.index
                and old.time == r.time
                and (results.response(old) or {}).status == status
            then
                attach(r, its_log, its_step)
                return its_log, its_step
            end
        end
    end
end

local function step_name(s)
    return (s or "a response"):gsub("^.*[/\\]", "")
end

--- Where a value came from, in words: `sign.js:4`, `.hurl/.env`, `set by _login.hurl#login`.
function M.by_text(by)
    local function at(name)
        return name .. (by.line and (":" .. by.line) or "")
    end
    local kinds = {
        file = by.line and ("line " .. by.line) or "written",
        script = at(by.script or "a script"),
        call = "vars of hurl.run, " .. at(by.script or "a script"),
        auth = "auth in settings.json",
        settings = "settings.json",
        response = "set by " .. step_name(by.from),
        jar = "cookie jar",
        variable = by.from == "function" and "Hurl function" or by.from or "variable",
        hand = "set by hand",
        hurl = "added by Hurl",
    }
    local text = kinds[by.kind] or by.kind or "?"
    return by.earlier and (text .. ", in an earlier run") or text
end

--- The file and line that `by` names, or nil when there is nothing to open.
function M.target(log, step, by)
    if by.path then
        return by.path, by.line
    elseif by.script then
        local first
        for _, level in ipairs(project.levels(log.root)) do
            local f = vim.fs.joinpath(level, ".hurl", "scripts", by.script)
            first = first or f
            if vim.fn.filereadable(f) == 1 then
                return f, by.line
            end
        end
        return first, by.line
    elseif by.kind == "auth" or by.kind == "settings" then
        return vim.fs.joinpath(log.root, ".hurl", "settings.json")
    elseif by.kind == "variable" and by.from and by.from:match("^%.hurl/") then
        return vim.fs.joinpath(log.root, by.from)
    elseif by.kind == "response" and by.from then
        local file, request = by.from:match("^(.*)#(.-)$")
        file = absolute(log.root, file or by.from)
        if vim.fn.filereadable(file) == 1 then
            for i, e in ipairs(project.entries(vim.fn.readfile(file))) do
                if e.name == request or tostring(i) == request then
                    return file, e.line
                end
            end
        end
        return file
    elseif by.kind == "file" then
        return absolute(log.root, step.file), by.line
    end
end

local OPS = { added = "+", changed = "~", removed = "-", written = " " }
local PARTS = { method = "Method", url = "URL", query = "Query", header = "Header", cookie = "Cookie", body = "Body" }

local function hurls(p)
    return p.op == "added" and p.by.kind == "hurl"
end

--- The rows of a step, by heading: `{ title, rows }`. A row has `op` (+ ~ - or a space),
--- `text`, `value` (to copy) and `by`.
function M.rows(node)
    local step, r = node.step, node.result
    local out = {}
    local function row(rows, op, what, name, value, before, by)
        value, before = str(value), str(before)
        local shown = op == "-" and before or (op == "~" and before and (before .. " → " .. (value or "")) or value)
        local label = name and name ~= "" and (what ~= "" and (what .. " " .. name) or name) or what
        table.insert(rows, {
            op = op,
            text = label .. (shown and (": " .. shown) or ""),
            value = value or before,
            by = by,
        })
    end

    local sent, quiet, body = {}, {}, nil
    for _, p in ipairs(step.sent or {}) do
        if p.part == "body" then
            body = p
        elseif hurls(p) then
            table.insert(quiet, p.name)
        elseif p.op ~= "written" or p.part == "header" or p.part == "cookie" then
            row(sent, OPS[p.op], p.part == "header" and "" or PARTS[p.part], p.name, p.value, p.before, p.by)
        end
    end
    if body then
        local op = OPS[body.op]
        local size = not body.value and (body.size .. " bytes, not text")
            or (body.size and (body.size .. " bytes, the first " .. #body.value .. " kept"))
            or nil
        table.insert(
            sent,
            { op = op, text = "Body" .. (size and (": " .. size) or ""), value = body.value, by = body.by }
        )
        for _, l in ipairs(body.value and M.body_lines(body) or {}) do
            table.insert(sent, { op = l:sub(1, 1), text = "  " .. l:sub(2), body = true, by = body.by })
        end
    end
    if #sent > 0 or #quiet > 0 then
        if #quiet > 0 then
            table.insert(sent, { op = " ", text = "Hurl added " .. table.concat(quiet, ", "), muted = true })
        end
        table.insert(out, { title = "Request", rows = sent })
    end

    local used = {}
    for _, v in ipairs(step.variables or {}) do
        row(used, " ", "", "{{" .. v.name .. "}}", v.value, nil, v.by)
    end
    if #used > 0 then
        table.insert(out, { title = "Variables it used", rows = used })
    end

    local set = {}
    local here = { kind = "response", from = step.file .. "#" .. (step.name or step.index) }
    for _, call in ipairs(r and r.calls or {}) do
        for _, c in ipairs(call.response and call.response.cookies or {}) do
            row(set, "+", "Set cookie", c.name, c.value, nil, here)
        end
    end
    for _, c in ipairs(r and r.captures or {}) do
        row(set, "+", "Captured", c.name, c.value, nil, here)
    end
    for _, e in ipairs(step.effects or {}) do
        local op = e.op ~= "set" and "-" or (e.before ~= nil and "~" or "+")
        local what = e.what == "saved" and "Saved variable" or ((e.op == "set" and "Set " or "Deleted ") .. e.what)
        row(set, op, what, e.op == "clear" and "every one" or e.name, e.value, e.before, e.by)
    end
    if #set > 0 then
        table.insert(out, { title = "What it set", rows = set })
    end

    -- What scripts wrote with console.log().
    local logs = {}
    for _, hook in ipairs(r and r.hooks or {}) do
        for _, l in ipairs(hook.logs or {}) do
            local level = l.level ~= "info" and l.level ~= "log" and (l.level .. ": ") or ""
            table.insert(logs, {
                op = " ",
                text = level .. tostring(l.message),
                value = tostring(l.message),
                by = { kind = "script", script = hook.script },
            })
        end
    end
    if #logs > 0 then
        table.insert(out, { title = "Script output", rows = logs })
    end

    local failed = {}
    for _, a in ipairs(r and r.asserts or {}) do
        if not a.success then
            local message = require("hurl.results").short_message(a.message)
            local at = require("hurl.scripts").where(r, a)
            table.insert(failed, {
                op = "!",
                text = at and at.text or message,
                value = a.message,
                by = at and { kind = "script", script = vim.fs.basename(at.file), line = at.line, path = at.file }
                    or { kind = "file", line = a.line },
            })
        end
    end
    if #failed > 0 then
        table.insert(out, { title = "Failed", rows = failed })
    end
    return out
end

local function pretty(text)
    local formatted = json.looks_like(text) and json.format(text)
    return formatted or vim.split(text, "\r?\n")
end

--- A body as lines that start with +, - or a space: its diff when something changed it.
function M.body_lines(p)
    local after = pretty(p.value)
    local plain = p.op == "added" and "+" or " "
    if p.before then
        local before = pretty(p.before)
        local diff = (vim.text and vim.text.diff) or vim.diff
        local ok, hunks = pcall(diff, table.concat(before, "\n") .. "\n", table.concat(after, "\n") .. "\n", {
            ctxlen = math.max(#before, #after) + 1,
        })
        if ok and type(hunks) == "string" and hunks ~= "" then
            local out = {}
            for _, l in ipairs(vim.split(vim.trim(hunks), "\n")) do
                if not l:match("^@@ ") and not l:match("^\\ ") then
                    table.insert(out, l == "" and " " or l)
                end
            end
            return out
        end
    end
    return vim.tbl_map(function(l)
        return plain .. l
    end, after)
end

--- A step's own line, as `{ text, group }` pieces.
function M.head(node, current)
    local step, r = node.step, node.result
    local part = {}
    for _, p in ipairs(step.sent or {}) do
        part[p.part] = part[p.part] or p.value
    end
    local out = {}
    local function put(text, hl)
        table.insert(out, { text, hl })
    end
    put(string.rep("  ", node.depth) .. (node.depth == 0 and tostring(step.index) or "↳") .. " ", "HurlMuted")
    if part.method then
        put(part.method .. " ", "HurlSection")
    end
    if step.name then
        put(step.name .. " ", current and "HurlSection" or nil)
    end
    local url = (part.url or ""):gsub("^%a[%w+.-]*://[^/]*", "")
    if url == "" and not step.name then
        url = step_name(step.file) .. ":" .. step.line
    end
    put(url, nil)
    local resp = r and r.calls[#r.calls] and r.calls[#r.calls].response
    local results = require("hurl.results")
    if resp then
        put("  " .. tostring(resp.status), results.failed(r) and "HurlFail" or "HurlPass")
    elseif step.endedBy then
        -- The note after it says what skipped or stopped it.
        put("", nil)
    elseif r and r.skipped then
        put("  skipped", "HurlSkipped")
    else
        put("  no response", "HurlFail")
    end
    local n = { added = 0, changed = 0, removed = 0 }
    for _, p in ipairs(step.sent or {}) do
        if n[p.op] and not hurls(p) then
            n[p.op] = n[p.op] + 1
        end
    end
    for _, c in ipairs({ { "added", "+", "Added" }, { "changed", "~", "Changed" }, { "removed", "-", "Removed" } }) do
        if n[c[1]] > 0 then
            put(" " .. c[2] .. n[c[1]], "HurlDiff" .. c[3])
        end
    end
    local notes = {}
    if step.calledBy then
        table.insert(notes, "run by " .. (step.phase and ("@" .. step.phase .. " ") or "") .. M.by_text(step.calledBy))
    end
    if step.attempt and step.attempt > 1 then
        table.insert(notes, "try " .. step.attempt)
    end
    if step.retriedBy then
        table.insert(notes, "sent again by " .. M.by_text(step.retriedBy))
    end
    if step.endedBy then
        table.insert(notes, (#(step.sent or {}) > 0 and "run stopped by " or "skipped by ") .. M.by_text(step.endedBy))
    end
    if #notes > 0 then
        put("  " .. table.concat(notes, ", "), "HurlMuted")
    end
    return out
end

--- The request as its file has it and as it was sent, for a diff.
function M.sides(step)
    local function side(sent)
        local function of(p)
            if sent or p.op == "written" then
                return p.value or (p.size and ("(" .. p.size .. " bytes, not text)")) or ""
            end
            return p.before or ""
        end
        local by_part, changed_query = {}, false
        for _, p in ipairs(step.sent or {}) do
            changed_query = changed_query or (p.part == "query" and p.op ~= "written")
            if not hurls(p) and p.op ~= (sent and "removed" or "added") then
                by_part[p.part] = by_part[p.part] or {}
                table.insert(by_part[p.part], p)
            end
        end
        local function one(part)
            return by_part[part] and of(by_part[part][1]) or ""
        end
        local url = one("url")
        if changed_query then
            url = url:gsub("%?[^#]*", "")
        end
        local lines = { one("method") .. " " .. url }
        local function list(title, part)
            if not by_part[part] then
                return
            end
            if title then
                table.insert(lines, title)
            end
            for _, p in ipairs(by_part[part]) do
                table.insert(lines, ((p.name or "") .. ": " .. of(p):gsub("\r?\n", "⏎")))
            end
        end
        list(nil, "header")
        if changed_query then
            list("[Query]", "query")
        end
        list("[Cookies]", "cookie")
        if by_part.body then
            table.insert(lines, "")
            vim.list_extend(lines, pretty(one("body")))
        end
        return lines
    end
    return side(false), side(true)
end

return M
