--- The response window: one result at a time, in views you switch with <Tab>
--- (Body, Headers, Request, Asserts, Captures, Timings, Log), with actions on the JSON value
--- under the cursor.
local config = require("hurl.config")
local json = require("hurl.json")
local project = require("hurl.project")
local results = require("hurl.results")

local M = {}

local ns = vim.api.nvim_create_namespace("hurl.response")

M.views = { "body", "headers", "request", "asserts", "captures", "timings", "log" }
local short_titles = {
    body = "Body",
    headers = "Hdrs",
    request = "Req",
    asserts = "Asrt",
    captures = "Capt",
    timings = "Time",
    log = "Log",
}
local titles = {
    body = "Body",
    headers = "Headers",
    request = "Request",
    asserts = "Asserts",
    captures = "Captures",
    timings = "Timings",
    log = "Log",
}

---@type { buf: integer|nil, win: integer|nil, result: hurl.Result|nil, view: string, meta: table, body: string|nil }
M.s = { view = "body", meta = {} }

local function notify(msg, level)
    vim.notify(msg, level or vim.log.levels.INFO, { title = "Hurl" })
end

--- The response window is open: it exists and still shows a response (not a file you
--- opened in it, which a send would otherwise replace).
function M.is_open()
    if M.s.win == nil or not vim.api.nvim_win_is_valid(M.s.win) then
        return false
    end
    local name = vim.api.nvim_buf_get_name(vim.api.nvim_win_get_buf(M.s.win))
    if not name:match("^hurl://") then
        M.s.win = nil
        return false
    end
    return true
end

local function header(headers, name)
    name = name:lower()
    for _, h in ipairs(headers or {}) do
        if h.name:lower() == name then
            return h.value
        end
    end
end

--- The body text of a response, and how to show it (a filetype).
function M.body_of(resp)
    if not resp then
        return nil, nil
    end
    local ct = (resp.content_type or header(resp.headers, "content-type") or ""):lower()
    if resp.bodyText then
        local ft = "text"
        if ct:find("json") then
            ft = "json"
        elseif ct:find("html") then
            ft = "html"
        elseif ct:find("xml") then
            ft = "xml"
        elseif ct:find("javascript") then
            ft = "javascript"
        elseif ct:find("css") then
            ft = "css"
        elseif ct:find("yaml") then
            ft = "yaml"
        elseif json.looks_like(resp.bodyText) then
            ft = "json"
        end
        return resp.bodyText, ft
    end
    if resp.bodyBase64 then
        -- Text in another encoding (`text/html; charset=iso-8859-1`).
        local charset = ct:match("charset=[\"']?([%w_%-]+)")
        if charset and (ct:match("^text/") or ct:match("json") or ct:match("xml")) then
            local good, text = pcall(function()
                return vim.iconv(vim.base64.decode(resp.bodyBase64), charset, "utf-8")
            end)
            if good and type(text) == "string" and text ~= "" then
                local shown, ft = M.body_of({ bodyText = text, content_type = ct })
                return shown, ft
            end
        end
        return nil, "binary"
    end
    return "", "text"
end

local function base64_len(b64)
    local pad = select(2, b64:gsub("=", ""))
    return math.floor(#b64 * 3 / 4) - pad
end

-- ---------------------------------------------------------------------------
-- Views
-- ---------------------------------------------------------------------------

local function add(lines, hls, text, hl, from, to)
    text = text:gsub("\r?\n", "⏎")
    table.insert(lines, text)
    if hl then
        table.insert(hls, { #lines - 1, from or 0, to or -1, hl })
    end
end

local function render_headers(lines, hls, headers)
    for _, h in ipairs(headers or {}) do
        local text = h.name .. ": " .. h.value
        add(lines, hls, text, "@property", 0, #h.name)
    end
    if #(headers or {}) == 0 then
        add(lines, hls, "(none)", "HurlMuted")
    end
end

--- Why a request has no response: the reason it was skipped, or what failed (a hook, or
--- Hurl's own error on one of its lines, such as an undefined variable).
local function no_response(r, lines, hls)
    if r.skipped then
        return add(lines, hls, "Skipped: " .. r.skipped, "HurlWarn")
    end
    add(lines, hls, "There is no response.", "HurlWarn")
    local seen = {}
    local function reason(message)
        if not seen[message] then
            seen[message] = true
            add(lines, hls, "")
            add(lines, hls, message, "HurlFail")
        end
    end
    -- A failed hook comes first: what it didn't set is what Hurl's error is about.
    for _, a in ipairs(r.asserts) do
        if not a.success and a.script then
            reason(results.short_message(a.message))
        end
    end
    local last = r.line
    local src = project.buffer(r.file)
    local text = src and vim.api.nvim_buf_get_lines(src, 0, -1, false)
        or (vim.fn.filereadable(r.file) == 1 and vim.fn.readfile(r.file) or {})
    for _, e in ipairs(project.entries(text)) do
        if e.line == r.line then
            last = e.end_line
        end
    end
    for _, e in ipairs(results.errors[r.file] or {}) do
        if not e.line or (e.line >= r.line and e.line <= last) then
            reason(e.message)
            -- An earlier request of the file captures it: say which, and the way there.
            local name = e.message:match("you must set the variable ([%w_%-]+)")
            for _, from in ipairs(name and project.entries(text) or {}) do
                if from.line < r.line and vim.tbl_contains(from.captures, name) then
                    local key = config.options.mappings and config.options.mappings.run_to
                    key = type(key) == "table" and key[1] or key
                    local leader = vim.g.maplocalleader or "\\"
                    key = key and key:gsub("<[Ll]ocal[Ll]eader>", vim.pesc(leader == " " and "<Space>" or leader))
                    add(
                        lines,
                        hls,
                        string.format(
                            "%s on line %d captures it. %s runs the file up to here.",
                            project.label(from),
                            from.line,
                            key and (key .. " on this request") or ":Hurl run-to"
                        ),
                        "HurlMuted"
                    )
                    break
                end
            end
        end
    end
end

local view_builders = {}

function view_builders.body(r, lines, hls, meta)
    local resp = results.response(r)
    if not resp then
        no_response(r, lines, hls)
        return "text"
    end
    local text, ft = M.body_of(resp)
    if ft == "binary" then
        local size = base64_len(resp.bodyBase64)
        add(
            lines,
            hls,
            string.format(
                "Binary body, %d bytes (%s).",
                size,
                header(resp.headers, "content-type") or "no content type"
            ),
            "HurlMuted"
        )
        add(lines, hls, "S saves it to a file.", "HurlMuted")
        return "text"
    end
    if resp.bodyTruncated then
        table.insert(meta.notes, string.format("cut to %d of %d bytes", #text, resp.bodyTruncated))
    end
    if text == "" then
        add(lines, hls, "(empty body)", "HurlMuted")
        return "text"
    end
    if M.s.filter and not (ft == "json" or json.looks_like(text)) then
        add(lines, hls, "The filter works on JSON bodies (F clears it).", "HurlWarn")
    elseif M.s.filter then
        local filtered, err = M.apply_filter(text, M.s.filter)
        if not filtered then
            add(lines, hls, "Filter error: " .. err, "HurlFail")
            return "text"
        end
        text = filtered
        if not json.looks_like(text) then
            for _, l in ipairs(vim.split(text, "\r?\n")) do
                table.insert(lines, l)
            end
            return "text"
        end
        ft = "json"
    end
    if ft == "json" and #text <= config.options.response.format_limit then
        local out, m = json.format(text)
        if out then
            for i, l in ipairs(out) do
                table.insert(lines, l)
                -- Paths are the whole body's: a filtered body has none (yp, A, C).
                if not M.s.filter then
                    meta.json[#lines] = m[i]
                end
            end
            return "json"
        end
    end
    for _, l in ipairs(vim.split(text, "\r?\n")) do
        table.insert(lines, l)
    end
    return ft
end

--- Filters a JSON body: a JSONPath (`$.data[*].id`, as in Hurl's jsonpath query), or a jq
--- program (`.data | length`) when jq is installed. Returns the text to show, or nil and
--- an error.
---@return string|nil, string|nil
function M.apply_filter(text, filter)
    local is_jq = not filter:match("^%$")
        and (filter:match("^%.") or filter:match("|"))
        and vim.fn.executable("jq") == 1
    if is_jq then
        local res = vim.system({ "jq", filter }, { stdin = text, text = true }):wait(5000)
        if res.code ~= 0 then
            return nil, vim.trim(res.stderr or "jq failed")
        end
        return vim.trim(res.stdout or "")
    end
    local ok, doc = pcall(vim.json.decode, text)
    if not ok then
        return nil, "the body isn't valid JSON"
    end
    local jp = require("hurl.jsonpath")
    local matches, err = jp.query(doc, filter)
    if err then
        return nil, err
    end
    if #matches == 0 then
        return nil, "nothing matches " .. filter
    end
    local value = matches
    if jp.is_definite(filter) then
        value = matches[1]
    end
    if type(value) == "string" then
        return value
    end
    local eok, out = pcall(vim.json.encode, value)
    if not eok then
        return nil, tostring(out)
    end
    return out
end

--- Asks for a body filter (JSONPath, or jq when installed) and shows the body through it.
function M.filter()
    require("hurl.pick").input({
        prompt = vim.fn.executable("jq") == 1 and "Filter (JSONPath or jq): " or "Filter (JSONPath): ",
        default = M.s.filter or "$.",
    }, function(f)
        if f == nil then
            return
        end
        f = vim.trim(f)
        -- Typed or pasted after the prompt's own "$.": a whole JSONPath, or a jq program.
        if f:match("^%$%.%$") or (f:match("^%$%.%.") and f:find(" | ", 1, true)) then
            f = f:sub(3)
        end
        M.s.filter = (f ~= "" and f ~= "$" and f ~= "$.") and f or nil
        M.s.view = "body"
        M.draw()
    end)
end

function M.clear_filter()
    M.s.filter = nil
    M.draw()
end

function view_builders.headers(r, lines, hls)
    local resp = results.response(r)
    if not resp then
        no_response(r, lines, hls)
        return
    end
    add(
        lines,
        hls,
        string.format("%s %s", resp.http_version ~= "" and resp.http_version or "HTTP", tostring(resp.status)),
        "HurlSection"
    )
    render_headers(lines, hls, resp.headers)
    local cookies = resp.cookies or {}
    if #cookies > 0 then
        add(lines, hls, "")
        add(lines, hls, "Cookies set", "HurlSection")
        for _, c in ipairs(cookies) do
            add(lines, hls, string.format("%s = %s", c.name or "?", c.value or ""), "@property", 0, #(c.name or "?"))
        end
    end
    local cert = resp.certificate
    if cert then
        add(lines, hls, "")
        add(lines, hls, "TLS certificate", "HurlSection")
        for _, k in ipairs({ "subject", "issuer", "start_date", "expire_date", "serial_number", "subject_alt_name" }) do
            if cert[k] then
                local v = type(cert[k]) == "table" and table.concat(vim.tbl_map(tostring, cert[k]), ", ")
                    or tostring(cert[k])
                add(lines, hls, k .. ": " .. v, "@property", 0, #k)
            end
        end
    end
end

function view_builders.request(r, lines, hls)
    if #r.calls == 0 then
        no_response(r, lines, hls)
    end
    for i, call in ipairs(r.calls) do
        if #r.calls > 1 then
            add(
                lines,
                hls,
                string.format("Call %d of %d%s", i, #r.calls, i < #r.calls and " (redirected)" or ""),
                "HurlSection"
            )
        end
        local q = call.request
        add(lines, hls, q.method .. " " .. q.url, "HurlSection")
        render_headers(lines, hls, q.headers)
        if q.query_string and #q.query_string > 0 then
            add(lines, hls, "")
            add(lines, hls, "Query", "HurlSection")
            render_headers(lines, hls, q.query_string)
        end
        if call.response then
            add(lines, hls, "")
            add(
                lines,
                hls,
                "→ "
                    .. tostring(call.response.status)
                    .. (
                        header(call.response.headers, "location")
                            and (" Location: " .. header(call.response.headers, "location"))
                        or ""
                    ),
                "HurlMuted"
            )
        end
        add(lines, hls, "")
    end
    if r.curl and r.curl ~= "" then
        add(lines, hls, "cURL", "HurlSection")
        add(lines, hls, r.curl)
    end
end

function view_builders.asserts(r, lines, hls, meta)
    meta.asserts = {}
    if #r.asserts == 0 then
        if #r.calls == 0 then
            return no_response(r, lines, hls)
        end
        add(lines, hls, "No asserts.", "HurlMuted")
        return
    end
    local src = {}
    local b = project.buffer(r.file)
    if b then
        src = vim.api.nvim_buf_get_lines(b, 0, -1, false)
    elseif vim.fn.filereadable(r.file) == 1 then
        src = vim.fn.readfile(r.file)
    end
    -- One row per line: a line with an implicit and an explicit check counts once.
    local rows, by_line = {}, {}
    for _, a in ipairs(r.asserts) do
        local at = a.line or r.line or 0
        local key = a.test and ("test:" .. a.test) or at
        local row = by_line[key]
        if not row then
            row = { line = at, success = true, test = a.test, file = r.file }
            by_line[key] = row
            table.insert(rows, row)
        end
        if not a.success then
            local script = require("hurl.scripts").where(r, a)
            if row.success then
                row.message = script and script.text or results.short_message(a.message)
                row.script = script
            end
            row.success = false
        end
    end
    for _, row in ipairs(rows) do
        local mark = row.success and "✓" or "✗"
        local what = row.test and ("test " .. row.test) or vim.trim(src[row.line] or "")
        local text = string.format("%s %4d  %s", mark, row.line, what)
        add(lines, hls, text, row.success and "HurlPass" or "HurlFail", 0, #mark)
        meta.asserts[#lines] = { file = row.file, line = row.line }
        if not row.success then
            local s = row.script
            local place = s and (vim.fs.basename(s.file) .. ":" .. s.line .. "  ") or ""
            local message = row.test and row.message:gsub("^test " .. vim.pesc(row.test) .. ": ", "") or row.message
            add(lines, hls, "         " .. place .. message, "HurlFail")
            meta.asserts[#lines] = s and { file = s.file, line = s.line, col = s.col } or meta.asserts[#lines - 1]
        end
    end
    -- A wrong status is explained by the body: most APIs say there what was wrong.
    local resp = results.response(r)
    local status_failed = false
    for _, row in ipairs(rows) do
        status_failed = status_failed or (not row.success and project.is_status_line(src[row.line] or ""))
    end
    if resp and status_failed then
        local text, ft = M.body_of(resp)
        if ft ~= "binary" and text ~= "" then
            local body = ft == "json" and #text <= config.options.response.format_limit and json.format(text)
                or vim.split(text, "\r?\n")
            local shown = 20
            add(lines, hls, "")
            add(lines, hls, "Response body", "HurlSection")
            for i = 1, math.min(#body, shown) do
                add(lines, hls, body[i])
            end
            if #body > shown then
                add(lines, hls, string.format("… %d more lines (1 shows the whole body)", #body - shown), "HurlMuted")
            end
        end
    end
end

function view_builders.captures(r, lines, hls)
    if #r.captures == 0 then
        add(lines, hls, "No captures.", "HurlMuted")
        return
    end
    for _, c in ipairs(r.captures) do
        local v = c.value
        if type(v) == "table" then
            -- Objects and arrays pretty-printed under their name.
            local out = json.format(json.text(v))
            if out and #out > 1 then
                add(lines, hls, c.name .. " =", "@variable", 0, #c.name)
                for _, l in ipairs(out) do
                    add(lines, hls, "  " .. l)
                end
                goto continue
            end
        end
        v = json.text(v == nil and vim.NIL or v)
        if v:find("\n") then
            add(lines, hls, c.name .. " =", "@variable", 0, #c.name)
            for _, l in ipairs(vim.split(v, "\r?\n")) do
                add(lines, hls, "  " .. l)
            end
            goto continue
        end
        add(lines, hls, c.name .. " = " .. v, "@variable", 0, #c.name)
        ::continue::
    end
end

function view_builders.timings(r, lines, hls)
    local call = r.calls[#r.calls]
    if not call or not call.timings or vim.tbl_isempty(call.timings) then
        add(lines, hls, r.time and ("Total: " .. results.fmt_ms(r.time)) or "No timings.", "HurlMuted")
        return
    end
    local t = call.timings
    local order = { "name_lookup", "connect", "app_connect", "pre_transfer", "start_transfer", "total" }
    local names = {
        name_lookup = "DNS lookup",
        connect = "TCP connect",
        app_connect = "TLS handshake",
        pre_transfer = "Ready to send",
        start_transfer = "First byte",
        total = "Total",
    }
    local total = tonumber(t.total) or 0
    for _, k in ipairs(order) do
        local us = tonumber(t[k])
        if us then
            local width = total > 0 and math.floor(30 * us / total + 0.5) or 0
            local text = string.format("%-14s %10.2f ms  %s", names[k], us / 1000, string.rep("█", width))
            add(lines, hls, text, "@property", 0, 14)
        end
    end
    if t.begin_call then
        add(lines, hls, "")
        add(lines, hls, "Started " .. tostring(t.begin_call), "HurlMuted")
    end
    if #r.calls > 1 then
        add(lines, hls, string.format("%d calls (redirects); timings are the last call's.", #r.calls), "HurlMuted")
    end
end

--- The whole run: every step, with what was written and what was put in, and by what.
--- `meta.log[line]` has what a line is about: its `node`, and its `row` below the step's.
function view_builders.log(r, lines, hls, meta)
    local log, current = require("hurl.runlog").of(r)
    meta.log = {}
    if not log then
        add(lines, hls, "This result has no log: it is from an older run. R sends the request again.", "HurlMuted")
        return
    end
    -- The step shown is open; the others are one line each until <CR> opens them.
    if M.s.log ~= log then
        M.s.log, M.s.open_steps = log, {}
    end
    if M.s.open_steps[current] == nil then
        M.s.open_steps[current] = true
    end
    local width = (M.is_open() and vim.api.nvim_win_get_width(M.s.win) or 100) - 1
    local cells = vim.fn.strdisplaywidth
    for _, node in ipairs(log.nodes) do
        local here = node.step.id == current
        local open = M.s.open_steps[node.step.id]
        local text, at = open and "▾ " or "▸ ", {}
        for _, c in ipairs(M.log_head(node, here)) do
            local piece = c[1]:gsub("\r?\n", "⏎")
            table.insert(at, { #text, #text + #piece, c[2] })
            text = text .. piece
        end
        table.insert(lines, text)
        for _, h in ipairs(at) do
            if h[3] then
                table.insert(hls, { #lines - 1, h[1], h[2], h[3] })
            end
        end
        meta.log[#lines] = { node = node }
        if here then
            meta.cursor = #lines
        end
        local pad = string.rep("  ", node.depth + 1)
        for _, group in ipairs(open and require("hurl.runlog").rows(node) or {}) do
            add(lines, hls, pad .. group.title, "HurlSection")
            meta.log[#lines] = { node = node }
            for _, row in ipairs(group.rows) do
                local by = row.by and not row.body and ("  ← " .. require("hurl.runlog").by_text(row.by)) or ""
                local start = pad .. row.op .. " "
                local value = row.text:gsub("\r?\n", "⏎")
                -- Where it came from stays in sight: a long value is cut (yv copies it whole).
                local room = math.max(width - cells(start) - cells(by), 16)
                if not row.body and cells(value) > room then
                    value = vim.fn.strcharpart(value, 0, room - 1) .. "…"
                end
                add(lines, hls, start .. value .. by)
                local n = #lines - 1
                local group_hl = ({
                    ["+"] = "HurlDiffAdded",
                    ["-"] = "HurlDiffRemoved",
                    ["~"] = "HurlDiffChanged",
                    ["!"] = "HurlFail",
                })[row.op]
                if group_hl then
                    table.insert(hls, { n, #pad, #start + #value, group_hl })
                elseif row.muted then
                    table.insert(hls, { n, 0, -1, "HurlMuted" })
                end
                if by ~= "" then
                    table.insert(hls, { n, #start + #value, -1, "HurlMuted" })
                end
                meta.log[#lines] = { node = node, row = row }
            end
        end
    end
    if log.dropped > 0 then
        add(
            lines,
            hls,
            string.format("%d more requests ran: the log keeps the first %d.", log.dropped, #log.nodes),
            "HurlMuted"
        )
    end
end

function M.log_head(node, here)
    return require("hurl.runlog").head(node, here)
end

--- What the log line under the cursor is about.
local function log_item()
    if M.s.view ~= "log" or not M.is_open() then
        return nil
    end
    return (M.s.meta.log or {})[vim.api.nvim_win_get_cursor(M.s.win)[1]]
end

--- Draws the log again with the cursor on the same step.
local function redraw_log(id)
    M.draw()
    for line, item in pairs(M.s.meta.log or {}) do
        if item.node.step.id == id and not item.row then
            local text = vim.api.nvim_buf_get_lines(M.s.buf, line - 1, line, false)[1] or ""
            if text:match("^▾") or text:match("^▸") then
                return pcall(vim.api.nvim_win_set_cursor, M.s.win, { line, 0 })
            end
        end
    end
end

--- <CR> in the log: opens or closes a step; on a change, goes to what made it. On an
--- assert, goes to its line, or to the script line that failed.
function M.log_enter()
    local assert_at = M.s.view == "asserts"
        and M.is_open()
        and (M.s.meta.asserts or {})[vim.api.nvim_win_get_cursor(M.s.win)[1]]
    if assert_at and assert_at.file then
        project.open_file(assert_at.file, assert_at.line)
        return
    end
    local item = log_item()
    if not item then
        return M.goto_source()
    end
    if not item.row then
        local id = item.node.step.id
        M.s.open_steps[id] = not M.s.open_steps[id]
        return redraw_log(id)
    end
    M.log_goto()
end

--- gd in the log: goes to the script line, file or request that set the value (on a
--- step's own line, to its request).
function M.log_goto()
    local item = log_item()
    if not item then
        return M.goto_source()
    end
    local step = item.node.step
    local by = item.row and item.row.by or (not item.row and { kind = "file", line = step.line })
    local file, line = nil, nil
    if by then
        file, line = require("hurl.runlog").target(M.s.log, step, by)
    end
    if not file or vim.fn.filereadable(file) == 0 then
        notify(by and ("Nothing to open: " .. require("hurl.runlog").by_text(by)) or "Nothing to open here.")
        return
    end
    project.open_file(file, line)
end

--- Opens or closes every step of the log.
function M.log_all(open)
    if M.s.view ~= "log" or not M.s.log then
        return
    end
    local item = log_item()
    for _, node in ipairs(M.s.log.nodes) do
        M.s.open_steps[node.step.id] = open
    end
    redraw_log(item and item.node.step.id)
end

--- Shows the response of the step under the cursor, one a hook sent too.
function M.log_open()
    local item = log_item()
    if not item then
        return notify("In the Log view, o shows the response of the step under the cursor.")
    end
    local r = item.node.result
    if not r or #r.calls == 0 then
        return notify("This step has no response.")
    end
    M.s.result, M.s.view, M.s.filter = r, "body", nil
    M.draw()
end

--- Compares the request of the step under the cursor as written with what was sent.
function M.log_diff()
    local item = log_item()
    if not item then
        return notify("In the Log view, d compares a step's request as written with what was sent.")
    end
    local written, sent = require("hurl.runlog").sides(item.node.step)
    if vim.deep_equal(written, sent) then
        return notify("Sent as written: nothing was put in or changed.")
    end
    local step = item.node.step
    local name = vim.fn.fnamemodify(step.file, ":t") .. "#" .. (step.name or step.index)
    require("hurl.history").diff_lines(written, sent, name .. "@written", name .. "@sent")
end

-- ---------------------------------------------------------------------------
-- Window
-- ---------------------------------------------------------------------------

local function failed_count(r)
    local n = 0
    for _, a in ipairs(r.asserts) do
        if not a.success then
            n = n + 1
        end
    end
    return n
end

local reasons = {
    [100] = "Continue",
    [101] = "Switching Protocols",
    [200] = "OK",
    [201] = "Created",
    [202] = "Accepted",
    [204] = "No Content",
    [206] = "Partial Content",
    [301] = "Moved Permanently",
    [302] = "Found",
    [303] = "See Other",
    [304] = "Not Modified",
    [307] = "Temporary Redirect",
    [308] = "Permanent Redirect",
    [400] = "Bad Request",
    [401] = "Unauthorized",
    [403] = "Forbidden",
    [404] = "Not Found",
    [405] = "Method Not Allowed",
    [406] = "Not Acceptable",
    [408] = "Request Timeout",
    [409] = "Conflict",
    [410] = "Gone",
    [412] = "Precondition Failed",
    [413] = "Content Too Large",
    [415] = "Unsupported Media Type",
    [422] = "Unprocessable Content",
    [428] = "Precondition Required",
    [429] = "Too Many Requests",
    [500] = "Internal Server Error",
    [501] = "Not Implemented",
    [502] = "Bad Gateway",
    [503] = "Service Unavailable",
    [504] = "Gateway Timeout",
}

--- "1.2 KB" for a byte count.
function M.fmt_size(n)
    if n < 1024 then
        return n .. " B"
    elseif n < 1024 * 1024 then
        return string.format("%.1f KB", n / 1024)
    end
    return string.format("%.1f MB", n / 1024 / 1024)
end

--- The request of a result: method and URL as sent (the last call, after redirects),
--- else as written in the file (a request that wasn't sent).
function M.request_of(r)
    local call = r.calls and r.calls[#r.calls]
    local req = call and call.request
    if req and req.method and req.method ~= "" then
        return req.method, req.url or ""
    end
    local text
    local buf = r.file and project.buffer(r.file)
    if buf then
        text = vim.api.nvim_buf_get_lines(buf, r.line - 1, r.line, false)[1]
    elseif r.file and r.line and vim.fn.filereadable(r.file) == 1 then
        text = vim.fn.readfile(r.file, "", r.line)[r.line]
    end
    local method, url = (text or ""):match("^%s*(%u+)%s+(%S+)")
    return method, url
end

--- The request's `# @name`, if it has one.
function M.request_name(r)
    if r.name and r.name ~= vim.NIL and r.name ~= "" then
        return r.name
    end
    if not (r.file and r.line) then
        return nil
    end
    local lines
    local buf = project.buffer(r.file)
    if buf then
        lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
    elseif vim.fn.filereadable(r.file) == 1 then
        lines = vim.fn.readfile(r.file)
    end
    for _, e in ipairs(lines and project.entries(lines) or {}) do
        if e.line == r.line then
            return e.name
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

--- The header's parts, each `{ text, group }`: the method and status as colored blocks,
--- the URL split into host and path, then the outcome mark, time and size.
function M.header()
    local r = M.s.result
    local h = {}
    if not r then
        return h
    end
    local method, url = M.request_of(r)
    if method then
        h.method = { " " .. method .. " ", method_badges[method] or "HurlBadgeOther" }
        -- The request's name, else its path (no host, no query): the whole URL is the
        -- line under the bar, where nothing else competes for room.
        local name = M.request_name(r)
        local path = (url or ""):gsub("^%a[%w+.-]*://[^/]*", ""):gsub("^{{[^}]*}}", ""):gsub("[?#].*$", "")
        h.path = name and { name, "HurlHeaderName" } or { path ~= "" and path or "/", "HurlHeaderUrl" }
        h.url = url
    end
    local resp = results.response(r)
    if r.skipped then
        h.outcome = { "⊘ skipped", "HurlSkipped" }
    elseif not resp then
        h.outcome = { "✗ no response", "HurlFail" }
    else
        local code = tonumber(resp.status)
        local class = code and math.floor(code / 100) or 0
        h.status = {
            " " .. tostring(resp.status) .. (reasons[code] and (" " .. reasons[code]) or "") .. " ",
            class >= 2 and class <= 5 and ("HurlBadge" .. class .. "xx") or "HurlBadgeOther",
        }
        local mark, hl = "✓", "HurlPass"
        if results.failed(r) then
            mark, hl = "✗ " .. failed_count(r) .. " failed", "HurlFail"
        elseif results.unchecked(r) then
            mark, hl = "● unchecked", "HurlWarn"
        end
        local parts = { mark }
        if r.time then
            table.insert(parts, results.fmt_ms(r.time))
        end
        local size = resp.bodyText and #resp.bodyText or (resp.bodyBase64 and base64_len(resp.bodyBase64))
        if size then
            table.insert(parts, M.fmt_size(size))
        end
        h.outcome = { table.concat(parts, " · "), hl }
        h.outcome_parts = parts
    end
    -- The profile it ran with (the cache doesn't say), whatever is chosen now.
    if type(r.profile) == "string" and r.profile ~= "" then
        h.profile = { "· " .. r.profile, "HurlMuted" }
    end
    if r.source == "history" or r.source == "cache" then
        h.when = { "(" .. (r.at and require("hurl.history").local_time(r.at) or "earlier") .. ")", "HurlMuted" }
    end
    return h
end

--- The view tabs, as virtual-text chunks: the line under the header.
function M.tabs()
    local r = M.s.result
    local log = r and require("hurl.runlog").attached(r)
    local chunks = { { " " } }
    local short = M.is_open() and vim.api.nvim_win_get_width(M.s.win) < 60
    for _, v in ipairs(M.views) do
        local t = short and short_titles[v] or titles[v]
        if r and v == "asserts" and failed_count(r) > 0 then
            t = t .. " ✗" .. failed_count(r)
        elseif r and v == "captures" and #r.captures > 0 then
            t = t .. " " .. #r.captures
        elseif log and v == "log" then
            t = t .. " " .. (#log.nodes + log.dropped)
        elseif v == "body" and M.s.filter then
            t = t .. " ⧩"
        end
        table.insert(chunks, { " " .. t .. " ", v == M.s.view and "HurlViewActive" or "HurlView" })
    end
    if M.s.filter and M.s.view == "body" then
        table.insert(chunks, { "  ⧩ " .. M.s.filter .. "  (f edits, F clears)", "HurlMuted" })
    end
    return chunks
end

--- Whether the view tabs (the virtual line above line 1) are scrolled out of sight.
local function tabs_hidden(win)
    local ok, view = pcall(vim.api.nvim_win_call, win, vim.fn.winsaveview)
    return ok and (view.topline > 1 or (view.topfill or 0) == 0)
end

--- The window's bar, like VS Code's response header: the method and status as colored
--- blocks, the URL, the outcome, time and size; the current view's name on the right
--- once the tabs have scrolled away. When the window is narrow the hint goes first, then
--- the status's reason, and then the name or path is cut from its start:
--- the method, status and outcome stay.
function M.winbar()
    local r = M.s.result
    if not r then
        return ""
    end
    local h = M.header()
    local win = vim.g.statusline_winid or vim.api.nvim_get_current_win()
    local width = vim.api.nvim_win_get_width(win)
    local w = vim.fn.strdisplaywidth
    local function item(c)
        return c and ("%#" .. c[2] .. "#" .. c[1]:gsub("%%", "%%%%") .. "%*") or ""
    end
    local view = tabs_hidden(win) and (titles[M.s.view] or "") or ""
    local hint = "<Tab> views  g? help"
    local path = h.path and h.path[1] or ""
    local function fixed()
        local n = 1
        for _, k in ipairs({ "method", "status", "outcome", "when", "profile" }) do
            if h[k] then
                n = n + w(h[k][1]) + 1
            end
        end
        return n + (view ~= "" and (2 + w(view)) or 0) + 1 + (h.method and 1 or 0)
    end
    local right = view
    local room = width - fixed()
    if w(path) + 2 + w(hint) <= room then
        right = (view ~= "" and (view .. "  ") or "") .. hint
    else
        if w(path) > room and h.profile then
            h.profile = nil
            room = width - fixed()
        end
        -- Then the size and the time.
        while w(path) > room and h.outcome_parts and #h.outcome_parts > 1 do
            table.remove(h.outcome_parts)
            h.outcome = { table.concat(h.outcome_parts, " · "), h.outcome[2] }
            room = width - fixed()
        end
        if w(path) > room and h.status then
            h.status = { h.status[1]:match("^ %S+") .. " ", h.status[2] }
            room = width - fixed()
        end
        if w(path) > room then
            -- Keep the end of the path (its last segments say the most).
            local chars = vim.fn.split(path, "\\zs")
            while #chars > 0 and w("…" .. table.concat(chars)) > math.max(room, 1) do
                table.remove(chars, 1)
            end
            path = room >= 2 and ("…" .. table.concat(chars)) or ""
        end
    end
    local out = { " " }
    if h.method then
        table.insert(out, item(h.method) .. " ")
        table.insert(out, item({ path, h.path[2] }) .. " ")
    end
    for _, k in ipairs({ "status", "outcome", "when", "profile" }) do
        if h[k] then
            table.insert(out, " " .. item(h[k]))
        end
    end
    return table.concat(out) .. "%=%#HurlMuted#" .. right:gsub("%%", "%%%%") .. " %*"
end

local function ensure_buf()
    M.s.buf = project.live(M.s.buf)
    if M.s.buf then
        return M.s.buf
    end
    local buf = vim.api.nvim_create_buf(false, true)
    vim.api.nvim_buf_set_name(buf, "hurl://response")
    vim.b[buf].hurl_panel = "response"
    vim.bo[buf].buftype = "nofile"
    vim.bo[buf].bufhidden = "hide"
    vim.bo[buf].swapfile = false
    M.s.buf = buf
    M.keymaps(buf)
    local group = vim.api.nvim_create_augroup("hurl.response", { clear = true })
    -- The bar names the view once the tabs scroll away.
    vim.api.nvim_create_autocmd("WinScrolled", {
        group = group,
        callback = function()
            if M.s.win and vim.api.nvim_win_is_valid(M.s.win) and vim.v.event[tostring(M.s.win)] then
                vim.cmd("redrawstatus!")
            end
        end,
    })
    -- A file opened in the response window (:e) gets a normal window back, and the
    -- windows share the room again.
    vim.api.nvim_create_autocmd("BufWinEnter", {
        group = group,
        callback = function(ev)
            local win = vim.api.nvim_get_current_win()
            if ev.buf ~= M.s.buf and vim.w[win].hurl_response then
                vim.w[win].hurl_response = nil
                for _, o in ipairs({
                    "winbar",
                    "winfixwidth",
                    "winfixheight",
                    "number",
                    "relativenumber",
                    "signcolumn",
                    "foldcolumn",
                    "wrap",
                    "list",
                }) do
                    vim.api.nvim_set_option_value(o, vim.go[o], { scope = "local", win = win })
                end
                if M.s.win == win then
                    M.s.win = nil
                end
                vim.cmd("wincmd =")
            end
        end,
    })
    return buf
end

local function open_win(buf)
    -- The response window of this tab page (another tab's can't be seen from here).
    if M.is_open() and vim.api.nvim_win_get_tabpage(M.s.win) == vim.api.nvim_get_current_tabpage() then
        vim.api.nvim_win_set_buf(M.s.win, buf)
        return M.s.win
    end
    M.s.win = nil
    -- Reuse a window that already shows it.
    for _, w in ipairs(vim.api.nvim_tabpage_list_wins(0)) do
        if vim.api.nvim_win_get_buf(w) == buf then
            M.s.win = w
            return w
        end
    end
    local pos = config.options.response.position
    if pos == "auto" then
        pos = vim.o.columns >= 140 and "right" or "below"
    end
    local prev = vim.api.nvim_get_current_win()
    if pos == "float" then
        local w = math.floor(vim.o.columns * 0.8)
        local h = math.floor(vim.o.lines * 0.7)
        M.s.win = vim.api.nvim_open_win(buf, true, {
            relative = "editor",
            width = w,
            height = h,
            row = math.floor((vim.o.lines - h) / 2) - 1,
            col = math.floor((vim.o.columns - w) / 2),
            border = "rounded",
            title = " Hurl response ",
        })
    elseif pos == "tab" then
        vim.cmd("tab sbuffer " .. buf)
        M.s.win = vim.api.nvim_get_current_win()
    else
        vim.cmd((pos == "right" and "botright vertical sbuffer " or "botright sbuffer ") .. buf)
        M.s.win = vim.api.nvim_get_current_win()
        if pos == "right" then
            -- Room for the files beside it: each keeps about 60 columns when it can.
            local others = 0
            for _, ow in ipairs(vim.api.nvim_tabpage_list_wins(0)) do
                if ow ~= M.s.win and vim.api.nvim_win_get_config(ow).relative == "" then
                    others = others + 1
                end
            end
            local width = math.floor(vim.o.columns * 0.45)
            width = math.max(50, math.min(width, vim.o.columns - others * 60))
            vim.api.nvim_win_set_width(M.s.win, width)
        else
            vim.api.nvim_win_set_height(M.s.win, math.max(12, math.floor(vim.o.lines * 0.4)))
        end
    end
    local w = M.s.win
    -- Local to this window (vim.wo[w].x would also change the global value, which every
    -- window opened later starts from).
    local function set(name, value)
        vim.api.nvim_set_option_value(name, value, { scope = "local", win = w })
    end
    set("number", false)
    set("relativenumber", false)
    set("signcolumn", "no")
    set("foldcolumn", "0")
    set("wrap", false)
    set("list", false)
    set("winfixwidth", pos == "right")
    set("winfixheight", pos == "below")
    set("winbar", "%{%v:lua.require'hurl.response'.winbar()%}")
    if pos == "right" or pos == "below" then
        -- The other windows share what's left evenly.
        vim.cmd("wincmd =")
    end
    vim.w[w].hurl_response = true
    if config.options.response.stay and pos ~= "tab" and vim.api.nvim_win_is_valid(prev) then
        vim.api.nvim_set_current_win(prev)
    end
    return w
end

--- Opens a panel of `width` columns at the right and enters it. When the response window is
--- there already and both would squeeze the file, the panel goes under the response instead.
function M.open_panel(buf, width)
    local win = M.is_open() and M.s.win
    if
        win
        and vim.api.nvim_win_get_tabpage(win) == vim.api.nvim_get_current_tabpage()
        and vim.wo[win].winfixwidth
        and vim.o.columns - vim.api.nvim_win_get_width(win) - width < 60
    then
        local height = math.floor(vim.api.nvim_win_get_height(win) * 0.6)
        vim.api.nvim_set_current_win(win)
        vim.cmd("belowright " .. math.max(5, height) .. "split")
        -- A split starts with the response window's options.
        vim.api.nvim_set_option_value("winbar", vim.go.winbar, { scope = "local", win = 0 })
        vim.api.nvim_set_option_value("winfixheight", true, { scope = "local", win = 0 })
    else
        vim.cmd("botright vertical " .. width .. "split")
    end
    vim.api.nvim_win_set_buf(0, buf)
    return vim.api.nvim_get_current_win()
end

--- Draws the current view of the current result.
function M.draw()
    local r = M.s.result
    local buf = ensure_buf()
    local lines, hls = {}, {}
    local meta = { json = {}, notes = {} }
    local ft = view_builders[M.s.view](r, lines, hls, meta) or "hurlresponse"
    M.s.meta = meta
    vim.bo[buf].modifiable = true
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
    vim.bo[buf].modifiable = false
    if M.is_open() then
        -- Sentences wrap (what failed, and why); bodies and headers keep their lines.
        local text = M.s.view == "asserts" or #r.calls == 0
        for o, v in pairs({ wrap = text, linebreak = text, breakindent = text }) do
            vim.api.nvim_set_option_value(o, v, { scope = "local", win = M.s.win })
        end
    end
    vim.bo[buf].modified = false
    vim.api.nvim_buf_clear_namespace(buf, ns, 0, -1)
    for _, h in ipairs(hls) do
        local line_text = lines[h[1] + 1] or ""
        local to = h[3] == -1 and #line_text or h[3]
        pcall(vim.api.nvim_buf_set_extmark, buf, ns, h[1], h[2], { end_col = to, hl_group = h[4] })
    end
    -- The view tabs (and any notes) sit above the first line, under the header.
    local virt = {}
    local hd = M.header()
    if hd.url then
        -- The whole URL, wrapped to the window (virtual lines don't wrap by themselves).
        local width = (M.is_open() and vim.api.nvim_win_get_width(M.s.win) or 80) - 2
        local chars = vim.fn.split(hd.url, "\\zs")
        local line = ""
        for _, ch in ipairs(chars) do
            if vim.fn.strdisplaywidth(line .. ch) > width and line ~= "" then
                -- Break before the last `/`, `?` or `&` when one is in the second half.
                local cut = 0
                for i = #line, 2, -1 do
                    if line:sub(i, i):match("[/?&]") then
                        cut = i
                        break
                    end
                end
                local rest = ""
                if cut > #line / 2 then
                    line, rest = line:sub(1, cut - 1), line:sub(cut)
                end
                table.insert(virt, { { " " .. line, "HurlMuted" } })
                line = rest
            end
            line = line .. ch
        end
        table.insert(virt, { { " " .. line, "HurlMuted" } })
    end
    table.insert(virt, M.tabs())
    if #meta.notes > 0 then
        table.insert(virt, { { " Note: " .. table.concat(meta.notes, "; "), "HurlMuted" } })
    end
    pcall(vim.api.nvim_buf_set_extmark, buf, ns, 0, 0, { virt_lines = virt, virt_lines_above = true })
    if vim.bo[buf].filetype ~= ft then
        vim.bo[buf].filetype = ft
    end
    if M.is_open() then
        pcall(vim.api.nvim_win_set_cursor, M.s.win, { 1, 0 })
        -- A virtual line above line 1 shows only when the window is scrolled to it.
        pcall(vim.api.nvim_win_call, M.s.win, function()
            vim.fn.winrestview({ topline = 1, topfill = #virt })
            if meta.cursor and meta.cursor > 1 then
                vim.api.nvim_win_set_cursor(0, { meta.cursor, 0 })
            end
        end)
        pcall(vim.cmd, "redrawstatus!")
    end
end

--- Shows a result in the response window.
---@param r hurl.Result
---@param view string|nil
function M.show(r, view)
    if not r then
        return
    end
    if M.s.result and (M.s.result.file ~= r.file or M.s.result.line ~= r.line) then
        M.s.filter = nil
    end
    M.s.result = r
    if view then
        M.s.view = view
    elseif results.failed(r) and results.response(r) then
        M.s.view = "asserts"
    elseif M.s.view == "asserts" and not results.failed(r) then
        M.s.view = "body"
    end
    local buf = ensure_buf()
    open_win(buf)
    M.draw()
end

--- Shows the latest result again (after a run of another request).
function M.refresh()
    local r = M.s.result
    if r then
        local latest = results.get(r.file, r.line)
        if latest then
            M.s.result = latest
        end
        M.draw()
    end
end

function M.close()
    if M.is_open() then
        project.close_window(M.s.win)
    end
    M.s.win = nil
end

--- Shows the result of the request under the cursor; runs it when there's none.
---@param view string|nil the view to show it in
function M.open_at_cursor(view)
    -- From a script or another panel: the response shown last.
    if vim.bo.filetype ~= "hurl" and M.s.result then
        return M.show(M.s.result, view)
    end
    local file, e = require("hurl.run").request_at_cursor()
    if not e then
        if M.s.result then
            return M.show(M.s.result, view)
        end
        return
    end
    results.load_cache(file)
    local r = results.get(file, e.line)
    if r then
        M.show(r, view)
    else
        M.s.view = view or M.s.view
        require("hurl.run").send()
    end
end

--- Shows the response of the request under the cursor, or hides the window when it
--- already shows that one.
function M.toggle()
    if M.is_open() and vim.api.nvim_get_current_win() == M.s.win then
        return M.close()
    end
    if M.is_open() and M.s.result then
        local lines = vim.api.nvim_buf_get_lines(0, 0, -1, false)
        local project = require("hurl.project")
        local e = project.entry_at(project.entries(lines), lines, vim.api.nvim_win_get_cursor(0)[1])
        if
            e
            and e.line == M.s.result.line
            and results.norm(vim.api.nvim_buf_get_name(0)) == results.norm(M.s.result.file)
        then
            return M.close()
        end
    end
    M.open_at_cursor()
end

--- Shows the result of the next (step > 0) or previous request of the same file that has one.
function M.step(step)
    local r = M.s.result
    if not r then
        return
    end
    local lines = vim.tbl_keys(results.by_file[results.norm(r.file)] or {})
    table.sort(lines)
    local target
    if step > 0 then
        for _, l in ipairs(lines) do
            if l > r.line then
                target = l
                break
            end
        end
    else
        for i = #lines, 1, -1 do
            if lines[i] < r.line then
                target = lines[i]
                break
            end
        end
    end
    if not target then
        notify(step > 0 and "This is the last result." or "This is the first result.")
        return
    end
    M.s.result = results.get(r.file, target)
    M.s.filter = nil
    M.draw()
end

--- Goes to the request in its .hurl file (a window showing it, else the previous window).
function M.goto_source()
    local r = M.s.result
    if not r then
        return
    end
    local target
    for _, w in ipairs(vim.api.nvim_tabpage_list_wins(0)) do
        local b = vim.api.nvim_win_get_buf(w)
        if results.norm(vim.api.nvim_buf_get_name(b)) == results.norm(r.file) then
            target = w
            break
        end
    end
    if target then
        vim.api.nvim_set_current_win(target)
    else
        vim.cmd("wincmd p")
        if vim.api.nvim_get_current_win() == M.s.win then
            vim.cmd("aboveleft split")
        end
        vim.cmd("edit " .. vim.fn.fnameescape(r.file))
    end
    pcall(vim.api.nvim_win_set_cursor, 0, { r.line, 0 })
end

function M.cycle(step)
    local i = 1
    for k, v in ipairs(M.views) do
        if v == M.s.view then
            i = k
        end
    end
    M.s.view = M.views[(i - 1 + step) % #M.views + 1]
    M.draw()
end

function M.set_view(v)
    if not vim.tbl_contains(M.views, v) then
        notify("Views: " .. table.concat(M.views, ", "), vim.log.levels.WARN)
        return
    end
    M.s.view = v
    if M.s.result then
        if not M.is_open() then
            open_win(ensure_buf())
        end
        M.draw()
    end
end

-- ---------------------------------------------------------------------------
-- Actions on the value under the cursor
-- ---------------------------------------------------------------------------

--- The JSON value under the cursor in the Body view.
function M.value_at_cursor()
    if M.s.view ~= "body" or not M.is_open() then
        return nil
    end
    local line = vim.api.nvim_win_get_cursor(M.s.win)[1]
    if vim.api.nvim_get_current_buf() == M.s.buf then
        line = vim.api.nvim_win_get_cursor(0)[1]
    end
    return M.s.meta.json and M.s.meta.json[line]
end

--- The Hurl query and assert for a body value.
function M.assert_for(m)
    local query = "jsonpath " .. project.quote(m.path)
    if m.kind == "array" then
        return query .. " count == " .. m.count, query
    elseif m.kind == "object" then
        return query .. " exists", query
    end
    local ok, v = pcall(vim.json.decode, m.raw)
    if not ok then
        v = m.raw
    end
    if m.raw and m.raw:match("^%-?%d") then
        -- Keep the server's spelling of numbers (1.50 stays 1.50); Hurl has no exponents.
        local raw = m.raw
        if raw:find("[eE]") then
            raw = string.format("%.20f", tonumber(raw)):gsub("0+$", ""):gsub("%.$", ".0")
        end
        return query .. " == " .. raw, query
    end
    return query .. " == " .. project.literal(v), query
end

--- A variable name for capturing a value: its last key.
function M.capture_name(path)
    local last
    for part in path:gmatch("[%w_]+") do
        if not part:match("^%d+$") then
            last = part
        end
    end
    last = last or "value"
    if last:match("^%d") then
        last = "value_" .. last
    end
    return last
end

local function need_value()
    local m = M.value_at_cursor()
    if not m then
        notify(
            "Put the cursor on a value: in the Body view (JSON or XML), or a header or cookie in Headers.",
            vim.log.levels.WARN
        )
    end
    return m
end

local function cursor_line()
    if vim.api.nvim_get_current_buf() == M.s.buf then
        return vim.api.nvim_win_get_cursor(0)[1]
    end
    return vim.api.nvim_win_get_cursor(M.s.win)[1]
end

--- The XPath of the element that starts on line `at` of an XML text, and its text when
--- it closes on the same line: `{ path = "/a[1]/b[2]", text = "x" }`. With `col` (0-based)
--- on an attribute of that tag, the attribute: `{ path = "/a[1]/@id", text = "7" }`.
--- Tags may span lines (`<a\n  id="1">`).
function M.xpath_at(lines, at, col)
    local source = table.concat(lines, "\n", 1, math.min(#lines, at + 50))
    -- Tags are looked for with comments, CDATA and quoted `>` blanked out, byte for byte.
    local function blank(t)
        return (t:gsub("[<>]", " "))
    end
    local text = source:gsub("<!%-%-.-%-%->", blank):gsub("<!%[CDATA%[.-%]%]>", blank)
    text = text:gsub('=%s*"[^"<]*"', blank):gsub("=%s*'[^'<]*'", blank)
    local function plain(t)
        t = t:gsub("&lt;", "<"):gsub("&gt;", ">"):gsub("&quot;", '"'):gsub("&apos;", "'")
        return (t:gsub("&amp;", "&"))
    end
    local starts = { 1 }
    for i = 1, #lines do
        starts[i + 1] = starts[i] + #lines[i] + 1
    end
    local function line_of(pos)
        local l = 1
        while starts[l + 1] and starts[l + 1] <= pos do
            l = l + 1
        end
        return l
    end
    local stack = { { counts = {} } }
    local pos = 1
    while true do
        local s0, e0, close, name, rest = text:find("<(/?)([%a_][%w:_%.%-]*)([^>]*)>", pos)
        if not s0 then
            return nil
        end
        pos = e0 + 1
        local l = line_of(s0)
        if l > at then
            return nil
        end
        local parent = stack[#stack]
        if close == "/" then
            if #stack > 1 then
                table.remove(stack)
            end
        else
            parent.counts[name] = (parent.counts[name] or 0) + 1
            local step = name .. "[" .. parent.counts[name] .. "]"
            local self_closing = rest:match("/%s*$") ~= nil
            if l == at then
                local path = {}
                for k = 2, #stack do
                    table.insert(path, stack[k].step)
                end
                table.insert(path, step)
                local xpath = "/" .. table.concat(path, "/")
                -- An attribute under the cursor.
                if col then
                    local line_start = starts[at]
                    local tag = source:sub(e0 - #rest, e0 - 1)
                    for a0, attr, value, a1 in tag:gmatch("()([%a_][%w:_%.%-]*)%s*=%s*[\"']([^\"']*)[\"']()") do
                        local abs0 = s0 + 1 + #close + #name + a0 - 1
                        local abs1 = s0 + 1 + #close + #name + a1 - 1
                        if col >= abs0 - line_start and col < abs1 - line_start then
                            return { path = xpath .. "/@" .. attr, text = plain(value) }
                        end
                    end
                end
                local inner = not self_closing and source:match("^([^<]*)</" .. vim.pesc(name) .. ">", e0 + 1)
                if inner and inner:find("\n") then
                    inner = nil
                end
                return { path = xpath, text = inner and plain(inner) or nil }
            end
            if not self_closing then
                table.insert(stack, { step = step, counts = {} })
            end
        end
    end
end

--- An assert and its query for what is under the cursor outside JSON bodies: a header,
--- a cookie or the status in Headers, an element of an XML body.
function M.other_at_cursor()
    if not M.is_open() or not M.s.result then
        return nil
    end
    local at = cursor_line()
    local lines = vim.api.nvim_buf_get_lines(M.s.buf, 0, -1, false)
    local l = lines[at] or ""
    local lit = project.literal
    if M.s.view == "headers" then
        local status = l:match("^HTTP%S*%s+(%d%d%d)$")
        if status then
            return "status == " .. status, "status", "status"
        end
        local in_cookies = false
        for i = 1, at do
            if lines[i] == "Cookies set" then
                in_cookies = true
            elseif lines[i] == "TLS certificate" then
                return nil
            end
        end
        if in_cookies then
            local name, value = l:match("^(%S+) = (.*)$")
            if name then
                local q = "cookie " .. project.quote(name)
                return q .. " == " .. lit(value), q, name, value
            end
            return nil
        end
        local name, value = l:match("^([%w!#$%%&'*+%.^_`|~%-]+): (.*)$")
        if name then
            local q = "header " .. project.quote(name)
            -- Sent more than once (Set-Cookie): Hurl's value is the list of them.
            local times = 0
            for _, h in ipairs((results.response(M.s.result) or {}).headers or {}) do
                if h.name:lower() == name:lower() then
                    times = times + 1
                end
            end
            if times > 1 then
                return q .. " contains " .. lit(value), q, (name:lower():gsub("[^%w_]", "_")), nil, times
            end
            return q .. " == " .. lit(value), q, (name:lower():gsub("[^%w_]", "_")), value
        end
    elseif M.s.view == "body" and vim.bo[M.s.buf].filetype == "xml" then
        local x = M.xpath_at(
            lines,
            at,
            vim.api.nvim_win_get_cursor(vim.api.nvim_get_current_buf() == M.s.buf and 0 or M.s.win)[2]
        )
        if x then
            if x.text then
                local q = "xpath " .. project.quote("string(" .. x.path .. ")")
                local last = x.path:match("([%a_][%w_%-]*)%[%d+%]$") or x.path:match("@([%w_%-]+)$") or "value"
                return q .. " == " .. lit(x.text), q, last, x.text
            end
            local q = "xpath " .. project.quote(x.path)
            return q .. " exists", q, (x.path:match("([%a_][%w_%-]*)%[%d+%]$") or "node")
        end
    end
    return nil
end

function M.copy_path()
    local m = need_value()
    if m then
        require("hurl.project").copy(m.path)
        notify("Copied " .. m.path)
    end
end

function M.copy_value()
    local item = log_item()
    if item and item.row and item.row.value then
        project.copy(item.row.value)
        return notify("Copied " .. item.row.value:gsub("\r?\n", "⏎"):sub(1, 80))
    end
    local m = need_value()
    if not m then
        return
    end
    local v = m.raw
    if not v then
        notify("Put the cursor on a single value.", vim.log.levels.WARN)
        return
    end
    local ok, decoded = pcall(vim.json.decode, v)
    if ok and type(decoded) == "string" then
        v = decoded
    end
    require("hurl.project").copy(v)
    notify("Copied " .. v:sub(1, 80))
end

--- Inserts a line into the shown request's [Asserts] or [Captures].
local function insert_into_request(section, text)
    local r = M.s.result
    if not r then
        return
    end
    local buf = vim.fn.bufadd(r.file)
    vim.fn.bufload(buf)
    local lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
    local e
    for _, x in ipairs(project.entries(lines)) do
        if x.line == r.line then
            e = x
        end
    end
    if not e then
        notify("The request moved since it ran; run it again first.", vim.log.levels.WARN)
        return
    end
    local resp = results.response(r)
    local at, insert = project.section_insertion(lines, e, section, text, resp and resp.status)
    vim.api.nvim_buf_set_lines(buf, at, at, false, insert)
    -- Show where it went.
    for _, w in ipairs(vim.api.nvim_list_wins()) do
        if vim.api.nvim_win_get_buf(w) == buf then
            vim.api.nvim_win_set_cursor(w, { at + #insert, 0 })
        end
    end
    notify("Added to [" .. section .. "]: " .. text)
end

--- Whether the cursor is on the key of a `"key": value` line of the Body view.
local function on_key()
    if M.s.view ~= "body" then
        return false
    end
    local win = vim.api.nvim_get_current_buf() == M.s.buf and 0 or M.s.win
    local row, col = unpack(vim.api.nvim_win_get_cursor(win))
    local l = vim.api.nvim_buf_get_lines(M.s.buf, row - 1, row, false)[1] or ""
    local key_end = select(2, l:find('^%s*"[^"]*"%s*:'))
    return key_end ~= nil and col < key_end
end

--- The asserts that fit a value, the likeliest first (so `A<CR>` is quick): on a key,
--- that it exists; on a value, that it equals what came back. Then the other predicates
--- that fit: must not exist, differs, contains, starts with, matches, its type, bounds for
--- numbers, counts and emptiness for lists.
---@param query string the Hurl query (`jsonpath "$.id"`, `header "X"`, `xpath "…"`)
---@param literal string|nil the value as a Hurl literal (`"x"`, `3`, `true`, `null`)
---@param kind "string"|"number"|"integer"|"boolean"|"null"|"array"|"object"|"node"|nil
---@param count integer|nil items, for an array
---@param key boolean the cursor is on the key, not the value
---@param value string|nil a string value's text
function M.assert_choices(query, literal, kind, count, key, value)
    local out = {}
    local function add(a)
        if not vim.tbl_contains(out, a) then
            table.insert(out, a)
        end
    end
    local function value_first()
        if kind == "array" then
            add(query .. " count == " .. (count or 0))
        elseif kind == "object" or kind == "node" or literal == nil then
            add(query .. " exists")
        else
            add(query .. " == " .. literal)
        end
    end
    if key then
        add(query .. " exists")
        value_first()
    else
        value_first()
        add(query .. " exists")
    end
    -- The whole body (`$`) always exists when there is one: "not exists" can't pass.
    if not query:match('^jsonpath "%$"$') then
        add(query .. " not exists")
    end
    if literal and kind ~= "array" and kind ~= "object" then
        add(query .. " != " .. literal)
    end
    if kind == "string" and literal then
        local ok, decoded = pcall(vim.json.decode, literal)
        local v = value or (ok and type(decoded) == "string" and decoded) or nil
        add(query .. " isString")
        add(query .. " contains " .. literal)
        if v and #v > 0 then
            -- Its first characters, never half of one.
            local n = math.min(#v, 8)
            while (v:byte(n + 1) or 0) >= 0x80 and v:byte(n + 1) < 0xC0 do
                n = n + 1
            end
            local start = v:sub(1, n)
            add(query .. " startsWith " .. project.quote(start))
            add(query .. " matches " .. project.regex(v))
            if v:match("^%x%x%x%x%x%x%x%x%-%x%x%x%x%-%x%x%x%x%-%x%x%x%x%-%x%x%x%x%x%x%x%x%x%x%x%x$") then
                add(query .. " isUuid")
            end
            if v:match("^%d%d%d%d%-%d%d%-%d%dT") then
                add(query .. " isIsoDate")
            end
        end
        add(query .. " not isEmpty")
    elseif kind == "integer" or kind == "number" then
        add(query .. (kind == "integer" and " isInteger" or " isFloat"))
        add(query .. " isNumber")
        -- Bounds that still hold on the next run: at least this much, more than zero, at most.
        add(query .. " >= " .. literal)
        add(query .. " > 0")
        add(query .. " <= " .. literal)
    elseif kind == "boolean" then
        add(query .. " isBoolean")
        add(query .. " == " .. (literal == "true" and "false" or "true"))
    elseif kind == "null" then
        add(query .. " == null")
    elseif kind == "array" then
        add(query .. " isList")
        add(query .. " not isEmpty")
        add(query .. " isEmpty")
        add(query .. " count > 0")
    elseif kind == "object" then
        add(query .. " isObject")
    end
    return out
end

--- What `A` works on: the query, value, kind and count under the cursor, or nil.
local function assert_target()
    local other, oq, _, ovalue, times = M.other_at_cursor()
    if times then
        return { query = oq, kind = "array", count = times, first = other }
    end
    if other then
        local literal = other:sub(#oq + 1):match("^ == (.*)$")
        local kind = literal
                and (literal:match('^"') and "string" or literal:match("^%-?%d+$") and "integer" or "number")
            or "node"
        return { query = oq, literal = literal, kind = kind, value = ovalue }
    end
    local m = need_value()
    if not m then
        return nil
    end
    local raw = m.raw
    local kind = m.kind
    if kind ~= "array" and kind ~= "object" then
        if not raw then
            kind = nil
        elseif raw:match('^"') then
            kind = "string"
        elseif raw:match("^%-?%d+$") then
            kind = "integer"
        elseif raw:match("^%-?%d") then
            kind = "number"
        elseif raw == "true" or raw == "false" then
            kind = "boolean"
        elseif raw == "null" then
            kind = "null"
        end
    end
    local literal, value
    if raw and kind ~= "array" and kind ~= "object" then
        local plain, q = M.assert_for(m)
        literal = plain:sub(#q + 1):match("^ == (.*)$")
        local ok, decoded = pcall(vim.json.decode, raw)
        value = ok and type(decoded) == "string" and decoded or nil
    end
    return {
        query = "jsonpath " .. project.quote(m.path),
        literal = literal,
        kind = kind,
        count = m.count,
        value = value,
    }
end

--- `A`: pick the assert for what is under the cursor; the likeliest is first, so `A<CR>`
--- adds it (on a key: it exists; on a value: it equals what came back).
function M.add_assert()
    local t = assert_target()
    if not t then
        return
    end
    local choices = M.assert_choices(t.query, t.literal, t.kind, t.count, on_key(), t.value)
    if t.first then
        table.insert(choices, 1, t.first)
    end
    require("hurl.pick").select(choices, { prompt = "Hurl: add assert" }, function(choice)
        if choice then
            insert_into_request("Asserts", choice)
        end
    end)
end

function M.capture()
    local query, default
    local _, oq, oname = M.other_at_cursor()
    if oq then
        query, default = oq, oname
    else
        local m = need_value()
        if not m then
            return
        end
        _, query = M.assert_for(m)
        default = M.capture_name(m.path)
    end
    require("hurl.pick").input({ prompt = "Capture as: ", default = default }, function(name)
        if name and name ~= "" then
            insert_into_request("Captures", name .. ": " .. query)
        end
    end)
end

local function b64decode(s)
    if vim.base64 then
        return vim.base64.decode(s)
    end
    return vim.fn.system({ "base64", "-d" }, s)
end

function M.save_body()
    local r = M.s.result
    local resp = r and results.response(r)
    if not resp then
        notify("There's no response body.", vim.log.levels.WARN)
        return
    end
    require("hurl.pick").input({ prompt = "Save body as: ", completion = "file" }, function(path)
        if not path or path == "" then
            return
        end
        path = vim.fn.expand(path)
        local data = resp.bodyBase64 and b64decode(resp.bodyBase64) or (resp.bodyText or "")
        local f, err = io.open(path, "wb")
        if not f then
            notify("Couldn't save: " .. tostring(err), vim.log.levels.ERROR)
            return
        end
        f:write(data)
        f:close()
        notify("Saved " .. #data .. " bytes to " .. path)
    end)
end

--- Opens the body in a new scratch buffer you can edit and save.
function M.open_in_editor()
    local r = M.s.result
    local resp = r and results.response(r)
    local text, ft
    if resp then
        text, ft = M.body_of(resp)
    end
    if not text then
        notify("There's no text body to open.", vim.log.levels.WARN)
        return
    end
    local lines = vim.split(text, "\r?\n")
    if ft == "json" then
        lines = json.format(text) or lines
    end
    vim.cmd("tabnew")
    local buf = vim.api.nvim_get_current_buf()
    vim.bo[buf].buftype = "nofile"
    vim.bo[buf].bufhidden = "wipe"
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
    vim.bo[buf].filetype = ft
    pcall(vim.api.nvim_buf_set_name, buf, string.format("hurl://body/%s:%d", vim.fn.fnamemodify(r.file, ":t"), r.line))
end

--- Runs the shown request again.
function M.rerun()
    local r = M.s.result
    if r then
        results.render_file(r.file)
        local line = r.anchor and require("hurl.anchor").line(r.anchor) or (not r.anchor and r.line) or nil
        if not line then
            return notify("This request changed since it ran: send it from its file.", vim.log.levels.WARN)
        end
        require("hurl.run").execute({ file = r.file, at_line = line, label = "request at line " .. line })
    end
end

M.help = {
    { "<Tab> / <S-Tab>", "next / previous view" },
    { "1 … 7", "Body, Headers, Request, Asserts, Captures, Timings, Log" },
    { "Log: <CR>", "open or close a step; on a change, go to the script line or file that made it" },
    { "Log: o / d", "show the step's response / compare its request as written with what was sent" },
    { "Log: zR / zM", "open / close every step" },
    { "]r / [r", "the next / previous request's result" },
    { "<CR> / gd", "go to the request in its file (on an assert: to its line, or the script's)" },
    { "yp", "copy the JSONPath of the value under the cursor" },
    { "yv", "copy the value under the cursor" },
    { "A", "add an assert: pick from what fits (A<CR>: on a key, it exists; on a value, it equals)" },
    { "C", "capture the value as a variable" },
    { "f / F", "filter the body (JSONPath, or jq) / clear the filter" },
    { "S", "save the body to a file" },
    { "E", "open the body in an editable buffer" },
    { "R", "send the request again" },
    { "D", "compare with an earlier run" },
    { "q", "close" },
}

function M.show_help()
    local lines = {}
    for _, h in ipairs(M.help) do
        table.insert(lines, string.format("  %-16s %s", h[1], h[2]))
    end
    vim.api.nvim_echo({ { table.concat(lines, "\n") } }, false, {})
end

function M.keymaps(buf)
    local function map(lhs, fn, desc)
        vim.keymap.set("n", lhs, fn, { buffer = buf, nowait = true, silent = true, desc = "Hurl: " .. desc })
    end
    map("<Tab>", function()
        M.cycle(1)
    end, "next view")
    map("<S-Tab>", function()
        M.cycle(-1)
    end, "previous view")
    for i, v in ipairs(M.views) do
        map(tostring(i), function()
            M.set_view(v)
        end, titles[v] .. " view")
    end
    map("]r", function()
        for _ = 1, vim.v.count1 do
            M.step(1)
        end
    end, "next request's result")
    map("[r", function()
        for _ = 1, vim.v.count1 do
            M.step(-1)
        end
    end, "previous request's result")
    map("<CR>", M.log_enter, "go to the request, or the assert (in the log: open a step, or what made a change)")
    map("gd", M.log_goto, "go to the request (in the log: to what made a change)")
    map("o", M.log_open, "show the response of the log's step")
    map("d", M.log_diff, "compare the log step's request as written with what was sent")
    map("zR", function()
        M.log_all(true)
    end, "open every step of the log")
    map("zM", function()
        M.log_all(false)
    end, "close every step of the log")
    map("yp", M.copy_path, "copy JSONPath")
    map("yv", M.copy_value, "copy value")
    map("A", M.add_assert, "add assert")
    map("C", M.capture, "capture value")
    map("f", M.filter, "filter the body (JSONPath or jq)")
    map("F", M.clear_filter, "clear the filter")
    map("S", M.save_body, "save body")
    map("E", M.open_in_editor, "open body in editor")
    map("R", M.rerun, "send again")
    map("D", function()
        require("hurl.history").compare(M.s.result)
    end, "compare with an earlier run")
    map("q", M.close, "close")
    map("g?", M.show_help, "help")
end

return M
