-- Vega's controls for Windows and Linux, drawn by mpv itself.
--
-- The same layout as the macOS app: volume at the top right, play and skip
-- buttons in the middle, the title, track buttons and scrub bar at the
-- bottom. It also answers the `script-message vega ...` messages plugins
-- send (toast, action-show, controls), so Skip Intro works here too.

local mp = require "mp"
local utils = require "mp.utils"
local assdraw = require "mp.assdraw"

local HIDE_DELAY = 3
local TICK = 0.25
local MARGIN, PILL_H, SLOT = 14, 30, 30
local FONTS = { windows = "Segoe UI", darwin = "Helvetica Neue" }
local FONT = FONTS[mp.get_property("platform", "")] or "sans-serif"

local overlay = mp.create_osd_overlay("ass-events")
local state = {
    visible = false,
    last_move = 0,
    hover = nil,
    drag = nil,
    toast = nil,
    action = nil,
    base_sub_pos = nil,
    applied_sub_pos = nil,
    targets = {},
}
local hide_timer, tick_timer, toast_timer, action_timer

-- Geometry -------------------------------------------------------------------

local function scale()
    return mp.get_property_number("display-hidpi-scale", 1)
end

local function rounded_rect(ass, x, y, w, h, r)
    r = math.min(r, w / 2, h / 2)
    local c = r * 0.5523
    ass:move_to(x + r, y)
    ass:line_to(x + w - r, y)
    ass:bezier_curve(x + w - r + c, y, x + w, y + r - c, x + w, y + r)
    ass:line_to(x + w, y + h - r)
    ass:bezier_curve(x + w, y + h - r + c, x + w - r + c, y + h, x + w - r, y + h)
    ass:line_to(x + r, y + h)
    ass:bezier_curve(x + r - c, y + h, x, y + h - r + c, x, y + h - r)
    ass:line_to(x, y + r)
    ass:bezier_curve(x, y + r - c, x + r - c, y, x + r, y)
end

-- A filled ring segment from angle a0 to a1 (radians, clockwise from east).
local function arc(ass, cx, cy, r_in, r_out, a0, a1)
    local steps = 24
    for i = 0, steps do
        local a = a0 + (a1 - a0) * i / steps
        local px, py = cx + r_out * math.cos(a), cy + r_out * math.sin(a)
        if i == 0 then ass:move_to(px, py) else ass:line_to(px, py) end
    end
    for i = steps, 0, -1 do
        local a = a0 + (a1 - a0) * i / steps
        ass:line_to(cx + r_in * math.cos(a), cy + r_in * math.sin(a))
    end
end

local function polygon(ass, points)
    ass:move_to(points[1], points[2])
    for i = 3, #points, 2 do
        ass:line_to(points[i], points[i + 1])
    end
end

-- Drawing --------------------------------------------------------------------

local function shape(ass, style, draw)
    ass:new_event()
    ass:append("{\\an7\\pos(0,0)\\bord0\\shad0" .. style .. "}")
    ass:draw_start()
    draw(ass)
    ass:draw_stop()
end

local function glass(ass, x, y, w, h, r, hovered)
    local fill = hovered and "\\1c&H505050&\\1a&H38&" or "\\1c&H262626&\\1a&H50&"
    shape(ass, fill, function(a) rounded_rect(a, x, y, w, h, r) end)
    shape(ass, "\\1a&HFF&\\3c&HFFFFFF&\\3a&HD8&\\bord1", function(a) rounded_rect(a, x, y, w, h, r) end)
end

local WHITE = "\\1c&HFFFFFF&"

local function text(ass, x, y, align, size, body, extra)
    ass:new_event()
    ass:append(string.format("{\\an%d\\pos(%.1f,%.1f)\\fn%s\\fs%.1f\\bord0\\shad0%s%s}",
        align, x, y, FONT, size, WHITE, extra or ""))
    ass:append(body)
end

local icons = {}

function icons.play(ass, cx, cy, s)
    shape(ass, WHITE, function(a)
        polygon(a, { cx - 9 * s, cy - 13 * s, cx + 14 * s, cy, cx - 9 * s, cy + 13 * s })
    end)
end

function icons.pause(ass, cx, cy, s)
    shape(ass, WHITE, function(a)
        rounded_rect(a, cx - 10 * s, cy - 13 * s, 7 * s, 26 * s, 2 * s)
        rounded_rect(a, cx + 3 * s, cy - 13 * s, 7 * s, 26 * s, 2 * s)
    end)
end

local function skip_icon(ass, cx, cy, s, forward)
    local r = 11 * s
    local open = -math.pi / 2
    shape(ass, WHITE, function(a)
        if forward then
            arc(a, cx, cy, r - 1.6 * s, r, open + 0.35, open + 2 * math.pi - 0.1)
            polygon(a, { cx + 0.5 * s, cy - r - 4 * s, cx + 5 * s, cy - r + 0.8 * s, cx + 0.5 * s, cy - r + 5 * s })
        else
            arc(a, cx, cy, r - 1.6 * s, r, open + 0.1, open + 2 * math.pi - 0.35)
            polygon(a, { cx - 0.5 * s, cy - r - 4 * s, cx - 5 * s, cy - r + 0.8 * s, cx - 0.5 * s, cy - r + 5 * s })
        end
    end)
    text(ass, cx, cy + 0.5 * s, 5, 10 * s, "10", "\\b1")
end

function icons.back(ass, cx, cy, s) skip_icon(ass, cx, cy, s, false) end
function icons.forward(ass, cx, cy, s) skip_icon(ass, cx, cy, s, true) end

function icons.volume(ass, cx, cy, s, muted)
    shape(ass, WHITE, function(a)
        polygon(a, { cx - 10 * s, cy - 3.5 * s, cx - 6 * s, cy - 3.5 * s, cx - 1 * s, cy - 8 * s,
            cx - 1 * s, cy + 8 * s, cx - 6 * s, cy + 3.5 * s, cx - 10 * s, cy + 3.5 * s })
        if not muted then
            arc(a, cx - 1 * s, cy, 4 * s, 5.5 * s, -0.8, 0.8)
            arc(a, cx - 1 * s, cy, 7.5 * s, 9 * s, -0.85, 0.85)
        end
    end)
    if muted then
        shape(ass, WHITE, function(a)
            polygon(a, { cx + 3 * s, cy - 4 * s, cx + 4.2 * s, cy - 5.2 * s, cx + 10 * s, cy + 0.6 * s,
                cx + 8.8 * s, cy + 1.8 * s })
            polygon(a, { cx + 8.8 * s, cy - 5.2 * s, cx + 10 * s, cy - 4 * s, cx + 4.2 * s, cy + 1.8 * s,
                cx + 3 * s, cy + 0.6 * s })
        end)
    end
end

function icons.subtitles(ass, cx, cy, s)
    shape(ass, "\\1a&HFF&\\3c&HFFFFFF&\\bord" .. 1.5 * s, function(a)
        rounded_rect(a, cx - 9 * s, cy - 7 * s, 18 * s, 13 * s, 3 * s)
    end)
    shape(ass, WHITE, function(a)
        rounded_rect(a, cx - 5.5 * s, cy - 2 * s, 11 * s, 1.6 * s, 0.8 * s)
        rounded_rect(a, cx - 5.5 * s, cy + 1.5 * s, 7 * s, 1.6 * s, 0.8 * s)
    end)
end

function icons.audio(ass, cx, cy, s)
    shape(ass, WHITE, function(a)
        local heights = { 4, 10, 16, 10, 6 }
        for i, h in ipairs(heights) do
            local x = cx + (i - 3) * 3.6 * s - 0.8 * s
            rounded_rect(a, x, cy - h / 2 * s, 1.6 * s, h * s, 0.8 * s)
        end
    end)
end

function icons.speed(ass, cx, cy, s)
    shape(ass, WHITE, function(a)
        arc(a, cx, cy, 7.4 * s, 9 * s, 0, 2 * math.pi)
        polygon(a, { cx - 0.9 * s, cy + 0.9 * s, cx + 4.8 * s, cy - 5.4 * s, cx + 5.6 * s, cy - 4.6 * s,
            cx + 0.9 * s, cy + 0.9 * s })
    end)
end

-- State ----------------------------------------------------------------------

local function format_time(t)
    t = math.max(0, math.floor(t or 0))
    local h, m, sec = math.floor(t / 3600), math.floor(t / 60) % 60, t % 60
    if h > 0 then return string.format("%02d:%02d:%02d", h, m, sec) end
    return string.format("%02d:%02d", m, sec)
end

local function json_value(name)
    local raw = mp.get_property(name, "")
    if raw == "" then return nil end
    local value = utils.parse_json(raw)
    if type(value) == "string" then value = utils.parse_json(value) end
    return type(value) == "table" and value or nil
end

-- The show or movie a plugin recognized (anime first), as a title and the
-- line under it: "Episode 3 · Psyche", "Season 2 · Episode 5 · …", "1989".
local function titles()
    local info = json_value("user-data/vega/anime") or json_value("user-data/vega/media")
    if not (info and info.title) then
        return mp.get_property("media-title", ""), nil
    end
    local parts = {}
    if info.season then parts[#parts + 1] = "Season " .. tostring(info.season) end
    if info.episode then parts[#parts + 1] = "Episode " .. tostring(info.episode) end
    if info.episode_title and info.episode_title ~= "" then parts[#parts + 1] = info.episode_title end
    if #parts == 0 and info.year then parts[1] = tostring(info.year) end
    return info.title, #parts > 0 and table.concat(parts, " · ") or nil
end

local function escape(s)
    return (s:gsub("\\", "\\\226\128\139"):gsub("{", "\\{"):gsub("}", "\\}"):gsub("\n", "\\N"))
end

-- Layout and render ----------------------------------------------------------

local function layout(w, h, s)
    local m, pill, slot = MARGIN * s, PILL_H * s, SLOT * s
    local L = {}
    local top = m
    L.volume = { x = w - m - 168 * s, y = top, w = 168 * s, h = pill }
    L.scrub = { x = m, y = h - m - 32 * s, w = w - 2 * m, h = 28 * s }
    local br_w = 8 * s + slot * 3
    L.br = { x = w - m - br_w, y = L.scrub.y - 10 * s - pill, w = br_w, h = pill }
    local cx, cy = w / 2, h / 2
    L.play = { x = cx - 36 * s, y = cy - 36 * s, w = 72 * s, h = 72 * s }
    L.back = { x = cx - 137 * s, y = cy - 25 * s, w = 50 * s, h = 50 * s }
    L.forward = { x = cx + 87 * s, y = cy - 25 * s, w = 50 * s, h = 50 * s }
    return L
end

local function inside(r, x, y)
    return r and x >= r.x and x <= r.x + r.w and y >= r.y and y <= r.y + r.h
end

local function apply_sub_lift(w, h, title_top)
    if state.base_sub_pos == nil then
        state.base_sub_pos = mp.get_property_number("sub-pos", 100)
    end
    local pos = state.base_sub_pos
    if state.visible and h > 0 and title_top then
        local covered = (h - title_top + 10 * scale()) / h * 100
        pos = math.min(pos, math.max(50, math.floor(100 - covered + 34 / 720 * 100)))
    end
    if pos ~= state.applied_sub_pos then
        state.applied_sub_pos = pos
        mp.set_property_number("sub-pos", pos)
    end
end

local function render()
    local dims = mp.get_property_native("osd-dimensions")
    if not dims or dims.w == 0 then return end
    local w, h, s = dims.w, dims.h, scale()
    local ass = assdraw.ass_new()
    local idle = mp.get_property_bool("idle-active", false)
    state.targets = {}

    if state.toast then
        local size = 15 * s
        local tw = (#state.toast * 0.55 * size) + 32 * s
        glass(ass, w / 2 - tw / 2, MARGIN * s, tw, PILL_H * s, 15 * s)
        text(ass, w / 2, MARGIN * s + PILL_H * s / 2, 5, size, escape(state.toast))
    end

    if idle then
        text(ass, w / 2, h / 2, 5, 22 * s, "Drop a video here", "\\b1\\1a&H40&")
        overlay.res_x, overlay.res_y, overlay.data = w, h, ass.text
        overlay:update()
        return
    end

    local title_top = nil
    if state.visible then
        local L = layout(w, h, s)
        local paused = mp.get_property_bool("pause", false)
        local hv = state.hover

        -- volume
        local v = L.volume
        glass(ass, v.x, v.y, v.w, v.h, v.h / 2, hv == "volume" or hv == "mute")
        local track = { x = v.x + 12 * s, y = v.y + v.h / 2 - 2 * s, w = v.w - 62 * s, h = 4 * s }
        local level = math.min(1, mp.get_property_number("volume", 100) / 100)
        shape(ass, "\\1c&HFFFFFF&\\1a&HA0&", function(a) rounded_rect(a, track.x, track.y, track.w, track.h, 2 * s) end)
        shape(ass, WHITE, function(a) rounded_rect(a, track.x, track.y, track.w * level, track.h, 2 * s) end)
        shape(ass, WHITE, function(a) arc(a, track.x + track.w * level, track.y + 2 * s, 0, 7 * s, 0, 2 * math.pi) end)
        icons.volume(ass, v.x + v.w - 22 * s, v.y + v.h / 2, s, mp.get_property_bool("mute", false))
        state.targets.volume = { x = track.x - 6 * s, y = v.y, w = track.w + 12 * s, h = v.h, track = track }
        state.targets.mute = { x = v.x + v.w - 38 * s, y = v.y, w = 38 * s, h = v.h }

        -- centre buttons
        for _, id in ipairs({ "back", "play", "forward" }) do
            local r = L[id]
            glass(ass, r.x, r.y, r.w, r.h, r.w / 2, hv == id)
            local cx, cy = r.x + r.w / 2, r.y + r.h / 2
            if id == "play" then
                if paused then icons.play(ass, cx + 2 * s, cy, s) else icons.pause(ass, cx, cy, s) end
            else
                icons[id](ass, cx, cy, s)
            end
            state.targets[id] = r
        end

        -- track buttons
        local br = L.br
        glass(ass, br.x, br.y, br.w, br.h, br.h / 2, false)
        for i, id in ipairs({ "subtitles", "audio", "speed" }) do
            local slot = { x = br.x + 4 * s + (i - 1) * SLOT * s, y = br.y, w = SLOT * s, h = br.h }
            if hv == id then
                shape(ass, "\\1c&HFFFFFF&\\1a&HD0&", function(a) rounded_rect(a, slot.x, slot.y + 2 * s, slot.w, slot.h - 4 * s, 12 * s) end)
            end
            icons[id](ass, slot.x + slot.w / 2, slot.y + slot.h / 2, s)
            state.targets[id] = slot
        end

        -- Skip Intro and similar
        if state.action then
            local size = 17 * s
            local bw = #state.action.label * 0.55 * size + 36 * s
            local r = { x = w - MARGIN * s - bw, y = br.y - 14 * s - 38 * s, w = bw, h = 38 * s }
            glass(ass, r.x, r.y, r.w, r.h, r.h / 2, hv == "action")
            text(ass, r.x + r.w / 2, r.y + r.h / 2, 5, size, escape(state.action.label), "\\b1")
            state.targets.action = r
        end

        -- title
        local title, episode = titles()
        if title ~= "" then
            if episode then
                text(ass, MARGIN * s + 2 * s, br.y - 22 * s, 7, 24 * s, escape(title), "\\b1")
                text(ass, MARGIN * s + 2 * s, br.y + 9 * s, 7, 17 * s, escape(episode), "\\1a&H30&")
                title_top = br.y - 22 * s
            else
                text(ass, MARGIN * s + 2 * s, br.y, 7, 24 * s, escape(title), "\\b1")
                title_top = br.y
            end
        else
            title_top = br.y
        end

        -- scrub bar
        local sc = L.scrub
        glass(ass, sc.x, sc.y, sc.w, sc.h, sc.h / 2, false)
        local duration = mp.get_property_number("duration", 0)
        local position = state.drag and state.drag.kind == "scrub" and state.drag.time
            or mp.get_property_number("time-pos", 0)
        local label_w = 64 * s
        text(ass, sc.x + 12 * s, sc.y + sc.h / 2, 4, 14 * s, format_time(position), "\\b1\\1a&H20&")
        local remaining = duration > 0 and ("-" .. format_time(duration - position)) or "--:--"
        text(ass, sc.x + sc.w - 12 * s, sc.y + sc.h / 2, 6, 14 * s, remaining, "\\b1\\1a&H20&")
        local bar = { x = sc.x + 12 * s + label_w - 8 * s, w = sc.w - 2 * (12 * s + label_w) + 16 * s }
        bar.y, bar.h = sc.y + sc.h / 2 - 2 * s, 4 * s
        local frac = duration > 0 and math.min(1, math.max(0, position / duration)) or 0
        local cache = mp.get_property_number("demuxer-cache-time", 0)
        local buffered = duration > 0 and math.min(1, cache / duration) or 0
        shape(ass, "\\1c&HFFFFFF&\\1a&HB8&", function(a) rounded_rect(a, bar.x, bar.y, bar.w, bar.h, 2 * s) end)
        if buffered > frac then
            shape(ass, "\\1c&HFFFFFF&\\1a&H90&", function(a) rounded_rect(a, bar.x, bar.y, bar.w * buffered, bar.h, 2 * s) end)
        end
        shape(ass, WHITE, function(a) rounded_rect(a, bar.x, bar.y, bar.w * frac, bar.h, 2 * s) end)
        shape(ass, WHITE, function(a) arc(a, bar.x + bar.w * frac, bar.y + 2 * s, 0, 8 * s, 0, 2 * math.pi) end)
        state.targets.scrub = { x = bar.x - 8 * s, y = sc.y, w = bar.w + 16 * s, h = sc.h, track = bar }
    end

    apply_sub_lift(w, h, title_top)
    overlay.res_x, overlay.res_y, overlay.data = w, h, ass.text
    overlay:update()
end

-- Visibility -----------------------------------------------------------------

local function set_visible(visible)
    if state.visible == visible then return end
    state.visible = visible
    mp.set_property("user-data/vega/controls-visible", visible and "yes" or "no")
    if visible then tick_timer:resume() else tick_timer:kill() end
    render()
end

local function should_hide()
    if state.drag then return false end
    local mouse = mp.get_property_native("mouse-pos") or {}
    if mouse.hover == false then return true end
    if mp.get_property_bool("pause", false) then return false end
    return mp.get_time() - state.last_move >= HIDE_DELAY
end

local function poke()
    state.last_move = mp.get_time()
    set_visible(true)
    hide_timer:kill()
    hide_timer:resume()
end

-- Input ----------------------------------------------------------------------

local function target_at(x, y)
    for _, id in ipairs({ "action", "play", "back", "forward", "subtitles", "audio", "speed", "mute", "volume", "scrub" }) do
        if inside(state.targets[id], x, y) then return id end
    end
    return nil
end

local function track_fraction(track, x)
    return math.min(1, math.max(0, (x - track.x) / track.w))
end

local function drag_to(x)
    local d = state.drag
    if not d then return end
    local f = track_fraction(d.track, x)
    if d.kind == "scrub" then
        local duration = mp.get_property_number("duration", 0)
        d.time = f * duration
        mp.commandv("seek", d.time, "absolute+keyframes")
    else
        mp.set_property_number("volume", math.floor(f * 100 + 0.5))
    end
    render()
end

local actions = {
    play = function() mp.commandv("cycle", "pause") end,
    back = function() mp.commandv("seek", "-10") end,
    forward = function() mp.commandv("seek", "10") end,
    subtitles = function() mp.commandv("cycle", "sub") end,
    audio = function() mp.commandv("cycle", "audio") end,
    speed = function()
        local speeds = { 1, 1.25, 1.5, 2, 0.75 }
        local current = mp.get_property_number("speed", 1)
        local next_speed = speeds[1]
        for i, v in ipairs(speeds) do
            if math.abs(v - current) < 0.01 then next_speed = speeds[i % #speeds + 1] end
        end
        mp.set_property_number("speed", next_speed)
        mp.osd_message(string.format("Speed %gx", next_speed))
    end,
    mute = function() mp.commandv("cycle", "mute") end,
    action = function()
        if state.action then mp.command(state.action.command) end
    end,
}

local function on_click(event)
    local mouse = mp.get_property_native("mouse-pos") or {}
    local hit = state.visible and target_at(mouse.x, mouse.y) or nil
    if event.event == "down" then
        poke()
        if hit == "scrub" or hit == "volume" then
            state.drag = { kind = hit, track = state.targets[hit].track }
            drag_to(mouse.x)
        elseif hit then
            actions[hit]()
        elseif mp.get_property("user-data/vega/click-to-pause", "no") == "yes" then
            mp.commandv("cycle", "pause")
        end
    elseif event.event == "up" then
        local d = state.drag
        state.drag = nil
        if d and d.kind == "scrub" and d.time then
            mp.commandv("seek", d.time, "absolute+exact")
        end
        render()
    end
end

mp.add_forced_key_binding("MBTN_LEFT", "vega-click", on_click, { complex = true })
mp.add_forced_key_binding("MBTN_LEFT_DBL", "vega-double-click", function()
    local mouse = mp.get_property_native("mouse-pos") or {}
    if not (state.visible and target_at(mouse.x, mouse.y)) then mp.commandv("cycle", "fullscreen") end
end)

mp.observe_property("mouse-pos", "native", function(_, mouse)
    if not mouse then return end
    if state.drag then drag_to(mouse.x) return end
    if mouse.hover == false then set_visible(false) return end
    poke()
    local hover = target_at(mouse.x, mouse.y)
    if hover ~= state.hover then
        state.hover = hover
        render()
    end
end)

-- Plugin messages ------------------------------------------------------------

local function after(timer, seconds, fn)
    if timer then timer:kill() end
    seconds = tonumber(seconds) or 0
    if seconds > 0 then return mp.add_timeout(seconds, fn) end
    return nil
end

mp.register_script_message("vega", function(command, ...)
    local args = { ... }
    if command == "toast" then
        state.toast = args[1]
        toast_timer = after(toast_timer, args[2] or 3, function() state.toast = nil render() end)
        render()
    elseif command == "action-show" then
        state.action = { label = args[1], command = args[2] }
        action_timer = after(action_timer, args[3], function() state.action = nil render() end)
        render()
    elseif command == "action-hide" then
        state.action = nil
        render()
    elseif command == "controls" then
        if args[1] == "show" then poke() else set_visible(false) end
    end
end)

-- Wiring ---------------------------------------------------------------------

hide_timer = mp.add_periodic_timer(0.5, function()
    if state.visible and should_hide() then set_visible(false) end
end)
tick_timer = mp.add_periodic_timer(TICK, render)
tick_timer:kill()

for _, name in ipairs({ "pause", "osd-dimensions", "idle-active", "media-title", "user-data/vega/anime", "user-data/vega/media",
    "volume", "mute", "duration" }) do
    mp.observe_property(name, "native", function() render() end)
end
mp.observe_property("sub-pos", "number", function(_, value)
    if value and value ~= state.applied_sub_pos then
        state.base_sub_pos = value
    end
end)
mp.register_event("seek", function() if state.visible then render() end end)
mp.register_event("file-loaded", function() poke() end)
