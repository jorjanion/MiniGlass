use anyhow::Result;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
};

use miniglass_core::{
    close_tray_app, enumerate_system_tray_apps, extract_clean_hicon, extract_store_app_icon_bgra,
    invoke_tray_app_action, open_native_tray_overflow, query_process_aumid, DockPosition,
    MonitorInfo, SystemTrayApp, ThemeTokens, TrayInvokeAction,
};
use miniglass_render::d2d_helpers::draw_app_icon_fallback;
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, create_bitmap_from_bgra, create_bitmap_from_hicon, draw_glass_pill,
    draw_hairline_h, draw_text, draw_text_centered, hairline_color, show_glass_context_menu,
    surface_fill, CompositionSurface, GlassMenuTheme, MenuIcon, MenuItem, RenderDevice,
    SharedBackdrop, WindowPlacement,
};

use crate::layout::DockRect;
use crate::widgets_render::{
    compute_flyout_placement, force_foreground, make_deactivate_callback, pop_opacity_layer,
    pop_origin_transform, push_opacity_layer, push_origin_transform, FlyoutTransition,
};

const FLYOUT_W_DIP: f32 = 308.0;
const FLYOUT_H_DIP: f32 = 336.0;
const FLYOUT_PAD_DIP: f32 = 10.0;
const ROW_H_DIP: f32 = 36.0;

#[derive(Debug, Clone)]
enum TrayHitKind {
    Refresh,
    OpenNative,
    AppRow(usize),
}

#[derive(Debug, Clone)]
struct TrayHit {
    rect: [f32; 4],
    kind: TrayHitKind,
}

pub struct DockTrayFlyout {
    pub flyout_open: bool,
    pub flyout_monitor_id: String,
    surface: Option<CompositionSurface>,
    monitor: Option<MonitorInfo>,
    anchor_screen: [i32; 2],
    apps: Vec<SystemTrayApp>,
    icon_cache: HashMap<String, Option<ID2D1Bitmap1>>,
    hits: Vec<TrayHit>,
    cursor_local: Option<[f32; 2]>,
    scroll_y: f32,
    max_scroll_y: f32,
    menu_open: bool,
    deactivated_flag: Arc<AtomicBool>,
    opened_at: Instant,
    closed_at: Option<Instant>,
    closed_monitor_id: String,
    transition: FlyoutTransition,
}

impl Default for DockTrayFlyout {
    fn default() -> Self {
        Self {
            flyout_open: false,
            flyout_monitor_id: String::new(),
            surface: None,
            monitor: None,
            anchor_screen: [0, 0],
            apps: Vec::new(),
            icon_cache: HashMap::new(),
            hits: Vec::new(),
            cursor_local: None,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            menu_open: false,
            deactivated_flag: Arc::new(AtomicBool::new(false)),
            opened_at: Instant::now(),
            closed_at: None,
            closed_monitor_id: String::new(),
            transition: FlyoutTransition::default(),
        }
    }
}

impl DockTrayFlyout {
    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.hwnd.0 as isize == hwnd_raw)
    }

    pub fn is_visible(&self) -> bool {
        self.flyout_open || self.transition.closing
    }

    pub fn is_open_active(&self) -> bool {
        self.flyout_open && !self.transition.closing
    }

    pub fn is_menu_open(&self) -> bool {
        self.menu_open
    }

    pub fn opened_elapsed(&self) -> Duration {
        self.opened_at.elapsed()
    }

    pub fn take_deactivated(&mut self) -> bool {
        if self.menu_open || self.opened_at.elapsed() < Duration::from_millis(120) {
            self.deactivated_flag.store(false, Ordering::Release);
            return false;
        }
        self.deactivated_flag.swap(false, Ordering::AcqRel)
    }

    pub fn window_rect(&self) -> Option<RECT> {
        let surf = self.surface.as_ref()?;
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(surf.hwnd, &mut rect).ok()?;
        }
        Some(rect)
    }

    pub fn hwnd(&self) -> Option<HWND> {
        self.surface.as_ref().map(|s| s.hwnd)
    }

    pub fn apply_shared_backdrop(&mut self, bd: &SharedBackdrop) {
        if let Some(surf) = &mut self.surface {
            let [x, y] = self.transition.target_pos;
            let [w, h] = self.transition.size_px;
            surf.set_shared_backdrop(bd, x, y, w, h);
        }
    }

    pub fn active_monitor_id(&self) -> Option<&str> {
        if self.is_visible() && !self.flyout_monitor_id.is_empty() {
            Some(self.flyout_monitor_id.as_str())
        } else {
            None
        }
    }

    pub fn close_flyout(&mut self) {
        if !self.flyout_monitor_id.is_empty() {
            self.closed_monitor_id = self.flyout_monitor_id.clone();
        }
        self.closed_at = Some(Instant::now());
        if self.flyout_open && self.surface.is_some() {
            self.transition.start_close();
            self.hits.clear();
            self.cursor_local = None;
            self.menu_open = false;
        } else {
            self.close_immediately();
        }
    }

    pub fn close_immediately(&mut self) {
        if !self.flyout_monitor_id.is_empty() {
            self.closed_monitor_id = self.flyout_monitor_id.clone();
        }
        if self.flyout_open || self.transition.closing {
            self.closed_at = Some(Instant::now());
        }
        self.flyout_open = false;
        self.transition.closing = false;
        self.surface = None;
        self.hits.clear();
        self.icon_cache.clear();
        self.cursor_local = None;
        self.scroll_y = 0.0;
        self.max_scroll_y = 0.0;
        self.menu_open = false;
    }

    pub fn handle_deactivate(&mut self, hwnd_raw: isize) {
        if self.owns_hwnd(hwnd_raw) && !self.menu_open {
            self.close_flyout();
        }
    }

    pub fn handle_key(&mut self, hwnd_raw: isize, vk: u16) -> bool {
        if self.owns_hwnd(hwnd_raw) && vk == 0x1B {
            self.close_flyout();
            return true;
        }
        false
    }

    pub fn refresh_apps(&mut self) {
        self.apps = enumerate_system_tray_apps();
        self.icon_cache.clear();
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);
    }

    fn should_suppress_reopen(&self, monitor_id: &str) -> bool {
        if self.flyout_open && self.flyout_monitor_id == monitor_id {
            return true;
        }
        self.closed_monitor_id == monitor_id
            && self
                .closed_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(280))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn toggle_flyout(
        &mut self,
        device: &Arc<RenderDevice>,
        monitor: &MonitorInfo,
        position: DockPosition,
        dock_rect: DockRect,
        pill_center_x_dip: f32,
        pill_center_y_dip: f32,
        initial_backdrop: Option<&SharedBackdrop>,
    ) -> Result<()> {
        if self.flyout_open && self.flyout_monitor_id == monitor.id {
            if !self.transition.closing {
                self.close_flyout();
            }
            return Ok(());
        }
        if self.should_suppress_reopen(&monitor.id) {
            return Ok(());
        }
        self.closed_at = None;

        let scale = monitor.scale_factor.max(0.5);
        let anchor_gx = dock_rect.x + (pill_center_x_dip * scale).round() as i32;
        let anchor_gy = dock_rect.y + (pill_center_y_dip * scale).round() as i32;
        let pl = compute_flyout_placement(
            monitor,
            position,
            dock_rect,
            pill_center_x_dip,
            pill_center_y_dip,
            FLYOUT_W_DIP,
            FLYOUT_H_DIP,
            FLYOUT_PAD_DIP,
        );
        self.transition.start_open(&pl);

        self.deactivated_flag.store(false, Ordering::Release);
        let mut surface = CompositionSurface::new(
            device.clone(),
            "MiniGlassDockTrayFlyout",
            "MiniGlass System Tray",
            WindowPlacement {
                x: self.transition.last_pos[0],
                y: self.transition.last_pos[1],
                width: pl.width,
                height: pl.height,
                topmost: true,
                click_through: false,
                no_activate: false,
            },
            monitor.scale_factor,
            Some(make_deactivate_callback(self.deactivated_flag.clone())),
        )?;
        if let Some(bd) = initial_backdrop {
            surface.set_shared_backdrop(bd, pl.x, pl.y, pl.width, pl.height);
        } else {
            surface.refresh_backdrop_blur_rect(pl.x, pl.y, pl.width, pl.height, 2);
        }
        surface.show();
        force_foreground(surface.hwnd);
        self.deactivated_flag.store(false, Ordering::Release);
        self.opened_at = Instant::now();

        self.icon_cache.clear();
        self.apps = enumerate_system_tray_apps();
        self.scroll_y = 0.0;
        self.max_scroll_y = 0.0;
        self.anchor_screen = [anchor_gx, anchor_gy];
        self.surface = Some(surface);
        self.monitor = Some(monitor.clone());
        self.flyout_open = true;
        self.flyout_monitor_id = monitor.id.clone();
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_mouse(
        &mut self,
        hwnd_raw: isize,
        msg: u32,
        x_px: i32,
        y_px: i32,
        wheel_delta: i16,
        device: &Arc<RenderDevice>,
        theme: &GlassMenuTheme,
    ) -> bool {
        if !self.owns_hwnd(hwnd_raw) {
            return false;
        }
        let scale = self
            .monitor
            .as_ref()
            .map(|m| m.scale_factor.max(0.5))
            .unwrap_or(1.0);
        let dip_x = x_px as f32 / scale;
        let dip_y = y_px as f32 / scale;
        self.cursor_local = Some([dip_x, dip_y]);

        if msg == WM_MOUSEWHEEL {
            let step = -(wheel_delta as f32 / 120.0) * 44.0;
            self.scroll_y = (self.scroll_y + step).clamp(0.0, self.max_scroll_y);
            return true;
        }
        if msg == WM_MOUSEMOVE {
            return true;
        }
        if msg != WM_LBUTTONUP && msg != WM_RBUTTONUP {
            return false;
        }

        let Some(hit) = self
            .hits
            .iter()
            .rev()
            .find(|h| {
                dip_x >= h.rect[0]
                    && dip_x <= h.rect[0] + h.rect[2]
                    && dip_y >= h.rect[1]
                    && dip_y <= h.rect[1] + h.rect[3]
            })
            .cloned()
        else {
            return false;
        };

        match hit.kind {
            TrayHitKind::Refresh => {
                self.refresh_apps();
                true
            }
            TrayHitKind::OpenNative => {
                let [ax, ay] = self.anchor_screen;
                self.close_flyout();
                let _ = open_native_tray_overflow(ax, ay);
                true
            }
            TrayHitKind::AppRow(idx) => {
                let Some(app) = self.apps.get(idx).cloned() else {
                    return false;
                };
                let Some(hwnd) = self.surface.as_ref().map(|s| s.hwnd) else {
                    return false;
                };
                if msg == WM_LBUTTONUP {
                    if invoke_tray_app_action(&app, TrayInvokeAction::OpenOrFocus) {
                        self.close_flyout();
                    } else {
                        force_foreground(hwnd);
                        self.deactivated_flag.store(false, Ordering::Release);
                    }
                    return true;
                }

                self.menu_open = true;
                let choice = show_tray_app_context_menu(device, theme, &app);
                self.menu_open = false;
                self.deactivated_flag.store(false, Ordering::Release);

                match choice {
                    Some(TrayAppMenuChoice::OpenFocus) => {
                        if invoke_tray_app_action(&app, TrayInvokeAction::OpenOrFocus) {
                            self.close_flyout();
                        } else {
                            force_foreground(hwnd);
                            self.deactivated_flag.store(false, Ordering::Release);
                        }
                    }
                    Some(TrayAppMenuChoice::NativeContextMenu) => {
                        if invoke_tray_app_action(&app, TrayInvokeAction::NativeRightClick) {
                            self.close_flyout();
                        } else {
                            force_foreground(hwnd);
                            self.deactivated_flag.store(false, Ordering::Release);
                        }
                    }
                    Some(TrayAppMenuChoice::NativeAction) => {
                        if invoke_tray_app_action(&app, TrayInvokeAction::NativeLeftClick) {
                            self.close_flyout();
                        } else {
                            force_foreground(hwnd);
                            self.deactivated_flag.store(false, Ordering::Release);
                        }
                    }
                    Some(TrayAppMenuChoice::CloseApp) => {
                        let _ = close_tray_app(&app);
                        std::thread::sleep(std::time::Duration::from_millis(80));
                        self.refresh_apps();
                        force_foreground(hwnd);
                        self.deactivated_flag.store(false, Ordering::Release);
                    }
                    None => {
                        force_foreground(hwnd);
                        self.deactivated_flag.store(false, Ordering::Release);
                    }
                }
                true
            }
        }
    }

    pub fn render_flyout(
        &mut self,
        tokens: &ThemeTokens,
        accent: [f32; 4],
        popup_opacity: f32,
        time_sec: f32,
        dt: f32,
    ) -> Result<bool> {
        if !self.flyout_open {
            return Ok(false);
        }
        let Some(surf) = self.surface.as_mut() else {
            return Ok(false);
        };
        let scale = self
            .monitor
            .as_ref()
            .map(|m| m.scale_factor.max(0.5))
            .unwrap_or(1.0);
        let sw = surf.width as f32;
        let sh = surf.height as f32;
        let pad_px = FLYOUT_PAD_DIP * scale;

        let mut glass = make_glass_uniforms_from_theme(
            tokens,
            accent,
            sw,
            sh,
            [
                pad_px,
                pad_px,
                (sw - pad_px * 2.0).max(20.0),
                (sh - pad_px * 2.0).max(20.0),
            ],
            18.0 * scale,
            time_sec,
            0.12,
            [sw * 0.5, sh * 0.25],
        );
        apply_surface_opacity(&mut glass, tokens, popup_opacity);

        let (animating, fade, finished_closing) =
            self.transition.step_and_apply(surf, scale, dt, &mut glass);
        if finished_closing {
            self.close_immediately();
            return Ok(false);
        }
        let origin_sample = self.transition.current_sample();

        let dwrite = surf.device.dwrite_factory.clone();
        let apps = &self.apps;
        let icon_cache = &mut self.icon_cache;
        let cursor = self.cursor_local;
        let hits = &mut self.hits;
        hits.clear();

        let list_view_h = FLYOUT_H_DIP - 68.0;
        let total_content_h = apps.len() as f32 * ROW_H_DIP;
        self.max_scroll_y = (total_content_h - list_view_h).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);
        let scroll_y = self.scroll_y;

        surf.render_frame(&[glass], |ctx, _dip_w, _dip_h| {
            let xform_pushed = push_origin_transform(ctx, origin_sample);
            let pushed = push_opacity_layer(ctx, fade);
            draw_tray_flyout_d2d(
                ctx,
                &dwrite,
                tokens,
                accent,
                apps,
                icon_cache,
                cursor,
                scroll_y,
                list_view_h,
                hits,
            );
            pop_opacity_layer(ctx, pushed);
            pop_origin_transform(ctx, xform_pushed);
        })?;
        Ok(animating)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayAppMenuChoice {
    OpenFocus = 1,
    NativeContextMenu = 2,
    NativeAction = 3,
    CloseApp = 4,
}

fn show_tray_app_context_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    app: &SystemTrayApp,
) -> Option<TrayAppMenuChoice> {
    let items = vec![
        MenuItem::header(app.name.clone()),
        MenuItem::separator(),
        MenuItem::action(TrayAppMenuChoice::OpenFocus as u32, "Open / Focus Window")
            .with_icon(MenuIcon::External),
        MenuItem::action(
            TrayAppMenuChoice::NativeContextMenu as u32,
            "Open Native Tray Menu (Right-Click)",
        )
        .with_icon(MenuIcon::More),
        MenuItem::action(
            TrayAppMenuChoice::NativeAction as u32,
            "Trigger Native Tray Action (Left-Click)",
        )
        .with_icon(MenuIcon::Sparkles),
        MenuItem::separator(),
        MenuItem::action(
            TrayAppMenuChoice::CloseApp as u32,
            format!("Close {}", app.name),
        )
        .with_icon(MenuIcon::Close)
        .danger(true),
    ];

    match show_glass_context_menu(device, theme, &items, None)? {
        1 => Some(TrayAppMenuChoice::OpenFocus),
        2 => Some(TrayAppMenuChoice::NativeContextMenu),
        3 => Some(TrayAppMenuChoice::NativeAction),
        4 => Some(TrayAppMenuChoice::CloseApp),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tray_flyout_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    apps: &[SystemTrayApp],
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    cursor: Option<[f32; 2]>,
    scroll_y: f32,
    list_view_h: f32,
    hits: &mut Vec<TrayHit>,
) {
    let px = FLYOUT_PAD_DIP + 14.0;
    let py = FLYOUT_PAD_DIP + 12.0;
    let pw = FLYOUT_W_DIP - 28.0;
    let pri = tokens.text_primary;
    let sec = tokens.text_secondary;
    let border = hairline_color(tokens, 0.22);
    let hover_bg = surface_fill(tokens, 0.08);
    let btn_bg = surface_fill(tokens, 0.06);

    draw_text(
        ctx,
        dwrite,
        &format!("System Tray ({})", apps.len()),
        [px, py + 2.0, pw - 118.0, 20.0],
        13.2,
        600,
        pri,
        false,
        false,
    );

    let win_btn = [px + pw - 114.0, py, 54.0, 22.0];
    let win_hov = pt_in(cursor, win_btn);
    draw_glass_pill(
        ctx,
        win_btn,
        7.0,
        if win_hov { hover_bg } else { btn_bg },
        border,
        0.75,
    );
    draw_text_centered(ctx, dwrite, "Win ^", win_btn, 10.6, 600, sec);
    hits.push(TrayHit {
        rect: win_btn,
        kind: TrayHitKind::OpenNative,
    });

    let ref_btn = [px + pw - 54.0, py, 54.0, 22.0];
    let ref_hov = pt_in(cursor, ref_btn);
    draw_glass_pill(
        ctx,
        ref_btn,
        7.0,
        if ref_hov { hover_bg } else { btn_bg },
        border,
        0.75,
    );
    draw_text_centered(ctx, dwrite, "Refresh", ref_btn, 10.6, 600, sec);
    hits.push(TrayHit {
        rect: ref_btn,
        kind: TrayHitKind::Refresh,
    });

    let list_top = py + 30.0;
    draw_hairline_h(ctx, px, list_top, pw, border);
    let list_y = list_top + 6.0;

    if apps.is_empty() {
        draw_text_centered(
            ctx,
            dwrite,
            "No background tray apps detected.\nClick 'Win ^' for native Windows overflow.",
            [px, list_y + 40.0, pw, 60.0],
            11.8,
            500,
            sec,
        );
        return;
    }

    unsafe {
        let clip_rect = windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
            left: px - 2.0,
            top: list_y,
            right: px + pw + 2.0,
            bottom: list_y + list_view_h,
        };
        ctx.PushAxisAlignedClip(
            &clip_rect,
            windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
    }

    for (idx, app) in apps.iter().enumerate() {
        let row_y = list_y + idx as f32 * ROW_H_DIP - scroll_y;
        if row_y + ROW_H_DIP < list_y || row_y > list_y + list_view_h {
            continue;
        }
        let row_r = [px, row_y + 1.0, pw, ROW_H_DIP - 4.0];
        let hovered = pt_in(cursor, row_r)
            && cursor.is_some_and(|[_, cy]| cy >= list_y && cy <= list_y + list_view_h);
        if hovered {
            draw_glass_pill(
                ctx,
                row_r,
                9.0,
                [accent[0], accent[1], accent[2], if tokens.dark { 0.16 } else { 0.12 }],
                [accent[0], accent[1], accent[2], 0.28],
                0.75,
            );
        } else {
            draw_glass_pill(ctx, row_r, 9.0, surface_fill(tokens, 0.03), [0.0; 4], 0.0);
        }

        let icon_rect = [row_r[0] + 8.0, row_r[1] + 6.0, 20.0, 20.0];
        let cache_key = app.exe_path.to_ascii_lowercase();
        if !icon_cache.contains_key(&cache_key) {
            let mut resolved_bmp = query_process_aumid(app.pid)
                .and_then(|aumid| extract_store_app_icon_bgra(&aumid, 48))
                .and_then(|data| create_bitmap_from_bgra(ctx, data.width, data.height, &data.bgra));
            if resolved_bmp.is_none() {
                resolved_bmp = extract_clean_hicon(0, &app.exe_path, "", 32)
                    .and_then(|ext| create_bitmap_from_hicon(ctx, ext.hicon));
            }
            icon_cache.insert(cache_key.clone(), resolved_bmp);
        }
        if let Some(Some(bmp)) = icon_cache.get(&cache_key) {
            let dest = windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                left: icon_rect[0],
                top: icon_rect[1],
                right: icon_rect[0] + icon_rect[2],
                bottom: icon_rect[1] + icon_rect[3],
            };
            unsafe {
                ctx.DrawBitmap(
                    bmp,
                    Some(&dest),
                    1.0,
                    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                    None,
                    None,
                );
            }
        } else {
            draw_app_icon_fallback(ctx, icon_rect, accent);
        }

        draw_text(
            ctx,
            dwrite,
            &app.name,
            [row_r[0] + 36.0, row_r[1] + 7.0, row_r[2] - 88.0, 18.0],
            12.2,
            500,
            pri,
            false,
            false,
        );
        draw_text(
            ctx,
            dwrite,
            if hovered { "Right-click" } else { "" },
            [row_r[0] + row_r[2] - 72.0, row_r[1] + 8.0, 64.0, 16.0],
            9.8,
            500,
            sec,
            true,
            false,
        );

        let clipped_rect = [
            row_r[0],
            row_r[1].max(list_y),
            row_r[2],
            (row_r[1] + row_r[3]).min(list_y + list_view_h) - row_r[1].max(list_y),
        ];
        if clipped_rect[3] > 2.0 {
            hits.push(TrayHit {
                rect: clipped_rect,
                kind: TrayHitKind::AppRow(idx),
            });
        }
    }

    unsafe {
        ctx.PopAxisAlignedClip();
    }

    let footer_y = list_y + list_view_h + 4.0;
    draw_text(
        ctx,
        dwrite,
        "Click to open  |  Right-click for native menu & actions",
        [px, footer_y, pw, 14.0],
        10.0,
        500,
        sec,
        false,
        false,
    );
}

fn pt_in(pt: Option<[f32; 2]>, r: [f32; 4]) -> bool {
    pt.is_some_and(|[x, y]| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_flyout_suppresses_immediate_reopen_after_close() {
        let mut flyout = DockTrayFlyout {
            flyout_open: true,
            flyout_monitor_id: "DISPLAY1".into(),
            ..Default::default()
        };
        flyout.close_flyout();

        assert!(!flyout.flyout_open);
        assert!(flyout.should_suppress_reopen("DISPLAY1"));
        assert!(!flyout.should_suppress_reopen("DISPLAY2"));

        flyout.closed_at = Some(Instant::now() - Duration::from_millis(320));
        assert!(!flyout.should_suppress_reopen("DISPLAY1"));
    }
}
