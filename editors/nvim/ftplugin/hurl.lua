-- Settings for .hurl files.
if vim.b.did_ftplugin_hurl then
    return
end
vim.b.did_ftplugin_hurl = true

vim.bo.commentstring = "# %s"
vim.bo.comments = ":#"
vim.bo.tabstop = 2
vim.bo.shiftwidth = 2
vim.bo.expandtab = true
-- {{name}} and $.json.paths are words for completion and motions.
vim.opt_local.iskeyword:append("-")

vim.b.undo_ftplugin = (vim.b.undo_ftplugin or "") .. " | setl cms< com< ts< sw< et< isk< | unlet! b:did_ftplugin_hurl"

if vim.fn.has("nvim-0.10") == 1 then
    require("hurl").attach(vim.api.nvim_get_current_buf())
end
