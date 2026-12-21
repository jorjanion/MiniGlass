pub mod audio;
pub mod audio_spectrum;
pub mod automation;
pub mod autostart;
pub mod battery;
pub mod config;
pub mod connectivity;
pub mod diagnostics;
pub mod focus_mode;
pub mod fullscreen;
pub mod i18n;
pub mod icon_extract;
pub mod lyrics;
pub mod monitors;
pub mod notifications;
pub mod pinned_apps;
pub mod power;
pub mod profiles;
pub mod smtc;
pub mod taskbar;
pub mod telemetry;
pub mod theme;
pub mod tiling;
pub mod tray_apps;
pub mod virtual_desktops;
pub mod weather;
pub mod win32_safe;

pub use audio::{
    adjust_master_volume, clear_audio_endpoint_cache, get_master_volume, is_system_audio_playing,
    list_audio_app_sessions, list_audio_output_devices, set_app_session_mute,
    set_app_session_volume, set_default_audio_output_device, set_master_volume, toggle_master_mute,
    AudioAppSession, AudioOutputDevice, AudioStatus,
};
pub use audio_spectrum::{
    compute_bands, smooth_bands, AudioSpectrumService, SpectrumBands, SPECTRUM_BANDS,
};
pub use automation::{
    evaluate_battery_policy, evaluate_effective_theme, query_windows_apps_use_light_theme,
    resolve_effective_theme_with_battery, BatteryAutomationEffect,
};
pub use battery::{
    format_estimated_seconds, format_estimated_time, BatteryPoint, BatterySnapshot, BatterySource,
    DeviceBattery, DeviceType,
};
pub use config::{
    default_dock_widgets, AccentMode, AutomationConfig, BatteryConfig, BatteryDeviceConfig,
    CustomDockButton, DockAlarmItem, DockConfig, DockMonitorConfig, DockPosition, DockStackConfig,
    DockVisibilityMode, DockWidgetConfig, DockWidgetKind, DockZone, FocusConfig,
    GlassOpacityConfig, LauncherConfig, LiveShaderKind, MiniGlassConfig, PinnedApp,
    ScreensaverConfig, ThemeId, ThemeScheduleMode, TilingConfig, UpdaterConfig, WallpaperConfig,
    WallpaperTransition, WidgetInstanceConfig, WidgetKind, WidgetsConfig, WorldClockEntry,
};
pub use connectivity::{
    open_windows_available_networks, open_windows_bluetooth_settings,
    open_windows_network_settings, BluetoothDeviceInfo, BluetoothState, ConnectivityService,
    ConnectivitySnapshot, EthernetInfo, NetworkKind, WifiNetworkInfo, WifiState,
};
pub use diagnostics::{
    anonymize_config, export_diagnostics_zip, export_diagnostics_zip_from_dir, process_memory_mb,
    redact_username, DiagnosticsSnapshot,
};
pub use focus_mode::{FocusDurations, FocusModeState, FocusPhase};
pub use fullscreen::{
    is_any_monitor_fullscreen, is_fullscreen_or_busy, query_fullscreen_report, FullscreenReport,
    FullscreenState,
};
pub use i18n::{
    language_from_primary_lang_id, month_short_name, resolve_language, tr, truncate_chars,
    weekday_short_name, Language,
};
pub use icon_extract::{
    expand_env_vars, extract_aumid_from_exec_path, extract_clean_hicon, extract_clean_icon_bgra,
    extract_clean_icon_rgba, extract_icon_from_resource, extract_shell_icon_no_overlay,
    extract_store_app_icon_bgra, hbitmap_to_bgra, hicon_to_bgra, is_zero_byte_app_alias,
    parse_icon_location, query_process_aumid, resolve_executable_path, resolve_shortcut_lnk,
    ExtractedIconHandle, IconBitmapData, ResolvedShortcut,
};
pub use lyrics::{
    active_lrc_index, active_lrc_line, parse_lrc, LyricLine, LyricsService, LyricsState,
    LyricsStatus,
};
pub use monitors::{
    cursor_monitor, enable_per_monitor_dpi_v2, enumerate_monitors, MonitorInfo,
};
pub use notifications::{
    open_native_notification_center, windows_ticks_to_unix, NotificationItem, NotificationService,
    NotificationsSnapshot,
};
pub use pinned_apps::import_windows_pinned_taskbar_apps;
pub use power::{
    current_windows_username, execute_power_action, open_windows_power_settings,
    query_power_performance_mode, query_system_battery_status, set_power_performance_mode,
    PowerAction, PowerPerformanceMode, SystemBatteryStatus,
};
pub use profiles::{
    delete_profile, ensure_default_profiles, export_config_to, import_config_from, list_profiles,
    load_profile, profile_slug, profiles_dir, save_profile,
};
pub use smtc::{
    query_smtc_snapshot, seek_media_position, send_media_action, smtc_snapshot_revision,
    MediaAction, MediaSnapshot,
};
pub use taskbar::{
    appbar_edge_for_position, apply_monitor_work_areas_async, compute_appbar_edge_rect,
    current_work_area_for_monitor, enforce_native_taskbars_hidden,
    ensure_taskbar_recovered_on_startup, hide_native_taskbar, is_native_taskbar_visible,
    remove_all_reserved_appbars, restore_all_work_areas, restore_native_taskbar,
    set_monitor_work_area, sync_reserved_appbars_async, AppBarReservation,
};
pub use telemetry::{DiskVolumeInfo, HardwareSnapshot, TelemetryCollector};
pub use theme::{
    extract_adaptive_palette, glass_presets_for_theme, list_user_themes, load_user_theme,
    recommended_glass_preset, resolve_theme_tokens, save_user_theme_json, user_themes_dir,
    AdaptivePalette, Rgba, ThemeGlassPreset, ThemeTokens,
};
pub use tiling::{
    compensate_frame_bounds, compute_tiling_zones, snap_window_to_rect, zone_at_point,
    TilingLayout, TilingZone,
};
pub use tray_apps::{
    close_tray_app, enumerate_system_tray_apps, invoke_tray_app, invoke_tray_app_action,
    open_native_tray_overflow, SystemTrayApp, TrayInvokeAction,
};
pub use virtual_desktops::{
    create_virtual_desktop, query_virtual_desktops, switch_virtual_desktop,
    VirtualDesktopSnapshot,
};
pub use weather::{
    DailyForecast, HourlyForecast, WeatherCondition, WeatherService, WeatherSnapshot,
};
pub use win32_safe::{
    atomic_write_file, copy_text_to_clipboard, load_system32_library, read_clipboard_text_safe,
    system32_exe, windows_exe, ComGuard,
};
