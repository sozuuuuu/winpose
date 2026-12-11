# WinPose

**Ultra-fast, native Windows Alt+Tab switcher with Mission Control-style Exposé, Grid layout, and a dedicated minimized row.**

[日本語版 README](README.ja.md)

Built in pure Rust with Win32, Direct2D, DirectWrite, WIC, and DWM — shipping as a single ~360 KB portable executable with zero runtime dependencies.

## Features

- **Blazing Fast (~1.6 ms open latency)**: Single-window Direct2D GPU renderer with zero child controls, pre-warmed icon cache, and cached DWM live thumbnails.
- **Sticky Alt+Tab**: Press `Alt+Tab` once to open and release `Alt` — the switcher stays open until you pick a window, press `Esc` / `Alt+Tab`, or click the backdrop.
- **Separate Minimized Row**: Minimized windows stay cleanly separated at the bottom strip instead of mixing with active windows. Selecting one restores and focuses it.
- **Exposé & Grid Layouts (`G`)**:
  - **Exposé**: Places live DWM thumbnails proportionally to their real multi-monitor positions with automatic overlap separation.
  - **Grid**: Clean, uniform grid centered on the primary monitor's work area.
- **Smooth VSync Morph Animations**: Active windows smoothly glide from their actual desktop positions into Exposé tiles via `DwmFlush` (60/120/144/240Hz ready), while staying 0% CPU when idle and never blocking input.
- **Custom Backdrop Image & Opacity**: Defaults to a clean translucent dark backdrop; pick any wallpaper (`JPG`, `PNG`, `BMP`, `GIF`, `WebP`) and opacity directly from the system tray menu.
- **Easy App Exclusions**: Right-click any tile to exclude that app (`WinPose.ini` is updated automatically), manage exclusions from the tray menu, or filter by process / title / class in `WinPose.ini`.
- **Window Management Built In**: Minimize (`M` or tile button) or close (`×` button, with save-confirmation dialog awareness) directly inside the switcher.
- **Auto Locale UI**: Automatically switches tray/context menus between English and Japanese based on your Windows UI language.

## Controls

| Input | Action |
|---|---|
| `Alt+Tab` / `Alt+Shift+Tab` | Open or cancel switcher |
| Mouse Back Button (`XButton1`) | Open or cancel switcher (configurable / excludable per app) |
| `Tab` / `Shift+Tab` | Cycle selection in MRU order |
| `←` `→` `↑` `↓` | Move selection spatially |
| `Enter` / Left-click tile | Switch to window (restores if minimized) |
| `Esc` / Click backdrop | Cancel and return to previous window |
| `G` | Toggle Exposé ⇔ Grid layout |
| `M` / Tile `─` button | Minimize window into the bottom strip |
| Tile `×` button | Close window (yields cleanly if a save dialog appears) |
| Right-click tile | Exclude app from switcher |

### Command-Line Arguments

- `WinPose.exe show` — Toggles the running instance (useful for launchers or custom shortcuts).
- `WinPose.exe --bench` — Prints open latency breakdown (`enum`, `layout`, `d2d_render`, `dwm_thumbs`).

## Installation

1. Download `WinPose.exe` from [Releases](https://github.com/sozuuuuu/winpose/releases) (or build from source below).
2. Place `WinPose.exe` in any folder and run it. A default `WinPose.ini` is created alongside the executable on first launch.
3. *(Optional)* Create a shortcut to `WinPose.exe` in `shell:startup` to launch automatically at Windows sign-in.

## Configuration (`WinPose.ini`)

`WinPose.ini` lives next to `WinPose.exe` and reloads automatically whenever saved. You can also open it from the system tray menu (**Open Config (WinPose.ini)...**).

```ini
[General]
ShowTaskbarButton=true

[Backdrop]
; Path to your own wallpaper image (leave empty for translucent dark backdrop)
Image=
; 0-255 (default: 170)
Alpha=170

[Layout]
; expose or grid
Default=expose
; Grid tile width at 100% DPI
TileWidth=360

[Hotkeys]
MouseBackButton=true
; Comma-separated exe names where XButton1 is passed through (e.g. games)
MouseBackExclude=

[Animation]
Enabled=true
OpenMs=165
MorphMs=140

[Exclude]
; Comma-separated process names, title substrings, or exact class names
Processes=
Titles=
Classes=
```

## Building from Source

Requires Rust (MSVC toolchain) and the Windows SDK on Windows 10/11:

```powershell
cargo test
cargo build --release
```

The single-file executable is generated at `target/release/WinPose.exe`.

## License

[MIT](LICENSE)
