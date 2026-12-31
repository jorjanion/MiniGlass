# Privacy Policy for MiniGlass

Last updated: December 31, 2026

MiniGlass is an open-source Liquid Glass desktop suite for Windows 11 developed by `jorjanion`. It has no user accounts, no analytics, no telemetry, and no developer-operated servers.

## 1. Local Data and Settings

MiniGlass processes and stores its configuration and widget state locally in your Windows profile (`%APPDATA%\MiniGlass\`):

- **Configuration (`config.toml`)**: appearance, theme, dock layout, shortcuts, widget positions, launcher settings, wallpaper preferences, and module toggles.
- **Custom themes**: saved in `%APPDATA%\MiniGlass\themes`.
- **Notes, to-dos, alarms, and timers**: stored locally for the corresponding widgets.
- **Peripheral battery data and history**: collected locally via HID, Bluetooth/BLE, and XInput through `batterydock-core`, with local history stored for sparklines.
- **Clipboard history**: when enabled, recent clipboard items are tracked locally. You can disable clipboard history or turn off persistence to keep it in memory only.
- **Browser bookmarks**: when using the Launchpad `b:` bookmark search, MiniGlass reads browser bookmark files locally on your machine to show matching results. Bookmark data is never uploaded.
- **System telemetry**: CPU, RAM, disk, network, and optional GPU stats are read locally via Windows PDH and user-mode NVML.

## 2. Optional Network Requests

Core desktop features work offline. Certain optional features make direct HTTPS requests to third-party services only when used or enabled:

- **Weather widget**: queries Open-Meteo (`api.open-meteo.com`, `geocoding-api.open-meteo.com`). If no city is configured manually, it may query an IP geolocation endpoint (`ipapi.co` or `get.geojs.io`) to determine approximate location.
- **Lyrics display**: when lyrics are enabled, sends the current media track title and artist to LRCLIB (`lrclib.net`).
- **Currency converter**: queries `open.er-api.com` for exchange rates when used.
- **Network flyout public IP lookup**: when used, queries `api.ipify.org`, `ipv4.icanhazip.com`, or `ifconfig.me`.
- **Curated wallpaper packs**: if you choose to download optional starter wallpapers, images are fetched over HTTPS from `images.unsplash.com`.
- **Web search and custom shortcuts**: opens your chosen search engine (default DuckDuckGo, `duckduckgo.com`) or custom URL in your browser only when you trigger a search or shortcut.
- **Auto-updater**: when enabled, checks `https://api.github.com/repos/jorjanion/MiniGlass/releases/latest` over HTTPS and downloads verified updates (SHA-256 checked against `SHA256SUMS.txt`) from GitHub Releases.

These requests are made directly from your computer to the respective service; MiniGlass does not proxy or collect them.

## 3. Optional Diagnostics Export

MiniGlass offers a user-initiated **Export Diagnostics** action that saves a local `.zip` archive to the location you choose. Exported diagnostics anonymize personal notes, to-dos, custom shortcut URLs, and weather city settings, and redact peripheral identifiers in `battery_diagnostics.md`. Nothing is uploaded automatically.

## 4. Retention, Deletion, and User Controls

- Every module (dock, launcher, widgets, clipboard history, lyrics, weather, wallpaper, screensaver, auto-updater) can be toggled independently in Settings.
- Local data remains on your device until you delete it. Removing `%APPDATA%\MiniGlass\` and uninstalling MiniGlass deletes all stored settings and history.
- Using **Restore All to Windows Defaults** (or `--restore-taskbar`) restores the native Windows taskbar and work areas.

## 5. Security and Sharing

MiniGlass does not sell, rent, or transmit personal data to the developer. External network downloads (such as updates) require HTTPS, and update packages are verified with SHA-256 checksums before execution. The full source code is available at `https://github.com/jorjanion/MiniGlass`.

## 6. Contact and Changes

Questions or privacy reports can be filed at `https://github.com/jorjanion/MiniGlass/issues`. Updates to this policy will be published at this URL.
