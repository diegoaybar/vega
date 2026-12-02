<p align="center"><img src="site/icon-512.png" width="128" alt=""></p>

# Vega

A video player for macOS with an Apple TV-style interface, written in Rust on
top of libmpv. It's built for streaming from
[ani-cli](https://github.com/pystardust/ani-cli) and
[kari](https://github.com/Dhairya3391/kari) and works well as an everyday
player.

**Website:** https://diegoaybar.github.io/vega

* **Feels like the TV app.** Liquid Glass controls (frosted blur before macOS
  26) that show when the pointer is over the window and disappear the moment it
  leaves.
* **Light on energy.** VideoToolbox hardware decoding, zero-copy IOSurface
  presentation, no display link, no work while paused, no drawing while the
  window is covered, and source-resolution rendering in the Efficient preset.
  See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
* **Subtitles.** External subtitle and audio URLs load automatically, with a
  menu for size and delay, an option to add a subtitle file, and a full style
  editor in Settings.
* **Translated subtitles.** Apple's on-device Translation (macOS 26+) can
  replace the subtitle or show the translation under the original. Nothing
  leaves the Mac.
* **Learn Japanese.** With a Japanese track loaded, a clickable line with
  furigana and romaji sits above the normal subtitles. Click a word for its
  JMdict meanings, conjugation and a translation of the line; playback pauses
  while the card is open.
* **Anime plugin.** Recognises the series on AniList, adds Opening/Ending
  chapters from AniSkip (so Skip Intro works), and can fetch Japanese subtitles
  from Jimaku.
* **HDR.** PQ and HLG video is shown in EDR on displays that support it, and
  tone-mapped everywhere else.
* **Settings window** (⌘,): language, quality preset, HDR, subtitle style,
  preferred languages, translation and study options, updates.
* **7 languages:** English, Español, Português, Français, Deutsch, 日本語, 简体中文.
* **Updates itself** from GitHub Releases (checked once a day, installed on
  quit or restart).
* **mpv inside:** every mpv option, `mpv.conf`, `input.conf`, Lua/JS scripts and
  the JSON IPC socket.
* **Plugins:** mpv script folders plus a small message protocol for native UI.
  See [docs/PLUGINS.md](docs/PLUGINS.md).

## Install

Download `Vega-x.y.z.dmg` from
[Releases](https://github.com/diegoaybar/vega/releases/latest) and drag
Vega to Applications. Builds are not notarized yet, so the first time,
Control-click the app and choose **Open**.

Requires macOS 14 or later on Apple silicon.

## Use with ani-cli and kari

```sh
/Applications/Vega.app/Contents/MacOS/vega install-shims
```

Then add to `~/.zshrc`:

```sh
export ANI_CLI_PLAYER="$HOME/.local/share/vega/shims/mpv"
alias kari='PATH="$HOME/.local/share/vega/shims:$PATH" kari'
```

## Build from source

```sh
brew install mpv
cargo build --release          # target/release/vega
sh scripts/package.sh          # target/Vega.app (links Homebrew's libmpv)
sh scripts/package.sh --dist   # self-contained app + dmg + zip in dist/ (needs dylibbundler)
```

Set `MPV_LIB_DIR` if libmpv is somewhere unusual. Building needs the Xcode
Command Line Tools with the macOS 26 SDK: `swift/Translate.swift` is compiled
into a small static library, because Apple's Translation framework has no C or
Objective-C API.

## Keys

| Input | Action |
| --- | --- |
| Space / click | play / pause |
| ← → | back / forward 10 s (Shift: 3 s exact) |
| ↑ ↓ | volume |
| F, Enter, double-click | full screen |
| M | mute |
| C / A | cycle subtitles / audio |
| [ ] / Backspace | slower / faster / normal speed |
| S | screenshot to the Desktop |
| ⌘, | Settings |
| ⌘⇧T | float on top |
| ⌘⇧O | open URL |
| I | stats overlay |
| Q | quit |

Bindings live in `~/.config/vega/input.conf` (mpv syntax).

## Configuration

`~/.config/vega/` (or `$VEGA_CONFIG_DIR`):

```
settings.conf  written by the Settings window
mpv.conf       any mpv option; overrides Settings
input.conf     key bindings
scripts/       plain mpv scripts (auto-loaded)
plugins/       Vega plugins
```

Order of precedence: built-in defaults < Settings < `mpv.conf` < command line.

## Releasing

See [docs/RELEASING.md](docs/RELEASING.md). In short: bump `version` in
`Cargo.toml`, commit, `git tag v0.2.0 && git push --tags`. GitHub Actions builds,
bundles libmpv, signs (ad-hoc, or Developer ID if configured), creates the DMG,
zip and update manifest, and publishes the release. Installed copies pick it up
automatically.

## License

GPL-3.0-or-later. Vega links libmpv and takes ideas from IINA.
The Japanese dictionary is [JMdict](https://www.edrdg.org/jmdict/j_jmdict.html)
by the Electronic Dictionary Research and Development Group (CC BY-SA 4.0),
downloaded on first use. Anime data comes from [AniList](https://anilist.co),
[AniSkip](https://aniskip.com) and [Jimaku](https://jimaku.cc). The website
uses MIT-licensed assets from [taste-skill](https://github.com/Leonxlnx/taste-skill).
