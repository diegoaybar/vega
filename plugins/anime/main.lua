-- Anime: identifies the show on AniList, adds Opening/Ending chapters from
-- AniSkip (so Chapter Skip can offer Skip Intro / Skip Credits), and, when
-- Vega's Japanese study line is on, downloads matching Japanese subtitles
-- from Jimaku.
--
-- Options (~/.config/vega/script-opts/anime.conf or Settings › Learning):
--   jimaku_key=        Jimaku API key (https://jimaku.cc/account)
--   chapters=yes       add OP/ED chapters from AniSkip
--   announce=yes       show a toast with the show and episode

local mp = require "mp"
local utils = require "mp.utils"
local options = require "mp.options"

local opts = {
    jimaku_key = "",
    chapters = true,
    announce = true,
}

local name = mp.get_script_name()
local current = nil -- { key, show, episode, media, chapters_done, jimaku_done }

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

local function curl(args, callback)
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
-- Jimaku (Japanese subtitles)
------------------------------------------------------------------------------

local SUB_EXTENSIONS = { srt = 1, ass = 2, ssa = 3, vtt = 4 }

local function study_enabled()
    return mp.get_property("user-data/vega/study", "no") == "yes"
end

local function has_japanese_track()
    for _, t in ipairs(mp.get_property_native("track-list", {})) do
        if t.type == "sub" then
            local lang = (t.lang or ""):lower()
            local title = (t.title or ""):lower()
            if lang == "ja" or lang == "jpn" or lang == "jp" or title:find("japanese") then
                return true
            end
        end
    end
    return false
end

local function cache_dir()
    local base = mp.get_property("user-data/vega/cache-dir", "")
    if base == "" then
        base = mp.command_native({ "expand-path", "~~cache/" })
    end
    local dir = utils.join_path(base, "jimaku")
    mp.command_native({ name = "subprocess", args = { "mkdir", "-p", dir }, playback_only = false })
    return dir
end

local function pick_file(files)
    local best, best_rank = nil, 99
    for _, f in ipairs(files) do
        local ext = (f.name or ""):match("%.(%w+)$")
        local rank = ext and SUB_EXTENSIONS[ext:lower()]
        if rank and rank < best_rank then
            best, best_rank = f, rank
        end
    end
    return best
end

local function jimaku_headers()
    return { "-H", "Authorization: " .. opts.jimaku_key, "-H", "Accept: application/json" }
end

local function fetch_jimaku(state)
    if state.jimaku_done or opts.jimaku_key == "" or not study_enabled() or not state.episode then
        return
    end
    if has_japanese_track() then
        return
    end
    state.jimaku_done = true
    local args = jimaku_headers()
    args[#args + 1] = string.format("https://jimaku.cc/api/entries/search?anime=true&anilist_id=%d", state.media.id)
    get_json(args, function(entries)
        if current ~= state then
            return
        end
        local entry = type(entries) == "table" and entries[1] or nil
        if not entry then
            vega("toast", "No Japanese subtitles on Jimaku for this show", "3")
            return
        end
        local files_args = jimaku_headers()
        files_args[#files_args + 1] = string.format(
            "https://jimaku.cc/api/entries/%d/files?episode=%d", entry.id, state.episode
        )
        get_json(files_args, function(files)
            if current ~= state then
                return
            end
            local file = type(files) == "table" and pick_file(files) or nil
            if not file then
                vega("toast", string.format("No Japanese subtitles on Jimaku for episode %d", state.episode), "3")
                return
            end
            local safe = file.name:gsub("[^%w%._%-]", "_")
            local path = utils.join_path(cache_dir(), string.format("%d-%d-%s", entry.id, state.episode, safe))
            local download = jimaku_headers()
            for _, a in ipairs({ "-o", path, file.url }) do
                download[#download + 1] = a
            end
            curl(download, function(ok)
                if current ~= state or not ok then
                    return
                end
                mp.commandv("sub-add", path, "auto", "Japanese (Jimaku)", "ja")
                log("loaded Japanese subtitles from Jimaku: " .. file.name)
            end)
        end)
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
            url = media.siteUrl,
        }))
        announce(media, episode)
        fetch_chapters(state)
        fetch_jimaku(state)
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

mp.observe_property("user-data/vega/study", "string", function()
    if current and current.media then
        fetch_jimaku(current)
    end
end)

options.read_options(opts, "anime", function()
    if current and current.media then
        current.jimaku_done = false
        fetch_jimaku(current)
    end
end)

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
