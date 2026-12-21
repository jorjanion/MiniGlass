use anyhow::Result;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory1, D2D1_CAP_STYLE_ROUND, D2D1_LINE_JOIN_ROUND,
    D2D1_STROKE_STYLE_PROPERTIES1,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties, DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY,
    DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEMOVE,
};

use miniglass_core::{DockPosition, MonitorInfo, ThemeTokens};
use miniglass_render::d2d_helpers::d2d_color;
use miniglass_render::surface::{make_glass_uniforms_from_theme, WindowMsgCallback};
use miniglass_render::{
    apply_surface_opacity, draw_glass_pill, draw_text, hairline_color, surface_fill,
    CompositionSurface, RenderDevice, SharedBackdrop, WindowPlacement,
};

use crate::layout::DockRect;
use crate::widgets_render::{
    compute_flyout_placement, pop_opacity_layer, push_opacity_layer, FlyoutTransition,
};
use crate::windows_enum::{close_window, focus_window_restore};
use crate::{pt_in_rect, step_hover};

pub const PREVIEW_HOVER_DELAY_MS: u64 = 220;
pub const PREVIEW_EXIT_HYSTERESIS_MS: u64 = 320;
pub const PREVIEW_PAD_DIP: f32 = 10.0;
pub const PREVIEW_CARD_W_DIP: f32 = 216.0;
pub const PREVIEW_CARD_MIN_W_DIP: f32 = 148.0;
pub const PREVIEW_CARD_H_DIP: f32 = 158.0;
pub const PREVIEW_CARD_HEADER_H_DIP: f32 = 28.0;
pub const PREVIEW_CARD_INNER_PAD_DIP: f32 = 8.0;
pub const PREVIEW_CARD_GAP_DIP: f32 = 10.0;
pub const PREVIEW_POPUP_INNER_PAD_DIP: f32 = 10.0;
pub const MAX_PREVIEW_CARDS: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewWindowEntry {
    pub hwnd_raw: isize,
    pub title: String,
    pub is_minimized: bool,
    pub is_foreground: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PreviewCardLayout {
    pub card_rect: [f32; 4],
    pub title_rect: [f32; 4],
    pub close_rect: [f32; 4],
    pub thumb_area_dip: [f32; 4],
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PreviewPopupLayout {
    pub panel_w_dip: f32,
    pub panel_h_dip: f32,
    pub cards: Vec<PreviewCardLayout>,
    pub is_vertical_stack: bool,
}

/// Computes card and panel layout (in DIP) for `WindowPreviewPopup`.
/// Card rectangles include `PREVIEW_PAD_DIP` surface padding so they map directly to surface DIPs.
pub fn compute_preview_layout(
    card_count: usize,
    dock_position: DockPosition,
    max_span_dip: f32,
) -> PreviewPopupLayout {
    let clamped_count = card_count.min(MAX_PREVIEW_CARDS);
    if clamped_count == 0 {
        return PreviewPopupLayout::default();
    }

    let is_vertical_stack = matches!(dock_position, DockPosition::Left | DockPosition::Right);
    let usable_span = max_span_dip.max(220.0);

    if is_vertical_stack {
        let max_cards_fit = (((usable_span - PREVIEW_POPUP_INNER_PAD_DIP * 2.0 + PREVIEW_CARD_GAP_DIP)
            / (PREVIEW_CARD_H_DIP + PREVIEW_CARD_GAP_DIP))
            .floor() as usize)
            .clamp(1, clamped_count);
        let count = clamped_count.min(max_cards_fit);
        let card_w = PREVIEW_CARD_W_DIP;
        let card_h = PREVIEW_CARD_H_DIP;
        let panel_w = PREVIEW_POPUP_INNER_PAD_DIP * 2.0 + card_w;
        let panel_h = PREVIEW_POPUP_INNER_PAD_DIP * 2.0
            + (count as f32) * card_h
            + ((count.saturating_sub(1)) as f32) * PREVIEW_CARD_GAP_DIP;

        let mut cards = Vec::with_capacity(count);
        for i in 0..count {
            let x = PREVIEW_PAD_DIP + PREVIEW_POPUP_INNER_PAD_DIP;
            let y = PREVIEW_PAD_DIP
                + PREVIEW_POPUP_INNER_PAD_DIP
                + (i as f32) * (card_h + PREVIEW_CARD_GAP_DIP);
            cards.push(make_card_layout(x, y, card_w, card_h));
        }

        PreviewPopupLayout {
            panel_w_dip: panel_w,
            panel_h_dip: panel_h,
            cards,
            is_vertical_stack: true,
        }
    } else {
        let max_cards_fit = (((usable_span - PREVIEW_POPUP_INNER_PAD_DIP * 2.0 + PREVIEW_CARD_GAP_DIP)
            / (PREVIEW_CARD_MIN_W_DIP + PREVIEW_CARD_GAP_DIP))
            .floor() as usize)
            .clamp(1, clamped_count);
        let count = clamped_count.min(max_cards_fit);
        let gaps = ((count.saturating_sub(1)) as f32) * PREVIEW_CARD_GAP_DIP;
        let avail_for_cards = (usable_span - PREVIEW_POPUP_INNER_PAD_DIP * 2.0 - gaps).max(PREVIEW_CARD_MIN_W_DIP);
        let card_w = (avail_for_cards / count as f32).clamp(PREVIEW_CARD_MIN_W_DIP, PREVIEW_CARD_W_DIP);
        let card_h = PREVIEW_CARD_H_DIP;
        let panel_w = PREVIEW_POPUP_INNER_PAD_DIP * 2.0 + (count as f32) * card_w + gaps;
        let panel_h = PREVIEW_POPUP_INNER_PAD_DIP * 2.0 + card_h;

        let mut cards = Vec::with_capacity(count);
        for i in 0..count {
            let x = PREVIEW_PAD_DIP
                + PREVIEW_POPUP_INNER_PAD_DIP
                + (i as f32) * (card_w + PREVIEW_CARD_GAP_DIP);
            let y = PREVIEW_PAD_DIP + PREVIEW_POPUP_INNER_PAD_DIP;
            cards.push(make_card_layout(x, y, card_w, card_h));
        }

        PreviewPopupLayout {
            panel_w_dip: panel_w,
            panel_h_dip: panel_h,
            cards,
            is_vertical_stack: false,
        }
    }
}

fn make_card_layout(x: f32, y: f32, w: f32, h: f32) -> PreviewCardLayout {
    let close_sz = 18.0;
    let close_x = x + w - PREVIEW_CARD_INNER_PAD_DIP - close_sz;
    let close_y = y + (PREVIEW_CARD_HEADER_H_DIP - close_sz) * 0.5;
    let title_x = x + PREVIEW_CARD_INNER_PAD_DIP;
    let title_w = (close_x - title_x - 6.0).max(24.0);
    let thumb_x = x + PREVIEW_CARD_INNER_PAD_DIP;
    let thumb_y = y + PREVIEW_CARD_HEADER_H_DIP + 2.0;
    let thumb_w = (w - PREVIEW_CARD_INNER_PAD_DIP * 2.0).max(20.0);
    let thumb_h = (h - PREVIEW_CARD_HEADER_H_DIP - PREVIEW_CARD_INNER_PAD_DIP - 2.0).max(20.0);

    PreviewCardLayout {
        card_rect: [x, y, w, h],
        title_rect: [title_x, y + 4.0, title_w, PREVIEW_CARD_HEADER_H_DIP - 6.0],
        close_rect: [close_x, close_y, close_sz, close_sz],
        thumb_area_dip: [thumb_x, thumb_y, thumb_w, thumb_h],
    }
}

/// Aspect-fits a DWM thumbnail source size into the card's thumbnail area (returning physical px `RECT`).
pub fn fit_thumbnail_rect_px(
    area_dip: [f32; 4],
    src_w: i32,
    src_h: i32,
    scale_factor: f32,
) -> RECT {
    let scale = scale_factor.max(0.5);
    let dest_x = (area_dip[0] * scale).round();
    let dest_y = (area_dip[1] * scale).round();
    let dest_w = (area_dip[2] * scale).round().max(1.0);
    let dest_h = (area_dip[3] * scale).round().max(1.0);

    let (aspect_w, aspect_h) = if src_w > 0 && src_h > 0 {
        (src_w as f32, src_h as f32)
    } else {
        (16.0, 10.0)
    };

    let scale_fit = (dest_w / aspect_w).min(dest_h / aspect_h);
    let fit_w = (aspect_w * scale_fit).round().clamp(1.0, dest_w);
    let fit_h = (aspect_h * scale_fit).round().clamp(1.0, dest_h);

    let left = (dest_x + (dest_w - fit_w) * 0.5).round() as i32;
    let top = (dest_y + (dest_h - fit_h) * 0.5).round() as i32;
    RECT {
        left,
        top,
        right: left + fit_w as i32,
        bottom: top + fit_h as i32,
    }
}

/// Checks if the cursor lies within the popup rect, the icon rect, or the hover corridor bridging them.
pub fn point_in_hover_bridge(
    cursor_px: [i32; 2],
    icon_rect_px: [i32; 4],
    popup_rect_px: [i32; 4],
    dock_position: DockPosition,
) -> bool {
    let [cx, cy] = cursor_px;
    let in_rect = |r: [i32; 4], pad: i32| {
        cx >= r[0] - pad && cx <= r[2] + pad && cy >= r[1] - pad && cy <= r[3] + pad
    };

    if in_rect(popup_rect_px, 6) || in_rect(icon_rect_px, 6) {
        return true;
    }

    let pad = 20;
    let bridge = match dock_position {
        DockPosition::Bottom => [
            icon_rect_px[0].min(popup_rect_px[0]) - pad,
            popup_rect_px[3].min(icon_rect_px[1]) - pad,
            icon_rect_px[2].max(popup_rect_px[2]) + pad,
            icon_rect_px[1].max(popup_rect_px[3]) + pad,
        ],
        DockPosition::Top => [
            icon_rect_px[0].min(popup_rect_px[0]) - pad,
            icon_rect_px[3].min(popup_rect_px[1]) - pad,
            icon_rect_px[2].max(popup_rect_px[2]) + pad,
            popup_rect_px[1].max(icon_rect_px[3]) + pad,
        ],
        DockPosition::Left => [
            icon_rect_px[2].min(popup_rect_px[0]) - pad,
            icon_rect_px[1].min(popup_rect_px[1]) - pad,
            popup_rect_px[0].max(icon_rect_px[2]) + pad,
            icon_rect_px[3].max(popup_rect_px[3]) + pad,
        ],
        DockPosition::Right => [
            popup_rect_px[2].min(icon_rect_px[0]) - pad,
            icon_rect_px[1].min(popup_rect_px[1]) - pad,
            icon_rect_px[0].max(popup_rect_px[2]) + pad,
            icon_rect_px[3].max(popup_rect_px[3]) + pad,
        ],
    };

    in_rect(bridge, 0)
}

#[derive(Debug, Clone)]
pub struct PreviewHoverTarget {
    pub app_key: String,
    pub monitor: MonitorInfo,
    pub dock_position: DockPosition,
    pub dock_rect: DockRect,
    pub anchor_x_dip: f32,
    pub anchor_y_dip: f32,
    pub icon_rect_px: [i32; 4],
    pub windows: Vec<PreviewWindowEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewMouseOutcome {
    None,
    FocusedWindow(isize),
    ClosedWindow(isize),
}

struct RegisteredThumb {
    target_hwnd_raw: isize,
    hthumb: isize,
    source_size: SIZE,
    last_opacity: u8,
    last_visible: bool,
    last_dest: RECT,
}

struct PendingHover {
    target: PreviewHoverTarget,
    started_at: Instant,
}

pub struct WindowPreviewPopup {
    open: bool,
    monitor_id: String,
    monitor: Option<MonitorInfo>,
    dock_position: DockPosition,
    active_app_key: Option<String>,
    active_icon_rect_px: [i32; 4],
    surface: Option<CompositionSurface>,
    windows: Vec<PreviewWindowEntry>,
    layout: PreviewPopupLayout,
    thumbnails: Vec<RegisteredThumb>,
    cursor_local: Option<[f32; 2]>,
    hover_weights: HashMap<String, f32>,
    pending_hover: Option<PendingHover>,
    leave_started_at: Option<Instant>,
    transition: FlyoutTransition,
    queued_middle_clicks: Arc<Mutex<Vec<[i32; 2]>>>,
    skip_next_cb_mbutton: Arc<AtomicBool>,
}

impl Default for WindowPreviewPopup {
    fn default() -> Self {
        Self {
            open: false,
            monitor_id: String::new(),
            monitor: None,
            dock_position: DockPosition::Bottom,
            active_app_key: None,
            active_icon_rect_px: [0; 4],
            surface: None,
            windows: Vec::new(),
            layout: PreviewPopupLayout::default(),
            thumbnails: Vec::new(),
            cursor_local: None,
            hover_weights: HashMap::new(),
            pending_hover: None,
            leave_started_at: None,
            transition: FlyoutTransition::default(),
            queued_middle_clicks: Arc::new(Mutex::new(Vec::new())),
            skip_next_cb_mbutton: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl Drop for WindowPreviewPopup {
    fn drop(&mut self) {
        self.unregister_all_thumbnails();
    }
}

impl WindowPreviewPopup {
    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.hwnd.0 as isize == hwnd_raw)
    }

    pub fn hwnd(&self) -> Option<HWND> {
        self.surface.as_ref().map(|s| s.hwnd)
    }

    pub fn is_visible(&self) -> bool {
        self.open || self.transition.closing
    }

    pub fn is_open_active(&self) -> bool {
        self.open && !self.transition.closing
    }

    pub fn has_pending_hover(&self) -> bool {
        self.pending_hover.is_some()
    }

    pub fn active_monitor_id(&self) -> Option<&str> {
        if self.is_visible() && !self.monitor_id.is_empty() {
            Some(self.monitor_id.as_str())
        } else {
            None
        }
    }

    pub fn window_rect(&self) -> Option<RECT> {
        let surf = self.surface.as_ref()?;
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(surf.hwnd, &mut rect).ok()?;
        }
        Some(rect)
    }

    pub fn apply_shared_backdrop(&mut self, bd: &SharedBackdrop) {
        if let Some(surf) = &mut self.surface {
            let [x, y] = self.transition.target_pos;
            let [w, h] = self.transition.size_px;
            surf.set_shared_backdrop(bd, x, y, w, h);
        }
    }

    pub fn needs_state_tick(&self, cursor_screen: Option<[i32; 2]>) -> bool {
        if let Some(pending) = &self.pending_hover {
            if pending.started_at.elapsed() >= Duration::from_millis(PREVIEW_HOVER_DELAY_MS) {
                return true;
            }
        }
        if self.is_open_active() {
            if let Some(left_at) = self.leave_started_at {
                if left_at.elapsed() >= Duration::from_millis(PREVIEW_EXIT_HYSTERESIS_MS) {
                    return true;
                }
            }
            if let (Some(cursor_px), Some(rect)) = (cursor_screen, self.window_rect()) {
                let popup_arr = [rect.left, rect.top, rect.right, rect.bottom];
                let inside = point_in_hover_bridge(
                    cursor_px,
                    self.active_icon_rect_px,
                    popup_arr,
                    self.dock_position,
                );
                if inside != self.leave_started_at.is_none() {
                    return true;
                }
                if cursor_px[0] >= rect.left
                    && cursor_px[0] <= rect.right
                    && cursor_px[1] >= rect.top
                    && cursor_px[1] <= rect.bottom
                {
                    let scale = self
                        .monitor
                        .as_ref()
                        .map(|m| m.scale_factor.max(0.5))
                        .unwrap_or(1.0);
                    let local = [
                        (cursor_px[0] - rect.left) as f32 / scale,
                        (cursor_px[1] - rect.top) as f32 / scale,
                    ];
                    let moved = self.cursor_local.is_none_or(|[lx, ly]| {
                        (local[0] - lx).abs() > 0.5 || (local[1] - ly).abs() > 0.5
                    });
                    if moved {
                        return true;
                    }
                }
            }
        }
        if let Ok(guard) = self.queued_middle_clicks.lock() {
            if !guard.is_empty() {
                return true;
            }
        }
        false
    }

    pub fn close(&mut self) {
        self.pending_hover = None;
        self.leave_started_at = None;
        if self.open && self.surface.is_some() {
            self.transition.start_close();
            self.cursor_local = None;
        } else {
            self.close_immediately();
        }
    }

    pub fn close_immediately(&mut self) {
        self.unregister_all_thumbnails();
        self.open = false;
        self.transition.closing = false;
        self.active_app_key = None;
        self.surface = None;
        self.monitor = None;
        self.monitor_id.clear();
        self.windows.clear();
        self.layout = PreviewPopupLayout::default();
        self.cursor_local = None;
        self.hover_weights.clear();
        self.pending_hover = None;
        self.leave_started_at = None;
        if let Ok(mut guard) = self.queued_middle_clicks.lock() {
            guard.clear();
        }
    }

    pub fn handle_key(&mut self, hwnd_raw: isize, vk: u16) -> bool {
        if self.owns_hwnd(hwnd_raw) && vk == 0x1B {
            self.close();
            return true;
        }
        false
    }

    /// Processes any queued middle-clicks delivered through the surface WndProc callback.
    pub fn drain_queued_middle_clicks(&mut self) -> Vec<isize> {
        let clicks: Vec<[i32; 2]> = match self.queued_middle_clicks.lock() {
            Ok(mut guard) => std::mem::take(&mut *guard),
            Err(_) => Vec::new(),
        };
        let mut closed = Vec::new();
        for [x_px, y_px] in clicks {
            if let PreviewMouseOutcome::ClosedWindow(hwnd) =
                self.handle_middle_click_at(x_px, y_px)
            {
                closed.push(hwnd);
            }
        }
        closed
    }

    /// Updates hover state each frame, opening after 220ms hover delay or closing after exit hysteresis.
    pub fn update_hover(
        &mut self,
        device: &Arc<RenderDevice>,
        enabled: bool,
        target: Option<PreviewHoverTarget>,
        cursor_screen: Option<[i32; 2]>,
        backdrop: Option<&SharedBackdrop>,
    ) -> Result<bool> {
        if !enabled {
            if self.is_visible() || self.pending_hover.is_some() {
                self.close_immediately();
                return Ok(true);
            }
            return Ok(false);
        }

        if let Some(target) = target {
            if target.windows.is_empty() {
                self.pending_hover = None;
            } else if self.is_open_active()
                && self.active_app_key.as_deref() == Some(target.app_key.as_str())
                && self.monitor_id == target.monitor.id
            {
                self.pending_hover = None;
                self.leave_started_at = None;
                self.active_icon_rect_px = target.icon_rect_px;
                if self.windows != target.windows {
                    self.open_or_switch(device, target, backdrop)?;
                    return Ok(true);
                }
                return Ok(false);
            } else if self.is_open_active() {
                // Already previewing another app: switch immediately for crisp taskbar feel.
                self.pending_hover = None;
                self.leave_started_at = None;
                self.open_or_switch(device, target, backdrop)?;
                return Ok(true);
            } else {
                let same_pending = self.pending_hover.as_ref().is_some_and(|p| {
                    p.target.app_key == target.app_key && p.target.monitor.id == target.monitor.id
                });
                if same_pending {
                    if let Some(p) = self.pending_hover.as_mut() {
                        p.target = target;
                        if p.started_at.elapsed() >= Duration::from_millis(PREVIEW_HOVER_DELAY_MS) {
                            let ready = self.pending_hover.take().expect("pending hover");
                            self.open_or_switch(device, ready.target, backdrop)?;
                            return Ok(true);
                        }
                    }
                } else {
                    self.pending_hover = Some(PendingHover {
                        target,
                        started_at: Instant::now(),
                    });
                }
                return Ok(false);
            }
        } else {
            self.pending_hover = None;
        }

        // Cursor is not currently over an app slot with windows. Check popup / bridge hysteresis.
        if self.is_open_active() {
            let keep_open = if let (Some(cursor_px), Some(rect)) = (cursor_screen, self.window_rect()) {
                let popup_arr = [rect.left, rect.top, rect.right, rect.bottom];
                if cursor_px[0] >= rect.left
                    && cursor_px[0] <= rect.right
                    && cursor_px[1] >= rect.top
                    && cursor_px[1] <= rect.bottom
                {
                    let scale = self
                        .monitor
                        .as_ref()
                        .map(|m| m.scale_factor.max(0.5))
                        .unwrap_or(1.0);
                    self.cursor_local = Some([
                        (cursor_px[0] - rect.left) as f32 / scale,
                        (cursor_px[1] - rect.top) as f32 / scale,
                    ]);
                } else {
                    self.cursor_local = None;
                }
                point_in_hover_bridge(
                    cursor_px,
                    self.active_icon_rect_px,
                    popup_arr,
                    self.dock_position,
                )
            } else {
                false
            };

            if keep_open {
                self.leave_started_at = None;
            } else {
                let left_at = self.leave_started_at.get_or_insert_with(Instant::now);
                if left_at.elapsed() >= Duration::from_millis(PREVIEW_EXIT_HYSTERESIS_MS) {
                    self.close();
                    return Ok(true);
                }
            }
        }

        Ok(false)
    }

    fn open_or_switch(
        &mut self,
        device: &Arc<RenderDevice>,
        target: PreviewHoverTarget,
        backdrop: Option<&SharedBackdrop>,
    ) -> Result<()> {
        self.unregister_all_thumbnails();

        let scale = target.monitor.scale_factor.max(0.5);
        let max_span_dip = match target.dock_position {
            DockPosition::Bottom | DockPosition::Top => {
                (target.monitor.width as f32 / scale - 40.0).max(260.0)
            }
            DockPosition::Left | DockPosition::Right => {
                (target.monitor.height as f32 / scale - 40.0).max(240.0)
            }
        };

        let layout = compute_preview_layout(
            target.windows.len(),
            target.dock_position,
            max_span_dip,
        );
        if layout.cards.is_empty() {
            self.close_immediately();
            return Ok(());
        }

        let pl = compute_flyout_placement(
            &target.monitor,
            target.dock_position,
            target.dock_rect,
            target.anchor_x_dip,
            target.anchor_y_dip,
            layout.panel_w_dip,
            layout.panel_h_dip,
            PREVIEW_PAD_DIP,
        );

        let reusing_surface = self.open
            && !self.transition.closing
            && self.surface.is_some()
            && self.monitor_id == target.monitor.id;

        if reusing_surface {
            if let Some(surf) = &mut self.surface {
                surf.set_bounds(pl.x, pl.y, pl.width, pl.height, scale)?;
                if let Some(bd) = backdrop {
                    surf.set_shared_backdrop(bd, pl.x, pl.y, pl.width, pl.height);
                }
                self.transition.snap_open(&pl);
            }
        } else {
            self.surface = None;
            self.transition.start_open(&pl);

            let q_mbutton = self.queued_middle_clicks.clone();
            let skip_cb = self.skip_next_cb_mbutton.clone();
            let cb: WindowMsgCallback = Box::new(move |_hwnd: HWND, msg: u32, _wparam: WPARAM, lparam: LPARAM| {
                if msg == WM_MBUTTONUP {
                    if skip_cb.swap(false, Ordering::AcqRel) {
                        return Some(LRESULT(0));
                    }
                    let x = (lparam.0 & 0xFFFF) as i16 as i32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    if let Ok(mut guard) = q_mbutton.lock() {
                        guard.push([x, y]);
                    }
                    return Some(LRESULT(0));
                }
                None
            });

            let mut surface = CompositionSurface::new(
                device.clone(),
                "MiniGlassWindowPreviewPopup",
                "MiniGlass Window Preview",
                WindowPlacement {
                    x: self.transition.last_pos[0],
                    y: self.transition.last_pos[1],
                    width: pl.width,
                    height: pl.height,
                    topmost: true,
                    click_through: false,
                    no_activate: true,
                },
                scale,
                Some(cb),
            )?;
            if let Some(bd) = backdrop {
                surface.set_shared_backdrop(bd, pl.x, pl.y, pl.width, pl.height);
            }
            surface.show();
            self.surface = Some(surface);
        }

        self.open = true;
        self.monitor_id = target.monitor.id.clone();
        self.monitor = Some(target.monitor);
        self.dock_position = target.dock_position;
        self.active_app_key = Some(target.app_key);
        self.active_icon_rect_px = target.icon_rect_px;
        self.windows = target.windows;
        self.layout = layout;
        self.leave_started_at = None;
        self.hover_weights.clear();

        self.register_thumbnails(scale);
        Ok(())
    }

    fn unregister_all_thumbnails(&mut self) {
        for thumb in self.thumbnails.drain(..) {
            if thumb.hthumb != 0 {
                unsafe {
                    let _ = DwmUnregisterThumbnail(thumb.hthumb);
                }
            }
        }
    }

    fn register_thumbnails(&mut self, scale: f32) {
        self.unregister_all_thumbnails();
        let Some(surf) = self.surface.as_ref() else {
            return;
        };
        let popup_hwnd = surf.hwnd;
        let init_alpha = self.transition.current_sample().opacity.clamp(0.0, 1.0);
        let init_opacity = (init_alpha * 255.0).round() as u8;
        let init_visible = init_alpha > 0.05;

        for (win, card) in self.windows.iter().zip(self.layout.cards.iter()) {
            if win.hwnd_raw == 0 {
                continue;
            }
            let src_hwnd = HWND(win.hwnd_raw as *mut _);
            let hthumb = match unsafe { DwmRegisterThumbnail(popup_hwnd, src_hwnd) } {
                Ok(h) if h != 0 => h,
                _ => continue,
            };
            let source_size = unsafe { DwmQueryThumbnailSourceSize(hthumb).unwrap_or_default() };
            let dest = fit_thumbnail_rect_px(
                card.thumb_area_dip,
                source_size.cx,
                source_size.cy,
                scale,
            );
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION
                    | DWM_TNP_VISIBLE
                    | DWM_TNP_OPACITY
                    | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: dest,
                rcSource: RECT::default(),
                opacity: init_opacity,
                fVisible: BOOL::from(init_visible),
                fSourceClientAreaOnly: BOOL(0),
            };
            unsafe {
                let _ = DwmUpdateThumbnailProperties(hthumb, &props);
            }
            self.thumbnails.push(RegisteredThumb {
                target_hwnd_raw: win.hwnd_raw,
                hthumb,
                source_size,
                last_opacity: init_opacity,
                last_visible: init_visible,
                last_dest: dest,
            });
        }
    }

    fn sync_thumbnail_properties(&mut self, alpha: f32, scale: f32) {
        let opacity = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        let visible = alpha > 0.05;

        for thumb in &mut self.thumbnails {
            let Some(idx) = self
                .windows
                .iter()
                .position(|w| w.hwnd_raw == thumb.target_hwnd_raw)
            else {
                continue;
            };
            let Some(card) = self.layout.cards.get(idx) else {
                continue;
            };
            if let Ok(sz) = unsafe { DwmQueryThumbnailSourceSize(thumb.hthumb) } {
                if sz.cx > 0 && sz.cy > 0 {
                    thumb.source_size = sz;
                }
            }
            let dest = fit_thumbnail_rect_px(
                card.thumb_area_dip,
                thumb.source_size.cx,
                thumb.source_size.cy,
                scale,
            );
            if dest != thumb.last_dest
                || opacity != thumb.last_opacity
                || visible != thumb.last_visible
            {
                let props = DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_RECTDESTINATION
                        | DWM_TNP_VISIBLE
                        | DWM_TNP_OPACITY
                        | DWM_TNP_SOURCECLIENTAREAONLY,
                    rcDestination: dest,
                    rcSource: RECT::default(),
                    opacity,
                    fVisible: BOOL::from(visible),
                    fSourceClientAreaOnly: BOOL(0),
                };
                unsafe {
                    let _ = DwmUpdateThumbnailProperties(thumb.hthumb, &props);
                }
                thumb.last_dest = dest;
                thumb.last_opacity = opacity;
                thumb.last_visible = visible;
            }
        }
    }

    fn handle_middle_click_at(&mut self, x_px: i32, y_px: i32) -> PreviewMouseOutcome {
        let scale = self
            .monitor
            .as_ref()
            .map(|m| m.scale_factor.max(0.5))
            .unwrap_or(1.0);
        let pt = Some([x_px as f32 / scale, y_px as f32 / scale]);
        for (idx, card) in self.layout.cards.iter().enumerate() {
            if pt_in_rect(pt, card.card_rect) {
                if let Some(win) = self.windows.get(idx) {
                    let hwnd = win.hwnd_raw;
                    close_window(hwnd);
                    return PreviewMouseOutcome::ClosedWindow(hwnd);
                }
            }
        }
        PreviewMouseOutcome::None
    }

    pub fn handle_mouse(
        &mut self,
        hwnd_raw: isize,
        msg: u32,
        x_px: i32,
        y_px: i32,
    ) -> PreviewMouseOutcome {
        if !self.owns_hwnd(hwnd_raw) || !self.is_open_active() {
            return PreviewMouseOutcome::None;
        }
        let scale = self
            .monitor
            .as_ref()
            .map(|m| m.scale_factor.max(0.5))
            .unwrap_or(1.0);
        let dip_pt = [x_px as f32 / scale, y_px as f32 / scale];
        self.cursor_local = Some(dip_pt);
        self.leave_started_at = None;

        if msg == WM_MOUSEMOVE {
            return PreviewMouseOutcome::None;
        }
        if msg == WM_MBUTTONUP {
            self.skip_next_cb_mbutton.store(true, Ordering::Release);
            return self.handle_middle_click_at(x_px, y_px);
        }
        if msg == WM_LBUTTONUP {
            for (idx, card) in self.layout.cards.iter().enumerate() {
                if pt_in_rect(Some(dip_pt), card.close_rect) {
                    if let Some(win) = self.windows.get(idx) {
                        let hwnd = win.hwnd_raw;
                        close_window(hwnd);
                        return PreviewMouseOutcome::ClosedWindow(hwnd);
                    }
                }
                if pt_in_rect(Some(dip_pt), card.card_rect) {
                    if let Some(win) = self.windows.get(idx) {
                        let hwnd = win.hwnd_raw;
                        focus_window_restore(hwnd);
                        self.close();
                        return PreviewMouseOutcome::FocusedWindow(hwnd);
                    }
                }
            }
        }
        PreviewMouseOutcome::None
    }

    pub fn render(
        &mut self,
        tokens: &ThemeTokens,
        accent: [f32; 4],
        popup_opacity: f32,
        time_sec: f32,
        dt: f32,
    ) -> Result<bool> {
        if !self.is_visible() {
            return Ok(false);
        }
        let scale = self
            .monitor
            .as_ref()
            .map(|m| m.scale_factor.max(0.5))
            .unwrap_or(1.0);

        let (mut anim, alpha, finished_closing) = {
            let Some(surf) = self.surface.as_mut() else {
                self.close_immediately();
                return Ok(false);
            };
            let sw = surf.width as f32;
            let sh = surf.height as f32;
            let pad_px = PREVIEW_PAD_DIP * scale;
            let panel_w_px = (sw - pad_px * 2.0).max(20.0);
            let panel_h_px = (sh - pad_px * 2.0).max(20.0);
            let cursor_px = self
                .cursor_local
                .map(|[x, y]| [x * scale, y * scale])
                .unwrap_or([sw * 0.5, sh * 0.5]);

            let mut glass = make_glass_uniforms_from_theme(
                tokens,
                accent,
                sw,
                sh,
                [pad_px, pad_px, panel_w_px, panel_h_px],
                (tokens.corner_radius * 0.85 * scale).min(18.0 * scale),
                time_sec,
                if self.cursor_local.is_some() { 0.85 } else { 0.25 },
                cursor_px,
            );
            apply_surface_opacity(&mut glass, tokens, popup_opacity);

            let (tr_anim, t, finished) = self.transition.step_and_apply(surf, scale, dt, &mut glass);
            let dwrite = surf.device.dwrite_factory.clone();
            let d2d_factory = surf.device.d2d_factory.clone();
            let windows = &self.windows;
            let layout = &self.layout;
            let cursor_local = self.cursor_local;
            let hover_weights = &mut self.hover_weights;
            let mut card_anim = false;

            let _ = surf.render_frame_deferred_commit(&[glass], |ctx, _dip_w, _dip_h| {
                let pushed = push_opacity_layer(ctx, t);
                draw_preview_cards_d2d(
                    ctx,
                    &dwrite,
                    &d2d_factory,
                    windows,
                    layout,
                    tokens,
                    accent,
                    cursor_local,
                    dt,
                    hover_weights,
                    &mut card_anim,
                );
                pop_opacity_layer(ctx, pushed);
            })?;

            (tr_anim || card_anim, t, finished)
        };

        if finished_closing {
            self.close_immediately();
            return Ok(false);
        }

        self.sync_thumbnail_properties(alpha, scale);
        if self.transition.closing {
            anim = true;
        }
        Ok(anim)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_preview_cards_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    windows: &[PreviewWindowEntry],
    layout: &PreviewPopupLayout,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    cursor_local: Option<[f32; 2]>,
    dt: f32,
    hover_weights: &mut HashMap<String, f32>,
    any_animating: &mut bool,
) {
    let base_fill = surface_fill(tokens, 0.08);
    let hover_fill = surface_fill(tokens, 0.16);
    let thumb_well = surface_fill(tokens, 0.10);
    let base_border = hairline_color(tokens, 0.16);

    for (idx, (win, card)) in windows.iter().zip(layout.cards.iter()).enumerate() {
        let card_hovered = pt_in_rect(cursor_local, card.card_rect);
        let close_hovered = pt_in_rect(cursor_local, card.close_rect);
        let h_card = step_hover(
            hover_weights,
            &format!("pcard:{idx}"),
            card_hovered,
            dt,
            any_animating,
        );
        let h_close = step_hover(
            hover_weights,
            &format!("pclose:{idx}"),
            close_hovered,
            dt,
            any_animating,
        );

        let fill = [
            base_fill[0] + (hover_fill[0] - base_fill[0]) * h_card,
            base_fill[1] + (hover_fill[1] - base_fill[1]) * h_card,
            base_fill[2] + (hover_fill[2] - base_fill[2]) * h_card,
            base_fill[3] + (hover_fill[3] - base_fill[3]) * h_card,
        ];
        let border = if win.is_foreground || h_card > 0.05 {
            let mix = if win.is_foreground {
                (0.45 + 0.35 * h_card).min(0.85)
            } else {
                0.55 * h_card
            };
            [accent[0], accent[1], accent[2], mix]
        } else {
            base_border
        };

        draw_glass_pill(ctx, card.card_rect, 10.0, fill, border, 0.9);

        // Subtle backdrop well behind the DWM thumbnail rect
        draw_glass_pill(
            ctx,
            card.thumb_area_dip,
            7.0,
            [thumb_well[0], thumb_well[1], thumb_well[2], thumb_well[3] * 0.75],
            hairline_color(tokens, 0.10),
            0.6,
        );

        let title = if win.title.trim().is_empty() {
            "Window"
        } else {
            win.title.trim()
        };
        draw_text(
            ctx,
            dwrite,
            title,
            card.title_rect,
            10.5,
            if win.is_foreground { 600 } else { 500 },
            tokens.text_primary,
            false,
            false,
        );

        // Close button (`×`)
        let close_bg = if h_close > 0.01 {
            [0.92, 0.32, 0.34, 0.78 * h_close]
        } else {
            [0.0; 4]
        };
        if h_close > 0.01 {
            draw_glass_pill(ctx, card.close_rect, 5.5, close_bg, [0.0; 4], 0.0);
        }
        let close_col = if h_close > 0.25 {
            [1.0, 1.0, 1.0, 0.96]
        } else {
            [
                tokens.text_secondary[0],
                tokens.text_secondary[1],
                tokens.text_secondary[2],
                0.65 + 0.30 * h_card,
            ]
        };
        draw_close_x_icon(ctx, d2d_factory, card.close_rect, close_col);
    }
}

fn draw_close_x_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let pad = (rect[2].min(rect[3]) * 0.28).max(4.5);
    let x1 = rect[0] + pad;
    let y1 = rect[1] + pad;
    let x2 = rect[0] + rect[2] - pad;
    let y2 = rect[1] + rect[3] - pad;
    unsafe {
        let stroke = d2d_factory
            .CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )
            .ok();
        let brush = ctx.CreateSolidColorBrush(&d2d_color(color), None).ok();
        if let (Some(brush), Some(stroke)) = (brush, stroke) {
            ctx.DrawLine(
                D2D_POINT_2F { x: x1, y: y1 },
                D2D_POINT_2F { x: x2, y: y2 },
                &brush,
                1.35,
                &stroke,
            );
            ctx.DrawLine(
                D2D_POINT_2F { x: x2, y: y1 },
                D2D_POINT_2F { x: x1, y: y2 },
                &brush,
                1.35,
                &stroke,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_layout_horizontal_positions_cards_side_by_side_and_fits_max_span() {
        let layout = compute_preview_layout(3, DockPosition::Bottom, 1200.0);
        assert!(!layout.is_vertical_stack);
        assert_eq!(layout.cards.len(), 3);
        assert!((layout.cards[0].card_rect[2] - PREVIEW_CARD_W_DIP).abs() < 0.01);
        assert!(layout.cards[1].card_rect[0] > layout.cards[0].card_rect[0] + layout.cards[0].card_rect[2]);
        assert!(layout.cards[2].card_rect[0] > layout.cards[1].card_rect[0] + layout.cards[1].card_rect[2]);
        assert!((layout.cards[0].card_rect[1] - layout.cards[1].card_rect[1]).abs() < 0.01);

        // Close button lies inside header on right side, thumb area lies below header
        let c0 = &layout.cards[0];
        assert!(c0.close_rect[0] > c0.title_rect[0] + c0.title_rect[2]);
        assert!(c0.thumb_area_dip[1] >= c0.card_rect[1] + PREVIEW_CARD_HEADER_H_DIP);

        // Narrow span shrinks cards smoothly rather than overflowing
        let narrow = compute_preview_layout(4, DockPosition::Top, 680.0);
        assert!(narrow.panel_w_dip <= 680.5);
        assert!(narrow.cards.len() <= 4);
        assert!(narrow.cards[0].card_rect[2] >= PREVIEW_CARD_MIN_W_DIP);
    }

    #[test]
    fn preview_layout_vertical_stacks_cards_and_caps_at_max() {
        let layout = compute_preview_layout(10, DockPosition::Left, 1400.0);
        assert!(layout.is_vertical_stack);
        assert_eq!(layout.cards.len(), MAX_PREVIEW_CARDS);
        assert!(layout.cards[1].card_rect[1] > layout.cards[0].card_rect[1] + layout.cards[0].card_rect[3]);
        assert!((layout.cards[0].card_rect[0] - layout.cards[1].card_rect[0]).abs() < 0.01);

        assert!(compute_preview_layout(0, DockPosition::Bottom, 1200.0).cards.is_empty());
    }

    #[test]
    fn fit_thumbnail_rect_preserves_aspect_ratio_and_centers_in_area() {
        // Landscape 1920x1080 (16:9) inside 200x120 @ 1.0 scale -> width-bound: 200x112
        let r_wide = fit_thumbnail_rect_px([10.0, 40.0, 200.0, 120.0], 1920, 1080, 1.0);
        assert_eq!(r_wide.right - r_wide.left, 200);
        assert!((r_wide.bottom - r_wide.top - 113).abs() <= 1);
        assert!(r_wide.top > 40 && r_wide.bottom < 160);

        // Portrait 900x1800 (1:2) inside 200x120 @ 1.5 scale -> height-bound: 90x180 px
        let r_tall = fit_thumbnail_rect_px([10.0, 40.0, 200.0, 120.0], 900, 1800, 1.5);
        assert_eq!(r_tall.bottom - r_tall.top, 180);
        assert_eq!(r_tall.right - r_tall.left, 90);
        assert_eq!(r_tall.left, 15 + (300 - 90) / 2);

        // Zero source dimensions fall back gracefully without panicking
        let r_zero = fit_thumbnail_rect_px([0.0, 0.0, 160.0, 100.0], 0, 0, 1.0);
        assert_eq!(r_zero.right - r_zero.left, 160);
        assert_eq!(r_zero.bottom - r_zero.top, 100);
    }

    #[test]
    fn hover_bridge_keeps_popup_alive_across_gap_and_exits_outside() {
        let icon = [500, 1020, 542, 1068];
        let popup = [410, 840, 632, 1012];

        // Inside popup
        assert!(point_in_hover_bridge([520, 900], icon, popup, DockPosition::Bottom));
        // Inside icon
        assert!(point_in_hover_bridge([520, 1040], icon, popup, DockPosition::Bottom));
        // In gap between icon and popup
        assert!(point_in_hover_bridge([520, 1016], icon, popup, DockPosition::Bottom));
        // Far outside
        assert!(!point_in_hover_bridge([100, 500], icon, popup, DockPosition::Bottom));
    }
}
