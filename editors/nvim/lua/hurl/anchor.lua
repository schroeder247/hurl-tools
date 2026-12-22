--- Remembers which request something was about (the last run, a result, a row of the tests
--- view) while the file is edited, so a line number that moved never sends another request.
local project = require("hurl.project")

local M = {}

local ns = vim.api.nvim_create_namespace("hurl.anchor")

---@class hurl.Anchor
---@field file string
---@field line integer the request's line when it was remembered
---@field text string that line's text
---@field index integer which request of the file it was
---@field count integer how many requests the file had
---@field buf integer|nil
---@field mark integer|nil

--- The file's lines as a run would see them: the open buffer's, else the disk's.
local function lines_of(file)
    local buf = project.buffer(file)
    if buf then
        return vim.api.nvim_buf_get_lines(buf, 0, -1, false), buf
    end
    local ok, lines = pcall(vim.fn.readfile, file)
    return ok and lines or {}, nil
end

--- An extmark over a request line, reused when the line already has one.
local function mark_line(buf, line, text)
    local found = vim.api.nvim_buf_get_extmarks(buf, ns, { line - 1, 0 }, { line - 1, 0 }, { details = true })
    for _, m in ipairs(found) do
        if not m[4].invalid then
            return m[1]
        end
    end
    return vim.api.nvim_buf_set_extmark(buf, ns, line - 1, 0, { end_col = #text, invalidate = true })
end

--- Every request of `lines`, remembered: anchors by line.
---@param file string
---@param lines string[]
---@param buf integer|nil the buffer the lines are from
---@return table<integer, hurl.Anchor>
function M.all(file, lines, buf)
    local entries = project.entries(lines)
    local out = {}
    for _, e in ipairs(entries) do
        local text = lines[e.line]
        out[e.line] = {
            file = file,
            line = e.line,
            text = text,
            index = e.index,
            count = #entries,
            buf = buf,
            mark = buf and mark_line(buf, e.line, text) or nil,
        }
    end
    return out
end

--- Every request of a file as it is now.
function M.of_file(file)
    local lines, buf = lines_of(file)
    return M.all(file, lines, buf)
end

--- The line the request is on now, or nil when it's gone or can't be told apart.
---@param a hurl.Anchor
---@return integer|nil
function M.line(a)
    local lines, buf = lines_of(a.file)
    local entries = project.entries(lines)
    local tracked = a.mark ~= nil and a.buf == buf
    if tracked then
        local pos = vim.api.nvim_buf_get_extmark_by_id(buf, ns, a.mark, { details = true })
        if pos[1] and not pos[3].invalid then
            for _, e in ipairs(entries) do
                if e.line == pos[1] + 1 then
                    return e.line
                end
            end
        end
        tracked = pos[1] ~= nil
    end
    -- The line was rewritten, or the file read again: the same request by its place, when
    -- none was added or removed, else by its text, when only one has it.
    local same = #entries == a.count and entries[a.index] or nil
    if same and (tracked or lines[same.line] == a.text) then
        return same.line
    end
    local found
    for _, e in ipairs(entries) do
        if lines[e.line] == a.text then
            if found then
                return nil
            end
            found = e.line
        end
    end
    return found
end

return M
