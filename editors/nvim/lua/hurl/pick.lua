--- A choice from a short list. Goes through vim.ui.select when a picker plugin (telescope,
--- fzf-lua, snacks, dressing, mini.pick, …) has replaced it. Neovim's own select asks for a
--- number, so `A<CR>` would add nothing: here a small menu opens at the cursor instead,
--- with the first item selected (<CR> takes it, j/k move, 1-9 pick, q/<Esc> cancels).
local M = {}

--- Whether `fn` is Neovim's own vim.ui function (no plugin replaced it).
local function own(fn)
    local ok, info = pcall(debug.getinfo, fn, "S")
    return ok and info and (info.source or ""):match("vim/ui%.lua$") ~= nil
end

--- Whether the plugin draws its own popups: `ui = "vim"` in setup() leaves every choice
--- and prompt to vim.ui (the command line, or whatever replaced it).
local function popups()
    local ok, config = pcall(require, "hurl.config")
    return not (ok and config.options and config.options.ui == "vim")
end

--- Neovim's own vim.ui.select is in effect (no plugin replaced it).
function M.builtin()
    return own(vim.ui.select) and popups()
end

--- Neovim's own vim.ui.input is in effect (no plugin replaced it).
function M.builtin_input()
    return own(vim.ui.input) and popups()
end

--- A one-line prompt in a small popup at the cursor, titled with the prompt: <CR> takes
--- the text, <Esc> or <C-c> cancels. `secret` hides what is typed (always this popup,
--- or the command line with `ui = "vim"`). Other prompts go through vim.ui.input when a
--- plugin replaced it, or with `ui = "vim"`.
---@param opts { prompt?: string, default?: string, secret?: boolean, completion?: string }
---@param on_confirm fun(text: string|nil)
function M.input(opts, on_confirm)
    opts = opts or {}
    if opts.secret and not popups() then
        -- The command line can hide a secret; vim.ui.input can't.
        local ok, v = pcall(vim.fn.inputsecret, opts.prompt or "")
        return on_confirm(ok and v ~= "" and v or nil)
    end
    -- vim.ui.input has no way to hide what is typed (snacks, dressing would show a
    -- secret in clear): a secret always gets this popup, which draws dots.
    if not opts.secret and not M.builtin_input() then
        return vim.ui.input(opts, on_confirm)
    end
    local title = (opts.prompt or ""):gsub("[:=]?%s*$", ""):gsub("\n", " ")
    local original = opts.default and tostring(opts.default) or ""
    -- The popup has one line: a default of several shows them joined, and stays as it was
    -- unless it is edited.
    local default = original:gsub("\n", "⏎")
    local width = math.max(56, vim.fn.strdisplaywidth(title) + 4, vim.fn.strdisplaywidth(default) + 8)
    width = math.max(math.min(width, vim.o.columns - 4), 1)
    local buf = vim.api.nvim_create_buf(false, true)
    vim.bo[buf].bufhidden = "wipe"
    vim.api.nvim_buf_set_lines(buf, 0, -1, false, { default })
    local win = vim.api.nvim_open_win(buf, true, {
        relative = "cursor",
        row = 1,
        col = 0,
        width = width,
        height = 1,
        style = "minimal",
        border = "rounded",
        title = title ~= "" and (" " .. title .. " ") or nil,
        title_pos = title ~= "" and "left" or nil,
    })
    vim.api.nvim_set_option_value("wrap", false, { scope = "local", win = win })
    if opts.secret then
        -- Concealed by the window itself: every line, however long, and as it is typed.
        for o, v in pairs({ conceallevel = 2, concealcursor = "nvic" }) do
            vim.api.nvim_set_option_value(o, v, { scope = "local", win = win })
        end
        vim.fn.matchadd("Conceal", ".", 10, -1, { conceal = "•", window = win })
        vim.bo[buf].undolevels = -1
        pcall(function()
            vim.bo[buf].autocomplete = false
        end)
        vim.b[buf].completion = false -- blink.cmp
    end
    local done = false
    local function finish(text)
        if done then
            return
        end
        done = true
        vim.cmd("stopinsert")
        if vim.api.nvim_win_is_valid(win) then
            vim.api.nvim_win_close(win, true)
        end
        -- After the popup is gone, so a follow-up prompt opens where the cursor was.
        vim.schedule(function()
            on_confirm(text)
        end)
    end
    local function map(modes, lhs, fn)
        vim.keymap.set(modes, lhs, fn, { buffer = buf, nowait = true, silent = true })
    end
    map({ "i", "n" }, "<CR>", function()
        -- A paste may have brought more lines (often just the last line's end).
        local text = vim.trim(table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false), "\n"))
        if not text:find("\n") then
            text = table.concat(vim.api.nvim_buf_get_lines(buf, 0, -1, false))
        end
        finish(text == default and original or text)
    end)
    -- One <Esc> cancels, as on the command line.
    map({ "i", "n" }, "<Esc>", function()
        finish(nil)
    end)
    map("n", "q", function()
        finish(nil)
    end)
    map({ "i", "n" }, "<C-c>", function()
        finish(nil)
    end)
    if opts.completion == "file" or opts.completion == "dir" then
        map("i", "<Tab>", "<C-x><C-f>")
    end
    vim.api.nvim_create_autocmd("WinLeave", {
        buffer = buf,
        once = true,
        callback = function()
            finish(nil)
        end,
    })
    vim.cmd("startinsert!")
    return buf, win
end

---@param items string[]
---@param opts { prompt?: string }
---@param on_choice fun(item: string|nil)
function M.select(items, opts, on_choice)
    if not M.builtin() then
        return vim.ui.select(items, opts, on_choice)
    end
    if #items == 0 then
        return on_choice(nil)
    end
    local lines = {}
    local title = opts.prompt and opts.prompt:gsub("\n", " "):gsub(":%s*$", "")
    local width = vim.fn.strdisplaywidth(title or "")
    for i, item in ipairs(items) do
        local l = string
            .format(" %" .. #tostring(#items) .. "d  %s ", i, (opts.format_item or tostring)(item))
            :gsub("\n", "⏎")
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
        width = math.max(math.min(width + 2, vim.o.columns - 4), 1),
        height = math.min(#lines, math.max(vim.o.lines - 6, 3)),
        style = "minimal",
        border = "rounded",
        title = title and (" " .. title .. " ") or nil,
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
