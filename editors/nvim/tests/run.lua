-- Tests for hurl.nvim, in a headless Neovim:
--
--   HURL_TOOLS_PATH=/abs/path/to/hurl-tools nvim --headless -u NONE -S tests/run.lua
-- (not -l: with it, Neovim 0.11 crashes redrawing a screen whose size changed)
--
-- Unit tests always run; tests that need hurl-tools are skipped without HURL_TOOLS_PATH.
-- With NVIM_DAP=/path/to/nvim-dap, the debugger is tested too. HURL_TEST_GREP picks tests.
local here = vim.fs.dirname(vim.fs.normalize(debug.getinfo(1, "S").source:sub(2)))
local plugin = vim.fs.dirname(here)
vim.opt.rtp:prepend(plugin)
if vim.env.NVIM_DAP and vim.env.NVIM_DAP ~= "" then
    vim.opt.rtp:prepend(vim.env.NVIM_DAP)
end
package.path = here .. "/?.lua;" .. package.path
vim.cmd("filetype plugin on")
vim.cmd("runtime plugin/hurl.lua")
-- Keep the user's own state out of tests.
local tmp = vim.fn.tempname()
vim.fn.mkdir(tmp, "p")
vim.env.XDG_STATE_HOME = tmp .. "/state"
vim.o.columns = 200
vim.o.lines = 50

-- Unbuffered, so a crash doesn't hide which test was running.
local function print(...)
    io.stderr:write(table.concat(vim.tbl_map(tostring, { ... }), " ") .. "\n")
end

local tool_path = vim.env.HURL_TOOLS_PATH
local has_tool = tool_path and tool_path ~= "" and vim.fn.executable(tool_path) == 1

local tests = {}
local function test(name, fn, opts)
    table.insert(tests, { name = name, fn = fn, opts = opts or {} })
end

local function eq(want, got, what)
    if not vim.deep_equal(want, got) then
        error(string.format("%s: want %s, got %s", what or "value", vim.inspect(want), vim.inspect(got)), 2)
    end
end

local function ok(cond, what)
    if not cond then
        error(what or "expected true", 2)
    end
end

local function wait(cond, what, ms)
    if not vim.wait(ms or 20000, cond, 20) then
        error("timed out waiting for " .. (what or "condition"), 2)
    end
end

--- Whether a window hides its text behind dots: every line, also under the cursor.
local function dotted(win)
    local m = vim.fn.getmatches(win)[1]
    return m ~= nil
        and m.group == "Conceal"
        and m.pattern == "."
        and m.conceal == "•"
        and vim.wo[win].conceallevel == 2
        and vim.wo[win].concealcursor == "nvic"
        and not vim.wo[win].wrap
end

-- Messages instead of notifications, so tests can look at them.
local notes = {}
vim.notify = function(msg, level)
    table.insert(notes, { msg = msg, level = level })
end
local function last_note()
    return notes[#notes] and notes[#notes].msg or ""
end

-- ---------------------------------------------------------------------------
-- Unit tests
-- ---------------------------------------------------------------------------

test("tool: a hurl-tools too old to use on PATH gives way to the one from :Hurl install", function()
    local tool = require("hurl.tool")
    local options = require("hurl.config").options
    local path, cmd, install_dir = vim.env.PATH, options.cmd, tool.install_dir
    local dirs = { path = vim.fn.tempname(), install = vim.fn.tempname() }
    local function put(where, body)
        vim.fn.mkdir(dirs[where], "p")
        local file = dirs[where] .. "/hurl-tools"
        vim.fn.writefile({ "#!/bin/sh", body }, file)
        vim.fn.setfperm(file, "rwxr-xr-x")
        return file
    end
    local function find()
        tool.reset()
        return (tool.find())
    end
    local done, err = pcall(function()
        options.cmd = nil
        vim.env.PATH = dirs.path .. ":/usr/bin:/bin"
        tool.install_dir = function()
            return dirs.install
        end
        -- The first builds had no --version, run or lsp.
        local old = put("path", "exit 2")
        eq(nil, vim.startswith(find() or "", dirs.path) or nil, "too old, nothing installed")
        eq(old, tool.too_old, "too old")
        local installed = put("install", "echo hurl-tools 0.2.1")
        eq(installed, find(), "too old on PATH")
        eq(old, tool.too_old, "still named")
        put("path", "echo hurl-tools 0.1.0")
        eq(installed, find(), "older on PATH")
        eq(nil, tool.too_old, "usable")
        for _, version in ipairs({ "0.2.1", "0.3.0" }) do
            put("path", "echo hurl-tools " .. version)
            eq(old, find(), version .. " on PATH")
        end
    end)
    vim.env.PATH, options.cmd, tool.install_dir = path, cmd, install_dir
    tool.reset()
    if not done then
        error(err, 0)
    end
end)

test("json: formats with paths, keeps key order and number spelling", function()
    local json = require("hurl.json")
    local lines, meta = json.format('{"b":1.50,"a b":{"x":[true,null]},"e":[],"s":"q\\"t"}')
    eq({
        "{",
        '  "b": 1.50,',
        '  "a b": {',
        '    "x": [',
        "      true,",
        "      null",
        "    ]",
        "  },",
        '  "e": [],',
        '  "s": "q\\"t"',
        "}",
    }, lines, "lines")
    eq("$.b", meta[2].path)
    eq("1.50", meta[2].raw)
    eq("$['a b'].x[1]", meta[6].path)
    eq("array", meta[9].kind)
    eq(0, meta[9].count)
    eq(nil, (json.format("{oops")))
    eq(nil, (json.format('{"a":1} extra')))
end)

test("project: entries, names, status and asserts lines", function()
    local project = require("hurl.project")
    local lines = {
        "# @name login",
        "POST {{host}}/login",
        "```json",
        "GET not-a-request",
        "```",
        "HTTP 200",
        "[Captures]",
        'token: jsonpath "$.token"',
        "",
        "GET https://example.org/a",
        "HTTP *",
        "[Asserts]",
        "status == 200",
        "",
    }
    local es = project.entries(lines)
    eq(2, #es, "count")
    eq(
        { 2, 8, "POST", "login", 6, { "token" } },
        { es[1].line, es[1].end_line, es[1].method, es[1].name, es[1].status_line, es[1].captures }
    )
    eq({ 10, 13, 12 }, { es[2].line, es[2].end_line, es[2].asserts_line })
    eq(2, project.entry_at(es, lines, 1).line, "comment above belongs to the request below")
    eq(2, project.entry_at(es, lines, 8).line)
    eq(10, project.entry_at(es, lines, 13).line)
    eq("login: POST /login", project.label(es[1]))
end)

test("project: finds the requests that the Rust crates and the VS Code extension find", function()
    local here = vim.fn.fnamemodify(debug.getinfo(1, "S").source:sub(2), ":p:h")
    local dir = here .. "/../../vscode/src/test/fixtures/requests/"
    local found = {}
    for _, e in ipairs(require("hurl.project").entries(vim.fn.readfile(dir .. "requests.hurl"))) do
        table.insert(found, { e.line, e.method })
    end
    eq(vim.json.decode(table.concat(vim.fn.readfile(dir .. "requests.json"))), found)
end)

test("project: inserting asserts and captures", function()
    local project = require("hurl.project")
    local lines = { "GET {{host}}/a", "HTTP 200", "[Asserts]", "status == 200", "", "# @name next", "GET {{host}}/b" }
    local es = project.entries(lines)
    local at, ins = project.section_insertion(lines, es[1], "Asserts", 'jsonpath "$.a" == 1', 200)
    eq({ 4, { 'jsonpath "$.a" == 1' } }, { at, ins })
    at, ins = project.section_insertion(lines, es[1], "Captures", 'a: jsonpath "$.a"', 200)
    eq({ 4, { "[Captures]", 'a: jsonpath "$.a"' } }, { at, ins })
    at, ins = project.section_insertion(lines, es[2], "Asserts", "x", 201)
    eq({ 7, { "HTTP 201", "[Asserts]", "x" } }, { at, ins })
    eq('"a\\"b"', project.literal('a"b'))
    eq("null", project.literal(vim.NIL))
    eq("true", project.literal(true))
end)

test("project: JSONC settings, profiles, required secrets, root", function()
    local project = require("hurl.project")
    eq(
        { a = { 1, 2 }, b = "x // not a comment" },
        vim.json.decode(project.strip_jsonc('{\n // c\n "a": [1, 2,], /* x */ "b": "x // not a comment",\n}'))
    )
    local root = vim.fn.tempname()
    vim.fn.mkdir(root .. "/.hurl", "p")
    vim.fn.mkdir(root .. "/sub/deep", "p")
    vim.fn.writefile({
        "{ // settings",
        '"variables": { "requiredSecrets": ["token"] },',
        '"profiles": { "dev": {}, "prod": {}, },',
        "}",
    }, root .. "/.hurl/settings.json")
    eq({ "dev", "prod" }, project.profiles(root))
    eq({ "token" }, project.required_secrets(root))
    eq(project.real(root), project.root(root .. "/sub/deep/a.hurl"))
    eq(project.real(root), project.root(root .. "/.hurl/.env"))
    ok(project.is_env_file(root .. "/.hurl/.env.local"))
    ok(not project.is_env_file(root .. "/.env"))
end)

test("project: required secrets come from workspace levels; only a run that uses one asks", function()
    local project = require("hurl.project")
    local ws = vim.uv.fs_realpath(vim.fn.tempname()) or ""
    if ws == "" then
        local t = vim.fn.tempname()
        vim.fn.mkdir(t, "p")
        ws = vim.uv.fs_realpath(t)
    end
    vim.fn.mkdir(ws .. "/shop/orders/.hurl", "p")
    vim.fn.mkdir(ws .. "/shop/.hurl/scripts", "p")
    vim.fn.writefile(
        { '{ "variables": { "requiredSecrets": ["shop_token", "signing_key"] } }' },
        ws .. "/shop/.hurl/settings.json"
    )
    vim.fn.writefile(
        { '{ "variables": { "requiredSecrets": ["orders_key"] } }' },
        ws .. "/shop/orders/.hurl/settings.json"
    )
    vim.fn.writefile({ "module.exports = () => secrets.get('signing_key')" }, ws .. "/shop/.hurl/scripts/sign.js")
    local root = ws .. "/shop/orders"
    eq({ root, ws .. "/shop" }, project.levels(root))
    eq({ "orders_key", "shop_token", "signing_key" }, project.required_secrets(root))
    vim.fn.writefile({ "GET http://h/orders?token={{shop_token}}" }, root .. "/orders.hurl")
    vim.fn.writefile({ "GET http://h/ping" }, root .. "/ping.hurl")
    ok(project.secret_used(root, "shop_token", { root .. "/orders.hurl" }), "the file names it")
    ok(not project.secret_used(root, "shop_token", { root .. "/ping.hurl" }), "ping doesn't use it")
    ok(project.secret_used(root, "signing_key", { root .. "/ping.hurl" }), "a hook script names it")
    -- Running ping.hurl asks only for what it can use.
    local asked = {}
    local pick = require("hurl.pick")
    local orig = pick.input
    pick.input = function(o, cb)
        table.insert(asked, o.prompt)
        cb("v")
    end
    local done
    require("hurl.run").ensure_secrets(root, function(r)
        done = r
    end, { root .. "/ping.hurl" })
    pick.input = orig
    eq(true, done)
    eq(1, #asked)
    ok(asked[1]:find("signing_key", 1, true), asked[1])
end)

test("results: Hurl's error blocks become one-line messages", function()
    local results = require("hurl.results")
    local errs = results.parse_stderr(table.concat({
        "error: HTTP connection",
        "  --> a.hurl:3:5",
        "   |",
        " 3 | GET http://localhost:1",
        "   |     ^^^^^^^^^^^^^^^^^^ (7) Failed to connect",
        "   |",
        "",
        "error: Assert status code",
        "  --> b.hurl:10:6",
        "   |",
        "10 | HTTP 200",
        "   |      ^^^ actual value is <500>",
    }, "\n"))
    eq(2, #errs)
    eq(
        { "a.hurl", 3, 5, "HTTP connection: (7) Failed to connect" },
        { errs[1].file, errs[1].line, errs[1].col, errs[1].message }
    )
    eq("Status is 500, expected 200", errs[2].message)
end)

test("response: assert and capture text for a value", function()
    local response = require("hurl.response")
    eq('jsonpath "$.price" == 1.50', (response.assert_for({ path = "$.price", raw = "1.50" })))
    eq('jsonpath "$.name" == "Ann"', (response.assert_for({ path = "$.name", raw = '"Ann"' })))
    eq('jsonpath "$.tags" count == 2', (response.assert_for({ path = "$.tags", kind = "array", count = 2 })))
    eq('jsonpath "$.user" exists', (response.assert_for({ path = "$.user", kind = "object", count = 3 })))
    eq("id", response.capture_name("$.items[0].id"))
    eq("value", response.capture_name("$['1']"))
    eq("value_1a", response.capture_name("$['1a']"))
end)

test("cli: pasted cURL uses the project's base URL variable", function()
    local cli = require("hurl.cli")
    local root = vim.fn.tempname()
    vim.fn.mkdir(root .. "/.hurl", "p")
    vim.fn.writefile({ "host=https://api.example.com/" }, root .. "/.hurl/.env")
    eq(
        { "POST {{host}}/users?a=1", "x: y", "GET https://api.example.community/x" },
        cli.tidy_imported("POST https://api.example.com/users?a=1\nx: y\nGET https://api.example.community/x", root)
    )
end)

test("commands: completion of subcommands and arguments", function()
    local commands = require("hurl.commands")
    local subs = commands.complete("ru", "Hurl ru")
    ok(
        vim.tbl_contains(subs, "run") and vim.tbl_contains(subs, "run-to") and vim.tbl_contains(subs, "rerun") == false,
        vim.inspect(subs)
    )
    eq({ "json", "html" }, commands.complete("", "Hurl export "))
    eq({ "headers" }, commands.complete("he", "Hurl response he"))
end)

test("snippets: the VS Code snippets load", function()
    local list = require("hurl.snippets").load()
    ok(#list > 20, "snippets: " .. #list)
    local get
    for _, s in ipairs(list) do
        if s.trig == "get" then
            get = s
        end
    end
    ok(get and get.body:match("^GET {{"), vim.inspect(get))
end)

test("health: runs", function()
    vim.cmd("checkhealth hurl")
    local text = ""
    wait(function()
        text = table.concat(vim.api.nvim_buf_get_lines(0, 0, -1, false), "\n")
        return text:match("Project") ~= nil
    end, "the health report", 10000)
    ok(text:match("hurl%.nvim"), text)
    ok(not text:match("ERROR[^\n]*Neovim"), text)
    vim.cmd("bwipeout!")
end)

-- ---------------------------------------------------------------------------
-- With hurl-tools
-- ---------------------------------------------------------------------------

local server = require("server")
local root, port

local function setup_project()
    port = port or server.start()
    -- Resolved, as the plugin names files (macOS's temp folder is behind a symlink).
    root = vim.fn.tempname()
    vim.fn.mkdir(root .. "/.hurl", "p")
    root = require("hurl.project").real(root)
    vim.fn.writefile({ "host=http://127.0.0.1:" .. port }, root .. "/.hurl/.env")
    vim.fn.writefile({
        "{",
        '  "profiles": { "alt": { "variables": { "who": "alt-profile" } } },',
        '  "variables": { "inline": { "who": "default" } }',
        "}",
    }, root .. "/.hurl/settings.json")
    vim.fn.writefile({
        "# @name first",
        "GET {{host}}/users/{{who}}",
        "HTTP 200",
        "[Captures]",
        'uid: jsonpath "$.user.id"',
        "[Asserts]",
        'jsonpath "$.user.name" == "Ann"',
        "",
        "POST {{host}}/status/500?id={{uid}}",
        "```json",
        '{"a": 1}',
        "```",
        "HTTP 200",
        "",
        "GET {{host}}/xml",
        "HTTP 200",
    }, root .. "/api.hurl")
    require("hurl").setup({ cmd = tool_path, response = { position = "below" } })
    require("hurl.results").clear()
    server.requests = {}
end

local function run_and_wait(req)
    local done = false
    require("hurl.run").execute(req, function()
        done = true
    end)
    wait(function()
        return done
    end, "the run")
end

test("run: a whole file marks every request and reports failures", function()
    setup_project()
    vim.cmd("edit " .. root .. "/api.hurl")
    eq("hurl", vim.bo.filetype)
    run_and_wait({ file = root .. "/api.hurl" })
    local results = require("hurl.results")
    local marks = vim.api.nvim_buf_get_extmarks(0, results.ns_marks, 0, -1, { details = true })
    eq(2, #marks, "marks (the run stops at the failure)")
    ok(marks[1][4].virt_text[1][1]:match("✓ 200"), marks[1][4].virt_text[1][1])
    ok(marks[2][4].virt_text[1][1]:match("✗ 500"), marks[2][4].virt_text[1][1])
    local d = vim.diagnostic.get(0, { namespace = results.ns_diag })
    eq(1, #d, "diagnostics")
    eq(12, d[1].lnum)
    eq("Status is 500, expected 200", d[1].message)
    ok(last_note():match("2 requests: 1 failed"), last_note())
    -- The capture reached the next request.
    eq("/status/500?id=7", server.requests[2].path)
    eq('{"a": 1}', vim.trim(server.requests[2].body))
    -- The response window shows the failure.
    local response = require("hurl.response")
    ok(response.is_open(), "response window")
    eq("asserts", response.s.view)
    eq(9, response.s.result.line)
end, { tool = true })

test("run: send one request, the response window and its actions", function()
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    vim.api.nvim_win_set_cursor(0, { 2, 0 })
    local src_win = vim.api.nvim_get_current_win()
    require("hurl.run").send()
    local response = require("hurl.response")
    wait(function()
        return response.s.result and response.s.result.line == 2 and response.s.result.source == "run"
    end, "the response")
    eq(src_win, vim.api.nvim_get_current_win(), "the cursor stays in the file")
    eq("body", response.s.view)
    eq("json", vim.bo[response.s.buf].filetype)
    local lines = vim.api.nvim_buf_get_lines(response.s.buf, 0, -1, false)
    eq("{", lines[1])
    eq('  "method": "GET",', lines[2])
    -- Put the cursor on "name": "Ann" and add an assert for it.
    local row
    for i, l in ipairs(lines) do
        if l:match('"name"') then
            row = i
        end
    end
    vim.api.nvim_set_current_win(response.s.win)
    vim.api.nvim_win_set_cursor(0, { row, 4 })
    response.copy_path()
    eq("$.user.name", vim.fn.getreg('"'))
    response.copy_value()
    eq("Ann", vim.fn.getreg('"'))
    -- A offers a choice, the likeliest first: on the key, that it exists; on the value,
    -- that it equals.
    local orig_select = vim.ui.select
    local offered
    vim.ui.select = function(items, _, cb)
        offered = items
        cb(items[1])
    end
    eq(
        'jsonpath "$.user.name" exists',
        response.assert_choices('jsonpath "$.user.name"', '"Ann"', "string", nil, true)[1]
    )
    vim.api.nvim_win_set_cursor(0, { row, (lines[row]:find('"Ann"', 1, true)) })
    response.add_assert()
    vim.ui.select = orig_select
    ok(vim.tbl_contains(offered, 'jsonpath "$.user.name" not exists'), vim.inspect(offered))
    local src = vim.api.nvim_buf_get_lines(vim.fn.bufnr(root .. "/api.hurl"), 0, -1, false)
    eq('jsonpath "$.user.name" == "Ann"', src[8], "added after the last assert")
    -- Capture, with the name the prompt suggests.
    local orig = vim.ui.input
    vim.ui.input = function(opts, cb)
        cb(opts.default)
    end
    for i, l in ipairs(lines) do
        if l:match('"price"') then
            vim.api.nvim_win_set_cursor(0, { i, 4 })
        end
    end
    response.capture()
    vim.ui.input = orig
    src = vim.api.nvim_buf_get_lines(vim.fn.bufnr(root .. "/api.hurl"), 0, -1, false)
    eq('price: jsonpath "$.price"', src[6])
    -- Views.
    response.cycle(1)
    eq("headers", response.s.view)
    local h = vim.api.nvim_buf_get_lines(response.s.buf, 0, -1, false)
    eq("HTTP/1.1 200", h[1])
    ok(vim.tbl_contains(h, "X-Test: yes"), vim.inspect(h))
    response.set_view("request")
    h = vim.api.nvim_buf_get_lines(response.s.buf, 0, -1, false)
    ok(h[1]:match("^GET http://127%.0%.0%.1:%d+/users/default$"), h[1])
    response.set_view("timings")
    h = vim.api.nvim_buf_get_lines(response.s.buf, 0, -1, false)
    ok(h[#h - 2]:match("^Total") or h[6]:match("^Total"), vim.inspect(h))
    response.set_view("captures")
    eq({ "uid = 7" }, vim.api.nvim_buf_get_lines(response.s.buf, 0, -1, false))
    vim.cmd("wincmd p")
    vim.cmd("silent write")
end, { tool = true })

test("run: profiles and secrets reach the run", function()
    setup_project()
    vim.fn.writefile({
        "{",
        '  "profiles": { "alt": { "variables": { "who": "alt-profile" } } },',
        '  "variables": { "inline": { "who": "default" }, "requiredSecrets": ["token"] }',
        "}",
    }, root .. "/.hurl/settings.json")
    vim.fn.writefile({ "GET {{host}}/users/{{who}}", "Authorization: Bearer {{token}}", "HTTP 200" }, root .. "/s.hurl")
    vim.cmd("edit " .. root .. "/s.hurl")
    -- A plugin's vim.ui.input (snacks, dressing) can't hide what is typed: a secret is
    -- asked in the plugin's own popup, drawn as dots, even with one installed.
    local orig = vim.ui.input
    local used_plugin = false
    vim.ui.input = function(_, cb)
        used_plugin = true
        cb("plain")
    end
    local masked
    local timer = vim.uv.new_timer()
    timer:start(
        50,
        50,
        vim.schedule_wrap(function()
            local w = vim.api.nvim_get_current_win()
            if vim.api.nvim_win_get_config(w).relative ~= "" then
                timer:stop()
                local b = vim.api.nvim_win_get_buf(w)
                vim.api.nvim_buf_set_lines(b, 0, -1, false, { "s3cret" })
                masked = dotted(w)
                vim.api.nvim_feedkeys(vim.keycode("<CR>"), "x", false)
            end
        end)
    )
    require("hurl").select_profile("alt")
    eq("alt", require("hurl.state").profile(root))
    ok(require("hurl").statusline():match("Hurl: alt"), require("hurl").statusline())
    run_and_wait({ file = root .. "/s.hurl" })
    timer:stop()
    timer:close()
    vim.ui.input = orig
    ok(masked, "drawn as dots")
    ok(not used_plugin, "a secret never goes through vim.ui.input")
    local q = server.requests[#server.requests]
    eq("/users/alt-profile", q.path)
    eq("Bearer s3cret", q.headers.authorization)
    -- Hurl redacts the secret in what it reports.
    local r = require("hurl.results").get(root .. "/s.hurl", 1)
    for _, hd in ipairs(r.calls[1].request.headers) do
        if hd.name == "Authorization" then
            ok(not hd.value:match("s3cret"), hd.value)
        end
    end
    require("hurl").select_profile("none")
    eq(nil, require("hurl.state").profile(root))
end, { tool = true })

test("run: up to here, rerun, and results follow edits", function()
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    vim.api.nvim_win_set_cursor(0, { 9, 0 })
    local n = #server.requests
    local done = false
    require("hurl.run").execute({ file = root .. "/api.hurl", to_line = 9, show = false }, function()
        done = true
    end)
    wait(function()
        return done
    end)
    eq(n + 2, #server.requests, "both requests ran")
    run_and_wait(vim.deepcopy(require("hurl.run").last))
    eq(n + 4, #server.requests, "rerun")
    -- Two lines above the first request: its mark moves with it.
    vim.api.nvim_buf_set_lines(0, 0, 0, false, { "# a", "" })
    require("hurl.results").render(0)
    local results = require("hurl.results")
    ok(results.get(root .. "/api.hurl", 4), "result moved to line 4")
    ok(results.get(root .. "/api.hurl", 11), "second result moved to line 11")
    local marks = vim.api.nvim_buf_get_extmarks(0, results.ns_marks, 0, -1, {})
    eq({ 3, 10 }, { marks[1][2], marks[2][2] })
    vim.cmd("silent undo")
    vim.cmd("silent undo")
end, { tool = true })

test("run: a rerun sends the same request after edits, or none", function()
    setup_project()
    local file = root .. "/api.hurl"
    vim.cmd("edit! " .. file)
    local run = require("hurl.run")
    run_and_wait({ file = file, at_line = 15, show = false })
    local function rerun()
        local n, done = #server.requests, false
        local id = vim.api.nvim_create_autocmd("User", {
            pattern = "HurlRunPost",
            callback = function()
                done = true
            end,
        })
        run.rerun()
        vim.wait(5000, function()
            return done or last_note():find("changed since", 1, true) ~= nil
        end, 20)
        vim.api.nvim_del_autocmd(id)
        local r = server.requests[n + 1]
        return r and (r.method .. " " .. r.path) or nil
    end
    eq("GET /xml", rerun())
    -- Another request on the line it was on.
    vim.api.nvim_buf_set_lines(0, 0, 0, false, vim.fn["repeat"]({ "DELETE {{host}}/danger", "HTTP 200", "" }, 5))
    eq("GET /xml", rerun(), "after requests were added above it")
    -- Its own line edited.
    vim.api.nvim_buf_set_lines(0, 29, 30, false, { "GET {{host}}/xml?b" })
    eq("GET /xml?b", rerun(), "after it was edited")
    -- Changed on disk and read again.
    local lines = vim.api.nvim_buf_get_lines(0, 3, -1, false)
    vim.cmd("silent update")
    vim.fn.writefile(lines, file)
    vim.cmd("edit!")
    eq("GET /xml?b", rerun(), "after the file was read again")
    -- Gone.
    notes = {}
    vim.api.nvim_buf_set_lines(0, 26, 28, false, {})
    eq(nil, rerun(), "nothing is sent once it's deleted")
    ok(last_note():find("changed since", 1, true), last_note())
end, { tool = true })

test("run: :12Hurl send and the tests view send the request they name", function()
    setup_project()
    local file = root .. "/api.hurl"
    vim.cmd("edit! " .. file)
    local run = require("hurl.run")
    local real, sent = run.execute, nil
    run.execute = function(req)
        sent = req.at_line
    end
    local good, err = pcall(function()
        vim.api.nvim_win_set_cursor(0, { 2, 0 })
        vim.cmd("9Hurl send")
        eq(9, sent, "the line, not the cursor")
        -- The tests view was drawn before the file changed.
        require("hurl.tests").open(root)
        vim.fn.writefile(vim.list_extend({ "DELETE {{host}}/danger", "HTTP 200", "" }, vim.fn.readfile(file)), file)
        for i, r in ipairs(require("hurl.tests").s.rows) do
            if r.line == 15 then
                vim.api.nvim_win_set_cursor(0, { i, 0 })
            end
        end
        vim.cmd("silent! checktime")
        vim.api.nvim_buf_call(vim.fn.bufnr(file), function()
            vim.cmd("silent edit!")
        end)
        require("hurl.tests").run_row()
        eq(18, sent, "where the request is now")
    end)
    run.execute = real
    ok(good, err)
end, { tool = true })

test("run: results from a run outside Neovim (.hurl/cache)", function()
    setup_project()
    local res = vim.system({ tool_path, "run", "api.hurl" }, { cwd = root }):wait()
    ok(res.code == 4, "cli run: " .. tostring(res.code))
    local results = require("hurl.results")
    results.cache_seen = {}
    results.clear()
    vim.cmd("edit! " .. root .. "/api.hurl")
    results.load_cache(root .. "/api.hurl")
    local r = results.get(root .. "/api.hurl", 2)
    ok(r and r.source == "cache", vim.inspect(r and r.source))
    local text = results.summary(r)
    ok(text:match("✓ 200"), text)
    -- The profile chosen now isn't the one that run had.
    local state = require("hurl.state")
    local before = state.profile(root)
    state.set_profile(root, "dev")
    local response = require("hurl.response")
    response.s.result = r
    ok(not response.header().profile, "a profile it may not have run with")
    response.s.result = vim.tbl_extend("force", r, { profile = "eu" })
    eq("· eu", response.header().profile[1])
    state.set_profile(root, before)
end, { tool = true })

test("json: a stored body keeps the server's key order and numbers", function()
    local json = require("hurl.json")
    local stored = table.concat({
        "{",
        '  "entries": [',
        "    {",
        '      "captures": [ { "name": "id", "value": 1871234567890123456 } ],',
        '      "response": {',
        '        "body": {',
        '          "zeta": 1.10,',
        '          "a": { "body": "x: 1871234567890123456 \\" {" },',
        '          "body": {',
        '            "huge": 1e400',
        "          }",
        "        }",
        "      },",
        '      "line": 3',
        "    }",
        "  ]",
        "}",
    }, "\n")
    local e = json.decode(json.keep_bodies(stored)).entries[1]
    eq(3, e.line)
    eq('{"zeta": 1.10,"a": { "body": "x: 1871234567890123456 \\" {" },"body": {"huge": 1e400}}', e.response.body)
    eq("1871234567890123456", json.text(e.captures[1].value))
    -- Inside a captured object too, and only numbers a Lua number would change.
    local v = json.decode('{"o": [-1871234567890123456, 12, 0.5, "1871234567890123456", 1e999]}').o
    eq(12, v[2])
    eq('[-1871234567890123456,12,0.5,"1871234567890123456",1e999]', json.text(v))
    -- Text it can't read is left for the decoder.
    eq("{ torn", json.keep_bodies("{ torn"))
end)

test("panels: beside an open response, they go under it", function()
    local response = require("hurl.response")
    vim.cmd("tabnew | setlocal nonumber")
    local file = vim.api.nvim_get_current_win()
    local columns, options = vim.o.columns, require("hurl.config").options.response
    local position = options.position
    vim.o.columns, options.position = 170, "right"
    response.show({
        file = "/x.hurl",
        line = 1,
        calls = {
            { request = { method = "GET", url = "http://x/" }, response = { status = 200, headers = {} } },
        },
        asserts = {},
        captures = {},
    })
    local before = vim.api.nvim_win_get_width(file)
    local win = response.open_panel(vim.api.nvim_create_buf(false, true), 64)
    eq(before, vim.api.nvim_win_get_width(file), "width left to the file")
    eq("", vim.wo[win].winbar)
    ok(vim.api.nvim_win_get_height(response.s.win) > 5, "the response keeps some room")
    vim.api.nvim_win_close(win, true)
    -- With room for all three, side by side.
    vim.o.columns = 260
    win = response.open_panel(vim.api.nvim_create_buf(false, true), 64)
    eq(64, vim.api.nvim_win_get_width(win))
    vim.cmd("tabclose")
    vim.o.columns, options.position = columns, position
end)

test("run: this session's runs aren't replaced by the cache they wrote", function()
    setup_project()
    local results = require("hurl.results")
    results.cache_seen = {}
    vim.cmd("edit! " .. root .. "/api.hurl")
    run_and_wait({ file = root .. "/api.hurl", show = false })
    run_and_wait({ file = root .. "/api.hurl", at_line = 2, show = false })
    results.load_cache(root .. "/api.hurl")
    eq("run", results.get(root .. "/api.hurl", 9).source)
    eq("run", results.get(root .. "/api.hurl", 2).source)
    -- With unsaved edits, the cache (lines of the saved file) is left alone.
    vim.api.nvim_buf_set_lines(0, 0, 0, false, { "" })
    results.render(0)
    vim.system({ tool_path, "run", "api.hurl" }, { cwd = root }):wait()
    results.load_cache(root .. "/api.hurl")
    eq("run", results.get(root .. "/api.hurl", 3).source)
    vim.cmd("silent undo")
end, { tool = true })

test("run: a project opened through a symlink", function()
    setup_project()
    local link = vim.fn.tempname()
    assert((vim.uv or vim.loop).fs_symlink(root, link))
    vim.cmd("edit " .. link .. "/api.hurl")
    run_and_wait({ file = link .. "/api.hurl", show = false })
    local results = require("hurl.results")
    eq(2, #vim.api.nvim_buf_get_extmarks(0, results.ns_marks, 0, -1, {}), "marks")
    ok(results.get(root .. "/api.hurl", 2), "same results under either name")
    require("hurl").select_profile("alt")
    eq("alt", require("hurl.state").profile(root))
    require("hurl").select_profile("none")
end, { tool = true })

test("run: folder runs fill the quickfix list", function()
    setup_project()
    vim.fn.writefile({ "GET {{host}}/status/404", "HTTP 200" }, root .. "/b.hurl")
    local done = 0
    local run = require("hurl.run")
    local orig = run.execute
    run.execute = function(req, cb)
        orig(req, function(...)
            done = done + 1
            if cb then
                cb(...)
            end
        end)
    end
    run.run_folder(root)
    run.execute = orig
    wait(function()
        return done == 1
    end, "folder run")
    local qf = vim.fn.getqflist()
    eq(2, #qf, vim.inspect(qf))
    vim.cmd("cclose")
end, { tool = true })

test("run: a folder starts without saved values, a file continues from them", function()
    setup_project()
    local dir = root .. "/whole"
    vim.fn.mkdir(dir, "p")
    vim.fn.writefile({ "GET {{host}}/status/200?v={{late}}", "HTTP 200" }, dir .. "/a.hurl")
    vim.fn.writefile({ 'late="old"' }, root .. "/.hurl/.env.cache")
    local results = require("hurl.results")
    local run = require("hurl.run")
    local orig, done = run.execute, false
    run.execute = function(req, cb)
        orig(req, function(...)
            done = true
            if cb then
                cb(...)
            end
        end)
    end
    run.run_folder(dir)
    run.execute = orig
    wait(function()
        return done
    end, "folder run")
    vim.cmd("cclose")
    local r = results.get(dir .. "/a.hurl", 1)
    ok(not r or results.failed(r), "the folder has no value for it")
    vim.cmd("edit " .. dir .. "/a.hurl")
    run_and_wait({ file = dir .. "/a.hurl", show = false })
    ok(not results.failed(results.get(dir .. "/a.hurl", 1)), "the file has the saved one")
    vim.fn.delete(root .. "/.hurl/.env.cache")
end, { tool = true })

test("run: a request that can't be sent", function()
    setup_project()
    vim.fn.writefile({ "GET http://127.0.0.1:1/nothing", "HTTP 200" }, root .. "/down.hurl")
    vim.cmd("edit " .. root .. "/down.hurl")
    run_and_wait({ file = root .. "/down.hurl" })
    local results = require("hurl.results")
    local r = results.get(root .. "/down.hurl", 1)
    eq("✗ no response", (results.summary(r)))
    local d = vim.diagnostic.get(0, { namespace = results.ns_diag })
    eq(1, #d)
    ok(d[1].message:match("HTTP connection"), d[1].message)
end, { tool = true })

test("run: cancel stops a run", function()
    setup_project()
    vim.fn.writefile({ "GET {{host}}/slow/5000", "HTTP 200" }, root .. "/slow.hurl")
    vim.cmd("edit " .. root .. "/slow.hurl")
    local run = require("hurl.run")
    local finished = false
    run.execute({ file = root .. "/slow.hurl" }, function()
        finished = true
    end)
    wait(function()
        return #run.active == 1
    end, "the run to start")
    local results = require("hurl.results")
    local marks = vim.api.nvim_buf_get_extmarks(0, results.ns_marks, 0, -1, { details = true })
    eq("  ⋯ running", marks[1][4].virt_text[1][1])
    vim.wait(300)
    run.cancel()
    wait(function()
        return #run.active == 0
    end, "the run to stop", 4000)
    eq(false, finished, "a cancelled run reports nothing")
    eq(0, #vim.api.nvim_buf_get_extmarks(0, results.ns_marks, 0, -1, {}), "no running mark left")
end, { tool = true })

test("run: parse errors are left to the language server", function()
    setup_project()
    vim.fn.writefile({ "GET {{host}}/x", "HTTP 200", "[Asserts]", 'jsonpath "$.a" ==== 1' }, root .. "/bad.hurl")
    vim.cmd("edit " .. root .. "/bad.hurl")
    run_and_wait({ file = root .. "/bad.hurl" })
    eq(0, #vim.diagnostic.get(0, { namespace = require("hurl.results").ns_diag }))
    ok(last_note():match("Parsing"), last_note())
end, { tool = true })

test("results: failed asserts say what they got and expected", function()
    local results = require("hurl.results")
    local msg = table.concat({
        "Assert failure",
        "  --> api.hurl:5:0",
        "   |",
        ' 5 | jsonpath "$.id" == 7',
        "   |   actual:   int <8>",
        "   |   expected: int <7>",
        "   |",
    }, "\n")
    eq("Assert failure: actual int <8>, expected int <7>", results.short_message(msg))
    eq(
        "Status is 500, expected 200",
        results.short_message(
            "Assert status code\n  --> a.hurl:2:6\n   |\n 2 | HTTP 200\n   |      ^^^ actual value is <500>\n   |"
        )
    )
end)

test("results: a request a hook skipped shows no error", function()
    local results = require("hurl.results")
    local file = vim.fn.tempname() .. ".hurl"
    vim.fn.writefile({ "GET http://h/a", "HTTP 200", "", "GET http://h/b", "HTTP 200" }, file)
    vim.cmd("edit " .. vim.fn.fnameescape(file))
    local buf = vim.api.nvim_get_current_buf()
    local key = results.norm(file)
    local failed = { { line = 2, success = false, message = "Assert status code" } }
    results.by_file[key] = {
        [1] = { line = 1, calls = {}, asserts = failed, skipped = "server is down" },
        [4] = { line = 4, calls = {}, asserts = { { line = 5, success = false, message = "Assert status code" } } },
    }
    results.errors[key] = { { line = 2, col = 6, message = "HTTP connection" } }
    results.render(buf)
    local diags = vim.diagnostic.get(buf, { namespace = results.ns_diag })
    eq(1, #diags)
    eq(4, diags[1].lnum)
    results.by_file[key], results.errors[key] = nil, nil
    vim.cmd("bwipeout!")
end)

test("syntax: colors with no parser and no language server", function()
    vim.cmd("syntax on")
    local file = vim.fn.tempname() .. ".hurl"
    vim.fn.writefile({ "GET {{host}}/a", "HTTP 200", "[Asserts]", 'jsonpath "$.id" == 7' }, file)
    vim.cmd("edit " .. vim.fn.fnameescape(file))
    local function at(l, c)
        return vim.fn.synIDattr(vim.fn.synID(l, c, 1), "name")
    end
    eq("hurlMethod", at(1, 1))
    eq("hurlVariable", at(1, 7))
    eq("hurlStatus", at(2, 6))
    eq("hurlSectionHeader", at(3, 1))
    eq("hurlQuery", at(4, 1))
    -- Each resolves to a real color, and so do the server's tokens.
    for _, g in ipairs({ "hurlMethod", "hurlKey", "hurlString", "@lsp.type.hurlVariable.hurl" }) do
        local hl = vim.api.nvim_get_hl(0, { name = g, link = false })
        ok(hl.fg or hl.bold or hl.underline, g .. " has no color: " .. vim.inspect(hl))
    end
    vim.cmd("bwipeout!")
end)

test("results: a skip read back from the cache stays a skip", function()
    local results = require("hurl.results")
    local r = results.from_stored({
        index = 1,
        line = 1,
        status = 503,
        asserts = { { line = 2, success = false, message = "Assert status code" } },
        skipped = "server is down",
    }, "cache")
    eq("server is down", r.skipped)
    eq(false, results.failed(r))
    eq(nil, results.from_stored({ index = 1, line = 1, skipped = vim.NIL }, "cache").skipped)
end)

test("indent: bodies by their brackets, HTTP back at the margin", function()
    local nav = require("hurl.nav")
    local file = vim.fn.tempname() .. ".hurl"
    vim.fn.writefile({ "POST http://h/a", "{", '"a": [', "1", "]", "}", "  HTTP 200", "[Asserts]" }, file)
    vim.cmd("edit " .. vim.fn.fnameescape(file))
    vim.bo.shiftwidth = 2
    local got = {}
    for l = 1, 8 do
        vim.api.nvim_buf_set_lines(
            0,
            l - 1,
            l,
            false,
            { string.rep(" ", nav.indentexpr(l)) .. vim.trim(vim.fn.getline(l)) }
        )
        table.insert(got, nav.indentexpr(l))
    end
    eq({ 0, 0, 2, 4, 2, 0, 0, 0 }, got)
    vim.cmd("bwipeout!")
end)

test("response: the winbar's hint goes when the window is narrow", function()
    local response = require("hurl.response")
    local saved = response.s.result
    response.s.result = {
        line = 1,
        calls = { { response = { status = 200, headers = {} } } },
        asserts = {},
        captures = {},
        time = 5,
    }
    vim.cmd("vsplit")
    vim.cmd("vertical resize 40")
    ok(not response.winbar():find("g? help", 1, true), "narrow: no hint")
    vim.cmd("only")
    ok(response.winbar():find("g? help", 1, true), "wide: the hint")
    response.s.result = saved
end)

test("response: the header shows the request and what came back, the views under it", function()
    local response = require("hurl.response")
    local saved = response.s.result
    response.s.result = {
        line = 1,
        calls = {
            {
                request = { method = "POST", url = "http://x/p" },
                response = { status = 201, headers = {}, bodyText = string.rep("x", 2048) },
            },
        },
        asserts = { { success = false } },
        captures = {},
        time = 42,
    }
    local saved_view = response.s.view
    response.s.view = "body"
    vim.cmd("only")
    local function plain()
        return (response.winbar():gsub("%%#[^#]*#", ""):gsub("%%%*", ""))
    end
    local bar = plain()
    for _, want in ipairs({ " POST ", " /p ", " 201 Created ", "✗ 1 failed · 42 ms · 2.0 KB", "Body " }) do
        ok(bar:find(want, 1, true), want .. " in " .. bar)
    end
    ok(response.winbar():find("%#HurlBadgePost# POST ", 1, true), "the method as a colored block")
    ok(response.winbar():find("%#HurlBadge2xx# 201", 1, true), "the status as a colored block")
    local tabs = {}
    for _, c in ipairs(response.tabs()) do
        table.insert(tabs, c[1])
    end
    ok(table.concat(tabs):find("Asserts ✗1", 1, true), table.concat(tabs))
    vim.cmd("vsplit")
    vim.cmd("vertical resize 40")
    bar = plain()
    ok(
        bar:find(" POST ", 1, true) and bar:find(" 201 ", 1, true) and bar:find("✗ 1 failed", 1, true),
        "narrow: " .. bar
    )
    vim.cmd("only")
    -- An error status that nothing checks isn't a pass.
    response.s.result = {
        line = 1,
        calls = { { request = { method = "GET", url = "http://x/p" }, response = { status = 500, headers = {} } } },
        asserts = {},
        captures = {},
        time = 1,
    }
    bar = plain()
    ok(bar:find(" 500 Internal Server Error ", 1, true) and bar:find("● unchecked", 1, true), bar)
    -- A long status gives way to the path; the query stays out of the bar.
    response.s.result.calls[1].request.url = "http://x/pet/findByStatus?status=sold"
    bar = plain()
    ok(bar:find(" 500 ", 1, true) and bar:find("/pet/findByStatus", 1, true), bar)
    ok(not bar:find("status=sold", 1, true), "no query in the bar: " .. bar)
    -- The whole URL is the line under the bar.
    vim.o.number = true
    response.show(response.s.result)
    ok(vim.go.number, "opening the response window leaves the global 'number' alone")
    local rwin = response.s.win
    local virt = {}
    for _, m in ipairs(vim.api.nvim_buf_get_extmarks(response.s.buf, -1, 0, 0, { details = true })) do
        for _, l in ipairs(m[4].virt_lines or {}) do
            table.insert(virt, l[1][1])
        end
    end
    ok(vim.tbl_contains(virt, " http://x/pet/findByStatus?status=sold"), vim.inspect(virt))
    -- A long URL wraps before a `?`, `&` or `/`.
    local width = vim.api.nvim_win_get_width(rwin)
    local long = "http://x/" .. string.rep("a", width - 16) .. "?status=sold&tags=one"
    response.s.result.calls[1].request.url = long
    response.draw()
    virt = {}
    for _, m in ipairs(vim.api.nvim_buf_get_extmarks(response.s.buf, -1, 0, 0, { details = true })) do
        for _, l in ipairs(m[4].virt_lines or {}) do
            table.insert(virt, l[1][1])
        end
    end
    ok(vim.tbl_contains(virt, " ?status=sold&tags=one"), vim.inspect(virt))
    -- A file opened in the response window gets a normal window back.
    vim.api.nvim_set_current_win(rwin)
    vim.cmd("edit " .. vim.fn.tempname() .. ".hurl")
    eq("", vim.wo[rwin].winbar)
    ok(not vim.wo[rwin].winfixwidth and not vim.w[rwin].hurl_response, "released")
    ok(vim.go.number == vim.wo[rwin].number, "the window's options are the user's again")
    vim.cmd("only")
    -- Cache timestamps ("2026-12-21 18:53:36 UTC") are shown in local time too.
    local h = require("hurl.history")
    eq(h.local_time("2026-12-21T18:53:36Z"), h.local_time("2026-12-21 18:53:36 UTC"))
    -- A request that wasn't sent: method and URL from the file.
    local f = vim.fn.tempname() .. ".hurl"
    vim.fn.writefile({ "GET {{host}}/pets/1", "HTTP 200" }, f)
    eq({ "GET", "{{host}}/pets/1" }, { response.request_of({ file = f, line = 1, calls = {} }) })
    -- A named request shows its name instead of the path.
    vim.fn.writefile({ "# @name list sold pets", "GET {{host}}/pets?status=sold", "HTTP 200" }, f)
    eq("list sold pets", response.request_name({ file = f, line = 2 }))
    response.s.result = saved
    response.s.view = saved_view
end)

test("problems: every failure of the project, open or not; 500s unchecked", function()
    local results = require("hurl.results")
    local tests = require("hurl.tests")
    local dir = vim.uv.fs_realpath(vim.fn.tempname()) or vim.fn.tempname()
    vim.fn.mkdir(dir .. "/.hurl", "p")
    vim.fn.writefile({ "GET http://x/a", "HTTP 200" }, dir .. "/a.hurl")
    vim.fn.writefile({ "GET http://x/b" }, dir .. "/b.hurl")
    results.record(dir .. "/a.hurl", {
        {
            line = 1,
            calls = { { response = { status = 404, headers = {} } } },
            asserts = { { success = false, line = 2, message = "status 200 expected, 404 got" } },
            captures = {},
            time = 3,
        },
    })
    results.record(dir .. "/b.hurl", {
        { line = 1, calls = { { response = { status = 500, headers = {} } } }, asserts = {}, captures = {}, time = 3 },
    })
    local items = tests.problem_items(dir)
    eq(2, #items)
    eq({ "E", 2 }, { items[1].type, items[1].lnum })
    eq({ "W", 1 }, { items[2].type, items[2].lnum })
    local lines = tests.build(dir)
    local text = table.concat(lines, "\n")
    ok(lines[1]:find("0 passed · 1 failed · 0 skipped · 1 unchecked", 1, true), text)
    ok(text:find("● b.hurl  0/1 · 1 unchecked", 1, true), text)
    local choices = require("hurl.response").assert_choices('jsonpath "$"', nil, "object")
    ok(not vim.tbl_contains(choices, 'jsonpath "$" not exists'), vim.inspect(choices))
end)

test("tests view: files and requests with their results", function()
    setup_project()
    run_and_wait({ file = root .. "/api.hurl", show = false })
    local tests = require("hurl.tests")
    tests.open(root)
    local lines = vim.api.nvim_buf_get_lines(0, 0, -1, false)
    local text = table.concat(lines, "\n")
    ok(lines[1]:match("passed"), text)
    ok(text:match("api%.hurl"), text)
    ok(text:find("\n  ✓ ", 1, true) or text:find("\n  ✗ ", 1, true), text)
    -- ]f only stops on failures and unchecked errors, never on a pass.
    vim.api.nvim_buf_call(0, function()
        vim.cmd("normal! gg")
        vim.api.nvim_feedkeys("]f", "x", false)
    end)
    local at = vim.api.nvim_get_current_line()
    ok(text:find("\n  ✗ ", 1, true) and at:find("  ✗ ", 1, true) == 1, at)
    -- <CR> on a request opens its file at it.
    for i, l in ipairs(lines) do
        if l:match("^  ") then
            vim.api.nvim_win_set_cursor(0, { i, 0 })
            break
        end
    end
    tests.open_row()
    ok(vim.api.nvim_buf_get_name(0):match("api%.hurl$"), vim.api.nvim_buf_get_name(0))
    vim.cmd("only")
end)

test("tests view: the whole workspace, one heading per project", function()
    local ws = vim.uv.fs_realpath(vim.fn.tempname()) or ""
    if ws == "" then
        ws = vim.fn.tempname()
        vim.fn.mkdir(ws, "p")
        ws = vim.uv.fs_realpath(ws)
    end
    for _, d in ipairs({ ws .. "/.hurl", ws .. "/shop/.hurl", ws .. "/shop/orders/.hurl", ws .. "/pets/.hurl" }) do
        vim.fn.mkdir(d, "p")
    end
    vim.fn.writefile({ "GET http://h/health" }, ws .. "/ping.hurl")
    vim.fn.writefile(
        { "# @name all orders", "GET http://h/orders", "", "GET http://h/orders/1?expand=items&sort=desc" },
        ws .. "/shop/orders/list.hurl"
    )
    vim.fn.writefile({ "GET http://h/pets" }, ws .. "/pets/list.hurl")
    local tests = require("hurl.tests")
    eq(ws, tests.workspace(ws .. "/shop/orders"))
    local lines = tests.build(ws, false, true)
    local text = table.concat(lines, "\n")
    local name = vim.fn.fnamemodify(ws, ":t")
    ok(lines[1]:find("Workspace · 3 projects", 1, true), text)
    ok(text:find("○ " .. name .. " (workspace)  0/1\n  ○ ping.hurl", 1, true), text)
    ok(text:find("○ " .. name .. "/shop/orders  0/2\n  ○ list.hurl  0/2\n    ○ ", 1, true), text)
    ok(text:find("○ " .. name .. "/pets  0/1", 1, true), text)
    -- Rows stay short: the request's name, or its path without the query.
    ok(text:find("○ all orders · GET\n", 1, true) and text:find("○ GET /orders/1?…", 1, true), text)
    -- w switches the panel to the workspace; <CR> on a project shows only it.
    tests.open(ws .. "/pets")
    vim.api.nvim_feedkeys("w", "x", false)
    local shown = vim.api.nvim_buf_get_lines(0, 0, -1, false)
    local at
    for i, l in ipairs(shown) do
        if l:find("/shop/orders", 1, true) and not l:match("^ ") then
            at = i
        end
    end
    ok(at, table.concat(shown, "\n"))
    vim.api.nvim_win_set_cursor(0, { at, 0 })
    tests.open_row()
    shown = vim.api.nvim_buf_get_lines(0, 0, -1, false)
    ok(not shown[1]:find("Workspace", 1, true) and shown[2]:find("list.hurl", 1, true), table.concat(shown, "\n"))
    vim.cmd("only")
end)

test("project: a request's name keeps every word", function()
    local entries = require("hurl.project").entries({ "# @name create order", "POST http://h/orders" })
    eq("create order", entries[1].name)
end)

test("response: A offers the asserts that fit, the likeliest first", function()
    local response = require("hurl.response")
    local c = response.assert_choices('jsonpath "$.id"', "7", "integer", nil, false)
    eq('jsonpath "$.id" == 7', c[1])
    ok(vim.tbl_contains(c, 'jsonpath "$.id" not exists'), vim.inspect(c))
    ok(vim.tbl_contains(c, 'jsonpath "$.id" >= 7'), vim.inspect(c))
    c = response.assert_choices('jsonpath "$.id"', "7", "integer", nil, true)
    eq('jsonpath "$.id" exists', c[1])
    c = response.assert_choices('jsonpath "$.name"', '"Ann"', "string", nil, false)
    ok(vim.tbl_contains(c, 'jsonpath "$.name" contains "Ann"'), vim.inspect(c))
    ok(vim.tbl_contains(c, 'jsonpath "$.name" matches /^Ann$/'), vim.inspect(c))
    c = response.assert_choices('jsonpath "$.tags"', nil, "array", 2, false)
    eq('jsonpath "$.tags" count == 2', c[1])
    local xml = {
        "<doc>",
        "  <slide>",
        "    <title>One</title>",
        "  </slide>",
        "  <slide>",
        "    <title>Two</title>",
        "  </slide>",
        "</doc>",
    }
    local x = response.xpath_at(xml, 6)
    eq("/doc[1]/slide[2]/title[1]", x.path)
    eq("Two", x.text)
    -- A root tag over several lines, and an attribute under the cursor.
    xml = {
        "<?xml version='1.0'?>",
        "<slideshow",
        '    title="Sample"',
        "    >",
        '  <slide type="all">',
        "    <title>Wake up</title>",
        "  </slide>",
        "</slideshow>",
    }
    x = response.xpath_at(xml, 6)
    eq("/slideshow[1]/slide[1]/title[1]", x.path)
    eq("Wake up", x.text)
    x = response.xpath_at(xml, 5, xml[5]:find("type") + 1)
    eq("/slideshow[1]/slide[1]/@type", x.path)
    eq("all", x.text)
end)

test("response: a file opened in the response window isn't replaced by the next response", function()
    local response = require("hurl.response")
    vim.cmd("vsplit")
    local win = vim.api.nvim_get_current_win()
    local buf = vim.api.nvim_create_buf(false, true)
    vim.api.nvim_buf_set_name(buf, "hurl://response-test")
    vim.api.nvim_win_set_buf(win, buf)
    response.s.win = win
    ok(response.is_open(), "shows a response")
    local file = vim.fn.tempname() .. ".hurl"
    vim.fn.writefile({ "GET http://h/a" }, file)
    vim.cmd("edit " .. vim.fn.fnameescape(file))
    ok(not response.is_open(), "now shows a file")
    eq(nil, response.s.win)
    vim.cmd("only")
    -- A response shown in another tab page opens in this one too.
    vim.api.nvim_win_set_buf(0, buf)
    response.s.win = vim.api.nvim_get_current_win()
    vim.cmd("tabnew")
    response.s.result = response.s.result
        or { line = 1, calls = { { response = { status = 200, headers = {} } } }, asserts = {}, captures = {} }
    pcall(response.show, response.s.result)
    eq(vim.api.nvim_get_current_tabpage(), vim.api.nvim_win_get_tabpage(response.s.win))
    vim.cmd("tabonly")
    vim.cmd("only")
    vim.api.nvim_buf_delete(buf, { force = true })
end)

test("pick: Neovim's own select gets a menu where <CR> takes the first item", function()
    local pick = require("hurl.pick")
    ok(pick.builtin(), "no picker plugin here")
    local got = "none"
    local buf, win = pick.select({ "a == 1", "a exists" }, { prompt = "Hurl: add assert" }, function(item)
        got = item
    end)
    eq(win, vim.api.nvim_get_current_win())
    vim.api.nvim_feedkeys(vim.keycode("<CR>"), "x", false)
    eq("a == 1", got)
    ok(not vim.api.nvim_buf_is_valid(buf) or #vim.fn.win_findbuf(buf) == 0, "the menu closed")
    pick.select({ "x", "y" }, {}, function(item)
        got = item
    end)
    vim.api.nvim_feedkeys("2", "x", false)
    eq("y", got)
    pick.select({ "x" }, {}, function(item)
        got = item
    end)
    vim.api.nvim_feedkeys(vim.keycode("<Esc>"), "x", false)
    eq(nil, got)
    -- Items that are tables show through format_item (where a new variable goes).
    local mbuf = pick.select({ { label = ".hurl/.env" } }, {
        format_item = function(t)
            return t.label
        end,
    }, function(item)
        got = item
    end)
    eq({ " 1  .hurl/.env " }, vim.api.nvim_buf_get_lines(mbuf, 0, -1, false))
    vim.api.nvim_feedkeys(vim.keycode("<CR>"), "x", false)
    eq(".hurl/.env", got.label)
    -- Prompts are popups too: titled, prefilled, <CR> takes the text, <Esc> cancels.
    ok(pick.builtin_input(), "no input plugin here")
    local ibuf, iwin = pick.input({ prompt = "Session value for team: ", default = "core" }, function(v)
        got = v
    end)
    eq(iwin, vim.api.nvim_get_current_win())
    eq(" Session value for team ", vim.api.nvim_win_get_config(iwin).title[1][1])
    eq({ "core" }, vim.api.nvim_buf_get_lines(ibuf, 0, -1, false))
    vim.api.nvim_feedkeys(vim.keycode("A-x<CR>"), "x", false)
    vim.wait(200, function()
        return got == "core-x"
    end)
    eq("core-x", got)
    got = "none"
    pick.input({ prompt = "Name: " }, function(v)
        got = v
    end)
    vim.api.nvim_feedkeys(vim.keycode("<Esc>"), "x", false)
    vim.wait(200, function()
        return got ~= "none"
    end)
    eq(nil, got)
    -- A secret is drawn as dots over the text.
    local sbuf, swin = pick.input({ prompt = "Secret: ", secret = true }, function(v)
        got = v
    end)
    vim.api.nvim_buf_set_lines(sbuf, 0, -1, false, { "abc" })
    ok(dotted(swin), "drawn as dots")
    -- A paste that ends its line.
    vim.api.nvim_buf_set_lines(sbuf, 0, -1, false, { ("secret"):rep(40), "" })
    vim.api.nvim_feedkeys(vim.keycode("<CR>"), "x", false)
    vim.wait(200, function()
        return got ~= nil
    end)
    eq(("secret"):rep(40), got, "one line")
    -- Nothing to pick from, and text with line breaks.
    got = "none"
    pick.select({}, { prompt = "Empty" }, function(v)
        got = v
    end)
    eq(nil, got)
    local lbuf, lwin = pick.select({ "a\nb" }, { prompt = "x\ny" }, function() end)
    eq({ " 1  a⏎b " }, vim.api.nvim_buf_get_lines(lbuf, 0, -1, false))
    vim.api.nvim_win_close(lwin, true)
    pick.input({ prompt = "Value", default = "a\nb" }, function(v)
        got = v
    end)
    vim.api.nvim_feedkeys(vim.keycode("<CR>"), "x", false)
    vim.wait(200, function()
        return got ~= nil
    end)
    eq("a\nb", got, "a default left as it was")
    -- ui = "vim" leaves choices and prompts to vim.ui.
    require("hurl.config").options.ui = "vim"
    ok(not pick.builtin() and not pick.builtin_input(), "ui = vim")
    require("hurl.config").options.ui = "float"
end)

test("events and highlight groups", function()
    setup_project()
    local seen = {}
    local id = vim.api.nvim_create_autocmd("User", {
        pattern = { "HurlRunPre", "HurlRunPost" },
        callback = function(ev)
            table.insert(seen, { ev.match, ev.data })
        end,
    })
    run_and_wait({ file = root .. "/api.hurl", show = false })
    vim.api.nvim_del_autocmd(id)
    eq("HurlRunPre", seen[1][1])
    eq("HurlRunPost", seen[#seen][1])
    eq(2, seen[#seen][2].requests, "the file stops at its failure")
    eq(1, seen[#seen][2].failed)
    local hl = vim.api.nvim_get_hl(0, { name = "HurlPass" })
    eq("DiagnosticOk", hl.link, "linked by default")
end)

--- A project whose hook signs a request: it runs another file, sets a header, a query
--- parameter, the body and a cookie.
local function signed_project()
    setup_project()
    local root = vim.fn.resolve(vim.fn.tempname())
    vim.fn.mkdir(root .. "/.hurl/scripts", "p")
    vim.fn.writefile(
        { '{ "variables": { "inline": { "host": "http://127.0.0.1:' .. port .. '" } } }' },
        root .. "/.hurl/settings.json"
    )
    vim.fn.writefile({
        'hurl.run("_login.hurl");',
        'request.headers.set("X-Signature", "s1g");',
        'request.query.set("page", "2");',
        "request.body.set({ qty: 5 });",
        'cookies.set("tracking", "t-1", { domain: "127.0.0.1" });',
    }, root .. "/.hurl/scripts/sign.js")
    vim.fn.writefile({ "# @name login", "GET {{host}}/login", "HTTP 200" }, root .. "/_login.hurl")
    vim.fn.writefile({
        "# @name order",
        "# @before sign.js",
        "POST {{host}}/orders?page=1",
        "X-Written: yes",
        '{"qty": 1}',
        "HTTP 200",
        "",
        "# @name after",
        "GET {{host}}/after",
        "HTTP 200",
    }, root .. "/shop.hurl")
    return root
end

local function run_signed(root)
    vim.cmd("edit " .. root .. "/shop.hurl")
    run_and_wait({ file = root .. "/shop.hurl" })
end

local function find_line(buf, text)
    for i, l in ipairs(vim.api.nvim_buf_get_lines(buf, 0, -1, false)) do
        if l:find(text, 1, true) then
            return i, l
        end
    end
    error("no line with " .. text .. " in:\n" .. table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), "\n"), 2)
end

test("log view: every step, what a hook changed, and where that is", function()
    local root = signed_project()
    run_signed(root)
    vim.api.nvim_win_set_cursor(0, { 3, 0 })
    vim.cmd("Hurl steps")
    local buf = vim.api.nvim_get_current_buf()
    if vim.bo[buf].filetype == "hurl" then
        for _, w in ipairs(vim.api.nvim_list_wins()) do
            if vim.b[vim.api.nvim_win_get_buf(w)].hurl_panel or vim.bo[vim.api.nvim_win_get_buf(w)].buftype ~= "" then
                vim.api.nvim_set_current_win(w)
                buf = vim.api.nvim_get_current_buf()
            end
        end
    end
    local order = find_line(buf, "order /orders")
    local login, text = find_line(buf, "login /login")
    ok(text:find("run by @before sign.js:1", 1, true), text)
    ok(find_line(buf, "after /after") > math.min(order, login), "the steps in order")
    local _, header = find_line(buf, "X-Signature: s1g")
    ok(header:find("sign.js:2", 1, true), header)
    local _, query = find_line(buf, "Query page: 1 → 2")
    ok(query:find("sign.js:3", 1, true), query)
    find_line(buf, '"qty": 5')
    find_line(buf, '"qty": 1')
    find_line(buf, "X-Written: yes")
    -- <CR> on a row opens the script at the line that did it.
    vim.api.nvim_win_set_cursor(0, { (find_line(buf, "X-Signature: s1g")), 0 })
    vim.api.nvim_feedkeys(vim.api.nvim_replace_termcodes("<CR>", true, false, true), "x", false)
    eq(root .. "/.hurl/scripts/sign.js", vim.fn.resolve(vim.api.nvim_buf_get_name(0)))
    eq(2, vim.api.nvim_win_get_cursor(0)[1])
end, { tool = true })

test("log view: a recorded run has its log too", function()
    local root = signed_project()
    run_signed(root)
    local history = require("hurl.history")
    local file = root .. "/shop.hurl"
    local results = history.results_of(history.runs(file)[1], file)
    local log = require("hurl.runlog").of(results[1])
    ok(log, "the log beside the run")
    eq(3, #log.nodes)
    eq("login", log.nodes[2].step.name or "")
    ok(log.nodes[2].result and log.nodes[2].result.calls[1].response.status == 200, "the nested response")
end, { tool = true })

test("log view: names and values with line breaks don't break it", function()
    local runlog = require("hurl.runlog")
    local by = { kind = "script", script = "a.js", line = 1 }
    local log = runlog.build("/w/a.hurl", "/w", {
        steps = {
            {
                id = 1,
                file = "a.hurl",
                index = 1,
                line = 1,
                attempt = 1,
                sent = {
                    { part = "header", name = "X", op = "changed", before = "1\n2", value = "3\r\n4", by = by },
                    { part = "body", op = "added", size = 9, by = by },
                },
                effects = { { what = "variable", op = "set", name = "v", value = "a\nb", by = by } },
            },
            { id = 2, file = "a.hurl", index = 2, line = 5, attempt = 1, sent = {}, endedBy = by, name = "x" },
        },
    }, {})
    ok(runlog.rows(log.nodes[1])[1].rows[2].text:find("9 bytes, not text", 1, true))
    local head = table.concat(vim.tbl_map(function(c)
        return c[1]
    end, runlog.head(log.nodes[2], false)))
    eq("2 x   skipped by a.js:1", head)
    eq("set by hand", runlog.by_text({ kind = "hand" }))
end)

test("cookies: the panel shows what set each one, and changes the jar", function()
    local root = signed_project()
    run_signed(root)
    local cookies = require("hurl.cookies")
    vim.cmd("Hurl cookies")
    wait(function()
        return vim.bo.filetype == "hurl-cookies"
    end, "the panel")
    local buf = vim.api.nvim_get_current_buf()
    local _, tracking = find_line(buf, "tracking")
    ok(tracking:find("t-1", 1, true) and tracking:find("sign.js:5", 1, true), tracking)
    local at, session = find_line(buf, "session")
    ok(session:find("abc", 1, true) and session:find("shop.hurl#", 1, true), session)

    local pick = require("hurl.pick")
    local input, select = pick.input, pick.select
    local answers
    pick.input = function(_, cb)
        cb(table.remove(answers, 1))
    end
    pick.select = function(_, _, cb)
        cb(table.remove(answers, 1))
    end
    local good, err = pcall(function()
        local function shows(text, yes)
            wait(function()
                return (table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), "\n"):find(text, 1, true) ~= nil)
                    == yes
            end, (yes and "" or "no ") .. text)
        end
        vim.api.nvim_win_set_cursor(0, { at, 0 })
        answers = { "changed=1 2" }
        cookies.change()
        shows("changed=1 2", true)
        shows("set by hand", true)
        -- A value the jar can't hold is refused, and says so.
        answers = { "a;b" }
        cookies.change()
        wait(function()
            return last_note():find("can't contain", 1, true) ~= nil
        end, "the reason")
        answers = { "mine = x" }
        cookies.add()
        shows("mine", true)
        vim.api.nvim_win_set_cursor(0, { (find_line(buf, "mine")), 0 })
        cookies.delete()
        shows("mine", false)
        -- <CR> opens the script's line.
        vim.api.nvim_win_set_cursor(0, { (find_line(buf, "tracking")), 0 })
        cookies.source()
        eq(root .. "/.hurl/scripts/sign.js", vim.fn.resolve(vim.api.nvim_buf_get_name(0)))
        eq(5, vim.api.nvim_win_get_cursor(0)[1])
        -- Each profile has a jar of its own; switching shows it.
        require("hurl.state").set_profile(root, "other one")
        shows("No cookies kept", true)
        shows("profile other one", true)
        eq(1, vim.fn.filereadable(root .. "/.hurl/cache/cookies.txt"))
        require("hurl.state").set_profile(root, nil)
        shows("tracking", true)
        answers = { "Delete" }
        cookies.clear()
        shows("No cookies kept", true)
    end)
    pick.input, pick.select = input, select
    ok(good, err)
end, { tool = true })

--- Waits for the language server. Neovim before 0.12 loses track of its buffers when one is
--- wiped before the server has started, which the end of a short test does.
local function attached()
    wait(function()
        local client = vim.lsp.get_clients({ bufnr = 0, name = "hurl" })[1]
        return client and client.initialized
    end, "the language server")
end

--- A workspace with one project: a comment, a profile, a plain-text password and a list.
local function settings_project()
    setup_project()
    local ws = vim.fn.resolve(vim.fn.tempname())
    local dir = ws .. "/shop"
    vim.fn.mkdir(ws .. "/.hurl", "p")
    vim.fn.mkdir(dir .. "/.hurl", "p")
    vim.fn.writefile({ '{ "http": { "location": true }, "run": { "retry": 4 } }' }, ws .. "/.hurl/settings.json")
    vim.fn.writefile({
        "{",
        "  // Kept, whatever changes.",
        '  "http": { "headers": ["X-A: 1"] },',
        '  "auth": { "method": "basic", "username": "u", "password": "hunter2" },',
        '  "profiles": { "dev": { "insecure": true } }',
        "}",
    }, dir .. "/.hurl/settings.json")
    vim.fn.writefile({ "GET http://127.0.0.1:1/a", "HTTP 200" }, dir .. "/a.hurl")
    vim.cmd("edit " .. dir .. "/a.hurl")
    attached()
    local file = dir .. "/.hurl/settings.json"
    return dir, file, ws
end

local function file_text(file)
    return table.concat(vim.fn.readfile(file), "\n")
end

test("config: unknown options and wrong types are named", function()
    local config = require("hurl.config")
    eq({}, config.problems({}))
    eq({}, config.problems(vim.deepcopy(config.defaults)), "the defaults are fine")
    eq({}, config.problems({ mappings = false, cmd = "/x/hurl-tools", ui = "vim", lsp_opts = { on_attach = print } }))
    eq({}, config.problems({ mappings = { run_all = false, send = { "<CR>", "<F5>" } } }))
    local found = table.concat(
        config.problems({
            format_onsave = true,
            zzz = 1,
            format_on_save = "yes",
            response = { position = "left" },
            mappings = { settings = 4 },
        }),
        "\n"
    )
    ok(found:find("unknown option format_onsave: did you mean format_on_save?", 1, true), found)
    ok(found:find("unknown option zzz\n", 1, true) or found:find("unknown option zzz$"), found)
    ok(found:find("format_on_save must be a boolean, not a string", 1, true), found)
    ok(found:find("response.position must be auto or", 1, true), found)
    ok(found:find("mappings.settings must be a key", 1, true), found)
end)

test("settings: typed values are read by kind", function()
    local parse = require("hurl.settings").parse
    local function refused(s, text)
        local v, err = parse(s, text)
        ok(v == nil and err, vim.inspect({ text, v }))
    end
    eq(true, (parse({ key = "a", kind = "boolean" }, "on")))
    eq(false, (parse({ key = "a", kind = "boolean" }, " FALSE ")))
    refused({ key = "a", kind = "boolean" }, "maybe")
    eq(5, (parse({ key = "a", kind = "integer" }, "5")))
    for _, bad in ipairs({ "", "0x10", "1.5", "1e3", "inf", "nan", "five" }) do
        refused({ key = "a", kind = "integer" }, bad)
    end
    refused({ key = "a", kind = "integer", minimum = 0 }, "-1")
    refused({ key = "a", kind = "integer", maximum = 9 }, "10")
    eq(1.5, (parse({ key = "a", kind = "number" }, "1.5")))
    refused({ key = "a", kind = "enum", enum = { "x" } }, "y")
    eq({ secret = "API_KEY" }, (parse({ key = "a", kind = "credential" }, "secret:API_KEY")))
    refused({ key = "a", kind = "credential" }, "secret:a b")
    eq("https://x", (parse({ key = "a", kind = "credential" }, "https://x")))
    eq({ "A: 1", "B: 2" }, (parse({ key = "a", kind = "list" }, "A: 1\n\n B: 2 ")))
    refused({ key = "variables.requiredSecrets", kind = "list" }, "no spaces")
    refused({ key = "a", kind = "map" }, "x")
end)

test("settings: :Hurl settings changes one as :set does", function()
    local dir, file = settings_project()
    local function run(cmd, note)
        notes = {}
        vim.cmd("Hurl settings " .. cmd)
        wait(function()
            for _, n in ipairs(notes) do
                if n.msg:find(note, 1, true) then
                    return true
                end
            end
        end, cmd .. " to say " .. note)
    end
    run("run.retry?", "run.retry = 4")
    run("http.location?", "(workspace)")
    run("run.retry=2", "run.retry = 2")
    ok(file_text(file):find('"retry": 2', 1, true), file_text(file))
    ok(file_text(file):find("// Kept, whatever changes.", 1, true), "the comment stays")
    run("http.maxTime 30", "http.maxTime = 30")
    run("http.location!", "http.location = false")
    run("http.headers+=X-B: a = b", "http.headers")
    ok(file_text(file):find('"X-B: a = b"', 1, true), file_text(file))
    run("http.headers-=X-A: 1", "http.headers")
    ok(not file_text(file):find("X-A", 1, true), file_text(file))
    run("http.headers-=nope", "isn't in http.headers")
    run("run.retry&", "Reset run.retry")
    ok(not file_text(file):find('"run"', 1, true), "an empty section goes too: " .. file_text(file))
    run("run.retry&", "isn't set in")
    -- What it can't do changes nothing, and says why.
    local before = file_text(file)
    run("run.retry=lots", "whole number")
    run("run.nope=1", "No setting is called run.nope")
    run("run.retry!", "isn't true or false")
    run("run.retry+=1", "isn't a list")
    run("???", "Write it as")
    eq(before, file_text(file))
    -- A password never shows.
    run("auth.password?", "••••••")
    for _, n in ipairs(notes) do
        ok(not n.msg:find("hunter2", 1, true), n.msg)
    end
    -- Broken JSON is left alone.
    vim.fn.writefile({ '{ "http": { ' }, file)
    run("run.retry=1", "run.retry")
    eq('{ "http": { ', file_text(file))
    ok(dir)
end, { tool = true })

test("settings: the profile in use is named when it wins", function()
    local dir, file = settings_project()
    local state = require("hurl.state")
    state.set_profile(dir, "dev")
    notes = {}
    vim.cmd("Hurl settings http.insecure=false")
    wait(function()
        return last_note():find("Runs use the value of profile dev", 1, true) ~= nil
    end, "the warning")
    ok(file_text(file):find('"insecure": false', 1, true), file_text(file))
    state.set_profile(dir, nil)
end, { tool = true })

test("settings: names and values complete", function()
    settings_project()
    local names = vim.fn.getcompletion("Hurl settings http.lo", "cmdline")
    ok(vim.tbl_contains(names, "http.location"), vim.inspect(names))
    eq({ "auth.flow=password" }, vim.fn.getcompletion("Hurl settings auth.flow=pass", "cmdline"))
    eq({ "http.location=true" }, vim.fn.getcompletion("Hurl settings http.location=t", "cmdline"))
end, { tool = true })

test("settings: the panel shows where values come from, and changes them", function()
    local dir, file, ws = settings_project()
    local settings, pick = require("hurl.settings"), require("hurl.pick")
    vim.cmd("Hurl settings")
    wait(function()
        return vim.bo.filetype == "hurl-settings" and vim.api.nvim_buf_line_count(0) > 5
    end, "the panel")
    local buf, win = vim.api.nvim_get_current_buf(), vim.api.nvim_get_current_win()
    local function text()
        return table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), "\n")
    end
    local function on(name)
        for i, l in ipairs(vim.api.nvim_buf_get_lines(buf, 0, -1, false)) do
            if l:match("^  %S*%s+" .. name .. "%s") then
                vim.api.nvim_set_current_win(win)
                vim.api.nvim_win_set_cursor(win, { i, 0 })
                return l
            end
        end
        error("no line for " .. name .. " in\n" .. text())
    end
    local function press(keys)
        vim.api.nvim_feedkeys(vim.keycode(keys), "xt", false)
    end
    ok(on("location"):find("(workspace)", 1, true), "inherited")
    ok(on("headers"):find("●", 1, true), "set here")
    ok(not text():find("hunter2", 1, true), "the password is hidden")
    press("K")
    -- <CR> flips it here, over the workspace's value.
    on("location")
    press("<CR>")
    wait(function()
        return file_text(file):find('"location": false', 1, true) and on("location"):find("●", 1, true)
    end, "location to flip")
    press("D")
    wait(function()
        return not file_text(file):find("location", 1, true) and on("location"):find("(workspace)", 1, true)
    end, "location to go back")
    -- A list opens in a buffer that :w saves, and an empty one resets it.
    on("headers")
    press("<CR>")
    eq("acwrite", vim.bo.buftype)
    eq({ "X-A: 1" }, vim.api.nvim_buf_get_lines(0, 0, -1, false))
    vim.api.nvim_buf_set_lines(0, 0, -1, false, { "X-C: 3", 'X-"D": 4' })
    vim.cmd("write")
    eq(false, vim.bo.modified)
    ok(file_text(file):find([["X-\"D\": 4"]], 1, true), file_text(file))
    vim.api.nvim_buf_set_lines(0, 0, -1, false, {})
    vim.cmd("write")
    ok(not file_text(file):find("header", 1, true), file_text(file))
    vim.cmd("close")
    -- The profile: only what one can hold, written under it.
    local select, input = pick.select, pick.input
    local good, err = pcall(function()
        pick.select = function(items, _, cb)
            for _, l in ipairs(items) do
                if l.profile == "dev" then
                    return cb(l)
                end
            end
        end
        vim.api.nvim_set_current_win(win)
        press("s")
        ok(text():find("profile dev", 1, true), text())
        ok(not text():find("  location ", 1, true), "a profile can't hold location")
        pick.input = function(_, cb)
            cb("7")
        end
        on("retry")
        press("c")
        wait(function()
            return file_text(file):find('"retry": 7', 1, true)
        end, "the profile's retry")
        local doc = vim.json.decode(require("hurl.project").strip_jsonc(file_text(file)))
        eq(7, doc.profiles.dev.retry)
        -- A level above.
        pick.select = function(items, _, cb)
            for _, l in ipairs(items) do
                if l.level == 1 then
                    return cb(l)
                end
            end
        end
        press("s")
        on("retry")
        press("D")
        wait(function()
            return not file_text(ws .. "/.hurl/settings.json"):find("retry", 1, true)
        end, "the workspace's retry to go")
        press("o")
        wait(function()
            return vim.api.nvim_buf_line_count(buf) < 6 and text():find("● location", 1, true)
        end, "only what is set")
        press("o")
        press("]]")
        press("zM")
        press("zR")
        press("e")
        eq(ws .. "/.hurl/settings.json", vim.fn.resolve(vim.api.nvim_buf_get_name(0)))
        attached()
    end)
    pick.select, pick.input = select, input
    ok(good, err)
    ok(dir)
end, { tool = true })

test("lsp: settings.json has completion, hover and checks, unless jsonls does it", function()
    local _, file = settings_project()
    local lsp = require("hurl.lsp")
    vim.cmd("edit " .. file)
    eq("jsonc", vim.bo.filetype)
    local buf = vim.api.nvim_get_current_buf()
    local function client()
        return vim.lsp.get_clients({ bufnr = buf })[1]
    end
    wait(function()
        return client() and client().initialized
    end, "the server")
    vim.api.nvim_buf_set_lines(buf, 2, 3, false, { '  "http": { "locaton": true },' })
    wait(function()
        for _, d in ipairs(vim.diagnostic.get(buf)) do
            if d.message:find("locaton", 1, true) then
                eq(2, d.lnum)
                return true
            end
        end
    end, "the typo's problem")
    local res = vim.lsp.buf_request_sync(buf, "textDocument/hover", {
        textDocument = { uri = vim.uri_from_bufnr(buf) },
        position = { line = 3, character = 14 },
    }, 5000)
    ok(vim.inspect(res):find("contents", 1, true) and vim.inspect(res):find("auth.method", 1, true), vim.inspect(res))
    -- A JSON server that attaches later takes over.
    local fake = vim.lsp.start({
        name = "jsonls",
        cmd = function(dispatchers)
            return {
                request = function(method, _, cb)
                    if method == "initialize" then
                        cb(nil, { capabilities = { textDocumentSync = { openClose = true, change = 2 } } })
                    elseif method == "shutdown" then
                        cb(nil, nil)
                    end
                    return true, 1
                end,
                notify = function(method)
                    if method == "exit" then
                        dispatchers.on_exit(0, 0)
                    end
                    return true
                end,
                is_closing = function()
                    return false
                end,
                terminate = function() end,
            }
        end,
    }, { bufnr = buf })
    ok(fake)
    wait(function()
        local names = vim.tbl_map(function(c)
            return c.name
        end, vim.lsp.get_clients({ bufnr = buf }))
        return vim.deep_equal({ "jsonls" }, names)
    end, "ours to step back")
    eq(0, #vim.diagnostic.get(buf), "its problems are gone")
    ok(lsp)
end, { tool = true })

test("scripts: :Hurl hook adds a hook, its script and the types", function()
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    vim.api.nvim_win_set_cursor(0, { 9, 0 })
    vim.cmd("Hurl hook after check.js")
    eq(root .. "/.hurl/scripts/check.js", vim.api.nvim_buf_get_name(0), "opens the script")
    ok(vim.api.nvim_buf_get_lines(0, 0, 1, false)[1]:match("^// Runs after"), "from the template")
    vim.cmd("wincmd p")
    eq("# @after check.js", vim.api.nvim_buf_get_lines(0, 8, 9, false)[1], "above the request")
    eq(1, vim.fn.filereadable(root .. "/.hurl/jsconfig.json"))
    eq(1, vim.fn.filereadable(root .. "/.hurl/types/hurl.d.ts"))
    ok(table.concat(vim.fn.readfile(root .. "/.hurl/.gitignore"), "\n"):match("types/"), "types are ignored")
    -- The hook runs.
    run_and_wait({ file = root .. "/api.hurl", at_line = 10, show = false })
    local r = require("hurl.results").get(root .. "/api.hurl", 10)
    ok(r ~= nil, "a result for the request")
    vim.cmd("edit! " .. root .. "/api.hurl")
end)

test("jsonpath: the subset the body filter takes", function()
    local jp = require("hurl.jsonpath")
    local d = vim.json.decode(
        [[{"data":{"users":[{"id":1,"name":"Ada","price":1.5},{"id":2,"name":"Bob","price":3},{"id":3}]}}]]
    )
    eq({ "Ada" }, jp.query(d, "$.data.users[0].name"))
    eq({ 1, 2, 3 }, jp.query(d, "$.data.users[*].id"))
    eq({ "Ada", "Bob" }, jp.query(d, "$..name"))
    eq({ 3 }, jp.query(d, "$.data.users[-1].id"))
    eq({ 1, 2 }, jp.query(d, "$.data.users[0:2].id"))
    eq({ 1, 3 }, jp.query(d, "data.users[0,2].id"))
    eq({ "Bob" }, jp.query(d, "$.data.users[?(@.price > 2)].name"))
    eq({ 1 }, jp.query(d, "$.data.users[?(@.name == 'Ada')].id"))
    eq({ 1, 2 }, jp.query(d, "$.data.users[?(@.price)].id"))
    eq({ 2 }, jp.query(d, "$.data.users[?(@.name =~ /^B/)].id"))
    eq({ "Bob" }, jp.query(d, "$['data']['users'][1]['name']"))
    eq({}, jp.query(d, "$.nope"))
    local _, err = jp.query(d, "$.data[")
    ok(err, "an error for an unclosed [")
    ok(jp.is_definite("$.a[0].b"), "definite")
    ok(not jp.is_definite("$.a[*]"), "not definite")
end)

test("config: vim.g.hurl works without setup()", function()
    vim.g.hurl = { codelens = true, response = { position = "tab" }, mappings = { send = "<leader>xs" } }
    local config = require("hurl.config")
    local o = config.set(nil)
    eq(true, o.codelens)
    eq("tab", o.response.position)
    eq("<leader>xs", o.mappings.send)
    eq("<LocalLeader>r", o.mappings.run_file, "other mappings keep their defaults")
    o = config.set({ response = { position = "below" } })
    eq("below", o.response.position, "setup() wins over vim.g.hurl")
    vim.g.hurl = function()
        return { mappings = false }
    end
    eq(false, config.set(nil).mappings)
    vim.g.hurl = nil
    config.set(nil)
end)

test("nav: next/previous request, text objects, project requests", function()
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    vim.api.nvim_win_set_cursor(0, { 1, 0 })
    local nav = require("hurl.nav")
    nav.jump(1)
    eq(2, vim.fn.line("."), "next from the @name comment")
    nav.jump(1)
    eq(9, vim.fn.line("."))
    nav.jump(1)
    eq(15, vim.fn.line("."))
    nav.jump(1)
    eq(15, vim.fn.line("."), "stays on the last")
    nav.jump(-2)
    eq(2, vim.fn.line("."))
    -- Text objects, through the mappings: yank the request.
    vim.api.nvim_win_set_cursor(0, { 4, 0 })
    vim.cmd('normal "ayir')
    local inner = vim.split(vim.fn.getreg("a"), "\n", { trimempty = true })
    eq("GET {{host}}/users/{{who}}", inner[1])
    eq('jsonpath "$.user.name" == "Ann"', inner[#inner])
    vim.cmd('normal "ayar')
    local around = vim.split(vim.fn.getreg("a"), "\n")
    eq("# @name first", around[1], "ar takes the comments above")
    eq("", around[#around - 1], "and the blank line after")
    -- `dar` leaves the next request's comments (its # @name) alone.
    vim.api.nvim_buf_set_lines(0, 0, -1, false, {
        "GET {{host}}/a",
        "HTTP 200",
        "",
        "# @name second",
        "# @before b.js",
        "GET {{host}}/b",
        "HTTP 200",
    })
    vim.api.nvim_win_set_cursor(0, { 1, 0 })
    vim.cmd("normal dar")
    eq(
        { "# @name second", "# @before b.js", "GET {{host}}/b", "HTTP 200" },
        vim.api.nvim_buf_get_lines(0, 0, -1, false)
    )
    vim.cmd("edit! " .. root .. "/api.hurl")
    vim.fn.writefile({ "GET {{host}}/other", "HTTP 200" }, root .. "/sub-other.hurl")
    local items = nav.project_requests(root)
    eq(4, #items)
    eq("api.hurl", items[1].rel)
    eq("first: GET /users/{{who}}", items[1].label)
    eq("sub-other.hurl", items[4].rel)
end)

test("log: every run's output and results, as it happens", function()
    setup_project()
    local log = require("hurl.log")
    log.clear()
    run_and_wait({ file = root .. "/api.hurl", show = false })
    local buf = vim.fn.bufnr("hurl://log")
    ok(buf > 0, "the log buffer")
    wait(function()
        local t = table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), "\n")
        return t:find("exit %d+ · %d+ ms") ~= nil
    end, "the run's last line")
    local text = table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), "\n")
    ok(text:match("── %d+:%d+:%d+  api%.hurl"), text)
    ok(
        text:find("\n   ✓  200   GET  ", 1, true) and text:find("\n   ✗  500 ", 1, true),
        "a line per request: " .. text
    )
    ok(text:match("✓  200   GET  first  %d+ ms  line %d"), "a named request shows its name: " .. text)
    -- Colored like the response bar: the status and method as blocks, the mark, the time.
    local row
    for i, l in ipairs(vim.api.nvim_buf_get_lines(buf, 0, -1, false)) do
        if l:find("  first  ", 1, true) then
            row = i - 1
        end
    end
    local groups = {}
    for _, m in ipairs(vim.api.nvim_buf_get_extmarks(buf, -1, { row, 0 }, { row, -1 }, { details = true })) do
        if m[4].hl_group then
            groups[m[4].hl_group] = true
        end
    end
    for _, g in ipairs({ "HurlPass", "HurlBadge2xx", "HurlBadgeGet", "HurlHeaderName", "HurlLogTime" }) do
        ok(groups[g], g .. " on the result line: " .. vim.inspect(groups))
    end
    eq("hurl-log", vim.bo[buf].syntax ~= "" and vim.bo[buf].syntax or vim.bo[buf].filetype)
    -- <CR> on a result opens its request.
    log.open()
    vim.api.nvim_win_set_cursor(0, { row + 1, 0 })
    local f, l = log.target()
    eq(root .. "/api.hurl", f)
    ok(l and l > 0, "the request's line")
    vim.cmd("close")
    -- :Hurl log shows it at the bottom, and again hides it.
    log.toggle()
    eq(buf, vim.api.nvim_get_current_buf())
    eq("log", vim.b.hurl_panel)
    log.toggle()
    eq(0, #vim.fn.win_findbuf(buf))
end)

test("run: from here to the end, a selection, session variables", function()
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    local n = #server.requests
    vim.api.nvim_win_set_cursor(0, { 15, 0 })
    run_and_wait({ file = root .. "/api.hurl", from_line = 15, show = false })
    eq(n + 1, #server.requests, "only the last request")
    eq("/xml", server.requests[#server.requests].path)
    -- A selection over the first two requests: both run, not the third.
    n = #server.requests
    local done = false
    local run = require("hurl.run")
    local orig = run.execute
    run.execute = function(req, cb)
        req.show = false
        return orig(req, function(...)
            done = true
            if cb then
                cb(...)
            end
        end)
    end
    vim.cmd("3,10Hurl send")
    wait(function()
        return done
    end, "the selection's run")
    run.execute = orig
    eq(n + 2, #server.requests, "two requests")
    eq("/users/default", server.requests[n + 1].path)
    local results = require("hurl.results")
    ok(results.get(root .. "/api.hurl", 15), "the last request keeps its earlier result")
    -- A session variable wins over settings.
    local state = require("hurl.state")
    state.set_variable(root, "who", "from-session")
    run_and_wait({ file = root .. "/api.hurl", at_line = 2, show = false })
    eq("/users/from-session", server.requests[#server.requests].path)
    state.remove_variable(root, "who")
    run_and_wait({ file = root .. "/api.hurl", at_line = 2, show = false })
    eq("/users/default", server.requests[#server.requests].path)
end, { tool = true })

test("run: watch runs the file on save", function()
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    local run = require("hurl.run")
    run.watch()
    ok(run.status():match("watch"), run.status())
    local n = #server.requests
    vim.api.nvim_buf_set_lines(0, 0, 0, false, { "# saved" })
    vim.cmd("silent write")
    wait(function()
        return #server.requests >= n + 2 and #run.active == 0
    end, "the run on save")
    run.watch()
    ok(not run.status():match("watch"), "stopped")
    n = #server.requests
    vim.cmd("silent write")
    vim.wait(300)
    eq(n, #server.requests, "no run after stopping")
    vim.api.nvim_buf_set_lines(0, 0, 1, false, {})
    vim.cmd("silent write")
end, { tool = true })

test("response: the body filter (JSONPath)", function()
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    vim.api.nvim_win_set_cursor(0, { 2, 0 })
    require("hurl.run").send()
    local response = require("hurl.response")
    wait(function()
        return response.s.result and response.s.result.line == 2 and response.s.result.source == "run"
    end, "the response")
    response.s.view = "body"
    response.s.filter = "$.user"
    response.draw()
    local text = table.concat(vim.api.nvim_buf_get_lines(response.s.buf, 0, -1, false), "\n")
    ok(text:match('"name": "Ann"'), text)
    ok(not text:match('"method"'), "only the user object")
    eq(nil, response.value_at_cursor(), "no paths in a filtered body")
    response.s.filter = "$.user.name"
    response.draw()
    eq({ "Ann" }, vim.api.nvim_buf_get_lines(response.s.buf, 0, -1, false), "a string shows as text")
    -- The prompt starts with "$.", so a whole JSONPath may come after it.
    local input = vim.ui.input
    vim.ui.input = function(_, cb)
        cb("$.$.user.name")
    end
    response.filter()
    vim.ui.input = input
    eq("$.user.name", response.s.filter, "a JSONPath typed after the prompt's $.")
    response.s.filter = "$.nope"
    response.draw()
    ok(vim.api.nvim_buf_get_lines(response.s.buf, 0, 1, false)[1]:match("nothing matches"), "no match")
    response.clear_filter()
    text = table.concat(vim.api.nvim_buf_get_lines(response.s.buf, 0, -1, false), "\n")
    ok(text:match('"method"'), "whole body again")
end, { tool = true })

test("cli: the scratch file", function()
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    require("hurl.cli").scratch()
    eq(root .. "/.hurl/cache/scratch.hurl", vim.api.nvim_buf_get_name(0))
    eq("hurl", vim.bo.filetype)
    eq(root, require("hurl.project").root(vim.api.nvim_buf_get_name(0)), "uses the project")
    ok(vim.tbl_contains(vim.api.nvim_buf_get_lines(0, 0, -1, false), "GET {{host}}"), "base URL variable")
    -- A send from the scratch file caches its result under .hurl/cache/.hurl/cache/: the
    -- scratch file still belongs to the project (its profile, variables and secrets).
    run_and_wait({ file = root .. "/.hurl/cache/scratch.hurl", at_line = 4, show = false })
    eq(1, vim.fn.isdirectory(root .. "/.hurl/cache/.hurl"), "the run left .hurl/cache/.hurl")
    eq(root, require("hurl.project").root(vim.api.nvim_buf_get_name(0)), "still the project")
end)

test("keys: <CR> sends and . sends again, <LocalLeader> keys, folds, gO", function()
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    -- Keys, not functions: what a user presses.
    local function maparg(lhs, mode)
        return vim.fn.maparg(lhs, mode or "n", false, true)
    end
    ok(maparg("<CR>").desc and maparg("<CR>").desc:match("Send"), "<CR> sends")
    ok(maparg("<CR>", "x").desc and maparg("<CR>", "x").desc:match("selected"), "<CR> in Visual mode")
    ok(maparg("\\r").desc, "<LocalLeader>r (\\ by default)")
    eq(vim.empty_dict(), maparg("<Space>hs"), "nothing on <leader>h (gitsigns uses it)")
    local response = require("hurl.response")
    vim.api.nvim_win_set_cursor(0, { 15, 0 })
    local n = #server.requests
    vim.api.nvim_feedkeys(vim.api.nvim_replace_termcodes("<CR>", true, false, true), "x", false)
    wait(function()
        return #server.requests == n + 1 and response.s.result and response.s.result.line == 15
    end, "<CR> sent the request")
    eq({ 15, 0 }, vim.api.nvim_win_get_cursor(0), "the cursor stays")
    wait(function()
        return #require("hurl.run").active == 0
    end)
    vim.api.nvim_win_set_cursor(0, { 2, 0 })
    vim.api.nvim_feedkeys(".", "x", false)
    wait(function()
        return #server.requests == n + 2
    end, ". sent again")
    eq("/users/default", server.requests[#server.requests].path, ". sends the request where it is pressed")
    eq(2, vim.fn.line("."))
    wait(function()
        return #require("hurl.run").active == 0
    end)
    -- Folds: one per request, sections inside.
    eq("expr", vim.wo.foldmethod)
    vim.cmd("normal! zx")
    eq(1, vim.fn.foldlevel(1), "the @name comment starts the first request's fold")
    eq(2, vim.fn.foldlevel(7), "[Asserts] is a fold inside it")
    eq(1, vim.fn.foldlevel(9))
    vim.cmd("normal zM")
    eq(1, vim.fn.foldclosed(3), "zM folds the first request from its comment")
    vim.cmd("normal zR")
    -- gO: the file's requests in the location list.
    require("hurl.nav").outline()
    local ll = vim.fn.getloclist(0)
    eq(3, #ll)
    eq("✓ first: GET /users/{{who}}", ll[1].text, "with its last result")
    vim.cmd("lclose")
end, { tool = true })

test("response: view keys, ]r/[r between results, <CR> back to the request", function()
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    run_and_wait({ file = root .. "/api.hurl" })
    local response = require("hurl.response")
    local src = vim.api.nvim_get_current_win()
    vim.api.nvim_set_current_win(response.s.win)
    local function press(k)
        vim.api.nvim_feedkeys(vim.api.nvim_replace_termcodes(k, true, false, true), "x", false)
    end
    press("2")
    eq("headers", response.s.view)
    press("1")
    eq("body", response.s.view)
    eq(9, response.s.result.line, "the failed request is shown")
    press("[r")
    eq(2, response.s.result.line)
    press("]r")
    eq(9, response.s.result.line)
    press("<CR>")
    eq(src, vim.api.nvim_get_current_win(), "back in the file")
    eq(9, vim.fn.line("."))
    -- The response key toggles: same request hides, another shows it.
    response.toggle()
    ok(not response.is_open(), "hidden")
    response.toggle()
    ok(response.is_open(), "shown again")
    vim.api.nvim_win_set_cursor(0, { 2, 0 })
    response.toggle()
    ok(response.is_open(), "another request: still open")
    eq(2, response.s.result.line)
end, { tool = true })

test("history: earlier runs, compare text", function()
    setup_project()
    run_and_wait({ file = root .. "/api.hurl", show = false })
    run_and_wait({ file = root .. "/api.hurl", show = false })
    local history = require("hurl.history")
    local runs = history.runs(root .. "/api.hurl")
    ok(#runs >= 2, "runs: " .. #runs)
    local rs = history.results_of(runs[1], root .. "/api.hurl")
    eq(2, rs[1].line)
    local text = history.as_text(rs[1])
    eq("HTTP 200", text[1])
    ok(vim.tbl_contains(text, '  "method": "GET",'), vim.inspect(text))
    eq(false, history.diff(rs[1], history.results_of(runs[2], root .. "/api.hurl")[1], "a", "b"), "same responses")
    local other = vim.deepcopy(rs[1])
    other.calls[1].response.bodyText = '{"changed": true}'
    history.diff(rs[1], other, "a", "b")
    eq(true, vim.wo.diff)
    vim.cmd("tabclose")
end, { tool = true })

test("cli: check, export, paste cURL", function()
    setup_project()
    vim.fn.writefile({ "{", '  "profilez": {}', "}" }, root .. "/.hurl/settings.json")
    vim.cmd("edit " .. root .. "/api.hurl")
    vim.fn.setqflist({})
    require("hurl.cli").check(root, true)
    wait(function()
        return #vim.fn.getqflist() > 0
    end, "check findings")
    ok(vim.fn.getqflist()[1].text:match("profilez"), vim.fn.getqflist()[1].text)
    vim.fn.setqflist({})
    require("hurl.cli").export("json")
    wait(function()
        return vim.api.nvim_buf_get_name(0):match("hurl://export/")
    end, "export")
    ok(vim.json.decode(table.concat(vim.api.nvim_buf_get_lines(0, 0, -1, false), "\n")).entries, "export json")
    vim.cmd("close")
    vim.fn.setreg('"', "curl -X POST http://127.0.0.1:" .. port .. "/things -H 'Accept: application/json'")
    vim.cmd("enew")
    vim.bo.filetype = "hurl"
    vim.api.nvim_buf_set_name(0, root .. "/pasted.hurl")
    require("hurl.cli").paste_curl('"')
    wait(function()
        return vim.api.nvim_buf_line_count(0) > 2
    end, "paste")
    local lines = vim.api.nvim_buf_get_lines(0, 0, -1, false)
    ok(vim.tbl_contains(lines, "POST {{host}}/things"), vim.inspect(lines))
end, { tool = true })

test("edit: .env values read back as written; secrets never go to a file", function()
    local edit = require("hurl.edit")
    -- Runs read values raw (no escapes) and type bare ones: quote rather than escape.
    eq('say "hi"', edit.dotenv_value('say "hi"'):sub(2, -2))
    eq('"007"', edit.dotenv_value("007"))
    eq("42", edit.dotenv_value("42"))
    eq("http://x/a", edit.dotenv_value("http://x/a"))
    eq(nil, (edit.dotenv_value("a\nb")))
    -- The line that counts is the last; export and CRLF are kept.
    eq("a=1\r\nexport a=3\r\nb=2\r\n", edit.dotenv_set("a=1\r\nexport a=2\r\nb=2\r\n", "a", "3"))
    eq("b=2\n", edit.dotenv_remove("a=1\nb=2\nexport a=3\n", "a"))
    -- A secret (requiredSecrets, secrets file) has no file target.
    local variables = require("hurl.variables")
    eq(nil, variables.target_of({ kind = "secret", secret = true, file = "/p/.hurl/settings.json" }, "t", "/p"))
end)

test("edit: a variable goes into its own file, not an open one with a longer name", function()
    local edit = require("hurl.edit")
    local dir = vim.fn.tempname() .. "/.hurl"
    vim.fn.mkdir(dir, "p")
    vim.fn.writefile({ "host=a", "k=1" }, dir .. "/.env")
    vim.fn.writefile({ "token=mine" }, dir .. "/.env.local")
    -- Only .env.local is open: vim.fn.bufnr(".env") would find it.
    vim.cmd("edit " .. dir .. "/.env.local")
    ok(edit.set_env(dir .. "/.env", "host", "b"))
    eq({ "host=b", "k=1" }, vim.fn.readfile(dir .. "/.env"), ".env")
    eq({ "token=mine" }, vim.fn.readfile(dir .. "/.env.local"), ".env.local")
    eq({ "token=mine" }, vim.api.nvim_buf_get_lines(0, 0, -1, false), "the open buffer")
    -- Edits not saved yet stay.
    vim.cmd("edit " .. dir .. "/.env")
    vim.api.nvim_buf_set_lines(0, -1, -1, false, { "unsaved=1" })
    ok(edit.set_env(dir .. "/.env", "host", "c"))
    eq({ "host=c", "k=1", "unsaved=1" }, vim.fn.readfile(dir .. "/.env"), "with the unsaved line")
    -- A file that can't be written says why.
    vim.bo.readonly = true
    local done, err = edit.set_env(dir .. "/.env", "host", "d")
    eq(nil, done)
    ok(err:find("E45", 1, true), err)
end)

test("variables: every level, what wins and what it overrides, session values", function()
    local ws = require("hurl.project").real(vim.fn.tempname())
    vim.fn.mkdir(ws .. "/.git", "p")
    vim.fn.mkdir(ws .. "/.hurl", "p")
    vim.fn.mkdir(ws .. "/pets/.hurl", "p")
    vim.fn.writefile({ "host=http://ws", "region=eu" }, ws .. "/.hurl/.env")
    vim.fn.writefile({ "host=http://pets" }, ws .. "/pets/.hurl/.env")
    vim.fn.writefile({ "GET {{host}}/x?r={{region}}" }, ws .. "/pets/a.hurl")
    vim.fn.writefile({
        "{",
        "  // kept",
        '  "profiles": { "dev": { "variables": { "region": "dev-eu" } } },',
        '  "variables": { "inline": { "team": "core" } }',
        "}",
    }, ws .. "/pets/.hurl/settings.json")
    -- A value from the environment has no file (the panel used to fail on it).
    vim.env.HURL_VARIABLE_zone = "z1"
    vim.env.HURL_SECRET_ci_token = "hidden"
    vim.env.HURL_VARIABLE_long = string.rep("abcdefghij", 8)
    vim.cmd("edit! " .. ws .. "/pets/a.hurl")
    local lsp = require("hurl.lsp")
    wait(function()
        return #lsp.clients({ bufnr = 0 }) > 0 and lsp.clients({ bufnr = 0 })[1].initialized
    end, "the language server")
    local variables = require("hurl.variables")
    variables.open(ws .. "/pets")
    local function text()
        return table.concat(vim.api.nvim_buf_get_lines(variables.s.buf, 0, -1, false), "\n")
    end
    wait(function()
        return text():find("This project", 1, true) ~= nil
    end, "the variables panel")
    local t = text()
    local wsn = vim.fn.fnamemodify(ws, ":t")
    ok(t:find("Levels, nearest first: " .. wsn .. "/pets → " .. wsn .. " (workspace)", 1, true), t)
    ok(t:find("This project · " .. vim.pesc(wsn) .. "/pets/.hurl\n   host%s+= http://pets") ~= nil, t)
    ok(t:find("↳ overrides http://ws", 1, true), t)
    ok(t:find("Inherited from " .. vim.fn.fnamemodify(ws, ":t") .. "/.hurl %(workspace%)\n   region%s+= eu") ~= nil, t)
    -- A session value wins over every level.
    require("hurl.state").set_variable(ws .. "/pets", "host", "http://mine")
    variables.render()
    t = text()
    ok(t:find("Session %(:Hurl var, this Neovim only%)\n   host%s+= http://mine") ~= nil, t)
    require("hurl.state").remove_variable(ws .. "/pets", "host")
    ok(t:find("Environment (HURL_VARIABLE_*)", 1, true), t)
    ok(t:find("· in profile dev: dev-eu", 1, true), "another profile's value isn't an override: " .. t)
    -- HURL_SECRET_ from the shell is a set secret, not a masked environment value.
    ok(t:find("✓ ci_token  from the shell", 1, true) and not t:find("<secret>", 1, true), t)
    -- Sources line up in one column per group, and a cut value shows in full on the cursor.
    local function col_of(pat)
        for _, l in ipairs(vim.split(t, "\n")) do
            if l:find(pat) then
                return vim.fn.strdisplaywidth(l:sub(1, l:find("system env", 1, true) or 0))
            end
        end
    end
    ok(col_of("^   long ") and col_of("^   long ") == col_of("^   zone "), "sources line up: " .. t)
    local pwin = vim.fn.win_findbuf(variables.s.buf)[1]
    for i, l in ipairs(vim.api.nvim_buf_get_lines(variables.s.buf, 0, -1, false)) do
        if l:match("^   long ") then
            vim.api.nvim_win_set_cursor(pwin, { i, 0 })
        end
    end
    variables.preview()
    local full = vim.api.nvim_buf_get_extmarks(
        variables.s.buf,
        vim.api.nvim_get_namespaces()["hurl.variables.full"],
        0,
        -1,
        { details = true }
    )
    local shown = ""
    for _, m in ipairs(full) do
        for _, vl in ipairs(m[4].virt_lines or {}) do
            shown = shown .. vim.trim(vl[1][1])
        end
    end
    eq(string.rep("abcdefghij", 8), shown)
    -- s starts from the value under the cursor.
    for i, l in ipairs(vim.api.nvim_buf_get_lines(variables.s.buf, 0, -1, false)) do
        if l:match("^   region ") then
            vim.api.nvim_win_set_cursor(vim.fn.win_findbuf(variables.s.buf)[1], { i, 0 })
        end
    end
    local input = vim.ui.input
    local asked
    vim.ui.input = function(o)
        asked = o
    end
    variables.set_session()
    vim.ui.input = input
    eq("eu", asked and asked.default)
    -- Editing writes where the value is stored, keeping the file's formatting.
    local pets = ws .. "/pets"
    local function find(name)
        for _, v in ipairs(variables.s.data.variables) do
            if v.name == name then
                return v.sources[1]
            end
        end
    end
    ok(variables.write(variables.target_of(find("host"), "host", pets), "host", "http://new"))
    eq({ "host=http://new" }, vim.fn.readfile(pets .. "/.hurl/.env"))
    ok(variables.write(variables.target_of(find("team"), "team", pets), "team", "platform"))
    local settings = table.concat(vim.fn.readfile(pets .. "/.hurl/settings.json"), "\n")
    ok(settings:find('"inline": { "team": "platform" }', 1, true) and settings:find("// kept", 1, true), settings)
    -- A new variable goes where it is placed: here the dev profile.
    local target
    for _, tg in ipairs(variables.targets(pets, variables.s.data.levels)) do
        if tg.label:find("profile dev", 1, true) then
            target = vim.tbl_extend("force", tg, { path = { "profiles", "dev", "variables", "timeout" } })
        end
    end
    ok(variables.write(target, "timeout", "30"))
    settings = table.concat(vim.fn.readfile(pets .. "/.hurl/settings.json"), "\n")
    ok(settings:find('"variables": { "timeout": 30, "region": "dev-eu" }', 1, true), settings)
    -- :Hurl var set NAME VALUE writes where NAME is stored (the workspace's region).
    variables.set_stored(pets, "region", "us")
    wait(function()
        return vim.fn.readfile(ws .. "/.hurl/.env")[2] == "region=us"
    end, "region written to the workspace's .env")
    vim.env.HURL_VARIABLE_zone = nil
    vim.env.HURL_SECRET_ci_token = nil
    vim.env.HURL_VARIABLE_long = nil
    variables.refresh()
    wait(function()
        return text():find("region%s+= us") ~= nil
    end, "the panel shows the new value")
    -- <CR> on a value goes to where it is set.
    for i, l in ipairs(vim.api.nvim_buf_get_lines(variables.s.buf, 0, -1, false)) do
        if l:match("^   region") then
            vim.api.nvim_win_set_cursor(0, { i, 0 })
        end
    end
    variables.goto_row()
    eq(ws .. "/.hurl/.env", vim.api.nvim_buf_get_name(0))
    eq(2, vim.api.nvim_win_get_cursor(0)[1])
    vim.cmd("only")
end)

test("lsp: starts, completes and hovers", function()
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    local lsp = require("hurl.lsp")
    wait(function()
        return #lsp.clients({ bufnr = 0 }) > 0 and lsp.clients({ bufnr = 0 })[1].initialized
    end, "the language server")
    local c = lsp.clients({ bufnr = 0 })[1]
    eq(vim.fs.normalize(root), c.config.root_dir)
    -- Suggestions pop up as you type, with no completion plugin.
    if vim.lsp.completion then
        if vim.fn.exists("+autocomplete") == 1 then
            eq("o", vim.bo.complete)
            eq(true, vim.bo.autocomplete)
        else
            -- Neovim 0.11 suggests after the server's trigger characters.
            ok(#vim.api.nvim_get_autocmds({ event = "InsertCharPre", buffer = 0 }) > 0, "suggestions as you type")
        end
    end
    -- Hover on {{host}} shows where it comes from.
    local params = { textDocument = { uri = vim.uri_from_bufnr(0) }, position = { line = 1, character = 7 } }
    local res = vim.lsp.buf_request_sync(0, "textDocument/hover", params, 10000)
    local text = vim.inspect(res)
    ok(text:match("127%.0%.0%.1"), text)
    -- Folding ranges, and quick fixes for a misspelled variable.
    local folds = vim.lsp.buf_request_sync(
        0,
        "textDocument/foldingRange",
        { textDocument = { uri = vim.uri_from_bufnr(0) } },
        10000
    )
    local _, fres = next(folds or {})
    ok(fres and fres.result and #fres.result > 0, vim.inspect(folds))
    vim.api.nvim_buf_set_lines(0, 1, 2, false, { "GET {{hots}}/users/{{who}}" })
    local diag = {
        range = { start = { line = 1, character = 4 }, ["end"] = { line = 1, character = 12 } },
        message = "Variable `hots` is used but not defined.",
    }
    local actions = vim.lsp.buf_request_sync(0, "textDocument/codeAction", {
        textDocument = { uri = vim.uri_from_bufnr(0) },
        range = diag.range,
        context = { diagnostics = { diag } },
    }, 10000)
    ok(vim.inspect(actions):match("Change to {{host}}"), vim.inspect(actions))
    vim.cmd("edit! " .. root .. "/api.hurl")
    -- The .env file gets the server too.
    vim.cmd("edit " .. root .. "/.hurl/.env")
    wait(function()
        return #lsp.clients({ bufnr = 0 }) > 0
    end, "the server in .env")
    local mine = vim.tbl_filter(function(cl)
        return cl.config.root_dir == vim.fs.normalize(root)
    end, lsp.clients())
    eq(1, #mine, "one server per project")
end, { tool = true })

test("dap: debugs a file and stops at a request", function()
    local dap = require("dap")
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    local stopped, terminated = nil, false
    dap.listeners.after.event_stopped["hurl-test"] = function(_, body)
        stopped = body
    end
    dap.listeners.after.event_terminated["hurl-test"] = function()
        terminated = true
    end
    require("hurl.dap").debug({ file = root .. "/api.hurl", stop_at_line = 9 })
    wait(function()
        return stopped ~= nil
    end, "a stop")
    local session = dap.session()
    ok(session, "session")
    local frame = session.current_frame
    wait(function()
        return session.current_frame ~= nil
    end, "a frame")
    eq(9, session.current_frame.line)
    dap.terminate()
    wait(function()
        return terminated or dap.session() == nil
    end, "the end")
end, { tool = true, dap = true })

test("dap: session variables reach the debugger", function()
    local dap = require("dap")
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    local state = require("hurl.state")
    local project = require("hurl.project").root(root .. "/api.hurl")
    local got
    local run = dap.run
    dap.run = function(conf)
        got = conf
    end
    require("hurl.dap").debug({ file = root .. "/api.hurl" })
    eq(nil, got.variables, "none set")
    state.set_variable(project, "user", "ada")
    require("hurl.dap").debug({ file = root .. "/api.hurl" })
    dap.run = run
    state.remove_variable(project, "user")
    eq({ user = "ada" }, got.variables)
end, { tool = true, dap = true })

test("dap: steps inside a request and takes Hurl in the REPL", function()
    local dap = require("dap")
    setup_project()
    vim.cmd("edit! " .. root .. "/api.hurl")
    local stops = 0
    dap.listeners.after.event_stopped["hurl-inside"] = function()
        stops = stops + 1
    end
    require("hurl.dap").debug({ file = root .. "/api.hurl", stop_at_line = 9 })
    wait(function()
        local s = dap.session()
        return stops == 1 and s and s.current_frame
    end, "a stop")
    local session = dap.session()
    dap.step_into()
    wait(function()
        return stops == 2 and session.current_frame and session.current_frame.name == "Ready to send"
    end, "the request before it is sent")

    require("dap.repl").open()
    local function repl_says(text, input)
        require("dap.repl").execute(input)
        wait(function()
            for _, buf in ipairs(vim.api.nvim_list_bufs()) do
                if vim.bo[buf].filetype == "dap-repl" then
                    local lines = table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), "\n")
                    return lines:find(text, 1, true) ~= nil
                end
            end
        end, input .. ": " .. text)
    end
    repl_says("200 in ", "GET {{host}}/users/1")
    repl_says("passed", "status == 200")
    dap.listeners.after.event_stopped["hurl-inside"] = nil
    dap.terminate()
    wait(function()
        return dap.session() == nil
    end, "the end")
end, { tool = true, dap = true })

-- ---------------------------------------------------------------------------
-- Odd input, edits and layouts
-- ---------------------------------------------------------------------------

--- A finished result to show, with one answered call.
local function odd_result(more)
    local file = vim.fn.tempname() .. ".hurl"
    vim.fn.writefile({ "GET http://h/a", "HTTP 200" }, file)
    return vim.tbl_extend("force", {
        file = file,
        line = 1,
        index = 1,
        calls = {
            {
                request = { method = "GET", url = "http://h/a", headers = {} },
                response = {
                    status = 200,
                    http_version = "HTTP/1.1",
                    headers = { { name = "X", value = "a\nb" } },
                    cookies = { { name = "c", value = "v\n1" } },
                    certificate = { subject = "s", subject_alt_name = { "a", "b" } },
                    bodyText = "{}",
                },
                timings = {},
            },
        },
        asserts = { { success = false, test = "t", message = "a\nb" }, { line = 99, success = true } },
        captures = { { name = "a", value = "l1\nl2" }, { name = "n" } },
        time = 3,
        source = "run",
    }, more or {})
end

test("project: values are written as Hurl reads them", function()
    local project = require("hurl.project")
    eq('"http://x/y"', project.literal("http://x/y"), "no \\/")
    local escaped = project.literal("a\\b\nq\27")
    ok(escaped:find("a\\\\b\\nq\\u{1b}", 1, true), escaped)
    ok(not project.literal("{{user}}"):find("{{", 1, true), "text in braces isn't a variable")
end)

test("project: sections go before a response body and after commented lines", function()
    local project = require("hurl.project")
    local function insert(text)
        local lines = vim.split(text, "\n")
        local at, new = project.section_insertion(lines, project.entries(lines)[1], "Asserts", "NEW", 200)
        for i = #new, 1, -1 do
            table.insert(lines, at + 1, new[i])
        end
        return table.concat(lines, "\n")
    end
    eq(
        "GET http://x\nHTTP 200 # ok\n[Asserts] # c\na == 1\nNEW",
        insert("GET http://x\nHTTP 200 # ok\n[Asserts] # c\na == 1")
    )
    local body = insert('GET http://x\nHTTP 200\n{"a":1}')
    ok(body:find("NEW", 1, true) < body:find('{"a"', 1, true), body)
    -- A section's name inside a body is text.
    local fenced = insert("GET http://x\nHTTP 200\n```\n[Asserts]\nx\n```")
    ok(fenced:find("NEW", 1, true) < fenced:find("```", 1, true), fenced)
end)

test("edit: settings stay valid JSON, whatever is typed", function()
    local edit = require("hurl.edit")
    for _, text in ipairs({ "007", "1.", "a/b", "-0", "1e5", 'q"x', "true" }) do
        ok(pcall(vim.json.decode, "[" .. edit.typed(text) .. "]"), text .. ": " .. edit.typed(text))
    end
    eq('"007"', edit.typed("007"))
    eq('"1e5"', edit.dotenv_value("1e5"))
    -- `variables` isn't an object: refused, not written twice.
    eq(nil, (edit.json_set('{"variables": 5}', { "variables", "inline", "x" }, "1")))
end)

test("jsonpath: brackets in quotes, name lists, either-or, a bad pattern", function()
    local query = require("hurl.jsonpath").query
    local doc = vim.json.decode('{"a]b":1,"x":[{"n":"p]q"},{"n":2},{"n":3}],"e":5}')
    local function found(path)
        local good, matches = pcall(query, doc, path)
        ok(good, path .. ": " .. tostring(matches))
        return matches and #matches or 0
    end
    eq(1, found("$['a]b']"))
    eq(1, found("$.x[?(@.n=='p]q')]"))
    eq(2, found("$['a]b','e']"))
    eq(2, found("$.x[?(@.n==2 || @.n=='p]q')]"))
    eq(0, found("$.x[?(@.n=~/[/)]"))
end)

test("response: every view shows values with line breaks", function()
    local response = require("hurl.response")
    for _, view in ipairs(response.views) do
        local good, err = pcall(response.show, odd_result(), view)
        ok(good, view .. ": " .. tostring(err))
        good, err = pcall(response.show, odd_result({ calls = {}, skipped = "why\nnot" }), view)
        ok(good, view .. ", skipped: " .. tostring(err))
    end
    response.close()
end)

test("response, log: closing the only window shows another buffer", function()
    local response, log = require("hurl.response"), require("hurl.log")
    response.show(odd_result())
    vim.api.nvim_set_current_win(response.s.win)
    vim.cmd("only")
    response.close()
    ok(not response.is_open(), "response closed")
    log.open()
    vim.cmd("only")
    log.toggle()
    ok(vim.bo.filetype ~= "hurl-log" and not vim.api.nvim_buf_get_name(0):match("hurl://log"), "log closed")
end)

test("log: works again after :bdelete", function()
    local log = require("hurl.log")
    log.open()
    vim.cmd("bdelete!")
    log.start("again")("a\nb\n")
    log.open()
    ok(vim.fn.maparg("q", "n") ~= "" or vim.fn.maparg("q", "n", false, true).callback, "its keys are back")
    ok(table.concat(vim.api.nvim_buf_get_lines(0, 0, -1, false), "\n"):find("again", 1, true), "and its text")
    log.toggle()
end)

test("pick: text with line breaks, nothing to pick", function()
    local pick = require("hurl.pick")
    local answered, got = false, "unset"
    pick.select({}, { prompt = "x" }, function(item)
        answered, got = true, item
    end)
    wait(function()
        return answered
    end, "an answer")
    eq(nil, got)
    pick.select({ "a\nb" }, { prompt = "x\ny" }, function() end)
    vim.api.nvim_win_close(0, true)
    pick.input({ prompt = "x\ny", default = "a\nb" }, function() end)
    vim.cmd("stopinsert")
    vim.api.nvim_win_close(0, true)
end)

test("commands: files and values with spaces, a profile that doesn't exist", function()
    setup_project()
    vim.fn.writefile({ '{ "profiles": { "my prof": {} } }' }, root .. "/.hurl/settings.json")
    vim.cmd("edit " .. root .. "/api.hurl")
    local run, state = require("hurl.run"), require("hurl.state")
    local execute, req = run.execute, nil
    run.execute = function(r)
        req = r
    end
    local good, err = pcall(vim.cmd, "Hurl run my file.hurl")
    run.execute = execute
    ok(good, err)
    ok(req.file:match("my file%.hurl$"), req.file)
    vim.cmd([[Hurl var session X a  b\c "q"]])
    eq([[a  b\c "q"]], state.variables(root).X)
    state.remove_variable(root, "X")
    vim.cmd("Hurl profile my prof")
    eq("my prof", state.profile(root))
    vim.cmd("Hurl profile nope")
    eq("my prof", state.profile(root), "an unknown profile changes nothing")
    state.set_profile(root, nil)
end)

test("run: edits made while it runs keep results on their requests", function()
    setup_project()
    local file = root .. "/moving.hurl"
    vim.fn.writefile({ "GET {{host}}/slow/500", "HTTP 200", "", "GET {{host}}/status/500", "HTTP 200" }, file)
    vim.cmd("edit " .. file)
    local run, results = require("hurl.run"), require("hurl.results")
    local done = false
    run.execute({ file = file }, function()
        done = true
    end)
    vim.wait(150)
    vim.api.nvim_buf_set_lines(0, 0, 0, false, { "# a", "# b" })
    wait(function()
        return done
    end, "the run")
    ok(results.get(file, 3), "the first request's result")
    ok(results.get(file, 6), "the second's")
    eq(nil, results.get(file, 4))
    -- `R` sends the request it shows, not what now stands on its old line.
    server.requests = {}
    done = false
    vim.api.nvim_create_autocmd("User", {
        pattern = "HurlRunPost",
        once = true,
        callback = function()
            done = true
        end,
    })
    require("hurl.response").show(results.get(file, 6))
    require("hurl.response").rerun()
    wait(function()
        return done
    end, "the rerun")
    eq(
        { "/status/500" },
        vim.tbl_map(function(r)
            return r.path
        end, server.requests)
    )
end, { tool = true })

test("run: two runs of a file keep their own running marks", function()
    setup_project()
    local file = root .. "/both.hurl"
    vim.fn.writefile({ "GET {{host}}/slow/900", "", "GET {{host}}/slow/50" }, file)
    vim.cmd("edit " .. file)
    local run, results, n = require("hurl.run"), require("hurl.results"), 0
    for _, line in ipairs({ 1, 3 }) do
        run.execute({ file = file, at_line = line }, function()
            n = n + 1
        end)
    end
    wait(function()
        return n == 1
    end, "the quick one")
    local texts = vim.tbl_map(function(m)
        return (m[2] + 1) .. m[4].virt_text[1][1]
    end, vim.api.nvim_buf_get_extmarks(0, results.ns_marks, 0, -1, { details = true }))
    ok(vim.tbl_contains(texts, "1  ⋯ running"), vim.inspect(texts))
    wait(function()
        return n == 2
    end, "the slow one")
end, { tool = true })

test("run: a folder with several projects makes one list, and reruns whole", function()
    setup_project()
    local ws = root
    for _, name in ipairs({ "pa", "pb" }) do
        vim.fn.mkdir(ws .. "/" .. name .. "/.hurl", "p")
        vim.fn.writefile({ "host=http://127.0.0.1:" .. port }, ws .. "/" .. name .. "/.hurl/.env")
        vim.fn.writefile({ "GET {{host}}/status/500", "HTTP 200" }, ws .. "/" .. name .. "/f.hurl")
    end
    vim.fn.delete(ws .. "/api.hurl")
    local n = 0
    local id = vim.api.nvim_create_autocmd("User", {
        pattern = "HurlRunPost",
        callback = function()
            n = n + 1
        end,
    })
    vim.fn.setqflist({})
    require("hurl.run").run_folder(ws)
    wait(function()
        return n >= 2 and #vim.fn.getqflist() == 2
    end, "both projects' failures")
    server.requests, n = {}, 0
    require("hurl.run").rerun()
    wait(function()
        return n >= 2 and #server.requests == 2
    end, "both again")
    vim.api.nvim_del_autocmd(id)
    vim.cmd("cclose")
end, { tool = true })

test("run: two projects ask for their secrets one at a time", function()
    local base = vim.fn.tempname()
    local asked, answer = {}, nil
    local pick, run = require("hurl.pick"), require("hurl.run")
    local input = pick.input
    pick.input = function(o, cb)
        table.insert(asked, o.prompt)
        answer = cb
    end
    for _, name in ipairs({ "SA", "SB" }) do
        vim.fn.mkdir(base .. "/" .. name .. "/.hurl", "p")
        vim.fn.writefile(
            { '{"variables":{"requiredSecrets":["' .. name .. '"]}}' },
            base .. "/" .. name .. "/.hurl/settings.json"
        )
        run.ensure_secrets(base .. "/" .. name, function() end)
    end
    vim.wait(50)
    eq(1, #asked, "one prompt")
    answer("v")
    vim.wait(1000, function()
        return #asked == 2
    end)
    eq(2, #asked, "then the other")
    answer("v")
    pick.input = input
end)

test("run: a request with skip: true isn't a failure, and sending it says why nothing went", function()
    setup_project()
    local file = root .. "/skip.hurl"
    vim.fn.writefile({ "GET {{host}}/a", "[Options]", "skip: true", "", "GET {{host}}/b" }, file)
    vim.cmd("edit " .. file)
    run_and_wait({ file = file })
    local results = require("hurl.results")
    eq(nil, results.get(file, 1))
    ok(results.get(file, 5), "the other one ran")
    eq(0, #vim.diagnostic.get(0, { namespace = vim.api.nvim_create_namespace("hurl.asserts") }))
    run_and_wait({ file = file, at_line = 1 })
    ok(last_note():find("skip: true", 1, true), last_note())
end, { tool = true })

test("run: quitting Neovim stops its runs", function()
    setup_project()
    local killed
    local run = require("hurl.run")
    local r = {
        obj = {
            kill = function(_, signal)
                killed = signal
            end,
        },
    }
    table.insert(run.active, r)
    vim.api.nvim_exec_autocmds("VimLeavePre", { group = "hurl.run" })
    table.remove(run.active)
    eq(15, killed)
end)

test("cli: paste cURL from one line takes that line, not the clipboard", function()
    setup_project()
    vim.fn.setreg('"', "curl http://127.0.0.1:" .. port .. "/clipboard")
    vim.cmd("edit " .. root .. "/line.hurl")
    vim.api.nvim_buf_set_lines(0, 0, -1, false, { "curl http://127.0.0.1:" .. port .. "/line" })
    vim.cmd("1,1Hurl paste-curl")
    wait(function()
        return not vim.api.nvim_buf_get_lines(0, 0, 1, false)[1]:match("^curl")
    end, "the request")
    local text = table.concat(vim.api.nvim_buf_get_lines(0, 0, -1, false), "\n")
    ok(text:find("/line", 1, true) and not text:find("/clipboard", 1, true), text)
end, { tool = true })

test("dap: asks for the secrets a file needs before it starts", function()
    setup_project()
    vim.fn.writefile({ '{"variables":{"requiredSecrets":["TOK"]}}' }, root .. "/.hurl/settings.json")
    vim.fn.writefile({ "GET {{host}}/a", "Authorization: {{TOK}}" }, root .. "/s.hurl")
    vim.cmd("edit " .. root .. "/s.hurl")
    local pick, asked = require("hurl.pick"), nil
    local input = pick.input
    pick.input = function(o, cb)
        asked = o.prompt
        cb(nil)
    end
    require("hurl.dap").debug_to_cursor()
    vim.wait(200)
    pick.input = input
    ok(asked and asked:find("TOK", 1, true), tostring(asked))
    eq(nil, require("dap").session(), "cancelled: nothing started")
end, { tool = true, dap = true })

-- Documentation (scripts/gen-docs.py checks that nothing is missing from it)
-- ---------------------------------------------------------------------------

test("help: tags are unique and every |link| goes somewhere", function()
    local doc = tmp .. "/help/doc"
    vim.fn.mkdir(doc, "p")
    local files = vim.fn.glob(plugin .. "/doc/*.txt", true, true)
    ok(#files >= 5, "help files")
    for _, f in ipairs(files) do
        vim.fn.writefile(vim.fn.readfile(f), doc .. "/" .. vim.fs.basename(f))
    end
    -- Fails on a duplicate tag.
    vim.cmd.helptags(vim.fn.fnameescape(doc))
    local tags = {}
    for _, dir in ipairs({ doc, vim.env.VIMRUNTIME .. "/doc" }) do
        for _, l in ipairs(vim.fn.readfile(dir .. "/tags")) do
            tags[l:match("^[^\t]+")] = true
        end
    end
    local broken = {}
    for _, f in ipairs(files) do
        local code = false
        for i, l in ipairs(vim.fn.readfile(f)) do
            code = code and not l:match("^<")
            if not code then
                for tag in l:gmatch("|([^|%s]+)|") do
                    if not tags[tag] then
                        table.insert(broken, vim.fs.basename(f) .. ":" .. i .. " " .. tag)
                    end
                end
                code = l:match("^>%a*$") ~= nil or l:match(" >%a*$") ~= nil
            end
        end
    end
    eq({}, broken, "links to missing tags")
end)

test("project: a hook's subfolders and the files it runs are searched for secrets", function()
    local project = require("hurl.project")
    local dir = vim.uv.fs_realpath(vim.fn.tempname():match("^(.*)/")) .. "/secret-hooks"
    vim.fn.mkdir(dir .. "/.hurl/scripts/lib", "p")
    vim.fn.writefile({ '{ "variables": { "requiredSecrets": ["CLIENT_SECRET"] } }' }, dir .. "/.hurl/settings.json")
    vim.fn.writefile({ "GET http://h/orders" }, dir .. "/orders.hurl")
    vim.fn.writefile({ "POST http://h/token", "[Form]", "s: {{CLIENT_SECRET}}" }, dir .. "/_token.hurl")
    -- A folder in scripts/ is no script: reading it must not stop the run.
    eq(false, project.secret_used(dir, "CLIENT_SECRET", { dir .. "/orders.hurl" }))
    vim.fn.writefile({ 'hurl.run("_token.hurl");' }, dir .. "/.hurl/scripts/lib/auth.js")
    eq(true, project.secret_used(dir, "CLIENT_SECRET", { dir .. "/orders.hurl" }))
end)

test("results: tries of a retried request are one result, repeats are not", function()
    local results = require("hurl.results")
    local function result(index, line, success)
        return { index = index, line = line, calls = { {} }, asserts = { { line = line + 1, success = success } } }
    end
    local lines = { "GET http://h/a", "[Options]", "retry: 5", "HTTP 200", "", "GET http://h/b", "[Options]" }
    vim.list_extend(lines, { "repeat: 2", "HTTP 200" })
    local rs = results.settle({
        result(1, 1, false),
        result(1, 1, false),
        result(1, 1, true),
        result(2, 6, false),
        result(2, 6, true),
    }, lines)
    eq(3, #rs)
    eq(2, rs[1].retries)
    eq(false, results.failed(rs[1]))
    eq(true, results.failed(rs[2]))
    -- The last try failed too: a failure, once.
    rs = results.settle({ result(1, 1, false), result(1, 1, false) }, lines)
    eq({ 1, 1, true }, { #rs, rs[1].retries, results.failed(rs[1]) })
end)

test("results: a wrong status says both sides", function()
    local message = "Assert status code\n  --> a.hurl:4:6\n   |\n   | GET http://h\n   | ...\n 4 | HTTP 201\n"
        .. "   |      ^^^ actual value is <422>\n   |"
    eq("Status is 422, expected 201", require("hurl.results").short_message(message))
end)

--- A project with a request whose hook fails on line 2 of its script.
local function hooked_project()
    setup_project()
    vim.fn.mkdir(root .. "/.hurl/scripts", "p")
    local script = root .. "/.hurl/scripts/check.js"
    vim.fn.writefile({ 'console.log("seen", 1);', 'test("teapot", () => expect(response.status).toBe(418));' }, script)
    local file = root .. "/hooked.hurl"
    vim.fn.writefile({ "# @name hooked", "# @after check.js", "GET {{host}}/user", "HTTP 200" }, file)
    vim.cmd("edit " .. file)
    return file, script
end

test("scripts: a failed check shows on the script's line, and is one key away", function()
    local file, script = hooked_project()
    local results, response = require("hurl.results"), require("hurl.response")
    run_and_wait({ file = file, at_line = 3 })
    local r = results.get(file, 3)
    local item = results.quickfix_item(r, r.asserts[#r.asserts])
    eq({ script, 2 }, { results.norm(item.filename), item.lnum })
    ok(item.text:match("^test teapot: expected 200"), item.text)
    -- <CR> on the message in the Asserts view opens the script there.
    vim.api.nvim_set_current_win(response.s.win)
    vim.fn.search("check.js:2")
    response.log_enter()
    eq(script, results.norm(vim.api.nvim_buf_get_name(0)))
    eq(2, vim.api.nvim_win_get_cursor(0)[1])
    local ns = require("hurl.scripts").ns
    wait(function()
        return #vim.diagnostic.get(0, { namespace = ns }) == 1
    end, "the script's diagnostic")
    eq(1, vim.diagnostic.get(0, { namespace = ns })[1].lnum)
    -- What it logged is in the log view.
    response.set_view("log")
    local text = table.concat(vim.api.nvim_buf_get_lines(response.s.buf, 0, -1, false), "\n")
    ok(text:find("seen 1  ← check.js", 1, true), text)
    -- Sending from the script runs the request again, with the unsaved fix.
    vim.api.nvim_buf_set_lines(0, 1, 2, false, { 'test("teapot", () => expect(response.status).toBe(200));' })
    require("hurl.run").send()
    wait(function()
        return not results.failed(results.get(file, 3))
    end, "the rerun")
    eq(false, vim.bo.modified)
    eq({}, vim.diagnostic.get(0, { namespace = ns }))
end, { tool = true })

test("run: watch also runs the file when one of its scripts is saved", function()
    local file, script = hooked_project()
    local run = require("hurl.run")
    local ran = 0
    local id = vim.api.nvim_create_autocmd("User", {
        pattern = "HurlRunPost",
        callback = function()
            ran = ran + 1
        end,
    })
    local watched = vim.api.nvim_get_current_buf()
    run.watch()
    vim.cmd("edit " .. script)
    vim.cmd("silent write")
    vim.cmd("silent write")
    wait(function()
        return ran > 0
    end, "the run")
    vim.wait(300)
    eq(1, ran, "saves close together are one run")
    -- A file that no run reads starts none.
    vim.cmd("edit " .. root .. "/notes.txt")
    vim.cmd("silent write")
    vim.wait(300)
    eq(1, ran)
    vim.cmd("buffer " .. watched)
    run.watch()
    vim.api.nvim_del_autocmd(id)
    eq(file, vim.api.nvim_buf_get_name(0))
end, { tool = true })

test("run: a request that lacks a captured variable says where it comes from", function()
    setup_project()
    local file = root .. "/chain.hurl"
    vim.fn.writefile({
        "# @name first",
        "GET {{host}}/user",
        "HTTP 200",
        "[Captures]",
        'made_here: jsonpath "$.user.id"',
        "",
        "GET {{host}}/user/{{made_here}}",
        "HTTP 200",
    }, file)
    vim.cmd("edit " .. file)
    run_and_wait({ file = file, at_line = 7 })
    local response = require("hurl.response")
    for _, view in ipairs({ "body", "headers", "request", "asserts" }) do
        response.set_view(view)
        local text = table.concat(vim.api.nvim_buf_get_lines(response.s.buf, 0, -1, false), "\n")
        ok(text:find("on line 2 captures it. \\t on this request", 1, true), view .. ": " .. text)
    end
end, { tool = true })

test("run: copy as cURL doesn't pass off an edited request's old command", function()
    local file = hooked_project()
    local pick = require("hurl.pick")
    run_and_wait({ file = file, at_line = 3 })
    vim.cmd("buffer " .. require("hurl.project").buffer(file))
    vim.api.nvim_win_set_cursor(0, { 3, 0 })
    vim.fn.setreg('"', "")
    require("hurl.run").copy_curl()
    ok(vim.fn.getreg('"'):match("/user"), "unchanged: copied at once")
    vim.api.nvim_buf_set_lines(0, 2, 3, false, { "GET {{host}}/user?new=1" })
    local orig, offered = pick.select, nil
    pick.select = function(items, _, cb)
        offered = items
        cb("Send it and copy")
    end
    require("hurl.run").copy_curl()
    pick.select = orig
    eq({ "Send it and copy", "Copy it as it was sent", "Cancel" }, offered)
    wait(function()
        return vim.fn.getreg('"'):find("new=1", 1, true)
    end, "the new command")
end, { tool = true })

test("run: rerun failed runs only the files with failures", function()
    setup_project()
    vim.fn.writefile({ "GET {{host}}/status/500", "HTTP 200" }, root .. "/bad.hurl")
    vim.fn.writefile({ "GET {{host}}/user", "HTTP 200" }, root .. "/good.hurl")
    local run = require("hurl.run")
    run_and_wait({ files = { root .. "/bad.hurl", root .. "/good.hurl" }, root = root })
    local execute, asked = run.execute, nil
    run.execute = function(req)
        asked = req
    end
    run.rerun(true)
    run.execute = execute
    eq({ root .. "/bad.hurl" }, asked.files)
end, { tool = true })

test("nav: gd anywhere on a hook comment, and find by name", function()
    local file, script = hooked_project()
    local nav, results = require("hurl.nav"), require("hurl.results")
    vim.api.nvim_win_set_cursor(0, { 2, 0 })
    nav.definition()
    eq(script, results.norm(vim.api.nvim_buf_get_name(0)))
    nav.find("hooked")
    eq(file, results.norm(vim.api.nvim_buf_get_name(0)))
    eq(3, vim.api.nvim_win_get_cursor(0)[1])
end)

test("cli: a new file starts at its name's path, and init goes on to it", function()
    setup_project()
    vim.cmd("edit " .. root .. "/api.hurl")
    require("hurl.cli").new_request("invoices")
    eq({ "GET {{host}}/invoices", "HTTP 200" }, vim.api.nvim_buf_get_lines(0, 0, -1, false))
    local pick = require("hurl.pick")
    local orig, prompts = pick.input, {}
    local dir = root .. "/fresh"
    pick.input = function(o, cb)
        table.insert(prompts, o.prompt)
        cb(#prompts == 1 and "http://h" or "users")
    end
    require("hurl.cli").init(dir)
    wait(function()
        return #prompts == 2
    end, "the first request's name")
    pick.input = orig
    eq({ "GET {{host}}/users", "HTTP 200" }, vim.api.nvim_buf_get_lines(0, 0, -1, false))
    ok(last_note():find("fresh", 1, true), last_note())
end, { tool = true })

test("cli: init in a folder with Hurl files finds their variables and asks nothing", function()
    setup_project()
    local dir = root .. "/existing"
    vim.fn.mkdir(dir, "p")
    vim.fn.writefile({ "GET {{url}}/{{tenant}}" }, dir .. "/a.hurl")
    vim.fn.writefile({ "url=http://localhost:1" }, dir .. "/vars.env")
    local pick = require("hurl.pick")
    local orig, asked = pick.input, 0
    pick.input = function()
        asked = asked + 1
    end
    require("hurl.cli").init(dir)
    pick.input = orig
    local path = dir .. "/.hurl/settings.json"
    wait(function()
        return vim.api.nvim_buf_get_name(0):match("%.hurl/%.env$") ~= nil
    end, "the new .env", 10000)
    eq(0, asked)
    eq({ "vars.env" }, vim.json.decode(table.concat(vim.fn.readfile(path), "\n")).variables.files)
    ok(vim.tbl_contains(vim.fn.readfile(dir .. "/.hurl/.env"), "# tenant="), "lists the missing name")
    vim.cmd("bwipeout!")
end, { tool = true })

test("help: :Tutor hurl opens", function()
    vim.cmd("runtime plugin/tutor.vim")
    vim.cmd("Tutor hurl")
    eq("tutor", vim.bo.filetype)
    ok(vim.api.nvim_buf_line_count(0) > 100, "the tutorial's text")
    vim.cmd("bwipeout!")
end)

-- ---------------------------------------------------------------------------

local grep = vim.env.HURL_TEST_GREP
local passed, failed, skipped = 0, 0, 0
for _, t in ipairs(tests) do
    local skip_names = vim.env.HURL_TEST_SKIP and vim.split(vim.env.HURL_TEST_SKIP, ",") or {}
    local skip_this = false
    for _, sn in ipairs(skip_names) do
        if sn ~= "" and t.name:find(sn, 1, true) then
            skip_this = true
        end
    end
    if skip_this or (grep and grep ~= "" and not t.name:find(grep, 1, true)) then
        goto continue
    end
    if (t.opts.tool and not has_tool) or (t.opts.dap and not pcall(require, "dap")) then
        skipped = skipped + 1
        print("SKIP " .. t.name)
        goto continue
    end
    notes = {}
    io.stderr:write("...  " .. t.name .. "\r")
    do
        local good, err = xpcall(t.fn, debug.traceback)
        if good then
            passed = passed + 1
            print("ok   " .. t.name)
        else
            failed = failed + 1
            print("FAIL " .. t.name .. "\n" .. tostring(err))
            for _, n in ipairs(notes) do
                print("     note: " .. tostring(n.msg))
            end
        end
    end
    pcall(vim.cmd, "silent! %bwipeout!")
    ::continue::
end
print(string.format("\n%d passed, %d failed, %d skipped (Neovim %s)", passed, failed, skipped, tostring(vim.version())))
server.stop()
os.exit(failed == 0 and 0 or 1)
