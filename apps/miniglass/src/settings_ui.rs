use anyhow::Result;
use std::sync::Arc;
use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{BROWSEINFOW, SHBrowseForFolderW, SHGetPathFromIDListW};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, SetForegroundWindow, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE,
};

use miniglass_core::{
    autostart::{is_autostart_enabled, set_autostart},
    cursor_monitor, AccentMode, DockPosition, DockVisibilityMode, MiniGlassConfig, MonitorInfo,
    ThemeId, ThemeTokens, WallpaperTransition, WidgetInstanceConfig, WidgetKind,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    draw_glass_pill, draw_text, draw_text_centered, CompositionSurface, RenderDevice,
    WindowPlacement,
};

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
    SelectMonitor(usize),
    CycleDockPos,
    CycleDockVisibility,
    ToggleMonitorDock,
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
    selected_monitor_idx: usize,
    hits: Vec<HitZone>,
    dragging: bool,
    drag_start_cursor: [i32; 2],
    drag_start_win: [i32; 2],
    win_pos: [i32; 2],
    scale: f32,
    pub status_banner: String,
}

impl SettingsWindow {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        Self {
            device,
            surface: None,
            is_open: false,
            tab: SettingsTab::Modules,
            selected_monitor_idx: 0,
            hits: Vec::new(),
            dragging: false,
            drag_start_cursor: [0, 0],
            drag_start_win: [120, 80],
            win_pos: [120, 80],
            scale: 1.0,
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
            self.win_pos = [m.x + (m.width - w) / 2, m.y + (m.height - h) / 2];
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
        self.is_open = true;
        Ok(())
    }

    pub fn close(&mut self) {
        self.is_open = false;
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
            self.win_pos[0] = self.drag_start_win[0] + (pt.x - self.drag_start_cursor[0]);
            self.win_pos[1] = self.drag_start_win[1] + (pt.y - self.drag_start_cursor[1]);
            if let Some(s) = &mut self.surface {
                let w = s.width as i32;
                let h = s.height as i32;
                let _ = s.set_bounds(self.win_pos[0], self.win_pos[1], w, h, self.scale);
            }
        } else if msg == WM_LBUTTONUP || msg == WM_CAPTURECHANGED {
            if self.dragging {
                if msg == WM_LBUTTONUP {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                if let Some(s) = &mut self.surface {
                    s.refresh_backdrop_blur(2);
                }
            }
            self.dragging = false;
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
                let cur = is_autostart_enabled();
                if let Ok(exe) = std::env::current_exe() {
                    let _ = set_autostart(!cur, &exe.to_string_lossy());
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
            HitBtn::SelectMonitor(idx) => {
                self.selected_monitor_idx = idx;
                SettingsEvent::None
            }
            HitBtn::CycleDockPos => {
                if let Some(m) = monitors.get(self.selected_monitor_idx) {
                    let entry = cfg
                        .dock
                        .per_monitor
                        .entry(m.id.clone())
                        .or_insert_with(|| cfg.dock.default_monitor.clone());
                    entry.position = match entry.position {
                        DockPosition::Bottom => DockPosition::Left,
                        DockPosition::Left => DockPosition::Top,
                        DockPosition::Top => DockPosition::Right,
                        DockPosition::Right => DockPosition::Bottom,
                    };
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::CycleDockVisibility => {
                if let Some(m) = monitors.get(self.selected_monitor_idx) {
                    let entry = cfg
                        .dock
                        .per_monitor
                        .entry(m.id.clone())
                        .or_insert_with(|| cfg.dock.default_monitor.clone());
                    entry.visibility = match entry.visibility {
                        DockVisibilityMode::AlwaysOnTop => DockVisibilityMode::ReserveWorkArea,
                        DockVisibilityMode::ReserveWorkArea => DockVisibilityMode::AutoHide,
                        DockVisibilityMode::AutoHide => DockVisibilityMode::AlwaysOnTop,
                    };
                }
                SettingsEvent::ConfigChanged
            }
            HitBtn::ToggleMonitorDock => {
                if let Some(m) = monitors.get(self.selected_monitor_idx) {
                    let entry = cfg
                        .dock
                        .per_monitor
                        .entry(m.id.clone())
                        .or_insert_with(|| cfg.dock.default_monitor.clone());
                    entry.enabled = !entry.enabled;
                }
                SettingsEvent::ConfigChanged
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
                let id = format!("w-{}", cfg.widgets.instances.len() + 1);
                cfg.widgets.instances.push(WidgetInstanceConfig {
                    id,
                    kind,
                    monitor_id: monitors.first().map(|m| m.id.clone()).unwrap_or_default(),
                    x: 80 + (cfg.widgets.instances.len() as i32 * 24),
                    y: 80 + (cfg.widgets.instances.len() as i32 * 24),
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
    ) -> Result<()> {
        if !self.is_open {
            return Ok(());
        }
        let Some(surf) = &mut self.surface else {
            return Ok(());
        };
        let sw = surf.width as f32;
        let sh = surf.height as f32;
        let pad = 10.0 * self.scale;

        let glass = make_glass_uniforms_from_theme(
            tokens,
            accent,
            sw,
            sh,
            [pad, pad, (sw - pad * 2.0).max(16.0), (sh - pad * 2.0).max(16.0)],
            22.0 * self.scale,
            time_sec,
            0.15,
            [sw * 0.3, sh * 0.2],
        );

        let dwrite = surf.device.dwrite_factory.clone();
        let tab = self.tab;
        let sel_mon = self.selected_monitor_idx;
        let banner = self.status_banner.clone();
        let hits = &mut self.hits;
        hits.clear();

        surf.render_frame(&[glass], |ctx, dip_w, dip_h| {
            let pri = tokens.text_primary;
            let sec = tokens.text_secondary;

            // Header
            draw_text(ctx, &dwrite, "✦  MiniGlass Control Center", [26.0, 18.0, 420.0, 28.0], 18.0, 600, pri, false, false);
            let close_r = [dip_w - 48.0, 16.0, 30.0, 30.0];
            draw_glass_pill(ctx, close_r, 10.0, [1.0, 1.0, 1.0, 0.08], [1.0, 1.0, 1.0, 0.16], 1.0);
            draw_text_centered(ctx, &dwrite, "✕", close_r, 13.0, 600, pri);
            hits.push(HitZone { rect: close_r, btn: HitBtn::Close });

            // Left Sidebar Tabs
            let tabs = [
                (SettingsTab::Modules, "Modules & Safety"),
                (SettingsTab::Themes, "Themes & Glass"),
                (SettingsTab::Dock, "Dock & Monitors"),
                (SettingsTab::Launcher, "Launcher & Win Key"),
                (SettingsTab::Widgets, "Widgets & Snap"),
                (SettingsTab::WallpaperOled, "Wallpaper & OLED"),
                (SettingsTab::Updates, "Updates & About"),
            ];
            let mut ty = 64.0;
            for (t, label) in tabs {
                let r = [20.0, ty, 196.0, 38.0];
                let active = t == tab;
                draw_glass_pill(
                    ctx,
                    r,
                    12.0,
                    if active { [accent[0], accent[1], accent[2], 0.24] } else { [1.0, 1.0, 1.0, 0.04] },
                    if active { accent } else { [1.0, 1.0, 1.0, 0.08] },
                    1.0,
                );
                draw_text(ctx, &dwrite, label, [r[0] + 14.0, r[1] + 10.0, r[2] - 24.0, 20.0], 13.0, if active { 600 } else { 500 }, pri, false, false);
                hits.push(HitZone { rect: r, btn: HitBtn::Tab(t) });
                ty += 46.0;
            }

            // Content Area
            let cx = 236.0;
            let cw = dip_w - cx - 26.0;
            let mut cy = 64.0;

            match tab {
                SettingsTab::Modules => {
                    let autostart = is_autostart_enabled();
                    let items = [
                        ("Hide Native Windows Taskbar", cfg.taskbar.hide_native, HitBtn::ToggleTaskbarHide),
                        ("Floating Multi-Monitor Dock", cfg.dock.enabled, HitBtn::ToggleDock),
                        ("Fullscreen Launcher & Win-Key Hook", cfg.launcher.enabled, HitBtn::ToggleLauncher),
                        ("Desktop Glass Widgets", cfg.widgets.enabled, HitBtn::ToggleWidgets),
                        ("Wallpaper Shader Manager", cfg.wallpaper.enabled, HitBtn::ToggleWallpaper),
                        ("OLED Animated Screensaver", cfg.screensaver.enabled, HitBtn::ToggleScreensaver),
                        ("Start MiniGlass with Windows", autostart, HitBtn::ToggleAutostart),
                    ];
                    for (lbl, on, act) in items {
                        let r = [cx, cy, cw, 44.0];
                        draw_glass_pill(ctx, r, 13.0, [1.0, 1.0, 1.0, 0.06], [1.0, 1.0, 1.0, 0.14], 1.0);
                        draw_text(ctx, &dwrite, lbl, [r[0] + 16.0, r[1] + 13.0, cw - 120.0, 20.0], 13.5, 500, pri, false, false);
                        let badge = [r[0] + cw - 82.0, r[1] + 9.0, 68.0, 26.0];
                        draw_glass_pill(ctx, badge, 9.0, if on { [accent[0], accent[1], accent[2], 0.32] } else { [1.0, 1.0, 1.0, 0.08] }, accent, if on { 1.0 } else { 0.0 });
                        draw_text_centered(ctx, &dwrite, if on { "ON" } else { "OFF" }, badge, 11.5, 600, pri);
                        hits.push(HitZone { rect: r, btn: act });
                        cy += 52.0;
                    }

                    let b1 = [cx, cy + 8.0, (cw - 24.0) * 0.36, 42.0];
                    let b2 = [cx + b1[2] + 12.0, cy + 8.0, (cw - 24.0) * 0.42, 42.0];
                    let b3 = [b2[0] + b2[2] + 12.0, cy + 8.0, (cw - 24.0) * 0.22, 42.0];
                    draw_glass_pill(ctx, b1, 12.0, [accent[0], accent[1], accent[2], 0.22], accent, 1.0);
                    draw_glass_pill(ctx, b2, 12.0, [0.88, 0.28, 0.34, 0.20], [0.95, 0.4, 0.45, 0.55], 1.0);
                    draw_glass_pill(ctx, b3, 12.0, [1.0, 1.0, 1.0, 0.08], [1.0, 1.0, 1.0, 0.22], 1.0);
                    draw_text_centered(ctx, &dwrite, "Restore Taskbar", b1, 12.5, 600, pri);
                    draw_text_centered(ctx, &dwrite, "Restore All Defaults", b2, 12.5, 600, pri);
                    draw_text_centered(ctx, &dwrite, "Quit", b3, 12.5, 600, pri);
                    hits.push(HitZone { rect: b1, btn: HitBtn::RestoreTaskbarNow });
                    hits.push(HitZone { rect: b2, btn: HitBtn::RestoreAllDefaults });
                    hits.push(HitZone { rect: b3, btn: HitBtn::QuitApp });
                }
                SettingsTab::Themes => {
                    draw_text(ctx, &dwrite, "Visual Preset", [cx, cy, cw, 22.0], 14.0, 600, sec, false, false);
                    cy += 30.0;
                    for id in ThemeId::all() {
                        let r = [cx, cy, cw, 52.0];
                        let active = cfg.theme == id;
                        draw_glass_pill(ctx, r, 14.0, if active { [accent[0], accent[1], accent[2], 0.22] } else { [1.0, 1.0, 1.0, 0.06] }, if active { accent } else { [1.0, 1.0, 1.0, 0.14] }, 1.1);
                        draw_text(ctx, &dwrite, id.display_name(), [r[0] + 16.0, r[1] + 16.0, cw - 32.0, 22.0], 14.5, 600, pri, false, false);
                        hits.push(HitZone { rect: r, btn: HitBtn::SetTheme(id) });
                        cy += 60.0;
                    }
                    cy += 10.0;
                    draw_text(ctx, &dwrite, "Accent Source & Swatches", [cx, cy, cw, 22.0], 14.0, 600, sec, false, false);
                    cy += 30.0;
                    let m1 = [cx, cy, 210.0, 38.0];
                    let m2 = [cx + 224.0, cy, 180.0, 38.0];
                    draw_glass_pill(ctx, m1, 11.0, if cfg.accent_mode == AccentMode::AdaptiveWallpaper { [accent[0], accent[1], accent[2], 0.28] } else { [1.0, 1.0, 1.0, 0.07] }, accent, 1.0);
                    draw_glass_pill(ctx, m2, 11.0, if cfg.accent_mode == AccentMode::Manual { [accent[0], accent[1], accent[2], 0.28] } else { [1.0, 1.0, 1.0, 0.07] }, accent, 1.0);
                    draw_text_centered(ctx, &dwrite, "Adaptive Wallpaper", m1, 12.5, 600, pri);
                    draw_text_centered(ctx, &dwrite, "Manual Accent", m2, 12.5, 600, pri);
                    hits.push(HitZone { rect: m1, btn: HitBtn::SetAccentMode(AccentMode::AdaptiveWallpaper) });
                    hits.push(HitZone { rect: m2, btn: HitBtn::SetAccentMode(AccentMode::Manual) });
                    cy += 50.0;

                    let swatches = ["#6BB8FF", "#9C7CFF", "#FF6B9C", "#4ADE80", "#FBBF24", "#F87171"];
                    for (i, hex) in swatches.iter().enumerate() {
                        let sr = [cx + i as f32 * 52.0, cy, 42.0, 34.0];
                        let rgba = miniglass_core::Rgba::from_hex(hex).unwrap().to_array();
                        draw_glass_pill(ctx, sr, 10.0, rgba, [1.0, 1.0, 1.0, 0.45], 1.2);
                        hits.push(HitZone { rect: sr, btn: HitBtn::SetManualAccent((*hex).into()) });
                    }
                }
                SettingsTab::Dock => {
                    draw_text(ctx, &dwrite, "Detected Monitors (Per-Monitor DPI & Refresh Rate)", [cx, cy, cw, 22.0], 14.0, 600, sec, false, false);
                    cy += 28.0;
                    for (i, m) in monitors.iter().enumerate() {
                        let r = [cx, cy, cw, 46.0];
                        let sel = i == sel_mon;
                        draw_glass_pill(ctx, r, 12.0, if sel { [accent[0], accent[1], accent[2], 0.22] } else { [1.0, 1.0, 1.0, 0.06] }, if sel { accent } else { [1.0, 1.0, 1.0, 0.14] }, 1.0);
                        let desc = format!("{}  —  {}×{} @ {}Hz  (Scale {:.0}%)", m.id, m.width, m.height, m.refresh_hz, m.scale_factor * 100.0);
                        draw_text(ctx, &dwrite, &desc, [r[0] + 16.0, r[1] + 13.0, cw - 32.0, 20.0], 13.0, 500, pri, false, false);
                        hits.push(HitZone { rect: r, btn: HitBtn::SelectMonitor(i) });
                        cy += 54.0;
                    }
                    if let Some(m) = monitors.get(sel_mon) {
                        let mc = cfg.dock.config_for_monitor(&m.id);
                        cy += 8.0;
                        let vis_label = match mc.visibility {
                            DockVisibilityMode::ReserveWorkArea => "Reserve Space (No Overlap)",
                            DockVisibilityMode::AlwaysOnTop => "Float Above Windows",
                            DockVisibilityMode::AutoHide => "Auto-Hide (OLED Safe)",
                        };
                        let rows = [
                            (format!("Dock Enabled on {}: {}", m.id, if mc.enabled { "YES" } else { "NO" }), HitBtn::ToggleMonitorDock),
                            (format!("Dock Edge Position: {:?}", mc.position), HitBtn::CycleDockPos),
                            (format!("Visibility Mode: {vis_label}"), HitBtn::CycleDockVisibility),
                        ];
                        for (lbl, act) in rows {
                            let r = [cx, cy, cw, 44.0];
                            draw_glass_pill(ctx, r, 12.0, [1.0, 1.0, 1.0, 0.07], [1.0, 1.0, 1.0, 0.16], 1.0);
                            draw_text(ctx, &dwrite, &lbl, [r[0] + 16.0, r[1] + 13.0, cw - 32.0, 20.0], 13.5, 500, pri, false, false);
                            hits.push(HitZone { rect: r, btn: act });
                            cy += 52.0;
                        }
                    }
                }
                SettingsTab::Launcher => {
                    let rows = [
                        (format!("Hotkey Mode: {:?}", cfg.launcher.hotkey_mode), HitBtn::CycleHotkeyMode),
                        (format!("Open on Cursor Monitor: {}", if cfg.launcher.open_on_cursor_monitor { "YES" } else { "Fixed Primary" }), HitBtn::ToggleCursorMonitor),
                    ];
                    for (lbl, act) in rows {
                        let r = [cx, cy, cw, 48.0];
                        draw_glass_pill(ctx, r, 13.0, [1.0, 1.0, 1.0, 0.07], [1.0, 1.0, 1.0, 0.16], 1.0);
                        draw_text(ctx, &dwrite, &lbl, [r[0] + 16.0, r[1] + 14.0, cw - 32.0, 20.0], 14.0, 500, pri, false, false);
                        hits.push(HitZone { rect: r, btn: act });
                        cy += 58.0;
                    }
                    draw_text(ctx, &dwrite, "Solo Win key opens Launchpad & Spotlight. Combos like Win+E, Win+Shift+S, and Win+L pass directly to Windows.", [cx, cy + 12.0, cw, 48.0], 12.5, 400, sec, false, true);
                }
                SettingsTab::Widgets => {
                    let rows = [
                        (format!("Edit Widgets Mode (Drag & Resize): {}", if cfg.widgets.edit_mode { "ON" } else { "OFF" }), HitBtn::ToggleWidgetEdit),
                        (format!("Snap to Grid: {}", if cfg.widgets.snap_enabled { "ON" } else { "OFF" }), HitBtn::ToggleWidgetSnap),
                        (format!("Grid Snap Size: {} px", cfg.widgets.grid_size), HitBtn::CycleGridSize),
                    ];
                    for (lbl, act) in rows {
                        let r = [cx, cy, cw, 44.0];
                        draw_glass_pill(ctx, r, 12.0, [1.0, 1.0, 1.0, 0.07], [1.0, 1.0, 1.0, 0.16], 1.0);
                        draw_text(ctx, &dwrite, &lbl, [r[0] + 16.0, r[1] + 13.0, cw - 32.0, 20.0], 13.5, 500, pri, false, false);
                        hits.push(HitZone { rect: r, btn: act });
                        cy += 52.0;
                    }
                    cy += 10.0;
                    draw_text(ctx, &dwrite, "Add Widget to Desktop", [cx, cy, cw, 22.0], 14.0, 600, sec, false, false);
                    cy += 30.0;
                    let kinds = [
                        WidgetKind::MediaPlayer,
                        WidgetKind::ClockCalendar,
                        WidgetKind::TodoNotes,
                        WidgetKind::Calculator,
                        WidgetKind::AlarmStopwatch,
                        WidgetKind::SystemMonitor,
                    ];
                    let bw = (cw - 14.0) * 0.5;
                    for (i, k) in kinds.iter().enumerate() {
                        let col = i % 2;
                        let row = i / 2;
                        let r = [cx + col as f32 * (bw + 14.0), cy + row as f32 * 48.0, bw, 40.0];
                        draw_glass_pill(ctx, r, 11.0, [accent[0], accent[1], accent[2], 0.18], [1.0, 1.0, 1.0, 0.18], 1.0);
                        draw_text_centered(ctx, &dwrite, &format!("+ {}", k.display_name()), r, 12.5, 500, pri);
                        hits.push(HitZone { rect: r, btn: HitBtn::AddWidget(*k) });
                    }
                }
                SettingsTab::WallpaperOled => {
                    let folder_lbl = if cfg.wallpaper.folder_path.is_empty() {
                        "Wallpaper Folder: (Click to choose folder)".into()
                    } else {
                        format!("Folder: {}", cfg.wallpaper.folder_path)
                    };
                    let rows = [
                        (folder_lbl, HitBtn::PickWallpaperFolder),
                        ("Advance to Next Wallpaper Now".into(), HitBtn::NextWallpaper),
                        (format!("Shader Transition: {:?}", cfg.wallpaper.transition), HitBtn::CycleTransition),
                        (format!("OLED Pixel-Shift Orbit: {}", if cfg.screensaver.oled_pixel_shift { "ON" } else { "OFF" }), HitBtn::TogglePixelShift),
                        ("Preview OLED Animated Screensaver".into(), HitBtn::PreviewScreensaver),
                    ];
                    for (lbl, act) in rows {
                        let r = [cx, cy, cw, 46.0];
                        draw_glass_pill(ctx, r, 12.0, [1.0, 1.0, 1.0, 0.07], [1.0, 1.0, 1.0, 0.16], 1.0);
                        draw_text(ctx, &dwrite, &lbl, [r[0] + 16.0, r[1] + 14.0, cw - 32.0, 20.0], 13.0, 500, pri, false, false);
                        hits.push(HitZone { rect: r, btn: act });
                        cy += 54.0;
                    }
                }
                SettingsTab::Updates => {
                    let mode = if miniglass_updater::is_portable_mode() {
                        "Portable ZIP"
                    } else {
                        "Installed (MSI)"
                    };
                    draw_text(ctx, &dwrite, &format!("MiniGlass v{}  ({mode})", env!("CARGO_PKG_VERSION")), [cx, cy, cw, 26.0], 16.0, 600, pri, false, false);
                    cy += 36.0;
                    draw_text(ctx, &dwrite, "License: GNU GPL-3.0  ·  Repository: github.com/jorjanion/MiniGlass", [cx, cy, cw, 22.0], 12.5, 400, sec, false, false);
                    cy += 38.0;
                    let r1 = [cx, cy, cw, 44.0];
                    draw_glass_pill(ctx, r1, 12.0, [1.0, 1.0, 1.0, 0.07], [1.0, 1.0, 1.0, 0.16], 1.0);
                    draw_text(ctx, &dwrite, &format!("Silent Auto-Update (Deferred in Games): {}", if cfg.updater.enabled { "ON" } else { "OFF" }), [r1[0] + 16.0, r1[1] + 13.0, cw - 32.0, 20.0], 13.5, 500, pri, false, false);
                    hits.push(HitZone { rect: r1, btn: HitBtn::ToggleUpdater });
                    cy += 54.0;

                    let r2 = [cx, cy, 240.0, 42.0];
                    draw_glass_pill(ctx, r2, 12.0, [accent[0], accent[1], accent[2], 0.25], accent, 1.0);
                    draw_text_centered(ctx, &dwrite, "Check for Updates Now", r2, 13.0, 600, pri);
                    hits.push(HitZone { rect: r2, btn: HitBtn::CheckUpdatesNow });
                }
            }

            if !banner.is_empty() {
                draw_text(ctx, &dwrite, &banner, [cx, dip_h - 34.0, cw, 22.0], 12.0, 500, accent, false, false);
            }
        })?;
        Ok(())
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
