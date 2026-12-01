pub mod apps_index;
pub mod calculator;
pub mod search;
pub mod win_hook;

use anyhow::Result;
use std::sync::Arc;
use windows::core::PCWSTR;
use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1Factory1};
use windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_BACK, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
    WM_LBUTTONUP, WM_MOUSEMOVE,
};

use miniglass_core::{
    cursor_monitor, enumerate_monitors, HardwareSnapshot, MediaSnapshot, MiniGlassConfig,
    MonitorInfo, ThemeTokens,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    draw_app_icon_fallback, draw_brand_mark, draw_external_icon, draw_folder_icon,
    draw_gear_icon, draw_glass_pill, draw_music_icon, draw_progress_bar, draw_search_icon,
    draw_telemetry_icon, draw_terminal_vector_icon, draw_text, draw_text_centered,
    draw_timer_icon, draw_widget_icon, hairline_color, render_offscreen_glass_bgra, surface_fill,
    CompositionSurface, GlassUniforms, RenderDevice, SpringValue, WindowPlacement,
};

use crate::apps_index::{index_installed_apps, IndexedApp};
use crate::search::{build_spotlight_results, SearchResult, SearchResultKind};

#[derive(Debug, Clone)]
pub enum LauncherAction {
    None,
    OpenSettings,
    SystemCommand(String),
    LaunchWidget(String),
}

struct HitRect {
    rect: [f32; 4],
    action: ClickTarget,
}

enum ClickTarget {
    ResultIndex(usize),
    TileIndex(usize),
    BackgroundDismiss,
}

pub struct LauncherController {
    device: Arc<RenderDevice>,
    surface: Option<CompositionSurface>,
    active_monitor: Option<MonitorInfo>,
    is_open: bool,
    open_spring: SpringValue,
    query: String,
    selected_idx: usize,
    apps: Vec<IndexedApp>,
    results: Vec<SearchResult>,
    hits: Vec<HitRect>,
    hover_pos_px: Option<[f32; 2]>,
}

impl LauncherController {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        let apps = index_installed_apps();
        Self {
            device,
            surface: None,
            active_monitor: None,
            is_open: false,
            open_spring: SpringValue::with_params(0.0, 380.0, 30.0),
            query: String::new(),
            selected_idx: 0,
            apps,
            results: Vec::new(),
            hits: Vec::new(),
            hover_pos_px: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub fn hwnd_raw(&self) -> Option<isize> {
        self.surface.as_ref().map(|s| s.hwnd.0 as isize)
    }

    pub fn toggle(&mut self, cfg: &MiniGlassConfig, target_monitor_id: Option<&str>) -> Result<()> {
        if self.is_open {
            self.close();
            return Ok(());
        }
        self.open(cfg, target_monitor_id)
    }

    pub fn open(&mut self, cfg: &MiniGlassConfig, target_monitor_id: Option<&str>) -> Result<()> {
        if !cfg.launcher.enabled {
            return Ok(());
        }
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

        self.query.clear();
        self.selected_idx = 0;
        self.results.clear();
        self.is_open = true;
        self.open_spring.set_target(1.0);

        if let Some(surf) = &mut self.surface {
            surf.set_bounds(mon.x, mon.y, mon.width, mon.height, mon.scale_factor)?;
            surf.set_topmost(true);
            surf.refresh_backdrop_blur(3);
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
            surf.refresh_backdrop_blur(3);
            surf.show();
            force_foreground(surf.hwnd);
            self.surface = Some(surf);
        }
        self.active_monitor = Some(mon);
        Ok(())
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.open_spring.set_target(0.0);
        self.query.clear();
        self.results.clear();
        if let Some(surf) = &self.surface {
            surf.hide();
        }
    }

    pub fn handle_char(&mut self, ch: char) {
        if !self.is_open {
            return;
        }
        if !ch.is_control() {
            self.query.push(ch);
            self.refresh_results();
        }
    }

    pub fn handle_key(&mut self, vk: u16, cfg: &MiniGlassConfig) -> LauncherAction {
        if !self.is_open {
            return LauncherAction::None;
        }
        if vk == VK_ESCAPE.0 {
            if !self.query.is_empty() {
                self.query.clear();
                self.refresh_results();
            } else {
                self.close();
            }
            return LauncherAction::None;
        }
        if vk == VK_BACK.0 {
            self.query.pop();
            self.refresh_results();
            return LauncherAction::None;
        }
        if vk == VK_UP.0 && !self.results.is_empty() {
            self.selected_idx = self.selected_idx.saturating_sub(1);
            return LauncherAction::None;
        }
        if vk == VK_DOWN.0 && !self.results.is_empty() {
            self.selected_idx = (self.selected_idx + 1).min(self.results.len() - 1);
            return LauncherAction::None;
        }
        if vk == VK_RETURN.0 && !self.results.is_empty() {
            let idx = self.selected_idx.min(self.results.len() - 1);
            return self.execute_result(idx, cfg);
        }
        LauncherAction::None
    }

    pub fn handle_mouse(
        &mut self,
        msg: u32,
        x_px: i32,
        y_px: i32,
        cfg: &MiniGlassConfig,
    ) -> LauncherAction {
        if !self.is_open {
            return LauncherAction::None;
        }
        if msg == WM_MOUSEMOVE {
            self.hover_pos_px = Some([x_px as f32, y_px as f32]);
            return LauncherAction::None;
        }
        if msg != WM_LBUTTONUP {
            return LauncherAction::None;
        }
        let scale = self
            .active_monitor
            .as_ref()
            .map(|m| m.scale_factor)
            .unwrap_or(1.0);
        let dx = x_px as f32 / scale;
        let dy = y_px as f32 / scale;

        for h in self.hits.iter().rev() {
            if dx >= h.rect[0]
                && dx <= h.rect[0] + h.rect[2]
                && dy >= h.rect[1]
                && dy <= h.rect[1] + h.rect[3]
            {
                match h.action {
                    ClickTarget::ResultIndex(i) => return self.execute_result(i, cfg),
                    ClickTarget::TileIndex(i) => {
                        if let Some(tile) = cfg.launcher.tiles.get(i) {
                            let act = self.execute_tile(&tile.action, &tile.tile_kind);
                            self.close();
                            return act;
                        }
                    }
                    ClickTarget::BackgroundDismiss => {
                        self.close();
                        return LauncherAction::None;
                    }
                }
                break;
            }
        }
        LauncherAction::None
    }

    fn refresh_results(&mut self) {
        self.results = build_spotlight_results(&self.query, &self.apps);
        self.selected_idx = 0;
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
        if action == "miniglass://settings" {
            return LauncherAction::OpenSettings;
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
        let anim = self.open_spring.step(dt);
        let Some(surf) = &mut self.surface else {
            return Ok(false);
        };
        let Some(mon) = &self.active_monitor else {
            return Ok(false);
        };

        let sw = surf.width as f32;
        let sh = surf.height as f32;
        let alpha = self.open_spring.value.clamp(0.0, 1.0);
        let cursor_px = self.hover_pos_px.unwrap_or([sw * 0.5, sh * 0.3]);
        let hover_dip = self
            .hover_pos_px
            .map(|[x, y]| [x / mon.scale_factor.max(0.5), y / mon.scale_factor.max(0.5)]);

        let panels = make_launcher_glass_panels(
            tokens,
            accent,
            sw,
            sh,
            mon.scale_factor,
            alpha,
            time_sec,
            cursor_px,
            self.results.len(),
            cfg.launcher.columns.max(3),
        );

        let dwrite = surf.device.dwrite_factory.clone();
        let d2d_factory = surf.device.d2d_factory.clone();
        let query = self.query.clone();
        let results = self.results.clone();
        let selected_idx = self.selected_idx;
        let tiles = cfg.launcher.tiles.clone();
        let cols = cfg.launcher.columns.max(3);
        let hits = &mut self.hits;
        hits.clear();

        surf.render_frame(&panels, |ctx, dip_w, dip_h| {
            draw_launcher_d2d(
                ctx,
                &dwrite,
                &d2d_factory,
                dip_w,
                dip_h,
                tokens,
                accent,
                hw,
                media,
                &query,
                &results,
                selected_idx,
                &tiles,
                cols,
                hover_dip,
                hits,
            );
        })?;

        Ok(anim)
    }

    /// Renders a Launcher preview offscreen on the real GPU pipeline for `--render-snapshot`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_snapshot(
        device: &RenderDevice,
        width_px: u32,
        height_px: u32,
        scale_factor: f32,
        cfg: &MiniGlassConfig,
        tokens: &ThemeTokens,
        accent: [f32; 4],
        hw: &HardwareSnapshot,
        media: &MediaSnapshot,
        sample_query: &str,
        backdrop_srv: Option<&ID3D11ShaderResourceView>,
    ) -> Result<Vec<u8>> {
        let apps = index_installed_apps();
        let results = if sample_query.is_empty() {
            Vec::new()
        } else {
            build_spotlight_results(sample_query, &apps)
        };
        let cols = cfg.launcher.columns.max(3);
        let panels = make_launcher_glass_panels(
            tokens,
            accent,
            width_px as f32,
            height_px as f32,
            scale_factor,
            1.0,
            0.0,
            [width_px as f32 * 0.5, height_px as f32 * 0.25],
            results.len(),
            cols,
        );
        let dwrite = device.dwrite_factory.clone();
        let d2d_factory = device.d2d_factory.clone();
        let mut hits = Vec::new();
        render_offscreen_glass_bgra(
            device,
            width_px,
            height_px,
            scale_factor,
            backdrop_srv,
            &panels,
            |ctx, dip_w, dip_h| {
                draw_launcher_d2d(
                    ctx,
                    &dwrite,
                    &d2d_factory,
                    dip_w,
                    dip_h,
                    tokens,
                    accent,
                    hw,
                    media,
                    sample_query,
                    &results,
                    0,
                    &cfg.launcher.tiles,
                    cols,
                    None,
                    &mut hits,
                );
            },
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn make_launcher_glass_panels(
    tokens: &ThemeTokens,
    accent: [f32; 4],
    sw: f32,
    sh: f32,
    scale_factor: f32,
    alpha: f32,
    time_sec: f32,
    cursor_px: [f32; 2],
    result_count: usize,
    cols: usize,
) -> Vec<GlassUniforms> {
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
        [0.0, 0.0, 0.0, 0.72 * alpha]
    } else if tokens.dark {
        [0.03, 0.05, 0.09, 0.44 * alpha]
    } else {
        [0.92, 0.95, 0.99, 0.36 * alpha]
    };
    backdrop_glass.refraction_strength = 0.0;
    backdrop_glass.chromatic_strength = 0.0;
    backdrop_glass.specular_color = [0.0; 4];

    let search_w_px = (680.0 * scale_factor).min(sw * 0.85);
    let search_h_px = 58.0 * scale_factor;
    let search_x_px = (sw - search_w_px) * 0.5;
    let search_y_px = sh * 0.13;

    let mut panels = vec![
        backdrop_glass,
        make_glass_uniforms_from_theme(
            tokens,
            accent,
            sw,
            sh,
            [search_x_px, search_y_px, search_w_px, search_h_px],
            20.0 * scale_factor,
            time_sec,
            0.35 * alpha,
            cursor_px,
        ),
    ];

    if result_count > 0 {
        let drop_h_px = ((result_count as f32 * 50.0 + 12.0) * scale_factor).min(sh * 0.55);
        panels.push(make_glass_uniforms_from_theme(
            tokens,
            accent,
            sw,
            sh,
            [
                search_x_px,
                search_y_px + search_h_px + 12.0 * scale_factor,
                search_w_px,
                drop_h_px,
            ],
            20.0 * scale_factor,
            time_sec,
            0.2,
            cursor_px,
        ));
    } else {
        // Real GPU Liquid Glass panels for the 3 Launchpad summary cards
        let grid_w_px = ((cols as f32 * 136.0) * scale_factor).min(sw * 0.86);
        let grid_x_px = (sw - grid_w_px) * 0.5;
        let grid_y_px = search_y_px + 92.0 * scale_factor;
        let gap_px = 14.0 * scale_factor;
        let card_w_px = (grid_w_px - gap_px * 2.0) / 3.0;
        let card_h_px = 88.0 * scale_factor;
        for idx in 0..3 {
            panels.push(make_glass_uniforms_from_theme(
                tokens,
                accent,
                sw,
                sh,
                [
                    grid_x_px + idx as f32 * (card_w_px + gap_px),
                    grid_y_px,
                    card_w_px,
                    card_h_px,
                ],
                18.0 * scale_factor,
                time_sec,
                0.08 * alpha,
                cursor_px,
            ));
        }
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
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    query: &str,
    results: &[SearchResult],
    selected_idx: usize,
    tiles: &[miniglass_core::config::LaunchpadTile],
    cols: usize,
    hover_dip: Option<[f32; 2]>,
    hits: &mut Vec<HitRect>,
) {
    hits.push(HitRect {
        rect: [0.0, 0.0, dip_w, dip_h],
        action: ClickTarget::BackgroundDismiss,
    });

    let bar_w = (680.0f32).min(dip_w * 0.85);
    let bar_x = (dip_w - bar_w) * 0.5;
    let bar_y = dip_h * 0.13;

    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let soft_fill = surface_fill(tokens, 0.08);
    let hover_border = hairline_color(tokens, 0.16);

    let search_label = if query.is_empty() {
        "Search apps, math (=2+2), web (? query), or commands"
    } else {
        query
    };
    draw_search_icon(ctx, d2d_factory, [bar_x + 17.0, bar_y + 16.0, 24.0, 24.0], accent);
    draw_text(
        ctx,
        dwrite,
        search_label,
        [bar_x + 50.0, bar_y + 17.5, bar_w - 72.0, 26.0],
        16.5,
        if query.is_empty() { 400 } else { 500 },
        if query.is_empty() { text_sec } else { text_pri },
        false,
        false,
    );

    if !results.is_empty() {
        let mut ry = bar_y + 78.0;
        for (i, res) in results.iter().enumerate() {
            let row_r = [bar_x + 10.0, ry, bar_w - 20.0, 46.0];
            let hovered = hover_dip.is_some_and(|[hx, hy]| {
                hx >= row_r[0]
                    && hx <= row_r[0] + row_r[2]
                    && hy >= row_r[1]
                    && hy <= row_r[1] + row_r[3]
            });
            if i == selected_idx || hovered {
                draw_glass_pill(
                    ctx,
                    row_r,
                    13.0,
                    [accent[0], accent[1], accent[2], if i == selected_idx { 0.24 } else { 0.13 }],
                    [0.0; 4],
                    0.0,
                );
            }
            draw_glass_pill(
                ctx,
                [row_r[0] + 10.0, row_r[1] + 12.0, 46.0, 22.0],
                7.0,
                soft_fill,
                [0.0; 4],
                0.0,
            );
            draw_text_centered(
                ctx,
                dwrite,
                &res.badge,
                [row_r[0] + 10.0, row_r[1] + 12.0, 46.0, 22.0],
                10.0,
                600,
                accent,
            );
            draw_text(
                ctx,
                dwrite,
                &res.title,
                [row_r[0] + 66.0, row_r[1] + 6.0, row_r[2] - 78.0, 20.0],
                14.0,
                600,
                text_pri,
                false,
                false,
            );
            draw_text(
                ctx,
                dwrite,
                &res.subtitle,
                [row_r[0] + 66.0, row_r[1] + 25.0, row_r[2] - 78.0, 16.0],
                11.5,
                400,
                text_sec,
                false,
                false,
            );
            hits.push(HitRect {
                rect: row_r,
                action: ClickTarget::ResultIndex(i),
            });
            ry += 50.0;
        }
    } else {
        let grid_w = (cols as f32 * 136.0).min(dip_w * 0.86);
        let grid_x = (dip_w - grid_w) * 0.5;
        let grid_y = bar_y + 92.0;

        let card_w = (grid_w - 28.0) / 3.0;
        let card_h = 88.0;

        // Card 1: Clock (GPU glass panel underneath)
        let c1 = [grid_x, grid_y, card_w, card_h];
        let time_str = local_time_hhmm();
        draw_text(ctx, dwrite, &time_str, [c1[0] + 18.0, c1[1] + 16.0, card_w - 36.0, 36.0], 28.0, 600, text_pri, false, false);
        draw_text(ctx, dwrite, "MiniGlass Launchpad", [c1[0] + 18.0, c1[1] + 54.0, card_w - 36.0, 18.0], 11.5, 400, text_sec, false, false);

        // Card 2: SMTC Media
        let c2 = [grid_x + card_w + 14.0, grid_y, card_w, card_h];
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
        draw_text(ctx, dwrite, m_title, [c2[0] + 18.0, c2[1] + 16.0, card_w - 36.0, 22.0], 14.0, 600, text_pri, false, false);
        draw_text(ctx, dwrite, m_artist, [c2[0] + 18.0, c2[1] + 38.0, card_w - 36.0, 18.0], 11.5, 400, text_sec, false, false);
        draw_progress_bar(ctx, [c2[0] + 18.0, c2[1] + 64.0, card_w - 36.0, 4.0], media.progress(), soft_fill, accent);

        // Card 3: System Stats
        let c3 = [grid_x + (card_w + 14.0) * 2.0, grid_y, card_w, card_h];
        draw_text(ctx, dwrite, &format!("CPU {:>2.0}%  ·  RAM {:>2.0}%", hw.cpu_percent, hw.ram_percent), [c3[0] + 18.0, c3[1] + 18.0, card_w - 36.0, 22.0], 13.5, 600, text_pri, false, false);
        let gpu_line = match (hw.gpu_percent, hw.gpu_temp_c) {
            (Some(g), Some(t)) => format!("NVIDIA GPU {:>2.0}%  ·  {}°C", g, t),
            _ => format!("RAM {:.1} / {:.1} GB", hw.ram_used_gb, hw.ram_total_gb),
        };
        draw_text(ctx, dwrite, &gpu_line, [c3[0] + 18.0, c3[1] + 44.0, card_w - 36.0, 20.0], 11.5, 400, text_sec, false, false);

        // Launchpad Tiles (borderless at rest, crisp squircle icon + label)
        let tiles_y = grid_y + card_h + 28.0;
        let tile_w = 114.0;
        let tile_h = 104.0;
        let gap = ((grid_w - cols as f32 * tile_w) / (cols.saturating_sub(1).max(1) as f32)).max(12.0);

        for (i, tile) in tiles.iter().enumerate() {
            let row = i / cols;
            let col = i % cols;
            let tx = grid_x + col as f32 * (tile_w + gap);
            let ty = tiles_y + row as f32 * (tile_h + 18.0);
            let tr = [tx, ty, tile_w, tile_h];
            let hovered = hover_dip.is_some_and(|[hx, hy]| {
                hx >= tr[0] && hx <= tr[0] + tr[2] && hy >= tr[1] && hy <= tr[1] + tr[3]
            });

            draw_glass_pill(
                ctx,
                tr,
                20.0,
                if hovered {
                    [accent[0], accent[1], accent[2], 0.18]
                } else {
                    surface_fill(tokens, 0.05)
                },
                if hovered { hover_border } else { [0.0; 4] },
                if hovered { 1.0 } else { 0.0 },
            );

            let icon_r = [tx + 33.0, ty + 16.0, 48.0, 48.0];
            draw_glass_pill(
                ctx,
                icon_r,
                14.0,
                [accent[0], accent[1], accent[2], 0.16],
                [0.0; 4],
                0.0,
            );
            match tile.action.as_str() {
                "widget:clock_calendar" => draw_timer_icon(ctx, d2d_factory, icon_r, accent),
                "widget:media_player" => draw_music_icon(ctx, d2d_factory, icon_r, accent),
                "widget:system_monitor" => draw_telemetry_icon(ctx, icon_r, accent),
                "miniglass://settings" => draw_brand_mark(ctx, icon_r, accent, tokens.specular),
                a if a.eq_ignore_ascii_case("explorer.exe") => {
                    draw_folder_icon(ctx, icon_r, accent);
                }
                a if a.eq_ignore_ascii_case("wt.exe") => {
                    draw_terminal_vector_icon(ctx, d2d_factory, icon_r, accent);
                }
                _ => match tile.tile_kind.as_str() {
                    "widget" => draw_widget_icon(ctx, icon_r, accent),
                    "command" => draw_gear_icon(ctx, d2d_factory, icon_r, text_pri),
                    "url" => draw_external_icon(ctx, d2d_factory, icon_r, accent),
                    _ => draw_app_icon_fallback(ctx, icon_r, text_pri),
                },
            }
            draw_text_centered(
                ctx,
                dwrite,
                &tile.label,
                [tx + 6.0, ty + 70.0, tile_w - 12.0, 24.0],
                12.5,
                500,
                text_pri,
            );
            hits.push(HitRect {
                rect: tr,
                action: ClickTarget::TileIndex(i),
            });
        }
    }
}

fn force_foreground(hwnd: windows::Win32::Foundation::HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.0.is_null() && fg != hwnd {
            let fg_tid = GetWindowThreadProcessId(fg, None);
            let cur_tid = GetCurrentThreadId();
            if fg_tid != 0 && fg_tid != cur_tid {
                let _ = AttachThreadInput(cur_tid, fg_tid, true);
                let _ = BringWindowToTop(hwnd);
                let _ = SetForegroundWindow(hwnd);
                let _ = AttachThreadInput(cur_tid, fg_tid, false);
                return;
            }
        }
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn local_time_hhmm() -> String {
    unsafe {
        let st = windows::Win32::System::SystemInformation::GetLocalTime();
        format!("{:02}:{:02}", st.wHour, st.wMinute)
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
