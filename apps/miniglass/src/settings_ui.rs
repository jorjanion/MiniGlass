use anyhow::Result;
use std::sync::Arc;
use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1Factory1};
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
    cursor_monitor, AccentMode, DockPosition, DockVisibilityMode, MiniGlassConfig, MonitorInfo,
    ThemeId, ThemeTokens, WallpaperTransition, WidgetInstanceConfig, WidgetKind,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    draw_brand_mark, draw_checkbox_icon, draw_close_icon, draw_glass_pill, draw_hairline_h,
    draw_hairline_v, draw_text, draw_text_centered, draw_toggle_switch, hairline_color,
    render_offscreen_glass_bgra, surface_fill, CompositionSurface, GlassUniforms, RenderDevice,
    UiTokens, WindowPlacement,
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
                let mon = monitors
                    .get(self.selected_monitor_idx)
                    .or_else(|| monitors.first());
                let (mon_id, cx, cy) = if let Some(m) = mon {
                    let scale = m.scale_factor.max(0.5);
                    let work_x_dip = ((m.work_x - m.x) as f32 / scale).round() as i32;
                    let work_y_dip = ((m.work_y - m.y) as f32 / scale).round() as i32;
                    let work_w_dip = (m.work_width as f32 / scale).round() as i32;
                    let work_h_dip = (m.work_height as f32 / scale).round() as i32;
                    let cascade = ((cfg.widgets.instances.len() % 4) as i32 - 1) * 24;
                    let x = work_x_dip + ((work_w_dip - w) / 2) + cascade;
                    let y = work_y_dip + ((work_h_dip - h) / 2) + cascade;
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
        let glass = make_settings_glass_uniform(tokens, accent, sw, sh, self.scale, time_sec);

        let dwrite = surf.device.dwrite_factory.clone();
        let d2d_factory = surf.device.d2d_factory.clone();
        let tab = self.tab;
        let sel_mon = self.selected_monitor_idx;
        let banner = self.status_banner.clone();
        let autostart = is_autostart_enabled();
        let hits = &mut self.hits;
        hits.clear();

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
                hits,
            );
        })?;
        Ok(())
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
                    0,
                    "",
                    false,
                    &mut hits,
                );
            },
        )
    }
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
    make_glass_uniforms_from_theme(
        tokens,
        accent,
        sw,
        sh,
        [pad, pad, (sw - pad * 2.0).max(16.0), (sh - pad * 2.0).max(16.0)],
        22.0 * scale,
        time_sec,
        0.10,
        [sw * 0.3, sh * 0.2],
    )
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
    sel_mon: usize,
    banner: &str,
    autostart: bool,
    hits: &mut Vec<HitZone>,
) {
    let pri = tokens.text_primary;
    let sec = tokens.text_secondary;
    let pad = UiTokens::SHADOW_PAD;
    let soft_group = surface_fill(tokens, 0.048);
    let row_divider = hairline_color(tokens, 0.075);
    let rail_divider = hairline_color(tokens, 0.11);

    // Subtle sidebar rail backdrop + vertical hairline separator
    let sidebar_w = 210.0;
    draw_glass_pill(
        ctx,
        [pad, pad, sidebar_w, dip_h - pad * 2.0],
        20.0,
        if tokens.dark {
            [0.0, 0.0, 0.0, 0.14]
        } else {
            [0.08, 0.12, 0.20, 0.04]
        },
        [0.0; 4],
        0.0,
    );
    draw_hairline_v(ctx, pad + sidebar_w, pad + 14.0, dip_h - pad * 2.0 - 28.0, rail_divider);

    // Brand mark + title in sidebar header
    draw_brand_mark(ctx, [pad + 18.0, pad + 18.0, 22.0, 22.0], accent, tokens.specular);
    draw_text(
        ctx,
        dwrite,
        "MiniGlass",
        [pad + 48.0, pad + 17.0, 140.0, 24.0],
        17.0,
        600,
        pri,
        false,
        false,
    );

    // Borderless close button in top-right
    let close_r = [dip_w - pad - 40.0, pad + 14.0, 28.0, 28.0];
    draw_glass_pill(ctx, close_r, 9.0, surface_fill(tokens, 0.08), [0.0; 4], 0.0);
    draw_close_icon(ctx, d2d_factory, close_r, pri);
    hits.push(HitZone {
        rect: close_r,
        btn: HitBtn::Close,
    });

    // Left Sidebar Tabs (borderless, active pill highlight only)
    let tabs = [
        (SettingsTab::Modules, "Modules & Safety"),
        (SettingsTab::Themes, "Themes & Glass"),
        (SettingsTab::Dock, "Dock & Monitors"),
        (SettingsTab::Launcher, "Launcher & Win Key"),
        (SettingsTab::Widgets, "Widgets & Snap"),
        (SettingsTab::WallpaperOled, "Wallpaper & OLED"),
        (SettingsTab::Updates, "Updates & About"),
    ];
    let mut ty = pad + 58.0;
    for (t, label) in tabs {
        let r = [pad + 12.0, ty, sidebar_w - 24.0, 36.0];
        let active = t == tab;
        if active {
            draw_glass_pill(
                ctx,
                r,
                10.0,
                [accent[0], accent[1], accent[2], 0.22],
                [0.0; 4],
                0.0,
            );
            draw_glass_pill(
                ctx,
                [r[0] + 4.0, r[1] + 9.0, 3.0, 18.0],
                1.5,
                accent,
                [0.0; 4],
                0.0,
            );
        }
        draw_text(
            ctx,
            dwrite,
            label,
            [r[0] + 14.0, r[1] + 9.5, r[2] - 20.0, 18.0],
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
        ty += 42.0;
    }

    // Content Area
    let cx = pad + sidebar_w + 24.0;
    let cw = dip_w - cx - pad - 22.0;
    let mut cy = pad + 20.0;

    let tab_title = match tab {
        SettingsTab::Modules => "Modules & Safety",
        SettingsTab::Themes => "Themes & Glass",
        SettingsTab::Dock => "Dock & Monitors",
        SettingsTab::Launcher => "Launcher & Win Key",
        SettingsTab::Widgets => "Widgets & Snap",
        SettingsTab::WallpaperOled => "Wallpaper & OLED",
        SettingsTab::Updates => "Updates & About",
    };
    draw_text(ctx, dwrite, tab_title, [cx, cy, cw - 40.0, 26.0], 18.0, 600, pri, false, false);
    cy += 40.0;

    match tab {
        SettingsTab::Modules => {
            let items = [
                ("Hide Native Windows Taskbar", cfg.taskbar.hide_native, HitBtn::ToggleTaskbarHide),
                ("Floating Multi-Monitor Dock", cfg.dock.enabled, HitBtn::ToggleDock),
                ("Fullscreen Launcher & Win-Key Hook", cfg.launcher.enabled, HitBtn::ToggleLauncher),
                ("Desktop Glass Widgets", cfg.widgets.enabled, HitBtn::ToggleWidgets),
                ("Wallpaper Shader Manager", cfg.wallpaper.enabled, HitBtn::ToggleWallpaper),
                ("OLED Animated Screensaver", cfg.screensaver.enabled, HitBtn::ToggleScreensaver),
                ("Start MiniGlass with Windows", autostart, HitBtn::ToggleAutostart),
            ];
            let row_h = 46.0;
            let group_h = items.len() as f32 * row_h;
            draw_glass_pill(ctx, [cx, cy, cw, group_h], 14.0, soft_group, [0.0; 4], 0.0);

            for (idx, (lbl, on, act)) in items.iter().enumerate() {
                let r = [cx, cy, cw, row_h];
                draw_text(
                    ctx,
                    dwrite,
                    lbl,
                    [r[0] + 16.0, r[1] + 14.0, cw - 96.0, 20.0],
                    13.0,
                    500,
                    pri,
                    false,
                    false,
                );
                let sw_rect = [r[0] + cw - 58.0, r[1] + 12.0, 42.0, 22.0];
                draw_toggle_switch(ctx, sw_rect, *on, accent, tokens);
                if idx + 1 < items.len() {
                    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
                }
                hits.push(HitZone {
                    rect: r,
                    btn: act.clone(),
                });
                cy += row_h;
            }

            cy += 18.0;
            let b1 = [cx, cy, (cw - 20.0) * 0.36, 38.0];
            let b2 = [cx + b1[2] + 10.0, cy, (cw - 20.0) * 0.42, 38.0];
            let b3 = [b2[0] + b2[2] + 10.0, cy, (cw - 20.0) * 0.22, 38.0];
            draw_glass_pill(ctx, b1, 10.0, [accent[0], accent[1], accent[2], 0.22], [0.0; 4], 0.0);
            draw_glass_pill(ctx, b2, 10.0, [0.88, 0.28, 0.34, 0.22], [0.0; 4], 0.0);
            draw_glass_pill(ctx, b3, 10.0, surface_fill(tokens, 0.09), [0.0; 4], 0.0);
            draw_text_centered(ctx, dwrite, "Restore Taskbar", b1, 12.5, 600, pri);
            draw_text_centered(ctx, dwrite, "Restore All Defaults", b2, 12.5, 600, pri);
            draw_text_centered(ctx, dwrite, "Quit", b3, 12.5, 600, pri);
            hits.push(HitZone { rect: b1, btn: HitBtn::RestoreTaskbarNow });
            hits.push(HitZone { rect: b2, btn: HitBtn::RestoreAllDefaults });
            hits.push(HitZone { rect: b3, btn: HitBtn::QuitApp });
        }
        SettingsTab::Themes => {
            draw_text(ctx, dwrite, "Visual Preset", [cx, cy, cw, 20.0], 12.5, 600, sec, false, false);
            cy += 26.0;
            let all_themes = ThemeId::all();
            let row_h = 46.0;
            draw_glass_pill(ctx, [cx, cy, cw, all_themes.len() as f32 * row_h], 14.0, soft_group, [0.0; 4], 0.0);

            for (idx, id) in all_themes.iter().enumerate() {
                let r = [cx, cy, cw, row_h];
                let active = cfg.theme == *id;
                if active {
                    draw_glass_pill(ctx, [r[0] + 4.0, r[1] + 4.0, r[2] - 8.0, r[3] - 8.0], 10.0, [accent[0], accent[1], accent[2], 0.16], [0.0; 4], 0.0);
                }
                let t_tok = ThemeTokens::from_preset(*id);
                draw_glass_pill(
                    ctx,
                    [r[0] + 16.0, r[1] + 14.0, 18.0, 18.0],
                    9.0,
                    t_tok.default_accent,
                    hairline_color(tokens, 0.28),
                    0.8,
                );
                draw_text(ctx, dwrite, id.display_name(), [r[0] + 44.0, r[1] + 13.5, cw - 92.0, 20.0], 13.5, 600, pri, false, false);
                draw_checkbox_icon(
                    ctx,
                    d2d_factory,
                    [r[0] + cw - 34.0, r[1] + 14.0, 18.0, 18.0],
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
            cy += 20.0;
            draw_text(ctx, dwrite, "Accent Source & Swatches", [cx, cy, cw, 20.0], 12.5, 600, sec, false, false);
            cy += 26.0;
            let m1 = [cx, cy, 196.0, 36.0];
            let m2 = [cx + 206.0, cy, 166.0, 36.0];
            draw_glass_pill(
                ctx,
                m1,
                10.0,
                if cfg.accent_mode == AccentMode::AdaptiveWallpaper {
                    [accent[0], accent[1], accent[2], 0.26]
                } else {
                    soft_group
                },
                [0.0; 4],
                0.0,
            );
            draw_glass_pill(
                ctx,
                m2,
                10.0,
                if cfg.accent_mode == AccentMode::Manual {
                    [accent[0], accent[1], accent[2], 0.26]
                } else {
                    soft_group
                },
                [0.0; 4],
                0.0,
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
                let is_sel = cfg.accent_mode == AccentMode::Manual && cfg.manual_accent_hex.eq_ignore_ascii_case(hex);
                draw_glass_pill(
                    ctx,
                    sr,
                    17.0,
                    rgba,
                    if is_sel { pri } else { [0.0; 4] },
                    if is_sel { 2.0 } else { 0.0 },
                );
                hits.push(HitZone { rect: sr, btn: HitBtn::SetManualAccent((*hex).into()) });
            }
        }
        SettingsTab::Dock => {
            draw_text(ctx, dwrite, "Detected Monitors (Per-Monitor DPI & Refresh Rate)", [cx, cy, cw, 20.0], 12.5, 600, sec, false, false);
            cy += 26.0;
            if !monitors.is_empty() {
                let row_h = 44.0;
                draw_glass_pill(ctx, [cx, cy, cw, monitors.len() as f32 * row_h], 14.0, soft_group, [0.0; 4], 0.0);
                for (i, m) in monitors.iter().enumerate() {
                    let r = [cx, cy, cw, row_h];
                    let sel = i == sel_mon;
                    if sel {
                        draw_glass_pill(ctx, [r[0] + 4.0, r[1] + 4.0, r[2] - 8.0, r[3] - 8.0], 10.0, [accent[0], accent[1], accent[2], 0.18], [0.0; 4], 0.0);
                    }
                    let desc = format!("{}  —  {}x{} @ {}Hz  ({:.0}%)", m.id, m.width, m.height, m.refresh_hz, m.scale_factor * 100.0);
                    draw_text(ctx, dwrite, &desc, [r[0] + 16.0, r[1] + 13.0, cw - 32.0, 20.0], 13.0, if sel { 600 } else { 500 }, pri, false, false);
                    if i + 1 < monitors.len() {
                        draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
                    }
                    hits.push(HitZone { rect: r, btn: HitBtn::SelectMonitor(i) });
                    cy += row_h;
                }
            }
            if let Some(m) = monitors.get(sel_mon) {
                let mc = cfg.dock.config_for_monitor(&m.id);
                cy += 18.0;
                let vis_label = match mc.visibility {
                    DockVisibilityMode::ReserveWorkArea => "Reserve Space (No Overlap)",
                    DockVisibilityMode::AlwaysOnTop => "Float Above Windows",
                    DockVisibilityMode::AutoHide => "Auto-Hide (OLED Safe)",
                };
                let rows = [
                    (format!("Dock Enabled on {}", m.id), if mc.enabled { "Enabled".to_string() } else { "Disabled".to_string() }, HitBtn::ToggleMonitorDock),
                    ("Dock Edge Position".into(), format!("{:?}", mc.position), HitBtn::CycleDockPos),
                    ("Visibility Mode".into(), vis_label.into(), HitBtn::CycleDockVisibility),
                ];
                let row_h = 46.0;
                draw_glass_pill(ctx, [cx, cy, cw, rows.len() as f32 * row_h], 14.0, soft_group, [0.0; 4], 0.0);
                for (idx, (lbl, val, act)) in rows.into_iter().enumerate() {
                    let r = [cx, cy, cw, row_h];
                    draw_text(ctx, dwrite, &lbl, [r[0] + 16.0, r[1] + 14.0, cw * 0.52, 20.0], 13.0, 500, pri, false, false);
                    draw_text(ctx, dwrite, &val, [r[0] + cw * 0.45, r[1] + 14.0, cw * 0.55 - 16.0, 20.0], 12.5, 600, accent, true, false);
                    if idx < 2 {
                        draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
                    }
                    hits.push(HitZone { rect: r, btn: act });
                    cy += row_h;
                }
            }
        }
        SettingsTab::Launcher => {
            let row_h = 48.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 2.0], 14.0, soft_group, [0.0; 4], 0.0);
            let r1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Hotkey Mode", [r1[0] + 16.0, r1[1] + 15.0, cw * 0.5, 20.0], 13.5, 500, pri, false, false);
            draw_text(ctx, dwrite, &format!("{:?}", cfg.launcher.hotkey_mode), [r1[0] + cw * 0.45, r1[1] + 15.0, cw * 0.55 - 16.0, 20.0], 13.0, 600, accent, true, false);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: r1, btn: HitBtn::CycleHotkeyMode });
            cy += row_h;

            let r2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Open on Cursor Monitor", [r2[0] + 16.0, r2[1] + 15.0, cw - 96.0, 20.0], 13.5, 500, pri, false, false);
            draw_toggle_switch(ctx, [r2[0] + cw - 58.0, r2[1] + 13.0, 42.0, 22.0], cfg.launcher.open_on_cursor_monitor, accent, tokens);
            hits.push(HitZone { rect: r2, btn: HitBtn::ToggleCursorMonitor });
            cy += row_h + 18.0;

            draw_text(
                ctx,
                dwrite,
                "Solo Win key opens Launchpad & Spotlight. Combos like Win+E, Win+Shift+S, and Win+L pass directly to Windows.",
                [cx, cy, cw, 48.0],
                12.5,
                400,
                sec,
                false,
                true,
            );
        }
        SettingsTab::Widgets => {
            let row_h = 46.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 3.0], 14.0, soft_group, [0.0; 4], 0.0);

            let r1 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Edit Widgets Mode (Drag & Resize)", [r1[0] + 16.0, r1[1] + 14.0, cw - 96.0, 20.0], 13.0, 500, pri, false, false);
            draw_toggle_switch(ctx, [r1[0] + cw - 58.0, r1[1] + 12.0, 42.0, 22.0], cfg.widgets.edit_mode, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: r1, btn: HitBtn::ToggleWidgetEdit });
            cy += row_h;

            let r2 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Snap to Grid", [r2[0] + 16.0, r2[1] + 14.0, cw - 96.0, 20.0], 13.0, 500, pri, false, false);
            draw_toggle_switch(ctx, [r2[0] + cw - 58.0, r2[1] + 12.0, 42.0, 22.0], cfg.widgets.snap_enabled, accent, tokens);
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
            hits.push(HitZone { rect: r2, btn: HitBtn::ToggleWidgetSnap });
            cy += row_h;

            let r3 = [cx, cy, cw, row_h];
            draw_text(ctx, dwrite, "Grid Snap Size", [r3[0] + 16.0, r3[1] + 14.0, cw * 0.5, 20.0], 13.0, 500, pri, false, false);
            draw_text(ctx, dwrite, &format!("{} px", cfg.widgets.grid_size), [r3[0] + cw * 0.5, r3[1] + 14.0, cw * 0.5 - 16.0, 20.0], 13.0, 600, accent, true, false);
            hits.push(HitZone { rect: r3, btn: HitBtn::CycleGridSize });
            cy += row_h + 20.0;

            draw_text(ctx, dwrite, "Add Widget to Desktop", [cx, cy, cw, 20.0], 12.5, 600, sec, false, false);
            cy += 26.0;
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
                let r = [cx + col as f32 * (bw + 12.0), cy + row as f32 * 46.0, bw, 38.0];
                draw_glass_pill(ctx, r, 10.0, [accent[0], accent[1], accent[2], 0.18], [0.0; 4], 0.0);
                draw_text_centered(ctx, dwrite, &format!("+ {}", k.display_name()), r, 12.5, 500, pri);
                hits.push(HitZone { rect: r, btn: HitBtn::AddWidget(*k) });
            }
        }
        SettingsTab::WallpaperOled => {
            let folder_lbl = if cfg.wallpaper.folder_path.is_empty() {
                "Choose Folder…".into()
            } else {
                cfg.wallpaper.folder_path.clone()
            };
            let row_h = 46.0;
            draw_glass_pill(ctx, [cx, cy, cw, row_h * 5.0], 14.0, soft_group, [0.0; 4], 0.0);

            let rows = [
                ("Wallpaper Folder", folder_lbl, false, None, HitBtn::PickWallpaperFolder),
                ("Advance to Next Wallpaper", "Next".into(), false, None, HitBtn::NextWallpaper),
                ("Shader Transition", format!("{:?}", cfg.wallpaper.transition), false, None, HitBtn::CycleTransition),
                ("OLED Pixel-Shift Orbit", String::new(), true, Some(cfg.screensaver.oled_pixel_shift), HitBtn::TogglePixelShift),
                ("OLED Animated Screensaver", "Preview".into(), false, None, HitBtn::PreviewScreensaver),
            ];
            for (idx, (lbl, val, is_toggle, toggle_val, act)) in rows.into_iter().enumerate() {
                let r = [cx, cy, cw, row_h];
                draw_text(ctx, dwrite, lbl, [r[0] + 16.0, r[1] + 14.0, cw * 0.55, 20.0], 13.0, 500, pri, false, false);
                if is_toggle {
                    draw_toggle_switch(ctx, [r[0] + cw - 58.0, r[1] + 12.0, 42.0, 22.0], toggle_val.unwrap_or(false), accent, tokens);
                } else {
                    draw_text(ctx, dwrite, &val, [r[0] + cw * 0.45, r[1] + 14.0, cw * 0.55 - 16.0, 20.0], 12.5, 600, accent, true, false);
                }
                if idx < 4 {
                    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
                }
                hits.push(HitZone { rect: r, btn: act });
                cy += row_h;
            }
        }
        SettingsTab::Updates => {
            let mode = if miniglass_updater::is_portable_mode() {
                "Portable ZIP"
            } else {
                "Installed (MSI)"
            };
            draw_text(ctx, dwrite, &format!("MiniGlass v{}  ({mode})", env!("CARGO_PKG_VERSION")), [cx, cy, cw, 24.0], 15.5, 600, pri, false, false);
            cy += 28.0;
            draw_text(ctx, dwrite, "License: GNU GPL-3.0  ·  github.com/jorjanion/MiniGlass", [cx, cy, cw, 20.0], 12.0, 400, sec, false, false);
            cy += 34.0;

            let r1 = [cx, cy, cw, 48.0];
            draw_glass_pill(ctx, r1, 14.0, soft_group, [0.0; 4], 0.0);
            draw_text(ctx, dwrite, "Silent Auto-Update (Deferred in Games)", [r1[0] + 16.0, r1[1] + 15.0, cw - 96.0, 20.0], 13.0, 500, pri, false, false);
            draw_toggle_switch(ctx, [r1[0] + cw - 58.0, r1[1] + 13.0, 42.0, 22.0], cfg.updater.enabled, accent, tokens);
            hits.push(HitZone { rect: r1, btn: HitBtn::ToggleUpdater });
            cy += 64.0;

            let r2 = [cx, cy, 220.0, 38.0];
            draw_glass_pill(ctx, r2, 10.0, [accent[0], accent[1], accent[2], 0.25], [0.0; 4], 0.0);
            draw_text_centered(ctx, dwrite, "Check for Updates Now", r2, 13.0, 600, pri);
            hits.push(HitZone { rect: r2, btn: HitBtn::CheckUpdatesNow });
        }
    }

    if !banner.is_empty() {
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
