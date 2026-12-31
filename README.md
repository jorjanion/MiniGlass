# MiniGlass

![Windows 11 x64](https://img.shields.io/badge/Windows-11%20x64-0078D4?style=flat-square)
![Rust 2021](https://img.shields.io/badge/Rust-2021-DEA584?style=flat-square&logo=rust&logoColor=black)
![Direct3D 11 + HLSL](https://img.shields.io/badge/Graphics-Direct3D%2011%20%7C%20DirectComposition%20%7C%20HLSL-5C2D91?style=flat-square)
![License: GPL-3.0](https://img.shields.io/github/license/jorjanion/MiniGlass?style=flat-square)
![Last Commit](https://img.shields.io/github/last-commit/jorjanion/MiniGlass?style=flat-square)

MiniGlass is a modular, GPU-accelerated **Liquid Glass** desktop environment suite for Windows 11, written in Rust with **Direct3D 11**, **DirectComposition**, **Direct2D/DirectWrite**, and custom **HLSL** shaders.

Built for multi-monitor high-refresh-rate setups (180Hz / 165Hz / 75Hz) and **OLED** displays, MiniGlass uses an event-driven zero-idle render loop (`MsgWaitForMultipleObjects`), Per-Monitor DPI V2 scaling across mixed resolutions and orientations, and full reversibility back to stock Windows at any time.

---

## Installation

### Winget
```powershell
winget install jorjanion.MiniGlass
```

### Scoop (portable)
```powershell
scoop install https://raw.githubusercontent.com/jorjanion/MiniGlass/main/packaging/scoop/miniglass.json
```

### Manual
Download the `.msi` installer or the portable `.zip` from the [latest release](https://github.com/jorjanion/MiniGlass/releases/latest) and verify it against `SHA256SUMS.txt`. The manifests used by Winget and Scoop live in [`packaging/`](packaging).

---

## Features

### Liquid Glass Engine, Themes & Context Menus (`miniglass-render`)
- Dual-Kawase GPU blur, Fresnel edge refraction, directional specular rim highlights, adaptive wallpaper accent tinting, and OLED anti-banding dithering.
- Optional **live refraction** via DXGI Desktop Duplication during window dragging, synced automatically on wallpaper and display changes, with global or per-surface opacity controls (Dock, Widgets, Launcher, Popups, Settings) down to 0%.
- Four built-in themes: **Liquid Glass**, **Frosted Matte**, **OLED Pure** (`#000000` backgrounds with low-luminance hairline borders), and **Crystal Light**.
- Built-in **Visual Theme Editor** with live preview, saving custom themes to `%APPDATA%\MiniGlass\themes`.
- Animated Liquid Glass context menu engine with submenus and keyboard navigation across the dock, widgets, launcher, tray, and optionally the Windows desktop background. Desktop right-click interception only applies to empty desktop space (right-clicking icons or holding `Shift+Right-Click` opens the classic Windows menu) and can be disabled independently.

### Floating Multi-Monitor Dock & Flyouts (`miniglass-dock`)
- Per-monitor or All Monitors configuration: screen edge (Bottom, Top, Left, Right), scale, edge margin, and visibility mode (*Reserve Work Area*, *Always On Top*, or *Auto-Hide* with optional stay-visible on empty desktop).
- Automatic first-launch import of pinned Windows taskbar apps, drag reordering, hover magnification, **DWM window thumbnails** on hover, native UWP/Store AUMID support, clean icon extraction without shortcut overlays, and smooth compacting on narrow displays.
- Modular three-zone dock widgets (Left, Center, Right) with drag reordering and animated Liquid Glass flyouts:
  - **Media & Lyrics**: SMTC playback controls, album art, interactive seekable progress bar, live lyrics, and a real-time WASAPI loopback audio spectrum visualizer.
  - **Weather**: current conditions, day/night icons, and forecast.
  - **Alarms, Stopwatch & Timers**: configurable alarms and timers flyout.
  - **System Telemetry**: native user-mode CPU, RAM, multi-disk, and network metrics via Windows `PDH`, plus optional `NVML` (`nvml.dll`) GPU stats or an external telemetry bridge URL.
  - **Peripheral Batteries**: adaptive dock pills and detailed Liquid Glass flyout with meters and charge history sparklines.
  - **Network & Bluetooth**: live Wi-Fi, Ethernet, and Bluetooth status widget and interactive flyout.
  - **Per-App Audio Mixer & Volume Control**: master volume, audio output device switching, and per-app volume and mute controls.
  - **Clock & Date**: 12h/24h format, optional seconds, and world clocks.
  - **System Tray Overflow (`^`)**: Liquid Glass flyout for background system tray icons with native right-click menu and left-click tray actions.
  - **Notifications**: in-app notifications flyout with unread bell badge.
  - **Folder Stacks**, **Virtual Desktops**, and **Focus Mode** (Pomodoro) dock widgets.
  - **Power & Session**: Lock, Switch User, Sign Out, Sleep, Restart, and Shut Down (with confirmation prompts for Sign Out, Restart, and Shut Down).
  - **Custom Shortcuts**: user-defined dock buttons with custom commands, arguments, and icons.

### Peripheral Battery Monitor (`miniglass-battery`)
- Dedicated background collector engine for wireless peripherals over HID, Bluetooth/BLE, and XInput:
  - **Logitech** (HID++ and G HUB handoff handling)
  - **Razer** (HID and wireless receivers)
  - **VXE / ATK** wireless mice
  - **SteelSeries**, **Corsair Slipstream**, and **Glorious** wireless devices
  - **HyperX** and **Astro** wireless headsets
  - **Xbox (XInput)**, **DualSense**, and **Nintendo** controllers
  - **Bluetooth / BLE** battery service devices
- Per-device custom names, ordering, visibility toggles, low/critical alert thresholds, visual and audio alerts (with fullscreen deferral), charge history sparklines, and hardware diagnostics export.

### Launchpad & Spotlight (`miniglass-launcher`)
- Safe `WH_KEYBOARD_LL` hook: pressing standalone `Win` (or `Alt+Space`, or both) opens the Launchpad on the cursor's monitor, while all native Windows shortcuts (`Win+E`, `Win+R`, `Win+Shift+S`, `Win+L`, `Win+Tab`, `Win+1..9`, etc.) pass through untouched.
- Instant *Type-to-Search* for installed apps, inline calculator, configurable web search, emoji search (`e:`), browser bookmarks (`b:`), and quick commands (`timer`, `todo`, `audio:`, `kill:`, `color`, `focus`).
- Customizable sections (*Quick Widgets* strip, *Pinned & Apps* tile grid, *Shortcuts & Actions* bar) with drag reordering and Liquid Glass context menus.

### Desktop Glass Widgets (`miniglass-widgets`)
- Draggable and resizable widgets across any monitor with toggleable grid snapping, smart alignment guides, per-widget opacity, and optional theme override:
  - **Media Player** (with live audio spectrum), **Clock & Calendar**, **To-Dos & Notes**, **Calculator**, **Alarms & Stopwatch**, **System Monitor**, and **Peripheral Batteries**.

### Window Tiling & Color Picker (`apps/miniglass`)
- **Liquid Glass Window Tiling**: interactive overlay supporting halves, thirds, quadrants, and vertical split zones via `Win+Alt+Arrows` or by holding `Shift` while dragging a window.
- **Color Picker**: screen magnifier overlay that copies `#HEX` or `rgb()` values to the clipboard.

### Live & Shader Wallpapers + OLED Screensaver (`miniglass-wallpaper`, `miniglass-screensaver`)
- `Progman`/`WorkerW` wallpaper renderer supporting bundled minimalist starter packs matched to each theme, custom folder rotation with shuffle and multi-monitor sync, looping `.mp4`/`.webm` video wallpapers, and real-time HLSL live shaders (*Liquid Caustics*, *Aurora Drift*, *Weather Sky*).
- Six HLSL shader transitions (*Crossfade*, *Liquid Ripple*, *Ink Contagion*, *Radial Wipe*, *Glass Slide*, *Iris Blur*) plus automatic accent palette extraction.
- OLED-safe animated screensaver with three styles (*Liquid Aurora*, *Cosmic Orbit*, *Breathing Halo*), clock/date, seconds arc, animated media pill with audio spectrum, brightness cap, pixel-shift anti-burn-in, and automatic suppression during fullscreen apps/games or active audio/video playback.

### Settings UI, Onboarding, Localization & Auto-Updater (`apps/miniglass`, `miniglass-updater`)
- **10 languages**: English, Spanish, French, Portuguese, German, Italian, Chinese, Japanese, Korean, and Russian, switchable at runtime.
- **First-run onboarding wizard**: three-step Liquid Glass assistant (language, theme and opacity, taskbar and `Win` key behavior) that can be relaunched from Settings.
- Built-in animated Liquid Glass Settings window with instant search across tabs (*Modules*, *Themes*, *Dock*, *Launcher*, *Widgets*, *Peripherals & Battery*, *Wallpaper & OLED*, *Updates*), plus FPS, memory, and hook diagnostics with `.zip` export (anonymizing personal notes, to-dos, and weather city).
- Optional GitHub Releases updater with SHA-256 checksum verification and fullscreen-aware silent restart deferral.

---

## Workspace Architecture

| Crate | Role |
| :--- | :--- |
| `apps/miniglass` | Main desktop host, event loop, tray icon, desktop menu, tiling overlay, color picker, onboarding, and Settings UI |
| `crates/miniglass-core` | Configuration, monitors, Windows taskbar control, SMTC, telemetry, connectivity, power, i18n, and audio |
| `crates/miniglass-render` | Direct3D 11, DirectComposition, Direct2D/DirectWrite, HLSL shaders, animations, and context menus |
| `crates/miniglass-dock` | Multi-monitor dock layout, app strip, dock widgets, and Liquid Glass flyouts |
| `crates/miniglass-launcher` | Safe `Win`-key hook, app indexing, Spotlight search, calculator, and Launchpad grid |
| `crates/miniglass-widgets` | Desktop glass widgets, grid snap, alignment guides, and widget context menus |
| `crates/miniglass-battery` | Wireless peripheral battery collectors, history store, intelligence, and alerts |
| `crates/miniglass-wallpaper` | `Progman`/`WorkerW` wallpaper host, theme starter packs, live shaders, video playback, and transitions |
| `crates/miniglass-screensaver` | OLED-safe shader screensaver with clock, media pill, and pixel-shift |
| `crates/miniglass-updater` | GitHub Releases checker, SHA-256 verifier, and fullscreen-aware update applier |

---

## Windows Safety & Reversibility

- **Modular independence**: Every module (native taskbar hiding, dock, launcher, widgets, desktop context menu, peripheral battery engine, wallpaper, screensaver, auto-updater) can be toggled or restored independently, alongside a global **Restore All to Windows Defaults** action.
- **Taskbar restoration guarantee**: `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, and work areas are automatically restored on normal exit, panic hook, module disable, uninstall, and startup recovery if a previous crash left the taskbar hidden.
- **Fullscreen & media awareness**: Uses `SHQueryUserNotificationState` and system audio playback detection to pause background wallpaper/animation work, prevent screensaver activation during games or media playback, and defer updater restarts.
- **Zero kernel drivers**: Hardware telemetry and peripheral battery polling rely exclusively on native Windows `PDH`, optional user-mode `NVML`, HID, Bluetooth/WinRT, and XInput. MiniGlass never bundles `WinRing0` or kernel drivers.

---

## Building & Running from Source

### Prerequisites
- Windows 11 (x64)
- [Rust](https://rustup.rs/) (stable MSVC toolchain: `x86_64-pc-windows-msvc`)
- Optional for `.msi` packaging: [WiX Toolset v5](https://wixtoolset.org/)

### Build & Test
```powershell
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release
```

### Run & Configuration
```powershell
.\target\release\miniglass.exe
```

Configuration is stored at `%APPDATA%\MiniGlass\config.toml`.

### CLI Flags

| Flag | Description |
| :--- | :--- |
| `--restore-taskbar` | Restores the native Windows taskbar and work areas, then exits |
| `--enable-autostart` | Registers MiniGlass to launch at Windows sign-in, then exits |
| `--disable-autostart` | Removes MiniGlass from Windows sign-in autostart, then exits |
| `--version` | Prints the MiniGlass version and exits |

### Packaging
Windows `.msi` installer definitions live in [`installer/wix/Product.wxs`](installer/wix/Product.wxs), and Winget and Scoop manifests live in [`packaging/`](packaging). Tagged GitHub Releases (`v*`) are built via [`.github/workflows/release.yml`](.github/workflows/release.yml) to produce the x64 `.msi` installer, portable `.zip` archive, and `SHA256SUMS.txt`.

---

## Privacy

MiniGlass stores settings locally and only makes external requests for optional features you enable or use. See [PRIVACY.md](PRIVACY.md) for full details.

## License

MiniGlass is licensed under the **GNU General Public License v3.0 (GPL-3.0)**. See [LICENSE](LICENSE) for full details.
