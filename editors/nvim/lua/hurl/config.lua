--- Options of hurl.nvim, merged over the defaults by `require("hurl").setup(opts)`.
local M = {}

--- What setup() and vim.g.hurl take: any of the options below (see :help hurl-config).
---@class hurl.Opts
---@field cmd? string
---@field lsp? boolean
---@field lsp_opts? table
---@field dap? boolean
---@field format_on_save? boolean
---@field treesitter? boolean
---@field mappings? table<string, string|string[]|false>|false
---@field folds? boolean
---@field codelens? boolean
---@field completion? boolean
---@field results? { virtual_text?: boolean, diagnostics?: boolean, from_cache?: boolean }
---@field response? { position?: "auto"|"right"|"below"|"tab"|"float", open_on_run?: boolean, stay?: boolean, format_limit?: integer }
---@field prompt_secrets? boolean
---@field ui? "float"|"vim"

---@class hurl.Config
M.defaults = {
    --- The hurl-tools binary. nil uses the newer of the one on PATH and the one from
    --- `:Hurl install`, else one a VS Code extension bundles.
    ---@type string|nil
    cmd = nil,
    --- Start the language server for .hurl files and .hurl/.env files.
    lsp = true,
    --- Extra options for vim.lsp.start (on_attach, capabilities, ...).
    lsp_opts = {},
    --- Register the `hurl` adapter and configurations with nvim-dap, when it is installed.
    dap = true,
    --- Format .hurl files on save (through the language server).
    format_on_save = false,
    --- Start tree-sitter highlighting when a hurl parser is installed.
    treesitter = true,
    --- Buffer-local keymaps in .hurl files. <LocalLeader> (see :help maplocalleader, `\`
    --- unless you set it) keeps them clear of global <Leader> maps such as gitsigns'
    --- <leader>hs. A value can be a key, a list of keys, or false to drop it; set
    --- `mappings = false` for none at all.
    mappings = {
        send = { "<CR>", "<LocalLeader>s" },
        run_file = "<LocalLeader>r",
        run_to = "<LocalLeader>t",
        run_from = "<LocalLeader>e",
        run_all = "<LocalLeader>a",
        rerun = "<LocalLeader>l",
        cancel = "<LocalLeader>x",
        profile = "<LocalLeader>p",
        response = "<LocalLeader>o",
        copy_curl = "<LocalLeader>c",
        debug = "<LocalLeader>d",
        history = "<LocalLeader>h",
        format = "<LocalLeader>f",
        find = "<LocalLeader>g",
        watch = "<LocalLeader>w",
        --- Every file and request of the project with its last result (a test explorer).
        tests = "<LocalLeader>T",
        --- Every variable the project sees, by level, with what overrides what.
        variables = "<LocalLeader>v",
        --- Every setting of the project, with where each value comes from.
        settings = "<LocalLeader>,",
        --- The run log: Hurl's and the hooks' output of every run, as it happens.
        log = "<LocalLeader>L",
        --- The requests of the file in the location list, as gO does in help files.
        outline = "gO",
        --- Next / previous request.
        next_request = "]r",
        --- Go to where the {{variable}} under the cursor is set, or to a hook's script.
        definition = "gd",
        prev_request = "[r",
        --- Text objects: the request (`ir`), with its comments and blank lines after (`ar`).
        inner_request = "ir",
        around_request = "ar",
    },
    --- One fold per request (and one per section inside it); `zM` shows an outline.
    folds = true,
    --- Show the language server's code lenses (Run, Debug) above each request.
    codelens = false,
    --- Suggestions as you type with Neovim's own completion (0.11+), unless a completion
    --- plugin (nvim-cmp, blink.cmp, ...) is loaded. false leaves completion to you.
    completion = true,
    --- Choices and prompts open in small popups at the cursor. "vim" leaves them to
    --- vim.ui.select / vim.ui.input instead (the command line). A plugin that replaces
    --- vim.ui (telescope-ui-select, dressing, snacks, fzf-lua, mini.pick) is always used.
    ui = "float",
    --- Results after a run: a mark at the end of each request line, and failed asserts as
    --- diagnostics.
    results = {
        virtual_text = true,
        diagnostics = true,
        --- Show results a run outside Neovim (a terminal, CI) left in .hurl/cache/.
        from_cache = true,
    },
    --- The response window.
    response = {
        --- "auto": beside the source when the window is wide, else below; or "right",
        --- "below", "tab", "float".
        position = "auto",
        --- Open it after every run (false: only on :Hurl response).
        open_on_run = true,
        --- Keep the cursor in the .hurl file after a run.
        stay = true,
        --- Bodies longer than this many bytes are not formatted.
        format_limit = 2 * 1024 * 1024,
    },
    --- Prompt for secrets listed in `variables.requiredSecrets` that aren't set yet.
    prompt_secrets = true,
}

--- Options from `vim.g.hurl` (a table, or a function that returns one): set them before
--- the plugin loads and setup() isn't needed.
local function global_opts()
    local g = vim.g.hurl
    if type(g) == "function" then
        local ok, v = pcall(g)
        g = ok and v or nil
    end
    return type(g) == "table" and g or {}
end

local function merge(opts)
    local g = global_opts()
    local out = vim.tbl_deep_extend("force", vim.deepcopy(M.defaults), g, opts or {})
    -- A key list replaces the default list (deep_extend would merge them item by item).
    for _, src in ipairs({ g, opts or {} }) do
        if type(src.mappings) == "table" and type(out.mappings) == "table" then
            for k, v in pairs(src.mappings) do
                out.mappings[k] = v
            end
        end
    end
    if g.mappings == false or (opts and opts.mappings == false) then
        out.mappings = false
    end
    return out
end

--- What an option may be, where its default doesn't say (nil, or several types).
local TYPES = {
    cmd = { "string" },
    mappings = { "table", "boolean" },
    ["response.position"] = { "auto", "right", "below", "tab", "float" },
    ui = { "float", "vim" },
}

--- What is wrong with a table of options: unknown names (with the one that was meant) and
--- values of another type. A typo would otherwise do nothing, silently.
---@param opts table
---@return string[]
function M.problems(opts)
    local out = {}
    local function meant(name, known)
        local best, low
        for _, k in ipairs(known) do
            local a, b = name:lower():gsub("_", ""), k:lower():gsub("_", "")
            local same = 0
            for c in a:gmatch(".") do
                local at = b:find(c, 1, true)
                if at then
                    same = same + 1
                    b = b:sub(1, at - 1) .. b:sub(at + 1)
                end
            end
            local off = #a - same + #b
            if off <= math.max(1, math.floor(#k / 4)) and (not low or off < low) then
                best, low = k, off
            end
        end
        return best and (": did you mean " .. best .. "?") or ""
    end
    local function walk(given, defaults, prefix)
        local names = vim.tbl_keys(given)
        table.sort(names, function(a, b)
            return tostring(a) < tostring(b)
        end)
        for _, name in ipairs(names) do
            local key, value, default = prefix .. tostring(name), given[name], defaults[name]
            local types = TYPES[key]
            if default == nil and not types then
                local known = vim.tbl_keys(defaults)
                table.sort(known)
                table.insert(out, "unknown option " .. key .. meant(tostring(name), known))
            elseif prefix == "mappings." then
                local ok = type(value) == "string" or value == false
                if type(value) == "table" then
                    ok = true
                    for _, k in ipairs(value) do
                        ok = ok and type(k) == "string"
                    end
                end
                if not ok then
                    table.insert(out, key .. " must be a key, a list of keys or false")
                end
            elseif types then
                local expected = { type(value), value }
                if not (vim.tbl_contains(types, expected[1]) or vim.tbl_contains(types, expected[2])) then
                    table.insert(out, key .. " must be " .. table.concat(types, " or "))
                elseif type(value) == "table" and name == "mappings" then
                    walk(value, default, "mappings.")
                end
            elseif type(value) ~= type(default) then
                table.insert(out, key .. " must be a " .. type(default) .. ", not a " .. type(value))
            elseif type(default) == "table" and name ~= "lsp_opts" then
                walk(value, default, key .. ".")
            end
        end
    end
    walk(opts, M.defaults, "")
    return out
end

--- The problems of the options in use, for :checkhealth.
M.found = {}

local function check(...)
    M.found = {}
    for _, opts in ipairs({ ... }) do
        vim.list_extend(M.found, M.problems(opts))
    end
    if #M.found > 0 then
        local text = "Hurl options: " .. table.concat(M.found, "\n")
        vim.schedule(function()
            vim.notify(text .. "\nSee :help hurl-config.", vim.log.levels.WARN, { title = "Hurl" })
        end)
    end
end

---@type hurl.Config
M.options = merge(nil)
check(global_opts())

---@param opts hurl.Opts|nil
function M.set(opts)
    M.options = merge(opts)
    check(global_opts(), opts or {})
    return M.options
end

return M
