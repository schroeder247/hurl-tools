--- The :Hurl command and its subcommands.
local M = {}

local function run()
    return require("hurl.run")
end

local function notify(msg, level)
    vim.notify(msg, level or vim.log.levels.INFO, { title = "Hurl" })
end

local function secret(args)
    local project = require("hurl.project")
    local state = require("hurl.state")
    local root = project.current_root()
    local action, name = args[1], args[2]
    if action == "set" then
        local function set(n)
            if not n or n == "" then
                return
            end
            require("hurl.pick").input(
                { prompt = "Value of " .. n .. " (this session only): ", secret = true },
                function(value)
                    if value and value ~= "" then
                        state.set_secret(root, n, value)
                        notify("Secret " .. n .. " is set for this session.")
                    end
                end
            )
        end
        if name then
            return set(name)
        end
        local required = project.required_secrets(root)
        if #required > 0 then
            return require("hurl.pick").select(required, { prompt = "Secret to set" }, set)
        end
        return require("hurl.pick").input({ prompt = "Secret name: " }, set)
    elseif action == "remove" then
        if not name then
            local names = vim.tbl_keys(state.secrets(root))
            if #names == 0 then
                return notify("No secrets set in this session.")
            end
            return require("hurl.pick").select(names, { prompt = "Secret to remove" }, function(n)
                if n then
                    state.remove_secret(root, n)
                    notify("Removed " .. n)
                end
            end)
        end
        state.remove_secret(root, name)
        notify("Removed " .. name)
    else
        local lines = {}
        for _, n in ipairs(project.required_secrets(root)) do
            table.insert(lines, (state.has_secret(root, n) and "✓ " or "✗ ") .. n .. "  (required)")
        end
        for n in pairs(state.secrets(root)) do
            if not vim.tbl_contains(project.required_secrets(root), n) then
                table.insert(lines, "✓ " .. n)
            end
        end
        if #lines == 0 then
            lines = { "No secrets. :Hurl secret set <name> sets one for this session." }
        end
        notify(table.concat(lines, "\n"))
    end
end

--- :Hurl var set NAME VALUE (where it is stored) | :Hurl var session NAME VALUE | :Hurl var remove NAME | :Hurl var [list]
local function variable(args, opts)
    local project = require("hurl.project")
    local state = require("hurl.state")
    local root = project.current_root()
    local action = args[1]
    -- The value as typed: its spaces and backslashes are part of it.
    local typed = opts and opts.rest and opts.rest:match("^%S+%s+%S+%s(.*)$")
    if args[2] and #args == 2 and args[2]:find("=", 1, true) then
        -- NAME=VALUE works too.
        args[2], typed = args[2]:match("^([^=]*)=(.*)$")
    end
    if args[2] and action ~= "remove" and not args[2]:match("^[%w_%-]+$") then
        return notify("A variable's name has letters, digits, _ and -: " .. args[2], vim.log.levels.WARN)
    end
    if action == "set" or action == "add" then
        -- Where the value is stored now (.env, settings.json, profile); a new variable
        -- asks where it goes.
        local name, value = args[2], typed
        local variables = require("hurl.variables")
        if name then
            return variables.set_stored(root, name, value)
        end
        return variables.add(root, nil)
    elseif action == "session" then
        local name, value = args[2], typed
        local function set(n, v)
            if n and n ~= "" and v then
                state.set_variable(root, n, v)
                notify(n .. " = " .. v .. " (this session; :Hurl var remove " .. n .. " undoes it)")
            end
        end
        if name and value then
            return set(name, value)
        end
        local function ask_value(n)
            if not n or n == "" then
                return
            end
            require("hurl.pick").input({ prompt = n .. " = ", default = state.variables(root)[n] }, function(v)
                set(n, v)
            end)
        end
        if name then
            return ask_value(name)
        end
        return require("hurl.pick").input({ prompt = "Variable name: " }, ask_value)
    elseif action == "remove" then
        local name = args[2]
        local function remove(n)
            if n then
                state.remove_variable(root, n)
                notify("Removed " .. n)
            end
        end
        if name then
            return remove(name)
        end
        local names = vim.tbl_keys(state.variables(root))
        if #names == 0 then
            return notify("No session variables.")
        end
        table.sort(names)
        return require("hurl.pick").select(names, { prompt = "Variable to remove" }, remove)
    else
        local vars = state.variables(root)
        local names = vim.tbl_keys(vars)
        table.sort(names)
        if #names == 0 then
            return notify(
                "No session variables. :Hurl var session NAME VALUE sets one for this session; :Hurl variables shows them all."
            )
        end
        local lines = {}
        for _, n in ipairs(names) do
            table.insert(lines, n .. " = " .. vars[n])
        end
        notify(table.concat(lines, "\n"))
    end
end

--- One argument that may hold spaces (a file, a folder, a profile), escaped or not.
local function path_arg(args, opts)
    if #args > 1 and opts and opts.rest then
        return opts.rest
    end
    return args[1]
end

---@type table<string, { fn: fun(args: string[], opts: table), desc: string, complete?: fun(arg: string, args: string[]): string[] }>
M.subcommands = {
    send = {
        fn = function(_, opts)
            if opts.range and opts.range > 0 and opts.line1 ~= opts.line2 then
                return run().run_range(opts.line1, opts.line2)
            end
            -- `:12Hurl send` is the request on line 12, wherever the cursor is.
            run().send(opts.range and opts.range > 0 and opts.line1 or nil)
        end,
        desc = "Send the request under the cursor (with a range: every request in it)",
    },
    run = {
        fn = function(a, opts)
            if not a[1] and opts.range and opts.range > 0 then
                return run().run_range(opts.line1, opts.line2)
            end
            local file = path_arg(a, opts)
            run().run_file(file and vim.fn.fnamemodify(file, ":p") or nil)
        end,
        desc = "Run every request in the file (with a range: the requests in it)",
        complete = function(arg)
            return vim.tbl_filter(function(p)
                return p:match("%.hurl$") or p:match("/$")
            end, vim.fn.getcompletion(arg, "file"))
        end,
    },
    ["run-from"] = {
        fn = function()
            run().run_from()
        end,
        desc = "Run every request from the one under the cursor to the end",
    },
    hook = {
        fn = function(a)
            require("hurl.scripts").add(a[1], a[2])
        end,
        desc = "Add a script hook (after, before, onError) to the request under the cursor",
        complete = function(_, rest)
            if #rest <= 1 then
                return require("hurl.scripts").phases
            end
            return require("hurl.scripts").list(require("hurl.project").current_root())
        end,
    },
    find = {
        fn = function(a, opts)
            require("hurl.nav").find(path_arg(a, opts))
        end,
        desc = "Find a request anywhere in the project and go to it (:Hurl find login)",
        complete = function()
            local names = {}
            local nav = require("hurl.nav")
            for _, it in ipairs(nav.project_requests(require("hurl.project").current_root())) do
                if it.name and not vim.tbl_contains(names, it.name) then
                    table.insert(names, it.name)
                end
            end
            return names
        end,
    },
    scratch = {
        fn = function()
            require("hurl.cli").scratch()
        end,
        desc = "Open the project's scratch file for trying requests",
    },
    watch = {
        fn = function()
            run().watch()
        end,
        desc = "Run the file every time it, or a script or .env file it can use, is saved (again: stop)",
    },
    var = {
        fn = function(a, opts)
            variable(a, opts)
        end,
        desc = "Set a variable where it is stored (set), or for this session only (session, remove, list)",
        complete = function(_, rest)
            if #rest <= 1 then
                return { "set", "session", "remove", "list" }
            end
            if rest[1] == "set" and #rest == 2 then
                local names = {}
                local ok, lines = pcall(vim.fn.readfile, require("hurl.project").current_root() .. "/.hurl/.env")
                for _, line in ipairs(ok and lines or {}) do
                    local n = line:match("^%s*([%w_%-]+)%s*=")
                    if n then
                        table.insert(names, n)
                    end
                end
                return names
            end
            if rest[1] == "remove" then
                local state = require("hurl.state")
                return vim.tbl_keys(state.variables(require("hurl.project").current_root()))
            end
            return {}
        end,
    },
    ["run-to"] = {
        fn = function()
            run().run_to()
        end,
        desc = "Run every request up to the one under the cursor",
    },
    ["run-folder"] = {
        fn = function(a, opts)
            run().run_folder(path_arg(a, opts))
        end,
        desc = "Run every .hurl file in a folder (default: the current directory)",
        complete = function(arg)
            return vim.fn.getcompletion(arg, "dir")
        end,
    },
    ["run-all"] = {
        fn = function()
            run().run_project()
        end,
        desc = "Run every file of the project (files.patterns)",
    },
    rerun = {
        fn = function(a)
            run().rerun(a[1] == "failed")
        end,
        desc = "Run the last run again (failed: only the files that have failures)",
        complete = function()
            return { "failed" }
        end,
    },
    cancel = {
        fn = function()
            run().cancel()
        end,
        desc = "Stop running requests",
    },
    response = {
        fn = function(a)
            if a[1] then
                require("hurl.response").set_view(a[1])
            else
                require("hurl.response").open_at_cursor()
            end
        end,
        desc = "Show the response of the request under the cursor",
        complete = function()
            return require("hurl.response").views
        end,
    },
    steps = {
        fn = function()
            require("hurl.response").open_at_cursor("log")
        end,
        desc = "Every step of the last run: what was written, what scripts put in, and where it came from",
    },
    tests = {
        fn = function()
            require("hurl.tests").open()
        end,
        desc = "Every file and request of the project with its last result (a test explorer)",
    },
    variables = {
        fn = function()
            require("hurl.variables").open()
        end,
        desc = "Every variable of the project by level (session, profile, project, inherited), with what overrides what",
    },
    settings = {
        fn = function(_, opts)
            if opts.rest and opts.rest ~= "" then
                return require("hurl.settings").command(opts.rest)
            end
            require("hurl.settings").open()
        end,
        desc = "Every setting of .hurl/settings.json, to change them; with key=value, change one as :set does",
        complete = function(arg, rest)
            return #rest <= 1 and require("hurl.settings").complete(arg) or {}
        end,
    },
    cookies = {
        fn = function()
            require("hurl.cookies").open()
        end,
        desc = "The cookies kept between runs, with what set each one: change, add and delete them",
    },
    problems = {
        fn = function()
            require("hurl.tests").problems()
        end,
        desc = "Every failure and error of the project's last results in the quickfix list",
    },
    history = {
        fn = function()
            require("hurl.history").pick()
        end,
        desc = "Open an earlier run of this file",
    },
    compare = {
        fn = function()
            require("hurl.history").compare()
        end,
        desc = "Compare a response with an earlier run",
    },
    trace = {
        fn = function()
            require("hurl.history").trace()
        end,
        desc = "Open the last run's trace",
    },
    ["clear-history"] = {
        fn = function(a)
            require("hurl.history").clear(a[1] == "all")
        end,
        desc = "Delete this file's run history (all: the project's)",
        complete = function()
            return { "all" }
        end,
    },
    ["clear-results"] = {
        fn = function()
            require("hurl.results").clear()
            notify("Cleared results.")
        end,
        desc = "Clear the marks and diagnostics of runs",
    },
    log = {
        fn = function(a)
            if a[1] == "clear" then
                return require("hurl.log").clear()
            end
            require("hurl.log").toggle()
        end,
        desc = "Show or hide the run log: Hurl's and the hooks' output of every run",
    },
    profile = {
        fn = function(a, opts)
            require("hurl").select_profile(path_arg(a, opts))
        end,
        desc = "Select the profile this project runs with",
        complete = function()
            local project = require("hurl.project")
            local list = project.profiles(project.current_root())
            table.insert(list, "none")
            return list
        end,
    },
    secret = {
        fn = secret,
        desc = "Set, remove or list secrets (kept for this session)",
        complete = function(_, args)
            if #args <= 1 then
                return { "set", "remove", "list" }
            end
            local project = require("hurl.project")
            return project.required_secrets(project.current_root())
        end,
    },
    ["copy-curl"] = {
        fn = function()
            run().copy_curl()
        end,
        desc = "Copy the request under the cursor as a cURL command",
    },
    ["paste-curl"] = {
        fn = function(a, opts)
            local range = opts.range and opts.range > 0
            require("hurl.cli").paste_curl(a[1], range and opts.line1 or nil, range and opts.line2 or nil)
        end,
        desc = "Paste a cURL command (clipboard, register or selection) as Hurl",
    },
    export = {
        fn = function(a)
            require("hurl.cli").export(a[1] or "json")
        end,
        desc = "Export the file as JSON or HTML",
        complete = function()
            return { "json", "html" }
        end,
    },
    debug = {
        fn = function()
            require("hurl.dap").debug()
        end,
        desc = "Debug the file (nvim-dap)",
    },
    ["debug-to"] = {
        fn = function()
            require("hurl.dap").debug_to_cursor()
        end,
        desc = "Debug up to the request under the cursor",
    },
    new = {
        fn = function(a, opts)
            require("hurl.cli").new_request(path_arg(a, opts))
        end,
        desc = "Create a .hurl file",
    },
    init = {
        fn = function(a, opts)
            require("hurl.cli").init(path_arg(a, opts))
        end,
        desc = "Create a Hurl project (.hurl/ with settings and .env)",
        complete = function(arg)
            return vim.fn.getcompletion(arg, "dir")
        end,
    },
    sync = {
        fn = function(a, opts)
            require("hurl.cli").sync(path_arg(a, opts))
        end,
        desc = "Generate requests from OpenAPI (a file or URL, or the project's sources)",
        complete = function(arg)
            return vim.fn.getcompletion(arg, "file")
        end,
    },
    check = {
        fn = function(a)
            require("hurl.cli").check(a[1])
        end,
        desc = "Check the project's .hurl/ configuration",
    },
    auth = {
        fn = function(a)
            require("hurl.cli").auth(a[1] or "status")
        end,
        desc = "Auth: status, login, refresh, logout, claims",
        complete = function()
            return require("hurl.cli").auth_actions
        end,
    },
    format = {
        fn = function()
            require("hurl.lsp").format()
        end,
        desc = "Format the file",
    },
    ["restart-lsp"] = {
        fn = function()
            require("hurl.lsp").restart()
        end,
        desc = "Restart the language server",
    },
    install = {
        fn = function(a)
            require("hurl.cli").install(a[1])
        end,
        desc = "Install hurl-tools from its GitHub release",
    },
    health = {
        fn = function()
            vim.cmd("checkhealth hurl")
        end,
        desc = "Check the setup (:checkhealth hurl)",
    },
}

function M.complete(arglead, cmdline)
    local args = vim.split(cmdline:gsub("^.-%f[%w]Hurl!?%s*", "", 1), "%s+", { trimempty = false })
    if #args <= 1 then
        local names = vim.tbl_keys(M.subcommands)
        table.sort(names)
        return vim.tbl_filter(function(n)
            return n:find(arglead, 1, true) == 1
        end, names)
    end
    local sub = M.subcommands[args[1]]
    if sub and sub.complete then
        local rest = { unpack(args, 2) }
        return vim.tbl_filter(function(n)
            return n:find(arglead, 1, true) == 1
        end, sub.complete(arglead, rest) or {})
    end
    return {}
end

function M.run(opts)
    require("hurl").ensure()
    local args = opts.fargs
    local name = table.remove(args, 1)
    if not name then
        -- No subcommand: pick one.
        local names = vim.tbl_keys(M.subcommands)
        table.sort(names)
        return require("hurl.pick").select(names, {
            prompt = "Hurl",
            format_item = function(n)
                return string.format("%-14s %s", n, M.subcommands[n].desc)
            end,
        }, function(n)
            if n then
                M.subcommands[n].fn({}, opts)
            end
        end)
    end
    local sub = M.subcommands[name]
    if not sub then
        notify("Unknown subcommand " .. name .. ". :Hurl <Tab> lists them.", vim.log.levels.ERROR)
        return
    end
    opts.rest = (opts.args or ""):match("^%S+%s+(.-)%s*$")
    sub.fn(args, opts)
end

return M
