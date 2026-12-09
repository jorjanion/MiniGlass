pub mod apps_index;
pub mod calculator;
pub mod launchpad;
pub mod search;
pub mod win_hook;

use anyhow::Result;
use std::collections::HashMap;
use std::sync::{mpsc, Arc};
use std::time::Instant;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, ID2D1RenderTarget,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetActiveWindow, SetFocus, VK_BACK, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId,
    KillTimer, SetForegroundWindow, SetTimer, ASFW_ANY, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_RBUTTONUP,
};
use windows::Foundation::Numerics::Matrix3x2;

use miniglass_core::config::{
    LauncherConfig, LaunchpadSectionKind, LaunchpadTile,
};
use miniglass_core::{
    cursor_monitor, enumerate_monitors, HardwareSnapshot, MediaSnapshot, MiniGlassConfig,
    MonitorInfo, PowerAction, ThemeTokens,
};
use miniglass_render::d2d_helpers::create_text_format;
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, create_bitmap_from_rgba, d2d_color, draw_app_icon_fallback,
    draw_brand_mark, draw_close_icon, draw_external_icon, draw_folder_icon, draw_gear_icon,
    draw_glass_pill, draw_hairline_h, draw_music_icon, draw_power_action_icon, draw_power_icon,
    draw_progress_bar, draw_search_icon, draw_telemetry_icon, draw_terminal_vector_icon,
    draw_text, draw_text_centered, draw_timer_icon, draw_widget_icon, hairline_color,
    surface_fill, CompositionSurface, GlassMenuTheme, GlassUniforms, PowerGlyph, RenderDevice,
    SpringValue, WindowPlacement,
};

use crate::apps_index::{index_installed_apps, AppIconCache, IndexedApp};
use crate::launchpad::{
    add_section, compute_drop_target, compute_launchpad_plan, delete_section, duplicate_tile,
    move_section, move_tile_in_section, move_tile_to_section, parse_accent_hex, remove_tile,
    rename_section, set_section_kind_and_cols, show_section_context_menu, show_tile_context_menu,
    toggle_section_collapsed, upsert_tile, ContextMenuOutcome, DragTileState, LaunchpadLayoutPlan,
    LaunchpadModal, ModalMode,
};
use crate::search::{build_spotlight_results, SearchResult, SearchResultKind};

#[derive(Debug, Clone, PartialEq)]
pub enum LauncherAction {
    None,
    OpenSettings,
    OpenLauncherSettings,
    SystemCommand(String),
    LaunchWidget(String),
    ConfigUpdated(LauncherConfig),
    EditTileRequest {
        section_id: String,
        tile_id: String,
    },
    AddTileRequest {
        section_id: String,
    },
    RenameSectionRequest {
        section_id: String,
    },
}

struct HitRect {
    rect: [f32; 4],
    action: ClickTarget,
}

#[derive(Clone)]
enum ClickTarget {
    ResultIndex(usize),
    SectionTile {
        section_id: String,
        tile_id: String,
        index_in_section: usize,
        section_len: usize,
    },
    SectionHeader {
        section_id: String,
    },
    SectionAddTile {
        section_id: String,
    },
    ToggleEditMode,
    AddSection,
    ModalField(usize),
    ModalKindCycle,
    ModalSave,
    ModalCancel,
    TogglePowerMenu,
    PowerAction(PowerAction),
    CancelPowerConfirm,
    PowerMenuBackdrop,
    ClearQuery,
    BackgroundDismiss,
}

/// Shared DIP geometry so GPU glass panels and Direct2D overlays align cleanly at any DPI.
struct LauncherLayout {
    search_rect: [f32; 4],
    power_btn_rect: [f32; 4],
    drop_rect: [f32; 4],
    visible_results: usize,
}

impl LauncherLayout {
    fn compute(
        dip_w: f32,
        dip_h: f32,
        result_count: usize,
        tile_count: usize,
        cols: usize,
    ) -> Self {
        let cols = cols.max(3);
        let btn_sz = 44.0f32;
        let btn_gap = 12.0f32;
        let max_total_w = (dip_w * 0.90).max(260.0);
        let search_w = (660.0f32).min((max_total_w - btn_sz - btn_gap).max(200.0));
        let total_w = search_w + btn_gap + btn_sz;
        let search_h = 56.0f32;
        let search_x = (dip_w - total_w) * 0.5;

        let tile_h = 112.0;
        let tile_rows = tile_count.max(1).div_ceil(cols).clamp(1, 3);
        let strip_h = 98.0;
        let strip_gap = 26.0;
        let tiles_gap = 30.0;
        let row_gap = 18.0;
        let tiles_total_h =
            tile_rows as f32 * tile_h + (tile_rows.saturating_sub(1)) as f32 * row_gap;
        let footer_reserve = 50.0;

        let nominal_h = search_h + strip_gap + strip_h + tiles_gap + tiles_total_h + footer_reserve;
        let search_y = ((dip_h - nominal_h) * 0.36).clamp(dip_h * 0.08, dip_h * 0.16);

        let drop_y = search_y + search_h + 10.0;
        let max_drop_h = (dip_h - drop_y - 36.0).max(120.0);
        let row_h = 54.0;
        let res_gap = 4.0;
        let pad = 10.0;
        let max_rows =
            (((max_drop_h - pad * 2.0 + res_gap) / (row_h + res_gap)).floor() as usize).max(1);
        let visible_results = result_count.min(max_rows);
        let drop_h = if visible_results > 0 {
            pad * 2.0
                + visible_results as f32 * row_h
                + (visible_results.saturating_sub(1)) as f32 * res_gap
        } else {
            0.0
        };

        let power_btn_rect = [
            search_x + search_w + btn_gap,
            search_y + (search_h - btn_sz) * 0.5,
            btn_sz,
            btn_sz,
        ];

        Self {
            search_rect: [search_x, search_y, search_w, search_h],
            power_btn_rect,
            drop_rect: [search_x, drop_y, search_w, drop_h],
            visible_results,
        }
    }
}

const CARET_BLINK_TIMER_ID: usize = 1;
const CARET_BLINK_INTERVAL_MS: u32 = 530;

pub struct LauncherController {
    device: Arc<RenderDevice>,
    surface: Option<CompositionSurface>,
    active_monitor: Option<MonitorInfo>,
    is_open: bool,
    is_closing: bool,
    open_spring: SpringValue,
    results_spring: SpringValue,
    drop_h_spring: SpringValue,
    search_focused: bool,
    caret_blink_epoch: Instant,
    last_caret_on: bool,
    query: String,
    selected_idx: usize,
    apps: Vec<IndexedApp>,
    apps_rx: mpsc::Receiver<Vec<IndexedApp>>,
    results: Vec<SearchResult>,
    hits: Vec<HitRect>,
    hover_pos_px: Option<[f32; 2]>,
    icon_rgba_cache: AppIconCache,
    icon_bmp_cache: HashMap<String, Option<ID2D1Bitmap1>>,
    icon_bmp_ctx_ptr: usize,
    edit_mode: bool,
    scroll_y: f32,
    max_scroll_y: f32,
    working_cfg: Option<LauncherConfig>,
    last_external_cfg: Option<LauncherConfig>,
    drag_state: Option<DragTileState>,
    modal: Option<LaunchpadModal>,
    last_plan: Option<LaunchpadLayoutPlan>,
    power_menu_open: bool,
    pending_power_confirm: Option<PowerAction>,
    last_accent: [f32; 4],
}

impl LauncherController {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        let (apps_tx, apps_rx) = mpsc::channel::<Vec<IndexedApp>>();
        let _ = std::thread::Builder::new()
            .name("miniglass-app-index".to_string())
            .spawn(move || {
                let apps = index_installed_apps();
                let _ = apps_tx.send(apps);
            });
        Self {
            device,
            surface: None,
            active_monitor: None,
            is_open: false,
            is_closing: false,
            open_spring: SpringValue::with_params(0.0, 420.0, 32.0),
            results_spring: SpringValue::with_params(0.0, 460.0, 34.0),
            drop_h_spring: SpringValue::with_params(0.0, 440.0, 34.0),
            search_focused: false,
            caret_blink_epoch: Instant::now(),
            last_caret_on: true,
            query: String::new(),
            selected_idx: 0,
            apps: Vec::new(),
            apps_rx,
            results: Vec::new(),
            hits: Vec::new(),
            hover_pos_px: None,
            icon_rgba_cache: AppIconCache::default(),
            icon_bmp_cache: HashMap::new(),
            icon_bmp_ctx_ptr: 0,
            edit_mode: false,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            working_cfg: None,
            last_external_cfg: None,
            drag_state: None,
            modal: None,
            last_plan: None,
            power_menu_open: false,
            pending_power_confirm: None,
            last_accent: [0.42, 0.72, 1.0, 1.0],
        }
    }

    pub fn poll_apps_index(&mut self) -> bool {
        let mut updated = false;
        while let Ok(apps) = self.apps_rx.try_recv() {
            self.apps = apps;
            updated = true;
        }
        if updated && self.is_open {
            self.refresh_results();
        }
        updated
    }

    pub fn is_open(&self) -> bool {
        self.is_open && !self.is_closing
    }

    pub fn hwnd_raw(&self) -> Option<isize> {
        self.surface.as_ref().map(|s| s.hwnd.0 as isize)
    }

    pub fn handle_timer(&mut self, timer_id: usize) -> bool {
        self.is_open && !self.is_closing && timer_id == CARET_BLINK_TIMER_ID
    }

    pub fn needs_redraw(&self) -> bool {
        if !self.is_open {
            return false;
        }
        self.open_spring.is_active()
            || self.results_spring.is_active()
            || self.drop_h_spring.is_active()
            || (!self.is_closing && self.caret_is_on() != self.last_caret_on)
    }

    fn caret_is_on(&self) -> bool {
        self.search_focused
            && !self.is_closing
            && (self.caret_blink_epoch.elapsed().as_millis() / CARET_BLINK_INTERVAL_MS as u128)
                .is_multiple_of(2)
    }

    fn reset_caret_blink(&mut self) {
        self.caret_blink_epoch = Instant::now();
        self.last_caret_on = true;
        if let Some(surf) = &self.surface {
            if self.is_open && !self.is_closing {
                unsafe {
                    let _ = SetTimer(
                        surf.hwnd,
                        CARET_BLINK_TIMER_ID,
                        CARET_BLINK_INTERVAL_MS,
                        None,
                    );
                }
            }
        }
    }

    pub fn toggle(&mut self, cfg: &MiniGlassConfig, target_monitor_id: Option<&str>) -> Result<()> {
        if self.is_open && !self.is_closing {
            self.close();
            return Ok(());
        }
        self.open(cfg, target_monitor_id)
    }

    pub fn open_in_edit_mode(
        &mut self,
        cfg: &MiniGlassConfig,
        target_monitor_id: Option<&str>,
    ) -> Result<()> {
        self.open(cfg, target_monitor_id)?;
        if self.is_open && !self.is_closing {
            self.edit_mode = true;
            self.search_focused = false;
        }
        Ok(())
    }

    fn sync_working_cfg<'a>(&'a mut self, external: &'a LauncherConfig) -> &'a LauncherConfig {
        if self.last_external_cfg.as_ref() != Some(external) {
            self.last_external_cfg = Some(external.clone());
            self.working_cfg = Some(external.clone());
        }
        self.working_cfg.as_ref().unwrap_or(external)
    }

    fn mutate_launcher_cfg<F>(&mut self, cfg: &MiniGlassConfig, f: F) -> LauncherAction
    where
        F: FnOnce(&mut LauncherConfig) -> bool,
    {
        if self.last_external_cfg.as_ref() != Some(&cfg.launcher) || self.working_cfg.is_none() {
            self.last_external_cfg = Some(cfg.launcher.clone());
            self.working_cfg = Some(cfg.launcher.clone());
        }
        if let Some(ref mut working) = self.working_cfg {
            working.ensure_sections_initialized();
            if f(working) {
                self.last_external_cfg = Some(working.clone());
                return LauncherAction::ConfigUpdated(working.clone());
            }
        }
        LauncherAction::None
    }

    fn commit_modal(&mut self, cfg: &MiniGlassConfig) -> LauncherAction {
        let Some(modal) = self.modal.take() else {
            return LauncherAction::None;
        };
        match modal.mode {
            ModalMode::RenameSection { section_id } => {
                self.mutate_launcher_cfg(cfg, |lc| rename_section(lc, &section_id, &modal.label))
            }
            ModalMode::EditTile {
                section_id,
                tile_id,
            } => {
                let label = if modal.label.trim().is_empty() {
                    modal.action.trim().to_string()
                } else {
                    modal.label.trim().to_string()
                };
                let action = modal.action.trim().to_string();
                if label.is_empty() || action.is_empty() {
                    return LauncherAction::None;
                }
                let icon_path = (!modal.icon_path.trim().is_empty())
                    .then(|| modal.icon_path.trim().to_string());
                let accent_hex = (!modal.accent_hex.trim().is_empty())
                    .then(|| modal.accent_hex.trim().to_string());
                let tile = LaunchpadTile {
                    id: tile_id.clone(),
                    label,
                    action,
                    tile_kind: modal.tile_kind,
                    icon_path,
                    accent_hex,
                    ..Default::default()
                };
                self.mutate_launcher_cfg(cfg, |lc| {
                    upsert_tile(lc, &section_id, Some(&tile_id), tile)
                })
            }
            ModalMode::AddTile { section_id } => {
                let action = modal.action.trim().to_string();
                let label = if modal.label.trim().is_empty() {
                    action.clone()
                } else {
                    modal.label.trim().to_string()
                };
                if label.is_empty() || action.is_empty() {
                    return LauncherAction::None;
                }
                let icon_path = (!modal.icon_path.trim().is_empty())
                    .then(|| modal.icon_path.trim().to_string());
                let accent_hex = (!modal.accent_hex.trim().is_empty())
                    .then(|| modal.accent_hex.trim().to_string());
                let tile = LaunchpadTile {
                    label,
                    action,
                    tile_kind: modal.tile_kind,
                    icon_path,
                    accent_hex,
                    ..Default::default()
                };
                self.mutate_launcher_cfg(cfg, |lc| upsert_tile(lc, &section_id, None, tile))
            }
        }
    }

    pub fn open(&mut self, cfg: &MiniGlassConfig, target_monitor_id: Option<&str>) -> Result<()> {
        if !cfg.launcher.enabled {
            return Ok(());
        }
        self.poll_apps_index();
        let monitors = enumerate_monitors();
        let monitor = if let Some(id) = target_monitor_id {
            monitors.iter().find(|m| m.id == id).cloned()
        } else if !cfg.launcher.open_on_cursor_monitor {
            cfg.launcher
                .fixed_monitor_id
                .as_ref()
                .and_then(|fid| monitors.iter().find(|m| &m.id == fid).cloned())
        } else {
            cursor_monitor()
        }
        .or_else(|| monitors.into_iter().next());

        let Some(mon) = monitor else {
            return Ok(());
        };

        self.last_external_cfg = Some(cfg.launcher.clone());
        self.working_cfg = Some(cfg.launcher.clone());

        let resuming_from_close = self.is_open && self.is_closing;
        if !resuming_from_close {
            self.query.clear();
            self.selected_idx = 0;
            self.results.clear();
            self.scroll_y = 0.0;
            self.drag_state = None;
            self.modal = None;
            self.power_menu_open = false;
            self.pending_power_confirm = None;
            self.open_spring.snap(0.0);
            self.results_spring.snap(0.0);
            self.drop_h_spring.snap(0.0);
        }
        self.is_open = true;
        self.is_closing = false;
        self.open_spring.set_target(1.0);
        self.search_focused = true;

        if let Some(surf) = &mut self.surface {
            surf.set_bounds(mon.x, mon.y, mon.width, mon.height, mon.scale_factor)?;
            surf.set_topmost(true);
            if !resuming_from_close {
                let _ = surf.render_frame(&[], |_, _, _| {});
                surf.refresh_backdrop_blur(3);
            }
            surf.show();
            force_foreground(surf.hwnd);
        } else {
            let mut surf = CompositionSurface::new(
                self.device.clone(),
                "MiniGlassLauncherWindow",
                "MiniGlass Launchpad",
                WindowPlacement {
                    x: mon.x,
                    y: mon.y,
                    width: mon.width,
                    height: mon.height,
                    topmost: true,
                    click_through: false,
                    no_activate: false,
                },
                mon.scale_factor,
                None,
            )?;
            let _ = surf.render_frame(&[], |_, _, _| {});
            surf.refresh_backdrop_blur(3);
            surf.show();
            force_foreground(surf.hwnd);
            self.surface = Some(surf);
        }
        self.active_monitor = Some(mon);
        self.reset_caret_blink();
        Ok(())
    }

    pub fn close(&mut self) {
        if !self.is_open || self.is_closing {
            return;
        }
        self.is_closing = true;
        self.search_focused = false;
        self.drag_state = None;
        self.modal = None;
        self.power_menu_open = false;
        self.pending_power_confirm = None;
        self.open_spring.set_target(0.0);
        if let Some(surf) = &self.surface {
            unsafe {
                let _ = KillTimer(surf.hwnd, CARET_BLINK_TIMER_ID);
            }
        }
    }

    fn finish_close(&mut self) {
        self.is_open = false;
        self.is_closing = false;
        self.search_focused = false;
        self.edit_mode = false;
        self.drag_state = None;
        self.modal = None;
        self.power_menu_open = false;
        self.pending_power_confirm = None;
        self.scroll_y = 0.0;
        self.open_spring.snap(0.0);
        self.results_spring.snap(0.0);
        self.drop_h_spring.snap(0.0);
        self.query.clear();
        self.results.clear();
        if let Some(surf) = &self.surface {
            unsafe {
                let _ = KillTimer(surf.hwnd, CARET_BLINK_TIMER_ID);
            }
            surf.hide();
        }
    }

    pub fn handle_char(&mut self, ch: char) {
        if !self.is_open || self.is_closing {
            return;
        }
        if !ch.is_control() {
            if let Some(modal) = &mut self.modal {
                modal.push_char(ch);
                self.reset_caret_blink();
                return;
            }
            self.power_menu_open = false;
            self.pending_power_confirm = None;
            self.query.push(ch);
            self.refresh_results();
            self.reset_caret_blink();
        }
    }

    pub fn handle_key(&mut self, vk: u16, cfg: &MiniGlassConfig) -> LauncherAction {
        if !self.is_open || self.is_closing {
            return LauncherAction::None;
        }
        if self.modal.is_some() {
            if vk == VK_ESCAPE.0 {
                self.modal = None;
                self.reset_caret_blink();
                return LauncherAction::None;
            }
            if vk == VK_BACK.0 {
                if let Some(modal) = &mut self.modal {
                    modal.pop_char();
                }
                self.reset_caret_blink();
                return LauncherAction::None;
            }
            if vk == VK_TAB.0 || vk == VK_DOWN.0 {
                if let Some(modal) = &mut self.modal {
                    modal.next_field();
                }
                self.reset_caret_blink();
                return LauncherAction::None;
            }
            if vk == VK_UP.0 {
                if let Some(modal) = &mut self.modal {
                    modal.prev_field();
                }
                self.reset_caret_blink();
                return LauncherAction::None;
            }
            if vk == VK_RETURN.0 {
                self.reset_caret_blink();
                return self.commit_modal(cfg);
            }
            return LauncherAction::None;
        }

        if vk == VK_ESCAPE.0 {
            if self.pending_power_confirm.take().is_some() {
                return LauncherAction::None;
            }
            if self.power_menu_open {
                self.power_menu_open = false;
                return LauncherAction::None;
            }
            if !self.query.is_empty() {
                self.query.clear();
                self.refresh_results();
                self.reset_caret_blink();
            } else if self.edit_mode {
                self.edit_mode = false;
            } else {
                self.close();
            }
            return LauncherAction::None;
        }
        if vk == VK_BACK.0 {
            self.query.pop();
            self.refresh_results();
            self.reset_caret_blink();
            return LauncherAction::None;
        }
        if vk == VK_UP.0 && !self.results.is_empty() {
            self.selected_idx = self.selected_idx.saturating_sub(1);
            self.reset_caret_blink();
            return LauncherAction::None;
        }
        if vk == VK_DOWN.0 && !self.results.is_empty() {
            self.selected_idx = (self.selected_idx + 1).min(self.results.len() - 1);
            self.reset_caret_blink();
            return LauncherAction::None;
        }
        if vk == VK_RETURN.0 && !self.results.is_empty() {
            let idx = self.selected_idx.min(self.results.len() - 1);
            return self.execute_result(idx, cfg);
        }
        LauncherAction::None
    }

    pub fn handle_mouse_wheel(&mut self, delta: i16) {
        if !self.is_open || self.is_closing || !self.results.is_empty() || self.modal.is_some() {
            return;
        }
        let step = -(delta as f32 / 120.0) * 52.0;
        self.scroll_y = (self.scroll_y + step).clamp(0.0, self.max_scroll_y);
    }

    pub fn handle_mouse(
        &mut self,
        msg: u32,
        x_px: i32,
        y_px: i32,
        cfg: &MiniGlassConfig,
    ) -> LauncherAction {
        if !self.is_open || self.is_closing {
            return LauncherAction::None;
        }
        let scale = self
            .active_monitor
            .as_ref()
            .map(|m| m.scale_factor)
            .unwrap_or(1.0);
        let dx = x_px as f32 / scale;
        let dy = y_px as f32 / scale;

        if msg == WM_MOUSEMOVE {
            self.hover_pos_px = Some([x_px as f32, y_px as f32]);
            let threshold = if self.edit_mode { 4.5 } else { 8.0 };
            if let Some(drag) = &mut self.drag_state {
                drag.curr_dip = [dx, dy];
                if !drag.active && (dx - drag.start_dip[0]).hypot(dy - drag.start_dip[1]) > threshold {
                    drag.active = true;
                }
                if drag.active {
                    drag.drop_target = self
                        .last_plan
                        .as_ref()
                        .and_then(|plan| compute_drop_target(plan, [dx, dy]));
                }
            }
            return LauncherAction::None;
        }

        if msg == WM_LBUTTONDOWN {
            if self.modal.is_none() && self.results.is_empty() {
                if let Some(plan) = &self.last_plan {
                    for sec in &plan.sections {
                        for t in &sec.tiles {
                            if point_in_rect(dx, dy, t.rect) {
                                self.drag_state = Some(DragTileState {
                                    source_section_id: t.section_id.clone(),
                                    source_tile_id: t.tile_id.clone(),
                                    label: t.tile.label.clone(),
                                    start_dip: [dx, dy],
                                    curr_dip: [dx, dy],
                                    active: false,
                                    drop_target: None,
                                });
                                return LauncherAction::None;
                            }
                        }
                    }
                }
            }
            return LauncherAction::None;
        }

        if msg == WM_RBUTTONUP {
            self.drag_state = None;
            if self.modal.is_some() || !self.results.is_empty() {
                return LauncherAction::None;
            }
            return self.handle_right_click(dx, dy, cfg);
        }

        if msg != WM_LBUTTONUP {
            return LauncherAction::None;
        }

        if let Some(drag) = self.drag_state.take() {
            if drag.active {
                if let Some(dt) = drag.drop_target {
                    return self.mutate_launcher_cfg(cfg, |lc| {
                        move_tile_to_section(
                            lc,
                            &drag.source_section_id,
                            &drag.source_tile_id,
                            &dt.section_id,
                            Some(dt.insert_index),
                        )
                    });
                }
                return LauncherAction::None;
            }
        }

        let mut hit_target = None;
        for h in self.hits.iter().rev() {
            if point_in_rect(dx, dy, h.rect) {
                hit_target = Some(h.action.clone());
                break;
            }
        }

        let Some(target) = hit_target else {
            return LauncherAction::None;
        };

        match target {
            ClickTarget::ModalField(idx) => {
                if let Some(modal) = &mut self.modal {
                    modal.active_field = idx;
                }
                self.reset_caret_blink();
                LauncherAction::None
            }
            ClickTarget::ModalKindCycle => {
                if let Some(modal) = &mut self.modal {
                    modal.cycle_kind();
                }
                self.reset_caret_blink();
                LauncherAction::None
            }
            ClickTarget::ModalSave => self.commit_modal(cfg),
            ClickTarget::ModalCancel => {
                self.modal = None;
                LauncherAction::None
            }
            ClickTarget::TogglePowerMenu => {
                self.power_menu_open = !self.power_menu_open;
                if !self.power_menu_open {
                    self.pending_power_confirm = None;
                }
                LauncherAction::None
            }
            ClickTarget::PowerAction(action) => {
                if action.needs_confirmation() && self.pending_power_confirm != Some(action) {
                    self.pending_power_confirm = Some(action);
                    LauncherAction::None
                } else {
                    self.pending_power_confirm = None;
                    self.power_menu_open = false;
                    self.close();
                    LauncherAction::SystemCommand(action.id().to_string())
                }
            }
            ClickTarget::CancelPowerConfirm => {
                self.pending_power_confirm = None;
                LauncherAction::None
            }
            ClickTarget::PowerMenuBackdrop => LauncherAction::None,
            ClickTarget::ResultIndex(i) => self.execute_result(i, cfg),
            ClickTarget::SectionTile {
                section_id,
                tile_id,
                ..
            } => {
                let tile_opt = {
                    let lc = self.sync_working_cfg(&cfg.launcher);
                    lc.resolved_sections()
                        .into_iter()
                        .find(|s| s.id == section_id)
                        .and_then(|s| s.tiles.into_iter().find(|t| t.id == tile_id))
                };
                if let Some(tile) = tile_opt {
                    if self.edit_mode {
                        self.modal = Some(LaunchpadModal::for_edit_tile(section_id, &tile));
                        self.reset_caret_blink();
                        return LauncherAction::None;
                    }
                    let act = self.execute_tile(&tile.action, &tile.tile_kind);
                    self.close();
                    return act;
                }
                LauncherAction::None
            }
            ClickTarget::SectionHeader { section_id } => {
                self.mutate_launcher_cfg(cfg, |lc| toggle_section_collapsed(lc, &section_id))
            }
            ClickTarget::SectionAddTile { section_id } => {
                self.modal = Some(LaunchpadModal::for_add_tile(section_id));
                self.reset_caret_blink();
                LauncherAction::None
            }
            ClickTarget::ToggleEditMode => {
                self.edit_mode = !self.edit_mode;
                LauncherAction::None
            }
            ClickTarget::AddSection => {
                let mut created_id = String::new();
                let act = self.mutate_launcher_cfg(cfg, |lc| {
                    created_id = add_section(lc, "New Section", LaunchpadSectionKind::TileGrid);
                    true
                });
                if !created_id.is_empty() {
                    self.modal = Some(LaunchpadModal::for_rename_section(
                        created_id,
                        "New Section",
                    ));
                    self.reset_caret_blink();
                }
                act
            }
            ClickTarget::ClearQuery => {
                self.query.clear();
                self.refresh_results();
                self.reset_caret_blink();
                LauncherAction::None
            }
            ClickTarget::BackgroundDismiss => {
                if self.modal.is_some() {
                    self.modal = None;
                    return LauncherAction::None;
                }
                if self.power_menu_open {
                    self.power_menu_open = false;
                    self.pending_power_confirm = None;
                    return LauncherAction::None;
                }
                self.close();
                LauncherAction::None
            }
        }
    }

    fn handle_right_click(&mut self, dx: f32, dy: f32, cfg: &MiniGlassConfig) -> LauncherAction {
        let Some(hwnd) = self.surface.as_ref().map(|s| s.hwnd) else {
            return LauncherAction::None;
        };
        let sections = self.sync_working_cfg(&cfg.launcher).resolved_sections();

        let mut hit_tile: Option<(String, String, usize, usize)> = None;
        for h in self.hits.iter().rev() {
            if point_in_rect(dx, dy, h.rect) {
                if let ClickTarget::SectionTile {
                    section_id,
                    tile_id,
                    index_in_section,
                    section_len,
                } = &h.action
                {
                    hit_tile = Some((
                        section_id.clone(),
                        tile_id.clone(),
                        *index_in_section,
                        *section_len,
                    ));
                    break;
                }
            }
        }

        if let Some((sec_id, tile_id, idx, len)) = hit_tile {
            let menu_theme = GlassMenuTheme::from_config(cfg, self.last_accent);
            let outcome = show_tile_context_menu(&self.device, &menu_theme, &sections, &sec_id, idx, len);
            if self.is_open && !self.is_closing {
                unsafe {
                    let _ = SetForegroundWindow(hwnd);
                }
            }
            match outcome {
                ContextMenuOutcome::LaunchTile => {
                    if let Some(tile) = sections
                        .iter()
                        .find(|s| s.id == sec_id)
                        .and_then(|s| s.tiles.iter().find(|t| t.id == tile_id))
                    {
                        let act = self.execute_tile(&tile.action, &tile.tile_kind);
                        self.close();
                        return act;
                    }
                }
                ContextMenuOutcome::EditTile => {
                    if let Some(tile) = sections
                        .iter()
                        .find(|s| s.id == sec_id)
                        .and_then(|s| s.tiles.iter().find(|t| t.id == tile_id))
                    {
                        self.modal = Some(LaunchpadModal::for_edit_tile(sec_id, tile));
                        self.reset_caret_blink();
                    }
                }
                ContextMenuOutcome::MoveTileLeft => {
                    return self.mutate_launcher_cfg(cfg, |lc| {
                        move_tile_in_section(lc, &sec_id, &tile_id, -1)
                    });
                }
                ContextMenuOutcome::MoveTileRight => {
                    return self.mutate_launcher_cfg(cfg, |lc| {
                        move_tile_in_section(lc, &sec_id, &tile_id, 1)
                    });
                }
                ContextMenuOutcome::MoveTileToSection(dst_id) => {
                    return self.mutate_launcher_cfg(cfg, |lc| {
                        move_tile_to_section(lc, &sec_id, &tile_id, &dst_id, None)
                    });
                }
                ContextMenuOutcome::DuplicateTile => {
                    return self
                        .mutate_launcher_cfg(cfg, |lc| duplicate_tile(lc, &sec_id, &tile_id));
                }
                ContextMenuOutcome::RemoveTile => {
                    return self
                        .mutate_launcher_cfg(cfg, |lc| remove_tile(lc, &sec_id, &tile_id));
                }
                _ => {}
            }
            return LauncherAction::None;
        }

        let target_sec_id = self
            .last_plan
            .as_ref()
            .and_then(|plan| {
                plan.sections
                    .iter()
                    .find(|s| {
                        point_in_rect(dx, dy, s.header_rect)
                            || point_in_rect(dx, dy, s.bounds_rect)
                    })
                    .map(|s| s.section_id.clone())
            })
            .or_else(|| sections.first().map(|s| s.id.clone()))
            .unwrap_or_else(|| "sec-pinned".into());

        let menu_theme = GlassMenuTheme::from_config(cfg, self.last_accent);
        let outcome = show_section_context_menu(
            &self.device,
            &menu_theme,
            &sections,
            &target_sec_id,
            self.edit_mode,
            &self.apps,
        );
        if self.is_open && !self.is_closing {
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
        }
        match outcome
        {
            ContextMenuOutcome::AddCustomTile(sid) => {
                self.modal = Some(LaunchpadModal::for_add_tile(sid));
                self.reset_caret_blink();
            }
            ContextMenuOutcome::AddPresetTile {
                section_id,
                label,
                action,
                tile_kind,
            } => {
                let tile = LaunchpadTile {
                    label,
                    action,
                    tile_kind,
                    ..Default::default()
                };
                return self.mutate_launcher_cfg(cfg, |lc| upsert_tile(lc, &section_id, None, tile));
            }
            ContextMenuOutcome::AddSection => {
                let mut created = String::new();
                let act = self.mutate_launcher_cfg(cfg, |lc| {
                    created = add_section(lc, "New Section", LaunchpadSectionKind::TileGrid);
                    true
                });
                if !created.is_empty() {
                    self.modal =
                        Some(LaunchpadModal::for_rename_section(created, "New Section"));
                    self.reset_caret_blink();
                }
                return act;
            }
            ContextMenuOutcome::RenameSection(sid) => {
                let current_title = sections
                    .iter()
                    .find(|s| s.id == sid)
                    .map(|s| s.title.as_str())
                    .unwrap_or("Section");
                self.modal = Some(LaunchpadModal::for_rename_section(sid, current_title));
                self.reset_caret_blink();
            }
            ContextMenuOutcome::SetSectionKind(sid, kind) => {
                return self.mutate_launcher_cfg(cfg, |lc| {
                    set_section_kind_and_cols(lc, &sid, Some(kind), None)
                });
            }
            ContextMenuOutcome::SetSectionCols(sid, cols) => {
                return self.mutate_launcher_cfg(cfg, |lc| {
                    set_section_kind_and_cols(lc, &sid, None, Some(cols))
                });
            }
            ContextMenuOutcome::MoveSection(sid, delta) => {
                return self.mutate_launcher_cfg(cfg, |lc| move_section(lc, &sid, delta));
            }
            ContextMenuOutcome::DeleteSection(sid) => {
                return self.mutate_launcher_cfg(cfg, |lc| delete_section(lc, &sid));
            }
            ContextMenuOutcome::ToggleEditMode => {
                self.edit_mode = !self.edit_mode;
            }
            ContextMenuOutcome::OpenLauncherSettings => {
                self.close();
                return LauncherAction::OpenLauncherSettings;
            }
            _ => {}
        }
        LauncherAction::None
    }

    fn refresh_results(&mut self) {
        self.results = build_spotlight_results(&self.query, &self.apps);
        self.selected_idx = 0;
        self.results_spring
            .set_target(if self.results.is_empty() { 0.0 } else { 1.0 });
    }

    fn execute_result(&mut self, idx: usize, cfg: &MiniGlassConfig) -> LauncherAction {
        let Some(res) = self.results.get(idx).cloned() else {
            return LauncherAction::None;
        };
        let out = match res.kind {
            SearchResultKind::Calculator { value } => {
                copy_to_clipboard(&value);
                LauncherAction::None
            }
            SearchResultKind::App { exec_path } => {
                shell_open(&exec_path);
                LauncherAction::None
            }
            SearchResultKind::WebSearch { query } => {
                let encoded = query.replace(' ', "+");
                let url = cfg.launcher.web_search_template.replace("{query}", &encoded);
                shell_open(&url);
                LauncherAction::None
            }
            SearchResultKind::SystemCommand { command_id } => {
                if command_id == "settings" {
                    LauncherAction::OpenSettings
                } else {
                    LauncherAction::SystemCommand(command_id)
                }
            }
        };
        self.close();
        out
    }

    fn execute_tile(&self, action: &str, kind: &str) -> LauncherAction {
        match action {
            "miniglass://settings" => return LauncherAction::OpenSettings,
            "miniglass://launcher_settings" => return LauncherAction::OpenLauncherSettings,
            _ => {}
        }
        if let Some(cmd) = action.strip_prefix("miniglass://") {
            return LauncherAction::SystemCommand(cmd.to_string());
        }
        if kind == "widget" {
            return LauncherAction::LaunchWidget(action.to_string());
        }
        shell_open(action);
        LauncherAction::None
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_and_render(
        &mut self,
        cfg: &MiniGlassConfig,
        tokens: &ThemeTokens,
        accent: [f32; 4],
        hw: &HardwareSnapshot,
        media: &MediaSnapshot,
        dt: f32,
        time_sec: f32,
    ) -> Result<bool> {
        if !self.is_open {
            return Ok(false);
        }
        self.last_accent = accent;
        let open_anim = self.open_spring.step(dt);
        let res_anim = self.results_spring.step(dt);

        if self.is_closing && self.open_spring.value <= 0.008 && !open_anim {
            self.finish_close();
            return Ok(false);
        }

        let caret_on = self.caret_is_on();
        self.last_caret_on = caret_on;
        let search_focused = self.search_focused;
        let sections = self.sync_working_cfg(&cfg.launcher).resolved_sections();

        let Some(surf) = &mut self.surface else {
            return Ok(false);
        };
        let Some(mon) = &self.active_monitor else {
            return Ok(false);
        };

        let sw = surf.width as f32;
        let sh = surf.height as f32;
        let scale = mon.scale_factor.max(0.5);
        let dip_w = sw / scale;
        let dip_h = sh / scale;

        let target_layout = LauncherLayout::compute(
            dip_w,
            dip_h,
            self.results.len(),
            cfg.launcher.tiles.len(),
            cfg.launcher.columns.max(3),
        );
        self.drop_h_spring.set_target(target_layout.drop_rect[3]);
        if self.results.is_empty() && self.drop_h_spring.value <= 1.0 {
            self.drop_h_spring.snap(0.0);
        }
        let drop_anim = self.drop_h_spring.step(dt);

        let plan = compute_launchpad_plan(
            dip_w,
            dip_h,
            target_layout.search_rect,
            cfg.launcher.columns.max(3),
            &sections,
            self.edit_mode,
            self.scroll_y,
        );
        self.max_scroll_y = plan.max_scroll_y;
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll_y);

        let open_val = self.open_spring.value;
        let alpha = open_val.clamp(0.0, 1.0);
        let panel_scale = 0.94 + 0.06 * open_val;
        let panel_slide_y = (1.0 - open_val) * 18.0;
        let res_t = self.results_spring.value.clamp(0.0, 1.0);
        let anim_drop_h = self.drop_h_spring.value.max(0.0);

        let cursor_px = self.hover_pos_px.unwrap_or([sw * 0.5, sh * 0.3]);
        let hover_dip = self.hover_pos_px.map(|[x, y]| [x / scale, y / scale]);

        let modal_rect = self.modal.as_ref().map(|m| modal_rect_dip(dip_w, dip_h, m));
        let power_menu_rect = if self.power_menu_open {
            Some(power_popover_rect(dip_w, dip_h, target_layout.power_btn_rect))
        } else {
            None
        };
        let panels = make_launcher_glass_panels(
            tokens,
            accent,
            sw,
            sh,
            scale,
            cfg.glass.effective_launcher(),
            alpha,
            panel_scale,
            panel_slide_y,
            res_t,
            anim_drop_h,
            time_sec,
            cursor_px,
            search_focused || !self.query.is_empty(),
            &target_layout,
            &plan,
            modal_rect,
            power_menu_rect,
        );

        let dwrite = surf.device.dwrite_factory.clone();
        let d2d_factory = surf.device.d2d_factory.clone();
        let ctx_ptr = surf.d2d_ctx.as_raw() as usize;
        if ctx_ptr != self.icon_bmp_ctx_ptr {
            self.icon_bmp_cache.clear();
            self.icon_bmp_ctx_ptr = ctx_ptr;
        }
        let query = self.query.clone();
        let results = self.results.clone();
        let selected_idx = self.selected_idx;
        let edit_mode = self.edit_mode;
        let drag_state = self.drag_state.clone();
        let modal = self.modal.clone();
        let power_menu_open = self.power_menu_open;
        let pending_power_confirm = self.pending_power_confirm;
        let hits = &mut self.hits;
        let icon_rgba_cache = &mut self.icon_rgba_cache;
        let icon_bmp_cache = &mut self.icon_bmp_cache;
        hits.clear();

        surf.render_frame(&panels, |ctx, dip_w, dip_h| {
            draw_launcher_d2d(
                ctx,
                &dwrite,
                &d2d_factory,
                dip_w,
                dip_h,
                alpha,
                panel_scale,
                panel_slide_y,
                res_t,
                anim_drop_h,
                tokens,
                accent,
                hw,
                media,
                &query,
                search_focused,
                caret_on,
                &results,
                selected_idx,
                &target_layout,
                &plan,
                edit_mode,
                drag_state.as_ref(),
                modal.as_ref(),
                power_menu_open,
                pending_power_confirm,
                hover_dip,
                icon_rgba_cache,
                icon_bmp_cache,
                hits,
            );
        })?;

        self.last_plan = Some(plan);

        if self.is_closing && self.open_spring.value <= 0.008 {
            self.finish_close();
            return Ok(false);
        }

        Ok(open_anim || res_anim || drop_anim)
    }
}

fn transform_rect_around(r: [f32; 4], cx: f32, cy: f32, scale: f32, slide_y: f32) -> [f32; 4] {
    [
        cx + (r[0] - cx) * scale,
        cy + (r[1] - cy) * scale + slide_y,
        (r[2] * scale).max(2.0),
        (r[3] * scale).max(2.0),
    ]
}

fn apply_glass_opacity(u: &mut GlassUniforms, alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    u.tint_color[3] *= a;
    u.specular_color[3] *= a;
    u.accent_color[3] *= a;
    u.blur_mix *= a;
    u.refraction_strength *= a;
    u.chromatic_strength *= a;
    u.noise_dither *= a;
}

fn apply_launcher_panel_opacity(g: &mut GlassUniforms, tokens: &ThemeTokens, launcher_opacity: f32) {
    let op = (launcher_opacity.clamp(0.15, 1.0) + 0.08).clamp(0.20, 0.98);
    apply_surface_opacity(g, tokens, op);
}

fn modal_rect_dip(dip_w: f32, dip_h: f32, modal: &LaunchpadModal) -> [f32; 4] {
    let w = (460.0f32).min(dip_w * 0.84);
    let h = match modal.mode {
        ModalMode::RenameSection { .. } => 176.0,
        ModalMode::EditTile { .. } | ModalMode::AddTile { .. } => 380.0,
    };
    [(dip_w - w) * 0.5, (dip_h - h) * 0.45, w, h]
}

fn power_popover_rect(dip_w: f32, dip_h: f32, power_btn_rect: [f32; 4]) -> [f32; 4] {
    let w = 248.0f32;
    let h = 308.0f32;
    let x = (power_btn_rect[0] + power_btn_rect[2] - w).clamp(12.0, (dip_w - w - 12.0).max(12.0));
    let y = (power_btn_rect[1] + power_btn_rect[3] + 10.0).min((dip_h - h - 12.0).max(12.0));
    [x, y, w, h]
}

#[allow(clippy::too_many_arguments)]
fn make_launcher_glass_panels(
    tokens: &ThemeTokens,
    accent: [f32; 4],
    sw: f32,
    sh: f32,
    scale_factor: f32,
    launcher_opacity: f32,
    alpha: f32,
    panel_scale: f32,
    panel_slide_y: f32,
    res_t: f32,
    anim_drop_h: f32,
    time_sec: f32,
    cursor_px: [f32; 2],
    query_active: bool,
    layout: &LauncherLayout,
    plan: &LaunchpadLayoutPlan,
    modal_rect: Option<[f32; 4]>,
    power_menu_rect: Option<[f32; 4]>,
) -> Vec<GlassUniforms> {
    if alpha <= 0.005 {
        return Vec::new();
    }
    let scale = scale_factor.max(0.5);
    let dip_w = sw / scale;
    let dip_h = sh / scale;
    let origin_cx = dip_w * 0.5;
    let origin_cy = dip_h * 0.36;
    let launcher_op = launcher_opacity.clamp(0.15, 1.0);

    let mut backdrop_glass = make_glass_uniforms_from_theme(
        tokens,
        accent,
        sw,
        sh,
        [0.0, 0.0, sw, sh],
        0.0,
        time_sec,
        0.0,
        cursor_px,
    );
    backdrop_glass.tint_color = if tokens.oled_pure {
        [0.0, 0.0, 0.0, (0.35 + 0.60 * launcher_op).clamp(0.35, 0.96) * alpha]
    } else if tokens.dark {
        [0.03, 0.05, 0.10, (0.25 + 0.68 * launcher_op).clamp(0.25, 0.96) * alpha]
    } else {
        [0.92, 0.95, 0.99, (0.25 + 0.62 * launcher_op).clamp(0.25, 0.90) * alpha]
    };
    backdrop_glass.blur_mix = (0.45 + 0.55 * launcher_op).clamp(0.45, 1.0) * alpha;
    backdrop_glass.refraction_strength = 0.0;
    backdrop_glass.chromatic_strength = 0.0;
    backdrop_glass.specular_color = [0.0; 4];
    backdrop_glass.accent_color = [0.0; 4];
    backdrop_glass.noise_dither *= alpha;

    let search_dip =
        transform_rect_around(layout.search_rect, origin_cx, origin_cy, panel_scale, panel_slide_y);
    let search_px = scale_rect(search_dip, scale);
    let search_hover = if query_active { 0.45 } else { 0.24 } * alpha;
    let mut search_glass = make_glass_uniforms_from_theme(
        tokens,
        accent,
        sw,
        sh,
        search_px,
        (search_dip[3] * 0.5) * scale,
        time_sec,
        search_hover,
        cursor_px,
    );
    apply_launcher_panel_opacity(&mut search_glass, tokens, launcher_op);
    apply_glass_opacity(&mut search_glass, alpha);

    let pwr_dip =
        transform_rect_around(layout.power_btn_rect, origin_cx, origin_cy, panel_scale, panel_slide_y);
    let pwr_px = scale_rect(pwr_dip, scale);
    let mut pwr_glass = make_glass_uniforms_from_theme(
        tokens,
        accent,
        sw,
        sh,
        pwr_px,
        (pwr_dip[2] * 0.5) * scale,
        time_sec,
        if power_menu_rect.is_some() { 0.42 } else { 0.20 } * alpha,
        cursor_px,
    );
    apply_launcher_panel_opacity(&mut pwr_glass, tokens, launcher_op);
    apply_glass_opacity(&mut pwr_glass, alpha);

    let mut panels = vec![backdrop_glass, search_glass, pwr_glass];

    if res_t > 0.02 && anim_drop_h > 4.0 {
        let drop_raw = [
            layout.drop_rect[0],
            layout.drop_rect[1],
            layout.drop_rect[2],
            anim_drop_h,
        ];
        let drop_dip =
            transform_rect_around(drop_raw, origin_cx, origin_cy, panel_scale, panel_slide_y);
        let mut drop_glass = make_glass_uniforms_from_theme(
            tokens,
            accent,
            sw,
            sh,
            scale_rect(drop_dip, scale),
            22.0 * panel_scale * scale,
            time_sec,
            0.22 * alpha * res_t,
            cursor_px,
        );
        apply_launcher_panel_opacity(&mut drop_glass, tokens, launcher_op);
        apply_glass_opacity(&mut drop_glass, alpha * res_t);
        panels.push(drop_glass);
    }

    let lp_t = 1.0 - res_t;
    if lp_t > 0.02 {
        for sec in &plan.sections {
            if sec.collapsed {
                continue;
            }
            match sec.kind {
                LaunchpadSectionKind::WidgetsStrip => {
                    for item in &sec.tiles {
                        let card_dip = transform_rect_around(
                            item.rect,
                            origin_cx,
                            origin_cy,
                            panel_scale,
                            panel_slide_y,
                        );
                        let card_accent = item
                            .tile
                            .accent_hex
                            .as_deref()
                            .and_then(parse_accent_hex)
                            .unwrap_or(accent);
                        let mut card_glass = make_glass_uniforms_from_theme(
                            tokens,
                            card_accent,
                            sw,
                            sh,
                            scale_rect(card_dip, scale),
                            18.0 * panel_scale * scale,
                            time_sec,
                            0.10 * alpha * lp_t,
                            cursor_px,
                        );
                        apply_launcher_panel_opacity(&mut card_glass, tokens, launcher_op);
                        apply_glass_opacity(&mut card_glass, alpha * lp_t);
                        panels.push(card_glass);
                    }
                }
                LaunchpadSectionKind::ShortcutsBar => {
                    for item in &sec.tiles {
                        let chip_dip = transform_rect_around(
                            item.rect,
                            origin_cx,
                            origin_cy,
                            panel_scale,
                            panel_slide_y,
                        );
                        let chip_accent = item
                            .tile
                            .accent_hex
                            .as_deref()
                            .and_then(parse_accent_hex)
                            .unwrap_or(accent);
                        let mut chip_glass = make_glass_uniforms_from_theme(
                            tokens,
                            chip_accent,
                            sw,
                            sh,
                            scale_rect(chip_dip, scale),
                            14.0 * panel_scale * scale,
                            time_sec,
                            0.08 * alpha * lp_t,
                            cursor_px,
                        );
                        apply_launcher_panel_opacity(&mut chip_glass, tokens, launcher_op);
                        apply_glass_opacity(&mut chip_glass, alpha * lp_t);
                        panels.push(chip_glass);
                    }
                }
                LaunchpadSectionKind::TileGrid => {}
            }
        }
    }

    if let Some(m_dip) = modal_rect {
        let mut m_glass = make_glass_uniforms_from_theme(
            tokens,
            accent,
            sw,
            sh,
            scale_rect(m_dip, scale),
            22.0 * scale,
            time_sec,
            0.30 * alpha,
            cursor_px,
        );
        apply_launcher_panel_opacity(&mut m_glass, tokens, launcher_op);
        apply_glass_opacity(&mut m_glass, alpha);
        panels.push(m_glass);
    }

    if let Some(pm_raw) = power_menu_rect {
        let pm_dip = transform_rect_around(pm_raw, origin_cx, origin_cy, panel_scale, panel_slide_y);
        let mut pm_glass = make_glass_uniforms_from_theme(
            tokens,
            accent,
            sw,
            sh,
            scale_rect(pm_dip, scale),
            18.0 * panel_scale * scale,
            time_sec,
            0.28 * alpha,
            cursor_px,
        );
        apply_launcher_panel_opacity(&mut pm_glass, tokens, launcher_op);
        apply_glass_opacity(&mut pm_glass, alpha);
        panels.push(pm_glass);
    }

    panels
}

#[allow(clippy::too_many_arguments)]
fn draw_launcher_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    alpha: f32,
    panel_scale: f32,
    panel_slide_y: f32,
    res_t: f32,
    anim_drop_h: f32,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    query: &str,
    search_focused: bool,
    caret_on: bool,
    results: &[SearchResult],
    selected_idx: usize,
    layout: &LauncherLayout,
    plan: &LaunchpadLayoutPlan,
    edit_mode: bool,
    drag_state: Option<&DragTileState>,
    modal: Option<&LaunchpadModal>,
    power_menu_open: bool,
    pending_power_confirm: Option<PowerAction>,
    hover_dip: Option<[f32; 2]>,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hits: &mut Vec<HitRect>,
) {
    if alpha <= 0.005 {
        return;
    }

    hits.push(HitRect {
        rect: [0.0, 0.0, dip_w, dip_h],
        action: ClickTarget::BackgroundDismiss,
    });

    let use_anim_layer =
        alpha < 0.998 || (panel_scale - 1.0).abs() > 0.0005 || panel_slide_y.abs() > 0.05;
    unsafe {
        if use_anim_layer {
            let cx = dip_w * 0.5;
            let cy = dip_h * 0.36;
            let xform = Matrix3x2 {
                M11: panel_scale,
                M12: 0.0,
                M21: 0.0,
                M22: panel_scale,
                M31: cx * (1.0 - panel_scale),
                M32: cy * (1.0 - panel_scale) + panel_slide_y,
            };
            ctx.SetTransform(&xform);
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: D2D_RECT_F {
                    left: -10000.0,
                    top: -10000.0,
                    right: 10000.0,
                    bottom: 10000.0,
                },
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: alpha.clamp(0.0, 1.0),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                ..Default::default()
            };
            ctx.PushLayer(&params, None);
        }
    }

    draw_spotlight_search_bar(
        ctx,
        dwrite,
        d2d_factory,
        layout.search_rect,
        tokens,
        accent,
        query,
        search_focused && modal.is_none(),
        caret_on && modal.is_none(),
        results.len(),
        hover_dip,
        hits,
    );

    draw_launcher_power_button(
        ctx,
        d2d_factory,
        layout.power_btn_rect,
        tokens,
        accent,
        power_menu_open,
        hover_dip,
        hits,
    );

    if !results.is_empty() && res_t > 0.01 {
        let anim_layout = LauncherLayout {
            drop_rect: [
                layout.drop_rect[0],
                layout.drop_rect[1],
                layout.drop_rect[2],
                anim_drop_h.max(layout.drop_rect[3].min(60.0)),
            ],
            ..*layout
        };
        let fade_res = res_t < 0.995;
        unsafe {
            if fade_res {
                let params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: D2D_RECT_F {
                        left: anim_layout.drop_rect[0] - 8.0,
                        top: anim_layout.drop_rect[1] - 8.0,
                        right: anim_layout.drop_rect[0] + anim_layout.drop_rect[2] + 8.0,
                        bottom: anim_layout.drop_rect[1] + anim_layout.drop_rect[3] + 8.0,
                    },
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: res_t,
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                    ..Default::default()
                };
                ctx.PushLayer(&params, None);
            }
        }
        draw_spotlight_results(
            ctx,
            dwrite,
            d2d_factory,
            &anim_layout,
            tokens,
            accent,
            results,
            selected_idx,
            hover_dip,
            icon_rgba_cache,
            icon_bmp_cache,
            hits,
        );
        unsafe {
            if fade_res {
                ctx.PopLayer();
            }
        }
    }

    let lp_t = 1.0 - res_t;
    if results.is_empty() && lp_t > 0.01 {
        let fade_lp = lp_t < 0.995;
        unsafe {
            if fade_lp {
                let params = D2D1_LAYER_PARAMETERS1 {
                    contentBounds: D2D_RECT_F {
                        left: -10000.0,
                        top: -10000.0,
                        right: 10000.0,
                        bottom: 10000.0,
                    },
                    maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    maskTransform: Matrix3x2::identity(),
                    opacity: lp_t,
                    layerOptions: D2D1_LAYER_OPTIONS1_NONE,
                    ..Default::default()
                };
                ctx.PushLayer(&params, None);
            }
        }

        draw_launchpad_sections(
            ctx,
            dwrite,
            d2d_factory,
            dip_w,
            dip_h,
            plan,
            tokens,
            accent,
            hw,
            media,
            edit_mode,
            drag_state,
            hover_dip,
            icon_rgba_cache,
            icon_bmp_cache,
            hits,
        );

        unsafe {
            if fade_lp {
                ctx.PopLayer();
            }
        }
    }

    if let Some(m) = modal {
        draw_launchpad_modal(
            ctx,
            dwrite,
            dip_w,
            dip_h,
            m,
            caret_on,
            tokens,
            accent,
            hover_dip,
            hits,
        );
    }

    if power_menu_open {
        let pm_rect = power_popover_rect(dip_w, dip_h, layout.power_btn_rect);
        draw_launcher_power_popover(
            ctx,
            dwrite,
            d2d_factory,
            pm_rect,
            tokens,
            accent,
            pending_power_confirm,
            hover_dip,
            hits,
        );
    }

    unsafe {
        if use_anim_layer {
            ctx.PopLayer();
            ctx.SetTransform(&Matrix3x2::identity());
        }
    }
}

fn power_glyph_for(action: PowerAction) -> PowerGlyph {
    match action {
        PowerAction::Lock => PowerGlyph::Lock,
        PowerAction::SwitchUser => PowerGlyph::SwitchUser,
        PowerAction::SignOut => PowerGlyph::SignOut,
        PowerAction::Sleep => PowerGlyph::Sleep,
        PowerAction::Restart => PowerGlyph::Restart,
        PowerAction::ShutDown => PowerGlyph::Power,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_launcher_power_button(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    menu_open: bool,
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) {
    let hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, rect));
    let r = rect[2].min(rect[3]) * 0.5;
    let fill = if menu_open {
        [accent[0], accent[1], accent[2], 0.24]
    } else if hov {
        surface_fill(tokens, 0.14)
    } else {
        [0.0; 4]
    };
    let border = if menu_open {
        [accent[0], accent[1], accent[2], 0.62]
    } else if hov {
        [accent[0], accent[1], accent[2], 0.36]
    } else {
        hairline_color(tokens, 0.18)
    };
    draw_glass_pill(ctx, rect, r, fill, border, 1.0);
    let icon_col = if menu_open || hov {
        accent
    } else {
        tokens.text_primary
    };
    draw_power_icon(
        ctx,
        d2d_factory,
        [rect[0] + 10.0, rect[1] + 10.0, rect[2] - 20.0, rect[3] - 20.0],
        icon_col,
    );
    hits.push(HitRect {
        rect,
        action: ClickTarget::TogglePowerMenu,
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_launcher_power_popover(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    pending_confirm: Option<PowerAction>,
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) {
    let pri = tokens.text_primary;
    let sec = tokens.text_secondary;
    let line = hairline_color(tokens, 0.16);
    draw_glass_pill(ctx, rect, 18.0, [0.0; 4], hairline_color(tokens, 0.22), 1.0);
    hits.push(HitRect {
        rect,
        action: ClickTarget::PowerMenuBackdrop,
    });

    let px = rect[0] + 12.0;
    let pw = (rect[2] - 24.0).max(120.0);
    let py = rect[1] + 12.0;

    draw_text(
        ctx,
        dwrite,
        "Power & Session",
        [px, py, pw - 90.0, 18.0],
        12.4,
        600,
        pri,
        false,
        false,
    );
    let user = miniglass_core::current_windows_username();
    draw_text(
        ctx,
        dwrite,
        &user,
        [px + pw - 88.0, py + 1.0, 88.0, 16.0],
        10.0,
        500,
        sec,
        true,
        false,
    );
    draw_hairline_h(ctx, px, py + 24.0, pw, line);

    let mut cy = py + 31.0;
    let row_h = 37.0;
    let gap = 5.0;
    for (idx, action) in PowerAction::all().iter().copied().enumerate() {
        if idx == 3 {
            draw_hairline_h(ctx, px + 2.0, cy + 2.0, pw - 4.0, line);
            cy += 10.0;
        }
        let rr = [px, cy, pw, row_h];
        let hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, rr));
        if pending_confirm == Some(action) {
            let warn = if action.is_destructive() {
                [0.96, 0.40, 0.44, 1.0]
            } else {
                accent
            };
            draw_glass_pill(
                ctx,
                rr,
                10.0,
                [warn[0], warn[1], warn[2], 0.18],
                [warn[0], warn[1], warn[2], 0.44],
                0.85,
            );
            draw_text(
                ctx,
                dwrite,
                &format!("{}?", action.label()),
                [rr[0] + 10.0, rr[1] + 9.0, pw - 126.0, 18.0],
                11.0,
                600,
                pri,
                false,
                false,
            );
            let ok_r = [rr[0] + pw - 114.0, rr[1] + 7.0, 56.0, 23.0];
            let ok_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, ok_r));
            draw_glass_pill(
                ctx,
                ok_r,
                7.0,
                [warn[0], warn[1], warn[2], if ok_hov { 0.42 } else { 0.28 }],
                [warn[0], warn[1], warn[2], 0.56],
                0.75,
            );
            draw_text_centered(ctx, dwrite, "Confirm", ok_r, 9.5, 600, pri);
            hits.push(HitRect {
                rect: ok_r,
                action: ClickTarget::PowerAction(action),
            });

            let cancel_r = [rr[0] + pw - 54.0, rr[1] + 7.0, 48.0, 23.0];
            let c_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, cancel_r));
            draw_glass_pill(
                ctx,
                cancel_r,
                7.0,
                surface_fill(tokens, if c_hov { 0.16 } else { 0.08 }),
                line,
                0.7,
            );
            draw_text_centered(ctx, dwrite, "Cancel", cancel_r, 9.4, 500, sec);
            hits.push(HitRect {
                rect: cancel_r,
                action: ClickTarget::CancelPowerConfirm,
            });
        } else {
            let icon_col = if action.is_destructive() && hov {
                [0.98, 0.46, 0.48, 0.98]
            } else if hov {
                accent
            } else {
                pri
            };
            draw_glass_pill(
                ctx,
                rr,
                10.0,
                surface_fill(tokens, if hov { 0.15 } else { 0.07 }),
                if hov {
                    hairline_color(tokens, 0.24)
                } else {
                    line
                },
                0.75,
            );
            draw_power_action_icon(
                ctx,
                d2d_factory,
                [rr[0] + 10.0, rr[1] + 8.5, 20.0, 20.0],
                power_glyph_for(action),
                icon_col,
            );
            draw_text(
                ctx,
                dwrite,
                action.label(),
                [rr[0] + 38.0, rr[1] + 5.0, pw - 46.0, 15.0],
                11.0,
                600,
                pri,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                action.subtitle(),
                [rr[0] + 38.0, rr[1] + 20.0, pw - 46.0, 13.0],
                9.2,
                400,
                sec,
                false,
                false,
            );
            hits.push(HitRect {
                rect: rr,
                action: ClickTarget::PowerAction(action),
            });
        }
        cy += row_h + gap;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_spotlight_search_bar(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    tokens: &ThemeTokens,
    accent: [f32; 4],
    query: &str,
    search_focused: bool,
    caret_on: bool,
    result_count: usize,
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) {
    let [bar_x, bar_y, bar_w, bar_h] = rect;
    let pill_r = bar_h * 0.5;
    let active = !query.is_empty();

    // Crisp focus ring immediately on open + stronger glow when typing
    if search_focused || active {
        let glow_alpha = if active {
            if tokens.oled_pure { 0.12 } else { 0.16 }
        } else if tokens.oled_pure {
            0.06
        } else {
            0.09
        };
        let rim_alpha = if active { 0.56 } else { 0.36 };
        draw_glass_pill(
            ctx,
            [bar_x - 1.0, bar_y - 1.0, bar_w + 2.0, bar_h + 2.0],
            pill_r + 1.0,
            [0.0; 4],
            [accent[0], accent[1], accent[2], glow_alpha],
            4.0,
        );
        draw_glass_pill(
            ctx,
            [bar_x + 0.5, bar_y + 0.5, bar_w - 1.0, bar_h - 1.0],
            pill_r - 0.5,
            [0.0; 4],
            [accent[0], accent[1], accent[2], rim_alpha],
            1.1,
        );
    } else {
        draw_glass_pill(
            ctx,
            [bar_x + 0.5, bar_y + 0.5, bar_w - 1.0, bar_h - 1.0],
            pill_r - 0.5,
            [0.0; 4],
            hairline_color(tokens, 0.18),
            0.9,
        );
    }

    let icon_sz = 22.0;
    let icon_col = if active || search_focused {
        accent
    } else {
        [accent[0], accent[1], accent[2], 0.90]
    };
    draw_search_icon(
        ctx,
        d2d_factory,
        [bar_x + 20.0, bar_y + (bar_h - icon_sz) * 0.5, icon_sz, icon_sz],
        icon_col,
    );

    let text_x = bar_x + 52.0;
    let right_reserve = if active { 132.0 } else { 150.0 };
    let text_w = (bar_w - 52.0 - right_reserve).max(120.0);
    let caret_h = 22.0;

    if query.is_empty() {
        if caret_on {
            draw_glass_pill(
                ctx,
                [text_x, bar_y + (bar_h - caret_h) * 0.5, 2.0, caret_h],
                1.0,
                accent,
                [0.0; 4],
                0.0,
            );
        }
        draw_text_left_vcentered(
            ctx,
            dwrite,
            "Search apps, math, web, or commands",
            [text_x + 5.0, bar_y, (text_w - 5.0).max(80.0), bar_h],
            16.0,
            400,
            tokens.text_secondary,
        );

        // Sleek right-side quick mode hint pills
        let pill_fill = surface_fill(tokens, 0.08);
        let pill_border = hairline_color(tokens, 0.14);
        let web_pill = [bar_x + bar_w - 68.0, bar_y + (bar_h - 24.0) * 0.5, 52.0, 24.0];
        let math_pill = [web_pill[0] - 64.0, web_pill[1], 56.0, 24.0];
        draw_glass_pill(ctx, math_pill, 12.0, pill_fill, pill_border, 0.7);
        draw_text_centered(
            ctx,
            dwrite,
            "= Math",
            math_pill,
            10.5,
            500,
            tokens.text_secondary,
        );
        draw_glass_pill(ctx, web_pill, 12.0, pill_fill, pill_border, 0.7);
        draw_text_centered(
            ctx,
            dwrite,
            "? Web",
            web_pill,
            10.5,
            500,
            tokens.text_secondary,
        );
    } else {
        draw_text_left_vcentered(
            ctx,
            dwrite,
            query,
            [text_x, bar_y, text_w, bar_h],
            16.5,
            500,
            tokens.text_primary,
        );

        if caret_on {
            let caret_x =
                text_x + measure_text_width(dwrite, query, 16.5, 500, text_w).min(text_w - 4.0) + 2.5;
            draw_glass_pill(
                ctx,
                [caret_x, bar_y + (bar_h - caret_h) * 0.5, 2.0, caret_h],
                1.0,
                accent,
                [0.0; 4],
                0.0,
            );
        }

        let clear_sz = 26.0;
        let clear_r = [
            bar_x + bar_w - clear_sz - 16.0,
            bar_y + (bar_h - clear_sz) * 0.5,
            clear_sz,
            clear_sz,
        ];
        let clear_hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, clear_r));
        draw_glass_pill(
            ctx,
            clear_r,
            clear_sz * 0.5,
            surface_fill(tokens, if clear_hovered { 0.18 } else { 0.09 }),
            hairline_color(tokens, if clear_hovered { 0.24 } else { 0.12 }),
            0.75,
        );
        draw_close_icon(
            ctx,
            d2d_factory,
            inset_rect(clear_r, 4.0),
            tokens.text_secondary,
        );
        hits.push(HitRect {
            rect: clear_r,
            action: ClickTarget::ClearQuery,
        });

        let count_label = if result_count == 1 {
            "1 match".to_string()
        } else {
            format!("{result_count} matches")
        };
        draw_text_right_vcentered(
            ctx,
            dwrite,
            &count_label,
            [clear_r[0] - 88.0, bar_y, 78.0, bar_h],
            11.0,
            500,
            tokens.text_secondary,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_spotlight_results(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    layout: &LauncherLayout,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    results: &[SearchResult],
    selected_idx: usize,
    hover_dip: Option<[f32; 2]>,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hits: &mut Vec<HitRect>,
) {
    let [drop_x, drop_y, drop_w, drop_h] = layout.drop_rect;
    draw_glass_pill(
        ctx,
        [drop_x + 0.5, drop_y + 0.5, drop_w - 1.0, drop_h - 1.0],
        21.5,
        [0.0; 4],
        hairline_color(tokens, 0.14),
        0.8,
    );

    let pad = 10.0;
    let row_h = 54.0;
    let row_gap = 4.0;

    for (i, res) in results.iter().take(layout.visible_results).enumerate() {
        let ry = drop_y + pad + i as f32 * (row_h + row_gap);
        let row_r = [drop_x + pad, ry, drop_w - pad * 2.0, row_h];
        let selected = i == selected_idx;
        let hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, row_r));

        if selected {
            let sel_alpha = if tokens.oled_pure {
                0.18
            } else if tokens.dark {
                0.22
            } else {
                0.16
            };
            draw_glass_pill(
                ctx,
                row_r,
                13.0,
                [accent[0], accent[1], accent[2], sel_alpha],
                [accent[0], accent[1], accent[2], 0.42],
                1.0,
            );
            draw_glass_pill(
                ctx,
                [row_r[0] + 4.0, row_r[1] + 16.0, 3.0, 22.0],
                1.5,
                accent,
                [0.0; 4],
                0.0,
            );
        } else if hovered {
            draw_glass_pill(
                ctx,
                row_r,
                13.0,
                surface_fill(tokens, 0.09),
                hairline_color(tokens, 0.14),
                0.8,
            );
        }

        // Crisp left app icon (extracted without shortcut arrow) or vector squircle fallback
        let icon_r = [row_r[0] + 15.0, row_r[1] + 10.0, 34.0, 34.0];
        draw_result_icon(
            ctx,
            d2d_factory,
            icon_r,
            &res.kind,
            tokens,
            accent,
            icon_rgba_cache,
            icon_bmp_cache,
        );

        // Right-side category pill + Enter shortcut keycap on active row
        let show_enter = selected || hovered;
        let enter_text = if matches!(res.kind, SearchResultKind::Calculator { .. }) {
            "Enter · Copy"
        } else {
            "Enter"
        };
        let enter_w = if matches!(res.kind, SearchResultKind::Calculator { .. }) {
            82.0
        } else {
            50.0
        };
        let right_pad = 12.0;
        let badge_w = 46.0;
        let badge_h = 22.0;

        let badge_x = if show_enter {
            let enter_r = [
                row_r[0] + row_r[2] - right_pad - enter_w,
                row_r[1] + (row_h - badge_h) * 0.5,
                enter_w,
                badge_h,
            ];
            draw_glass_pill(
                ctx,
                enter_r,
                7.0,
                surface_fill(tokens, if selected { 0.16 } else { 0.11 }),
                hairline_color(tokens, if selected { 0.28 } else { 0.18 }),
                0.9,
            );
            draw_text_centered(
                ctx,
                dwrite,
                enter_text,
                enter_r,
                10.5,
                600,
                tokens.text_primary,
            );
            enter_r[0] - badge_w - 8.0
        } else {
            row_r[0] + row_r[2] - right_pad - badge_w
        };

        let badge_r = [badge_x, row_r[1] + (row_h - badge_h) * 0.5, badge_w, badge_h];
        let cat_col = result_category_color(&res.kind, accent);
        let badge_text_col = if selected && tokens.dark {
            [
                (cat_col[0] * 0.35 + 0.65).min(1.0),
                (cat_col[1] * 0.35 + 0.65).min(1.0),
                (cat_col[2] * 0.35 + 0.65).min(1.0),
                0.98,
            ]
        } else {
            cat_col
        };
        draw_glass_pill(
            ctx,
            badge_r,
            7.0,
            [cat_col[0], cat_col[1], cat_col[2], if selected { 0.28 } else { 0.14 }],
            [cat_col[0], cat_col[1], cat_col[2], if selected { 0.45 } else { 0.30 }],
            0.8,
        );
        draw_text_centered(
            ctx,
            dwrite,
            &res.badge,
            badge_r,
            9.5,
            600,
            badge_text_col,
        );

        let text_x = icon_r[0] + icon_r[2] + 13.0;
        let text_w = (badge_r[0] - text_x - 14.0).max(80.0);
        draw_text(
            ctx,
            dwrite,
            &res.title,
            [text_x, row_r[1] + 8.5, text_w, 20.0],
            14.0,
            600,
            tokens.text_primary,
            false,
            false,
        );
        draw_text(
            ctx,
            dwrite,
            &res.subtitle,
            [text_x, row_r[1] + 28.5, text_w, 16.0],
            11.5,
            400,
            tokens.text_secondary,
            false,
            false,
        );

        hits.push(HitRect {
            rect: row_r,
            action: ClickTarget::ResultIndex(i),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_launchpad_sections(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    plan: &LaunchpadLayoutPlan,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    edit_mode: bool,
    drag_state: Option<&DragTileState>,
    hover_dip: Option<[f32; 2]>,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hits: &mut Vec<HitRect>,
) {
    // Top Launchpad toolbar: Edit Layout + Add Section (in edit mode)
    let edit_hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, plan.edit_btn_rect));
    let (edit_fill, edit_border, edit_text_col) = if edit_mode {
        (
            [accent[0], accent[1], accent[2], 0.24],
            [accent[0], accent[1], accent[2], 0.56],
            tokens.text_primary,
        )
    } else {
        (
            surface_fill(tokens, if edit_hovered { 0.14 } else { 0.07 }),
            hairline_color(tokens, if edit_hovered { 0.24 } else { 0.14 }),
            tokens.text_secondary,
        )
    };
    draw_glass_pill(ctx, plan.edit_btn_rect, 13.0, edit_fill, edit_border, 0.9);
    draw_text_centered(
        ctx,
        dwrite,
        if edit_mode { "Done Editing" } else { "Edit Layout" },
        plan.edit_btn_rect,
        11.0,
        600,
        edit_text_col,
    );
    hits.push(HitRect {
        rect: plan.edit_btn_rect,
        action: ClickTarget::ToggleEditMode,
    });

    if let Some(add_sec_r) = plan.add_section_btn_rect {
        let add_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, add_sec_r));
        draw_glass_pill(
            ctx,
            add_sec_r,
            13.0,
            surface_fill(tokens, if add_hov { 0.16 } else { 0.08 }),
            hairline_color(tokens, if add_hov { 0.28 } else { 0.16 }),
            0.9,
        );
        draw_text_centered(
            ctx,
            dwrite,
            "+ Add Section",
            add_sec_r,
            11.0,
            600,
            tokens.text_primary,
        );
        hits.push(HitRect {
            rect: add_sec_r,
            action: ClickTarget::AddSection,
        });
    }

    // Clip scrollable sections region above footer
    let clip_rect = D2D_RECT_F {
        left: 0.0,
        top: plan.content_top - 4.0,
        right: dip_w,
        bottom: (dip_h - 34.0).max(plan.content_top + 60.0),
    };
    unsafe {
        ctx.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }

    for sec in &plan.sections {
        if sec.bounds_rect[1] + sec.bounds_rect[3] < clip_rect.top - 20.0
            || sec.bounds_rect[1] > clip_rect.bottom + 20.0
        {
            continue;
        }

        if edit_mode {
            draw_glass_pill(
                ctx,
                sec.bounds_rect,
                16.0,
                surface_fill(tokens, 0.025),
                hairline_color(tokens, 0.12),
                0.75,
            );
        }

        let header_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, sec.header_rect));
        let chevron = if sec.collapsed { ">" } else { "v" };
        let header_label = format!("{}  {} ({})", chevron, sec.title, sec.tiles.len());
        draw_text_left_vcentered(
            ctx,
            dwrite,
            &header_label,
            [
                sec.header_rect[0] + 4.0,
                sec.header_rect[1],
                (sec.header_rect[2] - 90.0).max(100.0),
                sec.header_rect[3],
            ],
            11.5,
            600,
            if header_hov {
                tokens.text_primary
            } else {
                [
                    tokens.text_secondary[0],
                    tokens.text_secondary[1],
                    tokens.text_secondary[2],
                    tokens.text_secondary[3] * 0.90,
                ]
            },
        );
        hits.push(HitRect {
            rect: [
                sec.header_rect[0],
                sec.header_rect[1],
                (sec.header_rect[2] - 86.0).max(100.0),
                sec.header_rect[3],
            ],
            action: ClickTarget::SectionHeader {
                section_id: sec.section_id.clone(),
            },
        });

        if let Some(add_r) = sec.add_btn_rect {
            let add_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, add_r));
            draw_glass_pill(
                ctx,
                add_r,
                11.0,
                [
                    accent[0],
                    accent[1],
                    accent[2],
                    if add_hov { 0.28 } else { 0.16 },
                ],
                [accent[0], accent[1], accent[2], 0.42],
                0.8,
            );
            draw_text_centered(
                ctx,
                dwrite,
                "+ Add Tile",
                add_r,
                10.5,
                600,
                tokens.text_primary,
            );
            hits.push(HitRect {
                rect: add_r,
                action: ClickTarget::SectionAddTile {
                    section_id: sec.section_id.clone(),
                },
            });
        }

        if !sec.collapsed {
            let sec_len = sec.tiles.len();
            for item in &sec.tiles {
                let hovered = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, item.rect));
                let tile_accent = item
                    .tile
                    .accent_hex
                    .as_deref()
                    .and_then(parse_accent_hex)
                    .unwrap_or(accent);
                let is_dragged = drag_state.is_some_and(|d| {
                    d.active && d.source_section_id == item.section_id && d.source_tile_id == item.tile_id
                });

                match sec.kind {
                    LaunchpadSectionKind::WidgetsStrip => {
                        draw_widget_strip_card(
                            ctx,
                            dwrite,
                            d2d_factory,
                            item.rect,
                            &item.tile,
                            tokens,
                            tile_accent,
                            hw,
                            media,
                            hovered,
                            edit_mode,
                            icon_rgba_cache,
                            icon_bmp_cache,
                        );
                    }
                    LaunchpadSectionKind::TileGrid => {
                        draw_launchpad_tile_card(
                            ctx,
                            dwrite,
                            d2d_factory,
                            item.rect,
                            &item.tile,
                            tokens,
                            tile_accent,
                            hw,
                            media,
                            hovered,
                            edit_mode,
                            is_dragged,
                            icon_rgba_cache,
                            icon_bmp_cache,
                        );
                    }
                    LaunchpadSectionKind::ShortcutsBar => {
                        draw_shortcut_chip(
                            ctx,
                            dwrite,
                            d2d_factory,
                            item.rect,
                            &item.tile,
                            tokens,
                            tile_accent,
                            hovered,
                            edit_mode,
                            is_dragged,
                            icon_rgba_cache,
                            icon_bmp_cache,
                        );
                    }
                }

                hits.push(HitRect {
                    rect: item.rect,
                    action: ClickTarget::SectionTile {
                        section_id: item.section_id.clone(),
                        tile_id: item.tile_id.clone(),
                        index_in_section: item.index_in_section,
                        section_len: sec_len,
                    },
                });
            }

            if let Some(slot_r) = sec.add_slot_rect {
                let slot_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, slot_r));
                draw_glass_pill(
                    ctx,
                    slot_r,
                    16.0,
                    surface_fill(tokens, if slot_hov { 0.12 } else { 0.05 }),
                    [
                        accent[0],
                        accent[1],
                        accent[2],
                        if slot_hov { 0.55 } else { 0.28 },
                    ],
                    1.0,
                );
                draw_text_centered(
                    ctx,
                    dwrite,
                    "+ Add",
                    slot_r,
                    12.0,
                    600,
                    if slot_hov {
                        tokens.text_primary
                    } else {
                        tokens.text_secondary
                    },
                );
                hits.push(HitRect {
                    rect: slot_r,
                    action: ClickTarget::SectionAddTile {
                        section_id: sec.section_id.clone(),
                    },
                });
            }
        }
    }

    if let Some(drag) = drag_state.filter(|d| d.active) {
        if let Some(dt) = &drag.drop_target {
            draw_glass_pill(ctx, dt.indicator_rect, 2.0, accent, [0.0; 4], 0.0);
        }
        let ghost = [
            drag.curr_dip[0] - 58.0,
            drag.curr_dip[1] - 20.0,
            116.0,
            40.0,
        ];
        draw_glass_pill(
            ctx,
            ghost,
            14.0,
            [accent[0], accent[1], accent[2], 0.32],
            [1.0, 1.0, 1.0, 0.45],
            1.2,
        );
        draw_text_centered(
            ctx,
            dwrite,
            &drag.label,
            ghost,
            12.0,
            600,
            tokens.text_primary,
        );
    }

    unsafe {
        ctx.PopAxisAlignedClip();
    }

    let hint_col = [
        tokens.text_secondary[0],
        tokens.text_secondary[1],
        tokens.text_secondary[2],
        tokens.text_secondary[3] * 0.72,
    ];
    let hint_text = if edit_mode {
        "Drag tiles to reorder   ·   Click tile to edit   ·   Right-click for options   ·   Esc to exit edit mode"
    } else {
        "Type anywhere to search   ·   Right-click any tile or section to customize   ·   Esc to close"
    };
    draw_text_centered(
        ctx,
        dwrite,
        hint_text,
        [plan.grid_x, (dip_h - 28.0).max(plan.content_top + 40.0), plan.grid_w, 22.0],
        11.5,
        400,
        hint_col,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_widget_strip_card(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    tile: &LaunchpadTile,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    hovered: bool,
    edit_mode: bool,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) {
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let track_col = surface_fill(tokens, 0.10);
    let [cx, cy, card_w, card_h] = rect;

    if hovered || edit_mode {
        let border_col = if edit_mode {
            [accent[0], accent[1], accent[2], if hovered { 0.65 } else { 0.36 }]
        } else {
            hairline_color(tokens, 0.18)
        };
        draw_glass_pill(
            ctx,
            rect,
            18.0,
            surface_fill(tokens, if hovered { 0.07 } else { 0.02 }),
            border_col,
            if edit_mode { 1.1 } else { 0.8 },
        );
    }

    match tile.action.as_str() {
        "widget:clock_calendar" => {
            let (time_str, date_str) = local_time_and_date();
            draw_text(
                ctx,
                dwrite,
                "LOCAL TIME",
                [cx + 18.0, cy + 13.0, card_w - 58.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.82],
                false,
                false,
            );
            draw_timer_icon(
                ctx,
                d2d_factory,
                [cx + card_w - 34.0, cy + 11.0, 18.0, 18.0],
                [accent[0], accent[1], accent[2], 0.88],
            );
            draw_text(
                ctx,
                dwrite,
                &time_str,
                [cx + 18.0, cy + 29.0, card_w - 36.0, 36.0],
                30.0,
                600,
                text_pri,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                &date_str,
                [cx + 18.0, cy + 68.0, card_w - 36.0, 18.0],
                12.0,
                500,
                text_sec,
                false,
                false,
            );
        }
        "widget:media_player" => {
            let art_r = [cx + 16.0, cy + 15.0, 46.0, 46.0];
            draw_glass_pill(
                ctx,
                art_r,
                12.0,
                [
                    accent[0] * 0.32 + 0.08,
                    accent[1] * 0.32 + 0.10,
                    accent[2] * 0.36 + 0.16,
                    0.72,
                ],
                hairline_color(tokens, 0.22),
                0.9,
            );
            draw_music_icon(
                ctx,
                d2d_factory,
                inset_rect(art_r, 8.0),
                [0.96, 0.98, 1.0, 0.94],
            );
            let meta_x = art_r[0] + art_r[2] + 12.0;
            let meta_w = (cx + card_w - 16.0 - meta_x).max(60.0);
            let media_status = if media.active {
                if media.is_playing {
                    "NOW PLAYING"
                } else {
                    "PAUSED"
                }
            } else {
                "MEDIA READY"
            };
            if media.active && media.is_playing {
                draw_glass_pill(ctx, [meta_x, cy + 16.5, 6.0, 6.0], 3.0, accent, [0.0; 4], 0.0);
            }
            let status_x = if media.active && media.is_playing {
                meta_x + 10.0
            } else {
                meta_x
            };
            draw_text(
                ctx,
                dwrite,
                media_status,
                [status_x, cy + 13.0, meta_w - 56.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.85],
                false,
                false,
            );
            if media.active && media.duration_sec > 0.5 {
                let time_pair = format!(
                    "{} / {}",
                    format_mm_ss(media.position_sec),
                    format_mm_ss(media.duration_sec)
                );
                draw_text(
                    ctx,
                    dwrite,
                    &time_pair,
                    [meta_x, cy + 13.0, meta_w, 14.0],
                    9.5,
                    500,
                    [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.80],
                    true,
                    false,
                );
            }
            let m_title = if media.active && !media.title.is_empty() {
                media.title.as_str()
            } else {
                "Nothing Playing"
            };
            let m_artist = if media.active && !media.artist.is_empty() {
                media.artist.as_str()
            } else {
                "SMTC Ready"
            };
            draw_text(
                ctx,
                dwrite,
                m_title,
                [meta_x, cy + 29.0, meta_w, 20.0],
                13.5,
                600,
                text_pri,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                m_artist,
                [meta_x, cy + 49.0, meta_w, 16.0],
                11.5,
                400,
                text_sec,
                false,
                false,
            );
            draw_progress_bar(
                ctx,
                [cx + 16.0, cy + 75.0, card_w - 32.0, 4.0],
                media.progress(),
                track_col,
                accent,
            );
        }
        "widget:system_monitor" => {
            draw_text(
                ctx,
                dwrite,
                "SYSTEM",
                [cx + 18.0, cy + 13.0, card_w - 86.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.82],
                false,
                false,
            );
            if let Some(temp) = hw.gpu_temp_c {
                let temp_pill = [cx + card_w - 60.0, cy + 11.0, 44.0, 18.0];
                draw_glass_pill(
                    ctx,
                    temp_pill,
                    9.0,
                    [accent[0], accent[1], accent[2], 0.16],
                    [accent[0], accent[1], accent[2], 0.30],
                    0.75,
                );
                draw_text_centered(
                    ctx,
                    dwrite,
                    &format!("{temp}°C"),
                    temp_pill,
                    10.0,
                    600,
                    accent,
                );
            } else {
                draw_telemetry_icon(ctx, [cx + card_w - 34.0, cy + 11.0, 18.0, 18.0], accent);
            }
            let (third_label, third_pct) = if let Some(gpu) = hw.gpu_percent {
                ("GPU", gpu)
            } else {
                ("DISK", hw.disk_percent)
            };
            let rows = [
                ("CPU", hw.cpu_percent, accent),
                (
                    "RAM",
                    hw.ram_percent,
                    [
                        (accent[0] * 0.65 + 0.25).min(1.0),
                        (accent[1] * 0.85 + 0.12).min(1.0),
                        (accent[2] * 0.90 + 0.08).min(1.0),
                        0.92,
                    ],
                ),
                (
                    third_label,
                    third_pct,
                    [(accent[0] * 0.40 + 0.20).min(1.0), 0.84, 0.76, 0.92],
                ),
            ];
            for (idx, (label, pct, bar_col)) in rows.iter().enumerate() {
                let ry = cy + 34.0 + idx as f32 * 19.0;
                draw_text_left_vcentered(
                    ctx,
                    dwrite,
                    label,
                    [cx + 18.0, ry, 34.0, 16.0],
                    10.5,
                    600,
                    text_sec,
                );
                let bar_x = cx + 54.0;
                let bar_w = (card_w - 108.0).max(40.0);
                draw_progress_bar(
                    ctx,
                    [bar_x, ry + 6.0, bar_w, 4.0],
                    (pct / 100.0).clamp(0.0, 1.0),
                    track_col,
                    *bar_col,
                );
                draw_text_right_vcentered(
                    ctx,
                    dwrite,
                    &format!("{:>2.0}%", pct.clamp(0.0, 100.0)),
                    [cx + card_w - 52.0, ry, 34.0, 16.0],
                    11.0,
                    600,
                    text_pri,
                );
            }
        }
        "widget:weather" => {
            draw_text(
                ctx,
                dwrite,
                "WEATHER PREVIEW",
                [cx + 18.0, cy + 13.0, card_w - 60.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.82],
                false,
                false,
            );
            draw_glass_pill(
                ctx,
                [cx + card_w - 36.0, cy + 13.0, 18.0, 18.0],
                9.0,
                [1.0, 0.80, 0.28, 0.88],
                [1.0, 0.92, 0.65, 0.50],
                1.0,
            );
            draw_text(
                ctx,
                dwrite,
                "22°C",
                [cx + 18.0, cy + 30.0, card_w - 36.0, 34.0],
                28.0,
                600,
                text_pri,
                false,
                false,
            );
            let sub = tile.subtitle.as_deref().unwrap_or("Partly Cloudy · Live Dock Sync");
            draw_text(
                ctx,
                dwrite,
                sub,
                [cx + 18.0, cy + 68.0, card_w - 36.0, 18.0],
                11.5,
                500,
                text_sec,
                false,
                false,
            );
        }
        "widget:alarm_stopwatch" | "widget:timer" => {
            let (_, date_str) = local_time_and_date();
            draw_text(
                ctx,
                dwrite,
                "TIMERS & ALARMS",
                [cx + 18.0, cy + 13.0, card_w - 60.0, 14.0],
                9.5,
                600,
                [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.82],
                false,
                false,
            );
            draw_timer_icon(ctx, d2d_factory, [cx + card_w - 34.0, cy + 11.0, 18.0, 18.0], accent);
            draw_text(
                ctx,
                dwrite,
                "00:00",
                [cx + 18.0, cy + 30.0, card_w - 36.0, 34.0],
                28.0,
                600,
                text_pri,
                false,
                false,
            );
            let sub = tile.subtitle.as_deref().unwrap_or(&date_str);
            draw_text(
                ctx,
                dwrite,
                sub,
                [cx + 18.0, cy + 68.0, card_w - 36.0, 18.0],
                11.5,
                500,
                text_sec,
                false,
                false,
            );
        }
        _ => {
            let icon_r = [cx + 16.0, cy + (card_h - 46.0) * 0.5, 46.0, 46.0];
            draw_launchpad_tile_icon(
                ctx,
                d2d_factory,
                icon_r,
                12.0,
                &tile.action,
                &tile.tile_kind,
                tile.icon_path.as_deref(),
                tokens,
                accent,
                hovered,
                icon_rgba_cache,
                icon_bmp_cache,
            );
            let tx = icon_r[0] + icon_r[2] + 12.0;
            let tw = (cx + card_w - 14.0 - tx).max(50.0);
            draw_text(
                ctx,
                dwrite,
                &tile.label,
                [tx, cy + 26.0, tw, 22.0],
                14.0,
                600,
                text_pri,
                false,
                false,
            );
            let sub = tile.subtitle.as_deref().unwrap_or(&tile.tile_kind);
            draw_text(
                ctx,
                dwrite,
                sub,
                [tx, cy + 50.0, tw, 18.0],
                11.5,
                400,
                text_sec,
                false,
                false,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_launchpad_tile_card(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    tr: [f32; 4],
    tile: &LaunchpadTile,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    hovered: bool,
    edit_mode: bool,
    is_dragged: bool,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) {
    let icon_sz = 62.0f32;
    let icon_radius = icon_sz * 0.24;
    let [tx, ty, tile_w, _tile_h] = tr;

    if hovered || edit_mode {
        let hover_fill = if is_dragged {
            surface_fill(tokens, 0.04)
        } else if tokens.oled_pure {
            [accent[0], accent[1], accent[2], if hovered { 0.14 } else { 0.06 }]
        } else {
            [
                surface_fill(tokens, 0.08)[0] * 0.5 + accent[0] * 0.5,
                surface_fill(tokens, 0.08)[1] * 0.5 + accent[1] * 0.5,
                surface_fill(tokens, 0.08)[2] * 0.5 + accent[2] * 0.5,
                if hovered { 0.18 } else { 0.07 },
            ]
        };
        let border = if edit_mode {
            [accent[0], accent[1], accent[2], if hovered { 0.55 } else { 0.24 }]
        } else {
            [0.0; 4]
        };
        draw_glass_pill(ctx, tr, 20.0, hover_fill, border, if edit_mode { 0.9 } else { 0.0 });
    }

    let lift = if hovered && !is_dragged { -3.5 } else { 0.0 };
    let icon_r = [
        tx + (tile_w - icon_sz) * 0.5,
        ty + 10.0 + lift,
        icon_sz,
        icon_sz,
    ];

    draw_launchpad_tile_icon(
        ctx,
        d2d_factory,
        icon_r,
        icon_radius,
        &tile.action,
        &tile.tile_kind,
        tile.icon_path.as_deref(),
        tokens,
        accent,
        hovered,
        icon_rgba_cache,
        icon_bmp_cache,
    );

    let label_col = if hovered {
        tokens.text_primary
    } else {
        [
            tokens.text_primary[0],
            tokens.text_primary[1],
            tokens.text_primary[2],
            tokens.text_primary[3] * 0.92,
        ]
    };
    draw_text_centered(
        ctx,
        dwrite,
        &tile.label,
        [tx + 4.0, ty + 78.0 + lift, tile_w - 8.0, 20.0],
        12.5,
        if hovered { 600 } else { 500 },
        label_col,
    );

    // Optional live subtitle for embedded widget tiles inside TileGrid
    let live_sub = tile.subtitle.clone().or_else(|| match tile.action.as_str() {
        "widget:clock_calendar" => Some(local_time_and_date().0),
        "widget:system_monitor" => Some(format!("CPU {:.0}%", hw.cpu_percent)),
        "widget:media_player" if media.active && !media.title.is_empty() => {
            Some(media.title.clone())
        }
        _ => None,
    });
    if let Some(sub) = live_sub {
        draw_text_centered(
            ctx,
            dwrite,
            &sub,
            [tx + 4.0, ty + 95.0 + lift, tile_w - 8.0, 14.0],
            10.0,
            400,
            tokens.text_secondary,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_shortcut_chip(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    r: [f32; 4],
    tile: &LaunchpadTile,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hovered: bool,
    edit_mode: bool,
    is_dragged: bool,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) {
    let border = if edit_mode {
        [accent[0], accent[1], accent[2], if hovered { 0.65 } else { 0.34 }]
    } else if hovered {
        [accent[0], accent[1], accent[2], 0.40]
    } else {
        hairline_color(tokens, 0.14)
    };
    let fill = if is_dragged {
        surface_fill(tokens, 0.03)
    } else if hovered {
        [accent[0], accent[1], accent[2], 0.14]
    } else {
        surface_fill(tokens, 0.04)
    };
    draw_glass_pill(ctx, r, 14.0, fill, border, 0.9);

    let icon_r = [r[0] + 10.0, r[1] + (r[3] - 26.0) * 0.5, 26.0, 26.0];
    draw_launchpad_tile_icon(
        ctx,
        d2d_factory,
        icon_r,
        7.5,
        &tile.action,
        &tile.tile_kind,
        tile.icon_path.as_deref(),
        tokens,
        accent,
        hovered,
        icon_rgba_cache,
        icon_bmp_cache,
    );

    let text_x = icon_r[0] + icon_r[2] + 10.0;
    let text_w = (r[0] + r[2] - 10.0 - text_x).max(40.0);
    draw_text_left_vcentered(
        ctx,
        dwrite,
        &tile.label,
        [text_x, r[1], text_w, r[3]],
        12.5,
        if hovered { 600 } else { 500 },
        tokens.text_primary,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_launchpad_modal(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    dip_w: f32,
    dip_h: f32,
    modal: &LaunchpadModal,
    caret_on: bool,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) {
    let mr = modal_rect_dip(dip_w, dip_h, modal);
    draw_glass_pill(
        ctx,
        mr,
        22.0,
        surface_fill(tokens, if tokens.dark { 0.24 } else { 0.72 }),
        hairline_color(tokens, 0.26),
        1.1,
    );
    hits.push(HitRect {
        rect: mr,
        action: ClickTarget::ModalField(modal.active_field),
    });

    let title = match modal.mode {
        ModalMode::EditTile { .. } => "Edit Launchpad Tile",
        ModalMode::AddTile { .. } => "Add Launchpad Tile",
        ModalMode::RenameSection { .. } => "Rename Section",
    };
    draw_text(
        ctx,
        dwrite,
        title,
        [mr[0] + 22.0, mr[1] + 18.0, mr[2] - 44.0, 24.0],
        16.0,
        600,
        tokens.text_primary,
        false,
        false,
    );

    let mut fy = mr[1] + 54.0;
    let fw = mr[2] - 44.0;
    let fx = mr[0] + 22.0;

    let fields: Vec<(&str, &str, bool)> = match modal.mode {
        ModalMode::RenameSection { .. } => vec![("Section Title", &modal.label, false)],
        ModalMode::EditTile { .. } | ModalMode::AddTile { .. } => vec![
            ("Label", &modal.label, false),
            ("Action / Path / URL", &modal.action, false),
            ("Kind (click or press key to cycle)", &modal.tile_kind, true),
            ("Icon Path (optional)", &modal.icon_path, false),
            ("Accent Hex (optional, e.g. #38BDF8)", &modal.accent_hex, false),
        ],
    };

    for (idx, (caption, val, is_kind)) in fields.iter().enumerate() {
        let active = modal.active_field == idx;
        draw_text(
            ctx,
            dwrite,
            caption,
            [fx, fy, fw, 15.0],
            11.0,
            500,
            tokens.text_secondary,
            false,
            false,
        );
        let box_r = [fx, fy + 17.0, fw, 32.0];
        let box_border = if active {
            [accent[0], accent[1], accent[2], 0.65]
        } else {
            hairline_color(tokens, 0.16)
        };
        draw_glass_pill(
            ctx,
            box_r,
            9.0,
            surface_fill(tokens, if active { 0.14 } else { 0.08 }),
            box_border,
            if active { 1.1 } else { 0.8 },
        );
        let disp = if *is_kind {
            format!("{}  (cycle)", val)
        } else if active && caret_on {
            format!("{val}|")
        } else {
            val.to_string()
        };
        draw_text_left_vcentered(
            ctx,
            dwrite,
            &disp,
            [box_r[0] + 10.0, box_r[1], box_r[2] - 20.0, box_r[3]],
            12.5,
            500,
            tokens.text_primary,
        );
        hits.push(HitRect {
            rect: box_r,
            action: if *is_kind {
                ClickTarget::ModalKindCycle
            } else {
                ClickTarget::ModalField(idx)
            },
        });
        fy += 54.0;
    }

    let btn_y = mr[1] + mr[3] - 48.0;
    let cancel_r = [mr[0] + mr[2] - 194.0, btn_y, 82.0, 30.0];
    let save_r = [mr[0] + mr[2] - 104.0, btn_y, 82.0, 30.0];
    let cancel_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, cancel_r));
    let save_hov = hover_dip.is_some_and(|[hx, hy]| point_in_rect(hx, hy, save_r));

    draw_glass_pill(
        ctx,
        cancel_r,
        10.0,
        surface_fill(tokens, if cancel_hov { 0.16 } else { 0.09 }),
        hairline_color(tokens, 0.18),
        0.8,
    );
    draw_text_centered(
        ctx,
        dwrite,
        "Cancel",
        cancel_r,
        12.0,
        500,
        tokens.text_secondary,
    );
    hits.push(HitRect {
        rect: cancel_r,
        action: ClickTarget::ModalCancel,
    });

    draw_glass_pill(
        ctx,
        save_r,
        10.0,
        [accent[0], accent[1], accent[2], if save_hov { 0.42 } else { 0.28 }],
        [accent[0], accent[1], accent[2], 0.65],
        1.0,
    );
    draw_text_centered(
        ctx,
        dwrite,
        "Save",
        save_r,
        12.0,
        600,
        tokens.text_primary,
    );
    hits.push(HitRect {
        rect: save_r,
        action: ClickTarget::ModalSave,
    });
}

fn draw_cached_bitmap_icon(
    ctx: &ID2D1DeviceContext,
    rect: [f32; 4],
    target: &str,
    preferred_size: i32,
    rgba_cache: &mut AppIconCache,
    bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) -> bool {
    let key = format!("{}@{preferred_size}", target.trim());
    if !bmp_cache.contains_key(&key) {
        let bmp = rgba_cache
            .get_or_extract(target, preferred_size)
            .and_then(|icon| create_bitmap_from_rgba(ctx, icon.width, icon.height, &icon.rgba));
        bmp_cache.insert(key.clone(), bmp);
    }
    if let Some(bmp) = bmp_cache.get(&key).and_then(|v| v.as_ref()) {
        unsafe {
            ctx.DrawBitmap(
                bmp,
                Some(&D2D_RECT_F {
                    left: rect[0],
                    top: rect[1],
                    right: rect[0] + rect[2],
                    bottom: rect[1] + rect[3],
                }),
                1.0,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
        }
        true
    } else {
        false
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_launchpad_tile_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    icon_r: [f32; 4],
    radius: f32,
    action: &str,
    tile_kind: &str,
    icon_path: Option<&str>,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hovered: bool,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) {
    if let Some(custom_path) = icon_path.filter(|p| !p.trim().is_empty()) {
        if draw_cached_bitmap_icon(
            ctx,
            inset_rect(icon_r, 3.0),
            custom_path,
            64,
            icon_rgba_cache,
            icon_bmp_cache,
        ) {
            return;
        }
    }

    if matches!(tile_kind, "app" | "shortcut")
        && draw_cached_bitmap_icon(
            ctx,
            inset_rect(icon_r, 3.0),
            action,
            64,
            icon_rgba_cache,
            icon_bmp_cache,
        )
    {
        return;
    }

    if action.eq_ignore_ascii_case("wt.exe") {
        draw_terminal_vector_icon(ctx, d2d_factory, icon_r, accent);
        return;
    }

    let tint_rgb = match action {
        "widget:clock_calendar" => [0.24, 0.54, 0.94],
        "widget:media_player" => [0.46, 0.44, 0.96],
        "widget:system_monitor" => [0.18, 0.72, 0.78],
        "miniglass://settings" => [accent[0], accent[1], accent[2]],
        a if a.eq_ignore_ascii_case("explorer.exe") => [0.26, 0.64, 0.98],
        _ => [accent[0], accent[1], accent[2]],
    };

    let (squircle_fill, squircle_rim) = tile_squircle_colors(tokens, tint_rgb, hovered);
    draw_glass_pill(ctx, icon_r, radius, squircle_fill, squircle_rim, 1.0);

    // Subtle upper specular sheen inside icon squircle (gentle on OLED)
    if !tokens.oled_pure {
        draw_glass_pill(
            ctx,
            [
                icon_r[0] + 4.0,
                icon_r[1] + 2.5,
                icon_r[2] - 8.0,
                icon_r[3] * 0.42,
            ],
            radius * 0.65,
            [1.0, 1.0, 1.0, if tokens.dark { 0.06 } else { 0.16 }],
            [0.0; 4],
            0.0,
        );
    }

    let glyph_col = if tokens.dark {
        [
            (accent[0] * 0.45 + 0.55).min(1.0),
            (accent[1] * 0.45 + 0.55).min(1.0),
            1.0,
            0.96,
        ]
    } else {
        accent
    };

    match action {
        "widget:clock_calendar" => {
            draw_timer_icon(ctx, d2d_factory, inset_rect(icon_r, 8.0), glyph_col);
        }
        "widget:media_player" => {
            draw_music_icon(ctx, d2d_factory, inset_rect(icon_r, 9.0), glyph_col);
        }
        "widget:system_monitor" => {
            draw_telemetry_icon(ctx, inset_rect(icon_r, 8.0), glyph_col);
        }
        "miniglass://settings" => {
            draw_brand_mark(ctx, inset_rect(icon_r, 13.0), accent, tokens.specular);
        }
        a if a.eq_ignore_ascii_case("explorer.exe") => {
            draw_folder_icon(ctx, inset_rect(icon_r, 7.0), glyph_col);
        }
        _ => match tile_kind {
            "widget" => draw_widget_icon(ctx, inset_rect(icon_r, 9.0), glyph_col),
            "command" => draw_gear_icon(ctx, d2d_factory, inset_rect(icon_r, 9.0), glyph_col),
            "url" => draw_external_icon(ctx, d2d_factory, inset_rect(icon_r, 10.0), glyph_col),
            _ => draw_app_icon_fallback(ctx, inset_rect(icon_r, 8.0), glyph_col),
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_result_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    icon_r: [f32; 4],
    kind: &SearchResultKind,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) {
    let tint = result_category_color(kind, accent);
    let (fill, rim) = tile_squircle_colors(tokens, [tint[0], tint[1], tint[2]], false);

    match kind {
        SearchResultKind::App { exec_path } => {
            if draw_cached_bitmap_icon(
                ctx,
                inset_rect(icon_r, 1.0),
                exec_path,
                48,
                icon_rgba_cache,
                icon_bmp_cache,
            ) {
                return;
            }
            if exec_path.eq_ignore_ascii_case("wt.exe") {
                draw_terminal_vector_icon(ctx, d2d_factory, icon_r, accent);
            } else if exec_path.eq_ignore_ascii_case("explorer.exe") {
                draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
                draw_folder_icon(ctx, inset_rect(icon_r, 4.0), tint);
            } else {
                draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
                draw_app_icon_fallback(ctx, inset_rect(icon_r, 4.0), tint);
            }
        }
        SearchResultKind::SystemCommand { command_id } if command_id == "settings" => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            draw_brand_mark(ctx, inset_rect(icon_r, 7.0), accent, tokens.specular);
        }
        SearchResultKind::SystemCommand { .. } => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            draw_gear_icon(ctx, d2d_factory, inset_rect(icon_r, 4.0), tint);
        }
        SearchResultKind::Calculator { .. } => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            // Crisp vector '=' math glyph
            let bw = icon_r[2] * 0.44;
            let bx = icon_r[0] + (icon_r[2] - bw) * 0.5;
            let cy = icon_r[1] + icon_r[3] * 0.5;
            draw_glass_pill(ctx, [bx, cy - 4.2, bw, 2.5], 1.25, tint, [0.0; 4], 0.0);
            draw_glass_pill(ctx, [bx, cy + 1.7, bw, 2.5], 1.25, tint, [0.0; 4], 0.0);
        }
        SearchResultKind::WebSearch { .. } => {
            draw_glass_pill(ctx, icon_r, 10.0, fill, rim, 0.85);
            draw_external_icon(ctx, d2d_factory, inset_rect(icon_r, 5.0), tint);
        }
    }
}

fn result_category_color(kind: &SearchResultKind, accent: [f32; 4]) -> [f32; 4] {
    match kind {
        SearchResultKind::Calculator { .. } => [0.30, 0.86, 0.68, 0.96],
        SearchResultKind::SystemCommand { .. } => accent,
        SearchResultKind::App { .. } => [0.46, 0.78, 1.0, 0.96],
        SearchResultKind::WebSearch { .. } => [0.64, 0.72, 1.0, 0.96],
    }
}

fn tile_squircle_colors(
    tokens: &ThemeTokens,
    tint_rgb: [f32; 3],
    hovered: bool,
) -> ([f32; 4], [f32; 4]) {
    let boost = if hovered { 0.08 } else { 0.0 };
    if tokens.oled_pure {
        (
            [
                tint_rgb[0] * 0.24 + 0.03,
                tint_rgb[1] * 0.24 + 0.03,
                tint_rgb[2] * 0.24 + 0.05,
                0.76 + boost,
            ],
            [1.0, 1.0, 1.0, if hovered { 0.22 } else { 0.12 }],
        )
    } else if tokens.dark {
        (
            [
                tint_rgb[0] * 0.34 + 0.08,
                tint_rgb[1] * 0.34 + 0.11,
                tint_rgb[2] * 0.36 + 0.16,
                0.68 + boost,
            ],
            [1.0, 1.0, 1.0, if hovered { 0.30 } else { 0.19 }],
        )
    } else {
        (
            [
                tint_rgb[0] * 0.22 + 0.72,
                tint_rgb[1] * 0.22 + 0.76,
                tint_rgb[2] * 0.24 + 0.80,
                0.82 + boost,
            ],
            [0.08, 0.12, 0.20, if hovered { 0.22 } else { 0.13 }],
        )
    }
}

fn draw_text_left_vcentered(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: [f32; 4],
    size: f32,
    weight: u16,
    color: [f32; 4],
) {
    draw_text_vcentered_aligned(ctx, dwrite, text, rect, size, weight, color, false);
}

fn draw_text_right_vcentered(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: [f32; 4],
    size: f32,
    weight: u16,
    color: [f32; 4],
) {
    draw_text_vcentered_aligned(ctx, dwrite, text, rect, size, weight, color, true);
}

#[allow(clippy::too_many_arguments)]
fn draw_text_vcentered_aligned(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: [f32; 4],
    size: f32,
    weight: u16,
    color: [f32; 4],
    align_right: bool,
) {
    let Some(fmt) = create_text_format(dwrite, size, weight, false, false) else {
        return;
    };
    unsafe {
        let _ = fmt.SetTextAlignment(if align_right {
            windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_TRAILING
        } else {
            DWRITE_TEXT_ALIGNMENT_LEADING
        });
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        if let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let drect = D2D_RECT_F {
                left: rect[0],
                top: rect[1],
                right: rect[0] + rect[2],
                bottom: rect[1] + rect[3],
            };
            let rt: &ID2D1RenderTarget = ctx;
            rt.DrawText(
                &wide,
                &fmt,
                &drect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

fn measure_text_width(
    dwrite: &IDWriteFactory,
    text: &str,
    size: f32,
    weight: u16,
    max_width: f32,
) -> f32 {
    let Some(fmt) = create_text_format(dwrite, size, weight, false, false) else {
        return 0.0;
    };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let Ok(layout) = dwrite.CreateTextLayout(&wide, &fmt, max_width.max(10.0), 40.0) else {
            return 0.0;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut metrics).is_ok() {
            metrics.widthIncludingTrailingWhitespace
        } else {
            0.0
        }
    }
}

fn inset_rect(r: [f32; 4], pad: f32) -> [f32; 4] {
    [
        r[0] + pad,
        r[1] + pad,
        (r[2] - pad * 2.0).max(2.0),
        (r[3] - pad * 2.0).max(2.0),
    ]
}

fn scale_rect(r: [f32; 4], scale: f32) -> [f32; 4] {
    [r[0] * scale, r[1] * scale, r[2] * scale, r[3] * scale]
}

fn point_in_rect(x: f32, y: f32, r: [f32; 4]) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

fn format_mm_ss(sec: f64) -> String {
    let total = sec.max(0.0).round() as u32;
    format!("{}:{:02}", total / 60, total % 60)
}

fn force_foreground(hwnd: windows::Win32::Foundation::HWND) {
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

fn local_time_and_date() -> (String, String) {
    unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        let time = format!("{:02}:{:02}", st.wHour, st.wMinute);
        let weekday = match st.wDayOfWeek {
            0 => "Sunday",
            1 => "Monday",
            2 => "Tuesday",
            3 => "Wednesday",
            4 => "Thursday",
            5 => "Friday",
            6 => "Saturday",
            _ => "",
        };
        let month = match st.wMonth {
            1 => "Jan",
            2 => "Feb",
            3 => "Mar",
            4 => "Apr",
            5 => "May",
            6 => "Jun",
            7 => "Jul",
            8 => "Aug",
            9 => "Sep",
            10 => "Oct",
            11 => "Nov",
            12 => "Dec",
            _ => "",
        };
        let date = format!("{weekday}, {month} {}", st.wDay);
        (time, date)
    }
}

fn shell_open(target: &str) {
    let w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    unsafe {
        let _ = windows::Win32::UI::Shell::ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
    }
}

fn copy_to_clipboard(text: &str) {
    unsafe {
        if OpenClipboard(None).is_ok() {
            let _ = EmptyClipboard();
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = wide.len() * 2;
            if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
                let ptr = GlobalLock(hmem);
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
                    let _ = GlobalUnlock(hmem);
                    let _ = SetClipboardData(13, windows::Win32::Foundation::HANDLE(hmem.0));
                }
            }
            let _ = CloseClipboard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LauncherLayout;
    use miniglass_core::{MiniGlassConfig, ThemeTokens};

    #[test]
    fn launcher_layout_stays_within_bounds_across_viewports() {
        let cfg = MiniGlassConfig::default();
        let sections = cfg.launcher.resolved_sections();
        for (w, h, results, tiles, cols) in [
            (1440.0, 900.0, 0, 6, 6),
            (1440.0, 900.0, 8, 6, 6),
            (1080.0, 1920.0, 0, 6, 6),
            (1280.0, 720.0, 7, 12, 6),
        ] {
            let l = LauncherLayout::compute(w, h, results, tiles, cols);
            let plan = super::compute_launchpad_plan(w, h, l.search_rect, cols, &sections, false, 0.0);
            assert!(l.search_rect[0] >= 0.0);
            assert!(l.search_rect[0] + l.search_rect[2] <= w);
            assert!(plan.grid_x >= 0.0);
            assert!(plan.grid_x + plan.grid_w <= w + 0.5);
            if results > 0 {
                assert!(l.visible_results > 0);
                assert!(l.drop_rect[1] + l.drop_rect[3] <= h);
            }
        }
    }

    #[test]
    fn spotlight_animation_and_caret_blink_behave_smoothly() {
        use super::{compute_launchpad_plan, make_launcher_glass_panels, CARET_BLINK_INTERVAL_MS};
        use std::time::{Duration, Instant};

        let cfg = MiniGlassConfig::default();
        let tokens = ThemeTokens::from_preset(cfg.theme);
        let accent = tokens.default_accent;
        let layout = LauncherLayout::compute(1440.0, 900.0, 0, cfg.launcher.tiles.len(), 6);
        let sections = cfg.launcher.resolved_sections();
        let plan = compute_launchpad_plan(
            1440.0,
            900.0,
            layout.search_rect,
            6,
            &sections,
            false,
            0.0,
        );

        // Zero alpha emits no glass panels
        let empty = make_launcher_glass_panels(
            &tokens,
            accent,
            1440.0,
            900.0,
            1.0,
            0.84,
            0.0,
            0.94,
            18.0,
            0.0,
            0.0,
            0.0,
            [720.0, 450.0],
            true,
            &layout,
            &plan,
            None,
            None,
        );
        assert!(empty.is_empty());

        // Mid-animation fades backdrop blur_mix and tint alpha cleanly
        let mid = make_launcher_glass_panels(
            &tokens,
            accent,
            1440.0,
            900.0,
            1.0,
            0.84,
            0.5,
            0.97,
            9.0,
            0.0,
            0.0,
            0.0,
            [720.0, 450.0],
            true,
            &layout,
            &plan,
            None,
            None,
        );
        let full = make_launcher_glass_panels(
            &tokens,
            accent,
            1440.0,
            900.0,
            1.0,
            0.84,
            1.0,
            1.0,
            0.0,
            0.0,
            0.0,
            0.0,
            [720.0, 450.0],
            true,
            &layout,
            &plan,
            None,
            None,
        );
        assert!(mid[0].blur_mix < full[0].blur_mix);
        assert!(mid[1].tint_color[3] < full[1].tint_color[3]);
        assert!(mid[1].panel_size[0] < full[1].panel_size[0]);

        // Caret blink phase toggles at 530ms and resets solid
        let epoch = Instant::now() - Duration::from_millis(CARET_BLINK_INTERVAL_MS as u64 + 20);
        let phase_off =
            (epoch.elapsed().as_millis() / CARET_BLINK_INTERVAL_MS as u128).is_multiple_of(2);
        assert!(!phase_off);
        let reset_epoch = Instant::now();
        let phase_on =
            (reset_epoch.elapsed().as_millis() / CARET_BLINK_INTERVAL_MS as u128).is_multiple_of(2);
        assert!(phase_on);
    }

    #[test]
    fn liquid_glass_panel_opacity_boost_preserves_oled_pure() {
        use super::apply_launcher_panel_opacity;
        use miniglass_render::surface::make_glass_uniforms_from_theme;

        let lg_tokens = ThemeTokens::from_preset(miniglass_core::ThemeId::LiquidGlass);
        let mut lg_glass = make_glass_uniforms_from_theme(
            &lg_tokens,
            lg_tokens.default_accent,
            1440.0,
            900.0,
            [100.0, 100.0, 400.0, 60.0],
            20.0,
            0.0,
            0.2,
            [0.0, 0.0],
        );
        apply_launcher_panel_opacity(&mut lg_glass, &lg_tokens, 0.84);
        assert!(lg_glass.tint_color[3] >= 0.84);
        assert!(lg_glass.blur_mix >= 0.90);

        let oled_tokens = ThemeTokens::from_preset(miniglass_core::ThemeId::OledPure);
        let mut oled_glass = make_glass_uniforms_from_theme(
            &oled_tokens,
            oled_tokens.default_accent,
            1440.0,
            900.0,
            [100.0, 100.0, 400.0, 60.0],
            20.0,
            0.0,
            0.2,
            [0.0, 0.0],
        );
        apply_launcher_panel_opacity(&mut oled_glass, &oled_tokens, 0.84);
        assert!(oled_glass.tint_color[3] >= 0.90);
    }
}
