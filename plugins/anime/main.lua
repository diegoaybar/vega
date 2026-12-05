-- Anime: recognizes the show on AniList and publishes it in
-- user-data/vega/anime (Vega's title, Discord and the audio menu read it),
-- looks up the episode's title, adds Opening/Ending chapters from AniSkip,
-- offers Skip Intro / Skip Credits on such chapters in any video, and can
-- mark episodes watched on the user's AniList.
--
-- Options: Settings › Extensions › Anime, saved in ~/.config/vega/script-opts/anime.conf.

local mp = require "mp"
local utils = require "mp.utils"
local options = require "mp.options"

local opts = {
    chapters = true,
    skip_auto = false,
    skip_seconds = 10,
    anilist_sync = false,
    anilist_token = "",
}

local name = mp.get_script_name()
local current = nil -- { key, show, episode, media, episode_title, chapters_done, synced }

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

local ANILIST = "https://graphql.anilist.co"

local SEARCH = [[
query ($search: String) {
  Page(perPage: 5) {
    media(search: $search, type: ANIME, sort: SEARCH_MATCH) {
      id idMal episodes countryOfOrigin siteUrl
      title { romaji english native }
      synonyms
      coverImage { large }
      nextAiringEpisode { episode timeUntilAiring }
      streamingEpisodes { title }
    }
  }
}]]

-- Runs a GraphQL query. With `token`, it goes in a header read from stdin so
-- it never shows up in the process list or mpv's log.
local function anilist(query, variables, token, callback)
    local args = {
        "-X", "POST",
        "-H", "Content-Type: application/json",
        "-H", "Accept: application/json",
        "--data", utils.format_json({ query = query, variables = variables }),
    }
    local stdin = nil
    if token then
        args[#args + 1] = "-H"
        args[#args + 1] = "@-"
        stdin = "Authorization: Bearer " .. token .. "\n"
    end
    args[#args + 1] = ANILIST
    curl(args, function(body)
        callback(body and utils.parse_json(body) or nil)
    end, stdin)
end

local function tokens(s)
    local out = {}
    s = tostring(s or ""):lower():gsub("'", ""):gsub("\226\128\153", "") -- ' and ’
    for w in s:gmatch("[%w\128-\255]+") do
        local noise = w == "season" or w == "the" or w == "part" or w == "cour" or w:match("^%d+%a%a$")
        if not w:match("^%d+$") and not noise then out[w] = true end
    end
    return out
end

-- How well one of a result's titles matches the searched show, 0 to 1: the
-- share of words found both ways, so "Dark" isn't taken for "Dark
-- Gathering" nor "Breaking Bad" for an unrelated anime.
local function match_score(media, show)
    local wanted = tokens(show)
    local names = {}
    for _, t in pairs(media.title or {}) do names[#names + 1] = t end
    for _, t in ipairs(media.synonyms or {}) do names[#names + 1] = t end
    local best = 0
    for _, name in ipairs(names) do
        local have = tokens(name)
        local total, found, size = 0, 0, 0
        for w in pairs(wanted) do
            total = total + 1
            if have[w] then found = found + 1 end
        end
        for _ in pairs(have) do size = size + 1 end
        if total == 0 then return 1 end
        best = math.max(best, math.min(found / total, found / math.max(size, 1)))
    end
    return best
end

-- AniList's closest result, if it is close enough.
local function best_match(results, show)
    local pick, best = nil, 0.59
    for _, media in ipairs(results or {}) do
        local score = match_score(media, show)
        if score > best then pick, best = media, score end
    end
    return pick
end

local function display_title(media)
    local t = media.title or {}
    return t.english or t.romaji or t.native or "?"
end

-- The show's original language, for naming an audio track that doesn't say.
local ORIGIN_LANGUAGE = { JP = "ja", CN = "zh", KR = "ko", TW = "zh" }

local function publish(state)
    local media = state.media
    mp.set_property("user-data/vega/anime", utils.format_json({
        anilist_id = media.id,
        mal_id = media.idMal,
        title = display_title(media),
        episode = state.episode,
        episode_title = state.episode_title,
        episodes = media.episodes,
        url = media.siteUrl,
        cover = media.coverImage and media.coverImage.large or nil,
        language = ORIGIN_LANGUAGE[media.countryOfOrigin or ""],
    }))
end

local function describe(state)
    local parts = { display_title(state.media) }
    if state.episode then
        parts[#parts + 1] = "Episode " .. state.episode
    end
    local nxt = state.media.nextAiringEpisode
    if nxt and nxt.timeUntilAiring then
        parts[#parts + 1] = string.format("episode %d in %d days", nxt.episode, math.floor(nxt.timeUntilAiring / 86400))
    end
    return table.concat(parts, "  ·  ")
end

-- The episode's own title ("Psyche"): AniList lists it for streamed shows
-- as "Episode 3 - Psyche"; otherwise ask Jikan, MyAnimeList's public API.
local function fetch_episode_title(state)
    if not state.episode then
        return
    end
    for _, e in ipairs(state.media.streamingEpisodes or {}) do
        local n, title = (e.title or ""):match("^[Ee]pisode%s+(%d+)%s*[%-–—:]%s*(.+)$")
        if tonumber(n) == state.episode and title then
            state.episode_title = title
            publish(state)
            return
        end
    end
    if not state.media.idMal then
        return
    end
    local url = string.format("https://api.jikan.moe/v4/anime/%d/episodes/%d", state.media.idMal, state.episode)
    get_json({ url }, function(data)
        local title = data and data.data and data.data.title
        if current ~= state or type(title) ~= "string" or title == "" then
            return
        end
        state.episode_title = title
        publish(state)
    end)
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
    if mp.get_property_number("chapter-list/count", 0) > 0 then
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
        if current == state and data and data.found and data.results then
            apply_chapters(data.results, duration)
        end
    end)
end

------------------------------------------------------------------------------
-- Skip Intro / Skip Credits, for any video with such chapters
------------------------------------------------------------------------------

local SKIPPABLE = { "^op$", "^op ", "opening", "^intro", "^avant", "^ed$", "^ed ", "ending", "credits", "preview", "^recap" }

local function skip_label(title)
    local t = (title or ""):lower()
    for _, pattern in ipairs(SKIPPABLE) do
        if t:find(pattern) then
            if t:find("recap") then
                return "Skip Recap"
            elseif t:find("^ed") or t:find("ending") or t:find("credits") or t:find("preview") then
                return "Skip Credits"
            end
            return "Skip Intro"
        end
    end
    return nil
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
    local label = skip_label(title)
    if not label then
        vega("action-hide")
    elseif opts.skip_auto then
        skip()
        vega("toast", "Skipped " .. title, "2")
    else
        vega("action-show", label, "script-message-to " .. name .. " skip", tostring(opts.skip_seconds))
    end
end

------------------------------------------------------------------------------
-- AniList sync
------------------------------------------------------------------------------

local ENTRY = [[
query ($id: Int) {
  Media(id: $id) { episodes mediaListEntry { progress status } }
}]]

local SAVE = [[
mutation ($id: Int, $progress: Int, $status: MediaListStatus) {
  SaveMediaListEntry(mediaId: $id, progress: $progress, status: $status) { progress status }
}]]

local function token()
    local t = (opts.anilist_token or ""):gsub("%s+", "")
    t = t:match("access_token=([^&]+)") or t
    return t ~= "" and t or nil
end

-- Marks the current episode watched, unless the list is already past it.
local function sync(state)
    local auth = token()
    if not opts.anilist_sync or not auth or state.synced or not state.media or not state.episode then
        return
    end
    state.synced = true
    anilist(ENTRY, { id = state.media.id }, auth, function(data)
        local media = data and data.data and data.data.Media
        if not media then
            local unauthorized = data and data.errors and data.errors[1] and (data.errors[1].status == 401 or data.errors[1].status == 400)
            vega("toast", unauthorized and "AniList didn't accept the token. Sign in again in Settings › Extensions › Anime." or "Couldn't reach AniList", "5")
            return
        end
        local entry = media.mediaListEntry or {}
        if (entry.progress or 0) >= state.episode then
            return
        end
        local status = "CURRENT"
        if media.episodes and state.episode >= media.episodes then
            status = "COMPLETED"
        elseif entry.status == "REPEATING" then
            status = "REPEATING"
        end
        anilist(SAVE, { id = state.media.id, progress = state.episode, status = status }, auth, function(result)
            if result and result.data and result.data.SaveMediaListEntry then
                vega("toast", string.format("AniList: episode %d marked watched", state.episode), "3")
            else
                state.synced = false
                vega("toast", "AniList didn't save the episode", "4")
            end
        end)
    end)
end

local function check_progress()
    local state = current
    if not state or state.synced or not opts.anilist_sync then
        return
    end
    local pos = mp.get_property_number("time-pos", 0)
    local duration = mp.get_property_number("duration", 0)
    if duration > 300 and pos / duration >= 0.85 then
        sync(state)
    end
end

------------------------------------------------------------------------------
-- Flow
------------------------------------------------------------------------------

local function identify()
    local show, episode = parse_title(mp.get_property("media-title", ""))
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
    anilist(SEARCH, { search = show }, nil, function(data)
        local media = data and data.data and data.data.Page and data.data.Page.media
        media = best_match(media, show)
        if current ~= state then
            return
        end
        if not media then
            log("not found on AniList: " .. show)
            return
        end
        state.media = media
        publish(state)
        fetch_chapters(state)
        fetch_episode_title(state)
    end)
end

options.read_options(opts, "anime", function() end)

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

mp.observe_property("chapter", "number", on_chapter)
mp.add_periodic_timer(15, check_progress)
mp.register_event("end-file", check_progress)

mp.register_script_message("skip", skip)

mp.register_script_message("toggle-auto-skip", function()
    opts.skip_auto = not opts.skip_auto
    vega("toast", opts.skip_auto and "Auto-skip on" or "Auto-skip off", "2")
end)

mp.register_script_message("open-anilist", function()
    if current and current.media and current.media.siteUrl then
        local url = current.media.siteUrl
        local opener = ({ windows = { "cmd", "/c", "start", "", url }, linux = { "xdg-open", url } })[mp.get_property("platform")]
        mp.command_native({ name = "subprocess", args = opener or { "open", url }, playback_only = false })
    end
end)

mp.register_script_message("show-info", function()
    if current and current.media then
        vega("toast", describe(current), "4")
    else
        vega("toast", "Not recognized as anime", "2")
    end
end)

vega("menu-add", "anime-info", "Anime Info", "script-message-to " .. name .. " show-info")
vega("menu-add", "anime-open", "Open on AniList", "script-message-to " .. name .. " open-anilist")
vega("menu-add", "anime-auto-skip", "Toggle Auto-Skip", "script-message-to " .. name .. " toggle-auto-skip")
