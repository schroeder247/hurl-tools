--- Results of runs, by file and request line, and how they show in .hurl buffers: a mark
--- at the end of each request line and failed asserts as diagnostics.
local config = require("hurl.config")

local M = {}

M.ns_marks = vim.api.nvim_create_namespace("hurl.results")
M.ns_diag = vim.api.nvim_create_namespace("hurl.asserts")

---@class hurl.Result
---@field file string absolute path of the .hurl file
---@field index integer
---@field line integer 1-based request line
---@field calls table[] Hurl's calls (request, response, timings); empty when not sent
---@field asserts { line: integer, success: boolean, message?: string, test?: string }[]
---@field captures { name: string, value: any }[]
---@field time integer ms
---@field curl string|nil
---@field skipped string|nil
---@field retries integer|nil
---@field source "run"|"cache"|"history"
---@field at string|nil when it ran (cache and history)
---@field profile string|nil

--- Latest result per file, then per request line.
---@type table<string, table<integer, hurl.Result>>
M.by_file = {}

--- Runs going on now, per file: each covers the requests from line `from` to line `to`.
---@type table<string, { from: integer, to: integer }[]>
M.running = {}

--- Notes a run of a file's requests; call what it returns when the run ends.
function M.start_running(file, from, to)
    local span = { from = from or 0, to = to or math.huge }
    M.running[file] = M.running[file] or {}
    table.insert(M.running[file], span)
    return function()
        M.running[file] = vim.tbl_filter(function(s)
            return s ~= span
        end, M.running[file] or {})
        if #M.running[file] == 0 then
            M.running[file] = nil
        end
    end
end

--- Whether a run going on now covers a line of `file`.
function M.running_lines(file)
    return function(line)
        for _, s in ipairs(M.running[file] or {}) do
            if line >= s.from and line <= s.to then
                return true
            end
        end
        return false
    end
end

local function norm(file)
    return require("hurl.project").real(file)
end

M.norm = norm

--- A result failed: not sent (and not skipped), or an assert failed.
function M.failed(r)
    if r.skipped then
        return false
    end
    if #r.calls == 0 then
        return true
    end
    for _, a in ipairs(r.asserts) do
        if not a.success then
            return true
        end
    end
    return false
end

--- An error status (400 and up) that no HTTP line or assert checks: not a failure, but
--- not a pass either.
function M.unchecked(r)
    local resp = M.response(r)
    return not r.skipped
        and resp ~= nil
        and #r.asserts == 0
        and tonumber(resp.status) ~= nil
        and tonumber(resp.status) >= 400
end

--- The final response of a result (after redirects), or nil.
function M.response(r)
    local call = r.calls[#r.calls]
    return call and call.response
end

--- Adds a run's results for one file. A run of the whole file, or of every request up
--- to a line, also drops older results of requests it didn't reach (it stopped at a
--- failure), so they don't read as this run's.
---@param file string
---@param results hurl.Result[]
---@param ran { at_line?: integer, to_line?: integer }|nil
function M.record(file, results, ran)
    file = norm(file)
    local latest = M.by_file[file] or {}
    if ran and not ran.at_line then
        local upto = ran.to_line or math.huge
        local from = ran.from_line or 0
        for line in pairs(latest) do
            if line >= from and line <= upto then
                latest[line] = nil
            end
        end
    end
    local now = os.time()
    for _, r in ipairs(results) do
        r.file = file
        r.ran_at = r.ran_at or now
        latest[r.line] = r
    end
    M.by_file[file] = latest
    M.render_file(file)
end

function M.get(file, line)
    local t = M.by_file[norm(file)]
    return t and t[line]
end

function M.clear(file)
    if file then
        M.by_file[norm(file)] = nil
        M.render_file(norm(file))
    else
        local files = vim.tbl_keys(M.by_file)
        M.by_file = {}
        for _, f in ipairs(files) do
            M.render_file(f)
        end
    end
end

-- ---------------------------------------------------------------------------
-- Messages
-- ---------------------------------------------------------------------------

--- One line out of Hurl's error block: "Assert status code: actual value is <500>".
function M.short_message(msg)
    if not msg or msg == "" then
        return "failed"
    end
    local lines = vim.split(msg, "\n", { plain = true })
    local title = vim.trim((lines[1] or ""):gsub("^error:%s*", ""))
    local detail, actual, expected
    for _, l in ipairs(lines) do
        local d = l:match("^%s*|%s*%^+%s*(.+)$") or l:match("^%s*|%s+%^+%s*(.+)$")
        if d then
            detail = vim.trim(d)
        end
        -- An assert's two sides: `|   actual:   int <500>` / `|   expected: int <200>`.
        actual = actual or l:match("^%s*|%s+actual:%s+(.+)$")
        expected = expected or l:match("^%s*|%s+expected:%s+(.+)$")
    end
    if title == "Assert status code" and detail then
        -- Hurl says only what came back; the `HTTP 201` it quotes is what was expected.
        local got = detail:match("^actual value is <(%d+)>$")
        for _, l in ipairs(lines) do
            local want = l:match("^%s*%d+%s*|%s*HTTP%S*%s+(%d+)")
            if got and want then
                return "Status is " .. got .. ", expected " .. want
            end
        end
    end
    if actual and expected then
        return title .. ": actual " .. vim.trim(actual) .. ", expected " .. vim.trim(expected)
    end
    if detail and detail ~= "" then
        return title .. ": " .. detail
    end
    return title
end

--- Hurl's error blocks in stderr, as { file, line, col, message }.
function M.parse_stderr(stderr)
    local out = {}
    local block
    local function flush()
        if block and block.file then
            block.message = M.short_message(table.concat(block.lines, "\n"))
            table.insert(out, block)
        end
        block = nil
    end
    for _, l in ipairs(vim.split(stderr or "", "\n", { plain = true })) do
        if l:match("^error:") then
            flush()
            block = { lines = { l } }
        elseif block then
            table.insert(block.lines, l)
            local f, ln, col = l:match("^%s*%-%->%s*(.-):(%d+):(%d+)%s*$")
            if f and not block.file then
                block.file, block.line, block.col = f, tonumber(ln), tonumber(col)
            end
        end
    end
    flush()
    return out
end

-- ---------------------------------------------------------------------------
-- Rendering
-- ---------------------------------------------------------------------------

local function fmt_ms(ms)
    if not ms then
        return ""
    end
    if ms >= 1000 then
        return string.format("%.1f s", ms / 1000)
    end
    return string.format("%d ms", ms)
end
M.fmt_ms = fmt_ms

--- The mark for a result: text and highlight group.
function M.summary(r)
    if r.skipped then
        return "⊘ skipped: " .. r.skipped:gsub("%s*\n%s*", " "), "HurlSkipped"
    end
    local resp = M.response(r)
    if not resp then
        return "✗ no response", "HurlFail"
    end
    local failed = 0
    for _, a in ipairs(r.asserts) do
        if not a.success then
            failed = failed + 1
        end
    end
    local parts = { tostring(resp.status or "?"), fmt_ms(r.time) }
    if r.retries and r.retries > 0 then
        table.insert(parts, r.retries .. (r.retries == 1 and " retry" or " retries"))
    end
    local text = table.concat(parts, " · ")
    if r.source == "cache" or r.source == "history" then
        local at = r.at and require("hurl.history").local_time(r.at)
        text = text .. " · " .. (at and at:match("%d+:%d+") or "earlier")
    end
    if failed > 0 then
        return "✗ " .. text .. " · " .. failed .. (failed == 1 and " assert failed" or " asserts failed"), "HurlFail"
    end
    -- No `HTTP` line checks the status: an error status isn't a pass, nor a failure.
    if #r.asserts == 0 and tonumber(resp.status) and tonumber(resp.status) >= 400 then
        return "● " .. text .. " · no HTTP line checks it", "HurlWarn"
    end
    return "✓ " .. text, "HurlPass"
end

local function buffers_for(file)
    local out = {}
    for _, b in ipairs(vim.api.nvim_list_bufs()) do
        if
            vim.api.nvim_buf_is_loaded(b)
            and vim.api.nvim_buf_get_name(b) ~= ""
            and norm(vim.api.nvim_buf_get_name(b)) == file
        then
            table.insert(out, b)
        end
    end
    return out
end

--- Extra diagnostics for a file that aren't asserts (parse and connection errors).
M.errors = {}

--- Shows a file's results in its buffers.
function M.render_file(file)
    for _, b in ipairs(buffers_for(file)) do
        M.render(b)
    end
    require("hurl.scripts").render()
end

M.ns_anchor = vim.api.nvim_create_namespace("hurl.anchors")

--- Results follow their request when lines are added or removed above it: each result
--- has an invisible mark on its request line in every buffer showing the file.
function M.follow_edits(buf, file)
    local t = M.by_file[file]
    if not t then
        return
    end
    local count = vim.api.nvim_buf_line_count(buf)
    local moved = {}
    for line, r in pairs(t) do
        r.anchors = r.anchors or {}
        local id = r.anchors[buf]
        local now = line
        if id then
            local pos = vim.api.nvim_buf_get_extmark_by_id(buf, M.ns_anchor, id, {})
            if pos and pos[1] then
                now = pos[1] + 1
            end
        elseif line <= count then
            r.anchors[buf] = vim.api.nvim_buf_set_extmark(buf, M.ns_anchor, line - 1, 0, {})
        end
        if now ~= line then
            local delta = now - line
            r.line = now
            for _, a in ipairs(r.asserts) do
                if a.line then
                    a.line = a.line + delta
                end
            end
        end
        table.insert(moved, r)
    end
    local fresh = {}
    for _, r in ipairs(moved) do
        fresh[r.line] = r
    end
    M.by_file[file] = fresh
end

function M.render(buf)
    if buf == 0 then
        buf = vim.api.nvim_get_current_buf()
    end
    if not vim.api.nvim_buf_is_valid(buf) then
        return
    end
    local file = norm(vim.api.nvim_buf_get_name(buf))
    M.follow_edits(buf, file)
    vim.api.nvim_buf_clear_namespace(buf, M.ns_marks, 0, -1)
    local count = vim.api.nvim_buf_line_count(buf)
    local opts = config.options.results
    local diags = {}
    local results = M.by_file[file] or {}
    local running = M.running_lines(file)
    local lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
    local entries = require("hurl.project").entries(lines)
    local skipped = {}
    for _, e in ipairs(entries) do
        local r = results[e.line]
        local text, hl
        local runs = running(e.line)
        if runs then
            text, hl = "⋯ running", "HurlRunning"
        elseif r then
            text, hl = M.summary(r)
        end
        if text and opts.virtual_text and e.line <= count then
            vim.api.nvim_buf_set_extmark(buf, M.ns_marks, e.line - 1, 0, {
                virt_text = { { "  " .. text, hl } },
                virt_text_pos = "eol",
                hl_mode = "combine",
                priority = 50,
            })
        end
        if r and r.skipped then
            -- A hook skipped this request: what failed is not an error any more.
            table.insert(skipped, { e.line, e.end_line or e.line })
        end
        if r and not r.skipped and opts.diagnostics and not runs then
            local seen = {}
            for _, a in ipairs(r.asserts) do
                if
                    not a.success
                    and a.line
                    and a.line >= 1
                    and a.line <= count
                    and not seen[a.line .. (a.message or "")]
                then
                    seen[a.line .. (a.message or "")] = true
                    table.insert(diags, {
                        lnum = a.line - 1,
                        col = 0,
                        end_col = #(lines[a.line] or ""),
                        severity = vim.diagnostic.severity.ERROR,
                        source = "hurl",
                        message = a.test and ("test " .. a.test .. ": " .. M.short_message(a.message))
                            or M.short_message(a.message),
                        user_data = { full = a.message },
                    })
                end
            end
        end
    end
    for _, err in ipairs(M.errors[file] or {}) do
        local in_skipped = false
        for _, range in ipairs(skipped) do
            if err.line and err.line >= range[1] and err.line <= range[2] then
                in_skipped = true
            end
        end
        if err.line and err.line >= 1 and err.line <= count and not in_skipped then
            table.insert(diags, {
                lnum = err.line - 1,
                col = math.max((err.col or 1) - 1, 0),
                severity = vim.diagnostic.severity.ERROR,
                source = "hurl",
                message = err.message,
            })
        end
    end
    vim.diagnostic.set(M.ns_diag, buf, diags)
end

-- ---------------------------------------------------------------------------
-- From hurl-tools run --json, .hurl/cache and .hurl/history
-- ---------------------------------------------------------------------------

--- Results of one file from `hurl-tools run --json`'s `files[]` item.
function M.from_run(file_doc)
    local out = {}
    for _, e in ipairs(file_doc.entries or {}) do
        table.insert(out, {
            index = e.index,
            line = e.line,
            calls = e.calls or {},
            asserts = e.asserts or {},
            captures = e.captures or {},
            time = e.time,
            curl = e.curl_cmd,
            hooks = e.hooks,
            skipped = e.skipped,
            retries = e.retries,
            source = "run",
        })
    end
    return out
end

--- Each request's text, by its line: what a result was the answer to.
---@param lines string[]
---@return table<integer, string>
function M.texts(lines)
    local out = {}
    for _, e in ipairs(require("hurl.project").entries(lines)) do
        out[e.line] = table.concat(vim.list_slice(lines, e.line, e.end_line), "\n")
    end
    return out
end

--- A failed assert for the quickfix list: on the script's line when a hook reports it.
function M.quickfix_item(r, a)
    local at = require("hurl.scripts").where(r, a)
    if at then
        return {
            filename = at.file,
            lnum = at.line,
            col = at.col,
            type = "E",
            text = at.text .. " (" .. vim.fs.basename(r.file) .. ":" .. r.line .. ")",
        }
    end
    return {
        filename = r.file,
        lnum = a.line or r.line,
        type = "E",
        text = (a.test and ("test " .. a.test .. ": ") or "") .. M.short_message(a.message),
    }
end

--- One result per request that Hurl retried (`retry: 10`, as polling does): each try is an
--- entry of its own in the run's JSON, and only the last one says how the request went.
--- Requests with `repeat:` keep every result: there each one counts. `lines` is the file.
---@param rs hurl.Result[]
---@param lines string[]
function M.settle(rs, lines)
    local repeats = {}
    for _, e in ipairs(require("hurl.project").entries(lines)) do
        for i = e.line, e.end_line do
            repeats[e.line] = repeats[e.line] or (lines[i] or ""):match("^%s*repeat%s*:") ~= nil
        end
    end
    local out = {}
    for _, r in ipairs(rs) do
        local before = out[#out]
        if
            before
            and before.index == r.index
            and before.line == r.line
            and M.failed(before)
            and not repeats[r.line]
        then
            r.retries = (r.retries or 0) + (before.retries or 0) + 1
            out[#out] = r
        else
            table.insert(out, r)
        end
    end
    return out
end

--- A stored entry (.hurl/cache or .hurl/history) as a result. `body_of(ref)` reads a
--- body that is stored on its own.
function M.from_stored(e, source, at, body_of)
    local method, url = (e.request or ""):match("^(%S+)%s+(.*)$")
    local resp = e.response or {}
    local body = resp.body
    if body == nil and resp.body_ref and body_of then
        body = body_of(resp.body_ref)
    end
    if body ~= nil and type(body) ~= "string" then
        body = require("hurl.json").text(body)
    end
    local calls = {}
    if e.status ~= nil and e.status ~= vim.NIL then
        calls = {
            {
                request = {
                    method = method or "",
                    url = url or "",
                    headers = (type(e.sent) == "table" and e.sent.headers) or {},
                },
                response = {
                    http_version = "",
                    status = e.status,
                    headers = resp.headers or {},
                    bodyText = body,
                    content_type = resp.content_type,
                },
                timings = {},
            },
        }
    end
    return {
        index = e.index,
        line = e.line,
        calls = calls,
        asserts = e.asserts or {},
        captures = e.captures or {},
        time = e.time_ms,
        source = source,
        at = at or e.finished_at,
        name = e.name,
        skipped = type(e.skipped) == "string" and e.skipped or nil,
        curl = type(e.curl) == "string" and e.curl or nil,
    }
end

--- Where a file's cache is: `<root>/.hurl/cache/<path from root>.json`.
function M.cache_path(root, file)
    local rel = norm(file):sub(#norm(root) + 2)
    return vim.fs.joinpath(root, ".hurl", "cache", rel .. ".json")
end

local function read_json(path)
    local f = io.open(path, "r")
    if not f then
        return nil
    end
    local text = f:read("*a")
    f:close()
    local json = require("hurl.json")
    local ok, data = pcall(json.decode, json.keep_bodies(text), { luanil = { object = true, array = true } })
    return ok and data or nil
end
M.read_json = read_json

--- Shows the results a run outside Neovim left in .hurl/cache/ for a file, unless this
--- session already has newer ones.
function M.load_cache(file)
    if not config.options.results.from_cache then
        return
    end
    local project = require("hurl.project")
    file = norm(file)
    local root = project.root(file)
    if not project.has_project(root) then
        return
    end
    local path = M.cache_path(root, file)
    local st = (vim.uv or vim.loop).fs_stat(path)
    if not st then
        return
    end
    local mtime = st.mtime.sec + (st.mtime.nsec or 0) / 1e9
    if (M.cache_seen[file] or -1) >= mtime then
        return
    end
    M.cache_seen[file] = mtime
    -- This session's own runs write the cache too; their results are already here.
    if M.own_run_wrote(root, mtime) then
        return
    end
    -- The cache's lines are the saved file's: with unsaved edits they point elsewhere.
    for _, b in ipairs(buffers_for(file)) do
        if vim.bo[b].modified then
            M.cache_seen[file] = nil
            return
        end
    end
    local doc = read_json(path)
    if not doc or type(doc.entries) ~= "table" then
        return
    end
    local latest = M.by_file[file] or {}
    for _, e in ipairs(doc.entries) do
        local existing = latest[e.line]
        if not existing or existing.source ~= "run" or mtime > (existing.ran_at or 0) + 1 then
            for _, b in ipairs(buffers_for(file)) do
                if existing and existing.anchors and existing.anchors[b] then
                    pcall(vim.api.nvim_buf_del_extmark, b, M.ns_anchor, existing.anchors[b])
                end
            end
            latest[e.line] = M.from_stored(e, "cache", doc.timestamp or e.finished_at)
            latest[e.line].file = file
        end
    end
    M.by_file[file] = latest
    M.render_file(file)
end

--- When each file's cache was last read (mtime seconds).
M.cache_seen = {}

--- This session's runs per project folder: how many run now, and when recent ones ran.
M.own_runs = {}

--- Notes a run in `root`; call what it returns when the run ends.
function M.own_run_started(root)
    local s = M.own_runs[root] or { active = 0, spans = {} }
    M.own_runs[root] = s
    s.active = s.active + 1
    local function now()
        local sec, usec = (vim.uv or vim.loop).gettimeofday()
        return sec + usec / 1e6
    end
    local start = now()
    local ended = false
    return function()
        if ended then
            return
        end
        ended = true
        s.active = s.active - 1
        table.insert(s.spans, { start - 0.5, now() + 0.5 })
        while #s.spans > 20 do
            table.remove(s.spans, 1)
        end
    end
end

--- Whether a cache file written at `mtime` may be this session's own run's.
function M.own_run_wrote(root, mtime)
    local s = M.own_runs[root]
    if not s then
        return false
    end
    if s.active > 0 then
        return true
    end
    for _, span in ipairs(s.spans) do
        if mtime >= span[1] and mtime <= span[2] then
            return true
        end
    end
    return false
end

return M
