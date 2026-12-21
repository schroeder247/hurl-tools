--- A small HTTP server inside the test Neovim (vim.uv), so tests need no network and no
--- other runtime. Answers JSON that echoes the request; /status/<n> answers that status,
--- /xml answers XML, /png answers bytes,
--- /slow/<ms> answers after a while.
local uv = vim.uv or vim.loop

local M = {}

local function respond(client, status, ctype, body, extra)
    local reasons = { [200] = "OK", [201] = "Created", [404] = "Not Found", [500] = "Internal Server Error" }
    local head = {
        string.format("HTTP/1.1 %d %s", status, reasons[status] or "Status"),
        "Content-Type: " .. ctype,
        "Content-Length: " .. #body,
        "X-Test: yes",
        "Connection: close",
    }
    for _, h in ipairs(extra or {}) do
        table.insert(head, h)
    end
    client:write(table.concat(head, "\r\n") .. "\r\n\r\n" .. body, function()
        client:shutdown(function()
            client:close()
        end)
    end)
end

local function handle(client, raw)
    local head, body = raw:match("^(.-)\r\n\r\n(.*)$")
    local method, path = head:match("^(%u+) (%S+)")
    local headers = {}
    for line in head:gmatch("[^\r\n]+") do
        local k, v = line:match("^([%w%-]+):%s*(.*)$")
        if k then
            headers[k:lower()] = v
        end
    end
    M.requests = M.requests or {}
    table.insert(M.requests, { method = method, path = path, headers = headers, body = body })
    local delay = tonumber(path:match("^/slow/(%d+)"))
    if delay then
        local timer = uv.new_timer()
        timer:start(delay, 0, function()
            timer:close()
            respond(client, 200, "application/json", '{"slow":true}')
        end)
        return
    end
    local status = tonumber(path:match("^/status/(%d+)")) or 200
    if path:match("^/xml") then
        return respond(client, 200, "application/xml", '<a><b id="1">x</b></a>')
    end
    if path:match("^/png") then
        return respond(client, 200, "image/png", "\137PNG\r\n\26\n\0\0\0\rIHDR")
    end
    local doc = string.format(
        '{"method":%q,"path":%q,"auth":%s,"body":%s,"user":{"id":7,"name":"Ann","tags":["a","b"]},"price":1.50}',
        method,
        path,
        headers.authorization and string.format("%q", headers.authorization) or "null",
        vim.json.encode(body or "")
    )
    respond(client, status, "application/json", doc, { "Set-Cookie: session=abc; Path=/" })
end

--- Starts the server; returns its port.
function M.start()
    local server = uv.new_tcp()
    server:bind("127.0.0.1", 0)
    server:listen(64, function(err)
        assert(not err, err)
        local client = uv.new_tcp()
        server:accept(client)
        local buf = ""
        client:read_start(function(rerr, chunk)
            if rerr or not chunk then
                client:close()
                return
            end
            buf = buf .. chunk
            local head = buf:match("^(.-)\r\n\r\n")
            if head then
                local len = tonumber(head:lower():match("content%-length:%s*(%d+)")) or 0
                local have = #buf - #head - 4
                if have >= len then
                    client:read_stop()
                    handle(client, buf)
                end
            end
        end)
    end)
    M.server = server
    M.port = server:getsockname().port
    return M.port
end

function M.stop()
    if M.server then
        M.server:close()
    end
end

return M
