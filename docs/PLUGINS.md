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

Only `key = "value"` lines are read; comments and sections are ignored.

## Talking to the UI

Plugins drive the native UI with `script-message` commands addressed to
`vega`. Nothing has to be registered, and the messages cost nothing when
unused.

| Message | Effect |
| --- | --- |
| `vega toast <text> [seconds]` | glass notification at the top of the window |
| `vega action-show <label> <command> [seconds]` | large glass button at the bottom right (Skip Intro style); `0` seconds = until hidden |
| `vega action-hide` | hide that button |
| `vega button-add <id> <sf-symbol> <tooltip> <command>` | add an icon button to the bottom-right control pill |
| `vega button-remove <id>` | remove it |
| `vega menu-add <id> <title> <command>` | add an item to the **Plugins** menu |
| `vega menu-remove <id>` | remove it |
| `vega controls show\|hide` | show or hide the player controls |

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

## Managing plugins

```sh
vega plugins             # list
vega plugins disable id  # creates a .disabled marker
vega plugins enable id
vega plugins path        # print the plugins folder
vega --vega-plugins=no file.mkv   # run once without plugins
```

The bundled example is `plugins/chapter-skip`. Install it with:

```sh
cp -R plugins/chapter-skip ~/.config/vega/plugins/
```
