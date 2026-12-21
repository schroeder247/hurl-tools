--- Icons for the plugin's panels in file explorers, tab lines and statuslines. .hurl files
--- already have one in nvim-web-devicons () and mini.icons (󰫵); the panels' filetypes
--- get the same Hurl icon in nvim-web-devicons. (mini.icons takes additions only through
--- its own setup: see :help hurl-icons.)
local M = {}

M.panels = {
    ["hurl-tests"] = { icon = "󰙨", name = "HurlTests" },
    ["hurl-variables"] = { icon = "󰫧", name = "HurlVariables" },
}

local done = false

function M.register()
    if done then
        return
    end
    done = true
    local ok, devicons = pcall(require, "nvim-web-devicons")
    if not ok or type(devicons.set_icon) ~= "function" then
        return
    end
    local base = devicons.get_icons_by_extension and devicons.get_icons_by_extension().hurl or {}
    local icons, by_ft = {}, {}
    for ft, it in pairs(M.panels) do
        icons[ft] = {
            icon = it.icon,
            color = base.color or "#FF0288",
            cterm_color = base.cterm_color or "198",
            name = it.name,
        }
        by_ft[ft] = ft
    end
    pcall(devicons.set_icon, icons)
    if type(devicons.set_icon_by_filetype) == "function" then
        pcall(devicons.set_icon_by_filetype, by_ft)
    end
end

return M
