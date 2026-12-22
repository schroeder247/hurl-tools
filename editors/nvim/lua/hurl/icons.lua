--- Icons for the plugin's panels in tab lines and statuslines. .hurl files already have
--- one in nvim-web-devicons () and mini.icons (󰫵); the panels' filetypes are added to
--- whichever of the two is set up, without changing an icon the user chose.
local M = {}

M.panels = {
    ["hurl-tests"] = { icon = "󰙨", name = "HurlTests" },
    ["hurl-variables"] = { icon = "󰫧", name = "HurlVariables" },
    ["hurl-cookies"] = { icon = "󰆘", name = "HurlCookies" },
    ["hurl-settings"] = { icon = "󰒓", name = "HurlSettings" },
}

local done = false

function M.register()
    if done then
        return
    end
    done = true
    -- mini.icons (LazyVim's, also standing in for nvim-web-devicons) takes additions
    -- only through its setup: run it again with the user's own config plus ours.
    local mini = rawget(_G, "MiniIcons")
    if type(mini) == "table" and type(mini.config) == "table" and type(mini.setup) == "function" then
        local cfg = vim.deepcopy(mini.config)
        cfg.filetype = cfg.filetype or {}
        local added = false
        for ft, it in pairs(M.panels) do
            if cfg.filetype[ft] == nil then
                cfg.filetype[ft] = { glyph = it.icon, hl = "MiniIconsRed" }
                added = true
            end
        end
        if added then
            pcall(mini.setup, cfg)
        end
        return
    end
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
