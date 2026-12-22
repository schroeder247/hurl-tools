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
    HurlHeaderUrl = "Normal", -- the request's path in the response window's header
    HurlHeaderName = "Title", -- the request's # @name there
    HurlDiffAdded = "Added", -- in the Log view: what a script, auth or a cookie put in
    HurlDiffChanged = "Changed", -- what they changed
    HurlDiffRemoved = "Removed", -- what they took out
    HurlLogRule = "FloatBorder", -- the run log's "──" before each run
    HurlLogTitle = "Title", -- what ran (file, request)
    HurlLogTime = "Number", -- durations
    HurlLogLink = "Underlined", -- `line N` and `--> file:line` (<CR> opens them)
    HurlLogError = "DiagnosticError", -- Hurl's `error:` lines, `^^^` markers, hook errors
    HurlLogNote = "DiagnosticInfo", -- `note:` lines
    HurlLogScript = "Special", -- a hook's `[script level]` prefix
    HurlLogGutter = "LineNr", -- the ` 6 |` gutter of Hurl's error snippets
}

--- The language server's semantic tokens (on top of syntax/hurl.vim or tree-sitter).
M.tokens = {
    ["@lsp.type.hurlQuery.hurl"] = "@function",
    ["@lsp.type.hurlFilter.hurl"] = "@function.method",
    ["@lsp.type.hurlPredicate.hurl"] = "@keyword.operator",
    ["@lsp.type.hurlVariable.hurl"] = "Special",
    ["@lsp.type.hurlFunction.hurl"] = "Special",
}

--- Colored blocks in the response window's header: each takes its color (as background)
--- from a standard group, so it follows the colorscheme. Define any of them yourself to
--- restyle it.
M.badges = {
    HurlBadgeGet = "DiagnosticOk", -- GET, HEAD
    HurlBadgePost = "DiagnosticWarn", -- POST
    HurlBadgePut = "DiagnosticHint", -- PUT
    HurlBadgePatch = "Constant", -- PATCH (purple when the scheme's Constant is plain text)
    HurlBadgeDelete = "DiagnosticError", -- DELETE
    HurlBadgeOther = "Comment", -- OPTIONS and others
    HurlBadge2xx = "DiagnosticOk", -- 2xx statuses
    HurlBadge3xx = "DiagnosticInfo", -- 3xx
    HurlBadge4xx = "DiagnosticWarn", -- 4xx
    HurlBadge5xx = "DiagnosticError", -- 5xx
}

local function color(name, attr)
    local ok, hl = pcall(vim.api.nvim_get_hl, 0, { name = name, link = false })
    return ok and hl and hl[attr] or nil
end

-- For a source group that is plain text in the colorscheme (Neovim's default Constant).
local fallback = { HurlBadgePatch = { dark = 0xd7b4f5, light = 0x8250df } }

function M.badge(name, from)
    local bg = color(from, "fg")
    if fallback[name] and (not bg or bg == color("Normal", "fg")) then
        bg = fallback[name][vim.o.background == "light" and "light" or "dark"]
    end
    local hl = bg and { bg = bg, fg = color("Normal", "bg") or (vim.o.background == "light" and 0xffffff or 0x000000) }
        or { reverse = true }
    hl.bold = true
    hl.default = true
    return hl
end

function M.setup()
    for name, from in pairs(M.badges) do
        -- Recomputed after a colorscheme change, unless the user defined it.
        local mine = vim.g.hurl_badges_set and vim.g.hurl_badges_set[name]
        local cur = vim.api.nvim_get_hl(0, { name = name })
        if vim.tbl_isempty(cur) or mine then
            local hl = M.badge(name, from)
            hl.default = nil
            vim.api.nvim_set_hl(0, name, hl)
            local set = vim.g.hurl_badges_set or {}
            set[name] = true
            vim.g.hurl_badges_set = set
        end
    end
    for name, link in pairs(M.tokens) do
        vim.api.nvim_set_hl(0, name, { link = link, default = true })
    end
    for name, link in pairs(M.groups) do
        vim.api.nvim_set_hl(0, name, { link = link, default = true })
    end
end

return M
