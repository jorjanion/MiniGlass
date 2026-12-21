pub mod apps_index;
pub mod bookmarks;
pub mod calculator;
pub mod clipboard;
pub mod converter;
pub mod emojis;
pub mod file_search;
pub mod frecency;
pub mod launchpad;
pub mod quick_actions;
pub mod search;
pub mod win_hook;

mod helpers;
mod modals;
mod render_launchpad;
mod render_spotlight;

pub use helpers::focus_window_hwnd as focus_window;
pub use quick_actions::QuickCommand as LauncherQuickCommand;
pub use quick_actions::QuickCommand;
pub use search::OpenWindowEntry;

use anyhow::Result;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    KillTimer, SetForegroundWindow, SetTimer, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_RBUTTONUP,
};

use miniglass_core::audio::{list_audio_output_devices, AudioOutputDevice};
use miniglass_core::config::{LauncherConfig, LaunchpadSectionKind, LaunchpadTile};
use miniglass_core::{
    cursor_monitor, enumerate_monitors, HardwareSnapshot, MediaSnapshot, MiniGlassConfig,
    MonitorInfo, PowerAction, ThemeTokens,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, CompositionSurface, GlassMenuTheme, GlassUniforms, RenderDevice,
    SpringValue, WindowPlacement,
};

use crate::apps_index::{index_installed_apps, AppIconCache, IndexedApp};
use crate::bookmarks::{parse_bookmark_query, BookmarkCache};
use crate::clipboard::ClipboardHistory;
use crate::converter::FxRatesService;
use crate::emojis::parse_emoji_query;
use crate::file_search::FileSearchService;
use crate::frecency::{app_frecency_key, cmd_frecency_key, now_unix_secs, FrecencyStore};
use crate::quick_actions::{
    list_killable_processes, parse_audio_query, parse_kill_query, RunningProcess,
};
use crate::helpers::{
    build_web_search_url, copy_to_clipboard, filter_apps, focus_window_hwnd, force_foreground,
    is_http_url, pick_path_dialog, point_in_rect, read_clipboard_text, scale_rect, shell_open,
};
use crate::launchpad::{
    add_section, compute_drop_target, compute_launchpad_plan, delete_section, duplicate_tile,
    hit_test_section_resize, infer_label_from_target, infer_shortcut_kind, is_widget_tile,
    move_section, move_tile_in_section, move_tile_to_section, parse_accent_hex, remove_tile,
    rename_section, reset_section_geometry, set_section_geometry, set_section_kind_and_cols,
    show_section_context_menu, show_tile_context_menu, toggle_section_collapsed, upsert_tile,
    AddTileStep, ContextMenuOutcome, DragTileState, LaunchpadLayoutPlan, LaunchpadModal, ModalMode,
    SectionDragKind, SectionDragState, TileWizardKind, MIN_BLOCK_H, MIN_BLOCK_W, SECTION_SNAP_GRID,
};
use crate::modals::{draw_launchpad_modal, modal_rect_dip};
use crate::render_launchpad::{
    draw_launcher_power_button, draw_launcher_power_popover, draw_launchpad_sections,
};
use crate::render_spotlight::{draw_spotlight_results, draw_spotlight_search_bar};
use crate::search::{
    build_spotlight_results_ext, parse_clipboard_query, parse_file_search_query, SearchResult,
    SearchResultKind, SpotlightSearchContext,
};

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

pub(crate) struct HitRect {
    rect: [f32; 4],
    action: ClickTarget,
}

#[derive(Clone)]
pub(crate) enum ClickTarget {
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
    QuickDeleteTile {
        section_id: String,
        tile_id: String,
    },
    ModalNoop,
    ModalField(usize),
    ModalSelectKind(TileWizardKind),
    ModalBack,
    ModalPickPreset {
        label: String,
        action: String,
        tile_kind: String,
    },
    ModalBrowseFile,
    ModalBrowseFolder,
    ModalClearSearch,
    ModalSetAccent(String),
    ModalDeleteTile,
    ModalSwitchToWizard,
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
pub(crate) struct LauncherLayout {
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
const MAX_SPOTLIGHT_QUERY_CHARS: usize = 512;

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
    query_selected_all: bool,
    selected_idx: usize,
    apps: Vec<IndexedApp>,
    apps_tx: mpsc::Sender<Vec<IndexedApp>>,
    apps_rx: mpsc::Receiver<Vec<IndexedApp>>,
    app_index_in_flight: Arc<AtomicBool>,
    last_apps_index_refresh: Instant,
    open_windows: Vec<OpenWindowEntry>,
    frecency: FrecencyStore,
    clipboard: ClipboardHistory,
    clipboard_persistence_loaded: bool,
    file_search: FileSearchService,
    fx_service: FxRatesService,
    bookmark_cache: BookmarkCache,
    cached_audio_devices: Vec<AudioOutputDevice>,
    cached_processes: Vec<RunningProcess>,
    pending_quick_command: Option<LauncherQuickCommand>,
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
    last_language: miniglass_core::i18n::Language,
    drag_state: Option<DragTileState>,
    section_drag: Option<SectionDragState>,
    modal: Option<LaunchpadModal>,
    last_plan: Option<LaunchpadLayoutPlan>,
    power_menu_open: bool,
    pending_power_confirm: Option<PowerAction>,
    last_accent: [f32; 4],
}

impl LauncherController {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        let (apps_tx, apps_rx) = mpsc::channel::<Vec<IndexedApp>>();
        let app_index_in_flight = Arc::new(AtomicBool::new(true));
        let tx_init = apps_tx.clone();
        let in_flight_init = Arc::clone(&app_index_in_flight);
        let _ = std::thread::Builder::new()
            .name("miniglass-app-index".to_string())
            .spawn(move || {
                let apps = index_installed_apps();
                let _ = tx_init.send(apps);
                in_flight_init.store(false, Ordering::Release);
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
            query_selected_all: false,
            selected_idx: 0,
            apps: Vec::new(),
            apps_tx,
            apps_rx,
            app_index_in_flight,
            last_apps_index_refresh: Instant::now(),
            open_windows: Vec::new(),
            frecency: FrecencyStore::load_default(),
            clipboard: ClipboardHistory::default(),
            clipboard_persistence_loaded: false,
            file_search: FileSearchService::new(),
            fx_service: FxRatesService::new(),
            bookmark_cache: BookmarkCache::new(),
            cached_audio_devices: Vec::new(),
            cached_processes: Vec::new(),
            pending_quick_command: None,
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
            last_language: miniglass_core::i18n::Language::Auto,
            drag_state: None,
            section_drag: None,
            modal: None,
            last_plan: None,
            power_menu_open: false,
            pending_power_confirm: None,
            last_accent: [0.42, 0.72, 1.0, 1.0],
        }
    }

    pub fn replace_device(&mut self, device: Arc<RenderDevice>) {
        self.finish_close();
        self.device = device;
        self.surface = None;
        self.active_monitor = None;
        self.icon_bmp_cache.clear();
        self.icon_bmp_ctx_ptr = 0;
        self.hits.clear();
    }

    pub fn set_open_windows(&mut self, windows: Vec<OpenWindowEntry>) {
        self.open_windows = windows;
        if self.is_open && !self.query.is_empty() {
            self.refresh_results();
        }
    }

    pub fn take_quick_command(&mut self) -> Option<LauncherQuickCommand> {
        self.pending_quick_command.take()
    }

    pub fn push_clipboard_text(&mut self, text: String, cfg: &LauncherConfig) {
        if !cfg.enable_clipboard_history {
            return;
        }
        self.sync_clipboard_persistence(cfg);
        let unchanged_top = self
            .clipboard
            .entries()
            .first()
            .is_some_and(|e| e.text == text);
        if unchanged_top {
            return;
        }
        self.clipboard.push(text);
        if cfg.persist_clipboard_history {
            self.clipboard.save_default();
        }
        if self.is_open && parse_clipboard_query(&self.query).is_some() {
            self.refresh_results();
        }
    }

    fn sync_clipboard_persistence(&mut self, cfg: &LauncherConfig) {
        self.clipboard.set_max_items(cfg.clipboard_max_items);
        if cfg.persist_clipboard_history && cfg.enable_clipboard_history {
            if !self.clipboard_persistence_loaded {
                let mut loaded = ClipboardHistory::load_default(cfg.clipboard_max_items);
                for existing in self.clipboard.entries().iter().rev() {
                    loaded.push_at(existing.text.clone(), existing.copied_unix);
                }
                self.clipboard = loaded;
                self.clipboard_persistence_loaded = true;
            }
        } else {
            ClipboardHistory::delete_default();
            self.clipboard_persistence_loaded = false;
        }
    }

    pub fn poll_apps_index(&mut self) -> bool {
        let mut updated = false;
        while let Ok(apps) = self.apps_rx.try_recv() {
            self.apps = apps;
            updated = true;
        }
        if self.file_search.poll() {
            updated = true;
        }
        if self.fx_service.poll() {
            updated = true;
        }
        if updated && self.is_open {
            self.refresh_results();
        }
        updated
    }

    fn trigger_apps_reindex_if_stale(&mut self, min_interval: Duration) {
        if self.last_apps_index_refresh.elapsed() < min_interval {
            return;
        }
        if self
            .app_index_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        self.last_apps_index_refresh = Instant::now();
        let tx = self.apps_tx.clone();
        let in_flight = Arc::clone(&self.app_index_in_flight);
        if std::thread::Builder::new()
            .name("miniglass-app-index".to_string())
            .spawn(move || {
                let apps = index_installed_apps();
                let _ = tx.send(apps);
                in_flight.store(false, Ordering::Release);
            })
            .is_err()
        {
            self.app_index_in_flight.store(false, Ordering::Release);
        }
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

    fn open_add_tile_modal(&mut self, cfg: &MiniGlassConfig, section_id: String) {
        let sec_title = self
            .sync_working_cfg(&cfg.launcher)
            .resolved_sections()
            .into_iter()
            .find(|s| s.id == section_id)
            .map(|s| s.title)
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "Section".to_string());
        self.modal = Some(LaunchpadModal::for_add_tile(section_id, sec_title));
        self.reset_caret_blink();
    }

    fn apply_modal_tile_pick(
        &mut self,
        cfg: &MiniGlassConfig,
        section_id: &str,
        replace_tile_id: Option<&str>,
        mut tile: LaunchpadTile,
    ) -> LauncherAction {
        tile.id = replace_tile_id.unwrap_or_default().to_string();
        let sid = section_id.to_string();
        let rep = replace_tile_id.map(str::to_string);
        self.modal = None;
        self.mutate_launcher_cfg(cfg, |lc| upsert_tile(lc, &sid, rep.as_deref(), tile))
    }

    fn commit_modal(&mut self, cfg: &MiniGlassConfig) -> LauncherAction {
        let Some(modal) = self.modal.take() else {
            return LauncherAction::None;
        };
        match modal.mode {
            ModalMode::RenameSection { ref section_id } => {
                if modal.label.trim().is_empty() {
                    self.modal = Some(modal);
                    return LauncherAction::None;
                }
                let sid = section_id.clone();
                let label = modal.label;
                self.mutate_launcher_cfg(cfg, |lc| rename_section(lc, &sid, &label))
            }
            ModalMode::EditTile {
                ref section_id,
                ref tile_id,
            } => {
                let action = modal.action.trim().to_string();
                let label = if modal.label.trim().is_empty() {
                    infer_label_from_target(&action)
                } else {
                    modal.label.trim().to_string()
                };
                if label.is_empty() || action.is_empty() {
                    self.modal = Some(modal);
                    return LauncherAction::None;
                }
                let sid = section_id.clone();
                let tid = tile_id.clone();
                let icon_path = (!modal.icon_path.trim().is_empty())
                    .then(|| modal.icon_path.trim().to_string());
                let accent_hex = (!modal.accent_hex.trim().is_empty())
                    .then(|| modal.accent_hex.trim().to_string());
                let tile = LaunchpadTile {
                    id: tid.clone(),
                    label,
                    action,
                    tile_kind: modal.tile_kind,
                    icon_path,
                    accent_hex,
                    ..Default::default()
                };
                self.mutate_launcher_cfg(cfg, |lc| upsert_tile(lc, &sid, Some(&tid), tile))
            }
            ModalMode::AddTile {
                ref section_id,
                step: AddTileStep::Pick(TileWizardKind::App),
                ref replace_tile_id,
                ..
            } => {
                let first_match = filter_apps(&self.apps, &modal.search_query)
                    .into_iter()
                    .next()
                    .cloned();
                if let Some(app) = first_match {
                    let sid = section_id.clone();
                    let rep = replace_tile_id.clone();
                    let accent = (!modal.accent_hex.trim().is_empty())
                        .then(|| modal.accent_hex.trim().to_string());
                    return self.apply_modal_tile_pick(
                        cfg,
                        &sid,
                        rep.as_deref(),
                        LaunchpadTile {
                            label: app.name,
                            action: app.exec_path,
                            tile_kind: "app".to_string(),
                            accent_hex: accent,
                            ..Default::default()
                        },
                    );
                }
                self.modal = Some(modal);
                LauncherAction::None
            }
            ModalMode::AddTile {
                ref section_id,
                step: AddTileStep::Pick(TileWizardKind::Shortcut),
                ref replace_tile_id,
                ..
            } => {
                let action = modal.action.trim().trim_matches('"').to_string();
                let label = if modal.label.trim().is_empty() {
                    infer_label_from_target(&action)
                } else {
                    modal.label.trim().to_string()
                };
                if label.is_empty() || action.is_empty() {
                    self.modal = Some(modal);
                    return LauncherAction::None;
                }
                let sid = section_id.clone();
                let rep = replace_tile_id.clone();
                let tile_kind = infer_shortcut_kind(&action).to_string();
                let accent = (!modal.accent_hex.trim().is_empty())
                    .then(|| modal.accent_hex.trim().to_string());
                self.apply_modal_tile_pick(
                    cfg,
                    &sid,
                    rep.as_deref(),
                    LaunchpadTile {
                        label,
                        action,
                        tile_kind,
                        accent_hex: accent,
                        ..Default::default()
                    },
                )
            }
            ModalMode::AddTile { .. } => {
                self.modal = Some(modal);
                LauncherAction::None
            }
        }
    }

    pub fn open(&mut self, cfg: &MiniGlassConfig, target_monitor_id: Option<&str>) -> Result<()> {
        if !cfg.launcher.enabled {
            return Ok(());
        }
        self.poll_apps_index();
        self.trigger_apps_reindex_if_stale(Duration::from_secs(10));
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
        self.last_language = cfg.language;
        if cfg.launcher.enable_clipboard_history {
            self.sync_clipboard_persistence(&cfg.launcher);
            if let Some(current_clip) = read_clipboard_text() {
                self.push_clipboard_text(current_clip, &cfg.launcher);
            }
        } else {
            self.sync_clipboard_persistence(&cfg.launcher);
        }
        if cfg.launcher.enable_currency_converter {
            self.fx_service.trigger_refresh_if_stale();
        }

        let resuming_from_close = self.is_open && self.is_closing;
        if !resuming_from_close {
            self.query.clear();
            self.selected_idx = 0;
            self.results.clear();
            self.scroll_y = 0.0;
            self.drag_state = None;
            self.section_drag = None;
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
        self.section_drag = None;
        self.modal = None;
        self.power_menu_open = false;
        self.pending_power_confirm = None;
        self.open_spring.set_target(0.0);
        self.file_search.cancel();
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
        self.section_drag = None;
        self.modal = None;
        self.power_menu_open = false;
        self.pending_power_confirm = None;
        self.scroll_y = 0.0;
        self.open_spring.snap(0.0);
        self.results_spring.snap(0.0);
        self.drop_h_spring.snap(0.0);
        self.query.clear();
        self.query_selected_all = false;
        self.results.clear();
        self.cached_audio_devices.clear();
        self.cached_processes.clear();
        self.file_search.cancel();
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
            if self.query_selected_all {
                self.query.clear();
                self.query_selected_all = false;
            }
            if self.query.chars().count() >= MAX_SPOTLIGHT_QUERY_CHARS {
                return;
            }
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
            let ctrl_down = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
            if ctrl_down && vk == b'V' as u16 {
                if let Some(pasted) = read_clipboard_text() {
                    if let Some(modal) = &mut self.modal {
                        modal.push_str(&pasted);
                    }
                    self.reset_caret_blink();
                }
                return LauncherAction::None;
            }
            if let Some(ModalMode::AddTile {
                step: AddTileStep::ChooseKind,
                ..
            }) = self.modal.as_ref().map(|m| &m.mode)
            {
                let picked = match vk {
                    0x31 | 0x61 => Some(TileWizardKind::App),
                    0x32 | 0x62 => Some(TileWizardKind::Widget),
                    0x33 | 0x63 => Some(TileWizardKind::Shortcut),
                    0x34 | 0x64 => Some(TileWizardKind::Action),
                    _ => None,
                };
                if let Some(kind) = picked {
                    if let Some(modal) = &mut self.modal {
                        modal.select_wizard_kind(kind);
                    }
                    self.reset_caret_blink();
                    return LauncherAction::None;
                }
            }
            if vk == VK_BACK.0 {
                if let Some(modal) = &mut self.modal {
                    if !modal.accepts_text_input() {
                        modal.back_to_kind_picker();
                    } else {
                        modal.pop_char();
                    }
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
                self.query_selected_all = false;
                self.refresh_results();
                self.reset_caret_blink();
            } else if self.edit_mode {
                self.edit_mode = false;
            } else {
                self.close();
            }
            return LauncherAction::None;
        }
        let ctrl_down = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        if ctrl_down && vk == b'A' as u16 {
            self.query_selected_all = !self.query.is_empty();
            self.reset_caret_blink();
            return LauncherAction::None;
        }
        if ctrl_down && vk == b'V' as u16 {
            if let Some(pasted) = miniglass_core::read_clipboard_text_safe() {
                self.power_menu_open = false;
                self.pending_power_confirm = None;
                if self.query_selected_all {
                    self.query.clear();
                    self.query_selected_all = false;
                }
                append_query_capped(&mut self.query, &pasted, MAX_SPOTLIGHT_QUERY_CHARS);
                self.refresh_results();
                self.reset_caret_blink();
            }
            return LauncherAction::None;
        }
        if vk == VK_BACK.0 {
            if self.query_selected_all {
                self.query.clear();
                self.query_selected_all = false;
            } else if ctrl_down {
                delete_last_word(&mut self.query);
            } else {
                self.query.pop();
            }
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
        if !self.is_open || self.is_closing {
            return;
        }
        let step = -(delta as f32 / 120.0) * 52.0;
        if let Some(modal) = &mut self.modal {
            modal.scroll_y = (modal.scroll_y + step).clamp(0.0, modal.max_scroll_y);
            return;
        }
        if !self.results.is_empty() {
            return;
        }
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
            if let Some(mut sdrag) = self.section_drag.take() {
                sdrag.curr_dip = [dx, dy];
                let thresh = if sdrag.kind == SectionDragKind::Move {
                    4.5
                } else {
                    2.0
                };
                if !sdrag.active
                    && (dx - sdrag.start_dip[0]).hypot(dy - sdrag.start_dip[1]) > thresh
                {
                    sdrag.active = true;
                    // Freeze any auto-placed sibling sections at their current rel_rect so they don't jump
                    if self.last_external_cfg.as_ref() != Some(&cfg.launcher)
                        || self.working_cfg.is_none()
                    {
                        self.last_external_cfg = Some(cfg.launcher.clone());
                        self.working_cfg = Some(cfg.launcher.clone());
                    }
                    if let (Some(working), Some(plan)) =
                        (self.working_cfg.as_mut(), self.last_plan.as_ref())
                    {
                        working.ensure_sections_initialized();
                        for lay in &plan.sections {
                            if let Some(sec) =
                                working.sections.iter_mut().find(|s| s.id == lay.section_id)
                            {
                                if sec.x.is_none() || sec.y.is_none() {
                                    sec.x = Some(lay.rel_rect[0]);
                                    sec.y = Some(lay.rel_rect[1]);
                                    if sec.width.is_none() {
                                        sec.width = Some(lay.rel_rect[2]);
                                    }
                                }
                            }
                        }
                    }
                }
                if sdrag.active {
                    let grid_w = self
                        .last_plan
                        .as_ref()
                        .map(|p| p.grid_w)
                        .unwrap_or(1200.0);
                    let snap = |v: f32| (v / SECTION_SNAP_GRID).round() * SECTION_SNAP_GRID;
                    let ddx = dx - sdrag.start_dip[0];
                    let ddy = dy - sdrag.start_dip[1];
                    let [ox, oy, ow, oh] = sdrag.orig_rel_rect;
                    if let Some(working) = self.working_cfg.as_mut() {
                        let min_w = MIN_BLOCK_W.min(grid_w);
                        let existing_h = working
                            .sections
                            .iter()
                            .find(|s| s.id == sdrag.section_id)
                            .and_then(|s| s.height);
                        match sdrag.kind {
                            SectionDragKind::Move => {
                                let nx = snap(ox + ddx).clamp(0.0, (grid_w - ow).max(0.0));
                                let ny = snap(oy + ddy).max(0.0);
                                set_section_geometry(
                                    working,
                                    &sdrag.section_id,
                                    nx,
                                    ny,
                                    ow,
                                    existing_h,
                                );
                            }
                            SectionDragKind::ResizeE => {
                                let nw = snap(ow + ddx).clamp(min_w, (grid_w - ox).max(min_w));
                                set_section_geometry(
                                    working,
                                    &sdrag.section_id,
                                    ox,
                                    oy,
                                    nw,
                                    existing_h,
                                );
                            }
                            SectionDragKind::ResizeS => {
                                let nh = snap(oh + ddy).max(MIN_BLOCK_H);
                                set_section_geometry(
                                    working,
                                    &sdrag.section_id,
                                    ox,
                                    oy,
                                    ow,
                                    Some(nh),
                                );
                            }
                            SectionDragKind::ResizeSE => {
                                let nw = snap(ow + ddx).clamp(min_w, (grid_w - ox).max(min_w));
                                let nh = snap(oh + ddy).max(MIN_BLOCK_H);
                                set_section_geometry(
                                    working,
                                    &sdrag.section_id,
                                    ox,
                                    oy,
                                    nw,
                                    Some(nh),
                                );
                            }
                        }
                    }
                }
                self.section_drag = Some(sdrag);
                return LauncherAction::None;
            }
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
                let top_hit = self
                    .hits
                    .iter()
                    .rev()
                    .find(|h| point_in_rect(dx, dy, h.rect))
                    .map(|h| &h.action);
                if matches!(
                    top_hit,
                    Some(
                        ClickTarget::QuickDeleteTile { .. }
                            | ClickTarget::ToggleEditMode
                            | ClickTarget::AddSection
                    )
                ) {
                    return LauncherAction::None;
                }
                if self.edit_mode {
                    if let Some(plan) = &self.last_plan {
                        for sec in plan.sections.iter().rev() {
                            if let Some(rkind) = hit_test_section_resize(sec, dx, dy) {
                                self.section_drag = Some(SectionDragState {
                                    section_id: sec.section_id.clone(),
                                    kind: rkind,
                                    start_dip: [dx, dy],
                                    curr_dip: [dx, dy],
                                    orig_rel_rect: sec.rel_rect,
                                    active: false,
                                });
                                return LauncherAction::None;
                            }
                        }
                    }
                }
                if matches!(top_hit, Some(ClickTarget::SectionAddTile { .. })) {
                    return LauncherAction::None;
                }
                if self.edit_mode {
                    if let Some(plan) = &self.last_plan {
                        for sec in plan.sections.iter().rev() {
                            if point_in_rect(dx, dy, sec.header_rect)
                                && !sec.add_btn_rect.is_some_and(|r| point_in_rect(dx, dy, r))
                            {
                                self.section_drag = Some(SectionDragState {
                                    section_id: sec.section_id.clone(),
                                    kind: SectionDragKind::Move,
                                    start_dip: [dx, dy],
                                    curr_dip: [dx, dy],
                                    orig_rel_rect: sec.rel_rect,
                                    active: false,
                                });
                                return LauncherAction::None;
                            }
                        }
                    }
                }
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
            self.section_drag = None;
            if self.modal.is_some() || !self.results.is_empty() {
                return LauncherAction::None;
            }
            return self.handle_right_click(dx, dy, cfg);
        }

        if msg != WM_LBUTTONUP {
            return LauncherAction::None;
        }

        if let Some(sdrag) = self.section_drag.take() {
            if sdrag.active {
                if let Some(ref working) = self.working_cfg {
                    self.last_external_cfg = Some(working.clone());
                    return LauncherAction::ConfigUpdated(working.clone());
                }
                return LauncherAction::None;
            }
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
            ClickTarget::ModalNoop => LauncherAction::None,
            ClickTarget::ModalField(idx) => {
                if let Some(modal) = &mut self.modal {
                    modal.active_field = idx;
                }
                self.reset_caret_blink();
                LauncherAction::None
            }
            ClickTarget::ModalSelectKind(kind) => {
                if let Some(modal) = &mut self.modal {
                    modal.select_wizard_kind(kind);
                }
                self.reset_caret_blink();
                LauncherAction::None
            }
            ClickTarget::ModalBack => {
                if let Some(modal) = &mut self.modal {
                    modal.back_to_kind_picker();
                }
                self.reset_caret_blink();
                LauncherAction::None
            }
            ClickTarget::ModalClearSearch => {
                if let Some(modal) = &mut self.modal {
                    modal.search_query.clear();
                    modal.scroll_y = 0.0;
                }
                self.reset_caret_blink();
                LauncherAction::None
            }
            ClickTarget::ModalSetAccent(hex) => {
                if let Some(modal) = &mut self.modal {
                    modal.accent_hex = hex;
                }
                LauncherAction::None
            }
            ClickTarget::ModalPickPreset {
                label,
                action,
                tile_kind,
            } => {
                if let Some(ModalMode::AddTile {
                    section_id,
                    replace_tile_id,
                    ..
                }) = self.modal.as_ref().map(|m| m.mode.clone())
                {
                    let accent = self
                        .modal
                        .as_ref()
                        .and_then(|m| (!m.accent_hex.trim().is_empty()).then(|| m.accent_hex.clone()));
                    return self.apply_modal_tile_pick(
                        cfg,
                        &section_id,
                        replace_tile_id.as_deref(),
                        LaunchpadTile {
                            label,
                            action,
                            tile_kind,
                            accent_hex: accent,
                            ..Default::default()
                        },
                    );
                }
                LauncherAction::None
            }
            ClickTarget::ModalBrowseFile | ClickTarget::ModalBrowseFolder => {
                let pick_folder = matches!(target, ClickTarget::ModalBrowseFolder);
                let owner = self
                    .surface
                    .as_ref()
                    .map(|s| s.hwnd)
                    .unwrap_or_default();
                if let Some(chosen) = pick_path_dialog(owner, pick_folder) {
                    if let Some(modal) = &self.modal {
                        if let ModalMode::AddTile {
                            section_id,
                            step: AddTileStep::Pick(TileWizardKind::App),
                            replace_tile_id,
                            ..
                        } = &modal.mode
                        {
                            let section_id = section_id.clone();
                            let replace_tile_id = replace_tile_id.clone();
                            let label = infer_label_from_target(&chosen);
                            return self.apply_modal_tile_pick(
                                cfg,
                                &section_id,
                                replace_tile_id.as_deref(),
                                LaunchpadTile {
                                    label,
                                    action: chosen,
                                    tile_kind: "app".to_string(),
                                    ..Default::default()
                                },
                            );
                        }
                    }
                    if let Some(modal) = &mut self.modal {
                        modal.action = chosen.clone();
                        if modal.label.trim().is_empty() {
                            modal.label = infer_label_from_target(&chosen);
                        }
                        if matches!(
                            modal.mode,
                            ModalMode::AddTile {
                                step: AddTileStep::Pick(TileWizardKind::Shortcut),
                                ..
                            }
                        ) {
                            modal.tile_kind = infer_shortcut_kind(&chosen).to_string();
                        }
                        modal.active_field = 1;
                    }
                    self.reset_caret_blink();
                }
                LauncherAction::None
            }
            ClickTarget::ModalDeleteTile => {
                if let Some(ModalMode::EditTile {
                    section_id,
                    tile_id,
                }) = self.modal.take().map(|m| m.mode)
                {
                    return self.mutate_launcher_cfg(cfg, |lc| remove_tile(lc, &section_id, &tile_id));
                }
                LauncherAction::None
            }
            ClickTarget::ModalSwitchToWizard => {
                if let Some(ModalMode::EditTile {
                    section_id,
                    tile_id,
                }) = self.modal.as_ref().map(|m| m.mode.clone())
                {
                    let sec_title = self
                        .sync_working_cfg(&cfg.launcher)
                        .resolved_sections()
                        .into_iter()
                        .find(|s| s.id == section_id)
                        .map(|s| s.title)
                        .filter(|t| !t.trim().is_empty())
                        .unwrap_or_else(|| "Section".to_string());
                    let existing_accent = self
                        .modal
                        .as_ref()
                        .map(|m| m.accent_hex.clone())
                        .unwrap_or_default();
                    let mut next = LaunchpadModal::for_add_tile(section_id, sec_title);
                    if let ModalMode::AddTile {
                        replace_tile_id, ..
                    } = &mut next.mode
                    {
                        *replace_tile_id = Some(tile_id);
                    }
                    next.accent_hex = existing_accent;
                    self.modal = Some(next);
                    self.reset_caret_blink();
                }
                LauncherAction::None
            }
            ClickTarget::ModalSave => self.commit_modal(cfg),
            ClickTarget::ModalCancel => {
                self.modal = None;
                LauncherAction::None
            }
            ClickTarget::QuickDeleteTile {
                section_id,
                tile_id,
            } => self.mutate_launcher_cfg(cfg, |lc| remove_tile(lc, &section_id, &tile_id)),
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
                self.open_add_tile_modal(cfg, section_id);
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
                self.open_add_tile_modal(cfg, sid);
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
            ContextMenuOutcome::ResetSectionGeometry(sid) => {
                return self.mutate_launcher_cfg(cfg, |lc| reset_section_geometry(lc, &sid));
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
        let lc = self
            .working_cfg
            .as_ref()
            .or(self.last_external_cfg.as_ref())
            .cloned()
            .unwrap_or_default();

        if lc.enable_file_search {
            if let Some(file_q) = parse_file_search_query(&self.query) {
                if !file_q.is_empty() {
                    self.file_search.request_search(file_q);
                } else {
                    self.file_search.cancel();
                }
            } else {
                let trimmed = self.query.trim();
                let is_dedicated_mode = trimmed.starts_with('?')
                    || parse_emoji_query(trimmed).is_some()
                    || parse_bookmark_query(trimmed).is_some()
                    || parse_audio_query(trimmed).is_some()
                    || parse_kill_query(trimmed).is_some()
                    || (lc.enable_clipboard_history && parse_clipboard_query(trimmed).is_some());
                if !is_dedicated_mode && trimmed.chars().count() >= 2 {
                    self.file_search.request_search(trimmed);
                } else {
                    self.file_search.cancel();
                }
            }
        } else {
            self.file_search.cancel();
        }

        if parse_bookmark_query(&self.query).is_some() {
            self.bookmark_cache.refresh_if_stale();
        }

        if parse_audio_query(&self.query).is_some() {
            if self.cached_audio_devices.is_empty() {
                self.cached_audio_devices = list_audio_output_devices();
            }
        } else {
            self.cached_audio_devices.clear();
        }

        if parse_kill_query(&self.query).is_some() {
            if self.cached_processes.is_empty() {
                self.cached_processes = list_killable_processes();
            }
        } else {
            self.cached_processes.clear();
        }

        let ctx = SpotlightSearchContext {
            apps: &self.apps,
            open_windows: &self.open_windows,
            file_matches: self.file_search.results(),
            bookmarks: self.bookmark_cache.cached_entries(),
            audio_devices: &self.cached_audio_devices,
            processes: &self.cached_processes,
            clipboard: Some(&self.clipboard),
            frecency: Some(&self.frecency),
            fx_rates: Some(self.fx_service.rates()),
            cfg: &lc,
            lang: self.last_language,
            now_unix: now_unix_secs(),
        };
        self.results = build_spotlight_results_ext(&self.query, &ctx);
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
                self.push_clipboard_text(value, &cfg.launcher);
                LauncherAction::None
            }
            SearchResultKind::UnitConversion { raw_value, .. } => {
                copy_to_clipboard(&raw_value);
                self.push_clipboard_text(raw_value, &cfg.launcher);
                LauncherAction::None
            }
            SearchResultKind::OpenWindow { hwnd_raw, .. } => {
                self.close();
                let _ = focus_window_hwnd(hwnd_raw);
                return LauncherAction::None;
            }
            SearchResultKind::FileEntry { path, .. } => {
                shell_open(&path);
                LauncherAction::None
            }
            SearchResultKind::ClipboardEntry { text, .. } => {
                copy_to_clipboard(&text);
                self.push_clipboard_text(text, &cfg.launcher);
                LauncherAction::None
            }
            SearchResultKind::Emoji { glyph, .. } => {
                copy_to_clipboard(&glyph);
                self.push_clipboard_text(glyph, &cfg.launcher);
                LauncherAction::None
            }
            SearchResultKind::Bookmark { url, .. } => {
                if is_http_url(&url) {
                    shell_open(&url);
                } else {
                    tracing::warn!(url = %url, "blocked non-http(s) bookmark URL");
                }
                LauncherAction::None
            }
            SearchResultKind::QuickAction { command } => {
                self.pending_quick_command = Some(command);
                LauncherAction::None
            }
            SearchResultKind::App { exec_path } => {
                if cfg.launcher.enable_frecency {
                    self.frecency.record_use(&app_frecency_key(&exec_path));
                    self.frecency.save_default();
                }
                shell_open(&exec_path);
                LauncherAction::None
            }
            SearchResultKind::WebSearch { query } => {
                if let Some(url) =
                    build_web_search_url(&cfg.launcher.web_search_template, &query)
                {
                    shell_open(&url);
                } else {
                    tracing::warn!(
                        template = %cfg.launcher.web_search_template,
                        "blocked non-http(s) web search template"
                    );
                }
                LauncherAction::None
            }
            SearchResultKind::SystemCommand { command_id } => {
                if cfg.launcher.enable_frecency {
                    self.frecency.record_use(&cmd_frecency_key(&command_id));
                    self.frecency.save_default();
                }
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
        let async_updated = self.file_search.poll() | self.fx_service.poll();
        if async_updated {
            self.refresh_results();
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
        if self.last_language != cfg.language {
            self.last_language = cfg.language;
            if !self.query.is_empty() {
                self.refresh_results();
            }
        }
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
        let active_section_drag_id = self
            .section_drag
            .as_ref()
            .filter(|d| d.active)
            .map(|d| d.section_id.clone());
        let apps = &self.apps;
        let mut modal_max_scroll_y = 0.0f32;
        let modal = self.modal.as_ref();
        let power_menu_open = self.power_menu_open;
        let pending_power_confirm = self.pending_power_confirm;
        let hits = &mut self.hits;
        let icon_rgba_cache = &mut self.icon_rgba_cache;
        let icon_bmp_cache = &mut self.icon_bmp_cache;
        hits.clear();

        let _ = surf.render_frame_deferred_commit(&panels, |ctx, dip_w, dip_h| {
            modal_max_scroll_y = draw_launcher_d2d(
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
                active_section_drag_id.as_deref(),
                apps,
                modal,
                power_menu_open,
                pending_power_confirm,
                cfg.language,
                hover_dip,
                icon_rgba_cache,
                icon_bmp_cache,
                hits,
            );
        })?;

        if let Some(m) = &mut self.modal {
            m.max_scroll_y = modal_max_scroll_y;
            m.scroll_y = m.scroll_y.clamp(0.0, modal_max_scroll_y);
        }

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
        let clip_top = plan.content_top - 4.0;
        let clip_bottom = (dip_h - 34.0).max(clip_top + 60.0);
        for sec in &plan.sections {
            let b = sec.bounds_rect;
            if b[1] + b[3] > clip_top && b[1] < clip_bottom {
                let vis_top = b[1].max(clip_top);
                let vis_bot = (b[1] + b[3]).min(clip_bottom);
                if vis_bot - vis_top > 12.0 {
                    let sec_dip = transform_rect_around(
                        [b[0], vis_top, b[2], vis_bot - vis_top],
                        origin_cx,
                        origin_cy,
                        panel_scale,
                        panel_slide_y,
                    );
                    let mut sec_glass = make_glass_uniforms_from_theme(
                        tokens,
                        accent,
                        sw,
                        sh,
                        scale_rect(sec_dip, scale),
                        18.0 * panel_scale * scale,
                        time_sec,
                        0.04 * alpha * lp_t,
                        cursor_px,
                    );
                    apply_launcher_panel_opacity(&mut sec_glass, tokens, launcher_op);
                    sec_glass.tint_color[3] *= 0.42;
                    apply_glass_opacity(&mut sec_glass, alpha * lp_t);
                    panels.push(sec_glass);
                }
            }
            if sec.collapsed {
                continue;
            }
            let sec_inner_top = (sec.header_rect[1] + sec.header_rect[3] + 2.0).max(clip_top);
            let sec_inner_bot = (b[1] + b[3] - 4.0).min(clip_bottom);
            match sec.kind {
                LaunchpadSectionKind::WidgetsStrip | LaunchpadSectionKind::TileGrid => {
                    for item in &sec.tiles {
                        if sec.kind == LaunchpadSectionKind::TileGrid && !is_widget_tile(&item.tile) {
                            continue;
                        }
                        if item.rect[1] + item.rect[3] <= sec_inner_top
                            || item.rect[1] >= sec_inner_bot
                        {
                            continue;
                        }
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
                        if item.rect[1] + item.rect[3] <= sec_inner_top
                            || item.rect[1] >= sec_inner_bot
                        {
                            continue;
                        }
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
    active_section_drag_id: Option<&str>,
    apps: &[IndexedApp],
    modal: Option<&LaunchpadModal>,
    power_menu_open: bool,
    pending_power_confirm: Option<PowerAction>,
    lang: miniglass_core::i18n::Language,
    hover_dip: Option<[f32; 2]>,
    icon_rgba_cache: &mut AppIconCache,
    icon_bmp_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hits: &mut Vec<HitRect>,
) -> f32 {
    if alpha <= 0.005 {
        return 0.0;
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
                    left: 0.0,
                    top: 0.0,
                    right: dip_w,
                    bottom: dip_h,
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
        lang,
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
            lang,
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
                        left: 0.0,
                        top: 0.0,
                        right: dip_w,
                        bottom: dip_h,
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
            active_section_drag_id,
            lang,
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

    let mut modal_max_scroll_y = 0.0f32;
    if let Some(m) = modal {
        hits.push(HitRect {
            rect: [0.0, 0.0, dip_w, dip_h],
            action: ClickTarget::BackgroundDismiss,
        });
        modal_max_scroll_y = draw_launchpad_modal(
            ctx,
            dwrite,
            d2d_factory,
            dip_w,
            dip_h,
            m,
            caret_on,
            tokens,
            accent,
            lang,
            hover_dip,
            apps,
            icon_rgba_cache,
            icon_bmp_cache,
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
            lang,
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

    modal_max_scroll_y
}

fn append_query_capped(query: &mut String, text: &str, max_chars: usize) {
    let mut count = query.chars().count();
    if count >= max_chars {
        return;
    }
    for ch in text.chars() {
        if count >= max_chars {
            break;
        }
        let mapped = if matches!(ch, '\r' | '\n' | '\t') {
            ' '
        } else if ch.is_control() {
            continue;
        } else {
            ch
        };
        query.push(mapped);
        count += 1;
    }
}

fn delete_last_word(s: &mut String) {
    while s.chars().last().is_some_and(|c| c.is_whitespace()) {
        s.pop();
    }
    while s.chars().last().is_some_and(|c| !c.is_whitespace()) {
        s.pop();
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

    #[test]
    fn launcher_controller_queues_and_drains_quick_commands() {
        use super::{LauncherAction, LauncherController, LauncherQuickCommand};
        use miniglass_render::RenderDevice;

        let device = RenderDevice::new().expect("render device");
        let mut ctrl = LauncherController::new(device);
        let cfg = MiniGlassConfig::default();

        assert_eq!(ctrl.take_quick_command(), None);

        ctrl.query = "timer 5m stretch".to_string();
        ctrl.refresh_results();
        let action = ctrl.execute_result(0, &cfg);
        assert_eq!(action, LauncherAction::None);
        assert_eq!(
            ctrl.take_quick_command(),
            Some(LauncherQuickCommand::StartTimer {
                secs: 300,
                label: "stretch".to_string(),
            })
        );
        assert_eq!(ctrl.take_quick_command(), None);
    }
}
