--- Snippets for .hurl files with LuaSnip: the VS Code extension's snippets
--- (editors/vscode/snippets/hurl.json), so both editors offer the same ones.
local M = {}

--- The snippets file: snippets/hurl.json in the hurl-tools.nvim mirror, or the VS Code
--- extension's copy next to this plugin in the hurl-tools repository.
function M.path()
    local here = debug.getinfo(1, "S").source:sub(2)
    local nvim_dir = vim.fs.dirname(vim.fs.dirname(vim.fs.dirname(here)))
    local own = vim.fs.normalize(vim.fs.joinpath(nvim_dir, "snippets", "hurl.json"))
    if vim.uv.fs_stat(own) then
        return own
    end
    return vim.fs.normalize(vim.fs.joinpath(nvim_dir, "..", "vscode", "snippets", "hurl.json"))
end

--- The snippets as { trig, name, desc, body } (body in VS Code/LSP snippet syntax).
function M.load()
    local f = io.open(M.path(), "r")
    if not f then
        return {}
    end
    local ok, data = pcall(vim.json.decode, f:read("*a"))
    f:close()
    if not ok or type(data) ~= "table" then
        return {}
    end
    local out = {}
    for name, s in pairs(data) do
        if type(s) == "table" and s.prefix and s.body then
            local body = type(s.body) == "table" and table.concat(s.body, "\n") or s.body
            local prefixes = type(s.prefix) == "table" and s.prefix or { s.prefix }
            for _, p in ipairs(prefixes) do
                table.insert(out, { trig = p, name = name, desc = s.description, body = body })
            end
        end
    end
    table.sort(out, function(a, b)
        return a.trig < b.trig
    end)
    return out
end

local done = false

function M.setup()
    if done then
        return
    end
    local ok, ls = pcall(require, "luasnip")
    if not ok then
        return
    end
    done = true
    local list = {}
    for _, s in ipairs(M.load()) do
        local parsed_ok, snip = pcall(ls.parser.parse_snippet, { trig = s.trig, name = s.name, dscr = s.desc }, s.body)
        if parsed_ok then
            table.insert(list, snip)
        end
    end
    ls.add_snippets("hurl", list, { key = "hurl-tools" })
end

return M
