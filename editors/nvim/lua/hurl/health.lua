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
    else
        h.error("hurl-tools not found" .. (source and (": " .. source) or ""), {
            "Run :Hurl install (Linux, macOS)",
            "Or download it from https://github.com/schroeder247/hurl-tools/releases and put it on PATH",
            "Or set require('hurl').setup({ cmd = '/path/to/hurl-tools' })",
        })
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

    h.start("Project")
    local project = require("hurl.project")
    local root = project.current_root()
    if project.has_project(root) then
        local state = require("hurl.state")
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
