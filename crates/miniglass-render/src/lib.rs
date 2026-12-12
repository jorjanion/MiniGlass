pub mod animation;
pub mod battery_icons;
pub mod context_menu;
pub mod d2d_helpers;
pub mod desktop_dup;
pub mod device;
pub mod shaders;
pub mod surface;
pub mod tokens;

pub use animation::{
    ease_in_out_cubic, ease_out_cubic, OriginTransition, OriginTransitionSample, Spring2D,
    SpringValue,
};
pub use battery_icons::{
    battery_status_color, draw_battery_meter, draw_battery_sparkline, draw_charging_bolt_icon,
    draw_peripheral_icon,
};
pub use context_menu::{
    show_glass_context_menu, GlassMenuTheme, MenuIcon, MenuItem, MenuPlacement,
};
pub use d2d_helpers::{
    clear_d2d_resource_caches, create_bitmap_from_bgra, create_bitmap_from_hicon,
    create_bitmap_from_ico_bytes, create_bitmap_from_rgba, d2d_color, draw_app_icon_fallback,
    draw_bluetooth_icon, draw_brand_mark, draw_checkbox_icon, draw_close_icon, draw_ethernet_icon,
    draw_external_icon, draw_folder_icon, draw_gear_icon, draw_glass_pill, draw_media_glyph,
    draw_music_icon, draw_power_action_icon, draw_power_icon, draw_progress_bar, draw_search_icon,
    draw_speaker_icon, draw_telemetry_icon, draw_terminal_vector_icon, draw_text,
    draw_text_centered, draw_timer_icon, draw_widget_icon, draw_wifi_icon, draw_win11_logo,
    MediaGlyph, PowerGlyph,
};
pub use desktop_dup::{
    classify_dup_error, rebuild_backoff, DesktopDuplicator, DupErrorKind, DuplicationConfig,
    DuplicationStatus, FrameGate,
};
pub use device::{BlurScratch, RenderDevice};
pub use shaders::{CompiledGlassShaders, GlassUniforms, KawaseUniforms, TransitionUniforms};
pub use surface::{
    apply_surface_opacity, capture_shared_desktop_backdrop, is_device_lost_hresult,
    load_native_wallpaper_backdrops, CompositionSurface, RenderOutcome, SharedBackdrop,
    WindowPlacement,
};
pub use tokens::{
    draw_hairline_h, draw_hairline_v, draw_toggle_switch, draw_toggle_switch_animated,
    hairline_color, surface_fill, UiTokens,
};
