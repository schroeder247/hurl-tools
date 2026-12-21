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
---@field mappings? table<string, string|false>|false
---@field codelens? boolean
---@field results? { virtual_text?: boolean, diagnostics?: boolean, from_cache?: boolean }
---@field response? { position?: "auto"|"right"|"below"|"tab"|"float", open_on_run?: boolean, stay?: boolean, format_limit?: integer }
---@field prompt_secrets? boolean
---@field folding? boolean folds from the language server (Neovim 0.11+)

---@class hurl.Config
M.defaults = {
    --- The hurl-tools binary. nil looks on PATH, then in the folder `:Hurl install` uses,
    --- then in a VS Code extension that bundles it.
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
    --- Default buffer-local keymaps in .hurl files; false for none, or a table to
    --- rename them (a value of false drops one).
    mappings = {
        send = "<leader>hs",
        run_file = "<leader>hr",
        run_to = "<leader>ht",
        run_all = "<leader>ha",
        rerun = "<leader>hl",
        profile = "<leader>hp",
        response = "<leader>ho",
        copy_curl = "<leader>hc",
        debug = "<leader>hd",
        history = "<leader>hh",
        format = "<leader>hf",
        run_from = "<leader>he",
        find = "<leader>hg",
        watch = "<leader>hw",
        --- Next / previous request.
        next_request = "]r",
        prev_request = "[r",
        --- Text objects: the request (`ir`), with its comments and blank lines after (`ar`).
        inner_request = "ir",
        around_request = "ar",
    },
    --- Show the language server's code lenses (Run, Debug) above each request.
    codelens = false,
    folding = true,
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
    if g.mappings == false or (opts and opts.mappings == false) then
        out.mappings = false
    end
    return out
end

---@type hurl.Config
M.options = merge(nil)

---@param opts hurl.Opts|nil
function M.set(opts)
    M.options = merge(opts)
    return M.options
end

return M
