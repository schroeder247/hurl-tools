-- Hurl plugin loader
-- This file is loaded automatically by Neovim

-- Only load once
if vim.g.loaded_hurl then
    return
end
vim.g.loaded_hurl = true

-- Register filetype detection
vim.filetype.add({
    extension = {
        hurl = "hurl",
    },
})
