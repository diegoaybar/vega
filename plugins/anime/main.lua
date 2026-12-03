-- Anime: identifies the show on AniList, adds Opening/Ending chapters from
-- AniSkip (so Chapter Skip can offer Skip Intro / Skip Credits), and
-- publishes the show for other plugins in user-data/vega/anime.
--
-- Options (Settings › Extensions › Anime, saved in ~/.config/vega/script-opts/anime.conf):
--   chapters=yes       add OP/ED chapters from AniSkip
--   announce=yes       show a toast with the show and episode

local mp = require "mp"
local utils = require "mp.utils"
local options = require "mp.options"

local opts = {
    chapters = true,
    announce = true,
}

local name = mp.get_script_name()
local current = nil -- { key, show, episode, media, chapters_done }

local function vega(...)
    mp.commandv("script-message", "vega", ...)
end

local function log(...)
    mp.msg.info(...)
end

------------------------------------------------------------------------------
-- Title parsing
------------------------------------------------------------------------------

local function trim(s)
    return (s:gsub("^[%s%-_%.:|]+", ""):gsub("[%s%-_%.:|]+$", ""))
end

-- Returns show name, episode number (or nil) from a media title or file name.
local function parse_title(raw)
    if not raw or raw == "" then
        return nil
    end
    local s = raw:gsub("^.*/", "")
    s = s:gsub("%.[%w]+$", function(ext)
        return #ext <= 5 and "" or ext
    end)
    if not s:find(" ") then
        s = s:gsub("[_%.]", " ")
    end
    -- release-group and quality tags: [SubsPlease] ... (1080p) [ABCD1234]
    s = s:gsub("%b[]", " "):gsub("%(%d+p%)", " "):gsub("%(%x%x%x%x%x%x%x%x%)", " ")
    s = s:gsub("%s+", " ")

    local season = nil
    local patterns = {
        "^(.-)%s*[Ss](%d+)%s*[Ee](%d+)",
        "^(.-)%s*[Ee]pisode%s*(%d+)",
        "^(.-)%s*[Ee][Pp]%.?%s*(%d+)",
        "^(.-)%s+%-%s+(%d+)",
        "^(.-)%s*#(%d+)",
        "^(.-)%s*第(%d+)話",
        "^(.-)%s+(%d+)%s*$",
    }
    for i, p in ipairs(patterns) do
        local a, b, c = s:match(p)
        if a then
            local show, episode = a, b
            if i == 1 then
                season, episode = tonumber(b), c
            end
            show = trim(show)
            if season and season > 1 then
                show = show .. " Season " .. season
            end
            if show ~= "" then
                return show, tonumber(episode)
            end
        end
    end
    return trim(s), nil
end

------------------------------------------------------------------------------
-- HTTP via curl (async)
------------------------------------------------------------------------------

-- `stdin` (optional) is fed to curl, e.g. headers read with `-H @-`, so
-- secrets stay out of the process list and mpv's log.
local function curl(args, callback, stdin)
    local cmd = { "curl", "-sfL", "--max-time", "15" }
    for _, a in ipairs(args) do
        cmd[#cmd + 1] = a
    end
    mp.command_native_async({
        name = "subprocess",
        args = cmd,
        capture_stdout = true,
        capture_stderr = true,
        playback_only = false,
        stdin_data = stdin,
    }, function(success, result)
        if not success or not result or result.status ~= 0 then
            callback(nil)
            return
        end
        callback(result.stdout)
    end)
end

local function get_json(args, callback)
    curl(args, function(body)
        callback(body and utils.parse_json(body) or nil)
    end)
end

------------------------------------------------------------------------------
-- AniList
------------------------------------------------------------------------------

local ANILIST_QUERY = [[
query ($search: String) {
  Page(perPage: 1) {
    media(search: $search, type: ANIME, sort: SEARCH_MATCH) {
      id idMal episodes format status seasonYear averageScore siteUrl
      title { romaji english native }
      coverImage { large }
      nextAiringEpisode { episode timeUntilAiring }
    }
  }
}]]

local function anilist_search(show, callback)
    local body = utils.format_json({ query = ANILIST_QUERY, variables = { search = show } })
    get_json({
        "-X", "POST",
        "-H", "Content-Type: application/json",
        "-H", "Accept: application/json",
        "--data", body,
        "https://graphql.anilist.co",
    }, function(data)
        local media = data and data.data and data.data.Page and data.data.Page.media
        callback(media and media[1] or nil)
    end)
end

local function display_title(media)
    local t = media.title or {}
    return t.english or t.romaji or t.native or "?"
end

local function announce(media, episode)
    if not opts.announce then
        return
    end
    local parts = { display_title(media) }
    if episode then
        if media.episodes then
            parts[#parts + 1] = string.format("Ep %d/%d", episode, media.episodes)
        else
            parts[#parts + 1] = string.format("Ep %d", episode)
        end
    end
    if media.averageScore then
        parts[#parts + 1] = string.format("★ %d%%", media.averageScore)
    end
    local nxt = media.nextAiringEpisode
    if nxt and nxt.timeUntilAiring then
        local days = math.floor(nxt.timeUntilAiring / 86400)
        parts[#parts + 1] = string.format("ep %d in %dd", nxt.episode, days)
    end
    vega("toast", table.concat(parts, "  ·  "), "4")
end

------------------------------------------------------------------------------
-- AniSkip chapters
------------------------------------------------------------------------------

local SKIP_TITLES = {
    op = "Opening",
    ["mixed-op"] = "Opening",
    ed = "Ending",
    ["mixed-ed"] = "Ending",
    recap = "Recap",
}

local function apply_chapters(results, duration)
    local existing = mp.get_property_number("chapter-list/count", 0)
    if existing > 0 then
        log("file already has chapters, keeping them")
        return
    end
    table.sort(results, function(a, b)
        return a.interval.startTime < b.interval.startTime
    end)
    local chapters = {}
    local cursor = 0
    for _, r in ipairs(results) do
        local s, e = r.interval.startTime, r.interval.endTime
        local title = SKIP_TITLES[r.skipType]
        if title and s >= cursor and e > s and s < duration then
            if s - cursor > 1 or #chapters == 0 then
                chapters[#chapters + 1] = { title = "Episode", time = cursor }
            end
            chapters[#chapters + 1] = { title = title, time = s }
            cursor = math.min(e, duration)
        end
    end
    if #chapters == 0 then
        return
    end
    if duration - cursor > 2 then
        chapters[#chapters + 1] = { title = "Episode", time = cursor }
    end
    if chapters[1].time > 0 then
        table.insert(chapters, 1, { title = "Episode", time = 0 })
    end
    mp.set_property_native("chapter-list", chapters)
    log(string.format("added %d chapters from AniSkip", #chapters))
end

local function fetch_chapters(state)
    if not opts.chapters or state.chapters_done or not state.media.idMal or not state.episode then
        return
    end
    local duration = mp.get_property_number("duration", 0)
    if duration <= 0 then
        return -- retried when the duration is known
    end
    state.chapters_done = true
    local url = string.format(
        "https://api.aniskip.com/v2/skip-times/%d/%d?types=op&types=ed&types=mixed-op&types=mixed-ed&types=recap&episodeLength=%d",
        state.media.idMal, state.episode, math.floor(duration)
    )
    get_json({ url }, function(data)
        if current ~= state then
            return
        end
        if data and data.found and data.results then
            apply_chapters(data.results, duration)
        end
    end)
end

------------------------------------------------------------------------------
-- Flow
------------------------------------------------------------------------------

local function identify()
    local title = mp.get_property("media-title", "")
    local show, episode = parse_title(title)
    if not show or show == "" then
        show, episode = parse_title(mp.get_property("filename", ""))
    end
    if not show or show == "" then
        return
    end
    local key = show .. "#" .. tostring(episode)
    if current and current.key == key then
        return
    end
    local state = { key = key, show = show, episode = episode }
    current = state
    log(string.format("looking up '%s' episode %s", show, tostring(episode)))
    anilist_search(show, function(media)
        if current ~= state then
            return
        end
        if not media then
            log("not found on AniList: " .. show)
            return
        end
        state.media = media
        mp.set_property("user-data/vega/anime", utils.format_json({
            anilist_id = media.id,
            mal_id = media.idMal,
            title = display_title(media),
            episode = episode,
            episodes = media.episodes,
            url = media.siteUrl,
            cover = media.coverImage and media.coverImage.large or nil,
        }))
        announce(media, episode)
        fetch_chapters(state)
    end)
end

mp.register_event("file-loaded", function()
    current = nil
    mp.set_property("user-data/vega/anime", "")
    identify()
end)

mp.observe_property("duration", "number", function(_, duration)
    if current and current.media and duration and duration > 0 then
        fetch_chapters(current)
    end
end)

options.read_options(opts, "anime", function() end)

mp.register_script_message("open-anilist", function()
    if current and current.media and current.media.siteUrl then
        mp.command_native({ name = "subprocess", args = { "open", current.media.siteUrl }, playback_only = false })
    end
end)

mp.register_script_message("show-info", function()
    if current and current.media then
        announce(current.media, current.episode)
    else
        vega("toast", "Not recognized as anime", "2")
    end
end)

vega("menu-add", "anime-info", "Anime Info", "script-message-to " .. name .. " show-info")
vega("menu-add", "anime-open", "Open on AniList", "script-message-to " .. name .. " open-anilist")
