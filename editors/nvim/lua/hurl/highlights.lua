-- Highlight groups of hurl.nvim. Each links to a standard group by default, so colorschemes
-- work as they are; define any of them yourself (or in a colorscheme) to restyle the
-- plugin. `:help hurl-highlights` lists them.
local M = {}

M.groups = {
    HurlPass = "DiagnosticOk", -- ✓ marks, passed asserts, the response status
    HurlFail = "DiagnosticError", -- ✗ marks, failed asserts, errors
    HurlSkipped = "DiagnosticHint", -- ⊘ skipped requests
    HurlRunning = "DiagnosticInfo", -- ⋯ running
    HurlWarn = "DiagnosticWarn", -- not sent, filter notes
    HurlSection = "Title", -- headings in the response window (Query, cURL, …)
    HurlMuted = "Comment", -- notes, timings, "(none)"
    HurlView = "TabLine", -- a view's name in the response window's bar
    HurlViewActive = "TabLineSel", -- the current view
    HurlHeaderMethod = "Function", -- GET, POST, … in the response window's header
    HurlHeaderUrl = "Directory", -- the request's URL in the response window's header
}

--- The language server's semantic tokens (on top of syntax/hurl.vim or tree-sitter).
M.tokens = {
    ["@lsp.type.hurlQuery.hurl"] = "@function",
    ["@lsp.type.hurlFilter.hurl"] = "@function.method",
    ["@lsp.type.hurlPredicate.hurl"] = "@keyword.operator",
    ["@lsp.type.hurlVariable.hurl"] = "Special",
    ["@lsp.type.hurlFunction.hurl"] = "Special",
}

function M.setup()
    for name, link in pairs(M.tokens) do
        vim.api.nvim_set_hl(0, name, { link = link, default = true })
    end
    for name, link in pairs(M.groups) do
        vim.api.nvim_set_hl(0, name, { link = link, default = true })
    end
end

return M
