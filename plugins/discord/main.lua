-- Discord: Rich Presence for Vega. Shows "Watching <show>", the episode
-- and its name, the time left (or Paused) and the poster, when the Anime
-- plugin (AniList) or the Movies & TV plugin (Cinemeta, TVmaze) recognized
-- the show or movie.
--
-- mpv scripts cannot open Unix sockets, so the connection to Discord
-- ($TMPDIR/discord-ipc-0) is kept by `vega discord-ipc <app-id> <state-file>`,
-- a helper built into the Vega binary. This script writes the activity JSON to
-- the state file; the helper sends it whenever it changes and exits, clearing
-- the presence, when the player quits.
--
-- Options (Settings › Extensions › Discord, saved in ~/.config/vega/script-opts/discord.conf):
--   enabled=no         opt in: friends can see what you watch
--   app_id=            your own Discord application id (optional; Vega's is built in)
--   show_title=yes     no: "Watching a video" without the title or cover
--   show_cover=yes     cover art for recognized anime, series and movies

local mp = require "mp"
local utils = require "mp.utils"
local options = require "mp.options"

-- The helper speaks to Discord over a Unix socket; Windows uses named pipes.
if mp.get_property("platform") == "windows" then return end

-- Vega's own Discord application (its name, "Vega", is what Discord shows
-- after "Watching"). The app_id option overrides it.
local DEFAULT_APP_ID = "1577915762239086602"

-- Shown when there is no cover, and small in the corner of one.
local LOGO = "https://diegoaybar.github.io/vega/icon-512.png"

local opts = {
    enabled = false,
    app_id = "",
    show_title = true,
    show_cover = true,
}

local helper = nil       -- { handle, app_id }
local state_file = nil
local written = nil      -- last JSON written
local warned = false
local rejected_id = nil  -- app id Discord refused; not retried until changed

local function vega_data(key)
    local v = mp.get_property_native("user-data/vega/" .. key)
    if v == nil or v == "" then
        return nil
    end
    return v
end

local function app_id()
    local id = (opts.app_id or ""):gsub("%s", "")
    if id == "" then
        id = DEFAULT_APP_ID
    end
    return id
end

local function state_path()
    if state_file then
        return state_file
    end
    local dir = vega_data("cache-dir") or os.getenv("TMPDIR") or "/tmp"
    mp.command_native({ name = "subprocess", args = { "mkdir", "-p", dir }, playback_only = false })
    state_file = utils.join_path(dir, string.format("discord-%d.json", mp.get_property_number("pid", 0)))
    return state_file
end

local function write_state(json)
    if json == written then
        return
    end
    local path = state_path()
    local tmp = path .. ".tmp"
    local f = io.open(tmp, "w")
    if not f then
        return
    end
    f:write(json)
    f:close()
    os.rename(tmp, path)
    written = json
end

-- Discord wants 2–128 characters in each text field.
local function clip(s)
    s = tostring(s or "")
    if #s > 128 then
        s = s:sub(1, 125):gsub("[\128-\191]*$", ""):gsub("[\192-\255]$", "") .. "..."
    end
    if #s < 2 then
        s = s .. "  "
    end
    return s
end

-- What a plugin recognized: anime first, then movies and series.
local function recognized()
    for _, key in ipairs({ "anime", "media" }) do
        local raw = vega_data(key)
        local info = raw and utils.parse_json(raw)
        if type(info) == "table" and info.title then
            return info
        end
    end
end

-- "Season 2 · Episode 5 · Lost and Found", "Episode 3 · Psyche", or nil.
local function episode_line(info)
    local parts = {}
    if info.season then parts[#parts + 1] = "Season " .. info.season end
    if info.episode then parts[#parts + 1] = "Episode " .. info.episode end
    if info.episode_title and info.episode_title ~= "" then parts[#parts + 1] = info.episode_title end
    return #parts > 0 and table.concat(parts, " · ") or nil
end

local function link_label(url)
    if url:find("anilist%.co") then return "View on AniList" end
    if url:find("imdb%.com") then return "View on IMDb" end
    if url:find("tvmaze%.com") then return "View on TVmaze" end
    return "View details"
end

local function build_activity()
    if mp.get_property_native("idle-active") or not mp.get_property("path") then
        return nil
    end
    local paused = mp.get_property_native("pause")
    local pos = mp.get_property_number("time-pos")
    local duration = mp.get_property_number("duration")
    local speed = mp.get_property_number("speed", 1)
    local a = { type = 3 } -- "Watching"
    local info = recognized()

    if opts.show_title then
        -- Friends' member list then reads "Watching <title>", not "Watching Vega".
        a.status_display_type = 2
        if info then
            a.details = clip(info.year and not info.episode and string.format("%s (%d)", info.title, info.year) or info.title)
            a.state = episode_line(info)
        else
            a.details = clip(mp.get_property("media-title") or mp.get_property("filename") or "a video")
        end
    else
        a.details = "Watching a video"
    end
    if paused then
        a.state = a.state and (a.state .. " · Paused") or "Paused"
    end
    if a.state then
        a.state = clip(a.state)
    end

    if not paused and pos and speed and speed > 0 then
        local now = os.time()
        local start = math.floor(now - pos / speed)
        a.timestamps = { start = start }
        if duration and duration > 0 and duration >= pos then
            a.timestamps["end"] = math.floor(now + (duration - pos) / speed)
        end
    end

    local cover = opts.show_title and opts.show_cover and info and info.cover
    a.assets = {
        large_image = cover or LOGO,
        large_text = opts.show_title and a.details or "Vega",
    }
    if cover then
        a.assets.small_image = LOGO
        a.assets.small_text = "Vega"
    end
    if opts.show_title and info and info.url then
        a.buttons = { { label = link_label(info.url), url = info.url } }
    end
    return a
end

local function update()
    if not helper then
        return
    end
    local a = build_activity()
    write_state(a and utils.format_json(a) or "")
end

local function stop_helper()
    if helper then
        mp.abort_async_command(helper.handle)
        helper = nil
    end
    written = nil
    if state_file then
        os.remove(state_file)
    end
end

local function start_helper(id)
    local exe = vega_data("exe")
    if not exe then
        return -- not set yet (or not running in Vega): apply() runs again when it is
    end
    write_state("")
    local h = {}
    h.app_id = id
    h.handle = mp.command_native_async({
        name = "subprocess",
        args = { exe, "discord-ipc", id, state_path() },
        playback_only = false,
        capture_stderr = true,
    }, function(_, res)
        if helper ~= h then
            return
        end
        helper = nil
        if res and res.status == 3 then
            rejected_id = id
            mp.msg.warn("Discord rejected application id " .. id .. ": " .. (res.stderr or ""))
            mp.commandv("script-message", "vega", "toast",
                "Discord did not accept the application ID. Check it in Settings › Extensions › Discord.", "5")
        elseif res and res.status ~= 0 and not res.killed_by_us then
            mp.msg.warn("discord-ipc exited: " .. tostring(res.status) .. " " .. (res.stderr or res.error_string or ""))
        end
    end)
    helper = h
    update()
end

local function apply()
    local id = app_id()
    if not opts.enabled or id == "" or id == rejected_id then
        stop_helper()
        if opts.enabled and id == "" and not warned then
            warned = true
            mp.commandv("script-message", "vega", "toast",
                "Discord needs an application ID: see Settings › Extensions › Discord.", "5")
        end
        return
    end
    if helper and helper.app_id ~= id then
        stop_helper()
    end
    if not helper then
        start_helper(id)
    else
        update()
    end
end

options.read_options(opts, "discord", function()
    rejected_id = nil
    written = nil
    apply()
end)

for _, prop in ipairs({ "pause", "speed", "duration", "media-title", "idle-active", "user-data/vega/anime", "user-data/vega/media" }) do
    mp.observe_property(prop, "native", update)
end
mp.register_event("file-loaded", update)
mp.register_event("playback-restart", update) -- after seeks
mp.register_event("end-file", update)
mp.register_event("shutdown", stop_helper)
-- Vega publishes its path after the scripts have started.
mp.observe_property("user-data/vega/exe", "native", apply)
