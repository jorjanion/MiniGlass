use anyhow::Result;
use std::collections::HashMap;
use std::sync::Arc;
use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory1, ID2D1StrokeStyle1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE, D2D1_LINE_JOIN_ROUND, D2D1_STROKE_STYLE_PROPERTIES1,
};
use windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{BROWSEINFOW, SHBrowseForFolderW, SHGetPathFromIDListW};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, SetForegroundWindow, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE,
};

use miniglass_core::{
    autostart::{is_autostart_enabled, set_autostart},
    cursor_monitor, import_windows_pinned_taskbar_apps, AccentMode, DockPosition,
    DockVisibilityMode, MiniGlassConfig, MonitorInfo, ThemeId, ThemeTokens, WallpaperTransition,
    WidgetInstanceConfig, WidgetKind,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    d2d_color, draw_brand_mark, draw_checkbox_icon, draw_close_icon, draw_glass_pill,
    draw_hairline_h, draw_hairline_v, draw_music_icon, draw_search_icon, draw_telemetry_icon,
    draw_text, draw_text_centered, draw_timer_icon, draw_toggle_switch_animated,
    draw_widget_icon, hairline_color, render_offscreen_glass_bgra, surface_fill,
    CompositionSurface, GlassUniforms, RenderDevice, UiTokens, WindowPlacement,
};
use miniglass_widgets::{centered_widget_origin_dip, next_unique_widget_id};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Modules,
    Themes,
    Dock,
    Launcher,
    Widgets,
    WallpaperOled,
    Updates,
}

#[derive(Debug, Clone)]
pub enum SettingsEvent {
    None,
    ConfigChanged,
    RestoreTaskbarNow,
    RestoreAllDefaults,
    CheckUpdatesNow,
    PreviewScreensaver,
    NextWallpaper,
    QuitApp,
}

#[derive(Debug, Clone)]
enum HitBtn {
    Close,
    Tab(SettingsTab),
    ToggleTaskbarHide,
    ToggleDock,
    ToggleLauncher,
    ToggleWidgets,
    ToggleWallpaper,
    ToggleScreensaver,
    ToggleAutostart,
    ToggleUpdater,
    RestoreTaskbarNow,
    RestoreAllDefaults,
    QuitApp,
    SetTheme(ThemeId),
    SetAccentMode(AccentMode),
    SetManualAccent(String),
    SelectAllMonitors,
    SelectMonitor(usize),
    CycleDockPos,
    CycleDockVisibility,
    ToggleMonitorDock,
    ToggleDockClock24h,
    ImportPinnedApps,
    CycleHotkeyMode,
    ToggleCursorMonitor,
    ToggleWidgetEdit,
    ToggleWidgetSnap,
    CycleGridSize,
    AddWidget(WidgetKind),
    PickWallpaperFolder,
    NextWallpaper,
    CycleTransition,
    PreviewScreensaver,
    TogglePixelShift,
    CycleSaverTimeout,
    CycleSaverBrightness,
    ToggleDeferFullscreen,
    CheckUpdatesNow,
}

struct HitZone {
    rect: [f32; 4],
    btn: HitBtn,
}

pub struct SettingsWindow {
    device: Arc<RenderDevice>,
    surface: Option<CompositionSurface>,
    is_open: bool,
    tab: SettingsTab,
    selected_monitor: Option<usize>,
    hits: Vec<HitZone>,
    dragging: bool,
    drag_start_cursor: [i32; 2],
    drag_start_win: [i32; 2],
    win_pos: [i32; 2],
    scale: f32,
    cursor_dip: Option<[f32; 2]>,
    autostart_enabled: bool,
    toggle_anim: HashMap<&'static str, f32>,
    pub status_banner: String,
}

impl SettingsWindow {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        Self {
            device,
            surface: None,
            is_open: false,
            tab: SettingsTab::Modules,
            selected_monitor: None,
            hits: Vec::new(),
            dragging: false,
            drag_start_cursor: [0, 0],
            drag_start_win: [120, 80],
            win_pos: [120, 80],
            scale: 1.0,
            cursor_dip: None,
            autostart_enabled: false,
            toggle_anim: HashMap::new(),
            status_banner: String::new(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.hwnd.0 as isize == hwnd_raw)
    }

    pub fn open(&mut self, monitors: &[MonitorInfo]) -> Result<()> {
        let cur_mon = cursor_monitor();
        let mon = cur_mon.as_ref().or_else(|| monitors.first());
        self.scale = mon.map(|m| m.scale_factor).unwrap_or(1.0);
        let w = (860.0 * self.scale).round() as i32;
        let h = (580.0 * self.scale).round() as i32;
        if let Some(m) = mon {
            self.win_pos = [
                m.work_x + (m.work_width - w) / 2,
                m.work_y + (m.work_height - h) / 2,
            ];
        }

        if let Some(surf) = &mut self.surface {
            surf.set_bounds(self.win_pos[0], self.win_pos[1], w, h, self.scale)?;
            surf.refresh_backdrop_blur(2);
            surf.show();
            unsafe {
                let _ = SetForegroundWindow(surf.hwnd);
            }
        } else {
            let mut surf = CompositionSurface::new(
                self.device.clone(),
                "MiniGlassSettingsWindow",
                "MiniGlass Settings",
                WindowPlacement {
                    x: self.win_pos[0],
                    y: self.win_pos[1],
                    width: w,
                    height: h,
                    topmost: false,
                    click_through: false,
                    no_activate: false,
                },
                self.scale,
                None,
            )?;
            surf.refresh_backdrop_blur(2);
            surf.show();
            unsafe {
                let _ = SetForegroundWindow(surf.hwnd);
            }
            self.surface = Some(surf);
        }
        self.autostart_enabled = is_autostart_enabled();
        self.is_open = true;
        Ok(())
    }

    pub fn close(&mut self) {
        self.is_open = false;
        if self.dragging {
            self.dragging = false;
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        self.cursor_dip = None;
        if let Some(s) = &self.surface {
            s.hide();
        }
    }

    pub fn handle_mouse(
        &mut self,
        msg: u32,
        x_px: i32,
        y_px: i32,
        cfg: &mut MiniGlassConfig,
        monitors: &[MonitorInfo],
    ) -> SettingsEvent {
        if !self.is_open {
            return SettingsEvent::None;
        }
        let dip_x = x_px as f32 / self.scale.max(0.5);
        let dip_y = y_px as f32 / self.scale.max(0.5);
        if matches!(msg, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP) {
            self.cursor_dip = Some([dip_x, dip_y]);
        }

        if msg == WM_LBUTTONDOWN {
            for h in self.hits.iter().rev() {
                if dip_x >= h.rect[0]
                    && dip_x <= h.rect[0] + h.rect[2]
                    && dip_y >= h.rect[1]
                    && dip_y <= h.rect[1] + h.rect[3]
                {
                    return self.apply_btn(h.btn.clone(), cfg, monitors);
                }
            }
            if dip_y <= 54.0 {
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    if let Some(s) = &self.surface {
                        SetCapture(s.hwnd);
                    }
                }
                self.dragging = true;
                self.drag_start_cursor = [pt.x, pt.y];
                self.drag_start_win = self.win_pos;
            }
        } else if msg == WM_MOUSEMOVE && self.dragging {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            let next_x = self.drag_start_win[0] + (pt.x - self.drag_start_cursor[0]);
            let next_y = self.drag_start_win[1] + (pt.y - self.drag_start_cursor[1]);
            if next_x != self.win_pos[0] || next_y != self.win_pos[1] {
                self.win_pos = [next_x, next_y];
                if let Some(s) = &self.surface {
                    s.set_position(self.win_pos[0], self.win_pos[1]);
                }
            }
        } else if (msg == WM_LBUTTONUP || msg == WM_CAPTURECHANGED) && self.dragging {
            // Clear dragging before ReleaseCapture so the synchronous WM_CAPTURECHANGED
            // does not re-enter and trigger a duplicate backdrop recapture.
            self.dragging = false;
            let moved = self.win_pos != self.drag_start_win;
            if msg == WM_LBUTTONUP {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            if moved {
                if let Some(s) = &mut self.surface {
                    s.refresh_backdrop_blur(2);
                }
            }
        }
        SettingsEvent::None
    }

    fn apply_btn(
        &mut self,
        btn: HitBtn,
        cfg: &mut MiniGlassConfig,
        monitors: &[MonitorInfo],
    ) -> SettingsEvent {
        match btn {
            HitBtn::Close => {
                self.close();
                SettingsEvent::None
            }
            HitBtn::Tab(t) => {
                self.tab = t;
                SettingsEvent::None
            }
            HitBtn::ToggleTaskbarHide => {
                cfg.taskbar.hide_native = !cfg.taskbar.hide_native;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDock => {
                cfg.dock.enabled = !cfg.dock.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleLauncher => {
                cfg.launcher.enabled = !cfg.launcher.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleWidgets => {
                cfg.widgets.enabled = !cfg.widgets.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleWallpaper => {
                cfg.wallpaper.enabled = !cfg.wallpaper.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleScreensaver => {
                cfg.screensaver.enabled = !cfg.screensaver.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleAutostart => {
                let cur = self.autostart_enabled;
                if let Ok(exe) = std::env::current_exe() {
                    if set_autostart(!cur, &exe.to_string_lossy()).is_ok() {
                        self.autostart_enabled = !cur;
                    }
                }
                SettingsEvent::None
            }
            HitBtn::ToggleUpdater => {
                cfg.updater.enabled = !cfg.updater.enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::RestoreTaskbarNow => SettingsEvent::RestoreTaskbarNow,
            HitBtn::RestoreAllDefaults => SettingsEvent::RestoreAllDefaults,
            HitBtn::QuitApp => SettingsEvent::QuitApp,
            HitBtn::SetTheme(t) => {
                cfg.theme = t;
                SettingsEvent::ConfigChanged
            }
            HitBtn::SetAccentMode(m) => {
                cfg.accent_mode = m;
                SettingsEvent::ConfigChanged
            }
            HitBtn::SetManualAccent(hex) => {
                cfg.accent_mode = AccentMode::Manual;
                cfg.manual_accent_hex = hex;
                SettingsEvent::ConfigChanged
            }
            HitBtn::SelectAllMonitors => {
                self.selected_monitor = None;
                SettingsEvent::None
            }
            HitBtn::SelectMonitor(idx) => {
                self.selected_monitor = Some(idx);
                SettingsEvent::None
            }
            HitBtn::CycleDockPos => {
                if let Some(idx) = self.selected_monitor {
                    if let Some(m) = monitors.get(idx) {
                        let entry = cfg
                            .dock
                            .per_monitor
                            .entry(m.id.clone())
                            .or_insert_with(|| cfg.dock.default_monitor.clone());
                        entry.position = next_dock_position(entry.position);
                    }
                } else {
                    let cur = consensus_position(cfg, monitors).unwrap_or(cfg.dock.default_monitor.position);
                    let next = next_dock_position(cur);
                    cfg.dock.default_monitor.position = next;
                    for v in cfg.dock.per_monitor.values_mut() {
                        v.position = next;
                    }
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleDockVisibility => {
                if let Some(idx) = self.selected_monitor {
                    if let Some(m) = monitors.get(idx) {
                        let entry = cfg
                            .dock
                            .per_monitor
                            .entry(m.id.clone())
                            .or_insert_with(|| cfg.dock.default_monitor.clone());
                        entry.visibility = next_dock_visibility(entry.visibility);
                    }
                } else {
                    let cur = consensus_visibility(cfg, monitors)
                        .unwrap_or(cfg.dock.default_monitor.visibility);
                    let next = next_dock_visibility(cur);
                    cfg.dock.default_monitor.visibility = next;
                    for v in cfg.dock.per_monitor.values_mut() {
                        v.visibility = next;
                    }
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleMonitorDock => {
                if let Some(idx) = self.selected_monitor {
                    if let Some(m) = monitors.get(idx) {
                        let entry = cfg
                            .dock
                            .per_monitor
                            .entry(m.id.clone())
                            .or_insert_with(|| cfg.dock.default_monitor.clone());
                        entry.enabled = !entry.enabled;
                    }
                } else {
                    let all_on = !monitors.is_empty()
                        && monitors
                            .iter()
                            .all(|m| cfg.dock.config_for_monitor(&m.id).enabled);
                    let next = if monitors.is_empty() {
                        !cfg.dock.default_monitor.enabled
                    } else {
                        !all_on
                    };
                    cfg.dock.default_monitor.enabled = next;
                    for v in cfg.dock.per_monitor.values_mut() {
                        v.enabled = next;
                    }
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDockClock24h => {
                cfg.dock.clock_24h = !cfg.dock.clock_24h;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ImportPinnedApps => {
                let imported = import_windows_pinned_taskbar_apps();
                if imported.is_empty() {
                    self.status_banner = "No Windows taskbar shortcuts found to import".into();
                    SettingsEvent::None
                } else {
                    let count = imported.len();
                    cfg.dock.pinned_apps = imported;
                    self.status_banner = format!("Imported {count} pinned Windows apps");
                    SettingsEvent::ConfigChanged
                }
            }
            HitBtn::CycleHotkeyMode => {
                cfg.launcher.hotkey_mode = match cfg.launcher.hotkey_mode {
                    miniglass_core::config::LauncherHotkeyMode::WinKeySolo => {
                        miniglass_core::config::LauncherHotkeyMode::Both
                    }
                    miniglass_core::config::LauncherHotkeyMode::Both => {
                        miniglass_core::config::LauncherHotkeyMode::AltSpace
                    }
                    miniglass_core::config::LauncherHotkeyMode::AltSpace => {
                        miniglass_core::config::LauncherHotkeyMode::WinKeySolo
                    }
                };
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleCursorMonitor => {
                cfg.launcher.open_on_cursor_monitor = !cfg.launcher.open_on_cursor_monitor;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleWidgetEdit => {
                cfg.widgets.edit_mode = !cfg.widgets.edit_mode;
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleWidgetSnap => {
                cfg.widgets.snap_enabled = !cfg.widgets.snap_enabled;
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleGridSize => {
                cfg.widgets.grid_size = match cfg.widgets.grid_size {
                    8 => 16,
                    16 => 24,
                    24 => 32,
                    _ => 8,
                };
                SettingsEvent::ConfigChanged
            }
            HitBtn::AddWidget(kind) => {
                let (w, h) = kind.default_size();
                let id = next_unique_widget_id(&cfg.widgets.instances);
                let mon = self
                    .selected_monitor
                    .and_then(|i| monitors.get(i))
                    .or_else(|| monitors.first());
                let (mon_id, cx, cy) = if let Some(m) = mon {
                    let (x, y) = centered_widget_origin_dip(m, w, h, cfg.widgets.instances.len());
                    (m.id.clone(), x, y)
                } else {
                    (String::new(), 120, 120)
                };
                cfg.widgets.instances.push(WidgetInstanceConfig {
                    id,
                    kind,
                    monitor_id: mon_id,
                    x: cx,
                    y: cy,
                    width: w,
                    height: h,
                    opacity: 1.0,
                    theme_override: None,
                    visible: true,
                });
                cfg.widgets.enabled = true;
                SettingsEvent::ConfigChanged
            }
            HitBtn::PickWallpaperFolder => {
                let hwnd = self.surface.as_ref().map(|s| s.hwnd).unwrap_or_default();
                if let Some(folder) = browse_for_folder(hwnd) {
                    cfg.wallpaper.folder_path = folder;
                    cfg.wallpaper.enabled = true;
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::NextWallpaper => SettingsEvent::NextWallpaper,
            HitBtn::CycleTransition => {
                cfg.wallpaper.transition = match cfg.wallpaper.transition {
                    WallpaperTransition::Fade => WallpaperTransition::LiquidRipple,
                    WallpaperTransition::LiquidRipple => WallpaperTransition::InkContagion,
                    WallpaperTransition::InkContagion => WallpaperTransition::RadialWipe,
                    WallpaperTransition::RadialWipe => WallpaperTransition::Fade,
                };
                SettingsEvent::ConfigChanged
            }
            HitBtn::PreviewScreensaver => SettingsEvent::PreviewScreensaver,
            HitBtn::TogglePixelShift => {
                cfg.screensaver.oled_pixel_shift = !cfg.screensaver.oled_pixel_shift;
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleSaverTimeout => {
                cfg.screensaver.idle_timeout_seconds = match cfg.screensaver.idle_timeout_seconds {
                    60 => 180,
                    180 => 300,
                    300 => 600,
                    600 => 900,
                    _ => 60,
                };
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleSaverBrightness => {
                let b = cfg.screensaver.max_brightness;
                cfg.screensaver.max_brightness = if b < 0.45 {
                    0.55
                } else if b < 0.65 {
                    0.72
                } else if b < 0.80 {
                    0.85
                } else if b < 0.95 {
                    1.0
                } else {
                    0.35
                };
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleDeferFullscreen => {
                cfg.updater.defer_in_fullscreen = !cfg.updater.defer_in_fullscreen;
                SettingsEvent::ConfigChanged
            }
            HitBtn::CheckUpdatesNow => SettingsEvent::CheckUpdatesNow,
        }
    }

    pub fn render(
        &mut self,
        cfg: &MiniGlassConfig,
        monitors: &[MonitorInfo],
        tokens: &ThemeTokens,
        accent: [f32; 4],
        time_sec: f32,
        dt: f32,
    ) -> Result<bool> {
        if !self.is_open {
            return Ok(false);
        }
        let Some(surf) = &mut self.surface else {
            return Ok(false);
        };
        let sw = surf.width as f32;
        let sh = surf.height as f32;
        let glass = make_settings_glass_uniform(tokens, accent, sw, sh, self.scale, time_sec);

        let dwrite = surf.device.dwrite_factory.clone();
        let d2d_factory = surf.device.d2d_factory.clone();
        let tab = self.tab;
        let sel_mon = self.selected_monitor;
        let banner = self.status_banner.clone();
        let autostart = self.autostart_enabled;
        let cursor_dip = self.cursor_dip;
        let toggle_anim = &mut self.toggle_anim;
        let hits = &mut self.hits;
        hits.clear();
        let mut any_anim = false;

        surf.render_frame(&[glass], |ctx, dip_w, dip_h| {
            draw_settings_d2d(
                ctx,
                &dwrite,
                &d2d_factory,
                dip_w,
                dip_h,
                cfg,
                monitors,
                tokens,
                accent,
                tab,
                sel_mon,
                &banner,
                autostart,
                cursor_dip,
                dt,
                toggle_anim,
                &mut any_anim,
                hits,
            );
        })?;
        Ok(any_anim)
    }

    /// Renders Settings Control Center offscreen on the real GPU pipeline for `--render-snapshot`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_snapshot(
        device: &RenderDevice,
        width_dip: u32,
        height_dip: u32,
        scale_factor: f32,
        cfg: &MiniGlassConfig,
        monitors: &[MonitorInfo],
        tokens: &ThemeTokens,
        accent: [f32; 4],
        tab: SettingsTab,
        backdrop_srv: Option<&ID3D11ShaderResourceView>,
    ) -> Result<Vec<u8>> {
        let w_px = (width_dip as f32 * scale_factor).round().max(16.0) as u32;
        let h_px = (height_dip as f32 * scale_factor).round().max(16.0) as u32;
        let glass = make_settings_glass_uniform(
            tokens,
            accent,
            w_px as f32,
            h_px as f32,
            scale_factor,
            0.0,
        );
        let dwrite = device.dwrite_factory.clone();
        let d2d_factory = device.d2d_factory.clone();
        let mut hits = Vec::new();
        let mut toggle_anim = HashMap::new();
        let mut anim = false;
        render_offscreen_glass_bgra(
            device,
            w_px,
            h_px,
            scale_factor,
            backdrop_srv,
            &[glass],
            |ctx, dip_w, dip_h| {
                draw_settings_d2d(
                    ctx,
                    &dwrite,
                    &d2d_factory,
                    dip_w,
                    dip_h,
                    cfg,
                    monitors,
                    tokens,
                    accent,
                    tab,
                    None,
                    "",
                    false,
                    None,
                    0.0,
                    &mut toggle_anim,
                    &mut anim,
                    &mut hits,
                );
            },
        )
    }
}

fn next_dock_position(pos: DockPosition) -> DockPosition {
    match pos {
        DockPosition::Bottom => DockPosition::Left,
        DockPosition::Left => DockPosition::Top,
        DockPosition::Top => DockPosition::Right,
        DockPosition::Right => DockPosition::Bottom,
    }
}

fn next_dock_visibility(vis: DockVisibilityMode) -> DockVisibilityMode {
    match vis {
        DockVisibilityMode::AlwaysOnTop => DockVisibilityMode::ReserveWorkArea,
        DockVisibilityMode::ReserveWorkArea => DockVisibilityMode::AutoHide,
        DockVisibilityMode::AutoHide => DockVisibilityMode::AlwaysOnTop,
    }
}

fn consensus_position(cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Option<DockPosition> {
    let first = monitors.first().map(|m| cfg.dock.config_for_monitor(&m.id).position)?;
    if monitors
        .iter()
        .all(|m| cfg.dock.config_for_monitor(&m.id).position == first)
    {
        Some(first)
    } else {
        None
    }
}

fn consensus_visibility(cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Option<DockVisibilityMode> {
    let first = monitors
        .first()
        .map(|m| cfg.dock.config_for_monitor(&m.id).visibility)?;
    if monitors
        .iter()
        .all(|m| cfg.dock.config_for_monitor(&m.id).visibility == first)
    {
        Some(first)
    } else {
        None
    }
}

fn pt_in(pt: Option<[f32; 2]>, r: [f32; 4]) -> bool {
    pt.is_some_and(|[x, y]| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3])
}

fn step_toggle(
    map: &mut HashMap<&'static str, f32>,
    key: &'static str,
    on: bool,
    dt: f32,
    any_anim: &mut bool,
) -> f32 {
    let target = if on { 1.0 } else { 0.0 };
    if dt <= 0.0 {
        map.insert(key, target);
        return target;
    }
    let val = map.entry(key).or_insert(target);
    if (*val - target).abs() > 0.005 {
        let rate = 1.0 - (-18.0 * dt.clamp(0.001, 0.05)).exp();
        *val += (target - *val) * rate;
        if (*val - target).abs() <= 0.005 {
            *val = target;
        } else {
            *any_anim = true;
        }
    } else {
        *val = target;
    }
    *val
}

fn make_settings_glass_uniform(
    tokens: &ThemeTokens,
    accent: [f32; 4],
    sw: f32,
    sh: f32,
    scale: f32,
    time_sec: f32,
) -> GlassUniforms {
    let pad = UiTokens::SHADOW_PAD * scale;
    let mut uni = make_glass_uniforms_from_theme(
        tokens,
        accent,
        sw,
        sh,
        [pad, pad, (sw - pad * 2.0).max(16.0), (sh - pad * 2.0).max(16.0)],
        22.0 * scale,
        time_sec,
        0.10,
        [sw * 0.3, sh * 0.2],
    );
    // Higher backdrop opacity keeps Settings controls highly legible over busy windows/wallpapers.
    if tokens.oled_pure {
        uni.tint_color[3] = uni.tint_color[3].max(0.94);
    } else if tokens.dark {
        uni.tint_color[3] = uni.tint_color[3].max(0.84);
    } else {
        uni.tint_color[3] = uni.tint_color[3].max(0.86);
    }
    uni.blur_mix = 0.96;
    uni
}

fn sidebar_version_label() -> String {
    format!("v{}", env!("CARGO_PKG_VERSION"))
}

fn draw_section_label(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    x: f32,
    y: f32,
    w: f32,
    color: [f32; 4],
) {
    draw_text(ctx, dwrite, text, [x + 2.0, y, w - 4.0, 18.0], 11.5, 600, color, false, false);
}

#[allow(clippy::too_many_arguments)]
fn draw_value_pill(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    row: [f32; 4],
    label: &str,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    accented: bool,
) {
    let min_w = (label.len() as f32 * 7.4 + 26.0).clamp(76.0, 244.0);
    let ph = 26.0;
    let pr = [row[0] + row[2] - min_w - 14.0, row[1] + (row[3] - ph) * 0.5, min_w, ph];
    let fill = if accented {
        [accent[0], accent[1], accent[2], if tokens.dark { 0.20 } else { 0.14 }]
    } else {
        surface_fill(tokens, 0.08)
    };
    let border = if accented {
        [accent[0], accent[1], accent[2], 0.36]
    } else {
        hairline_color(tokens, 0.14)
    };
    let text_col = if accented && tokens.dark {
        [
            (accent[0] * 0.55 + 0.45).min(1.0),
            (accent[1] * 0.55 + 0.45).min(1.0),
            (accent[2] * 0.55 + 0.45).min(1.0),
            0.96,
        ]
    } else if accented {
        accent
    } else {
        tokens.text_primary
    };
    draw_glass_pill(ctx, pr, 8.0, fill, border, 0.8);
    draw_text_centered(ctx, dwrite, label, pr, 11.8, 600, text_col);
}

fn create_round_stroke(d2d_factory: &ID2D1Factory1) -> Option<ID2D1StrokeStyle1> {
    unsafe {
        d2d_factory
            .CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )
            .ok()
    }
}

fn draw_tab_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    tab: SettingsTab,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let s = rect[2].min(rect[3]);
    match tab {
        SettingsTab::Modules => {
            // Two minimalist toggle tracks
            let tw = s * 0.72;
            let th = s * 0.28;
            let x0 = cx - tw * 0.5;
            draw_glass_pill(ctx, [x0, cy - th - 1.5, tw, th], th * 0.5, [0.0; 4], color, 1.3);
            draw_glass_pill(ctx, [x0 + tw - th + 1.0, cy - th - 0.5, th - 2.0, th - 2.0], (th - 2.0) * 0.5, color, [0.0; 4], 0.0);
            draw_glass_pill(ctx, [x0, cy + 1.5, tw, th], th * 0.5, [0.0; 4], color, 1.3);
            draw_glass_pill(ctx, [x0 + 1.0, cy + 2.5, th - 2.0, th - 2.0], (th - 2.0) * 0.5, color, [0.0; 4], 0.0);
        }
        SettingsTab::Themes => {
            // Overlapping glass circles
            let r = s * 0.25;
            unsafe {
                if let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) {
                    ctx.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx - r * 0.48, y: cy + r * 0.25 },
                            radiusX: r,
                            radiusY: r,
                        },
                        &brush,
                        1.4,
                        None,
                    );
                    ctx.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx + r * 0.48, y: cy - r * 0.25 },
                            radiusX: r,
                            radiusY: r,
                        },
                        &brush,
                        1.4,
                        None,
                    );
                }
            }
        }
        SettingsTab::Dock => {
            draw_monitor_icon(ctx, rect, false, color);
        }
        SettingsTab::Launcher => {
            draw_search_icon(ctx, d2d_factory, [rect[0] - 1.0, rect[1] - 1.0, rect[2] + 2.0, rect[3] + 2.0], color);
        }
        SettingsTab::Widgets => {
            draw_widget_icon(ctx, [rect[0] - 2.0, rect[1] - 2.0, rect[2] + 4.0, rect[3] + 4.0], color);
        }
        SettingsTab::WallpaperOled => {
            // Framed horizon / OLED glow
            let w = s * 0.76;
            let h = s * 0.58;
            let x0 = cx - w * 0.5;
            let y0 = cy - h * 0.5;
            draw_glass_pill(ctx, [x0, y0, w, h], 3.0, [0.0; 4], color, 1.35);
            draw_glass_pill(
                ctx,
                [x0 + w * 0.22, y0 + h * 0.26, 3.2, 3.2],
                1.6,
                color,
                [0.0; 4],
                0.0,
            );
            unsafe {
                if let (Ok(brush), Some(stroke)) = (
                    ctx.CreateSolidColorBrush(&d2d_color(color), None),
                    create_round_stroke(d2d_factory),
                ) {
                    if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(
                                D2D_POINT_2F { x: x0 + 2.0, y: y0 + h * 0.78 },
                                D2D1_FIGURE_BEGIN_HOLLOW,
                            );
                            sink.AddLines(&[
                                D2D_POINT_2F { x: x0 + w * 0.42, y: y0 + h * 0.48 },
                                D2D_POINT_2F { x: x0 + w * 0.65, y: y0 + h * 0.68 },
                                D2D_POINT_2F { x: x0 + w - 2.0, y: y0 + h * 0.46 },
                            ]);
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            let _ = sink.Close();
                            ctx.DrawGeometry(&geom, &brush, 1.3, &stroke);
                        }
                    }
                }
            }
        }
        SettingsTab::Updates => {
            // Circular update ring + center arrow
            let r = s * 0.34;
            unsafe {
                if let (Ok(brush), Some(stroke)) = (
                    ctx.CreateSolidColorBrush(&d2d_color(color), None),
                    create_round_stroke(d2d_factory),
                ) {
                    ctx.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx, y: cy },
                            radiusX: r,
                            radiusY: r,
                        },
                        &brush,
                        1.35,
                        &stroke,
                    );
                    ctx.DrawLine(
                        D2D_POINT_2F { x: cx, y: cy - r * 0.45 },
                        D2D_POINT_2F { x: cx, y: cy + r * 0.45 },
                        &brush,
                        1.4,
                        &stroke,
                    );
                    ctx.DrawLine(
                        D2D_POINT_2F { x: cx - r * 0.35, y: cy + r * 0.12 },
                        D2D_POINT_2F { x: cx, y: cy + r * 0.48 },
                        &brush,
                        1.4,
                        &stroke,
                    );
                    ctx.DrawLine(
                        D2D_POINT_2F { x: cx + r * 0.35, y: cy + r * 0.12 },
                        D2D_POINT_2F { x: cx, y: cy + r * 0.48 },
                        &brush,
                        1.4,
                        &stroke,
                    );
                }
            }
        }
    }
}

fn draw_monitor_icon(ctx: &ID2D1DeviceContext, rect: [f32; 4], portrait: bool, color: [f32; 4]) {
    let s = rect[2].min(rect[3]);
    let (w, h) = if portrait {
        (s * 0.54, s * 0.76)
    } else {
        (s * 0.80, s * 0.56)
    };
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5 - 1.0;
    let x0 = cx - w * 0.5;
    let y0 = cy - h * 0.5;
    draw_glass_pill(ctx, [x0, y0, w, h], 2.5, [0.0; 4], color, 1.35);
    // Mini dock pill inside bottom of monitor + stand base
    draw_glass_pill(
        ctx,
        [cx - w * 0.28, y0 + h - 3.6, w * 0.56, 1.8],
        0.9,
        color,
        [0.0; 4],
        0.0,
    );
    draw_glass_pill(
        ctx,
        [cx - w * 0.22, y0 + h + 1.8, w * 0.44, 1.5],
        0.75,
        color,
        [0.0; 4],
        0.0,
    );
}

fn draw_widget_kind_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    kind: WidgetKind,
    rect: [f32; 4],
    color: [f32; 4],
) {
    match kind {
        WidgetKind::MediaPlayer => draw_music_icon(ctx, d2d_factory, rect, color),
        WidgetKind::ClockCalendar | WidgetKind::AlarmStopwatch => {
            draw_timer_icon(ctx, d2d_factory, rect, color);
        }
        WidgetKind::SystemMonitor => draw_telemetry_icon(ctx, rect, color),
        WidgetKind::TodoNotes => {
            let x0 = rect[0] + rect[2] * 0.22;
            let w = rect[2] * 0.56;
            for row in 0..3 {
                let y = rect[1] + rect[3] * (0.28 + row as f32 * 0.21);
                draw_glass_pill(ctx, [x0, y, 3.0, 3.0], 1.5, color, [0.0; 4], 0.0);
                draw_glass_pill(ctx, [x0 + 5.5, y + 0.5, w - 5.5, 2.0], 1.0, color, [0.0; 4], 0.0);
            }
        }
        WidgetKind::Calculator => {
            // Minimalist calculator bezel: top readout bar + 3x2 keypad dots
            let w = rect[2] * 0.68;
            let h = rect[3] * 0.80;
            let x0 = rect[0] + (rect[2] - w) * 0.5;
            let y0 = rect[1] + (rect[3] - h) * 0.5;
            draw_glass_pill(ctx, [x0, y0, w, h], 3.0, [0.0; 4], color, 1.3);
            draw_glass_pill(
                ctx,
                [x0 + 2.5, y0 + 2.5, w - 5.0, (h * 0.24).max(3.0)],
                1.2,
                color,
                [0.0; 4],
                0.0,
            );
            let cols = 3;
            let rows = 2;
            let dot = 2.4;
            let gx = (w - 5.0 - cols as f32 * dot) / (cols - 1) as f32;
            let gy = (h * 0.44 - rows as f32 * dot) / (rows - 1).max(1) as f32;
            for r in 0..rows {
                for c in 0..cols {
                    let dx = x0 + 2.5 + c as f32 * (dot + gx);
                    let dy = y0 + h * 0.44 + r as f32 * (dot + gy);
                    draw_glass_pill(ctx, [dx, dy, dot, dot], dot * 0.5, color, [0.0; 4], 0.0);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_settings_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    cfg: &MiniGlassConfig,
    monitors: &[MonitorInfo],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    tab: SettingsTab,
    sel_mon: Option<usize>,
    banner: &str,
    autostart: bool,
    cursor_dip: Option<[f32; 2]>,
    dt: f32,
    toggle_anim: &mut HashMap<&'static str, f32>,
    any_anim: &mut bool,
    hits: &mut Vec<HitZone>,
) {
    let pri = tokens.text_primary;
    let sec = tokens.text_secondary;
    let pad = UiTokens::SHADOW_PAD;
    let soft_group = surface_fill(tokens, if tokens.dark { 0.068 } else { 0.072 });
    let card_border = hairline_color(tokens, if tokens.oled_pure { 0.16 } else { 0.12 });
    let row_divider = hairline_color(tokens, 0.085);
    let rail_divider = hairline_color(tokens, 0.12);

    // Subtle sidebar rail backdrop clipped cleanly to the vertical hairline
    let sidebar_w = 216.0;
    unsafe {
        ctx.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: pad,
                top: pad,
                right: pad + sidebar_w,
                bottom: dip_h - pad,
            },
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
    }
    draw_glass_pill(
        ctx,
        [pad, pad, sidebar_w + 26.0, dip_h - pad * 2.0],
        22.0,
        if tokens.oled_pure {
            [1.0, 1.0, 1.0, 0.025]
        } else if tokens.dark {
            [0.0, 0.0, 0.0, 0.16]
        } else {
            [0.08, 0.12, 0.20, 0.045]
        },
        [0.0; 4],
        0.0,
    );
    unsafe {
        ctx.PopAxisAlignedClip();
    }
    draw_hairline_v(ctx, pad + sidebar_w, pad + 2.0, dip_h - pad * 2.0 - 4.0, rail_divider);

    // Brand mark + title in sidebar header
    draw_brand_mark(ctx, [pad + 18.0, pad + 18.0, 24.0, 24.0], accent, tokens.specular);
    draw_text(
        ctx,
        dwrite,
        "MiniGlass",
        [pad + 50.0, pad + 15.0, 144.0, 22.0],
        16.5,
        600,
        pri,
        false,
        false,
    );
    draw_text(
        ctx,
        dwrite,
        "Control Center",
        [pad + 50.0, pad + 35.0, 144.0, 16.0],
        10.5,
        500,
        sec,
        false,
        false,
    );

    // Close button in top-right
    let close_r = [dip_w - pad - 40.0, pad + 16.0, 28.0, 28.0];
    let close_hov = pt_in(cursor_dip, close_r);
    draw_glass_pill(
        ctx,
        close_r,
        9.0,
        surface_fill(tokens, if close_hov { 0.16 } else { 0.08 }),
        hairline_color(tokens, if close_hov { 0.22 } else { 0.12 }),
        0.75,
    );
    draw_close_icon(ctx, d2d_factory, close_r, pri);
    hits.push(HitZone {
        rect: close_r,
        btn: HitBtn::Close,
    });

    // Left Sidebar Tabs with monochrome vector icons
    let tabs = [
        (SettingsTab::Modules, "Modules & Safety"),
        (SettingsTab::Themes, "Themes & Glass"),
        (SettingsTab::Dock, "Dock & Monitors"),
        (SettingsTab::Launcher, "Launcher & Win Key"),
        (SettingsTab::Widgets, "Widgets & Snap"),
        (SettingsTab::WallpaperOled, "Wallpaper & OLED"),
        (SettingsTab::Updates, "Updates & About"),
    ];
    let mut ty = pad + 68.0;
    for (t, label) in tabs {
        let r = [pad + 12.0, ty, sidebar_w - 24.0, 38.0];
        let active = t == tab;
        let hovered = !active && pt_in(cursor_dip, r);
        if active {
            draw_glass_pill(
                ctx,
                r,
                10.0,
                [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.16 }],
                [accent[0], accent[1], accent[2], 0.34],
                0.75,
            );
            draw_glass_pill(
                ctx,
                [r[0] + 4.0, r[1] + 9.0, 3.0, 20.0],
                1.5,
                accent,
                [0.0; 4],
                0.0,
            );
        } else if hovered {
            draw_glass_pill(ctx, r, 10.0, surface_fill(tokens, 0.06), [0.0; 4], 0.0);
        }
        let icon_col = if active {
            if tokens.dark { pri } else { accent }
        } else {
            sec
        };
        draw_tab_icon(
            ctx,
            d2d_factory,
            t,
            [r[0] + 13.0, r[1] + 10.0, 18.0, 18.0],
            icon_col,
        );
        draw_text(
            ctx,
            dwrite,
            label,
            [r[0] + 38.0, r[1] + 10.0, r[2] - 46.0, 18.0],
            12.8,
            if active { 600 } else { 500 },
            if active { pri } else { sec },
            false,
            false,
        );
        hits.push(HitZone {
            rect: r,
            btn: HitBtn::Tab(t),
        });
        ty += 44.0;
    }

    // Installed version at the bottom-left of the sidebar
    let version_y = (dip_h - pad - 30.0).max(ty + 10.0);
    draw_hairline_h(
        ctx,
        pad + 18.0,
        version_y - 10.0,
        sidebar_w - 36.0,
        row_divider,
    );
    draw_text(
        ctx,
        dwrite,
        &sidebar_version_label(),
        [pad + 18.0, version_y, sidebar_w - 36.0, 18.0],
        11.2,
        500,
        sec,
        false,
        false,
    );

    // Content Area
    let cx = pad + sidebar_w + 24.0;
    let cw = dip_w - cx - pad - 22.0;
    let mut cy = pad + 18.0;

    let (tab_title, tab_sub) = match tab {
        SettingsTab::Modules => (
            "Modules & Safety",
            "Toggle desktop surfaces independently with instant rollback",
        ),
        SettingsTab::Themes => (
            "Themes & Glass",
            "Choose a surface preset and adaptive or manual accent color",
        ),
        SettingsTab::Dock => (
            "Dock & Monitors",
            "Per-monitor edge placement, DPI awareness, and visibility behavior",
        ),
        SettingsTab::Launcher => (
            "Launcher & Win Key",
            "Instant Launchpad and Spotlight search with native shortcut safety",
        ),
        SettingsTab::Widgets => (
            "Widgets & Snap",
            "Floating glass desktop widgets with magnetic grid alignment",
        ),
        SettingsTab::WallpaperOled => (
            "Wallpaper & OLED",
            "Animated shader transitions and OLED burn-in protection",
        ),
        SettingsTab::Updates => (
            "Updates & About",
            "Version details, open-source license, and background update policy",
        ),
    };
    draw_text(ctx, dwrite, tab_title, [cx, cy, cw - 44.0, 24.0], 18.5, 600, pri, false, false);
    draw_text(ctx, dwrite, tab_sub, [cx, cy + 25.0, cw - 44.0, 18.0], 11.8, 400, sec, false, false);
    cy += 54.0;

    match tab {
        SettingsTab::Modules => {
            draw_section_label(ctx, dwrite, "Active Desktop Surfaces", cx, cy, cw, sec);
            cy += 22.0;

            let items = [
                ("mod_taskbar", "Hide Native Windows Taskbar", cfg.taskbar.hide_native, HitBtn::ToggleTaskbarHide),
                ("mod_dock", "Floating Multi-Monitor Dock", cfg.dock.enabled, HitBtn::ToggleDock),
                ("mod_launcher", "Fullscreen Launcher & Win-Key Hook", cfg.launcher.enabled, HitBtn::ToggleLauncher),
                ("mod_widgets", "Desktop Glass Widgets", cfg.widgets.enabled, HitBtn::ToggleWidgets),
                ("mod_wallpaper", "Wallpaper Shader Manager", cfg.wallpaper.enabled, HitBtn::ToggleWallpaper),
                ("mod_saver", "OLED Animated Screensaver", cfg.screensaver.enabled, HitBtn::ToggleScreensaver),
            ];
            let row_h = 43.0;
            let group_h = items.len() as f32 * row_h;
            draw_glass_pill(ctx, [cx, cy, cw, group_h], 14.0, soft_group, card_border, 0.75);

            for (idx, (tkey, lbl, on, act)) in items.iter().enumerate() {
                let r = [cx, cy, cw, row_h];
                if pt_in(cursor_dip, r) {
                    draw_glass_pill(
                        ctx,
                        [r[0] + 4.0, r[1] + 3.0, r[2] - 8.0, r[3] - 6.0],
                        10.0,
                        surface_fill(tokens, 0.045),
                        [0.0; 4],
                        0.0,
                    );
                }
                draw_text(
                    ctx,
                    dwrite,
                    lbl,
                    [r[0] + 16.0, r[1] + 12.5, cw - 92.0, 20.0],
                    13.0,
                    500,
                    pri,
                    false,
                    false,
                );
                let sw_rect = [r[0] + cw - 58.0, r[1] + 10.5, 42.0, 22.0];
                let sw_prog = step_toggle(toggle_anim, tkey, *on, dt, any_anim);
                draw_toggle_switch_animated(ctx, sw_rect, sw_prog, accent, tokens);
                if idx + 1 < items.len() {
                    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
                }
                hits.push(HitZone {
                    rect: r,
                    btn: act.clone(),
                });
                cy += row_h;
            }

            cy += 16.0;
            draw_section_label(ctx, dwrite, "Startup & Safety Recovery", cx, cy, cw, sec);
            cy += 22.0;
            let auto_r = [cx, cy, cw, 44.0];
            draw_glass_pill(ctx, auto_r, 14.0, soft_group, card_border, 0.75);
            draw_text(
                ctx,
                dwrite,
                "Start MiniGlass with Windows",
                [auto_r[0] + 16.0, auto_r[1] + 13.0, cw - 92.0, 20.0],
                13.0,
                500,
                pri,
                false,
                false,
            );
            let auto_prog = step_toggle(toggle_anim, "mod_autostart", autostart, dt, any_anim);
            draw_toggle_switch_animated(
                ctx,
                [auto_r[0] + cw - 58.0, auto_r[1] + 11.0, 42.0, 22.0],
                auto_prog,
                accent,
                tokens,
            );
            hits.push(HitZone {
                rect: auto_r,
                btn: HitBtn::ToggleAutostart,
            });
            cy += 56.0;

            let b1 = [cx, cy, (cw - 20.0) * 0.36, 38.0];
            let b2 = [cx + b1[2] + 10.0, cy, (cw - 20.0) * 0.42, 38.0];
            let b3 = [b2[0] + b2[2] + 10.0, cy, (cw - 20.0) * 0.22, 38.0];
            draw_glass_pill(
                ctx,
                b1,
                10.0,
                [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.16 }],
                [accent[0], accent[1], accent[2], 0.36],
                0.8,
            );
            draw_glass_pill(
                ctx,
                b2,
                10.0,
                [0.88, 0.28, 0.34, if tokens.dark { 0.20 } else { 0.14 }],
                [0.92, 0.34, 0.40, 0.36],
                0.8,
            );
            draw_glass_pill(
                ctx,
                b3,
                10.0,
                surface_fill(tokens, 0.08),
                card_border,
                0.8,
            );
            draw_text_centered(ctx, dwrite, "Restore Taskbar", b1, 12.5, 600, pri);
            draw_text_centered(ctx, dwrite, "Restore All Defaults", b2, 12.5, 600, pri);
            draw_text_centered(ctx, dwrite, "Quit", b3, 12.5, 600, pri);
            hits.push(HitZone { rect: b1, btn: HitBtn::RestoreTaskbarNow });
            hits.push(HitZone { rect: b2, btn: HitBtn::RestoreAllDefaults });
            hits.push(HitZone { rect: b3, btn: HitBtn::QuitApp });
        }
        SettingsTab::Themes => {
            draw_section_label(ctx, dwrite, "Visual Preset", cx, cy, cw, sec);
            cy += 22.0;
            let all_themes = ThemeId::all();
            let row_h = 54.0;
            draw_glass_pill(
                ctx,
                [cx, cy, cw, all_themes.len() as f32 * row_h],
                14.0,
                soft_group,
                card_border,
                0.75,
            );

            for (idx, id) in all_themes.iter().enumerate() {
                let r = [cx, cy, cw, row_h];
                let active = cfg.theme == *id;
                if active {
                    draw_glass_pill(
                        ctx,
                        [r[0] + 4.0, r[1] + 4.0, r[2] - 8.0, r[3] - 8.0],
                        10.0,
                        [accent[0], accent[1], accent[2], if tokens.dark { 0.16 } else { 0.12 }],
                        [accent[0], accent[1], accent[2], 0.24],
                        0.75,
                    );
                }
                let t_tok = ThemeTokens::from_preset(*id);
                // Mini material swatch preview card + accent dot
                let sw_box = [r[0] + 14.0, r[1] + 12.0, 38.0, 30.0];
                let sw_fill = if t_tok.oled_pure {
                    [0.01, 0.01, 0.01, 0.98]
                } else if t_tok.dark {
                    [t_tok.tint[0], t_tok.tint[1], t_tok.tint[2], 0.92]
                } else {
                    [0.92, 0.95, 0.99, 0.95]
                };
                draw_glass_pill(
                    ctx,
                    sw_box,
                    8.0,
                    sw_fill,
                    if t_tok.dark {
                        [1.0, 1.0, 1.0, 0.22]
                    } else {
                        [0.10, 0.14, 0.22, 0.24]
                    },
                    0.9,
                );
                draw_glass_pill(
                    ctx,
                    [sw_box[0] + 13.0, sw_box[1] + 9.0, 12.0, 12.0],
                    6.0,
                    t_tok.default_accent,
                    [0.0; 4],
                    0.0,
                );

                let desc = match id {
                    ThemeId::LiquidGlass => "Refractive translucent glass with directional specular rim",
                    ThemeId::FrostedMatte => "Soft diffused blur surface without chromatic refraction",
                    ThemeId::OledPure => "True #000000 canvas with low-luminance anti-burn-in borders",
                    ThemeId::CrystalLight => "Airy high-clarity light glass tuned for bright desktops",
                };
                draw_text(
                    ctx,
                    dwrite,
                    id.display_name(),
                    [r[0] + 64.0, r[1] + 9.5, cw - 110.0, 18.0],
                    13.2,
                    600,
                    pri,
                    false,
                    false,
                );
                draw_text(
                    ctx,
                    dwrite,
                    desc,
                    [r[0] + 64.0, r[1] + 28.0, cw - 110.0, 16.0],
                    11.2,
                    400,
                    sec,
                    false,
                    false,
                );
                draw_checkbox_icon(
                    ctx,
                    d2d_factory,
                    [r[0] + cw - 34.0, r[1] + 18.0, 18.0, 18.0],
                    active,
                    accent,
                    hairline_color(tokens, 0.25),
                );
                if idx + 1 < all_themes.len() {
                    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
                }
                hits.push(HitZone { rect: r, btn: HitBtn::SetTheme(*id) });
                cy += row_h;
            }

            cy += 18.0;
            draw_section_label(ctx, dwrite, "Accent Color Source", cx, cy, cw, sec);
            cy += 22.0;
            let seg_w = (cw - 10.0) * 0.5;
            let m1 = [cx, cy, seg_w, 36.0];
            let m2 = [cx + seg_w + 10.0, cy, seg_w, 36.0];
            let adapt_on = cfg.accent_mode == AccentMode::AdaptiveWallpaper;
            draw_glass_pill(
                ctx,
                m1,
                10.0,
                if adapt_on {
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.24 } else { 0.16 }]
                } else {
                    soft_group
                },
                if adapt_on { [accent[0], accent[1], accent[2], 0.36] } else { card_border },
                0.8,
            );
            draw_glass_pill(
                ctx,
                m2,
                10.0,
                if !adapt_on {
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.24 } else { 0.16 }]
                } else {
                    soft_group
                },
                if !adapt_on { [accent[0], accent[1], accent[2], 0.36] } else { card_border },
                0.8,
            );
            draw_text_centered(ctx, dwrite, "Adaptive Wallpaper", m1, 12.5, 600, pri);
            draw_text_centered(ctx, dwrite, "Manual Accent", m2, 12.5, 600, pri);
            hits.push(HitZone { rect: m1, btn: HitBtn::SetAccentMode(AccentMode::AdaptiveWallpaper) });
            hits.push(HitZone { rect: m2, btn: HitBtn::SetAccentMode(AccentMode::Manual) });
            cy += 48.0;

            let swatches = ["#6BB8FF", "#9C7CFF", "#FF6B9C", "#4ADE80", "#FBBF24", "#F87171"];
            for (i, hex) in swatches.iter().enumerate() {
                let sr = [cx + i as f32 * 46.0, cy, 34.0, 34.0];
                let rgba = miniglass_core::Rgba::from_hex(hex).unwrap().to_array();
                let is_sel = cfg.accent_mode == AccentMode::Manual
                    && cfg.manual_accent_hex.eq_ignore_ascii_case(hex);
                draw_glass_pill(
                    ctx,
                    sr,
                    17.0,
                    rgba,
                    if is_sel { pri } else { hairline_color(tokens, 0.18) },
                    if is_sel { 2.2 } else { 0.8 },
                );
                if is_sel {
                    draw_glass_pill(
                        ctx,
                        [sr[0] + 12.0, sr[1] + 12.0, 10.0, 10.0],
                        5.0,
                        [1.0, 1.0, 1.0, 0.94],
                        [0.0; 4],
                        0.0,
                    );
                }
                hits.push(HitZone { rect: sr, btn: HitBtn::SetManualAccent((*hex).into()) });
            }
            let badge_txt = if adapt_on {
                "Source: Wallpaper Palette".to_string()
            } else {
                format!("Manual: {}", cfg.manual_accent_hex.to_uppercase())
            };
            let badge_r = [cx + cw - 196.0, cy + 3.0, 196.0, 28.0];
            draw_glass_pill(ctx, badge_r, 9.0, soft_group, card_border, 0.75);
            draw_text_centered(ctx, dwrite, &badge_txt, badge_r, 11.5, 600, sec);
        }
        SettingsTab::Dock => {
            draw_section_label(ctx, dwrite, "Display Target", cx, cy, cw, sec);
            cy += 22.0;
            let row_m = 34.0;
            let total_rows = 1 + monitors.len();
            draw_glass_pill(
                ctx,
                [cx, cy, cw, total_rows as f32 * row_m],
                14.0,
                soft_group,
                card_border,
                0.75,
            );

            // Global "All Monitors" row
            let all_r = [cx, cy, cw, row_m];
            let all_sel = sel_mon.is_none();
            if all_sel {
                draw_glass_pill(
                    ctx,
                    [all_r[0] + 4.0, all_r[1] + 3.0, all_r[2] - 8.0, all_r[3] - 6.0],
                    9.0,
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.18 } else { 0.12 }],
                    [accent[0], accent[1], accent[2], 0.28],
                    0.75,
                );
            } else if pt_in(cursor_dip, all_r) {
                draw_glass_pill(
                    ctx,
                    [all_r[0] + 4.0, all_r[1] + 3.0, all_r[2] - 8.0, all_r[3] - 6.0],
                    9.0,
                    surface_fill(tokens, 0.045),
                    [0.0; 4],
                    0.0,
                );
            }
            draw_widget_icon(
                ctx,
                [all_r[0] + 14.0, all_r[1] + 8.0, 18.0, 18.0],
                if all_sel { accent } else { sec },
            );
            let all_desc = format!(
                "All Monitors  —  Apply changes across {} displays",
                monitors.len().max(1)
            );
            draw_text(
                ctx,
                dwrite,
                &all_desc,
                [all_r[0] + 42.0, all_r[1] + 8.0, cw - 126.0, 18.0],
                12.5,
                if all_sel { 600 } else { 500 },
                pri,
                false,
                false,
            );
            let gp = [all_r[0] + cw - 78.0, all_r[1] + 6.0, 64.0, 22.0];
            draw_glass_pill(
                ctx,
                gp,
                7.0,
                [accent[0], accent[1], accent[2], if tokens.dark { 0.20 } else { 0.14 }],
                [accent[0], accent[1], accent[2], 0.32],
                0.75,
            );
            draw_text_centered(ctx, dwrite, "Global", gp, 10.6, 600, pri);
            if !monitors.is_empty() {
                draw_hairline_h(ctx, cx + 16.0, cy + row_m, cw - 32.0, row_divider);
            }
            hits.push(HitZone {
                rect: all_r,
                btn: HitBtn::SelectAllMonitors,
            });
            cy += row_m;

            for (i, m) in monitors.iter().enumerate() {
                let r = [cx, cy, cw, row_m];
                let sel = sel_mon == Some(i);
                if sel {
                    draw_glass_pill(
                        ctx,
                        [r[0] + 4.0, r[1] + 3.0, r[2] - 8.0, r[3] - 6.0],
                        9.0,
                        [accent[0], accent[1], accent[2], if tokens.dark { 0.18 } else { 0.12 }],
                        [accent[0], accent[1], accent[2], 0.28],
                        0.75,
                    );
                } else if pt_in(cursor_dip, r) {
                    draw_glass_pill(
                        ctx,
                        [r[0] + 4.0, r[1] + 3.0, r[2] - 8.0, r[3] - 6.0],
                        9.0,
                        surface_fill(tokens, 0.045),
                        [0.0; 4],
                        0.0,
                    );
                }
                draw_monitor_icon(
                    ctx,
                    [r[0] + 14.0, r[1] + 8.0, 18.0, 18.0],
                    m.is_portrait,
                    if sel { accent } else { sec },
                );
                let orient = if m.is_portrait { "Portrait" } else { "Landscape" };
                let desc = format!(
                    "{}  —  {}x{} @ {}Hz  ({:.0}% · {})",
                    m.id,
                    m.width,
                    m.height,
                    m.refresh_hz,
                    m.scale_factor * 100.0,
                    orient,
                );
                let badge_reserve = if m.is_primary { 90.0 } else { 20.0 };
                draw_text(
                    ctx,
                    dwrite,
                    &desc,
                    [r[0] + 42.0, r[1] + 8.0, cw - 42.0 - badge_reserve, 18.0],
                    12.5,
                    if sel { 600 } else { 500 },
                    pri,
                    false,
                    false,
                );
                if m.is_primary {
                    let pr = [r[0] + cw - 78.0, r[1] + 6.0, 64.0, 22.0];
                    draw_glass_pill(
                        ctx,
                        pr,
                        7.0,
                        [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.14 }],
                        [accent[0], accent[1], accent[2], 0.34],
                        0.75,
                    );
                    draw_text_centered(ctx, dwrite, "Primary", pr, 10.6, 600, pri);
                }
                if i + 1 < monitors.len() {
                    draw_hairline_h(ctx, cx + 16.0, cy + row_m, cw - 32.0, row_divider);
                }
                hits.push(HitZone {
                    rect: r,
                    btn: HitBtn::SelectMonitor(i),
                });
                cy += row_m;
            }

            let target_title = if let Some(idx) = sel_mon {
                monitors
                    .get(idx)
                    .map(|m| format!("Dock Configuration — {}", m.id))
                    .unwrap_or_else(|| "Dock Configuration".into())
            } else {
                "Dock Configuration — All Monitors".into()
            };
            cy += 14.0;
            draw_section_label(ctx, dwrite, &target_title, cx, cy, cw, sec);
            cy += 22.0;

            let (dock_on, pos_opt, vis_opt, enable_lbl) = if let Some(idx) = sel_mon {
                if let Some(m) = monitors.get(idx) {
                    let mc = cfg.dock.config_for_monitor(&m.id);
                    (
                        mc.enabled,
                        Some(mc.position),
                        Some(mc.visibility),
                        format!("Dock Enabled on {}", m.id),
                    )
                } else {
                    (
                        cfg.dock.default_monitor.enabled,
                        Some(cfg.dock.default_monitor.position),
                        Some(cfg.dock.default_monitor.visibility),
                        "Dock Enabled".into(),
                    )
                }
            } else {
                let all_on = if monitors.is_empty() {
                    cfg.dock.default_monitor.enabled
                } else {
                    monitors
                        .iter()
                        .all(|m| cfg.dock.config_for_monitor(&m.id).enabled)
                };
                (
                    all_on,
                    consensus_position(cfg, monitors),
                    consensus_visibility(cfg, monitors),
                    "Dock Enabled (All Monitors)".into(),
                )
            };

            let pos_label = match pos_opt {
                Some(DockPosition::Bottom) => "Bottom",
                Some(DockPosition::Top) => "Top",
                Some(DockPosition::Left) => "Left",
                Some(DockPosition::Right) => "Right",
                None => "Mixed",
            };
            let vis_label = match vis_opt {
                Some(DockVisibilityMode::ReserveWorkArea) => "Reserve Space (No Overlap)",
                Some(DockVisibilityMode::AlwaysOnTop) => "Float Above Windows",
                Some(DockVisibilityMode::AutoHide) => "Auto-Hide",
                None => "Mixed",
            };

            let row_h = 40.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 5.0], 14.0, soft_group, card_border, 0.75);

            let r1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, &enable_lbl, [r1[0] + 16.0, r1[1] + 11.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let mon_prog = step_toggle(toggle_anim, "dock_mon_enabled", dock_on, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r1[0] + cw - 58.0, r1[1] + 9.0, 42.0, 22.0], mon_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: r1, btn: HitBtn::ToggleMonitorDock });
            cy += row_h;

            let r2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Dock Edge Position", [r2[0] + 16.0, r2[1] + 11.0, cw * 0.48, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, r2, pos_label, tokens, accent, true);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: r2, btn: HitBtn::CycleDockPos });
            cy += row_h;

            let r3 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Visibility Mode", [r3[0] + 16.0, r3[1] + 11.0, cw * 0.44, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, r3, vis_label, tokens, accent, true);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: r3, btn: HitBtn::CycleDockVisibility });
            cy += row_h;

            let r4 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "24-Hour Clock Format", [r4[0] + 16.0, r4[1] + 11.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let clk_prog = step_toggle(toggle_anim, "dock_clock_24h", cfg.dock.clock_24h, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r4[0] + cw - 58.0, r4[1] + 9.0, 42.0, 22.0], clk_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: r4, btn: HitBtn::ToggleDockClock24h });
            cy += row_h;

            let r5 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Windows Taskbar Apps", [r5[0] + 16.0, r5[1] + 11.0, cw * 0.50, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, r5, "Import Pinned", tokens, accent, true);
            hits.push(HitZone { rect: r5, btn: HitBtn::ImportPinnedApps });
        }
        SettingsTab::Launcher => {
            draw_section_label(ctx, dwrite, "Activation & Display", cx, cy, cw, sec);
            cy += 22.0;

            let row_h = 46.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 3.0], 14.0, soft_group, card_border, 0.75);

            let hotkey_label = match cfg.launcher.hotkey_mode {
                miniglass_core::config::LauncherHotkeyMode::WinKeySolo => "Win Key (Solo)",
                miniglass_core::config::LauncherHotkeyMode::AltSpace => "Alt + Space",
                miniglass_core::config::LauncherHotkeyMode::Both => "Win Key + Alt + Space",
            };
            let r1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Activation Hotkey", [r1[0] + 16.0, r1[1] + 14.0, cw * 0.46, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, r1, hotkey_label, tokens, accent, true);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: r1, btn: HitBtn::CycleHotkeyMode });
            cy += row_h;

            let r2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Open on Cursor Monitor", [r2[0] + 16.0, r2[1] + 14.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let cur_mon_prog = step_toggle(toggle_anim, "launch_cursor_mon", cfg.launcher.open_on_cursor_monitor, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r2[0] + cw - 58.0, r2[1] + 12.0, 42.0, 22.0], cur_mon_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: r2, btn: HitBtn::ToggleCursorMonitor });
            cy += row_h;

            let r3 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Launchpad Tile Grid", [r3[0] + 16.0, r3[1] + 14.0, cw * 0.50, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(
                ctx,
                dwrite,
                r3,
                &format!("{} Columns x {} Rows", cfg.launcher.columns, cfg.launcher.rows),
                tokens,
                accent,
                false,
            );
            cy += row_h + 18.0;

            draw_section_label(ctx, dwrite, "Windows Shortcut Pass-Through", cx, cy, cw, sec);
            cy += 22.0;
            let info_r = [cx, cy, cw, 114.0];
            draw_glass_pill(ctx, info_r, 14.0, soft_group, card_border, 0.75);
            draw_text(
                ctx,
                dwrite,
                "Only a standalone Win key press and release toggles Launchpad. System shortcuts pass straight through to Windows untouched:",
                [info_r[0] + 16.0, info_r[1] + 14.0, cw - 32.0, 40.0],
                12.2,
                400,
                sec,
                false,
                true,
            );

            let keycaps = ["Win + E", "Win + R", "Win + Shift + S", "Win + L", "Win + Tab", "Win + 1..9"];
            let mut kx = info_r[0] + 16.0;
            let ky = info_r[1] + 68.0;
            for cap in keycaps {
                let kw = cap.len() as f32 * 6.8 + 18.0;
                if kx + kw > info_r[0] + cw - 12.0 {
                    break;
                }
                let kr = [kx, ky, kw, 26.0];
                draw_glass_pill(ctx, kr, 7.0, surface_fill(tokens, 0.08), card_border, 0.75);
                draw_text_centered(ctx, dwrite, cap, kr, 11.0, 600, pri);
                kx += kw + 8.0;
            }
        }
        SettingsTab::Widgets => {
            draw_section_label(ctx, dwrite, "Layout & Grid", cx, cy, cw, sec);
            cy += 22.0;

            let row_h = 44.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 3.0], 14.0, soft_group, card_border, 0.75);

            let r1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Edit Widgets Mode (Drag & Resize)", [r1[0] + 16.0, r1[1] + 13.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let w_edit_prog = step_toggle(toggle_anim, "w_edit", cfg.widgets.edit_mode, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r1[0] + cw - 58.0, r1[1] + 11.0, 42.0, 22.0], w_edit_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: r1, btn: HitBtn::ToggleWidgetEdit });
            cy += row_h;

            let r2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Snap to Grid", [r2[0] + 16.0, r2[1] + 13.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let w_snap_prog = step_toggle(toggle_anim, "w_snap", cfg.widgets.snap_enabled, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r2[0] + cw - 58.0, r2[1] + 11.0, 42.0, 22.0], w_snap_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: r2, btn: HitBtn::ToggleWidgetSnap });
            cy += row_h;

            let r3 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Grid Snap Size", [r3[0] + 16.0, r3[1] + 13.0, cw * 0.5, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, r3, &format!("{} px", cfg.widgets.grid_size), tokens, accent, true);
            hits.push(HitZone { rect: r3, btn: HitBtn::CycleGridSize });
            cy += row_h + 18.0;

            draw_section_label(ctx, dwrite, "Add Widget to Desktop", cx, cy, cw * 0.6, sec);
            let active_cnt = cfg.widgets.instances.iter().filter(|w| w.visible).count();
            draw_text(
                ctx,
                dwrite,
                &format!("{active_cnt} active"),
                [cx + cw * 0.6, cy, cw * 0.4 - 4.0, 18.0],
                11.5,
                600,
                accent,
                true,
                false,
            );
            cy += 22.0;

            let kinds = [
                WidgetKind::MediaPlayer,
                WidgetKind::ClockCalendar,
                WidgetKind::TodoNotes,
                WidgetKind::Calculator,
                WidgetKind::AlarmStopwatch,
                WidgetKind::SystemMonitor,
            ];
            let bw = (cw - 12.0) * 0.5;
            for (i, k) in kinds.iter().enumerate() {
                let col = i % 2;
                let row = i / 2;
                let r = [cx + col as f32 * (bw + 12.0), cy + row as f32 * 58.0, bw, 48.0];
                draw_glass_pill(ctx, r, 12.0, soft_group, card_border, 0.75);
                let icon_box = [r[0] + 10.0, r[1] + 10.0, 28.0, 28.0];
                draw_glass_pill(
                    ctx,
                    icon_box,
                    8.0,
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.18 } else { 0.14 }],
                    [accent[0], accent[1], accent[2], 0.28],
                    0.75,
                );
                draw_widget_kind_icon(
                    ctx,
                    d2d_factory,
                    *k,
                    [icon_box[0] + 4.0, icon_box[1] + 4.0, 20.0, 20.0],
                    if tokens.dark { pri } else { accent },
                );
                draw_text(
                    ctx,
                    dwrite,
                    k.display_name(),
                    [icon_box[0] + 38.0, r[1] + 15.0, r[2] - 102.0, 18.0],
                    12.6,
                    600,
                    pri,
                    false,
                    false,
                );
                let add_pill = [r[0] + r[2] - 54.0, r[1] + 12.0, 44.0, 24.0];
                draw_glass_pill(
                    ctx,
                    add_pill,
                    7.0,
                    [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.15 }],
                    [accent[0], accent[1], accent[2], 0.32],
                    0.75,
                );
                draw_text_centered(ctx, dwrite, "+ Add", add_pill, 11.2, 600, pri);
                hits.push(HitZone { rect: r, btn: HitBtn::AddWidget(*k) });
            }
        }
        SettingsTab::WallpaperOled => {
            draw_section_label(ctx, dwrite, "Wallpaper Manager", cx, cy, cw, sec);
            cy += 22.0;

            let folder_lbl = if cfg.wallpaper.folder_path.is_empty() {
                "Choose Folder...".to_string()
            } else {
                cfg.wallpaper.folder_path.clone()
            };
            let trans_lbl = match cfg.wallpaper.transition {
                WallpaperTransition::Fade => "Crossfade",
                WallpaperTransition::LiquidRipple => "Liquid Ripple",
                WallpaperTransition::InkContagion => "Ink Contagion",
                WallpaperTransition::RadialWipe => "Radial Wipe",
            };
            let row_h = 44.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 3.0], 14.0, soft_group, card_border, 0.75);

            let w1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Wallpaper Folder", [w1[0] + 16.0, w1[1] + 13.0, cw * 0.42, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, w1, &folder_lbl, tokens, accent, cfg.wallpaper.folder_path.is_empty());
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: w1, btn: HitBtn::PickWallpaperFolder });
            cy += row_h;

            let w2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Advance to Next Wallpaper", [w2[0] + 16.0, w2[1] + 13.0, cw * 0.56, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, w2, "Next Wallpaper", tokens, accent, true);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: w2, btn: HitBtn::NextWallpaper });
            cy += row_h;

            let w3 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Shader Transition", [w3[0] + 16.0, w3[1] + 13.0, cw * 0.48, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, w3, trans_lbl, tokens, accent, true);
            hits.push(HitZone { rect: w3, btn: HitBtn::CycleTransition });
            cy += row_h + 16.0;

            draw_section_label(ctx, dwrite, "OLED Screensaver & Burn-In Protection", cx, cy, cw, sec);
            cy += 22.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 4.0], 14.0, soft_group, card_border, 0.75);

            let s1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "OLED Pixel-Shift Orbit", [s1[0] + 16.0, s1[1] + 13.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let ss_prog = step_toggle(toggle_anim, "ss_pixel_shift", cfg.screensaver.oled_pixel_shift, dt, any_anim);
            draw_toggle_switch_animated(ctx, [s1[0] + cw - 58.0, s1[1] + 11.0, 42.0, 22.0], ss_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: s1, btn: HitBtn::TogglePixelShift });
            cy += row_h;

            let timeout_min = cfg.screensaver.idle_timeout_seconds / 60;
            let timeout_lbl = if timeout_min >= 1 {
                format!("{timeout_min} min")
            } else {
                format!("{} sec", cfg.screensaver.idle_timeout_seconds)
            };
            let s2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Idle Activation Timeout", [s2[0] + 16.0, s2[1] + 13.0, cw * 0.56, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, s2, &timeout_lbl, tokens, accent, false);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: s2, btn: HitBtn::CycleSaverTimeout });
            cy += row_h;

            let s3 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Peak OLED Luminance", [s3[0] + 16.0, s3[1] + 13.0, cw * 0.56, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(
                ctx,
                dwrite,
                s3,
                &format!("{:.0}%", cfg.screensaver.max_brightness * 100.0),
                tokens,
                accent,
                false,
            );
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: s3, btn: HitBtn::CycleSaverBrightness });
            cy += row_h;

            let s4 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "OLED Animated Screensaver", [s4[0] + 16.0, s4[1] + 13.0, cw * 0.56, 20.0], 13.0, 500, pri, false, false);
            draw_value_pill(ctx, dwrite, s4, "Preview Now", tokens, accent, true);
            hits.push(HitZone { rect: s4, btn: HitBtn::PreviewScreensaver });
        }
        SettingsTab::Updates => {
            let mode = if miniglass_updater::is_portable_mode() {
                "Portable ZIP"
            } else {
                "Installed (MSI)"
            };
            let hero_r = [cx, cy, cw, 86.0];
            draw_glass_pill(ctx, hero_r, 14.0, soft_group, card_border, 0.75);
            draw_brand_mark(
                ctx,
                [hero_r[0] + 18.0, hero_r[1] + 23.0, 40.0, 40.0],
                accent,
                tokens.specular,
            );
            draw_text(
                ctx,
                dwrite,
                &format!("MiniGlass Desktop  v{}", env!("CARGO_PKG_VERSION")),
                [hero_r[0] + 72.0, hero_r[1] + 18.0, cw - 92.0, 22.0],
                15.5,
                600,
                pri,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                &format!("Distribution: {mode}  ·  License: GNU GPL-3.0"),
                [hero_r[0] + 72.0, hero_r[1] + 42.0, cw - 92.0, 18.0],
                12.0,
                500,
                sec,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                "Repository: github.com/jorjanion/MiniGlass",
                [hero_r[0] + 72.0, hero_r[1] + 60.0, cw - 92.0, 16.0],
                11.2,
                400,
                sec,
                false,
                false,
            );
            cy += 104.0;

            draw_section_label(ctx, dwrite, "Background Updates", cx, cy, cw, sec);
            cy += 22.0;

            let row_h = 46.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 2.0], 14.0, soft_group, card_border, 0.75);

            let r1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Silent Auto-Update", [r1[0] + 16.0, r1[1] + 14.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let upd_prog = step_toggle(toggle_anim, "upd_enabled", cfg.updater.enabled, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r1[0] + cw - 58.0, r1[1] + 12.0, 42.0, 22.0], upd_prog, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: r1, btn: HitBtn::ToggleUpdater });
            cy += row_h;

            let r2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Defer Restarts in Fullscreen Games", [r2[0] + 16.0, r2[1] + 14.0, cw - 92.0, 20.0], 13.0, 500, pri, false, false);
            let def_prog = step_toggle(toggle_anim, "upd_defer", cfg.updater.defer_in_fullscreen, dt, any_anim);
            draw_toggle_switch_animated(ctx, [r2[0] + cw - 58.0, r2[1] + 12.0, 42.0, 22.0], def_prog, accent, tokens);
            hits.push(HitZone { rect: r2, btn: HitBtn::ToggleDeferFullscreen });
            cy += row_h + 18.0;

            let btn_r = [cx, cy, 212.0, 38.0];
            draw_glass_pill(
                ctx,
                btn_r,
                10.0,
                [accent[0], accent[1], accent[2], if tokens.dark { 0.24 } else { 0.16 }],
                [accent[0], accent[1], accent[2], 0.36],
                0.8,
            );
            draw_text_centered(ctx, dwrite, "Check for Updates Now", btn_r, 12.8, 600, pri);
            hits.push(HitZone { rect: btn_r, btn: HitBtn::CheckUpdatesNow });

            let status_txt = if banner.is_empty() {
                "Updates pause automatically while fullscreen apps run"
            } else {
                banner
            };
            draw_text(
                ctx,
                dwrite,
                status_txt,
                [btn_r[0] + btn_r[2] + 14.0, btn_r[1] + 10.0, cw - btn_r[2] - 14.0, 18.0],
                11.8,
                500,
                sec,
                false,
                false,
            );
        }
    }

    if !banner.is_empty() && tab != SettingsTab::Updates {
        draw_text(ctx, dwrite, banner, [cx, dip_h - pad - 28.0, cw, 20.0], 12.0, 500, accent, false, false);
    }
}

fn browse_for_folder(owner: HWND) -> Option<String> {
    unsafe {
        let bi = BROWSEINFOW {
            hwndOwner: owner,
            lpszTitle: w!("Select Wallpaper Folder for MiniGlass"),
            ulFlags: 0x0041, // BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE
            ..Default::default()
        };
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() {
            return None;
        }
        let mut buf = [0u16; 260];
        let ok = SHGetPathFromIDListW(pidl, &mut buf).as_bool();
        windows::Win32::System::Com::CoTaskMemFree(Some(pidl as *const _));
        if ok {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..len]))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;

    #[test]
    fn settings_drag_release_clears_state_and_stays_visible() {
        let dev = RenderDevice::new().expect("render device");
        let mut win = SettingsWindow::new(dev);
        let monitors = vec![MonitorInfo {
            id: "mon0".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1040,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        }];
        let mut cfg = MiniGlassConfig::default();

        win.open(&monitors).expect("open settings");
        let hwnd = win.surface.as_ref().expect("surface").hwnd;
        assert!(unsafe { IsWindowVisible(hwnd).as_bool() });

        // Simulate titlebar press and drag release
        win.handle_mouse(WM_LBUTTONDOWN, 120, 24, &mut cfg, &monitors);
        assert!(win.dragging);

        // Simulate window moved before mouse-up
        win.win_pos[0] += 40;
        win.win_pos[1] += 20;
        win.handle_mouse(WM_LBUTTONUP, 160, 44, &mut cfg, &monitors);
        assert!(!win.dragging);
        assert!(
            unsafe { IsWindowVisible(hwnd).as_bool() },
            "settings window must remain visible on drag release"
        );

        // Subsequent WM_CAPTURECHANGED must be a no-op once dragging is false
        win.handle_mouse(WM_CAPTURECHANGED, 0, 0, &mut cfg, &monitors);
        assert!(!win.dragging);
        assert!(unsafe { IsWindowVisible(hwnd).as_bool() });

        win.close();
        assert!(!win.is_open());
    }

    #[test]
    fn sidebar_version_label_uses_pkg_version_and_snapshot_renders() {
        assert_eq!(
            sidebar_version_label(),
            format!("v{}", env!("CARGO_PKG_VERSION"))
        );
        let dev = RenderDevice::new().expect("render device");
        let cfg = MiniGlassConfig::default();
        let tokens = ThemeTokens::from_preset(cfg.theme);
        let bgra = SettingsWindow::render_snapshot(
            &dev,
            860,
            580,
            1.0,
            &cfg,
            &[],
            &tokens,
            [0.35, 0.65, 1.0, 1.0],
            SettingsTab::Modules,
            None,
        )
        .expect("render settings snapshot");
        assert_eq!(bgra.len(), 860 * 580 * 4);
    }
}
