-- Hurl filetype plugin
-- Settings applied when editing .hurl files

-- Buffer-local options
vim.bo.commentstring = "# %s"
vim.bo.comments = ":#"

-- Set indentation
vim.bo.tabstop = 2
vim.bo.shiftwidth = 2
vim.bo.expandtab = true

-- Buffer-local keymaps
local opts = { buffer = true, silent = true }

-- Run current file
vim.keymap.set("n", "<leader>hr", function()
    require("hurl").run(false)
end, vim.tbl_extend("force", opts, { desc = "Hurl: Run file" }))

-- Run with verbose
vim.keymap.set("n", "<leader>hv", function()
    require("hurl").run(true)
end, vim.tbl_extend("force", opts, { desc = "Hurl: Run file (verbose)" }))

-- Run with profile
vim.keymap.set("n", "<leader>hp", function()
    vim.ui.input({ prompt = "Profile: " }, function(profile)
        if profile and profile ~= "" then
            require("hurl").run_profile(profile)
        end
    end)
end, vim.tbl_extend("force", opts, { desc = "Hurl: Run with profile" }))

-- Format
vim.keymap.set("n", "<leader>hf", function()
    vim.lsp.buf.format({ async = false })
end, vim.tbl_extend("force", opts, { desc = "Hurl: Format file" }))
