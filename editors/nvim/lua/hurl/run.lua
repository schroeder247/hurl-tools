--- Running requests: `hurl-tools run --json` in the project folder, with the project's
--- profile and this session's secrets, and the results shown where they belong.
local anchor = require("hurl.anchor")
local config = require("hurl.config")
local project = require("hurl.project")
local results = require("hurl.results")
local state = require("hurl.state")
local tool = require("hurl.tool")

local M = {}

local uv = vim.uv or vim.loop

--- Runs going on now: { obj, label, file }.
M.active = {}
--- The last run's request, for :Hurl rerun.
M.last = nil
--- The last run's stderr (Hurl's own report), for :Hurl log.
M.last_log = ""

local function notify(msg, level)
    vim.notify(msg, level or vim.log.levels.INFO, { title = "Hurl" })
end

--- Asks for the project's required secrets that aren't set yet, one after another, then
--- calls `done(ok)`. With `files`, only for secrets that a run of them can use.
---
--- One project asks at a time: a second popup would close the first.
local waiting
function M.ensure_secrets(root, done, files)
    if waiting then
        table.insert(waiting, function()
            M.ensure_secrets(root, done, files)
        end)
        return
    end
    waiting = {}
    local answered = done
    done = function(ok)
        local queue = waiting or {}
        waiting = nil
        answered(ok)
        for _, next_one in ipairs(queue) do
            next_one()
        end
    end
    if not config.options.prompt_secrets then
        return done(true)
    end
    local missing = {}
    for _, name in ipairs(project.required_secrets(root)) do
        if not state.has_secret(root, name) and (not files or project.secret_used(root, name, files)) then
            table.insert(missing, name)
        end
    end
    local function ask(i)
        if i > #missing then
            return done(true)
        end
        require("hurl.pick").input(
            { prompt = "Hurl secret " .. missing[i] .. " (this session only): ", secret = true },
            function(value)
                if value == nil or value == "" then
                    notify(
                        "Run cancelled: secret " .. missing[i] .. " isn't set (:Hurl secret set " .. missing[i] .. ").",
                        vim.log.levels.WARN
                    )
                    return done(false)
                end
                state.set_secret(root, missing[i], value)
                ask(i + 1)
            end
        )
    end
    ask(1)
end

--- Saves secrets a hook set (`secrets.set()`) for this session.
local function take_hook_secrets(root, path)
    local f = io.open(path, "r")
    if not f then
        return
    end
    local text = f:read("*a")
    f:close()
    os.remove(path)
    for _, l in ipairs(vim.split(text, "\n", { trimempty = true })) do
        local ok, rec = pcall(vim.json.decode, l)
        if ok and type(rec) == "table" and rec.name and rec.value then
            state.set_secret(root, rec.name, rec.value)
        end
    end
end

--- The JSON document on the last line of stdout (anything before it isn't ours).
function M.parse_output(stdout)
    local last
    for l in stdout:gmatch("[^\n]+") do
        if vim.trim(l) ~= "" then
            last = l
        end
    end
    if not last then
        return nil
    end
    local ok, doc = pcall(require("hurl.json").decode, last, { luanil = { object = true, array = true } })
    if ok and type(doc) == "table" then
        return doc
    end
end

local spinner_timer
--- Fires `User <pattern>` for other plugins and your config (`:help hurl-events`).
local function emit(pattern, data)
    pcall(vim.api.nvim_exec_autocmds, "User", { pattern = pattern, modeline = false, data = data })
end

local function redraw_status()
    pcall(vim.cmd, "redrawstatus")
end

---@class hurl.RunRequest
---@field file string|nil one .hurl file
---@field files string[]|nil several files (a folder)
---@field root string|nil project folder (a workspace run without files)
---@field at_line integer|nil run only the request at this line
---@field to_line integer|nil run every request up to this line
---@field from_line integer|nil run every request from this line (to the end, or to to_line)
---@field profile string|nil defaults to the project's profile
---@field label string|nil what the notification calls it
---@field anchors table<integer, hurl.Anchor>|nil the file's requests when it ran, by line
---@field folder string|nil the folder this run is part of (:Hurl run-folder)
---@field batch { items: table[], id?: integer }|nil the quickfix list runs of one folder share
---@field show integer|false|nil request line to open in the response window

--- Runs requests and records the results.
---@param req hurl.RunRequest
---@param on_done fun(doc: table|nil, code: integer)|nil
function M.execute(req, on_done)
    local file = req.file and results.norm(req.file)
    local root = req.root or project.root(file or req.files[1])
    local profile = req.profile
    if profile == nil then
        profile = state.profile(root)
    end
    if file and not project.buffer(file) and vim.fn.filereadable(file) == 0 then
        return notify("There's no file " .. vim.fn.fnamemodify(file, ":~:."), vim.log.levels.ERROR)
    end
    for _, f in ipairs(file and { file } or req.files or {}) do
        if not project.save(f) then
            return
        end
    end
    -- What is on screen is what runs: hook scripts, .env files and helpers too.
    if not project.save_support(root) then
        return
    end
    req.anchors = file and anchor.of_file(file) or nil
    req.source = file and vim.fn.readfile(file) or nil
    M.ensure_secrets(root, function(ok)
        if not ok then
            return
        end
        local args = { "run", "--json", "--cache-captures", "--no-color" }
        if profile and profile ~= "" then
            vim.list_extend(args, { "--profile", profile })
        end
        if req.at_line then
            vim.list_extend(args, { "--at-line", tostring(req.at_line) })
        else
            if req.from_line then
                vim.list_extend(args, { "--from-line", tostring(req.from_line) })
            end
            if req.to_line then
                vim.list_extend(args, { "--to-line", tostring(req.to_line) })
            end
        end
        local vars = state.variables(root)
        local names = vim.tbl_keys(vars)
        table.sort(names)
        for _, n in ipairs(names) do
            vim.list_extend(args, { "--variable", n .. "=" .. vars[n] })
        end
        if file then
            table.insert(args, file)
        end
        for _, f in ipairs(req.files or {}) do
            table.insert(args, results.norm(f))
        end

        local secrets_out = vim.fs.joinpath(
            vim.fn.stdpath("run") or uv.os_tmpdir(),
            string.format("hurl-secrets-%d-%d.jsonl", vim.fn.getpid(), uv.hrtime())
        )
        local env = state.env(root)
        env.HURL_TOOLS_SECRETS_OUT = secrets_out
        if req.folder then
            -- A folder starts without saved captures and cookies, as in a terminal and in CI.
            env.HURL_TOOLS_WHOLE_RUN = "1"
        end

        -- Marks: "running" on the requests this run sends.
        local unmark = function() end
        if file then
            unmark = results.start_running(file, req.at_line or req.from_line, req.at_line or req.to_line)
            results.render_file(file)
        end

        emit("HurlRunPre", { file = file, files = req.files, root = root, profile = profile, label = req.label })
        local run = { label = req.label or "Hurl run", file = file, root = root }
        local ended = results.own_run_started(root)
        local log_title = req.label or (file and "" or "Hurl run")
        if file then
            local tail = vim.fn.fnamemodify(file, ":t")
            log_title = log_title == tail and tail or vim.trim(tail .. "  " .. log_title)
        end
        local feed, log_done = require("hurl.log").start(log_title, profile and ("profile " .. profile) or nil)
        local started = uv.hrtime()
        run.obj = tool.run(args, { cwd = root, env = env, on_stderr = feed }, function(res)
            ended()
            local function close_log()
                log_done(
                    (run.cancelled and "stopped" or ("exit " .. tostring(res.code)))
                        .. string.format(" · %d ms", math.floor((uv.hrtime() - started) / 1e6))
                )
            end
            for i, r in ipairs(M.active) do
                if r == run then
                    table.remove(M.active, i)
                    break
                end
            end
            unmark()
            if #M.active == 0 and spinner_timer then
                spinner_timer:stop()
                spinner_timer:close()
                spinner_timer = nil
            end
            redraw_status()
            take_hook_secrets(root, secrets_out)
            if run.cancelled then
                close_log()
                if file then
                    results.render_file(file)
                end
                emit(
                    "HurlRunPost",
                    { file = file, files = req.files, root = root, profile = profile, cancelled = true }
                )
                return
            end
            log_done()
            M.finish(req, root, profile, res, on_done)
            close_log()
        end)
        if not run.obj then
            ended()
            unmark()
            if file then
                results.render_file(file)
            end
            return
        end
        table.insert(M.active, run)
        if not spinner_timer then
            spinner_timer = uv.new_timer()
            spinner_timer:start(100, 100, vim.schedule_wrap(redraw_status))
        end
        M.last = vim.tbl_extend("force", {}, req)
        M.last.batch = nil
        M.last.profile = nil
    end, file and { file } or req.files)
end

-- Quitting Neovim stops its runs: nothing should go on sending requests unseen.
vim.api.nvim_create_autocmd("VimLeavePre", {
    group = vim.api.nvim_create_augroup("hurl.run", { clear = true }),
    callback = function()
        for _, r in ipairs(M.active) do
            r.cancelled = true
            pcall(function()
                r.obj:kill(15)
            end)
        end
    end,
})

--- Stops every run that is going on.
function M.cancel()
    if #M.active == 0 then
        notify("Nothing is running.")
        return
    end
    for _, r in ipairs(M.active) do
        r.cancelled = true
        pcall(function()
            r.obj:kill(15)
        end)
    end
    notify("Stopped " .. #M.active .. (#M.active == 1 and " run." or " runs."))
end

--- Turns a finished run into results, marks, diagnostics, a quickfix list and the
--- response window.
function M.finish(req, root, profile, res, on_done)
    M.last_log = res.stderr
    -- Lines added or removed while it ran: results go to where their request is now.
    local moved = {}
    for line, a in pairs(req.anchors or {}) do
        moved[line] = require("hurl.anchor").line(a) or false
    end
    --- Where a line of the file that ran is now; false when its request is gone.
    local function now(line)
        local from
        for l in pairs(moved) do
            if l <= line and (not from or l > from) then
                from = l
            end
        end
        if not from then
            return line
        end
        return moved[from] and moved[from] + line - from
    end
    local doc = M.parse_output(res.stdout)
    local stderr = res.stderr or ""

    -- Hurl's own errors (parse errors, connection errors) as diagnostics, per file.
    local errors = results.parse_stderr(stderr)
    local touched = {}
    if req.file then
        touched[results.norm(req.file)] = true
    end
    for _, f in ipairs(req.files or {}) do
        touched[results.norm(f)] = true
    end
    for f in pairs(touched) do
        results.errors[f] = {}
    end
    local by_file_errors = {}
    for _, err in ipairs(errors) do
        -- Syntax errors are the language server's to show, as you type.
        if err.message:match("^Parsing") and require("hurl.config").options.lsp then
            goto next_error
        end
        local path = err.file
        if not path:match("^/") and not path:match("^%a:[/\\]") then
            path = vim.fs.joinpath(root, path)
        end
        path = results.norm(path)
        by_file_errors[path] = by_file_errors[path] or {}
        if req.file and path == results.norm(req.file) then
            err.line = now(err.line)
        end
        if err.line then
            table.insert(by_file_errors[path], err)
        end
        ::next_error::
    end

    local qf = {}
    local all = {}
    for _, fdoc in ipairs(doc and doc.files or {}) do
        local path = fdoc.filename
        if not path:match("^/") and not path:match("^%a:[/\\]") then
            path = vim.fs.joinpath(root, path)
        end
        path = results.norm(path)
        touched[path] = true
        results.errors[path] = {}
        local rs = results.from_run(fdoc)
        if fdoc.log then
            require("hurl.runlog").build(path, root, fdoc.log, rs)
        end
        local source_lines = req.source
        if not source_lines then
            local read, on_disk = pcall(vim.fn.readfile, path)
            source_lines = read and on_disk or {}
        end
        rs = results.settle(rs, source_lines)
        local here = {}
        local ran = results.texts(source_lines)
        for _, r in ipairs(rs) do
            r.profile = profile
            r.text = ran[r.line]
            r.file = path
            r.anchor = (req.anchors or {})[r.line]
            local line = r.anchor and now(r.line) or (not r.anchor and r.line)
            if line then
                for _, a in ipairs(r.asserts) do
                    a.line = a.line and a.line + line - r.line
                end
                r.line = line
                table.insert(here, r)
            end
        end
        results.record(path, here, {
            at_line = req.at_line,
            to_line = req.to_line and (now(req.to_line) or req.to_line),
            from_line = req.from_line and (now(req.from_line) or req.from_line),
        })
        for _, r in ipairs(rs) do
            table.insert(all, r)
            if results.failed(r) then
                local msg
                for _, a in ipairs(r.asserts) do
                    if not a.success then
                        table.insert(qf, results.quickfix_item(r, a))
                        msg = true
                    end
                end
                if not msg then
                    table.insert(qf, { filename = path, lnum = r.line, text = "no response", type = "E" })
                end
            end
        end
    end
    -- Errors that aren't a failed assert (asserts are in the results already).
    for path, errs in pairs(by_file_errors) do
        local keep = {}
        for _, err in ipairs(errs) do
            local is_assert = false
            local rs = results.by_file[path] or {}
            for _, r in pairs(rs) do
                for _, a in ipairs(r.asserts) do
                    if not a.success and a.line == err.line then
                        is_assert = true
                    end
                end
            end
            if not is_assert then
                table.insert(keep, err)
                -- A helper's failure is in the list already, with the row that ran it.
                local listed = false
                for _, item in ipairs(qf) do
                    listed = listed or (item.lnum == err.line and results.norm(item.filename) == path)
                end
                if not listed then
                    table.insert(
                        qf,
                        { filename = path, lnum = err.line, col = err.col, text = err.message, type = "E" }
                    )
                end
            end
        end
        results.errors[path] = keep
        touched[path] = true
    end
    for f in pairs(touched) do
        results.render_file(f)
    end

    -- Tell the user how it went.
    local n, failed, skipped, unchecked = #all, 0, 0, 0
    for _, r in ipairs(all) do
        if r.skipped then
            skipped = skipped + 1
        elseif results.failed(r) then
            failed = failed + 1
        elseif results.unchecked(r) then
            unchecked = unchecked + 1
        end
    end
    local code = doc and doc.exitCode or res.code
    local log_note
    local auth = stderr:match("auth: (not signed in[^\n]-)%. Sign in")
    if not doc then
        local first = vim.trim(stderr):match("[^\n]+") or ("hurl-tools exited with " .. tostring(res.code))
        notify(first .. "\n(:Hurl log shows the whole output)", vim.log.levels.ERROR)
    elseif n == 0 then
        local first = (errors[1] and errors[1].message) or vim.trim(stderr):match("[^\n]+") or "No requests ran."
        if code == 0 and first:find("No entry have been executed", 1, true) then
            first = req.at_line and "Not sent: this request has `skip: true`."
                or "Nothing to send: every request is skipped."
        end
        notify(first, code == 0 and vim.log.levels.INFO or vim.log.levels.ERROR)
    else
        local what = n == 1 and "1 request" or (n .. " requests")
        local msg
        if failed > 0 then
            msg = string.format("%s: %d failed", what, failed)
        elseif unchecked > 0 then
            msg = string.format("%s: %d answered with an error status that no HTTP line checks", what, unchecked)
        else
            msg = what .. ", all passed"
        end
        if skipped > 0 then
            msg = msg .. string.format(" (%d skipped)", skipped)
        end
        -- A file stops at its first failure (unless "continueOnError"): say what didn't run.
        local not_run = 0
        if req.file and not req.at_line and failed > 0 then
            local ok_read, lines = pcall(vim.fn.readfile, req.file)
            local total = 0
            for _, e in ipairs(ok_read and project.entries(lines) or {}) do
                local after_from = not req.from_line or e.end_line >= req.from_line
                local before_to = not req.to_line or e.line <= req.to_line
                if after_from and before_to then
                    total = total + 1
                end
            end
            not_run = math.max(total - n, 0)
        end
        if not_run > 0 then
            msg = msg .. string.format('; %d after the failure didn\'t run ("continueOnError" runs them)', not_run)
        end
        if profile then
            msg = msg .. " · profile " .. profile
        end
        notify(msg, failed > 0 and vim.log.levels.WARN or vim.log.levels.INFO)
        log_note = msg
    end
    if auth then
        notify("Hurl: " .. auth .. ". Sign in with :Hurl auth login", vim.log.levels.WARN)
    end

    require("hurl.log").results(all)
    if log_note then
        require("hurl.log").note(log_note)
    end

    -- Quickfix: for runs of more than one file, or when asked.
    if not req.file then
        -- A folder of several projects is several runs, with one list.
        local batch = req.batch or { items = {} }
        vim.list_extend(batch.items, qf)
        local list = { title = "Hurl: " .. (req.label or "run"), items = batch.items }
        if batch.id and vim.fn.getqflist({ id = batch.id }).id == batch.id then
            list.id = batch.id
            vim.fn.setqflist({}, "r", list)
        else
            vim.fn.setqflist({}, " ", list)
            batch.id = vim.fn.getqflist({ id = 0 }).id
        end
        if #qf > 0 then
            vim.cmd("botright copen")
            vim.cmd("wincmd p")
        end
    end

    -- The response window.
    if req.file and config.options.response.open_on_run and req.show ~= false and #all > 0 then
        local pick
        if req.at_line then
            pick = all[#all]
        else
            for _, r in ipairs(all) do
                if results.failed(r) then
                    pick = r
                    break
                end
            end
            pick = pick or all[#all]
        end
        require("hurl.response").show(pick)
    elseif require("hurl.response").is_open() and #all > 0 then
        require("hurl.response").refresh()
    end
    emit("HurlRunPost", {
        file = req.file,
        files = req.files,
        root = root,
        profile = profile,
        exit_code = code,
        requests = n,
        failed = failed,
        skipped = skipped,
        results = all,
    })
    if on_done then
        on_done(doc, code)
    end
end

-- ---------------------------------------------------------------------------
-- What the commands run
-- ---------------------------------------------------------------------------

local function current()
    local buf = vim.api.nvim_get_current_buf()
    local file = vim.api.nvim_buf_get_name(buf)
    if vim.bo[buf].filetype ~= "hurl" or file == "" then
        notify("Open a .hurl file first.", vim.log.levels.WARN)
        return nil
    end
    local lines = vim.api.nvim_buf_get_lines(buf, 0, -1, false)
    return buf, file, lines
end

--- The request under the cursor (line 1-based), or nil with a message.
function M.request_at_cursor()
    local buf, file, lines = current()
    if not buf then
        return nil
    end
    local line = vim.api.nvim_win_get_cursor(0)[1]
    local entries = project.entries(lines)
    local e = project.entry_at(entries, lines, line)
    if not e then
        notify("There's no request at the cursor.", vim.log.levels.WARN)
        return nil
    end
    return file, e
end

--- In a hook script, sending means trying the script: the last run again, when it was of
--- the script's project, else the first request that names the script.
--- Returns false when the current buffer isn't a script.
local function send_for_script()
    local path = project.real(vim.api.nvim_buf_get_name(0))
    local root, name = path:match("^(.*)/%.hurl/scripts/(.+)$")
    if not root then
        return false
    end
    local last = M.last and (M.last.file or (M.last.files or {})[1] or M.last.root)
    if last and vim.tbl_contains(vim.tbl_map(project.real, project.levels(project.root(last))), root) then
        M.rerun()
        return true
    end
    for _, file in ipairs(require("hurl.nav").project_files(root)) do
        local buf = project.buffer(file)
        local lines = buf and vim.api.nvim_buf_get_lines(buf, 0, -1, false) or vim.fn.readfile(file)
        for i, l in ipairs(lines) do
            if l:match("^%s*#%s*@%a+%s+(%S+)") == name then
                local e = project.entry_at(project.entries(lines), lines, i)
                if e then
                    M.execute({ file = file, at_line = e.line, label = project.label(e) })
                    return true
                end
            end
        end
    end
    notify("No request names " .. name .. ": add `# @after " .. name .. "` above one.", vim.log.levels.WARN)
    return true
end

function M.send(line)
    if not line and vim.bo.filetype ~= "hurl" and send_for_script() then
        return
    end
    local file, e
    if line then
        local buf, lines
        buf, file, lines = current()
        if not buf then
            return
        end
        e = project.entry_at(project.entries(lines), lines, line)
        if not e then
            return notify("There's no request on line " .. line .. ".", vim.log.levels.WARN)
        end
    else
        file, e = M.request_at_cursor()
    end
    if not e then
        return
    end
    M.execute({ file = file, at_line = e.line, label = project.label(e) })
end

function M.run_to()
    local file, e = M.request_at_cursor()
    if not e then
        return
    end
    M.execute({ file = file, to_line = e.line, label = "up to " .. project.label(e) })
end

--- Runs from the request under the cursor to the end of the file.
function M.run_from()
    local file, e = M.request_at_cursor()
    if not e then
        return
    end
    M.execute({ file = file, from_line = e.line, label = "from " .. project.label(e) })
end

--- Runs every request a range of lines touches (a visual selection).
function M.run_range(line1, line2)
    local buf, file, lines = current()
    if not buf then
        return
    end
    local entries = project.entries(lines)
    local first = project.entry_at(entries, lines, line1)
    local last = project.entry_at(entries, lines, line2)
    if not first then
        -- The range starts above the first request: start at the first one in the range.
        for _, e in ipairs(entries) do
            if e.line >= line1 and e.line <= line2 then
                first = e
                break
            end
        end
    end
    if not first or not last then
        notify("There's no request in those lines.", vim.log.levels.WARN)
        return
    end
    if first.line == last.line then
        return M.execute({ file = file, at_line = first.line, label = project.label(first) })
    end
    M.execute({
        file = file,
        from_line = first.line,
        to_line = last.line,
        label = project.label(first) .. " … " .. project.label(last),
    })
end

--- Watch mode: runs a file each time it is saved, until turned off.
M.watching = {}

function M.watch(buf)
    buf = (buf == nil or buf == 0) and vim.api.nvim_get_current_buf() or buf
    local file = vim.api.nvim_buf_get_name(buf)
    if vim.bo[buf].filetype ~= "hurl" or file == "" then
        notify("Open a .hurl file first.", vim.log.levels.WARN)
        return
    end
    if M.watching[buf] then
        pcall(vim.api.nvim_del_autocmd, M.watching[buf])
        M.watching[buf] = nil
        notify("Stopped watching " .. vim.fn.fnamemodify(file, ":t"))
    else
        vim.api.nvim_create_autocmd("BufWipeout", {
            buffer = buf,
            once = true,
            callback = function()
                pcall(vim.api.nvim_del_autocmd, M.watching[buf])
                M.watching[buf] = nil
            end,
        })
        local pending = 0
        local levels = vim.tbl_map(project.real, project.levels(project.root(file)))
        M.watching[buf] = vim.api.nvim_create_autocmd("BufWritePost", {
            desc = "Hurl: run the file when it, or a script, .env or helper it can use, is saved",
            callback = function(ev)
                local saved = vim.api.nvim_buf_get_name(ev.buf)
                if ev.buf ~= buf and not (saved ~= "" and project.supports(project.real(saved), levels)) then
                    return
                end
                -- `:wa` saves several of them: one run.
                pending = pending + 1
                local mine = pending
                vim.defer_fn(function()
                    if mine == pending and M.watching[buf] and vim.api.nvim_buf_is_valid(buf) then
                        M.execute({ file = vim.api.nvim_buf_get_name(buf), label = vim.fn.fnamemodify(file, ":t") })
                    end
                end, 30)
            end,
        })
        notify(
            "Watching "
                .. vim.fn.fnamemodify(file, ":t")
                .. ": saving it, or a script or .env file of the project, runs it (:Hurl watch again stops)."
        )
    end
    pcall(vim.cmd, "redrawstatus")
end

function M.run_file(file, profile)
    if not file then
        local buf
        buf, file = current()
        if not buf then
            return
        end
    end
    M.execute({ file = file, profile = profile, label = vim.fn.fnamemodify(file, ":t") })
end

--- Every .hurl file in a folder (and below), each with its own project.
function M.run_folder(dir)
    dir = vim.fs.normalize(vim.fn.fnamemodify(dir ~= nil and dir ~= "" and dir or vim.fn.getcwd(), ":p"))
    local files = vim.fs.find(function(name)
        return name:match("%.hurl$") ~= nil
    end, { path = dir, type = "file", limit = math.huge })
    local helpers = 0
    files = vim.tbl_filter(function(f)
        if f:find("/%.hurl/") or f:find("/node_modules/") then
            return false
        end
        -- Helper files (`_name.hurl`, `# @library`) are for hurl.run(), not runs of their own.
        if project.is_library(f) then
            helpers = helpers + 1
            return false
        end
        return true
    end, files)
    if #files == 0 then
        notify(
            "No .hurl files to run in " .. dir .. (helpers > 0 and (" (" .. helpers .. " helper files left out)") or ""),
            vim.log.levels.WARN
        )
        return
    end
    table.sort(files)
    -- One run per project, so each uses its own settings.
    local by_root, order = {}, {}
    for _, f in ipairs(files) do
        local r = project.root(f)
        if not by_root[r] then
            by_root[r] = {}
            table.insert(order, r)
        end
        table.insert(by_root[r], f)
    end
    local batch = { items = {} }
    for _, r in ipairs(order) do
        M.execute({ files = by_root[r], root = r, folder = dir, batch = batch, label = vim.fn.fnamemodify(dir, ":~") })
    end
end

--- Every file the project's `files.patterns` names (as `hurl-tools run` in a terminal).
function M.run_project(root)
    if not root then
        root = project.current_root()
    end
    if not project.has_project(root) then
        return M.run_folder(root)
    end
    M.execute({ root = root, label = vim.fn.fnamemodify(root, ":~") })
end

--- Runs the project's files whose last results have a failure. Whole files: a request can
--- need what the ones before it captured.
function M.rerun_failed()
    local last = M.last and (M.last.root or M.last.file or (M.last.files or {})[1])
    local root = last and project.root(last) or project.current_root()
    local files = {}
    for _, f in ipairs(require("hurl.nav").project_files(root)) do
        pcall(results.load_cache, results.norm(f))
        for _, r in pairs(not project.is_library(f) and results.by_file[results.norm(f)] or {}) do
            if results.failed(r) then
                table.insert(files, f)
                break
            end
        end
    end
    if #files == 0 then
        return notify("Nothing failed in the last results.")
    end
    M.execute({ files = files, root = root, label = #files == 1 and vim.fs.basename(files[1]) or "failed files" })
end

---@param failed? boolean only the files that failed
function M.rerun(failed)
    if failed then
        return M.rerun_failed()
    end
    if not M.last then
        notify("Nothing has run yet.", vim.log.levels.WARN)
        return
    end
    if M.last.folder then
        return M.run_folder(M.last.folder)
    end
    local req = vim.tbl_extend("force", {}, M.last)
    -- The same requests as last time, on the lines they are on now.
    for _, k in ipairs({ "at_line", "from_line", "to_line" }) do
        local a = req[k] and (req.anchors or {})[req[k]]
        if a then
            req[k] = anchor.line(a)
            if not req[k] then
                notify("The last request changed since it ran: put the cursor on it and send it.", vim.log.levels.WARN)
                return
            end
        end
    end
    M.execute(req)
end

--- Copies the request under the cursor as a cURL command line (running it if there is
--- no result yet, as Hurl writes the command when it sends the request).
function M.copy_curl()
    local file, e = M.request_at_cursor()
    if not e then
        return
    end
    local function copy(r, earlier)
        if r and r.curl and r.curl ~= "" then
            require("hurl.project").copy(r.curl)
            notify("Copied" .. (earlier and " (as last sent)" or "") .. ": " .. r.curl:sub(1, 120))
        else
            notify("No cURL command for this request (it wasn't sent).", vim.log.levels.WARN)
        end
    end
    local r = results.get(file, e.line)
    -- The last result's command is this request's, unless it was edited or the profile was
    -- switched since. (A result of an earlier session doesn't say what it sent.)
    local text = results.texts(vim.api.nvim_buf_get_lines(0, 0, -1, false))[e.line]
    local changed = r
        and r.curl
        and r.text
        and (
            r.text ~= text and "changed"
            or r.profile ~= state.profile(project.root(file)) and "ran with another profile"
        )
    if r and r.curl and not changed then
        return copy(r, r.source ~= "run")
    end
    -- Hurl makes the cURL command as it sends the request: don't send one by surprise
    -- (a DELETE, a POST that creates something).
    local why = changed and (" " .. changed .. " since it was sent; the cURL command comes from sending it")
        or r and " has no saved cURL command (its result is from an earlier version); send it again to get one"
        or " hasn't been sent yet; its cURL command comes from sending it"
    local choices = { "Send it and copy", "Cancel" }
    if changed then
        table.insert(choices, 2, "Copy it as it was sent")
    end
    require("hurl.pick").select(choices, {
        prompt = project.label(e) .. why,
    }, function(choice)
        if choice == "Copy it as it was sent" then
            return copy(r, true)
        end
        if choice ~= "Send it and copy" then
            return
        end
        M.execute({ file = file, at_line = e.line, show = false, label = project.label(e) }, function()
            copy(results.get(file, e.line))
        end)
    end)
end

--- Status text for a statusline: the profile, and a spinner while something runs.
local frames = { "⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏" }
local status_roots = {}
function M.status()
    local key = project.current_file() or vim.fn.getcwd()
    local root = status_roots[key]
    if not root then
        root = project.current_root()
        status_roots[key] = root
    end
    local p = state.profile(root)
    local s = "Hurl" .. (p and (": " .. p) or "")
    if M.watching[vim.api.nvim_get_current_buf()] then
        s = s .. " (watch)"
    end
    if #M.active > 0 then
        local i = math.floor(uv.hrtime() / 1e8) % #frames + 1
        s = frames[i] .. " " .. s
    end
    return s
end

return M
