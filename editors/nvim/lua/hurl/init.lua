-- Hurl plugin for Neovim
-- Provides LSP, DAP, and runner integration for Hurl HTTP testing files

local M = {}

---@class HurlConfig
---@field lsp_path string|nil Path to hurl-lsp binary
---@field dap_path string|nil Path to hurl-dap binary
---@field runner_path string|nil Path to hurl-runner binary
---@field auto_attach boolean Auto-attach LSP to .hurl files
---@field format_on_save boolean Format on save

---@type HurlConfig
local defaults = {
    lsp_path = nil, -- Uses PATH lookup
    dap_path = nil,
    runner_path = nil,
    auto_attach = true,
    format_on_save = false,
}

---@type HurlConfig
M.config = {}

--- Find binary in PATH or use configured path
---@param name string
---@param config_path string|nil
---@return string|nil
local function find_binary(name, config_path)
    if config_path and config_path ~= "" then
        if vim.fn.executable(config_path) == 1 then
            return config_path
        end
        vim.notify("Hurl: " .. name .. " not found at " .. config_path, vim.log.levels.WARN)
        return nil
    end
    if vim.fn.executable(name) == 1 then
        return name
    end
    return nil
end

--- Setup the Hurl plugin
---@param opts HurlConfig|nil
function M.setup(opts)
    M.config = vim.tbl_deep_extend("force", defaults, opts or {})

    -- Register filetype
    vim.filetype.add({
        extension = {
            hurl = "hurl",
        },
        filename = {
            [".env"] = "dotenv",
            [".env.local"] = "dotenv",
            [".env.development"] = "dotenv",
            [".env.production"] = "dotenv",
            [".env.test"] = "dotenv",
        },
        pattern = {
            ["%.env%..*"] = "dotenv",
        },
    })

    -- Setup LSP
    M.setup_lsp()

    -- Setup DAP
    M.setup_dap()

    -- Setup snippets (LuaSnip)
    M.setup_snippets()

    -- Setup commands
    M.setup_commands()
end

--- Setup LSP configuration
function M.setup_lsp()
    local lsp_path = find_binary("hurl-lsp", M.config.lsp_path)
    if not lsp_path then
        vim.notify(
            "hurl-lsp not found. Install from: https://github.com/schroeder247/hurl-tools",
            vim.log.levels.WARN
        )
        return
    end

    -- Check if lspconfig is available
    local ok, lspconfig = pcall(require, "lspconfig")
    if not ok then
        vim.notify("nvim-lspconfig not found. LSP will not be configured.", vim.log.levels.WARN)
        return
    end

    local configs = require("lspconfig.configs")

    -- Register hurl-lsp if not already registered
    if not configs.hurl_lsp then
        configs.hurl_lsp = {
            default_config = {
                cmd = { lsp_path },
                filetypes = { "hurl", "dotenv" },
                root_dir = lspconfig.util.root_pattern(
                    ".hurl",
                    ".hurl/settings.json",
                    ".git"
                ),
                settings = {},
            },
        }
    end

    -- Auto-attach if configured
    if M.config.auto_attach then
        lspconfig.hurl_lsp.setup({
            on_attach = function(client, bufnr)
                -- Format on save if configured
                if M.config.format_on_save then
                    vim.api.nvim_create_autocmd("BufWritePre", {
                        buffer = bufnr,
                        callback = function()
                            vim.lsp.buf.format({ async = false })
                        end,
                    })
                end
            end,
        })
    end
end

--- Setup DAP configuration
function M.setup_dap()
    local dap_path = find_binary("hurl-dap", M.config.dap_path)
    if not dap_path then
        return -- DAP is optional
    end

    local ok, dap = pcall(require, "dap")
    if not ok then
        return -- nvim-dap not installed
    end

    dap.adapters.hurl = {
        type = "executable",
        command = dap_path,
        args = {},
    }

    dap.configurations.hurl = {
        {
            type = "hurl",
            request = "launch",
            name = "Debug Hurl File",
            program = "${file}",
        },
        {
            type = "hurl",
            request = "launch",
            name = "Debug Hurl with Profile",
            program = "${file}",
            profile = function()
                return vim.fn.input("Profile: ")
            end,
        },
    }
end

--- Setup snippets if LuaSnip is available
function M.setup_snippets()
    local ok = pcall(require, "luasnip")
    if ok then
        require("hurl.snippets").setup()
    end
end

--- Setup user commands
function M.setup_commands()
    local runner_path = find_binary("hurl-runner", M.config.runner_path) or "hurl-runner"

    vim.api.nvim_create_user_command("HurlRun", function(opts)
        local file = vim.fn.expand("%:p")
        local args = opts.args ~= "" and opts.args or ""
        local cmd = string.format("%s %s %s", runner_path, args, vim.fn.shellescape(file))

        -- Open terminal with result
        vim.cmd("botright split | terminal " .. cmd)
    end, {
        nargs = "*",
        desc = "Run current Hurl file",
    })

    vim.api.nvim_create_user_command("HurlRunVerbose", function()
        local file = vim.fn.expand("%:p")
        local cmd = string.format("%s --verbose %s", runner_path, vim.fn.shellescape(file))
        vim.cmd("botright split | terminal " .. cmd)
    end, {
        desc = "Run current Hurl file with verbose output",
    })

    vim.api.nvim_create_user_command("HurlRunProfile", function(opts)
        local file = vim.fn.expand("%:p")
        local profile = opts.args
        if profile == "" then
            profile = vim.fn.input("Profile: ")
        end
        local cmd = string.format("%s --profile %s %s", runner_path, profile, vim.fn.shellescape(file))
        vim.cmd("botright split | terminal " .. cmd)
    end, {
        nargs = "?",
        desc = "Run current Hurl file with a profile",
    })

    vim.api.nvim_create_user_command("HurlFormat", function()
        vim.lsp.buf.format({ async = false })
    end, {
        desc = "Format current Hurl file",
    })
end

--- Run the current file
---@param verbose boolean|nil
function M.run(verbose)
    local runner_path = find_binary("hurl-runner", M.config.runner_path) or "hurl-runner"
    local file = vim.fn.expand("%:p")
    local cmd = verbose
        and string.format("%s --verbose %s", runner_path, vim.fn.shellescape(file))
        or string.format("%s %s", runner_path, vim.fn.shellescape(file))

    vim.cmd("botright split | terminal " .. cmd)
end

--- Run with a specific profile
---@param profile string
function M.run_profile(profile)
    local runner_path = find_binary("hurl-runner", M.config.runner_path) or "hurl-runner"
    local file = vim.fn.expand("%:p")
    local cmd = string.format("%s --profile %s %s", runner_path, profile, vim.fn.shellescape(file))
    vim.cmd("botright split | terminal " .. cmd)
end

return M
