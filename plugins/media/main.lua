-- Movies & TV: recognizes movies (Cinemeta) and series (TVmaze) that the
-- Anime plugin doesn't, and publishes them in user-data/vega/media in the
-- same shape: title, season, episode, episode_title, year, cover, url.
-- Vega's title, its controls and Discord read it when there's no anime.
--
-- Options: Settings › Extensions › Movies & TV, saved in ~/.config/vega/script-opts/media.conf.

local mp = require "mp"
local utils = require "mp.utils"
local options = require "mp.options"

local opts = { lookup_streams = false }
local current = nil -- the lookup in flight; a newer file replaces it

local function get_json(url, callback)
    mp.command_native_async({
        name = "subprocess",
        args = { "curl", "-sfL", "--max-time", "15", "-H", "Accept: application/json", url },
        capture_stdout = true,
        playback_only = false,
    }, function(success, result)
        local ok = success and result and result.status == 0
        callback(ok and utils.parse_json(result.stdout) or nil)
    end)
end

local function encode(s)
    return (s:gsub("[^%w%-%._~]", function(c) return string.format("%%%02X", c:byte()) end))
end

-- Lowercase words without punctuation, for comparing titles.
local function words(s)
    s = s:lower():gsub("&", " and "):gsub("[^%w%s]", " ")
    local out = {}
    for w in s:gmatch("%w+") do
        if w ~= "the" and w ~= "a" and w ~= "and" then out[#out + 1] = w end
    end
    return table.concat(out, " ")
end

local function same_title(a, b)
    return a ~= nil and b ~= nil and words(a) == words(b)
end

-- Release tags that end the title in file names.
local TAGS = { "2160p", "1080p", "720p", "480p", "4k", "uhd", "hdr", "bluray", "blu ray", "bdrip", "brrip",
    "web dl", "webdl", "webrip", "web", "hdtv", "dvdrip", "remux", "x264", "x265", "h264", "h265", "hevc",
    "proper", "repack", "extended", "remastered", "unrated", "imax", "multi", "dual audio" }

-- Show or movie name, season, episode and year from a title or file name.
local function parse(raw)
    local s = raw:gsub("^.*/", ""):gsub("%.%w%w%w?%w?$", "")
    if not s:find(" ") then s = s:gsub("[%._]", " ") end
    s = s:gsub("%b[]", " "):gsub("%s+", " ")
    local name, season, episode = s:match("^(.-)%s*[Ss](%d+)%s*[Ee](%d+)")
    if not name then name, season, episode = s:match("^(.-)%s+(%d+)x(%d+)") end
    local year
    if not name then
        -- The last year after the start: "2001 A Space Odyssey (1968)".
        for at, y in s:gmatch("()%f[%d](%d%d%d%d)%f[%D]") do
            local n = tonumber(y)
            if at > 1 and n >= 1900 and n <= 2099 then name, year = s:sub(1, at - 1), n end
        end
    end
    name = name or s
    local lower = " " .. name:lower() .. " "
    for _, tag in ipairs(TAGS) do
        local at = lower:find(" " .. tag .. " ", 1, true)
        if at then lower = lower:sub(1, at) end
    end
    name = name:sub(1, #lower - 1):gsub("[%s%-%(]+$", ""):gsub("^%s+", "")
    if name == "" then return nil end
    return { name = name, season = tonumber(season), episode = tonumber(episode), year = year }
end

local function publish(info)
    mp.set_property("user-data/vega/media", utils.format_json(info))
end

local function find_series(q, done)
    get_json("https://api.tvmaze.com/singlesearch/shows?q=" .. encode(q.name), function(show)
        if not show or not same_title(show.name, q.name) then return done(nil) end
        local info = {
            kind = "series",
            title = show.name,
            season = q.season,
            episode = q.episode,
            cover = show.image and (show.image.medium or show.image.original) or nil,
            url = show.externals and show.externals.imdb and ("https://www.imdb.com/title/" .. show.externals.imdb .. "/") or show.url,
        }
        local path = string.format("https://api.tvmaze.com/shows/%d/episodebynumber?season=%d&number=%d", show.id, q.season, q.episode)
        get_json(path, function(ep)
            info.episode_title = ep and ep.name or nil
            done(info)
        end)
    end)
end

local function find_movie(q, done)
    local url = "https://v3-cinemeta.strem.io/catalog/movie/top/search=" .. encode(q.name) .. ".json"
    get_json(url, function(data)
        for _, m in ipairs(data and data.metas or {}) do
            local year = tonumber(tostring(m.releaseInfo or ""):match("%d%d%d%d"))
            local year_ok = not q.year or (year and math.abs(year - q.year) <= 1)
            if same_title(m.name, q.name) and year_ok then
                return done({
                    kind = "movie",
                    title = m.name,
                    year = year,
                    cover = m.imdb_id and ("https://images.metahub.space/poster/medium/" .. m.imdb_id .. "/img") or m.poster,
                    url = m.imdb_id and ("https://www.imdb.com/title/" .. m.imdb_id .. "/") or nil,
                })
            end
        end
        done(nil)
    end)
end

local function identify()
    local title = mp.get_property("media-title", "")
    local path = mp.get_property("path", "")
    local q = parse(title) or parse(mp.get_property("filename", ""))
    if not q then return end
    local stream = path:find("^%a[%w+.-]*://") ~= nil
    if stream and not opts.lookup_streams and not q.year and not q.episode then return end
    local key = {}
    current = key
    local find = q.episode and find_series or find_movie
    find(q, function(info)
        if current ~= key or not info then return end
        mp.msg.info(string.format("recognized %s: %s", info.kind, info.title))
        publish(info)
    end)
end

options.read_options(opts, "media", function() end)

mp.register_event("file-loaded", function()
    current = nil
    mp.set_property("user-data/vega/media", "")
    identify() -- what the Anime plugin recognizes takes precedence
end)
