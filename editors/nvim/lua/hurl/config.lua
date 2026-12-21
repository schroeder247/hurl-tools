--- Options of hurl.nvim, merged over the defaults by `require("hurl").setup(opts)`.
local M = {}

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
    },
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

---@type hurl.Config
M.options = vim.deepcopy(M.defaults)

---@param opts hurl.Config|nil
function M.set(opts)
    M.options = vim.tbl_deep_extend("force", vim.deepcopy(M.defaults), opts or {})
    if opts and opts.mappings == false then
        M.options.mappings = false
    end
    return M.options
end

return M
