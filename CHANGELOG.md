# Changelog

All notable changes to MiniGlass are documented in this file.

## [1.0.9] - 2026-12-30

### Added
- Updated `batterydock-core` to `4bcd1c9`, adding Logitech G435 wireless headset battery support.
- Added a Pause Wallpaper Rotation toggle in Wallpaper settings, the desktop right-click menu, and the system tray menu (localized across all 10 languages), pinning the active wallpaper across restarts even when shuffle is enabled.
- Bundled `battery_diagnostics.md` inside the exported diagnostics `.zip` archive.

### Fixed
- Fixed Windows 10 black screen and unresponsive desktop on exit by clearing Direct2D/DirectComposition targets, committing/flushing, hiding and detaching `WorkerW`-parented surfaces before `DestroyWindow`, repainting the desktop layer, and restoring AppBars and the native Windows taskbar early in shutdown.
- Fixed dual-monitor dock auto-hide getting stuck over windows when the cursor stops moving, prevented auto-hidden docks from bleeding onto adjacent monitors (`SW_HIDE` plus DirectComposition monitor clipping), refreshed dock topology on DPI/`HMONITOR` changes, and fixed Windows 10 secondary-monitor `ReserveWorkArea` by creating AppBar sentinels on their target monitor with automatic `SPI_SETWORKAREA` fallback.
- Fixed `Win+Shift+S` screen snipping on Windows 10 while the native taskbar is hidden (passing all key events through untouched and falling back to `ms-screenclip:` only if no native snipping overlay appears), and fixed pre-held modifier `Win` chords such as `Shift+Win+S`.

## [1.0.8] - 2026-12-28

### Fixed
- Updated `batterydock-core` to `08a9c28`, bringing gamepad input activity tracking for DualSense, XInput, and Nintendo controllers so active controllers no longer enter sleep mode prematurely.
- Improved peripheral battery autonomy estimation by resetting samples on charging state transitions, reconnects, and OS suspend/resume gaps, measuring full bucket intervals for quantized battery percentages, and excluding sleep intervals from active discharge rates (via `batterydock-core`).
- Kept racing wheels and VR headsets awake during active audio playback (via `batterydock-core`).
- Hardened the Logitech G HUB WebSocket decoder against integer overflow and unbounded buffering, and redacted Bluetooth MAC addresses across all PnP instance ID segments in hardware diagnostics (via `batterydock-core`).

### Performance
- Coalesced HID device enumeration per poll cycle with automatic `HidApi` initialization retry on failure (via `batterydock-core`).

## [1.0.7] - 2026-12-27

### Changed
- Split `apps/miniglass/src/main.rs` into dedicated modules (`ipc`, `host_window`, `theme_runtime`, `event_dispatch`) and extracted `settings_ui/actions.rs` for cleaner maintenance.
- Consolidated modal COM file and folder dialogs in `settings_ui` into shared `IFileOpenDialog` / `IFileSaveDialog` helpers with `FOS_PICKFOLDERS` support, and deduplicated localized widget names.
- Extracted shared `FlyoutShell`, `work_area`, and `DockDrawContext` / `LauncherDrawContext` modules across `miniglass-dock` and `miniglass-launcher`, and delegated launcher icon extraction to `miniglass-core`.

### Fixed
- Removed redundant `SetCursor` handling in Settings `WM_MOUSEMOVE` (already managed by `WM_SETCURSOR`).

## [1.0.6] - 2026-12-23

### Fixed
- Fixed maximized windows oscillating over and above the compact bar in `ReserveWorkArea` mode by keeping native Win32 AppBar sentinels active while the Windows taskbar is hidden, without mixing `SPI_SETWORKAREA` on reserved monitors or triggering redundant repositions.
- Kept the dock and compact bar hidden on monitors displaying an unoccluded fullscreen window (such as YouTube fullscreen) when switching focus to another monitor, while keeping normal dock and shell behavior active on the other displays.

## [1.0.5] - 2026-12-23

### Added
- Added Bluetooth `Phone` device type support and smartphone peripheral icon via `batterydock-core`.

### Fixed
- Improved PlayStation DualSense Bluetooth battery reporting by unlocking extended reports and avoiding legacy `0x01` frames being parsed as `0%` (via `batterydock-core`).
- Tuned peripheral battery autonomy baselines for more realistic remaining time estimates (via `batterydock-core`).
- Fixed taskbar auto-hide toolbar collision and secondary-monitor resize loops.
- Hardened core Win32 helpers, keyboard hook, idle loop, session shutdown, tiling overlay, color picker, OLED screensaver FPS cap, renderer caches, launcher search/clipboard, desktop context menu, wallpaper video decoder, dock/widget parsing, and updater verification.
- Fixed settings cancel handling, subtitles, dock/launcher UX bugs, and redraw throttling.

### Build
- Precompiled HLSL shaders to CSO bytecode at build time, embedded the application manifest, externalized wallpapers, hardened linking/installers, and cleaned up unused dependencies.

## [1.0.4] - 2026-12-17

### Fixed
- Fixed Bluetooth headsets with quantized battery reporting (such as JBL) incorrectly entering `Zzz` sleep mode while active (via `batterydock-core` update).
- Fixed default audio output device tracking and automatic unmute when raising volume from a muted state.
- Fixed overlapping header buttons in the Battery popup when using longer localized labels.
- Fixed display power-off and wake flickering as well as work-area reserve/unreserve oscillation in multi-monitor setups by debouncing display topology transitions, enforcing strict active-monitor checks in AppBar sentinels, re-applying native taskbar `ABS_AUTOHIDE` state on wake, and backing off repeated work-area reapplications.
- Fixed native tray right-click menus failing or briefly flashing the Windows overflow tray for apps with dynamic tooltips or delayed XAML layout.

### CI / Build
- Added an automated `batterydock-core` sync workflow with auto-merge after workspace checks pass.

## [1.0.3] - 2026-12-16

### Added
- Inline Spotlight search now finds files, folders, and localized Windows Known Folders (such as Downloads/Descargas, Desktop/Escritorio, Documents/Documentos, Pictures, Music, and Videos) directly without needing the `f:` prefix.
- Adaptive Compact Bar mode for `ReserveWorkArea` dock visibility, smoothly morphing in real time (via WinEvent hooks) between the floating Liquid Glass island on the desktop and a compact full-width edge-to-edge taskbar whenever a window is maximized or fullscreen on that monitor.
- Conditional animated visibility rows in Dock settings (showing the overlap auto-hide toggle only in `AutoHide` mode and the adaptive compact bar toggle only in `ReserveWorkArea` mode), localized across all 10 supported languages.

### Fixed
- Restricted Dock auto-hide reveal triggers to the dock's actual visual span and a tight screen-edge threshold so buttons near screen corners no longer trigger the dock accidentally.
- Changed the default custom context menu scope to `DesktopAndExplorer` so third-party applications keep their native right-click menus by default.

## [1.0.2] - 2026-12-15

### Added
- Power modes in the System Battery popup now adjust laptop display refresh rate (Hz) and screen brightness alongside the Windows power overlay, displaying the active Hz and brightness in real time.
- Dock Hardware Stats widget and System Monitor popup now display GPU utilization percentage (with idle/active/high color indicators and `OFF` state when inactive) instead of temperature.

### Fixed
- Fixed system battery remaining time estimation showing inflated durations by converting `BatteryLifeTime` seconds to minutes before formatting and filtering invalid sentinel values.
- Fixed the Launcher not detecting newly installed applications without restarting MiniGlass by re-indexing installed apps in the background when opened.
- Fixed UAC prompts (`consent.exe`) and background/modal windows failing to activate from the `WS_EX_NOACTIVATE` dock, and automatically bring flashing UAC prompts to the foreground.
- Fixed the silent MSI auto-updater to relaunch the installed MiniGlass executable after upgrading.

## [1.0.1] - 2026-12-14

### Fixed
- Statically linked the MSVC C runtime (`+crt-static`) in `.cargo/config.toml` to eliminate the `vcruntime140.dll` dependency on clean Windows 11 installations.
- Fixed the MSI installer post-install "Start MiniGlass with Windows & Launch Now" action failing silently on systems without the Visual C++ Redistributable installed.

### CI / Build
- Added an automated PE import table verification step in `.github/workflows/release.yml` so release builds fail if dynamic `vcruntime140.dll`, `vcruntime140_1.dll`, or `msvcp140.dll` imports reappear.

## [1.0.0] - 2026-12-14

### Added
- Initial public release of MiniGlass, a native Liquid Glass desktop suite for Windows 11 built with Rust, Direct3D 11, DirectComposition, Direct2D, DirectWrite, and HLSL shaders.
- Modular desktop experience: Liquid Glass Dock (with System Tray flyout and native left/right-click tray actions), standalone `Win`-key Launcher, Desktop Widgets, Live/Video/Static Wallpaper engine, OLED-safe Screensaver, and Battery Monitor.
- Full Per-Monitor DPI V2 support, event-driven high-refresh rendering with near-zero idle usage, fullscreen/gaming awareness, and guaranteed native Windows taskbar restoration.
- Automated Windows release pipeline producing `.msi` installer, portable `.zip`, and `SHA256SUMS.txt`.
