# Vega architecture

Vega is a single-process, single-window macOS player. Playback is libmpv,
the UI is native AppKit driven from Rust through `objc2`. Every design choice
below aims to let the machine do **nothing** whenever nothing has to change on
screen.

```
            ┌──────────────── main thread (AppKit run loop) ────────────────┐
 argv ─► cli::parse ─► ui::run ─► Controller ◄── events ◄── dispatch_async ◄─┐ │
                                    │  ▲                                      │ │
                         commands   │  │ property changes                     │ │
                                    ▼  │                                      │ │
                               ┌─── libmpv core (own threads) ──── wakeup cb ─┘ │
                               │   demux · VideoToolbox decode · audio · Lua    │
                               │                │ update cb                      │
                               │                ▼                                │
                               │     vega-render thread                        │
                               │   CGL ctx ─► FBO on IOSurface ─► CALayer.contents
                               └─────────────────────────────────────────────────┘
```

## Modules

| Module | Responsibility |
| --- | --- |
| `cli` | mpv **and** iina-cli compatible argument parsing (ani-cli, kari, Finder) |
| `config` | paths, first-run `mpv.conf`/`input.conf`, quality presets, plugin discovery and manifest parsing |
| `mpv` | hand-written libmpv FFI and a small safe wrapper (`Mpv`, `Event`, `Value`) |
| `render` | the render thread: CGL context, IOSurface pool, mpv render API |
| `sys` | tiny C bindings: GCD main-queue dispatch, IOKit sleep assertions, CoreGraphics colors |
| `ui::controller` | the only stateful object; turns mpv events into UI and UI into mpv commands |
| `ui::bridge` | Objective-C classes: app/window delegate + action target, root view |
| `ui::widgets` | glass pills, SF Symbol buttons, layer-based slider |
| `ui::nowplaying` | Control Center / media keys / AirPods via MediaPlayer.framework |
| `ui::plugins` | the plugin → UI message protocol |
| `ui::learning` | translation and Japanese study state: picks the Japanese track, draws translations, opens word cards |
| `ui::study` | the clickable furigana line (`StudyView`) and the word card popover |
| `translate` | Rust side of the Translation bridge; results hop back to the main thread |
| `translation` | read-ahead: translates a whole subtitle file from the playhead on, in a worker thread, with a per-track cache in `~/.local/share/vega/translations/` |
| `deepl` | DeepL API client (curl, key passed on stdin), key check via `/v2/usage` |
| `japanese` | `tokenize` (CFStringTokenizer + readings), `romaji`, `deinflect` (conjugation rules), `dict` (JMdict download, TSV index, lookup) |

## Translation and Japanese study

* **The one non-Rust piece.** `swift/Translate.swift` wraps
  `TranslationSession` behind three `@_cdecl` functions. `build.rs` compiles
  it with `xcrun swiftc -emit-library -static` and links the Swift runtime
  from `/usr/lib/swift`. It needs the macOS 26 SDK to build; on older macOS
  `vega_translation_available()` returns false and the menu item explains why.
* **Translations** are drawn with an mpv `osd-overlay` (ASS), not by changing
  the subtitle track, so the original timing and styling stay intact. mpv's
  own subtitle is hidden with `sub-visibility` while Vega draws; `sub-text`
  keeps updating. Results are cached per line.
* **Read-ahead.** When the track is a file or URL, `translation` parses all
  of it, works out its language once from many lines (a single short line is
  too little to tell), and translates from the playhead onwards: DeepL in
  batches of 25 with nearby lines as `context`, Apple line by line. Embedded
  tracks are translated line by line as they appear; until the track's
  language is known, a failed guess only affects that line. If DeepL refuses
  (key, quota, offline), Apple takes over for the session.
* **Study line.** The Japanese track is loaded as `secondary-sid` and hidden;
  `secondary-sub-text` is tokenised with CoreFoundation's Japanese tokenizer
  (no dictionary to ship), and drawn by `StudyView`, an AppKit view above the
  video that only accepts clicks on words.
* **Dictionary.** JMdict_e (~10 MB gz) is downloaded once to
  `~/.local/share/vega/jmdict/` and converted to a TSV that loads in under
  100 ms and is binary-searched. Lookups try the longest prefix first and undo
  conjugations Yomitan-style.

## Rendering path

* `vo=libmpv` with the OpenGL render API on a **private CGL context** owned by
  the `vega-render` thread.
* mpv renders into an FBO whose colour attachment is a texture backed by an
  **IOSurface** (`CGLTexImageIOSurface2D`). The surface is handed to Core
  Animation by setting it as `CALayer.contents` inside an explicit
  `CATransaction` with actions disabled. The window server composites the
  surface directly: no `CAOpenGLLayer`, no `drawRect`, no copies.
* A pool of at most three surfaces is used; a surface still held by the
  window server (`IOSurfaceIsInUse`) is never overwritten, so there is no
  tearing and no CPU-side synchronisation.
* Surfaces are tagged sRGB so colours are managed correctly on P3 displays.
* There is **no CVDisplayLink**. The render thread sleeps on a condition
  variable and only wakes when mpv's update callback says a frame is due, or the
  view is resized. `BLOCK_FOR_TARGET_TIME` lets mpv pace presentation. A paused
  video produces zero wakeups.
* When the window is fully occluded or minimised, frames are consumed with
  `SKIP_RENDERING`, so decoding and A/V sync continue but the GPU does no work.

## Event flow

* mpv's wakeup callback does one atomic swap and, if needed, a single
  `dispatch_async_f` to the main queue. Bursts of events coalesce into one
  drain.
* Properties are observed (`pause`, `duration`, `media-title`, `volume`, …),
  except `time-pos`, which changes every frame. It is **polled at 4 Hz only
  while the controls are visible and playing**. With controls hidden the UI
  thread is fully idle during playback.
* Timers are created with tolerance so macOS can coalesce wakeups.
* Mouse movement only stores an `Instant`; the single hide timer re-arms
  itself, so moving the mouse never allocates timers.

## Energy defaults

| Setting | Why |
| --- | --- |
| `hwdec=auto-safe` | VideoToolbox decode (H.264, HEVC, VP9, AV1 on M3+) |
| Efficient preset (default): `profile=fast` **and source-resolution surfaces** | mpv renders at the video's own resolution (a 1080p video on a 2560-px screen renders 1920 px wide) and the window server scales it, which cuts GPU fill and IOSurface memory by roughly 40-75% |
| Balanced: `profile=fast`, `scale=spline36`, `dscale=mitchell`, full resolution | sharper upscaling for a little more GPU |
| High: `profile=high-quality` | mpv's best scalers |
| Low Power Mode | forces Efficient |
| `demuxer-max-bytes=48MiB`, `demuxer-max-back-bytes=16MiB` | bounded RAM for long HLS streams |
| `osc=no`, `load-console/select/commands/…=no` | no unused Lua VMs |
| display-sleep assertion only while video plays | the Mac can sleep when paused |

Quality presets: `--vega-quality=efficient|balanced|high`. Anything can be
overridden in `~/.config/vega/mpv.conf` or on the command line.

## HDR

When `video-params/gamma` is `pq` or `hlg`, the primaries are BT.2020 or
Display P3, the screen reports EDR headroom above 1.0, and HDR is enabled in
Settings, the renderer switches its IOSurfaces to 64-bit half-float
(`RGhA`), tags them with `ITUR_2100_PQ` (or `DisplayP3_PQ`), enables EDR on
the layer, and sets `target-trc=pq` and `target-prim` to match. Otherwise
mpv tone-maps to sRGB. The decision is re-evaluated when the video or the
screen changes.

## Quitting

Quitting hides the window and mutes audio immediately. Teardown (stopping the
render thread, then `mpv_terminate_destroy`) runs on a background thread. The
process waits at most 700 ms, because network streams can block mpv's
shutdown. If the wait times out, it removes the IPC socket itself and exits.

## Updates

`updater.rs` uses only system tools (`curl`, `shasum`, `ditto`, `codesign`),
with no new dependencies. See `docs/RELEASING.md`.

## Option precedence

mpv loads `mpv.conf` during `mpv_initialize`, which would override options set
before it. Vega therefore applies, in order:

1. built-in defaults, the quality preset and `settings.conf` (config can override),
2. `config-dir`, plugin script directories, and the few CLI options that only
   work before init (`script*`, `script-opts*`, `msg-level`, `load-*`, …),
3. `mpv_initialize` (reads `mpv.conf`, `input.conf`, auto-loads `scripts/`),
4. `vo=libmpv`, then every other CLI option, so the command line wins.

External subtitle and audio options (`sub-file(s)`, `audio-file(s)` and their `-append` forms) are not passed as options: list options split on `:`, which breaks URLs. Vega collects them (honouring IINA's `\:` escaping and rejoining `https://`) and adds each one with `sub-add … select` / `audio-add … select` when the file loads.

Options that only make sense for a standalone mpv (`vo`, `gpu-context`, `wid`,
`terminal`, `focus-on`, …) are ignored.

## Command-line compatibility

| Caller | What it sends | How Vega handles it |
| --- | --- | --- |
| ani-cli (`ANI_CLI_PLAYER` contains `mpv`) | `--force-media-title`, `--referrer`, `--sub-file`, `--audio-file` | title/referrer passed to mpv; subtitle and audio URLs added with `sub-add`/`audio-add` after load |
| ani-cli (`iina` branch) | `--no-stdin --keep-running --mpv-*` | `--mpv-` prefix stripped |
| kari (mpv) | `--term-playing-msg`, `--input-ipc-server`, `--{ … --}` | marker printed on file load, IPC socket served by libmpv, groups flattened |
| kari (IINA) | `iina-cli --no-stdin --keep-running URL -- --opts` | options after `--` are mpv options in IINA mode |

The process lives exactly as long as playback (like mpv), which is what kari
waits on. `--keep-running` / `--idle` keeps the window open at the end.

## Threading rules

* All AppKit and controller code runs on the main thread (`MainThreadMarker`).
* `Controller` state sits in `RefCell`s and borrows never span AppKit calls,
  because AppKit can re-enter (`layout`, menus, modal panels).
* The render thread never calls synchronous mpv core APIs, as required by
  `render.h`.
* Shutdown: clear wakeup callback → stop and join the render thread (frees the
  render context) → `mpv_terminate_destroy` → `exit` with the right code.
