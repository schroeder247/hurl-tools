--- :checkhealth hurl
local M = {}

local h = vim.health

function M.check()
    h.start("hurl.nvim")
    if vim.fn.has("nvim-0.10") == 1 then
        h.ok("Neovim " .. tostring(vim.version()))
    else
        h.error("Neovim 0.10 or newer is needed")
    end

    local tool = require("hurl.tool")
    local path, source = tool.path()
    if path then
        local v = tool.version()
        h.ok(string.format("hurl-tools %s (%s, from %s)", v or "?", path, source))
        if not v then
            h.warn("`hurl-tools --version` failed: the binary may be for another platform")
        end
        if tool.too_old then
            h.warn("the hurl-tools on PATH is too old and isn't used: " .. tool.too_old, {
                "Update or remove it, so a terminal outside Neovim runs the same one",
            })
        end
    else
        local why = tool.too_old and (tool.too_old .. " is too old for this plugin") or source
        h.error((tool.too_old and "no usable hurl-tools" or "hurl-tools not found") .. (why and (": " .. why) or ""), {
            "Run :Hurl install (Linux, macOS)",
            "Or download it from https://github.com/schroeder247/hurl-tools/releases and put it on PATH",
            "Or set require('hurl').setup({ cmd = '/path/to/hurl-tools' })",
        })
    end

    h.start("Options")
    local found = require("hurl.config").found
    for _, problem in ipairs(found) do
        h.warn(problem, { "See :help hurl-config" })
    end
    if #found == 0 then
        h.ok("vim.g.hurl and setup() options are valid")
    end

    h.start("Language server")
    local lsp = require("hurl.lsp")
    local clients = lsp.clients()
    if #clients > 0 then
        for _, c in ipairs(clients) do
            h.ok(string.format("running for %s", c.config.root_dir or "?"))
        end
    elseif require("hurl.config").options.lsp then
        h.info("not running yet: it starts when you open a .hurl file")
    else
        h.info("turned off (setup({ lsp = false }))")
    end

    h.start("Highlighting")
    local ok = pcall(vim.treesitter.language.add, "hurl")
    if
        ok
        and pcall(vim.treesitter.query.get, "hurl", "highlights")
        and vim.treesitter.query.get("hurl", "highlights")
    then
        h.ok("tree-sitter hurl parser and highlights")
    else
        h.info(
            "no tree-sitter hurl parser: the plugin's syntax file colors .hurl files, and the language server adds variables, queries, filters and predicates. For tree-sitter, install the parser with nvim-treesitter (:TSInstall hurl)"
        )
    end

    h.start("Debugging")
    local dap_ok, dap = pcall(require, "dap")
    if dap_ok then
        h.ok(
            "nvim-dap is installed; the `hurl` adapter is "
                .. (dap.adapters.hurl and "registered" or "not registered yet")
        )
        if dap.adapters["pwa-node"] then
            h.ok("pwa-node adapter: breakpoints in JavaScript hooks work")
        else
            h.info("no pwa-node adapter (js-debug): breakpoints in JavaScript hooks need it; requests still debug")
        end
    else
        h.info("nvim-dap isn't installed: :Hurl debug needs it")
    end

    h.start("Snippets")
    local snippets = require("hurl.snippets")
    if pcall(require, "luasnip") then
        h.ok(#snippets.load() .. " snippets for LuaSnip")
    else
        h.info("LuaSnip isn't installed: snippets need it (completion from the language server works without)")
    end

    h.start("Companions (optional)")
    local function loaded(...)
        for _, m in ipairs({ ... }) do
            if package.loaded[m] or pcall(require, m) then
                return m
            end
        end
    end
    local config = require("hurl.config").options
    local picker = loaded("telescope", "fzf-lua", "snacks", "mini.pick", "dressing")
    if picker then
        h.ok(picker .. " is installed: lists that go through vim.ui.select use it when it replaces vim.ui.select")
    else
        h.ok(
            "choices and prompts open as the plugin's own popups"
                .. (config.ui == "vim" and " (off: ui = 'vim')" or "")
                .. ". A picker (telescope, fzf-lua, snacks) adds fuzzy search to the request finder"
        )
    end
    local completion = loaded("blink.cmp", "cmp", "coq")
    if completion then
        h.ok(completion .. " shows the language server's suggestions")
    elseif config.completion and vim.fn.has("nvim-0.11") == 1 then
        h.ok("suggestions pop up as you type through Neovim's own completion (completion = true)")
    else
        h.info(
            "suggestions show on <C-x><C-o>: set completion = true (Neovim 0.11+) or add blink.cmp / nvim-cmp to get them as you type"
        )
    end
    if loaded("which-key") then
        h.ok('which-key shows the <LocalLeader> keys of .hurl files under "Hurl"')
    else
        h.info("which-key isn't installed: g? in each panel, and :map <LocalLeader> in a .hurl file, list the keys")
    end
    if loaded("lualine") then
        h.info(
            "lualine: add the profile and last result with sections = { lualine_x = { require('hurl').statusline } }"
        )
    else
        h.info("statusline: %{v:lua.require'hurl'.statusline()} shows the profile and last result")
    end

    h.start("Project")
    local project = require("hurl.project")
    local root = project.current_root()
    if project.has_project(root) then
        local state = require("hurl.state")
        local broken = {}
        for _, level in ipairs(project.levels(root)) do
            local settings = vim.fs.joinpath(level, ".hurl", "settings.json")
            local res = vim.fn.filereadable(settings) == 1
                and pcall(vim.json.decode, project.strip_jsonc(table.concat(vim.fn.readfile(settings), "\n")))
            if vim.fn.filereadable(settings) == 1 and not res then
                table.insert(broken, settings)
            end
        end
        for _, file in ipairs(broken) do
            h.error(file .. " isn't valid JSON, so runs stop at it", { ":Hurl check shows where" })
        end
        h.info(":Hurl settings lists every project setting and where its value comes from")
        h.ok("project " .. root .. (state.profile(root) and (", profile " .. state.profile(root)) or ", no profile"))
        local missing = {}
        for _, s in ipairs(project.required_secrets(root)) do
            if not state.has_secret(root, s) then
                table.insert(missing, s)
            end
        end
        if #missing > 0 then
            h.warn(
                "secrets not set yet: " .. table.concat(missing, ", "),
                { ":Hurl secret set <name> (runs also ask for them)" }
            )
        end
    else
        h.info("no .hurl/ folder above " .. root .. ": runs use Hurl's defaults. :Hurl init creates a project")
    end
end

return M
