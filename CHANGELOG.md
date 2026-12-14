# Changelog

All notable changes to MiniGlass are documented in this file.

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
