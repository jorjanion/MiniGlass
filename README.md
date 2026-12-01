# MiniGlass

A modular, minimalist, GPU-accelerated **Liquid Glass** desktop environment suite for Windows 11 — written in Rust with **Direct3D 11**, **DirectComposition**, **Direct2D/DirectWrite**, and custom **HLSL** shaders.

Designed from the ground up for multi-monitor high-refresh-rate setups (180Hz / 165Hz / 75Hz) and **OLED** displays, featuring event-driven zero-idle rendering, Per-Monitor DPI V2 scaling, and full reversibility back to stock Windows at any time.

---

## Key Features

- **Real Liquid Glass Engine (`miniglass-render`)**
  - Dual-Kawase GPU blur, Fresnel edge refraction, directional specular rim highlights, adaptive accent tinting, and OLED anti-banding dithering.
  - Built-in themes: **Liquid Glass**, **Frosted Matte**, **OLED Pure** (`#000000` burn-in friendly), and **Crystal Light**.
- **Floating Multi-Monitor Dock (`miniglass-dock`)**
  - Independent per-monitor configuration (position, scale, margin, visibility mode: *Always On Top*, *Reserve Work Area*, or *Auto-Hide*).
  - Pinned & running apps with smooth hover magnification, clock/date, compact hardware stats (`PDH` + `NVML`), quick volume/system controls, SMTC media controls, alarms/stopwatch, and system tray integration.
- **Fullscreen Launchpad + Spotlight (`miniglass-launcher`)**
  - Safe `WH_KEYBOARD_LL` hook: pressing `Win` alone opens the Launchpad on the cursor's monitor, while all native combos (`Win+E`, `Win+Shift+S`, `Win+R`, `Win+L`, etc.) pass through untouched.
  - Instant *Type-to-Search* for installed apps, inline calculator, web search, and system commands, plus a customizable grid of apps, quick actions, and widgets.
- **Desktop Widgets (`miniglass-widgets`)**
  - Draggable & resizable glass widgets across any monitor with toggleable grid snap and alignment guides:
    - SMTC Media Player, Clock & Calendar, To-Dos & Notes, Calculator, Alarm/Stopwatch/Pomodoro, and System Monitor.
- **Shader Wallpapers & OLED Screensaver (`miniglass-wallpaper`, `miniglass-screensaver`)**
  - `Progman`/`WorkerW` wallpaper renderer with folder rotation, HLSL transitions (*Fade*, *Liquid Ripple*, *Ink Contagion*, *Radial Wipe*), and automatic accent palette extraction.
  - Smooth animated desktop-to-OLED screensaver with pixel-shift anti-burn-in and fullscreen/media awareness.
- **Safe & Reversible (`miniglass-core`, `miniglass-updater`)**
  - Every component can be toggled or restored independently, with crash-safe Windows taskbar recovery and silent fullscreen-aware GitHub Release updates.

---

## Building from Source

### Prerequisites
- Windows 11 (x64)
- [Rust](https://rustup.rs/) (stable MSVC toolchain)
- Optional for `.msi` packaging: [WiX Toolset v5](https://wixtoolset.org/)

### Build & Test
```powershell
cargo check --workspace
cargo test --workspace
cargo build --release
```

### Run
```powershell
.\target\release\miniglass.exe
```

Emergency taskbar restore CLI flag:
```powershell
.\target\release\miniglass.exe --restore-taskbar
```

---

## License

MiniGlass is licensed under the **GNU General Public License v3.0 (GPL-3.0)** — see [LICENSE](LICENSE) for full details.
