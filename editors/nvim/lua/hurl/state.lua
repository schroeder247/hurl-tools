--- What hurl.nvim remembers: the profile each project runs with (kept between sessions),
--- secrets (this session only) and the latest results.
local M = {}

local listeners = {}

--- Calls `fn(root, profile)` when a project's profile changes.
function M.on_profile(fn)
    table.insert(listeners, fn)
end

local function state_file()
    return vim.fs.joinpath(vim.fn.stdpath("state"), "hurl", "profiles.json")
end

local profiles

local function load()
    if profiles then
        return profiles
    end
    profiles = {}
    local f = io.open(state_file(), "r")
    if f then
        local ok, data = pcall(vim.json.decode, f:read("*a"))
        f:close()
        if ok and type(data) == "table" then
            profiles = data
        end
    end
    return profiles
end

--- The profile a project runs with, or nil for none.
function M.profile(root)
    local p = load()[root]
    if p == "" or p == vim.NIL then
        return nil
    end
    return p
end

--- Every project's profile, by root.
function M.profiles()
    return vim.deepcopy(load())
end

function M.set_profile(root, name)
    load()
    profiles[root] = name
    local path = state_file()
    vim.fn.mkdir(vim.fs.dirname(path), "p")
    local f = io.open(path, "w")
    if f then
        local text = vim.json.encode(profiles)
        local out = require("hurl.json").format(text)
        f:write(out and (table.concat(out, "\n") .. "\n") or text)
        f:close()
    end
    for _, fn in ipairs(listeners) do
        pcall(fn, root, name)
    end
end

-- Secrets live in memory for this session only, and reach Hurl as HURL_SECRET_<name>,
-- which Hurl redacts in its output.
local secrets = {}

function M.secrets(root)
    return secrets[root] or {}
end

function M.set_secret(root, name, value)
    secrets[root] = secrets[root] or {}
    secrets[root][name] = value
end

function M.remove_secret(root, name)
    if secrets[root] then
        secrets[root][name] = nil
    end
end

--- Whether a secret is available to runs: set in this session, or in Neovim's environment.
function M.has_secret(root, name)
    return (secrets[root] and secrets[root][name] ~= nil)
        or vim.env["HURL_SECRET_" .. name] ~= nil
        or vim.env["HURL_VARIABLE_" .. name] ~= nil
end

-- Variables set with :Hurl var, for this session only: they win over settings, profiles
-- and .env files (`--variable`), until removed.
local variables = {}

function M.variables(root)
    return variables[root] or {}
end

function M.set_variable(root, name, value)
    variables[root] = variables[root] or {}
    variables[root][name] = value
end

function M.remove_variable(root, name)
    if variables[root] then
        variables[root][name] = nil
    end
end

--- Environment for a project's runs: its secrets, and session variables (for the debugger,
--- which takes no --variable).
function M.env(root)
    local env = {}
    for name, value in pairs(M.variables(root)) do
        env["HURL_VARIABLE_" .. name] = value
    end
    for name, value in pairs(M.secrets(root)) do
        env["HURL_SECRET_" .. name] = value
    end
    return env
end

return M
