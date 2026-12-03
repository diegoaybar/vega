# Writing Vega plugins

A plugin is a folder in `~/.config/vega/plugins/` containing:

```
my-plugin/
├── plugin.toml   # metadata
└── main.lua      # or main.js — a normal mpv script
```

Vega loads the folder as an mpv *script directory*, so everything in the
[mpv Lua](https://mpv.io/manual/master/#lua-scripting) and
[JavaScript](https://mpv.io/manual/master/#javascript) APIs works: observing
properties, key bindings, `mp.options`, hooks, subprocesses, and so on.
Existing mpv scripts can be dropped in with a three-line manifest.

Plain mpv scripts also work without a manifest if you put them in
`~/.config/vega/scripts/`.

## plugin.toml

```toml
id = "chapter-skip"
name = "Chapter Skip"
version = "1.0"
author = "you"
description = "Shows a Skip Intro button on opening chapters"
```

Top-level `key = "value"` lines are read; other tables are ignored.

### Settings

Each `[options.<key>]` table adds a field for the plugin on the
**Settings › Extensions** tab, in the order they appear:

```toml
[options.auto]
type = "bool"            # text (default), secret, bool or choice
label = "Skip automatically"
help = "Skips openings, endings and recaps without asking."
default = false

[options.seconds]
type = "choice"
label = "Show the Skip button for"
choices = ["5", "10", "15", "30"]
default = "10"

[options.api_key]
type = "secret"          # a password field
label = "API key"
link = "https://example.com/account"   # adds a button that opens this page
link_label = "Get a Key…"
```

Values are saved in mpv's own `~/.config/vega/script-opts/<folder>.conf`
(only the ones the user changed), so read them the usual way and pass a
callback to apply changes made while a video is playing:

```lua
local opts = { auto = false, seconds = 10, api_key = "" }
require("mp.options").read_options(opts, "chapter-skip", function() end)
```

The Extensions tab also has the **Enabled** checkbox, which takes effect on
the next launch.

## Talking to the UI

Plugins drive the native UI with `script-message` commands addressed to
`vega`. Nothing has to be registered, and the messages cost nothing when
unused.

| Message | Effect |
| --- | --- |
| `vega toast <text> [seconds]` | glass notification at the top of the window |
| `vega action-show <label> <command> [seconds]` | large glass button at the bottom right (Skip Intro style), shown together with the player controls; `0` seconds = until hidden |
| `vega action-hide` | hide that button |
| `vega button-add <id> <sf-symbol> <tooltip> <command>` | add an icon button to the bottom-right control pill |
| `vega button-remove <id>` | remove it |
| `vega menu-add <id> <title> <command>` | add an item to the **Plugins** menu |
| `vega menu-remove <id>` | remove it |
| `vega controls show\|hide` | show or hide the player controls |
| `vega settings general\|subtitles\|learning` | open Settings at that tab |
| `vega settings extensions <id>` | open Settings › Extensions at a plugin's settings |

`<command>` is any mpv input command, run with `mpv_command_string`. To call
back into your own script, use `script-message-to <your-script-name> <msg>`.

```lua
local name = mp.get_script_name()
mp.register_script_message("hello", function()
    mp.commandv("script-message", "vega", "toast", "Hello from " .. name)
end)
mp.commandv("script-message", "vega", "button-add", "hello", "hand.wave",
    "Say hello", "script-message-to " .. name .. " hello")
```

## State exposed to plugins

| Property | Meaning |
| --- | --- |
| `user-data/vega/version` | Vega version |
| `user-data/vega/controls-visible` | `yes` / `no`, observable |
| `user-data/vega/study` | `yes` while the Japanese study line is on |
| `user-data/vega/cache-dir` | a folder plugins may write downloads to |
| `user-data/vega/exe` | path of the Vega binary (for helpers such as `vega discord-ipc`) |
| `user-data/vega/anime` | set by the anime plugin: JSON with `title`, `anilist_id`, `mal_id`, `episode`, `episodes`, `url`, `cover` (AniList cover image URL); empty while unknown, observable |

Read these with `mp.get_property_native()` (or observe them as `"native"`).
`mp.get_property()` returns `user-data` strings JSON-quoted, so it gives
`"yes"` with the quotes instead of `yes`.

## Managing plugins

```sh
vega plugins             # list
vega plugins disable id  # creates a .disabled marker
vega plugins enable id
vega plugins path        # print the plugins folder
vega --vega-plugins=no file.mkv   # run once without plugins
```

### Bundled plugins

* `chapter-skip`: Skip Intro / Skip Credits buttons for named chapters.
* `anime`: matches the file name against AniList, shows a toast with the
  series and episode, adds Opening/Ending/Recap chapters from AniSkip when the
  file has none, and, when the study line is on and the file has no Japanese
  track, downloads one from Jimaku (needs a free API key in
  Settings → Learning). Script messages: `open-anilist`, `show-info`.
* `discord`: Discord Rich Presence. Off by default; see below.

Bundled plugins are installed once; deleting one keeps it deleted.

### Discord Rich Presence

The `discord` plugin shows what you watch on your Discord profile:
"Watching <application name>", then the title (the AniList title when the
anime plugin recognized the show), "Episode 3 of 28", the time left, and the
AniList cover with a **View on AniList** button. When paused the time is
replaced by "Paused". The presence is cleared when Vega quits.

It is **off by default**, because your friends see the titles. To turn it on:

1. Open the [Discord Developer Portal](https://discord.com/developers/applications),
   click **New Application** and name it `Vega` (Discord shows this name after
   "Watching").
2. Copy the **Application ID** from the General Information page.
3. In **Settings › Extensions › Discord**, paste it in **Discord application
   ID** and tick **Show what I'm watching on Discord**.
4. Optional: under **Rich Presence › Art Assets**, upload an image named
   `vega`; it is shown when there is no cover.

Vega does not ship an application ID of its own yet: `DEFAULT_APP_ID` at the
top of `plugins/discord/main.lua` is an empty placeholder to fill in once one
is registered. If Discord rejects the ID, a toast says so and the plugin stops
until the ID is changed.

Options: **Show the title** (off: "Watching a video", with no title, episode,
cover or button) and **Show the cover art for anime**.

How it works: mpv's Lua cannot open Unix sockets, and Discord drops a presence
when the connection that set it closes, so the connection must stay open for
the whole session. The plugin starts `vega discord-ipc <app-id> <state-file>`
(built into the Vega binary, no extra dependencies), writes the activity JSON
to the state file whenever playback changes (file, play/pause, seek, speed),
and the helper talks to `$TMPDIR/discord-ipc-0` (through `-9`), sending at
most one update every 2 s and exiting, which clears the presence, when Vega
does. If Discord isn't running it retries every 15 s. Plain mpv has no
`user-data/vega/exe`, so there the plugin does nothing.

The bundled example is `plugins/chapter-skip`. Install it with:

```sh
cp -R plugins/chapter-skip ~/.config/vega/plugins/
```

## Bundled plugins and updates

Vega copies its bundled plugins into `~/.config/vega/plugins/` and records a
fingerprint of each copy. When an update ships a newer version, untouched
copies are replaced; a copy you edited is left alone. Deleting a bundled
plugin keeps it deleted. Copies installed by Vega 0.1 are refreshed once, with
the old copy saved in `~/.config/vega/plugin-backups/`.
