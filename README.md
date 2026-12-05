<p align="center">
  <img src="site/icon-512.png" width="160" alt="Vega app icon: a glowing star over a cosmic horizon">
</p>

<h1 align="center">Vega</h1>

<p align="center">
  <b>A free video player for the Mac, built on mpv. Now in beta on Windows and Linux.</b><br>
  Apple TV-style controls, hardware decoding, and one-command setup for ani-cli.
</p>

<p align="center">
  <a href="https://github.com/diegoaybar/vega/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/diegoaybar/vega?label=release&color=5b7cff"></a>
  <a href="https://github.com/diegoaybar/vega/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/diegoaybar/vega/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="macOS 14+ on Apple silicon" src="https://img.shields.io/badge/macOS-14%2B%20·%20Apple%20silicon-111?logo=apple">
  <img alt="Windows and Linux in beta" src="https://img.shields.io/badge/Windows%20·%20Linux-beta-111">
  <a href="LICENSE"><img alt="License: GPL-3.0" src="https://img.shields.io/badge/license-GPL--3.0-blue"></a>
  <a href="https://github.com/diegoaybar/vega/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/diegoaybar/vega/total?color=8a6bff"></a>
</p>

<p align="center">
  <a href="https://github.com/diegoaybar/vega/releases/latest"><b>Download</b></a> ·
  <a href="https://diegoaybar.github.io/vega/">Website</a> ·
  <a href="https://diegoaybar.github.io/vega/ani-cli/">For ani-cli users</a> ·
  <a href="docs/PLUGINS.md">Plugins</a> ·
  <a href="docs/ARCHITECTURE.md">Architecture</a>
</p>

<p align="center">
  <img src="site/screens/skip-intro.webp" width="820" alt="Vega playing Serial Experiments Lain episode 10 from ani-cli, with glass controls and a Skip Intro button">
</p>

> **Public beta.** Vega 0.2 is the first public test build. Please
> [open an issue](https://github.com/diegoaybar/vega/issues/new) for anything
> that breaks or feels wrong.

## Features

* **Feels like the TV app.** Liquid Glass controls (frosted blur before macOS
  26) that show when the pointer is over the window and disappear the moment it
  leaves.
* **Light on energy.** VideoToolbox hardware decoding, zero-copy IOSurface
  presentation, no display link, no work while paused, no drawing while the
  window is covered, and source-resolution rendering in the Efficient preset.
  See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
* **Subtitles and audio by language.** Tracks are listed by language
  ("English", "Japanese") rather than file names or "Track 1"; Vega reads
  subtitle files that don't say their language and works it out. External
  subtitle and audio URLs load automatically, with a menu for size and delay
  and a full style editor in Settings.
* **Translated subtitles.** Replace the subtitle or show the translation
  under the original. Apple translates on the Mac, offline (macOS 26+); or
  paste a free DeepL API key for more natural translations that read the
  surrounding lines for context. Subtitle files are translated ahead of
  playback and kept on disk, so watching again is instant.
* **Anime plugin.** Recognises the series on AniList and shows it as the
  title with the episode and its name underneath ("Episode 3 · Psyche"). Adds
  Opening/Ending chapters from AniSkip with Skip Intro and Skip Credits
  buttons (or skips them for you), and can mark episodes watched on your
  AniList.
* **Movies & TV plugin.** Recognises movies on Cinemeta and series on TVmaze
  when they aren't anime: "Breaking Bad" with "Season 1 · Episode 2 · Cat's
  in the Bag...", or "Godzilla vs. Biollante" with its year and poster.
* **Discord plugin** (off by default). Shows "Watching <show>", the episode
  and its title, time left and the poster on your Discord profile.
  Turn it on in Settings › Extensions › Discord.

  <img src="site/screens/discord.webp" width="407" alt="Discord profile showing Watching Vega: Serial Experiments Lain, Episode 3, with the cover and time left">
* **HDR.** PQ and HLG video is shown in EDR on displays that support it, and
  tone-mapped everywhere else.
* **Settings window** (⌘,): language, quality preset, HDR, subtitle style,
  preferred audio, translator and DeepL key, extensions, updates.
* **7 languages:** English, Español, Português, Français, Deutsch, 日本語, 简体中文.
* **Updates itself** from GitHub Releases, and tells you which version you're
  on and whether it's the newest.
* **mpv inside:** every mpv option, `mpv.conf`, `input.conf`, Lua/JS scripts and
  the JSON IPC socket.
* **Plugins:** mpv script folders plus a small message protocol for native UI.
  See [docs/PLUGINS.md](docs/PLUGINS.md).

<p align="center">
  <img src="site/screens/evangelion-controls.webp" width="820" alt="Vega playing Neon Genesis Evangelion episode 11, with glass playback controls and the show and episode title">
</p>
<p align="center">
  <img src="site/screens/evangelion-subtitles.webp" width="405" alt="Vega playing Neon Genesis Evangelion with English subtitles over Unit-01 running">
  <img src="site/screens/evangelion-credits.webp" width="405" alt="Vega showing the Japanese ending credits of Neon Genesis Evangelion">
</p>

## How it's built

Vega is a native Mac app written in Rust (about 11,000 lines) around
**libmpv**, the library form of mpv. IINA is built the same way, in Swift.
mpv decodes and draws the video; everything around it is Vega's own:

* the window, the glass controls, menus and the Settings window, talking to
  AppKit directly from Rust (`objc2`);
* zero-copy presentation: mpv renders into IOSurfaces that Core Animation
  shows as they are, with no display link and no drawing while paused or
  covered;
* subtitle translation with Apple Translation or DeepL, read ahead of
  playback with a per-episode cache;
* thumbnails on the seek bar, chapters, Now Playing and media keys, AirPlay,
  the self-updater, the plugin system and the mpv/IINA-compatible command
  line that lets ani-cli and kari use Vega in their place.

The only other code is a ~150-line Swift bridge to Apple's Translation
framework (it has no C API) and the Lua plugins. The release download is
65 MB, against 193 MB for IINA 1.5.2.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the details.

## Install

1. Download `Vega-x.y.z.dmg` from
   [Releases](https://github.com/diegoaybar/vega/releases/latest) and drag
   Vega to Applications.
2. Builds aren't notarized yet. Open Vega once, then go to **System Settings ›
   Privacy & Security** and click **Open Anyway**. Or, in Terminal:

   ```sh
   xattr -dr com.apple.quarantine /Applications/Vega.app
   ```

Requires macOS 14 or later on Apple silicon.

### Windows and Linux (beta)

Releases from 0.3.1 on also carry `Vega-x.y.z-windows-x86_64.zip` (64-bit
Windows 10 or later) and `vega-x.y.z-linux-x86_64.tar.gz`. Unzip and run
`vega.exe`, or extract and run `./vega`. Linux needs the system libmpv
(`libmpv2` on Debian and Ubuntu, `mpv-libs` on Fedora). Every CI run also
builds both and plays a test video on them; the archives and a screenshot are
attached to the run as `vega-windows` and `vega-linux`.

There, mpv draws the window and Vega's controls come from a Lua script
(`assets/vega.lua`) with the same layout. Plugins, AniList sync, Skip Intro and
settings work the same; Discord presence works on Linux. Translated subtitles,
frame previews on the scrub bar and the Settings window are macOS-only for now.

## Use with ani-cli and kari

<p align="center">
  <img src="site/screens/show-info.webp" width="720" alt="Vega playing Serial Experiments Lain episode 10, with the show and episode under the controls and English subtitles">
</p>

On macOS, ani-cli opens IINA by default, and ani-cli's `--skip` only works with
mpv. Point it at Vega's mpv shim and `--skip`, the episode title and subtitles
all come through. [Why ani-cli users pick Vega →](https://diegoaybar.github.io/vega/ani-cli/)

```sh
/Applications/Vega.app/Contents/MacOS/vega install-shims
```

Then add to `~/.zshrc`:

```sh
export ANI_CLI_PLAYER="$HOME/.local/share/vega/shims/mpv"
alias kari='KARI_PLAYER=mpv PATH="$HOME/.local/share/vega/shims:$PATH" kari'
```

### Troubleshooting

**`Connection error: could not fetch … (curl exit 6)` from ani-cli.** curl
couldn't resolve the stream host, so no player was ever started. This is
almost always the network's DNS blocking the host (school and office Wi-Fi do
this). Compare `dig +short <host>` with `dig +short <host> @1.1.1.1`. If only
the second returns addresses, set your Mac's DNS to 1.1.1.1 or 8.8.8.8, or use
another network. **`No sources found`** right after that is the same problem.

## Build from source

```sh
brew install mpv
cargo build --release          # target/release/vega
sh scripts/package.sh          # target/Vega.app (links Homebrew's libmpv)
sh scripts/package.sh --dist   # self-contained app + dmg + zip in dist/ (needs dylibbundler)
```

On Linux, install `libmpv-dev` (or your distribution's equivalent) and run
`cargo build --release`. On Windows, in a Visual Studio developer prompt with
Git Bash, `sh scripts/libmpv-windows.sh` fetches libmpv and prints the folder
to set as `MPV_LIB_DIR`; `scripts/package-portable.sh` packages either build.

Set `MPV_LIB_DIR` if libmpv is somewhere unusual. Building for macOS needs the Xcode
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

## Updates

Vega checks GitHub Releases once a day (or right away from **Vega › Check for
Updates…**). It downloads the new build, checks its SHA-256, version and code
signature, and swaps it in when you quit, keeping the old copy if anything
fails. **Settings › General** shows the installed version, the newest
published one and when that was last confirmed. After an update, the next
launch confirms which version is running.

## Releasing

See [docs/RELEASING.md](docs/RELEASING.md). In short: bump `version` in
`Cargo.toml`, commit, `git tag vX.Y.Z && git push --tags`. GitHub Actions builds,
bundles libmpv, signs (ad-hoc, or Developer ID if configured), creates the DMG,
zip and update manifest, verifies them, and publishes the release.

## License

GPL-3.0-or-later. Vega links libmpv and takes ideas from IINA. Anime data
comes from [AniList](https://anilist.co), [AniSkip](https://aniskip.com) and
[Jikan](https://jikan.moe); movies and series from
[Cinemeta](https://v3-cinemeta.strem.io) and [TVmaze](https://www.tvmaze.com).
