--- A choice from a short list. Goes through vim.ui.select when a picker plugin (telescope,
--- fzf-lua, snacks, dressing, mini.pick, …) has replaced it. Neovim's own select asks for a
--- number, so `A<CR>` would add nothing: here a small menu opens at the cursor instead,
--- with the first item selected (<CR> takes it, j/k move, 1-9 pick, q/<Esc> cancels).
local M = {}

--- Neovim's own vim.ui.select is in effect (no plugin replaced it).
function M.builtin()
    local ok, info = pcall(debug.getinfo, vim.ui.select, "S")
    return ok and info and (info.source or ""):match("vim/ui%.lua$") ~= nil
end

---@param items string[]
---@param opts { prompt?: string }
---@param on_choice fun(item: string|nil)
function M.select(items, opts, on_choice)
    if not M.builtin() then
        return vim.ui.select(items, opts, on_choice)
    end
    local lines = {}
    local width = vim.fn.strdisplaywidth(opts.prompt or "")
    for i, item in ipairs(items) do
        local l = string.format(" %d  %s ", i, (opts.format_item or tostring)(item))
        table.insert(lines, l)
        width = math.max(width, vim.fn.strdisplaywidth(l))
    end
    local buf = vim.api.nvim_create_buf(false, true)
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, lines)
    vim.bo[buf].modifiable = false
    vim.bo[buf].bufhidden = "wipe"
    local win = vim.api.nvim_open_win(buf, true, {
        relative = "cursor",
        row = 1,
        col = 0,
        width = math.min(width + 2, vim.o.columns - 4),
        height = math.min(#lines, math.max(vim.o.lines - 6, 3)),
        style = "minimal",
        border = "rounded",
        title = opts.prompt and (" " .. opts.prompt:gsub(":%s*$", "") .. " ") or nil,
        title_pos = opts.prompt and "left" or nil,
    })
    vim.wo[win].cursorline = true
    local done = false
    local function finish(item)
        if done then
            return
        end
        done = true
        if vim.api.nvim_win_is_valid(win) then
            vim.api.nvim_win_close(win, true)
        end
        on_choice(item)
    end
    local function map(lhs, fn)
        vim.keymap.set("n", lhs, fn, { buffer = buf, nowait = true, silent = true })
    end
    map("<CR>", function()
        finish(items[vim.api.nvim_win_get_cursor(win)[1]])
    end)
    for _, k in ipairs({ "q", "<Esc>", "<C-c>" }) do
        map(k, function()
            finish(nil)
        end)
    end
    for i = 1, math.min(#items, 9) do
        map(tostring(i), function()
            finish(items[i])
        end)
    end
    vim.api.nvim_create_autocmd("WinLeave", {
        buffer = buf,
        once = true,
        callback = function()
            finish(nil)
        end,
    })
    return buf, win
end

return M
