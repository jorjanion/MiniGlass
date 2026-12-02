pub mod audio;
pub mod autostart;
pub mod config;
pub mod fullscreen;
pub mod monitors;
pub mod pinned_apps;
pub mod smtc;
pub mod taskbar;
pub mod telemetry;
pub mod theme;

pub use audio::{adjust_master_volume, get_master_volume, toggle_master_mute, AudioStatus};
pub use config::{
    AccentMode, DockMonitorConfig, DockPosition, DockVisibilityMode, LauncherConfig,
    MiniGlassConfig, PinnedApp, ScreensaverConfig, ThemeId, UpdaterConfig, WallpaperConfig,
    WallpaperTransition, WidgetInstanceConfig, WidgetKind, WidgetsConfig,
};
pub use fullscreen::{is_fullscreen_or_busy, FullscreenState};
pub use monitors::{
    cursor_monitor, enable_per_monitor_dpi_v2, enumerate_monitors, MonitorInfo,
};
pub use pinned_apps::import_windows_pinned_taskbar_apps;
pub use smtc::{query_smtc_snapshot, send_media_action, MediaAction, MediaSnapshot};
pub use taskbar::{
    apply_monitor_work_areas_async, enforce_native_taskbars_hidden,
    ensure_taskbar_recovered_on_startup, hide_native_taskbar, is_native_taskbar_visible,
    restore_all_work_areas, restore_native_taskbar, set_monitor_work_area,
};
pub use telemetry::{HardwareSnapshot, TelemetryCollector};
pub use theme::{extract_adaptive_palette, AdaptivePalette, Rgba, ThemeTokens};
