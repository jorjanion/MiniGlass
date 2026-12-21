use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory1, ID2D1StrokeStyle1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE, D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
    D2D1_LINE_JOIN_ROUND, D2D1_STROKE_STYLE_PROPERTIES1,
};
use windows::Win32::Graphics::DirectWrite::{IDWriteFactory, DWRITE_TEXT_METRICS};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetActiveWindow, SetFocus, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, DispatchMessageW, GetCursorPos,
    GetForegroundWindow, GetWindowThreadProcessId, MsgWaitForMultipleObjects, PeekMessageW,
    PostMessageW, PostQuitMessage, SetForegroundWindow, TranslateMessage, ASFW_ANY, MSG, PM_REMOVE,
    QS_ALLINPUT, WM_ACTIVATE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NULL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

use miniglass_core::{cursor_monitor, enumerate_monitors, MiniGlassConfig, MonitorInfo, ThemeTokens};

use crate::animation::{OriginTransition, SpringValue};
use crate::d2d_helpers::{
    create_text_format, d2d_color, draw_folder_icon, draw_gear_icon, draw_glass_pill,
    draw_power_icon, draw_text, draw_widget_icon,
};
use crate::device::RenderDevice;
use crate::surface::{
    apply_surface_opacity, make_glass_uniforms_from_theme, CompositionSurface, RenderOutcome,
    WindowMsgCallback, WindowPlacement,
};
use crate::tokens::{draw_hairline_h, hairline_color, surface_fill};

const SHADOW_PAD_DIP: f32 = 14.0;
const MENU_PAD_X: f32 = 6.0;
const MENU_PAD_Y: f32 = 6.0;
const RADIUS_PANEL: f32 = 16.0;
const RADIUS_ROW: f32 = 9.0;
const HEADER_H: f32 = 24.0;
const ROW_H: f32 = 32.0;
const SEP_H: f32 = 9.0;
const MIN_W: f32 = 196.0;
const MAX_W: f32 = 330.0;

#[derive(Debug, Clone)]
pub struct GlassMenuTheme {
    pub tokens: ThemeTokens,
    pub accent: [f32; 4],
    pub opacity: f32,
}

impl GlassMenuTheme {
    pub fn from_config(cfg: &MiniGlassConfig, accent: [f32; 4]) -> Self {
        Self {
            tokens: ThemeTokens::from_preset(cfg.theme),
            accent,
            opacity: cfg.glass.effective_popups(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuIcon {
    #[default]
    None,
    Check,
    Launcher,
    Settings,
    Plus,
    Edit,
    Trash,
    Close,
    Pin,
    Unpin,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Layout,
    Palette,
    Wallpaper,
    Sparkles,
    Refresh,
    Folder,
    FileText,
    Terminal,
    Monitor,
    Eye,
    Sort,
    Widgets,
    Power,
    Update,
    Restore,
    External,
    Copy,
    Cut,
    Paste,
    Archive,
    Shield,
    Info,
    Undo,
    Window,
    More,
    Exit,
}

#[derive(Debug, Clone)]
pub enum MenuItem {
    Header(String),
    Separator,
    Action {
        id: u32,
        label: String,
        icon: MenuIcon,
        shortcut: Option<String>,
        checked: bool,
        enabled: bool,
        danger: bool,
    },
    Submenu {
        label: String,
        icon: MenuIcon,
        enabled: bool,
        items: Vec<MenuItem>,
    },
}

impl MenuItem {
    pub fn header(label: impl Into<String>) -> Self {
        Self::Header(label.into())
    }

    pub fn separator() -> Self {
        Self::Separator
    }

    pub fn action(id: u32, label: impl Into<String>) -> Self {
        Self::Action {
            id,
            label: label.into(),
            icon: MenuIcon::None,
            shortcut: None,
            checked: false,
            enabled: true,
            danger: false,
        }
    }

    pub fn submenu(label: impl Into<String>, items: Vec<MenuItem>) -> Self {
        Self::Submenu {
            label: label.into(),
            icon: MenuIcon::None,
            enabled: true,
            items,
        }
    }

    pub fn with_icon(mut self, icon: MenuIcon) -> Self {
        match &mut self {
            Self::Action { icon: i, .. } | Self::Submenu { icon: i, .. } => *i = icon,
            _ => {}
        }
        self
    }

    pub fn with_shortcut(mut self, shortcut: impl Into<String>) -> Self {
        if let Self::Action { shortcut: s, .. } = &mut self {
            *s = Some(shortcut.into());
        }
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        if let Self::Action { checked: c, .. } = &mut self {
            *c = checked;
        }
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        match &mut self {
            Self::Action { enabled: e, .. } | Self::Submenu { enabled: e, .. } => *e = enabled,
            _ => {}
        }
        self
    }

    pub fn danger(mut self, danger: bool) -> Self {
        if let Self::Action { danger: d, .. } = &mut self {
            *d = danger;
        }
        self
    }

    fn is_interactive(&self) -> bool {
        match self {
            Self::Action { enabled, .. } | Self::Submenu { enabled, .. } => *enabled,
            Self::Header(_) | Self::Separator => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuPlacement {
    pub x_px: i32,
    pub y_px: i32,
    pub width_px: i32,
    pub height_px: i32,
    pub card_w_dip: f32,
    pub card_h_dip: f32,
    pub opens_upward: bool,
    pub opens_left: bool,
    pub origin_dip: [f32; 2],
    pub scale: f32,
}

#[derive(Debug, Clone)]
struct ComputedRow {
    item_idx: usize,
    y: f32,
    h: f32,
}

#[derive(Debug, Clone)]
struct PanelLayout {
    card_w_dip: f32,
    card_h_dip: f32,
    content_h_dip: f32,
    has_left_slot: bool,
    rows: Vec<ComputedRow>,
}

fn measure_text_width(dwrite: &IDWriteFactory, text: &str, size: f32, weight: u16) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    if let Some(fmt) = create_text_format(dwrite, size, weight, false, false) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            if let Ok(layout) = dwrite.CreateTextLayout(&wide, &fmt, 600.0, 40.0) {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    return metrics.widthIncludingTrailingWhitespace;
                }
            }
        }
    }
    text.chars().count() as f32 * (size * 0.56)
}

fn compute_panel_layout(
    dwrite: Option<&IDWriteFactory>,
    items: &[MenuItem],
    max_card_h_dip: f32,
) -> PanelLayout {
    let mut has_left_slot = false;
    for item in items {
        match item {
            MenuItem::Action { icon, checked, .. } if *icon != MenuIcon::None || *checked => {
                has_left_slot = true;
            }
            MenuItem::Submenu { icon, .. } if *icon != MenuIcon::None => {
                has_left_slot = true;
            }
            _ => {}
        }
    }

    let left_slot_w = if has_left_slot { 24.0 } else { 0.0 };
    let mut max_row_w = MIN_W;

    let mut y = MENU_PAD_Y;
    let mut rows = Vec::with_capacity(items.len());

    let est_w = |text: &str, sz: f32, weight: u16| -> f32 {
        if let Some(dw) = dwrite {
            measure_text_width(dw, text, sz, weight)
        } else {
            text.chars().count() as f32 * (sz * 0.56)
        }
    };

    for (idx, item) in items.iter().enumerate() {
        let h = match item {
            MenuItem::Header(lbl) => {
                let w = MENU_PAD_X * 2.0 + 20.0 + est_w(lbl, 11.0, 600);
                max_row_w = max_row_w.max(w);
                HEADER_H
            }
            MenuItem::Separator => SEP_H,
            MenuItem::Action {
                label,
                icon,
                shortcut,
                checked,
                ..
            } => {
                let lbl_w = est_w(label, 12.8, 500);
                let sc_w = shortcut
                    .as_deref()
                    .map(|s| est_w(s, 11.0, 500) + 16.0)
                    .unwrap_or(0.0);
                let right_chk = if *checked && *icon != MenuIcon::None {
                    20.0
                } else {
                    0.0
                };
                let w = MENU_PAD_X * 2.0 + 20.0 + left_slot_w + lbl_w + sc_w + right_chk + 8.0;
                max_row_w = max_row_w.max(w);
                ROW_H
            }
            MenuItem::Submenu { label, .. } => {
                let lbl_w = est_w(label, 12.8, 500);
                let w = MENU_PAD_X * 2.0 + 20.0 + left_slot_w + lbl_w + 26.0;
                max_row_w = max_row_w.max(w);
                ROW_H
            }
        };
        rows.push(ComputedRow {
            item_idx: idx,
            y,
            h,
        });
        y += h;
    }

    let content_h_dip = (y + MENU_PAD_Y).max(ROW_H + MENU_PAD_Y * 2.0);
    let card_w_dip = max_row_w.clamp(MIN_W, MAX_W);
    let card_h_dip = content_h_dip.min(max_card_h_dip.max(120.0));

    PanelLayout {
        card_w_dip,
        card_h_dip,
        content_h_dip,
        has_left_slot,
        rows,
    }
}

pub fn compute_menu_placement(
    monitor: &MonitorInfo,
    anchor_px: [i32; 2],
    card_w_dip: f32,
    card_h_dip: f32,
) -> MenuPlacement {
    let scale = monitor.scale_factor.max(0.5);
    let surf_w_dip = card_w_dip + SHADOW_PAD_DIP * 2.0;
    let surf_h_dip = card_h_dip + SHADOW_PAD_DIP * 2.0;
    let width_px = (surf_w_dip * scale).round() as i32;
    let height_px = (surf_h_dip * scale).round() as i32;

    let pad_px = (SHADOW_PAD_DIP * scale).round() as i32;
    let card_w_px = (card_w_dip * scale).round() as i32;
    let card_h_px = (card_h_dip * scale).round() as i32;
    let margin_px = (8.0 * scale).round() as i32;

    let mon_left = monitor.x + margin_px;
    let mon_right = monitor.x + monitor.width - margin_px;
    let mon_top = monitor.y + margin_px;
    let mon_bottom = monitor.y + monitor.height - margin_px;

    let opens_left = anchor_px[0] + card_w_px > mon_right && anchor_px[0] - card_w_px >= mon_left;
    let opens_upward =
        anchor_px[1] + card_h_px > mon_bottom && anchor_px[1] - card_h_px >= mon_top;

    let desired_card_x = if opens_left {
        anchor_px[0] - card_w_px
    } else {
        anchor_px[0]
    };
    let desired_card_y = if opens_upward {
        anchor_px[1] - card_h_px
    } else {
        anchor_px[1]
    };

    let min_card_x = mon_left;
    let max_card_x = (mon_right - card_w_px).max(min_card_x);
    let min_card_y = mon_top;
    let max_card_y = (mon_bottom - card_h_px).max(min_card_y);

    let card_x = desired_card_x.clamp(min_card_x, max_card_x);
    let card_y = desired_card_y.clamp(min_card_y, max_card_y);

    let origin_x = if opens_left {
        SHADOW_PAD_DIP + card_w_dip
    } else {
        SHADOW_PAD_DIP
    };
    let origin_y = if opens_upward {
        SHADOW_PAD_DIP + card_h_dip
    } else {
        SHADOW_PAD_DIP
    };

    MenuPlacement {
        x_px: card_x - pad_px,
        y_px: card_y - pad_px,
        width_px,
        height_px,
        card_w_dip,
        card_h_dip,
        opens_upward,
        opens_left,
        origin_dip: [origin_x, origin_y],
        scale,
    }
}

pub fn compute_submenu_placement(
    monitor: &MonitorInfo,
    parent_row_screen_px: [i32; 4],
    card_w_dip: f32,
    card_h_dip: f32,
) -> MenuPlacement {
    let scale = monitor.scale_factor.max(0.5);
    let surf_w_dip = card_w_dip + SHADOW_PAD_DIP * 2.0;
    let surf_h_dip = card_h_dip + SHADOW_PAD_DIP * 2.0;
    let width_px = (surf_w_dip * scale).round() as i32;
    let height_px = (surf_h_dip * scale).round() as i32;

    let pad_px = (SHADOW_PAD_DIP * scale).round() as i32;
    let card_w_px = (card_w_dip * scale).round() as i32;
    let card_h_px = (card_h_dip * scale).round() as i32;
    let margin_px = (8.0 * scale).round() as i32;
    let overlap_px = (2.0 * scale).round() as i32;
    let pad_top_px = (MENU_PAD_Y * scale).round() as i32;

    let mon_left = monitor.x + margin_px;
    let mon_right = monitor.x + monitor.width - margin_px;
    let mon_top = monitor.y + margin_px;
    let mon_bottom = monitor.y + monitor.height - margin_px;

    let right_x = parent_row_screen_px[0] + parent_row_screen_px[2] - overlap_px;
    let left_x = parent_row_screen_px[0] - card_w_px + overlap_px;
    let opens_left = right_x + card_w_px > mon_right && left_x >= mon_left;

    let min_card_x = mon_left;
    let max_card_x = (mon_right - card_w_px).max(min_card_x);
    let card_x = if opens_left { left_x } else { right_x }.clamp(min_card_x, max_card_x);

    let desired_card_y = parent_row_screen_px[1] - pad_top_px;
    let min_card_y = mon_top;
    let max_card_y = (mon_bottom - card_h_px).max(min_card_y);
    let card_y = desired_card_y.clamp(min_card_y, max_card_y);
    let opens_upward = card_y + card_h_px / 2 < parent_row_screen_px[1];

    let origin_x = if opens_left {
        SHADOW_PAD_DIP + card_w_dip
    } else {
        SHADOW_PAD_DIP
    };
    let origin_y = SHADOW_PAD_DIP
        + ((parent_row_screen_px[1] - card_y) as f32 / scale)
            .clamp(12.0, (card_h_dip - 12.0).max(12.0));

    MenuPlacement {
        x_px: card_x - pad_px,
        y_px: card_y - pad_px,
        width_px,
        height_px,
        card_w_dip,
        card_h_dip,
        opens_upward,
        opens_left,
        origin_dip: [origin_x, origin_y],
        scale,
    }
}

fn find_next_interactive_index(items: &[MenuItem], current: Option<usize>, step: isize) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let interactive: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| item.is_interactive().then_some(i))
        .collect();
    if interactive.is_empty() {
        return None;
    }
    match current.and_then(|cur| interactive.iter().position(|&idx| idx == cur)) {
        None => {
            if step >= 0 {
                Some(interactive[0])
            } else {
                Some(*interactive.last().unwrap())
            }
        }
        Some(pos) => {
            let len = interactive.len() as isize;
            let next_pos = (pos as isize + step).rem_euclid(len) as usize;
            Some(interactive[next_pos])
        }
    }
}

fn monitor_at_point(monitors: &[MonitorInfo], pt: [i32; 2]) -> MonitorInfo {
    for m in monitors {
        if pt[0] >= m.x && pt[0] < m.x + m.width && pt[1] >= m.y && pt[1] < m.y + m.height {
            return m.clone();
        }
    }
    cursor_monitor()
        .or_else(|| monitors.first().cloned())
        .unwrap_or(MonitorInfo {
            id: "fallback".into(),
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
        })
}

fn force_foreground_menu(hwnd: HWND) {
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.0.is_null() && fg != hwnd {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let attached =
            fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetActiveWindow(hwnd);
        let _ = SetFocus(hwnd);
        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
    }
}

struct PanelState {
    surface: CompositionSurface,
    items: Vec<MenuItem>,
    layout: PanelLayout,
    placement: MenuPlacement,
    transition: OriginTransition,
    closing: bool,
    hover_index: Option<usize>,
    hover_y: SpringValue,
    hover_alpha: SpringValue,
    open_child_row: Option<usize>,
    scroll_y: f32,
    max_scroll_y: f32,
    dirty: bool,
}

impl PanelState {
    fn hwnd_raw(&self) -> isize {
        self.surface.hwnd.0 as isize
    }

    fn card_rect_dip(&self) -> [f32; 4] {
        [
            SHADOW_PAD_DIP,
            SHADOW_PAD_DIP,
            self.placement.card_w_dip,
            self.placement.card_h_dip,
        ]
    }

    fn row_y_dip(&self, item_idx: usize) -> Option<f32> {
        self.layout
            .rows
            .iter()
            .find(|r| r.item_idx == item_idx)
            .map(|r| SHADOW_PAD_DIP + r.y - self.scroll_y)
    }

    fn row_screen_rect_px(&self, item_idx: usize) -> Option<[i32; 4]> {
        let row = self.layout.rows.iter().find(|r| r.item_idx == item_idx)?;
        let s = self.placement.scale;
        let rx = self.placement.x_px + ((SHADOW_PAD_DIP + MENU_PAD_X) * s).round() as i32;
        let ry = self.placement.y_px
            + ((SHADOW_PAD_DIP + row.y - self.scroll_y) * s).round() as i32;
        let rw = ((self.placement.card_w_dip - MENU_PAD_X * 2.0) * s).round() as i32;
        let rh = (row.h * s).round() as i32;
        Some([rx, ry, rw, rh])
    }

    fn hit_test_dip(&self, dip_x: f32, dip_y: f32) -> Option<usize> {
        let card = self.card_rect_dip();
        if dip_x < card[0] + 2.0
            || dip_x > card[0] + card[2] - 2.0
            || dip_y < card[1] + 2.0
            || dip_y > card[1] + card[3] - 2.0
        {
            return None;
        }
        let content_y = dip_y - SHADOW_PAD_DIP + self.scroll_y;
        for row in &self.layout.rows {
            if content_y >= row.y && content_y <= row.y + row.h {
                return Some(row.item_idx);
            }
        }
        None
    }

    fn set_hover(&mut self, next: Option<usize>) {
        if self.hover_index == next {
            return;
        }
        self.hover_index = next;
        match next {
            Some(idx) if self.items.get(idx).is_some_and(MenuItem::is_interactive) => {
                if let Some(ry) = self.row_y_dip(idx) {
                    if self.hover_alpha.value < 0.08 {
                        self.hover_y.snap(ry);
                    } else {
                        self.hover_y.set_target(ry);
                    }
                    self.hover_alpha.set_target(1.0);
                    self.ensure_row_visible(idx);
                }
            }
            _ => {
                self.hover_alpha.set_target(0.0);
            }
        }
        self.dirty = true;
    }

    fn ensure_row_visible(&mut self, idx: usize) {
        if self.max_scroll_y <= 0.5 {
            return;
        }
        if let Some(row) = self.layout.rows.iter().find(|r| r.item_idx == idx) {
            let view_h = self.placement.card_h_dip;
            if row.y - self.scroll_y < MENU_PAD_Y {
                self.scroll_y = (row.y - MENU_PAD_Y).clamp(0.0, self.max_scroll_y);
            } else if row.y + row.h - self.scroll_y > view_h - MENU_PAD_Y {
                self.scroll_y =
                    (row.y + row.h - view_h + MENU_PAD_Y).clamp(0.0, self.max_scroll_y);
            }
            if let Some(ry) = self.row_y_dip(idx) {
                self.hover_y.snap(ry);
            }
        }
    }

    fn start_close(&mut self) {
        if !self.closing {
            self.closing = true;
            self.transition.close();
            self.dirty = true;
        }
    }

    fn is_animating(&self) -> bool {
        self.transition.is_active()
            || self.hover_y.is_active()
            || self.hover_alpha.is_active()
            || self.closing
            || self.dirty
    }

    fn update_and_render(
        &mut self,
        theme: &GlassMenuTheme,
        dt: f32,
        time_sec: f32,
        cursor_screen_px: [i32; 2],
    ) -> RenderOutcome {
        let _ = self.transition.step(dt);
        let _ = self.hover_y.step(dt);
        let _ = self.hover_alpha.step(dt);
        self.dirty = false;

        let sample = self.transition.sample();
        let t = sample.opacity;
        let s = sample.scale;

        let scale = self.placement.scale;
        let card = self.card_rect_dip();
        let anim_card = sample.transform_rect(card);
        let anim_card_x = anim_card[0];
        let anim_card_y = anim_card[1];
        let anim_card_w = anim_card[2];
        let anim_card_h = anim_card[3];

        let local_cx = (cursor_screen_px[0] - self.placement.x_px) as f32;
        let local_cy = (cursor_screen_px[1] - self.placement.y_px) as f32;
        let sw = self.surface.width as f32;
        let sh = self.surface.height as f32;

        let mut glass = make_glass_uniforms_from_theme(
            &theme.tokens,
            theme.accent,
            sw,
            sh,
            [
                anim_card_x * scale,
                anim_card_y * scale,
                anim_card_w * scale,
                anim_card_h * scale,
            ],
            RADIUS_PANEL * s * scale,
            time_sec,
            if self.hover_index.is_some() { 0.45 } else { 0.15 },
            [local_cx, local_cy],
        );
        apply_surface_opacity(&mut glass, &theme.tokens, theme.opacity);
        glass.tint_color[3] *= t;
        glass.specular_color[3] *= t;
        glass.accent_color[3] *= t;
        glass.blur_mix *= t;
        glass.refraction_strength *= t;
        glass.chromatic_strength *= t;
        glass.noise_dither *= t;

        let d2d_factory = self.surface.device.d2d_factory.clone();
        let dwrite = self.surface.device.dwrite_factory.clone();
        let tokens = &theme.tokens;
        let accent = theme.accent;

        let items = &self.items;
        let layout = &self.layout;
        let hover_idx = self.hover_index;
        let hover_y = self.hover_y.value;
        let hover_alpha = self.hover_alpha.value.clamp(0.0, 1.0);
        let open_child_row = self.open_child_row;
        let scroll_y = self.scroll_y;
        let max_scroll_y = self.max_scroll_y;

        let outcome = self
            .surface
            .render_frame_with_outcome(&[glass], |ctx, _dip_w, _dip_h| unsafe {
            let xform = Matrix3x2 {
                M11: s,
                M12: 0.0,
                M21: 0.0,
                M22: s,
                M31: sample.offset[0],
                M32: sample.offset[1],
            };
            ctx.SetTransform(&xform);

            let pushed = if t < 0.995 {
                let params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: D2D_RECT_F {
                        left: -2000.0,
                        top: -2000.0,
                        right: 2000.0,
                        bottom: 2000.0,
                    },
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: t,
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                    ..Default::default()
                };
                ctx.PushLayer(&params, None);
                true
            } else {
                false
            };

            ctx.PushAxisAlignedClip(
                &D2D_RECT_F {
                    left: card[0] + 1.0,
                    top: card[1] + 2.0,
                    right: card[0] + card[2] - 1.0,
                    bottom: card[1] + card[3] - 2.0,
                },
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );

            // Fluid hover highlight pill
            let row_x = card[0] + MENU_PAD_X;
            let row_w = card[2] - MENU_PAD_X * 2.0;

            if let Some(child_idx) = open_child_row {
                if let Some(crow) = layout.rows.iter().find(|r| r.item_idx == child_idx) {
                    let cy = card[1] + crow.y - scroll_y;
                    let fill = surface_fill(tokens, if tokens.oled_pure { 0.09 } else { 0.11 });
                    let border = hairline_color(tokens, 0.16);
                    draw_glass_pill(ctx, [row_x, cy, row_w, crow.h], RADIUS_ROW, fill, border, 0.75);
                }
            }

            if hover_alpha > 0.02 {
                let is_danger = hover_idx
                    .and_then(|idx| items.get(idx))
                    .is_some_and(|it| matches!(it, MenuItem::Action { danger: true, .. }));
                let (fill, border) = if is_danger {
                    (
                        [0.92, 0.24, 0.28, 0.24 * hover_alpha],
                        [0.98, 0.38, 0.40, 0.42 * hover_alpha],
                    )
                } else {
                    let base = surface_fill(tokens, if tokens.oled_pure { 0.08 } else { 0.10 });
                    let acc_w = if tokens.dark { 0.18 } else { 0.14 };
                    (
                        [
                            base[0] * 0.45 + accent[0] * 0.55,
                            base[1] * 0.45 + accent[1] * 0.55,
                            base[2] * 0.45 + accent[2] * 0.55,
                            (base[3] + acc_w) * hover_alpha,
                        ],
                        hairline_color(tokens, 0.24 * hover_alpha),
                    )
                };
                draw_glass_pill(
                    ctx,
                    [row_x, hover_y, row_w, ROW_H],
                    RADIUS_ROW,
                    fill,
                    border,
                    0.8,
                );
            }

            // Rows
            let text_x_offset = if layout.has_left_slot { 34.0 } else { 11.0 };
            for row in &layout.rows {
                let ry = card[1] + row.y - scroll_y;
                if ry + row.h < card[1] - 4.0 || ry > card[1] + card[3] + 4.0 {
                    continue;
                }
                let item = &items[row.item_idx];
                match item {
                    MenuItem::Header(title) => {
                        draw_text(
                            ctx,
                            &dwrite,
                            title,
                            [row_x + 10.0, ry + 3.0, row_w - 20.0, row.h - 4.0],
                            11.0,
                            600,
                            [
                                tokens.text_secondary[0],
                                tokens.text_secondary[1],
                                tokens.text_secondary[2],
                                tokens.text_secondary[3] * 0.85,
                            ],
                            false,
                            false,
                        );
                    }
                    MenuItem::Separator => {
                        let sep_y = (ry + row.h * 0.5).round();
                        draw_hairline_h(
                            ctx,
                            row_x + 8.0,
                            sep_y,
                            row_w - 16.0,
                            hairline_color(tokens, 0.14),
                        );
                    }
                    MenuItem::Action {
                        label,
                        icon,
                        shortcut,
                        checked,
                        enabled,
                        danger,
                        ..
                    } => {
                        let hovered = hover_idx == Some(row.item_idx);
                        let text_col = if !*enabled {
                            [
                                tokens.text_secondary[0],
                                tokens.text_secondary[1],
                                tokens.text_secondary[2],
                                0.36,
                            ]
                        } else if *danger {
                            if tokens.dark {
                                [1.0, 0.48, 0.50, 0.98]
                            } else {
                                [0.78, 0.12, 0.16, 0.98]
                            }
                        } else {
                            tokens.text_primary
                        };
                        let icon_col = if !*enabled || *danger {
                            text_col
                        } else if *checked && *icon == MenuIcon::None {
                            [accent[0], accent[1], accent[2], 0.98]
                        } else if hovered {
                            tokens.text_primary
                        } else {
                            [
                                tokens.text_secondary[0],
                                tokens.text_secondary[1],
                                tokens.text_secondary[2],
                                0.92,
                            ]
                        };

                        let left_icon = if *icon != MenuIcon::None {
                            *icon
                        } else if *checked {
                            MenuIcon::Check
                        } else {
                            MenuIcon::None
                        };
                        if left_icon != MenuIcon::None {
                            draw_menu_icon(
                                ctx,
                                &d2d_factory,
                                [row_x + 10.0, ry + (row.h - 14.0) * 0.5, 14.0, 14.0],
                                left_icon,
                                icon_col,
                            );
                        }

                        let mut right_edge = row_x + row_w - 10.0;
                        if let Some(sc) = shortcut {
                            let sc_w = measure_text_width(&dwrite, sc, 11.0, 500).max(20.0);
                            draw_text(
                                ctx,
                                &dwrite,
                                sc,
                                [right_edge - sc_w, ry + 7.5, sc_w, row.h - 12.0],
                                11.0,
                                500,
                                if *enabled {
                                    [
                                        tokens.text_secondary[0],
                                        tokens.text_secondary[1],
                                        tokens.text_secondary[2],
                                        0.78,
                                    ]
                                } else {
                                    text_col
                                },
                                true,
                                false,
                            );
                            right_edge -= sc_w + 10.0;
                        }
                        if *checked && *icon != MenuIcon::None {
                            draw_menu_icon(
                                ctx,
                                &d2d_factory,
                                [right_edge - 12.0, ry + (row.h - 12.0) * 0.5, 12.0, 12.0],
                                MenuIcon::Check,
                                [accent[0], accent[1], accent[2], 0.98],
                            );
                            right_edge -= 18.0;
                        }

                        let lbl_x = row_x + text_x_offset;
                        let lbl_w = (right_edge - lbl_x - 4.0).max(20.0);
                        draw_text(
                            ctx,
                            &dwrite,
                            label,
                            [lbl_x, ry + 6.5, lbl_w, row.h - 10.0],
                            12.8,
                            if hovered && *enabled { 600 } else { 500 },
                            text_col,
                            false,
                            false,
                        );
                    }
                    MenuItem::Submenu { label, icon, enabled, .. } => {
                        let hovered =
                            hover_idx == Some(row.item_idx) || open_child_row == Some(row.item_idx);
                        let text_col = if !*enabled {
                            [
                                tokens.text_secondary[0],
                                tokens.text_secondary[1],
                                tokens.text_secondary[2],
                                0.36,
                            ]
                        } else {
                            tokens.text_primary
                        };
                        let icon_col = if !*enabled {
                            text_col
                        } else if hovered {
                            [accent[0], accent[1], accent[2], 0.96]
                        } else {
                            [
                                tokens.text_secondary[0],
                                tokens.text_secondary[1],
                                tokens.text_secondary[2],
                                0.92,
                            ]
                        };

                        if *icon != MenuIcon::None {
                            draw_menu_icon(
                                ctx,
                                &d2d_factory,
                                [row_x + 10.0, ry + (row.h - 14.0) * 0.5, 14.0, 14.0],
                                *icon,
                                icon_col,
                            );
                        }

                        let lbl_x = row_x + text_x_offset;
                        let chev_x = row_x + row_w - 17.0;
                        let lbl_w = (chev_x - lbl_x - 6.0).max(20.0);
                        draw_text(
                            ctx,
                            &dwrite,
                            label,
                            [lbl_x, ry + 6.5, lbl_w, row.h - 10.0],
                            12.8,
                            if hovered && *enabled { 600 } else { 500 },
                            text_col,
                            false,
                            false,
                        );
                        draw_chevron_right(
                            ctx,
                            &d2d_factory,
                            [chev_x, ry + (row.h - 10.0) * 0.5, 10.0, 10.0],
                            if hovered && *enabled {
                                [accent[0], accent[1], accent[2], 0.98]
                            } else {
                                icon_col
                            },
                        );
                    }
                }
            }

            if max_scroll_y > 1.0 {
                let track_h = (card[3] - 16.0).max(24.0);
                let thumb_h = (track_h * (card[3] / layout.content_h_dip)).clamp(20.0, track_h);
                let frac = (scroll_y / max_scroll_y).clamp(0.0, 1.0);
                let thumb_y = card[1] + 8.0 + (track_h - thumb_h) * frac;
                draw_glass_pill(
                    ctx,
                    [card[0] + card[2] - 5.0, thumb_y, 2.5, thumb_h],
                    1.25,
                    hairline_color(tokens, 0.30),
                    [0.0; 4],
                    0.0,
                );
            }

            ctx.PopAxisAlignedClip();

            if pushed {
                ctx.PopLayer();
            }
            ctx.SetTransform(&Matrix3x2::identity());
        });
        match outcome {
            Ok(outcome) => outcome,
            Err(err) => {
                tracing::debug!("context menu render_frame failed: {err:#}");
                if self.surface.device.is_device_lost() {
                    RenderOutcome::DeviceLost
                } else {
                    RenderOutcome::Presented
                }
            }
        }
    }
}

fn make_round_stroke(factory: &ID2D1Factory1) -> Option<ID2D1StrokeStyle1> {
    unsafe {
        factory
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

fn draw_chevron_right(
    ctx: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    unsafe {
        let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) else {
            return;
        };
        let Some(stroke) = make_round_stroke(factory) else {
            return;
        };
        let cx = rect[0] + rect[2] * 0.45;
        let cy = rect[1] + rect[3] * 0.5;
        let dx = rect[2] * 0.24;
        let dy = rect[3] * 0.34;
        ctx.DrawLine(
            D2D_POINT_2F { x: cx - dx * 0.5, y: cy - dy },
            D2D_POINT_2F { x: cx + dx, y: cy },
            &brush,
            1.4,
            &stroke,
        );
        ctx.DrawLine(
            D2D_POINT_2F { x: cx + dx, y: cy },
            D2D_POINT_2F { x: cx - dx * 0.5, y: cy + dy },
            &brush,
            1.4,
            &stroke,
        );
    }
}

fn draw_menu_icon(
    ctx: &ID2D1DeviceContext,
    factory: &ID2D1Factory1,
    rect: [f32; 4],
    icon: MenuIcon,
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let sz = rect[2].min(rect[3]);
    let sw = 1.4;

    match icon {
        MenuIcon::None => return,
        MenuIcon::Settings => {
            draw_gear_icon(ctx, factory, rect, color);
            return;
        }
        MenuIcon::Folder => {
            draw_folder_icon(ctx, rect, color);
            return;
        }
        MenuIcon::Power => {
            draw_power_icon(ctx, factory, rect, color);
            return;
        }
        MenuIcon::Widgets => {
            draw_widget_icon(ctx, rect, color);
            return;
        }
        _ => {}
    }

    unsafe {
        let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) else {
            return;
        };
        let Some(stroke) = make_round_stroke(factory) else {
            return;
        };
        let line = |x0: f32, y0: f32, x1: f32, y1: f32| {
            ctx.DrawLine(
                D2D_POINT_2F { x: x0, y: y0 },
                D2D_POINT_2F { x: x1, y: y1 },
                &brush,
                sw,
                &stroke,
            );
        };

        match icon {
            MenuIcon::Check => {
                line(cx - sz * 0.28, cy + sz * 0.02, cx - sz * 0.05, cy + sz * 0.24);
                line(cx - sz * 0.05, cy + sz * 0.24, cx + sz * 0.30, cy - sz * 0.20);
            }
            MenuIcon::Launcher => {
                let d = sz * 0.28;
                let off = sz * 0.30;
                draw_glass_pill(ctx, [cx - off, cy - off, d, d], 1.2, color, [0.0; 4], 0.0);
                draw_glass_pill(ctx, [cx + off - d, cy - off, d, d], 1.2, color, [0.0; 4], 0.0);
                draw_glass_pill(ctx, [cx - off, cy + off - d, d, d], 1.2, color, [0.0; 4], 0.0);
                draw_glass_pill(ctx, [cx + off - d, cy + off - d, d, d], 1.2, color, [0.0; 4], 0.0);
            }
            MenuIcon::Plus => {
                line(cx - sz * 0.30, cy, cx + sz * 0.30, cy);
                line(cx, cy - sz * 0.30, cx, cy + sz * 0.30);
            }
            MenuIcon::Edit => {
                line(cx - sz * 0.28, cy + sz * 0.28, cx + sz * 0.20, cy - sz * 0.20);
                line(cx + sz * 0.12, cy - sz * 0.28, cx + sz * 0.28, cy - sz * 0.12);
                line(cx - sz * 0.28, cy + sz * 0.28, cx - sz * 0.12, cy + sz * 0.24);
            }
            MenuIcon::Trash => {
                line(cx - sz * 0.30, cy - sz * 0.20, cx + sz * 0.30, cy - sz * 0.20);
                line(cx - sz * 0.12, cy - sz * 0.30, cx + sz * 0.12, cy - sz * 0.30);
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.22, cy - sz * 0.18, sz * 0.44, sz * 0.48],
                    1.5,
                    [0.0; 4],
                    color,
                    1.2,
                );
                line(cx - sz * 0.07, cy - sz * 0.02, cx - sz * 0.07, cy + sz * 0.18);
                line(cx + sz * 0.07, cy - sz * 0.02, cx + sz * 0.07, cy + sz * 0.18);
            }
            MenuIcon::Close => {
                let d = sz * 0.24;
                line(cx - d, cy - d, cx + d, cy + d);
                line(cx + d, cy - d, cx - d, cy + d);
            }
            MenuIcon::Pin => {
                line(cx - sz * 0.16, cy - sz * 0.28, cx + sz * 0.16, cy - sz * 0.28);
                line(cx - sz * 0.22, cy + sz * 0.06, cx + sz * 0.22, cy + sz * 0.06);
                line(cx - sz * 0.12, cy - sz * 0.26, cx - sz * 0.16, cy + sz * 0.06);
                line(cx + sz * 0.12, cy - sz * 0.26, cx + sz * 0.16, cy + sz * 0.06);
                line(cx, cy + sz * 0.06, cx, cy + sz * 0.34);
            }
            MenuIcon::Unpin => {
                line(cx - sz * 0.22, cy + sz * 0.04, cx + sz * 0.22, cy + sz * 0.04);
                line(cx, cy + sz * 0.04, cx, cy + sz * 0.32);
                line(cx - sz * 0.28, cy - sz * 0.28, cx + sz * 0.28, cy + sz * 0.28);
            }
            MenuIcon::ArrowLeft => {
                line(cx + sz * 0.28, cy, cx - sz * 0.26, cy);
                line(cx - sz * 0.06, cy - sz * 0.22, cx - sz * 0.26, cy);
                line(cx - sz * 0.06, cy + sz * 0.22, cx - sz * 0.26, cy);
            }
            MenuIcon::ArrowRight => {
                line(cx - sz * 0.28, cy, cx + sz * 0.26, cy);
                line(cx + sz * 0.06, cy - sz * 0.22, cx + sz * 0.26, cy);
                line(cx + sz * 0.06, cy + sz * 0.22, cx + sz * 0.26, cy);
            }
            MenuIcon::ArrowUp => {
                line(cx, cy + sz * 0.28, cx, cy - sz * 0.26);
                line(cx - sz * 0.22, cy - sz * 0.06, cx, cy - sz * 0.26);
                line(cx + sz * 0.22, cy - sz * 0.06, cx, cy - sz * 0.26);
            }
            MenuIcon::ArrowDown => {
                line(cx, cy - sz * 0.28, cx, cy + sz * 0.26);
                line(cx - sz * 0.22, cy + sz * 0.06, cx, cy + sz * 0.26);
                line(cx + sz * 0.22, cy + sz * 0.06, cx, cy + sz * 0.26);
            }
            MenuIcon::Layout => {
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.34, cy - sz * 0.30, sz * 0.68, sz * 0.60],
                    2.0,
                    [0.0; 4],
                    color,
                    1.2,
                );
                line(cx - sz * 0.32, cy - sz * 0.06, cx + sz * 0.32, cy - sz * 0.06);
                line(cx - sz * 0.06, cy - sz * 0.06, cx - sz * 0.06, cy + sz * 0.28);
            }
            MenuIcon::Palette => {
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: sz * 0.35,
                        radiusY: sz * 0.33,
                    },
                    &brush,
                    1.25,
                    &stroke,
                );
                for (dx, dy) in [(-0.14, -0.10), (0.04, -0.16), (0.16, -0.02)] {
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: cx + sz * dx,
                                y: cy + sz * dy,
                            },
                            radiusX: 1.2,
                            radiusY: 1.2,
                        },
                        &brush,
                    );
                }
            }
            MenuIcon::Wallpaper => {
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.36, cy - sz * 0.28, sz * 0.72, sz * 0.56],
                    2.0,
                    [0.0; 4],
                    color,
                    1.2,
                );
                line(cx - sz * 0.26, cy + sz * 0.16, cx - sz * 0.04, cy - sz * 0.04);
                line(cx - sz * 0.04, cy - sz * 0.04, cx + sz * 0.12, cy + sz * 0.10);
                line(cx + sz * 0.08, cy + sz * 0.06, cx + sz * 0.24, cy - sz * 0.08);
            }
            MenuIcon::Sparkles => {
                line(cx, cy - sz * 0.34, cx, cy + sz * 0.34);
                line(cx - sz * 0.34, cy, cx + sz * 0.34, cy);
                line(cx - sz * 0.18, cy - sz * 0.18, cx + sz * 0.18, cy + sz * 0.18);
                line(cx + sz * 0.18, cy - sz * 0.18, cx - sz * 0.18, cy + sz * 0.18);
            }
            MenuIcon::Refresh | MenuIcon::Update => {
                let r = sz * 0.30;
                if let Ok(geom) = factory.CreatePathGeometry() {
                    if let Ok(sink) = geom.Open() {
                        for i in 0..=16 {
                            let rad = (-30.0f32 + 275.0 * (i as f32 / 16.0)).to_radians();
                            let pt = D2D_POINT_2F {
                                x: cx + rad.cos() * r,
                                y: cy + rad.sin() * r,
                            };
                            if i == 0 {
                                sink.BeginFigure(pt, D2D1_FIGURE_BEGIN_HOLLOW);
                            } else {
                                sink.AddLine(pt);
                            }
                        }
                        sink.EndFigure(D2D1_FIGURE_END_OPEN);
                        let _ = sink.Close();
                        ctx.DrawGeometry(&geom, &brush, sw, &stroke);
                    }
                }
                let tip_r = (-30.0f32).to_radians();
                let tx = cx + tip_r.cos() * r;
                let ty = cy + tip_r.sin() * r;
                line(tx - sz * 0.16, ty - sz * 0.02, tx, ty);
                line(tx + sz * 0.02, ty - sz * 0.16, tx, ty);
            }
            MenuIcon::FileText => {
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.26, cy - sz * 0.34, sz * 0.52, sz * 0.68],
                    1.6,
                    [0.0; 4],
                    color,
                    1.2,
                );
                line(cx - sz * 0.14, cy - sz * 0.10, cx + sz * 0.14, cy - sz * 0.10);
                line(cx - sz * 0.14, cy + sz * 0.06, cx + sz * 0.14, cy + sz * 0.06);
                line(cx - sz * 0.14, cy + sz * 0.20, cx + sz * 0.06, cy + sz * 0.20);
            }
            MenuIcon::Terminal => {
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.34, cy - sz * 0.28, sz * 0.68, sz * 0.56],
                    2.0,
                    [0.0; 4],
                    color,
                    1.2,
                );
                line(cx - sz * 0.20, cy - sz * 0.10, cx - sz * 0.06, cy + sz * 0.02);
                line(cx - sz * 0.20, cy + sz * 0.14, cx - sz * 0.06, cy + sz * 0.02);
                line(cx + sz * 0.02, cy + sz * 0.14, cx + sz * 0.20, cy + sz * 0.14);
            }
            MenuIcon::Monitor => {
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.36, cy - sz * 0.30, sz * 0.72, sz * 0.48],
                    2.0,
                    [0.0; 4],
                    color,
                    1.2,
                );
                line(cx, cy + sz * 0.18, cx, cy + sz * 0.32);
                line(cx - sz * 0.18, cy + sz * 0.32, cx + sz * 0.18, cy + sz * 0.32);
            }
            MenuIcon::Eye => {
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: sz * 0.36,
                        radiusY: sz * 0.22,
                    },
                    &brush,
                    1.25,
                    &stroke,
                );
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: sz * 0.11,
                        radiusY: sz * 0.11,
                    },
                    &brush,
                );
            }
            MenuIcon::Sort => {
                line(cx - sz * 0.26, cy - sz * 0.20, cx + sz * 0.28, cy - sz * 0.20);
                line(cx - sz * 0.26, cy, cx + sz * 0.14, cy);
                line(cx - sz * 0.26, cy + sz * 0.20, cx, cy + sz * 0.20);
            }
            MenuIcon::Restore => {
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.28, cy - sz * 0.16, sz * 0.46, sz * 0.46],
                    1.6,
                    [0.0; 4],
                    color,
                    1.2,
                );
                line(cx - sz * 0.12, cy - sz * 0.28, cx + sz * 0.28, cy - sz * 0.28);
                line(cx + sz * 0.28, cy - sz * 0.28, cx + sz * 0.28, cy + sz * 0.12);
            }
            MenuIcon::External => {
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.30, cy - sz * 0.14, sz * 0.44, sz * 0.44],
                    1.5,
                    [0.0; 4],
                    color,
                    1.2,
                );
                line(cx - sz * 0.02, cy + sz * 0.02, cx + sz * 0.28, cy - sz * 0.28);
                line(cx + sz * 0.06, cy - sz * 0.28, cx + sz * 0.28, cy - sz * 0.28);
                line(cx + sz * 0.28, cy - sz * 0.28, cx + sz * 0.28, cy - sz * 0.06);
            }
            MenuIcon::Copy => {
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.14, cy - sz * 0.28, sz * 0.42, sz * 0.46],
                    1.5,
                    [0.0; 4],
                    color,
                    1.15,
                );
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.28, cy - sz * 0.12, sz * 0.42, sz * 0.46],
                    1.5,
                    [0.0; 4],
                    color,
                    1.15,
                );
            }
            MenuIcon::Cut => {
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: cx - sz * 0.16,
                            y: cy + sz * 0.18,
                        },
                        radiusX: sz * 0.12,
                        radiusY: sz * 0.12,
                    },
                    &brush,
                    1.2,
                    &stroke,
                );
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: cx + sz * 0.16,
                            y: cy + sz * 0.18,
                        },
                        radiusX: sz * 0.12,
                        radiusY: sz * 0.12,
                    },
                    &brush,
                    1.2,
                    &stroke,
                );
                line(cx - sz * 0.08, cy + sz * 0.08, cx + sz * 0.22, cy - sz * 0.28);
                line(cx + sz * 0.08, cy + sz * 0.08, cx - sz * 0.22, cy - sz * 0.28);
            }
            MenuIcon::Paste => {
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.24, cy - sz * 0.22, sz * 0.48, sz * 0.56],
                    2.0,
                    [0.0; 4],
                    color,
                    1.15,
                );
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.12, cy - sz * 0.32, sz * 0.24, sz * 0.14],
                    1.5,
                    color,
                    [0.0; 4],
                    0.0,
                );
            }
            MenuIcon::Archive => {
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.28, cy - sz * 0.26, sz * 0.56, sz * 0.52],
                    2.0,
                    [0.0; 4],
                    color,
                    1.2,
                );
                line(cx - sz * 0.28, cy - sz * 0.08, cx + sz * 0.28, cy - sz * 0.08);
                line(cx, cy - sz * 0.08, cx, cy + sz * 0.24);
                line(cx - sz * 0.06, cy + sz * 0.04, cx + sz * 0.06, cy + sz * 0.04);
                line(cx - sz * 0.06, cy + sz * 0.14, cx + sz * 0.06, cy + sz * 0.14);
            }
            MenuIcon::Shield => {
                line(cx, cy - sz * 0.30, cx + sz * 0.26, cy - sz * 0.18);
                line(cx + sz * 0.26, cy - sz * 0.18, cx + sz * 0.22, cy + sz * 0.08);
                line(cx + sz * 0.22, cy + sz * 0.08, cx, cy + sz * 0.30);
                line(cx, cy + sz * 0.30, cx - sz * 0.22, cy + sz * 0.08);
                line(cx - sz * 0.22, cy + sz * 0.08, cx - sz * 0.26, cy - sz * 0.18);
                line(cx - sz * 0.26, cy - sz * 0.18, cx, cy - sz * 0.30);
            }
            MenuIcon::Info => {
                ctx.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: sz * 0.30,
                        radiusY: sz * 0.30,
                    },
                    &brush,
                    1.2,
                    &stroke,
                );
                ctx.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: cx,
                            y: cy - sz * 0.13,
                        },
                        radiusX: 1.1,
                        radiusY: 1.1,
                    },
                    &brush,
                );
                line(cx, cy - sz * 0.02, cx, cy + sz * 0.16);
            }
            MenuIcon::Undo => {
                line(cx - sz * 0.26, cy - sz * 0.06, cx + sz * 0.08, cy - sz * 0.06);
                line(cx + sz * 0.08, cy - sz * 0.06, cx + sz * 0.24, cy + sz * 0.10);
                line(cx + sz * 0.24, cy + sz * 0.10, cx + sz * 0.08, cy + sz * 0.24);
                line(cx + sz * 0.08, cy + sz * 0.24, cx - sz * 0.14, cy + sz * 0.24);
                line(cx - sz * 0.26, cy - sz * 0.06, cx - sz * 0.12, cy - sz * 0.20);
                line(cx - sz * 0.26, cy - sz * 0.06, cx - sz * 0.12, cy + sz * 0.08);
            }
            MenuIcon::Window => {
                draw_glass_pill(
                    ctx,
                    [cx - sz * 0.30, cy - sz * 0.24, sz * 0.60, sz * 0.48],
                    2.0,
                    [0.0; 4],
                    color,
                    1.2,
                );
                line(cx - sz * 0.30, cy - sz * 0.08, cx + sz * 0.30, cy - sz * 0.08);
            }
            MenuIcon::More => {
                for dx in [-0.24f32, 0.0, 0.24] {
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: cx + sz * dx,
                                y: cy,
                            },
                            radiusX: 1.3,
                            radiusY: 1.3,
                        },
                        &brush,
                    );
                }
            }
            MenuIcon::Exit => {
                line(cx - sz * 0.04, cy - sz * 0.28, cx - sz * 0.28, cy - sz * 0.28);
                line(cx - sz * 0.28, cy - sz * 0.28, cx - sz * 0.28, cy + sz * 0.28);
                line(cx - sz * 0.28, cy + sz * 0.28, cx - sz * 0.04, cy + sz * 0.28);
                line(cx - sz * 0.08, cy, cx + sz * 0.30, cy);
                line(cx + sz * 0.14, cy - sz * 0.14, cx + sz * 0.30, cy);
                line(cx + sz * 0.14, cy + sz * 0.14, cx + sz * 0.30, cy);
            }
            MenuIcon::None
            | MenuIcon::Settings
            | MenuIcon::Folder
            | MenuIcon::Power
            | MenuIcon::Widgets => {}
        }
    }
}

fn menu_origin_transition(placement: &MenuPlacement, is_submenu: bool) -> OriginTransition {
    let slide = if is_submenu {
        [if placement.opens_left { 10.0 } else { -10.0 }, 0.0]
    } else {
        [0.0, if placement.opens_upward { 8.0 } else { -8.0 }]
    };
    OriginTransition::new(placement.origin_dip).with_slide(slide)
}

fn spawn_panel(
    device: &Arc<RenderDevice>,
    items: Vec<MenuItem>,
    monitor: &MonitorInfo,
    is_submenu: bool,
    anchor_or_parent_rect: [i32; 4],
    deactivate_signals: Option<(&Arc<AtomicBool>, &Arc<AtomicIsize>)>,
    theme: &GlassMenuTheme,
) -> Option<PanelState> {
    let mon_max_h_dip = (monitor.height as f32 / monitor.scale_factor.max(0.5) - 32.0).max(160.0);
    let layout = compute_panel_layout(Some(&device.dwrite_factory), &items, mon_max_h_dip);
    let max_scroll_y = (layout.content_h_dip - layout.card_h_dip).max(0.0);

    let placement = if is_submenu {
        compute_submenu_placement(
            monitor,
            anchor_or_parent_rect,
            layout.card_w_dip,
            layout.card_h_dip,
        )
    } else {
        compute_menu_placement(
            monitor,
            [anchor_or_parent_rect[0], anchor_or_parent_rect[1]],
            layout.card_w_dip,
            layout.card_h_dip,
        )
    };

    let cb: Option<WindowMsgCallback> = if !is_submenu {
        let (deact, act_other) = deactivate_signals?;
        let deact = deact.clone();
        let act_other = act_other.clone();
        Some(Box::new(move |hwnd, msg, wparam, lparam| {
            if msg == WM_ACTIVATE && (wparam.0 & 0xFFFF) == 0 {
                act_other.store(lparam.0, Ordering::Release);
                deact.store(true, Ordering::Release);
                unsafe {
                    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
                }
            }
            None
        }))
    } else {
        None
    };

    let mut surface = CompositionSurface::new(
        device.clone(),
        "MiniGlassContextMenu",
        if is_submenu {
            "MiniGlassSubmenu"
        } else {
            "MiniGlassMenu"
        },
        WindowPlacement {
            x: placement.x_px,
            y: placement.y_px,
            width: placement.width_px,
            height: placement.height_px,
            topmost: true,
            click_through: false,
            no_activate: is_submenu,
        },
        placement.scale,
        cb,
    )
    .ok()?;

    surface.refresh_backdrop_blur_rect(
        placement.x_px,
        placement.y_px,
        placement.width_px,
        placement.height_px,
        2,
    );

    let mut transition = menu_origin_transition(&placement, is_submenu);
    transition.open();

    let mut panel = PanelState {
        surface,
        items,
        layout,
        placement,
        transition,
        closing: false,
        hover_index: None,
        hover_y: SpringValue::with_params(SHADOW_PAD_DIP + MENU_PAD_Y, 520.0, 34.0),
        hover_alpha: SpringValue::with_params(0.0, 420.0, 32.0),
        open_child_row: None,
        scroll_y: 0.0,
        max_scroll_y,
        dirty: true,
    };

    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    if panel.update_and_render(theme, 1.0 / 120.0, 0.0, [pt.x, pt.y]) == RenderOutcome::DeviceLost
    {
        return None;
    }
    panel.surface.show();
    if !is_submenu {
        force_foreground_menu(panel.surface.hwnd);
    }
    Some(panel)
}

#[derive(Clone, Copy)]
struct PendingSubmenu {
    parent_depth: usize,
    item_idx: usize,
    trigger_at: Instant,
}

fn is_menu_hwnd(panels: &[PanelState], hwnd_raw: isize) -> bool {
    hwnd_raw != 0 && panels.iter().any(|p| p.hwnd_raw() == hwnd_raw)
}

pub fn show_glass_context_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    items: &[MenuItem],
    anchor_screen_px: Option<[i32; 2]>,
) -> Option<u32> {
    if items.is_empty() || !items.iter().any(MenuItem::is_interactive) {
        return None;
    }

    let anchor = anchor_screen_px.unwrap_or_else(|| {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        [pt.x, pt.y]
    });

    let monitors = enumerate_monitors();
    let monitor = monitor_at_point(&monitors, anchor);

    let deactivated = Arc::new(AtomicBool::new(false));
    let activated_other_hwnd = Arc::new(AtomicIsize::new(0));

    let root = spawn_panel(
        device,
        items.to_vec(),
        &monitor,
        false,
        [anchor[0], anchor[1], 0, 0],
        Some((&deactivated, &activated_other_hwnd)),
        theme,
    )?;

    let mut panels = vec![root];
    let mut pending_sub: Option<PendingSubmenu> = None;
    let mut grace_close_from: Option<(usize, Instant)> = None;
    let mut chosen: Option<u32> = None;
    let mut dismissing = false;

    let start = Instant::now();
    let mut last_frame = start;

    'modal: loop {
        let now = Instant::now();
        let dt = (now - last_frame).as_secs_f32().clamp(0.001, 0.05);
        last_frame = now;
        let time_sec = (now - start).as_secs_f32();

        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() } {
            if msg.message == WM_QUIT {
                unsafe {
                    PostQuitMessage(msg.wParam.0 as i32);
                }
                chosen = None;
                break 'modal;
            }
            let hwnd_raw = msg.hwnd.0 as isize;
            let panel_pos = panels.iter().position(|p| p.hwnd_raw() == hwnd_raw);

            if let Some(depth) = panel_pos {
                match msg.message {
                    WM_MOUSEMOVE => {
                        if grace_close_from.is_some_and(|(close_d, _)| close_d <= depth) {
                            grace_close_from = None;
                        }
                        let lx = (msg.lParam.0 & 0xFFFF) as i16 as f32;
                        let ly = ((msg.lParam.0 >> 16) & 0xFFFF) as i16 as f32;
                        let scale = panels[depth].placement.scale;
                        let hit = panels[depth].hit_test_dip(lx / scale, ly / scale);
                        panels[depth].set_hover(hit);

                        let hovering_submenu = hit.filter(|&idx| {
                            matches!(
                                panels[depth].items.get(idx),
                                Some(MenuItem::Submenu { enabled: true, .. })
                            )
                        });

                        if let Some(sub_idx) = hovering_submenu {
                            grace_close_from = None;
                            if panels[depth].open_child_row != Some(sub_idx) {
                                let already_same = pending_sub
                                    .is_some_and(|ps| ps.parent_depth == depth && ps.item_idx == sub_idx);
                                if !already_same {
                                    pending_sub = Some(PendingSubmenu {
                                        parent_depth: depth,
                                        item_idx: sub_idx,
                                        trigger_at: now + Duration::from_millis(90),
                                    });
                                }
                            } else if panels.len() > depth + 1 {
                                panels[depth + 1].set_hover(None);
                            }
                        } else {
                            if pending_sub.is_some_and(|ps| ps.parent_depth == depth) {
                                pending_sub = None;
                            }
                            if panels.len() > depth + 1 && grace_close_from.is_none() {
                                grace_close_from =
                                    Some((depth + 1, now + Duration::from_millis(140)));
                            }
                        }
                    }
                    WM_MOUSEWHEEL => {
                        let wheel = ((msg.wParam.0 >> 16) & 0xFFFF) as i16;
                        let panel = &mut panels[depth];
                        if panel.max_scroll_y > 0.5 {
                            let step = -(wheel as f32 / 120.0) * ROW_H * 2.0;
                            panel.scroll_y = (panel.scroll_y + step).clamp(0.0, panel.max_scroll_y);
                            if let Some(hi) = panel.hover_index {
                                if let Some(ry) = panel.row_y_dip(hi) {
                                    panel.hover_y.snap(ry);
                                }
                            }
                            panel.dirty = true;
                        }
                    }
                    WM_LBUTTONUP | WM_RBUTTONUP => {
                        let lx = (msg.lParam.0 & 0xFFFF) as i16 as f32;
                        let ly = ((msg.lParam.0 >> 16) & 0xFFFF) as i16 as f32;
                        let scale = panels[depth].placement.scale;
                        if let Some(idx) = panels[depth].hit_test_dip(lx / scale, ly / scale) {
                            match &panels[depth].items[idx] {
                                MenuItem::Action {
                                    id, enabled: true, ..
                                } => {
                                    chosen = Some(*id);
                                    dismissing = true;
                                }
                                MenuItem::Submenu {
                                    enabled: true, ..
                                } => {
                                    pending_sub = None;
                                    grace_close_from = None;
                                    open_submenu_at(
                                        device,
                                        theme,
                                        &monitor,
                                        &mut panels,
                                        depth,
                                        idx,
                                        false,
                                    );
                                }
                                _ => {}
                            }
                        }
                    }
                    WM_KEYDOWN if depth == 0 => {
                        let vk = msg.wParam.0 as u16;
                        let active_depth = panels.len() - 1;
                        match vk {
                            x if x == VK_DOWN.0 => {
                                let next = find_next_interactive_index(
                                    &panels[active_depth].items,
                                    panels[active_depth].hover_index,
                                    1,
                                );
                                panels[active_depth].set_hover(next);
                            }
                            x if x == VK_UP.0 => {
                                let prev = find_next_interactive_index(
                                    &panels[active_depth].items,
                                    panels[active_depth].hover_index,
                                    -1,
                                );
                                panels[active_depth].set_hover(prev);
                            }
                            x if x == VK_RIGHT.0 => {
                                if let Some(hi) = panels[active_depth].hover_index {
                                    if matches!(
                                        panels[active_depth].items.get(hi),
                                        Some(MenuItem::Submenu { enabled: true, .. })
                                    ) {
                                        open_submenu_at(
                                            device,
                                            theme,
                                            &monitor,
                                            &mut panels,
                                            active_depth,
                                            hi,
                                            true,
                                        );
                                    }
                                }
                            }
                            x if x == VK_LEFT.0 => {
                                if panels.len() > 1 {
                                    panels.pop();
                                    if let Some(parent) = panels.last_mut() {
                                        parent.open_child_row = None;
                                        parent.dirty = true;
                                    }
                                }
                            }
                            x if x == VK_RETURN.0 || x == VK_SPACE.0 => {
                                if let Some(hi) = panels[active_depth].hover_index {
                                    match &panels[active_depth].items[hi] {
                                        MenuItem::Action {
                                            id, enabled: true, ..
                                        } => {
                                            chosen = Some(*id);
                                            dismissing = true;
                                        }
                                        MenuItem::Submenu {
                                            enabled: true, ..
                                        } => {
                                            open_submenu_at(
                                                device,
                                                theme,
                                                &monitor,
                                                &mut panels,
                                                active_depth,
                                                hi,
                                                true,
                                            );
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            x if x == VK_ESCAPE.0 => {
                                if panels.len() > 1 {
                                    panels.pop();
                                    if let Some(parent) = panels.last_mut() {
                                        parent.open_child_row = None;
                                        parent.dirty = true;
                                    }
                                } else {
                                    dismissing = true;
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            } else {
                // Click on a non-menu HWND in the same thread (e.g. NOACTIVATE dock) dismisses menu
                if matches!(msg.message, WM_LBUTTONDOWN | WM_RBUTTONDOWN) {
                    dismissing = true;
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        if deactivated.swap(false, Ordering::AcqRel) {
            let other = activated_other_hwnd.load(Ordering::Acquire);
            if !is_menu_hwnd(&panels, other) {
                dismissing = true;
            }
        }

        if !dismissing {
            if let Some(ps) = pending_sub {
                if now >= ps.trigger_at && ps.parent_depth < panels.len() {
                    pending_sub = None;
                    grace_close_from = None;
                    open_submenu_at(
                        device,
                        theme,
                        &monitor,
                        &mut panels,
                        ps.parent_depth,
                        ps.item_idx,
                        false,
                    );
                }
            }

            if let Some((close_depth, close_at)) = grace_close_from {
                if now >= close_at && close_depth < panels.len() {
                    grace_close_from = None;
                    panels.truncate(close_depth);
                    if let Some(parent) = panels.last_mut() {
                        parent.open_child_row = None;
                        parent.dirty = true;
                    }
                }
            }
        }

        if dismissing {
            for p in &mut panels {
                p.start_close();
            }
        }

        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let cursor_px = [pt.x, pt.y];

        for p in &mut panels {
            if p.is_animating()
                && p.update_and_render(theme, dt, time_sec, cursor_px) == RenderOutcome::DeviceLost
            {
                break 'modal;
            }
        }

        if dismissing
            && panels
                .iter()
                .all(|p| p.closing && p.transition.is_closed())
        {
            break;
        }

        let any_animating = panels.iter().any(PanelState::is_animating);
        if any_animating {
            unsafe {
                let _ = DwmFlush();
            }
        } else {
            let mut next_wake_ms = u32::MAX;
            if let Some(ps) = pending_sub {
                let rem = ps.trigger_at.saturating_duration_since(Instant::now());
                next_wake_ms = next_wake_ms.min((rem.as_millis() as u32).max(1));
            }
            if let Some((_, at)) = grace_close_from {
                let rem = at.saturating_duration_since(Instant::now());
                next_wake_ms = next_wake_ms.min((rem.as_millis() as u32).max(1));
            }
            unsafe {
                let _ = MsgWaitForMultipleObjects(None, false, next_wake_ms, QS_ALLINPUT);
            }
        }
    }

    drop(panels);
    chosen
}

fn open_submenu_at(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    monitor: &MonitorInfo,
    panels: &mut Vec<PanelState>,
    depth: usize,
    item_idx: usize,
    focus_first: bool,
) {
    if depth >= panels.len() {
        return;
    }
    if panels.len() > depth + 1 && panels[depth].open_child_row == Some(item_idx) {
        return;
    }

    panels.truncate(depth + 1);
    panels[depth].open_child_row = None;
    panels[depth].dirty = true;

    let sub_items = match panels[depth].items.get(item_idx) {
        Some(MenuItem::Submenu {
            enabled: true,
            items,
            ..
        }) if items.iter().any(MenuItem::is_interactive) => items.clone(),
        _ => return,
    };

    let Some(row_rect) = panels[depth].row_screen_rect_px(item_idx) else {
        return;
    };

    if let Some(mut sub_panel) = spawn_panel(
        device,
        sub_items,
        monitor,
        true,
        row_rect,
        None,
        theme,
    ) {
        if focus_first {
            let first = find_next_interactive_index(&sub_panel.items, None, 1);
            sub_panel.set_hover(first);
        }
        panels[depth].open_child_row = Some(item_idx);
        panels.push(sub_panel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_monitor(x: i32, y: i32, w: i32, h: i32, scale: f32) -> MonitorInfo {
        MonitorInfo {
            id: "mon-1".into(),
            is_primary: true,
            x,
            y,
            width: w,
            height: h,
            work_x: x,
            work_y: y,
            work_width: w,
            work_height: h,
            dpi_x: (96.0 * scale) as u32,
            dpi_y: (96.0 * scale) as u32,
            scale_factor: scale,
            refresh_hz: 180,
            is_portrait: w < h,
            hmonitor_raw: 0,
        }
    }

    #[test]
    fn placement_flips_when_near_right_and_bottom_edges() {
        let mon = test_monitor(0, 0, 1920, 1080, 1.0);
        let pl = compute_menu_placement(&mon, [1880, 1040], 240.0, 260.0);
        assert!(pl.opens_left);
        assert!(pl.opens_upward);
        assert!(pl.x_px + (SHADOW_PAD_DIP + 240.0) as i32 <= 1890);
        assert!(pl.y_px + (SHADOW_PAD_DIP + 260.0) as i32 <= 1050);
    }

    #[test]
    fn placement_handles_negative_multimonitor_coordinates() {
        let mon = test_monitor(-1920, 0, 1920, 1080, 1.5);
        let pl = compute_menu_placement(&mon, [-1800, 120], 220.0, 200.0);
        assert!(!pl.opens_left);
        assert!(!pl.opens_upward);
        assert!(pl.x_px >= -1920);
        assert!(pl.y_px >= 0);
        assert_eq!(pl.scale, 1.5);
    }

    #[test]
    fn submenu_placement_flips_left_near_right_edge() {
        let mon = test_monitor(0, 0, 1920, 1080, 1.0);
        let pl = compute_submenu_placement(&mon, [1680, 300, 210, 32], 220.0, 180.0);
        assert!(pl.opens_left);
        let pad = SHADOW_PAD_DIP as i32;
        assert!(pl.x_px + pad + 220 <= 1680 + 4);
    }

    #[test]
    fn keyboard_navigation_skips_headers_separators_and_disabled_items() {
        let items = vec![
            MenuItem::header("MiniGlass"),
            MenuItem::separator(),
            MenuItem::action(1, "Disabled").enabled(false),
            MenuItem::action(2, "First Active"),
            MenuItem::separator(),
            MenuItem::submenu("More", vec![MenuItem::action(3, "Nested")]),
            MenuItem::action(4, "DisabledEnd").enabled(false),
        ];

        assert_eq!(find_next_interactive_index(&items, None, 1), Some(3));
        assert_eq!(find_next_interactive_index(&items, None, -1), Some(5));
        assert_eq!(find_next_interactive_index(&items, Some(3), 1), Some(5));
        assert_eq!(find_next_interactive_index(&items, Some(5), 1), Some(3));
        assert_eq!(find_next_interactive_index(&items, Some(3), -1), Some(5));
    }

    #[test]
    fn menu_origin_transition_springs_open_and_closes_from_anchor() {
        let mon = test_monitor(0, 0, 1920, 1080, 1.0);
        let placement = compute_menu_placement(&mon, [300, 200], 220.0, 180.0);
        let mut tr = menu_origin_transition(&placement, false);
        assert_eq!(tr.anchor, placement.origin_dip);
        assert_eq!(tr.slide_from, [0.0, -8.0]);

        tr.open();
        for _ in 0..360 {
            tr.step(1.0 / 180.0);
        }
        let open = tr.sample();
        assert!((open.scale - 1.0).abs() < 1e-3);
        assert!((open.opacity - 1.0).abs() < 1e-3);

        tr.close();
        for _ in 0..360 {
            tr.step(1.0 / 180.0);
        }
        assert!(tr.is_closed());
    }
}
