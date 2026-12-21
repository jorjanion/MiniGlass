use anyhow::Result;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowLongW, IsIconic, IsWindow,
    IsWindowVisible, GWL_EXSTYLE, GWL_STYLE, WS_EX_TOOLWINDOW, WS_POPUP,
};

use miniglass_core::i18n::{tr, Language};
use miniglass_core::tiling::{
    compute_tiling_zones, snap_window_to_rect, zone_at_point, TilingLayout, TilingZone,
};
use miniglass_core::{cursor_monitor, MiniGlassConfig, MonitorInfo, ThemeTokens};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, draw_glass_pill, draw_text_centered, hairline_color, surface_fill,
    CompositionSurface, GlassUniforms, RenderDevice, SharedBackdrop, SpringValue, WindowPlacement,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TilingDirection {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TilingEvent {
    None,
    OverlayShown,
    Snapped {
        hwnd_raw: isize,
        zone_id: usize,
        layout: TilingLayout,
    },
    Cancelled,
}

pub struct TilingOverlay {
    device: Arc<RenderDevice>,
    surface: Option<CompositionSurface>,
    is_open: bool,
    is_closing: bool,
    open_spring: SpringValue,
    scale: f32,
    mon_id: String,
    mon_origin: [i32; 2],
    layout: TilingLayout,
    zones: Vec<TilingZone>,
    hovered_zone_id: Option<usize>,
    target_hwnd: Option<HWND>,
    shift_drag_active: bool,
    flash_until: Option<Instant>,
    cached_backdrops: Vec<(MonitorInfo, SharedBackdrop)>,
    dirty: bool,
}

impl TilingOverlay {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        Self {
            device,
            surface: None,
            is_open: false,
            is_closing: false,
            open_spring: SpringValue::with_params(0.0, 420.0, 30.0),
            scale: 1.0,
            mon_id: String::new(),
            mon_origin: [0, 0],
            layout: TilingLayout::Halves,
            zones: Vec::new(),
            hovered_zone_id: None,
            target_hwnd: None,
            shift_drag_active: false,
            flash_until: None,
            cached_backdrops: Vec::new(),
            dirty: false,
        }
    }

    pub fn replace_device(&mut self, device: Arc<RenderDevice>) {
        self.finish_close();
        self.device = device;
        self.surface = None;
        self.cached_backdrops.clear();
    }

    pub fn is_open(&self) -> bool {
        self.is_open && !self.is_closing
    }

    pub fn needs_render(&self) -> bool {
        self.is_open
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn flash_remaining(&self) -> Option<Duration> {
        self.flash_until
            .map(|until| until.saturating_duration_since(Instant::now()))
    }

    pub fn active_layout(&self) -> TilingLayout {
        self.layout
    }

    pub fn hovered_zone_id(&self) -> Option<usize> {
        self.hovered_zone_id
    }

    pub fn apply_monitor_backdrops(&mut self, backdrops: &[(MonitorInfo, SharedBackdrop)]) {
        self.cached_backdrops = backdrops.to_vec();
        if self.is_open() {
            self.bind_backdrop();
            self.dirty = true;
        }
    }

    fn bind_backdrop(&mut self) {
        let Some(surf) = &mut self.surface else {
            return;
        };
        if let Some((_, bd)) = self
            .cached_backdrops
            .iter()
            .find(|(m, _)| m.id == self.mon_id)
            .or_else(|| self.cached_backdrops.first())
        {
            surf.set_shared_backdrop(
                bd,
                self.mon_origin[0],
                self.mon_origin[1],
                surf.width as i32,
                surf.height as i32,
            );
        }
    }

    pub fn show_for_monitor(
        &mut self,
        monitor: &MonitorInfo,
        layout: TilingLayout,
        gap_px: i32,
        target_hwnd: Option<HWND>,
    ) -> Result<()> {
        let scale = monitor.scale_factor.max(0.5);
        let mon_changed = self.mon_id != monitor.id || (self.scale - scale).abs() > 0.01;
        self.scale = scale;
        self.mon_id = monitor.id.clone();
        self.mon_origin = [monitor.x, monitor.y];
        self.layout = layout;
        self.zones = compute_tiling_zones(monitor, layout, gap_px);
        self.target_hwnd = target_hwnd;

        let resuming = self.is_open && self.is_closing;
        if !self.is_open && !resuming {
            self.open_spring = SpringValue::with_params(0.0, 420.0, 30.0);
        }
        self.is_closing = false;
        self.is_open = true;
        self.open_spring.set_target(1.0);

        if self.surface.is_some() {
            if mon_changed {
                if let Some(surf) = &mut self.surface {
                    surf.set_bounds(monitor.x, monitor.y, monitor.width, monitor.height, scale)?;
                }
            }
            self.bind_backdrop();
            if let Some(surf) = &mut self.surface {
                surf.show();
            }
        } else {
            let surf = CompositionSurface::new(
                self.device.clone(),
                "MiniGlassTilingOverlay",
                "MiniGlass Tiling Overlay",
                WindowPlacement {
                    x: monitor.x,
                    y: monitor.y,
                    width: monitor.width,
                    height: monitor.height,
                    topmost: true,
                    click_through: true,
                    no_activate: true,
                },
                scale,
                None,
            )?;
            surf.show();
            self.surface = Some(surf);
            self.bind_backdrop();
        }
        self.dirty = true;
        Ok(())
    }

    pub fn update_cursor(&mut self, screen_x: i32, screen_y: i32) {
        if !self.is_open() {
            return;
        }
        let next = zone_at_point(&self.zones, screen_x, screen_y).map(|z| z.id);
        if next != self.hovered_zone_id {
            self.hovered_zone_id = next;
            self.dirty = true;
        }
    }

    pub fn commit_snap(&mut self) -> TilingEvent {
        let result = if let (Some(hwnd), Some(zone_id)) = (self.target_hwnd, self.hovered_zone_id) {
            if let Some(zone) = self.zones.iter().find(|z| z.id == zone_id) {
                if snap_window_to_rect(hwnd, zone.rect_px) {
                    TilingEvent::Snapped {
                        hwnd_raw: hwnd.0 as isize,
                        zone_id,
                        layout: self.layout,
                    }
                } else {
                    TilingEvent::Cancelled
                }
            } else {
                TilingEvent::Cancelled
            }
        } else {
            TilingEvent::Cancelled
        };
        self.close();
        result
    }

    pub fn close(&mut self) {
        self.shift_drag_active = false;
        self.flash_until = None;
        self.target_hwnd = None;
        if !self.is_open {
            return;
        }
        self.is_closing = true;
        self.open_spring.set_target(0.0);
        self.dirty = true;
    }

    fn finish_close(&mut self) {
        self.is_open = false;
        self.is_closing = false;
        self.shift_drag_active = false;
        self.flash_until = None;
        self.hovered_zone_id = None;
        self.target_hwnd = None;
        self.dirty = false;
        if let Some(surf) = &mut self.surface {
            surf.hide();
        }
    }

    /// Polls Shift-drag window tiling state. Call while dragging or on periodic mouse ticks.
    pub fn poll_shift_drag(
        &mut self,
        cfg: &MiniGlassConfig,
        monitors: &[MonitorInfo],
    ) -> TilingEvent {
        if !cfg.tiling.enabled || !cfg.tiling.hold_shift_to_tile {
            if self.shift_drag_active {
                self.close();
                return TilingEvent::Cancelled;
            }
            return TilingEvent::None;
        }

        // Handle brief post-shortcut flash expiry
        if let Some(until) = self.flash_until {
            if Instant::now() >= until {
                self.close();
            }
            return TilingEvent::None;
        }

        let lbutton_down = unsafe { (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0 };
        let shift_down = unsafe { (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };

        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }

        if lbutton_down && shift_down {
            let mon = cursor_monitor()
                .or_else(|| monitors.iter().find(|m| m.contains_point(pt.x, pt.y)).cloned())
                .or_else(|| monitors.first().cloned());

            if !self.shift_drag_active {
                let fg = unsafe { GetForegroundWindow() };
                if !is_tileable_window(fg) {
                    return TilingEvent::None;
                }
                if let Some(m) = mon {
                    self.shift_drag_active = true;
                    let _ = self.show_for_monitor(
                        &m,
                        cfg.tiling.default_layout,
                        cfg.tiling.gap_px,
                        Some(fg),
                    );
                    self.update_cursor(pt.x, pt.y);
                    return TilingEvent::OverlayShown;
                }
            } else if let Some(m) = mon {
                if m.id != self.mon_id || self.layout != cfg.tiling.default_layout {
                    let target = self.target_hwnd;
                    let _ = self.show_for_monitor(
                        &m,
                        cfg.tiling.default_layout,
                        cfg.tiling.gap_px,
                        target,
                    );
                }
                self.update_cursor(pt.x, pt.y);
            }
            return TilingEvent::None;
        }

        if self.shift_drag_active {
            if !lbutton_down {
                // Mouse released while Shift-dragging: snap into hovered zone!
                return self.commit_snap();
            }
            if !shift_down {
                // User released Shift before dropping: cancel cleanly.
                self.close();
                return TilingEvent::Cancelled;
            }
        }

        TilingEvent::None
    }

    /// Snaps the active foreground window using `Win+Alt+Arrows` and briefly flashes the Liquid Glass overlay.
    pub fn snap_foreground_by_arrow(
        &mut self,
        dir: TilingDirection,
        cfg: &MiniGlassConfig,
        monitors: &[MonitorInfo],
    ) -> TilingEvent {
        if !cfg.tiling.enabled {
            return TilingEvent::None;
        }
        let fg = unsafe { GetForegroundWindow() };
        if !is_tileable_window(fg) {
            return TilingEvent::None;
        }
        let Some(mon) = cursor_monitor().or_else(|| monitors.first().cloned()) else {
            return TilingEvent::None;
        };

        let layout = cfg.tiling.default_layout;
        let zones = compute_tiling_zones(&mon, layout, cfg.tiling.gap_px);
        let Some(zone_idx) = select_zone_for_direction(&zones, dir, self.hovered_zone_id) else {
            return TilingEvent::None;
        };
        let zone = &zones[zone_idx];
        if !snap_window_to_rect(fg, zone.rect_px) {
            return TilingEvent::Cancelled;
        }

        let _ = self.show_for_monitor(&mon, layout, cfg.tiling.gap_px, Some(fg));
        self.hovered_zone_id = Some(zone.id);
        self.flash_until = Some(Instant::now() + Duration::from_millis(420));
        self.dirty = true;

        TilingEvent::Snapped {
            hwnd_raw: fg.0 as isize,
            zone_id: zone.id,
            layout,
        }
    }

    pub fn render(
        &mut self,
        lang: Language,
        tokens: &ThemeTokens,
        accent: [f32; 4],
        dt: f32,
        time_sec: f32,
    ) -> Result<bool> {
        if !self.is_open {
            return Ok(false);
        }

        if let Some(until) = self.flash_until {
            if Instant::now() >= until {
                self.close();
            }
        }

        let animating = self.open_spring.step(dt);
        if self.is_closing && self.open_spring.value <= 0.02 {
            self.finish_close();
            return Ok(false);
        }

        if !self.dirty && !animating {
            return Ok(false);
        }
        self.dirty = false;

        let Some(surf) = &mut self.surface else {
            return Ok(false);
        };

        let sw = surf.width as f32;
        let sh = surf.height as f32;
        let scale = self.scale;
        let alpha_t = self.open_spring.value.clamp(0.0, 1.0);
        let origin_x = self.mon_origin[0];
        let origin_y = self.mon_origin[1];
        let hovered_id = self.hovered_zone_id;

        let mut uniforms: Vec<GlassUniforms> = Vec::with_capacity(self.zones.len());
        for zone in &self.zones {
            let zx = (zone.rect_px.left - origin_x) as f32;
            let zy = (zone.rect_px.top - origin_y) as f32;
            let zw = (zone.rect_px.right - zone.rect_px.left).max(16) as f32;
            let zh = (zone.rect_px.bottom - zone.rect_px.top).max(16) as f32;
            let is_hovered = hovered_id == Some(zone.id);

            let mut u = make_glass_uniforms_from_theme(
                tokens,
                accent,
                sw,
                sh,
                [zx, zy, zw, zh],
                18.0 * scale,
                time_sec,
                if is_hovered { 0.42 } else { 0.06 },
                [zx + zw * 0.5, zy + zh * 0.5],
            );
            apply_surface_opacity(&mut u, tokens, if is_hovered { 0.62 } else { 0.34 });
            u.tint_color[3] *= alpha_t;
            u.specular_color[3] *= alpha_t;
            u.accent_color[3] *= alpha_t;
            u.blur_mix *= alpha_t;
            uniforms.push(u);
        }

        let zones = self.zones.clone();
        let layout = self.layout;
        let dwrite = surf.device.dwrite_factory.clone();

        surf.render_frame(&uniforms, |ctx, _w, _h| {
            let dwrite = &dwrite;
            for zone in &zones {
                let zx = (zone.rect_px.left - origin_x) as f32 / scale;
                let zy = (zone.rect_px.top - origin_y) as f32 / scale;
                let zw = (zone.rect_px.right - zone.rect_px.left).max(16) as f32 / scale;
                let zh = (zone.rect_px.bottom - zone.rect_px.top).max(16) as f32 / scale;
                let is_hovered = hovered_id == Some(zone.id);

                let fill = if is_hovered {
                    [accent[0], accent[1], accent[2], 0.24 * alpha_t]
                } else {
                    let mut sf = surface_fill(tokens, 0.08);
                    sf[3] *= alpha_t;
                    sf
                };
                let border = if is_hovered {
                    [accent[0], accent[1], accent[2], 0.90 * alpha_t]
                } else {
                    let mut hl = hairline_color(tokens, 0.28);
                    hl[3] *= alpha_t;
                    hl
                };
                draw_glass_pill(
                    ctx,
                    [zx, zy, zw, zh],
                    18.0,
                    fill,
                    border,
                    if is_hovered { 2.4 } else { 1.1 },
                );

                // Centered zone number + label pill
                let badge_w = 180.0f32.min(zw - 24.0).max(80.0);
                let badge_h = 54.0;
                let bx = zx + (zw - badge_w) * 0.5;
                let by = zy + (zh - badge_h) * 0.5;
                let badge_fill = if is_hovered {
                    [accent[0], accent[1], accent[2], 0.34 * alpha_t]
                } else {
                    let mut sf = surface_fill(tokens, 0.14);
                    sf[3] *= alpha_t;
                    sf
                };
                draw_glass_pill(
                    ctx,
                    [bx, by, badge_w, badge_h],
                    12.0,
                    badge_fill,
                    border,
                    1.0,
                );

                let mut title_col = tokens.text_primary;
                title_col[3] *= alpha_t;
                let mut sub_col = tokens.text_secondary;
                sub_col[3] *= alpha_t;

                let zone_lbl = localized_zone_label(&zone.label, lang);
                draw_text_centered(
                    ctx,
                    dwrite,
                    zone_lbl,
                    [bx + 8.0, by + 6.0, badge_w - 16.0, 24.0],
                    14.0,
                    700,
                    title_col,
                );
                let layout_lbl = match layout {
                    TilingLayout::Halves => tr(lang, "tiling.layout_halves"),
                    TilingLayout::Thirds => tr(lang, "tiling.layout_thirds"),
                    TilingLayout::Quadrants => tr(lang, "tiling.layout_quadrants"),
                    TilingLayout::VerticalSplit => tr(lang, "tiling.layout_vertical"),
                };
                draw_text_centered(
                    ctx,
                    dwrite,
                    layout_lbl,
                    [bx + 8.0, by + 29.0, badge_w - 16.0, 18.0],
                    10.6,
                    500,
                    sub_col,
                );
            }
        })?;

        Ok(animating)
    }
}

fn localized_zone_label(raw: &str, lang: Language) -> &str {
    match raw {
        "Left" => tr(lang, "tiling.zone_left"),
        "Right" => tr(lang, "tiling.zone_right"),
        "Top" => tr(lang, "tiling.zone_top"),
        "Bottom" => tr(lang, "tiling.zone_bottom"),
        "Center" => tr(lang, "tiling.zone_center"),
        "Middle" => tr(lang, "tiling.zone_middle"),
        "Top left" => tr(lang, "tiling.zone_top_left"),
        "Top right" => tr(lang, "tiling.zone_top_right"),
        "Bottom left" => tr(lang, "tiling.zone_bottom_left"),
        "Bottom right" => tr(lang, "tiling.zone_bottom_right"),
        other => other,
    }
}

fn is_excluded_window_class(cls: &str) -> bool {
    cls.starts_with("MiniGlass")
        || matches!(
            cls,
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        )
}

fn is_tileable_window(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    unsafe {
        if !IsWindow(hwnd).as_bool()
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
        {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if (style & WS_POPUP.0) != 0 {
            return false;
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return false;
        }
        let mut class_buf = [0u16; 128];
        let len = GetClassNameW(hwnd, &mut class_buf) as usize;
        if len > 0 {
            let cls = String::from_utf16_lossy(&class_buf[..len]);
            if is_excluded_window_class(&cls) {
                return false;
            }
        }
    }
    true
}

/// Picks the most intuitive zone index for a directional keyboard shortcut (`Win+Alt+Arrows`).
pub fn select_zone_for_direction(
    zones: &[TilingZone],
    dir: TilingDirection,
    current_zone_id: Option<usize>,
) -> Option<usize> {
    if zones.is_empty() {
        return None;
    }
    // If we already have a zone selected and the user presses Left/Right, step cleanly across zones
    if let Some(cur_id) = current_zone_id {
        if let Some(pos) = zones.iter().position(|z| z.id == cur_id) {
            match dir {
                TilingDirection::Left => {
                    if pos > 0 {
                        return Some(pos - 1);
                    }
                }
                TilingDirection::Right => {
                    if pos + 1 < zones.len() {
                        return Some(pos + 1);
                    }
                }
                TilingDirection::Up | TilingDirection::Down => {}
            }
        }
    }

    match dir {
        TilingDirection::Left => zones
            .iter()
            .enumerate()
            .min_by_key(|(_, z)| (z.rect_px.left, z.rect_px.top))
            .map(|(i, _)| i),
        TilingDirection::Right => zones
            .iter()
            .enumerate()
            .max_by_key(|(_, z)| (z.rect_px.right, -z.rect_px.top))
            .map(|(i, _)| i),
        TilingDirection::Up => zones
            .iter()
            .enumerate()
            .min_by_key(|(_, z)| (z.rect_px.top, z.rect_px.left))
            .map(|(i, _)| i),
        TilingDirection::Down => zones
            .iter()
            .enumerate()
            .max_by_key(|(_, z)| (z.rect_px.bottom, z.rect_px.left))
            .map(|(i, _)| i),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_monitor() -> MonitorInfo {
        MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1080,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        }
    }

    #[test]
    fn arrow_direction_selects_expected_halves_and_thirds_zones() {
        let m = test_monitor();
        let halves = compute_tiling_zones(&m, TilingLayout::Halves, 8);
        assert_eq!(
            select_zone_for_direction(&halves, TilingDirection::Left, None),
            Some(0)
        );
        assert_eq!(
            select_zone_for_direction(&halves, TilingDirection::Right, None),
            Some(1)
        );

        let thirds = compute_tiling_zones(&m, TilingLayout::Thirds, 8);
        assert_eq!(
            select_zone_for_direction(&thirds, TilingDirection::Right, Some(0)),
            Some(1)
        );
        assert_eq!(
            select_zone_for_direction(&thirds, TilingDirection::Right, Some(1)),
            Some(2)
        );
        assert_eq!(
            select_zone_for_direction(&thirds, TilingDirection::Left, Some(2)),
            Some(1)
        );
    }

    #[test]
    fn arrow_direction_selects_top_and_bottom_in_vertical_split() {
        let m = test_monitor();
        let vert = compute_tiling_zones(&m, TilingLayout::VerticalSplit, 8);
        assert_eq!(
            select_zone_for_direction(&vert, TilingDirection::Up, None),
            Some(0)
        );
        assert_eq!(
            select_zone_for_direction(&vert, TilingDirection::Down, None),
            Some(1)
        );
    }

    #[test]
    fn zone_labels_localize_across_languages() {
        assert_eq!(localized_zone_label("Left", Language::En), "Left");
        assert_eq!(localized_zone_label("Left", Language::Es), "Izquierda");
        assert_eq!(localized_zone_label("Top right", Language::Ja), "右上");
        assert_eq!(localized_zone_label("Custom Zone", Language::Es), "Custom Zone");
    }

    #[test]
    fn excluded_window_classes_block_miniglass_and_shell_windows() {
        assert!(is_excluded_window_class("MiniGlassDockWindow"));
        assert!(is_excluded_window_class("MiniGlassSettingsWindow"));
        assert!(is_excluded_window_class("MiniGlassTilingOverlay"));
        assert!(is_excluded_window_class("MiniGlassColorPickerOverlay"));
        assert!(is_excluded_window_class("MiniGlassWidgetClock"));
        assert!(is_excluded_window_class("Progman"));
        assert!(is_excluded_window_class("WorkerW"));
        assert!(is_excluded_window_class("Shell_TrayWnd"));
        assert!(is_excluded_window_class("Shell_SecondaryTrayWnd"));
        assert!(!is_excluded_window_class("Notepad"));
        assert!(!is_excluded_window_class("CabinetWClass"));
        assert!(!is_tileable_window(HWND::default()));
    }
}
