use anyhow::Result;
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, SW_SHOWNORMAL, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
};

use miniglass_core::i18n::{tr, Language};
use miniglass_core::{
    extract_clean_hicon, DockPosition, DockStackConfig, MonitorInfo, ThemeTokens,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, create_bitmap_from_hicon, draw_glass_pill, draw_hairline_h, draw_text,
    draw_text_centered, hairline_color, surface_fill, CompositionSurface, RenderDevice,
    SharedBackdrop, WindowPlacement,
};

use crate::layout::DockRect;
use crate::widgets_render::{
    compute_flyout_placement, force_foreground, make_deactivate_callback, pop_opacity_layer,
    pop_origin_transform, push_opacity_layer, push_origin_transform, FlyoutTransition,
};

const STACKS_W_DIP: f32 = 348.0;
const STACKS_H_DIP: f32 = 384.0;
const STACKS_PAD_DIP: f32 = 10.0;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackFileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub modified_unix: u64,
    pub size_bytes: u64,
}

#[derive(Debug, Clone)]
enum StackHitKind {
    OpenItem(usize),
    OpenFolder,
    ToggleViewMode,
}

#[derive(Debug, Clone)]
struct StackHit {
    rect: [f32; 4],
    kind: StackHitKind,
}

pub fn default_downloads_dir() -> PathBuf {
    if let Ok(profile) = std::env::var("USERPROFILE") {
        let p = PathBuf::from(profile).join("Downloads");
        if p.exists() {
            return p;
        }
        return PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default()).join("Downloads");
    }
    PathBuf::from(r"C:\Users\Public\Downloads")
}

fn is_unc_path(path: &str) -> bool {
    path.starts_with(r"\\") || path.starts_with("//")
}

pub fn resolve_stack_folder(configured_path: &str) -> PathBuf {
    let trimmed = configured_path.trim();
    if trimmed.is_empty() || is_unc_path(trimmed) {
        return default_downloads_dir();
    }
    let expanded = if let Ok(profile) = std::env::var("USERPROFILE") {
        trimmed.replace("%USERPROFILE%", &profile)
    } else {
        trimmed.to_string()
    };
    if is_unc_path(&expanded) {
        return default_downloads_dir();
    }
    PathBuf::from(expanded)
}

pub fn scan_stack_folder(folder: &Path, max_items: usize) -> Vec<StackFileEntry> {
    let Ok(read_dir) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let Some(raw_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = raw_name.to_ascii_lowercase();
        if lower == "desktop.ini" || lower == "thumbs.db" || raw_name.starts_with("~$") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified_unix = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        items.push(StackFileEntry {
            name: raw_name.to_string(),
            path,
            is_dir: meta.is_dir(),
            modified_unix,
            size_bytes: if meta.is_dir() { 0 } else { meta.len() },
        });
    }
    items.sort_by(|a, b| {
        b.modified_unix
            .cmp(&a.modified_unix)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    items.truncate(max_items.clamp(1, 36));
    items
}

pub fn format_file_size(bytes: u64, is_dir: bool) -> String {
    format_file_size_localized(bytes, is_dir, Language::En)
}

pub fn format_file_size_localized(bytes: u64, is_dir: bool, lang: Language) -> String {
    if is_dir {
        return tr(lang, "stacks.folder").to_string();
    }
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn open_stack_item(path: &Path) {
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn reveal_stack_item_in_explorer(path: &Path) {
    let explorer = miniglass_core::windows_exe("explorer.exe");
    let quoted = crate::windows_enum::quote_windows_arg(&path.to_string_lossy());
    let arg = format!("/select,{quoted}");
    let _ = Command::new(explorer)
        .raw_arg(arg)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

pub fn open_stack_folder(folder: &Path) {
    let explorer = miniglass_core::windows_exe("explorer.exe");
    let _ = Command::new(explorer)
        .arg(folder)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

fn pt_in(x: f32, y: f32, r: [f32; 4]) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

pub struct DockStacksFlyout {
    open_stack_id: Option<String>,
    monitor_id: String,
    title: String,
    folder_path: PathBuf,
    entries: Vec<StackFileEntry>,
    icon_cache: HashMap<String, Option<ID2D1Bitmap1>>,
    grid_mode: bool,
    surface: Option<CompositionSurface>,
    monitor: Option<MonitorInfo>,
    hits: Vec<StackHit>,
    cursor_local: Option<[f32; 2]>,
    scroll_y: f32,
    max_scroll_y: f32,
    deactivated_flag: Arc<AtomicBool>,
    opened_at: Instant,
    closed_at: Option<Instant>,
    closed_stack_id: Option<String>,
    closed_monitor_id: String,
    transition: FlyoutTransition,
}

impl Default for DockStacksFlyout {
    fn default() -> Self {
        Self {
            open_stack_id: None,
            monitor_id: String::new(),
            title: "Downloads".into(),
            folder_path: default_downloads_dir(),
            entries: Vec::new(),
            icon_cache: HashMap::new(),
            grid_mode: true,
            surface: None,
            monitor: None,
            hits: Vec::new(),
            cursor_local: None,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            deactivated_flag: Arc::new(AtomicBool::new(false)),
            opened_at: Instant::now(),
            closed_at: None,
            closed_stack_id: None,
            closed_monitor_id: String::new(),
            transition: FlyoutTransition::default(),
        }
    }
}

impl DockStacksFlyout {
    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.hwnd.0 as isize == hwnd_raw)
    }

    pub fn is_visible(&self) -> bool {
        self.open_stack_id.is_some() || self.transition.closing
    }

    pub fn is_open_active(&self) -> bool {
        self.open_stack_id.is_some() && !self.transition.closing
    }

    pub fn opened_elapsed(&self) -> Duration {
        self.opened_at.elapsed()
    }

    pub fn take_deactivated(&mut self) -> bool {
        if self.opened_at.elapsed() < Duration::from_millis(120) {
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
        if self.is_visible() && !self.monitor_id.is_empty() {
            Some(self.monitor_id.as_str())
        } else {
            None
        }
    }

    pub fn close_flyout(&mut self) {
        if self.open_stack_id.is_some() {
            self.closed_stack_id = self.open_stack_id.clone();
            if !self.monitor_id.is_empty() {
                self.closed_monitor_id = self.monitor_id.clone();
            }
            self.closed_at = Some(Instant::now());
        }
        if self.open_stack_id.is_some() && self.surface.is_some() {
            self.transition.start_close();
            self.hits.clear();
            self.cursor_local = None;
        } else {
            self.close_immediately();
        }
    }

    pub fn close_immediately(&mut self) {
        if self.open_stack_id.is_some() || self.transition.closing {
            if self.open_stack_id.is_some() {
                self.closed_stack_id = self.open_stack_id.clone();
            }
            if !self.monitor_id.is_empty() {
                self.closed_monitor_id = self.monitor_id.clone();
            }
            self.closed_at = Some(Instant::now());
        }
        self.open_stack_id = None;
        self.transition.closing = false;
        self.surface = None;
        self.hits.clear();
        self.icon_cache.clear();
        self.cursor_local = None;
        self.scroll_y = 0.0;
        self.max_scroll_y = 0.0;
    }

    pub fn handle_deactivate(&mut self, hwnd_raw: isize) {
        if self.owns_hwnd(hwnd_raw) {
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

    fn should_suppress_reopen(&self, stack_id: &str, monitor_id: &str) -> bool {
        if self.open_stack_id.as_deref() == Some(stack_id) && self.monitor_id == monitor_id {
            return true;
        }
        self.closed_stack_id.as_deref() == Some(stack_id)
            && self.closed_monitor_id == monitor_id
            && self
                .closed_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(280))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn toggle_flyout(
        &mut self,
        device: &Arc<RenderDevice>,
        stack_cfg: &DockStackConfig,
        monitor: &MonitorInfo,
        position: DockPosition,
        dock_rect: DockRect,
        anchor_x_dip: f32,
        anchor_y_dip: f32,
        initial_backdrop: Option<&SharedBackdrop>,
    ) -> Result<()> {
        if self.open_stack_id.as_deref() == Some(stack_cfg.id.as_str())
            && self.monitor_id == monitor.id
        {
            if !self.transition.closing {
                self.close_flyout();
            }
            return Ok(());
        }
        if self.should_suppress_reopen(&stack_cfg.id, &monitor.id) {
            return Ok(());
        }
        self.closed_at = None;
        self.closed_stack_id = None;
        self.close_immediately();

        let folder = resolve_stack_folder(&stack_cfg.folder_path);
        let title = if stack_cfg.name.trim().is_empty() {
            folder
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Folder Stack")
                .to_string()
        } else {
            stack_cfg.name.clone()
        };
        let max_items = if stack_cfg.max_items == 0 {
            12
        } else {
            stack_cfg.max_items
        };
        self.entries = scan_stack_folder(&folder, max_items);
        self.folder_path = folder;
        self.title = title;
        self.icon_cache.clear();
        self.scroll_y = 0.0;

        let pl = compute_flyout_placement(
            monitor,
            position,
            dock_rect,
            anchor_x_dip,
            anchor_y_dip,
            STACKS_W_DIP,
            STACKS_H_DIP,
            STACKS_PAD_DIP,
        );
        self.transition.start_open(&pl);

        self.deactivated_flag.store(false, Ordering::Release);
        let mut surface = CompositionSurface::new(
            device.clone(),
            "MiniGlassDockStacksFlyout",
            "MiniGlass Folder Stack",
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

        self.surface = Some(surface);
        self.monitor = Some(monitor.clone());
        self.open_stack_id = Some(stack_cfg.id.clone());
        self.monitor_id = monitor.id.clone();
        Ok(())
    }

    pub fn handle_mouse(
        &mut self,
        hwnd_raw: isize,
        msg: u32,
        x_px: i32,
        y_px: i32,
        wheel_delta: i16,
    ) -> bool {
        if !self.owns_hwnd(hwnd_raw) || !self.is_open_active() {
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

        if msg == WM_MOUSEMOVE {
            return true;
        }

        if msg == WM_MOUSEWHEEL {
            let step = -(wheel_delta as f32 / 120.0) * 44.0;
            self.scroll_y = (self.scroll_y + step).clamp(0.0, self.max_scroll_y);
            return true;
        }

        if msg == WM_RBUTTONUP {
            if let Some(hit) = self
                .hits
                .iter()
                .rev()
                .find(|h| pt_in(dip_x, dip_y, h.rect))
                .cloned()
            {
                if let StackHitKind::OpenItem(idx) = hit.kind {
                    if let Some(entry) = self.entries.get(idx) {
                        reveal_stack_item_in_explorer(&entry.path);
                        self.close_flyout();
                        return true;
                    }
                }
            }
            return true;
        }

        if msg == WM_LBUTTONUP {
            if let Some(hit) = self
                .hits
                .iter()
                .rev()
                .find(|h| pt_in(dip_x, dip_y, h.rect))
                .cloned()
            {
                match hit.kind {
                    StackHitKind::OpenItem(idx) => {
                        if let Some(entry) = self.entries.get(idx) {
                            open_stack_item(&entry.path);
                            self.close_flyout();
                        }
                    }
                    StackHitKind::OpenFolder => {
                        open_stack_folder(&self.folder_path);
                        self.close_flyout();
                    }
                    StackHitKind::ToggleViewMode => {
                        self.grid_mode = !self.grid_mode;
                        self.scroll_y = 0.0;
                    }
                }
            }
            return true;
        }

        true
    }

    pub fn render_flyout(
        &mut self,
        lang: Language,
        tokens: &ThemeTokens,
        accent: [f32; 4],
        popup_opacity: f32,
        time_sec: f32,
        dt: f32,
    ) -> Result<bool> {
        if !self.is_visible() {
            return Ok(false);
        }
        let Some(surf) = self.surface.as_mut() else {
            return Ok(false);
        };
        let Some(mon) = self.monitor.as_ref() else {
            return Ok(false);
        };
        let scale = mon.scale_factor.max(0.5);
        let sw = surf.width as f32;
        let sh = surf.height as f32;
        let pad_px = STACKS_PAD_DIP * scale;
        let cursor_px = self
            .cursor_local
            .map(|[x, y]| [x * scale, y * scale])
            .unwrap_or([sw * 0.5, sh * 0.25]);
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
            tokens.corner_radius.min(20.0) * scale,
            time_sec,
            if self.cursor_local.is_some() { 0.22 } else { 0.08 },
            cursor_px,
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
        let cursor = self.cursor_local;
        let title = self.title.clone();
        let entries = &self.entries;
        let icon_cache = &mut self.icon_cache;
        let hits = &mut self.hits;
        hits.clear();
        let grid_mode = self.grid_mode;
        let mut scroll_y = self.scroll_y;
        let mut max_scroll_y = self.max_scroll_y;

        surf.render_frame(&[glass], |ctx, dip_w, dip_h| {
            let xform_pushed = push_origin_transform(ctx, origin_sample);
            let pushed = push_opacity_layer(ctx, fade);
            let px = STACKS_PAD_DIP + 14.0;
            let py = STACKS_PAD_DIP + 12.0;
            let pw = (dip_w - (STACKS_PAD_DIP + 14.0) * 2.0).max(120.0);
            let ph = (dip_h - (STACKS_PAD_DIP + 12.0) * 2.0).max(120.0);

            let pri = tokens.text_primary;
            let sec = tokens.text_secondary;
            let soft = surface_fill(tokens, 0.08);
            let line = hairline_color(tokens, 0.16);

            // Header
            let open_btn_w = 82.0;
            let mode_btn_w = 44.0;
            let open_btn = [px + pw - open_btn_w, py - 1.0, open_btn_w, 22.0];
            let mode_btn = [open_btn[0] - mode_btn_w - 6.0, py - 1.0, mode_btn_w, 22.0];
            let title_w = (mode_btn[0] - px - 8.0).max(60.0);
            draw_text(
                ctx,
                &dwrite,
                &title,
                [px, py, title_w, 20.0],
                13.2,
                600,
                pri,
                false,
                true,
            );

            let mode_hov = cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, mode_btn));
            draw_glass_pill(
                ctx,
                mode_btn,
                8.0,
                surface_fill(tokens, if mode_hov { 0.14 } else { 0.08 }),
                hairline_color(tokens, 0.20),
                0.75,
            );
            draw_text_centered(
                ctx,
                &dwrite,
                if grid_mode {
                    tr(lang, "stacks.view_list")
                } else {
                    tr(lang, "stacks.view_grid")
                },
                mode_btn,
                10.2,
                600,
                pri,
            );
            hits.push(StackHit {
                rect: mode_btn,
                kind: StackHitKind::ToggleViewMode,
            });

            let open_hov = cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, open_btn));
            draw_glass_pill(
                ctx,
                open_btn,
                8.0,
                [
                    accent[0],
                    accent[1],
                    accent[2],
                    if open_hov { 0.30 } else { 0.20 },
                ],
                [accent[0], accent[1], accent[2], 0.42],
                0.75,
            );
            draw_text_centered(
                ctx,
                &dwrite,
                tr(lang, "stacks.open_folder"),
                open_btn,
                10.2,
                600,
                pri,
            );
            hits.push(StackHit {
                rect: open_btn,
                kind: StackHitKind::OpenFolder,
            });

            // Main card
            let card_y = py + 28.0;
            let card_h = (ph - 28.0).max(100.0);
            draw_glass_pill(ctx, [px, card_y, pw, card_h], 14.0, soft, line, 0.8);

            draw_text(
                ctx,
                &dwrite,
                &format!(
                    "{} ({}) - {}",
                    tr(lang, "stacks.recent_files"),
                    entries.len(),
                    tr(lang, "stacks.right_click_reveal")
                ),
                [px + 12.0, card_y + 8.0, pw - 24.0, 15.0],
                10.0,
                600,
                sec,
                false,
                true,
            );
            draw_hairline_h(ctx, px + 12.0, card_y + 26.0, pw - 24.0, line);

            let content_y = card_y + 32.0;
            let content_h = (card_h - 38.0).max(40.0);

            if entries.is_empty() {
                max_scroll_y = 0.0;
                scroll_y = 0.0;
                draw_text_centered(
                    ctx,
                    &dwrite,
                    tr(lang, "stacks.empty"),
                    [px + 12.0, content_y, pw - 24.0, content_h],
                    11.2,
                    500,
                    sec,
                );
            } else if grid_mode {
                let cols = 3usize;
                let gap = 8.0;
                let pad_x = 10.0;
                let cell_w = ((pw - pad_x * 2.0 - gap * (cols as f32 - 1.0)) / cols as f32).max(60.0);
                let cell_h = 84.0;
                let rows = entries.len().div_ceil(cols);
                let total_h = rows as f32 * (cell_h + gap);
                max_scroll_y = (total_h - content_h).max(0.0);
                scroll_y = scroll_y.clamp(0.0, max_scroll_y);

                for (idx, entry) in entries.iter().enumerate() {
                    let row = idx / cols;
                    let col = idx % cols;
                    let cx_cell = px + pad_x + col as f32 * (cell_w + gap);
                    let cy_cell = content_y + row as f32 * (cell_h + gap) - scroll_y;
                    if cy_cell + cell_h < content_y + 2.0 || cy_cell > content_y + content_h - 8.0 {
                        continue;
                    }
                    let rr = [cx_cell, cy_cell, cell_w, cell_h];
                    let hov = cursor.is_some_and(|[mx, my]| pt_in(mx, my, rr));
                    draw_glass_pill(
                        ctx,
                        rr,
                        10.0,
                        surface_fill(tokens, if hov { 0.14 } else { 0.05 }),
                        if hov {
                            [accent[0], accent[1], accent[2], 0.34]
                        } else {
                            [0.0; 4]
                        },
                        0.75,
                    );

                    let path_key = entry.path.to_string_lossy().to_string();
                    let bmp = icon_cache.entry(path_key.clone()).or_insert_with(|| {
                        extract_clean_hicon(0, &path_key, "", 48)
                            .and_then(|ext| create_bitmap_from_hicon(ctx, ext.hicon))
                    });
                    let icon_size = 36.0;
                    let ix = rr[0] + (rr[2] - icon_size) * 0.5;
                    let iy = rr[1] + 10.0;
                    if let Some(b) = bmp.as_ref() {
                        unsafe {
                            ctx.DrawBitmap(
                                b,
                                Some(&D2D_RECT_F {
                                    left: ix,
                                    top: iy,
                                    right: ix + icon_size,
                                    bottom: iy + icon_size,
                                }),
                                1.0,
                                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                                None,
                                None,
                            );
                        }
                    } else {
                        draw_glass_pill(
                            ctx,
                            [ix, iy, icon_size, icon_size],
                            8.0,
                            surface_fill(tokens, 0.12),
                            line,
                            0.7,
                        );
                        let badge = if entry.is_dir { "DIR" } else { "FILE" };
                        draw_text_centered(
                            ctx,
                            &dwrite,
                            badge,
                            [ix, iy, icon_size, icon_size],
                            9.0,
                            700,
                            accent,
                        );
                    }

                    draw_text_centered(
                        ctx,
                        &dwrite,
                        &entry.name,
                        [rr[0] + 4.0, rr[1] + 52.0, rr[2] - 8.0, 26.0],
                        9.8,
                        500,
                        pri,
                    );
                    hits.push(StackHit {
                        rect: rr,
                        kind: StackHitKind::OpenItem(idx),
                    });
                }
            } else {
                let row_h = 36.0;
                max_scroll_y = (entries.len() as f32 * row_h - content_h).max(0.0);
                scroll_y = scroll_y.clamp(0.0, max_scroll_y);

                for (idx, entry) in entries.iter().enumerate() {
                    let ry = content_y + idx as f32 * row_h - scroll_y;
                    if ry + row_h < content_y + 2.0 || ry > content_y + content_h - 8.0 {
                        continue;
                    }
                    let rr = [px + 8.0, ry, pw - 16.0, row_h - 4.0];
                    let hov = cursor.is_some_and(|[mx, my]| pt_in(mx, my, rr));
                    draw_glass_pill(
                        ctx,
                        rr,
                        9.0,
                        surface_fill(tokens, if hov { 0.13 } else { 0.04 }),
                        if hov {
                            [accent[0], accent[1], accent[2], 0.30]
                        } else {
                            [0.0; 4]
                        },
                        0.75,
                    );

                    let path_key = entry.path.to_string_lossy().to_string();
                    let bmp = icon_cache.entry(path_key.clone()).or_insert_with(|| {
                        extract_clean_hicon(0, &path_key, "", 32)
                            .and_then(|ext| create_bitmap_from_hicon(ctx, ext.hicon))
                    });
                    let icon_size = 20.0;
                    let ix = rr[0] + 8.0;
                    let iy = rr[1] + (rr[3] - icon_size) * 0.5;
                    if let Some(b) = bmp.as_ref() {
                        unsafe {
                            ctx.DrawBitmap(
                                b,
                                Some(&D2D_RECT_F {
                                    left: ix,
                                    top: iy,
                                    right: ix + icon_size,
                                    bottom: iy + icon_size,
                                }),
                                1.0,
                                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                                None,
                                None,
                            );
                        }
                    }
                    let size_lbl = format_file_size_localized(entry.size_bytes, entry.is_dir, lang);
                    let size_w = 56.0;
                    draw_text(
                        ctx,
                        &dwrite,
                        &entry.name,
                        [ix + 26.0, rr[1] + 6.0, (rr[2] - 42.0 - size_w).max(60.0), 18.0],
                        10.8,
                        500,
                        pri,
                        false,
                        true,
                    );
                    draw_text(
                        ctx,
                        &dwrite,
                        &size_lbl,
                        [rr[0] + rr[2] - size_w - 8.0, rr[1] + 7.0, size_w, 16.0],
                        9.6,
                        500,
                        sec,
                        true,
                        false,
                    );
                    hits.push(StackHit {
                        rect: rr,
                        kind: StackHitKind::OpenItem(idx),
                    });
                }
            }

            pop_opacity_layer(ctx, pushed);
            pop_origin_transform(ctx, xform_pushed);
        })?;

        self.scroll_y = scroll_y;
        self.max_scroll_y = max_scroll_y;
        Ok(animating)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn scan_stack_folder_skips_system_files_and_caps_count() {
        let dir = std::env::temp_dir().join(format!(
            "miniglass_stack_scan_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp stack dir");
        fs::write(dir.join("desktop.ini"), "[.ShellClassInfo]").unwrap();
        fs::write(dir.join("Thumbs.db"), "thumb").unwrap();
        fs::write(dir.join("~$temp.docx"), "lock").unwrap();
        fs::write(dir.join("alpha.txt"), "hello").unwrap();
        fs::write(dir.join("beta.txt"), "world!").unwrap();
        fs::write(dir.join("gamma.txt"), "123456").unwrap();

        let entries = scan_stack_folder(&dir, 2);
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|e| !e.name.eq_ignore_ascii_case("desktop.ini")));
        assert!(entries.iter().all(|e| !e.name.eq_ignore_ascii_case("thumbs.db")));
        assert!(entries.iter().all(|e| !e.name.starts_with("~$")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_stack_folder_defaults_to_downloads_when_empty() {
        let resolved = resolve_stack_folder("");
        assert!(resolved
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("Downloads")));
    }

    #[test]
    fn resolve_stack_folder_rejects_unc_paths() {
        let fallback = default_downloads_dir();
        assert_eq!(resolve_stack_folder(r"\\server\share"), fallback);
        assert_eq!(resolve_stack_folder(r"\\?\UNC\server\share"), fallback);
        assert_eq!(resolve_stack_folder("//server/share/folder"), fallback);
    }

    #[test]
    fn format_file_size_scales_cleanly() {
        assert_eq!(format_file_size(0, true), "Folder");
        assert_eq!(format_file_size(512, false), "512 B");
        assert_eq!(format_file_size(2048, false), "2 KB");
        assert_eq!(format_file_size(3 * 1024 * 1024, false), "3.0 MB");
    }
}
