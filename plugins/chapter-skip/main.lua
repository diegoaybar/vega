local mp = require "mp"
local options = require "mp.options"

local opts = {
    patterns = "^op$|^op |opening|^intro|^avant|^ed$|^ed |ending|credits|preview|^recap",
    auto = false,
    seconds = 10,
}
options.read_options(opts, "chapter-skip", function() end)

local name = mp.get_script_name()

local function kind_of(title)
    if not title then
        return nil
    end
    local t = title:lower()
    for pattern in opts.patterns:gmatch("[^|]+") do
        if t:find(pattern) then
            if t:find("recap") then
                return "Skip Recap"
            elseif t:find("ed") == 1 or t:find("ending") or t:find("credits") or t:find("preview") then
                return "Skip Credits"
            end
            return "Skip Intro"
        end
    end
    return nil
end

local function vega(...)
    mp.commandv("script-message", "vega", ...)
end

local function skip()
    mp.commandv("add", "chapter", 1)
end

local function on_chapter(_, index)
    if index == nil or index < 0 then
        vega("action-hide")
        return
    end
    local title = mp.get_property("chapter-list/" .. index .. "/title")
    local label = kind_of(title)
    if not label then
        vega("action-hide")
    elseif opts.auto then
        skip()
        vega("toast", "Skipped " .. title, "2")
    else
        vega("action-show", label, "script-message-to " .. name .. " skip", tostring(opts.seconds))
    end
end

mp.register_script_message("skip", skip)
mp.register_script_message("toggle-auto", function()
    opts.auto = not opts.auto
    vega("toast", opts.auto and "Auto-skip on" or "Auto-skip off", "2")
end)

mp.observe_property("chapter", "number", on_chapter)
vega("menu-add", "chapter-skip-auto", "Toggle Auto-Skip", "script-message-to " .. name .. " toggle-auto")
