pub mod live_shaders;
pub mod packs;
pub mod progman;
pub mod video;

use anyhow::Result;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, IsWindowVisible, PostMessageW, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, WM_NULL,
};

use miniglass_core::config::WallpaperPackMode;
use miniglass_core::{
    extract_adaptive_palette, query_system_battery_status, AdaptivePalette, LiveShaderKind,
    MiniGlassConfig, MonitorInfo, ThemeId, WeatherSnapshot,
};
use miniglass_render::shaders::TransitionUniforms;
use miniglass_render::{
    ease_in_out_cubic, BlurScratch, CompositionSurface, RenderDevice, SharedBackdrop,
    WindowPlacement,
};

use live_shaders::{build_live_uniforms, should_pause_live_wallpaper, LiveShaderPipeline};
pub use packs::{
    ensure_starter_packs_installed, resolve_pack_folder, theme_pack_dir, ThemeSyncState,
};
use progman::{attach_to_desktop_layer, ensure_desktop_layer_attached};
use video::VideoWallpaperPlayer;

const LIVE_SHADER_FRAME_INTERVAL: Duration = Duration::from_millis(33);
const DYNAMIC_BLUR_INTERVAL: Duration = Duration::from_millis(250);
const POWER_POLL_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WallpaperActiveMode {
    StaticImage,
    LiveShader(LiveShaderKind),
    Video,
}

pub fn resolve_active_mode(
    video_valid: bool,
    live_shader: LiveShaderKind,
) -> WallpaperActiveMode {
    if video_valid {
        WallpaperActiveMode::Video
    } else if live_shader != LiveShaderKind::None {
        WallpaperActiveMode::LiveShader(live_shader)
    } else {
        WallpaperActiveMode::StaticImage
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceKey {
    pack_mode: WallpaperPackMode,
    effective_theme: ThemeId,
    custom_folder: String,
}

impl SourceKey {
    fn from_config(cfg: &MiniGlassConfig) -> Self {
        let effective_theme = match cfg.wallpaper.pack_mode {
            WallpaperPackMode::AutoMatchTheme => cfg.theme,
            WallpaperPackMode::ThemePack(id) => id,
            WallpaperPackMode::CustomFolder => cfg.theme,
        };
        let custom_folder = match cfg.wallpaper.pack_mode {
            WallpaperPackMode::CustomFolder => cfg.wallpaper.folder_path.clone(),
            _ => String::new(),
        };
        Self {
            pack_mode: cfg.wallpaper.pack_mode,
            effective_theme,
            custom_folder,
        }
    }
}

struct MonitorWallpaper {
    monitor: MonitorInfo,
    surface: CompositionSurface,
    old_srv: Option<ID3D11ShaderResourceView>,
    new_srv: Option<ID3D11ShaderResourceView>,
    old_aspect: f32,
    new_aspect: f32,
    blur_src_rt: Option<(
        ID3D11Texture2D,
        ID3D11RenderTargetView,
        ID3D11ShaderResourceView,
        u32,
        u32,
    )>,
    blur_scratch: Option<BlurScratch>,
    blurred_backdrop: Option<ID3D11ShaderResourceView>,
    last_blur_update: Option<Instant>,
    transition_progress: f32,
    needs_present: bool,
}

struct WallpaperLoadItem {
    monitor_id: String,
    path: PathBuf,
    compute_palette: bool,
}

struct WallpaperLoadBatch {
    generation: u64,
    wake_hwnd_raw: Option<isize>,
    items: Vec<WallpaperLoadItem>,
}

struct DecodedWallpaperAsset {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
    palette: Option<AdaptivePalette>,
}

struct WallpaperLoadBatchResult {
    generation: u64,
    decoded: HashMap<PathBuf, DecodedWallpaperAsset>,
    assignments: Vec<(String, PathBuf)>,
}

fn decode_wallpaper_file(path: &Path, compute_palette: bool) -> Result<DecodedWallpaperAsset> {
    const MAX_WALLPAPER_DIM: u32 = 16_384;
    const MAX_WALLPAPER_ALLOC_BYTES: u64 = 512 * 1024 * 1024;

    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_WALLPAPER_DIM);
    limits.max_image_height = Some(MAX_WALLPAPER_DIM);
    limits.max_alloc = Some(MAX_WALLPAPER_ALLOC_BYTES);
    reader.limits(limits);

    let img = reader.decode()?.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 || w > MAX_WALLPAPER_DIM || h > MAX_WALLPAPER_DIM {
        anyhow::bail!("unsupported wallpaper dimensions {}x{}", w, h);
    }
    let byte_len = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("wallpaper buffer size overflow for {}x{}", w, h))?;

    let palette = if compute_palette {
        Some(extract_adaptive_palette(img.as_raw(), w, h))
    } else {
        None
    };

    let mut bgra = vec![0u8; byte_len];
    for (src, dst) in img
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(bgra.as_chunks_mut::<4>().0.iter_mut())
    {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
        dst[3] = 255;
    }
    Ok(DecodedWallpaperAsset {
        width: w,
        height: h,
        bgra,
        palette,
    })
}

fn spawn_wallpaper_loader() -> (
    mpsc::Sender<WallpaperLoadBatch>,
    mpsc::Receiver<WallpaperLoadBatchResult>,
) {
    let (req_tx, req_rx) = mpsc::channel::<WallpaperLoadBatch>();
    let (res_tx, res_rx) = mpsc::channel::<WallpaperLoadBatchResult>();
    let _ = std::thread::Builder::new()
        .name("miniglass-wallpaper-loader".to_string())
        .spawn(move || {
            while let Ok(mut batch) = req_rx.recv() {
                // Skip superseded batches if the user cycled through wallpapers rapidly.
                while let Ok(newer) = req_rx.try_recv() {
                    batch = newer;
                }

                let mut want_palette: HashMap<PathBuf, bool> = HashMap::new();
                let mut assignments = Vec::with_capacity(batch.items.len());
                for item in &batch.items {
                    want_palette
                        .entry(item.path.clone())
                        .and_modify(|p| *p |= item.compute_palette)
                        .or_insert(item.compute_palette);
                    assignments.push((item.monitor_id.clone(), item.path.clone()));
                }

                let mut decoded = HashMap::new();
                for (path, compute_palette) in want_palette {
                    match decode_wallpaper_file(&path, compute_palette) {
                        Ok(asset) => {
                            decoded.insert(path, asset);
                        }
                        Err(err) => {
                            tracing::warn!(
                                "failed to decode wallpaper '{}': {err:?}",
                                path.display()
                            );
                        }
                    }
                }

                let wake_hwnd = batch.wake_hwnd_raw;
                if res_tx
                    .send(WallpaperLoadBatchResult {
                        generation: batch.generation,
                        decoded,
                        assignments,
                    })
                    .is_err()
                {
                    break;
                }
                if let Some(raw) = wake_hwnd {
                    unsafe {
                        let _ = PostMessageW(HWND(raw as *mut _), WM_NULL, WPARAM(0), LPARAM(0));
                    }
                }
            }
        });
    (req_tx, res_rx)
}

pub struct WallpaperController {
    device: Arc<RenderDevice>,
    surfaces: Vec<MonitorWallpaper>,
    image_paths: Vec<PathBuf>,
    play_order: Vec<usize>,
    order_cursor: usize,
    current_index: usize,
    elapsed_since_rotate: f32,
    last_source: Option<SourceKey>,
    last_shuffle: bool,
    last_sync_across_monitors: bool,
    last_excluded: Vec<String>,
    sync_state: Arc<Mutex<ThemeSyncState>>,
    sync_refresh_flag: Arc<AtomicBool>,
    backdrop_invalidated: bool,
    live_backdrops_updated: bool,
    load_tx: mpsc::Sender<WallpaperLoadBatch>,
    load_rx: mpsc::Receiver<WallpaperLoadBatchResult>,
    pending_generation: u64,
    live_pipeline: Option<LiveShaderPipeline>,
    live_time: f32,
    last_live_render: Option<Instant>,
    video_player: Option<VideoWallpaperPlayer>,
    last_video_path: Option<PathBuf>,
    active_mode: WallpaperActiveMode,
    weather: WeatherSnapshot,
    accent_color: Option<[f32; 4]>,
    cursor_override: Option<[i32; 2]>,
    battery_override: Option<(bool, bool)>,
    last_power_poll: Option<Instant>,
    cached_on_battery: bool,
    cached_battery_saver: bool,
    pub current_palette: AdaptivePalette,
}

impl WallpaperController {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        ensure_starter_packs_installed();
        let (load_tx, load_rx) = spawn_wallpaper_loader();
        Self {
            device,
            surfaces: Vec::new(),
            image_paths: Vec::new(),
            play_order: Vec::new(),
            order_cursor: 0,
            current_index: 0,
            elapsed_since_rotate: 0.0,
            last_source: None,
            last_shuffle: true,
            last_sync_across_monitors: true,
            last_excluded: Vec::new(),
            sync_state: Arc::new(Mutex::new(ThemeSyncState::Idle)),
            sync_refresh_flag: Arc::new(AtomicBool::new(false)),
            backdrop_invalidated: false,
            live_backdrops_updated: false,
            load_tx,
            load_rx,
            pending_generation: 0,
            live_pipeline: None,
            live_time: 0.0,
            last_live_render: None,
            video_player: None,
            last_video_path: None,
            active_mode: WallpaperActiveMode::StaticImage,
            weather: WeatherSnapshot::default(),
            accent_color: None,
            cursor_override: None,
            battery_override: None,
            last_power_poll: None,
            cached_on_battery: false,
            cached_battery_saver: false,
            current_palette: AdaptivePalette::default(),
        }
    }

    fn clear_surfaces_and_refresh_desktop(&mut self) {
        if self.surfaces.is_empty() {
            return;
        }
        for mw in &self.surfaces {
            progman::detach_from_desktop_layer(mw.surface.hwnd);
        }
        self.surfaces.clear();
        progman::refresh_desktop_after_detach();
    }

    pub fn replace_device(&mut self, device: Arc<RenderDevice>) {
        self.device = device;
        self.surfaces.clear();
        self.live_pipeline = None;
        self.last_live_render = None;
        if let Some(player) = &mut self.video_player {
            player.reset_gpu_resources();
        }
        self.backdrop_invalidated = true;
        self.live_backdrops_updated = false;
    }

    pub fn set_weather(&mut self, weather: &WeatherSnapshot) {
        self.weather = weather.clone();
    }

    pub fn set_accent(&mut self, accent: [f32; 4]) {
        self.accent_color = Some(accent);
    }

    pub fn set_battery_state(&mut self, on_battery: bool, battery_saver: bool) {
        self.battery_override = Some((on_battery, battery_saver));
        self.cached_on_battery = on_battery;
        self.cached_battery_saver = battery_saver;
    }

    pub fn set_cursor_pos(&mut self, screen_x: i32, screen_y: i32) {
        self.cursor_override = Some([screen_x, screen_y]);
    }

    pub fn active_mode(&self) -> WallpaperActiveMode {
        self.active_mode
    }

    pub fn take_backdrop_invalidated(&mut self) -> bool {
        std::mem::replace(&mut self.backdrop_invalidated, false)
    }

    pub fn take_live_backdrops_updated(&mut self) -> bool {
        std::mem::replace(&mut self.live_backdrops_updated, false)
    }

    pub fn monitor_backdrops(&self) -> Vec<(MonitorInfo, SharedBackdrop)> {
        self.surfaces
            .iter()
            .filter_map(|mw| {
                let srv = mw.blurred_backdrop.as_ref()?.clone();
                Some((
                    mw.monitor.clone(),
                    SharedBackdrop {
                        srv,
                        origin_x: mw.monitor.x,
                        origin_y: mw.monitor.y,
                        width: mw.monitor.width,
                        height: mw.monitor.height,
                    },
                ))
            })
            .collect()
    }

    pub fn scan_folder(folder: &str) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let p = Path::new(folder);
        if !p.is_dir() {
            return out;
        }
        if let Ok(entries) = fs::read_dir(p) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() {
                    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                        if matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "png" | "jpg" | "jpeg" | "bmp" | "webp"
                        ) {
                            out.push(path);
                        }
                    }
                }
            }
        }
        out.sort();
        out
    }

    /// Returns the sorted list of wallpapers in the active theme pack or folder.
    pub fn list_pack_wallpapers(&self) -> &[PathBuf] {
        &self.image_paths
    }

    pub fn current_wallpaper_index(&self) -> usize {
        self.current_index
    }

    pub fn current_wallpaper_path(&self) -> Option<&Path> {
        self.image_paths.get(self.current_index).map(PathBuf::as_path)
    }

    /// Triggers a non-blocking background sync of curated online wallpapers for `theme`
    /// into `%APPDATA%\MiniGlass\wallpapers\packs\<theme>\`, keeping starter packs intact
    /// if offline.
    pub fn sync_theme_pack(&mut self, theme: ThemeId) {
        packs::spawn_online_theme_pack_sync(
            theme,
            self.sync_state.clone(),
            self.sync_refresh_flag.clone(),
        );
    }

    pub fn sync_status(&self) -> ThemeSyncState {
        self.sync_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn sync_monitors(&mut self, cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Result<()> {
        if !cfg.wallpaper.enabled {
            self.clear_surfaces_and_refresh_desktop();
            return Ok(());
        }

        let source_changed = self.refresh_source_if_needed(cfg);
        let shuffle_changed = self.refresh_shuffle_if_needed(cfg);
        let excluded_changed = self.refresh_exclusions_if_needed(cfg);
        let sync_mode_changed =
            self.last_sync_across_monitors != cfg.wallpaper.sync_across_monitors;
        self.last_sync_across_monitors = cfg.wallpaper.sync_across_monitors;

        if cfg.wallpaper.online_sync_enabled && source_changed {
            let active_theme = match cfg.wallpaper.pack_mode {
                WallpaperPackMode::ThemePack(id) => id,
                _ => cfg.theme,
            };
            self.sync_theme_pack(active_theme);
        }

        let layout_changed = self.surfaces.len() != monitors.len()
            || self.surfaces.iter().zip(monitors.iter()).any(|(s, m)| {
                s.monitor.id != m.id
                    || s.monitor.x != m.x
                    || s.monitor.y != m.y
                    || s.monitor.width != m.width
                    || s.monitor.height != m.height
            });

        if layout_changed {
            self.surfaces.clear();
        }

        if self.surfaces.is_empty() && !monitors.is_empty() {
            let (vx, vy) = unsafe {
                (
                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                )
            };
            for m in monitors {
                let mut surf = CompositionSurface::new(
                    self.device.clone(),
                    "MiniGlassWallpaperWindow",
                    &format!("MiniGlass Wallpaper {}", m.id),
                    WindowPlacement {
                        x: m.x,
                        y: m.y,
                        width: m.width,
                        height: m.height,
                        topmost: false,
                        click_through: true,
                        no_activate: true,
                    },
                    m.scale_factor,
                    None,
                )?;
                if attach_to_desktop_layer(surf.hwnd) {
                    // When parented to desktop WorkerW/Progman, coordinates are relative
                    // to the virtual screen top-left rather than global desktop origin.
                    let _ = surf.set_bounds(m.x - vx, m.y - vy, m.width, m.height, m.scale_factor);
                }
                surf.send_to_bottom();
                surf.show();

                self.surfaces.push(MonitorWallpaper {
                    monitor: m.clone(),
                    surface: surf,
                    old_srv: None,
                    new_srv: None,
                    old_aspect: 16.0 / 9.0,
                    new_aspect: 16.0 / 9.0,
                    blur_src_rt: None,
                    blur_scratch: None,
                    blurred_backdrop: None,
                    last_blur_update: None,
                    transition_progress: 1.0,
                    needs_present: false,
                });
            }
            if !self.image_paths.is_empty() {
                let _ = self.apply_current_wallpaper();
            }
        } else {
            for mw in &self.surfaces {
                if ensure_desktop_layer_attached(mw.surface.hwnd) {
                    mw.surface.send_to_bottom();
                }
            }
            if (source_changed || shuffle_changed || excluded_changed || sync_mode_changed)
                && !self.image_paths.is_empty()
            {
                let _ = self.apply_current_wallpaper();
            }
        }
        Ok(())
    }

    pub fn next_wallpaper(&mut self) {
        if self.image_paths.is_empty() || self.play_order.is_empty() {
            return;
        }
        self.order_cursor = (self.order_cursor + 1) % self.play_order.len();
        self.current_index = self.play_order[self.order_cursor];
        self.elapsed_since_rotate = 0.0;
        let _ = self.apply_current_wallpaper();
    }

    pub fn prev_wallpaper(&mut self) {
        if self.image_paths.is_empty() || self.play_order.is_empty() {
            return;
        }
        self.order_cursor = (self.order_cursor + self.play_order.len() - 1) % self.play_order.len();
        self.current_index = self.play_order[self.order_cursor];
        self.elapsed_since_rotate = 0.0;
        let _ = self.apply_current_wallpaper();
    }

    pub fn select_wallpaper(&mut self, index: usize) -> bool {
        if index >= self.image_paths.len() {
            return false;
        }
        self.current_index = index;
        if let Some(pos) = self.play_order.iter().position(|&idx| idx == index) {
            self.order_cursor = pos;
        } else {
            self.play_order = build_play_order(
                &self.image_paths,
                &self.last_excluded,
                self.last_shuffle,
                Some(index),
            );
            self.order_cursor = 0;
        }
        self.elapsed_since_rotate = 0.0;
        let _ = self.apply_current_wallpaper();
        true
    }

    fn refresh_source_if_needed(&mut self, cfg: &MiniGlassConfig) -> bool {
        let key = SourceKey::from_config(cfg);
        if self.last_source.as_ref() == Some(&key) {
            return false;
        }
        self.last_source = Some(key);
        let folder = resolve_pack_folder(cfg);
        self.image_paths = Self::scan_folder(&folder.to_string_lossy());
        self.last_shuffle = cfg.wallpaper.shuffle;
        self.last_excluded = cfg.wallpaper.excluded_wallpapers.clone();
        let pinned_idx = if cfg.wallpaper.rotation_paused {
            cfg.wallpaper.pinned_wallpaper.as_deref().and_then(|pin| {
                self.image_paths
                    .iter()
                    .position(|p| miniglass_core::WallpaperConfig::wallpaper_key(p) == pin)
            })
        } else {
            None
        };
        self.play_order = build_play_order(
            &self.image_paths,
            &cfg.wallpaper.excluded_wallpapers,
            cfg.wallpaper.shuffle,
            pinned_idx,
        );
        self.order_cursor = 0;
        self.current_index = self.play_order.first().copied().unwrap_or(0);
        self.elapsed_since_rotate = 0.0;
        true
    }

    fn refresh_shuffle_if_needed(&mut self, cfg: &MiniGlassConfig) -> bool {
        let shuffle = cfg.wallpaper.shuffle;
        if self.last_shuffle == shuffle {
            return false;
        }
        self.last_shuffle = shuffle;
        self.play_order = build_play_order(
            &self.image_paths,
            &cfg.wallpaper.excluded_wallpapers,
            shuffle,
            Some(self.current_index),
        );
        self.order_cursor = 0;
        false
    }

    fn refresh_exclusions_if_needed(&mut self, cfg: &MiniGlassConfig) -> bool {
        if self.last_excluded == cfg.wallpaper.excluded_wallpapers {
            return false;
        }
        self.last_excluded = cfg.wallpaper.excluded_wallpapers.clone();
        let current_excluded = self
            .image_paths
            .get(self.current_index)
            .is_some_and(|p| cfg.wallpaper.is_wallpaper_excluded(p));
        let preferred = if current_excluded {
            None
        } else {
            Some(self.current_index)
        };
        self.play_order = build_play_order(
            &self.image_paths,
            &cfg.wallpaper.excluded_wallpapers,
            cfg.wallpaper.shuffle,
            preferred,
        );
        self.order_cursor = 0;
        let next_idx = self.play_order.first().copied().unwrap_or(0);
        if current_excluded && next_idx != self.current_index {
            self.current_index = next_idx;
            self.elapsed_since_rotate = 0.0;
            true
        } else {
            false
        }
    }

    fn rescan_preserving_current(&mut self, cfg: &MiniGlassConfig) {
        let current_path = self.current_wallpaper_path().map(Path::to_path_buf);
        let folder = resolve_pack_folder(cfg);
        self.image_paths = Self::scan_folder(&folder.to_string_lossy());
        self.last_excluded = cfg.wallpaper.excluded_wallpapers.clone();
        let preferred_idx = current_path
            .as_ref()
            .filter(|p| !cfg.wallpaper.is_wallpaper_excluded(p))
            .and_then(|p| self.image_paths.iter().position(|x| x == p));
        self.play_order = build_play_order(
            &self.image_paths,
            &cfg.wallpaper.excluded_wallpapers,
            cfg.wallpaper.shuffle,
            preferred_idx,
        );
        self.order_cursor = 0;
        self.current_index = self.play_order.first().copied().unwrap_or(0);
    }

    fn apply_current_wallpaper(&mut self) -> Result<()> {
        if self.image_paths.is_empty() || self.surfaces.is_empty() {
            return Ok(());
        }

        self.pending_generation = self.pending_generation.wrapping_add(1);
        let per_monitor = !self.last_sync_across_monitors && self.image_paths.len() > 1;
        let mut items = Vec::with_capacity(self.surfaces.len());

        for (m_idx, mw) in self.surfaces.iter().enumerate() {
            let img_idx = if per_monitor && !self.play_order.is_empty() {
                let slot = (self.order_cursor + m_idx) % self.play_order.len();
                self.play_order[slot]
            } else {
                self.current_index
            };
            let Some(path) = self.image_paths.get(img_idx) else {
                continue;
            };
            items.push(WallpaperLoadItem {
                monitor_id: mw.monitor.id.clone(),
                path: path.clone(),
                compute_palette: m_idx == 0,
            });
        }

        if !items.is_empty() {
            let wake_hwnd_raw = self.surfaces.first().map(|mw| mw.surface.hwnd.0 as isize);
            let _ = self.load_tx.send(WallpaperLoadBatch {
                generation: self.pending_generation,
                wake_hwnd_raw,
                items,
            });
        }
        Ok(())
    }

    pub fn poll_loaded_wallpapers(&mut self) -> bool {
        let mut latest_batch: Option<WallpaperLoadBatchResult> = None;
        while let Ok(res) = self.load_rx.try_recv() {
            if res.generation == self.pending_generation {
                latest_batch = Some(res);
            }
        }
        let Some(res) = latest_batch else {
            return false;
        };

        let mut uploaded: HashMap<PathBuf, (ID3D11ShaderResourceView, f32)> = HashMap::new();
        for (path, asset) in res.decoded {
            if let Some(pal) = asset.palette {
                self.current_palette = pal;
            }
            let srv = unsafe {
                RenderDevice::create_srv_from_bgra(
                    &self.device.d3d_device,
                    asset.width,
                    asset.height,
                    &asset.bgra,
                )
            };
            if let Ok(srv) = srv {
                let tex_aspect = asset.width as f32 / asset.height.max(1) as f32;
                uploaded.insert(path, (srv, tex_aspect));
            }
        }

        let mut applied_any = false;
        for (monitor_id, path) in res.assignments {
            let Some((srv, tex_aspect)) = uploaded.get(&path) else {
                continue;
            };
            let Some(mw) = self.surfaces.iter_mut().find(|m| m.monitor.id == monitor_id) else {
                continue;
            };
            if let Some(prev) = mw.new_srv.take() {
                mw.old_srv = Some(prev);
                mw.old_aspect = mw.new_aspect;
                mw.new_srv = Some(srv.clone());
                mw.new_aspect = *tex_aspect;
                mw.transition_progress = 0.0;
                mw.needs_present = true;
                mw.last_blur_update = None;
            } else {
                // First presentation: display immediately without crossfading from itself.
                mw.old_srv = Some(srv.clone());
                mw.old_aspect = *tex_aspect;
                mw.new_srv = Some(srv.clone());
                mw.new_aspect = *tex_aspect;
                mw.transition_progress = 1.0;
                mw.needs_present = true;
                mw.last_blur_update = None;
            }
            applied_any = true;
        }

        applied_any
    }

    pub fn poll_pending_loads(&mut self) -> bool {
        self.poll_loaded_wallpapers()
    }

    pub fn tick_idle_rotation(
        &mut self,
        cfg: &MiniGlassConfig,
        dt: f32,
        fullscreen_active: bool,
    ) -> bool {
        if !cfg.wallpaper.enabled
            || cfg.wallpaper.rotation_paused
            || self.surfaces.is_empty()
            || self.active_mode != WallpaperActiveMode::StaticImage
            || self.play_order.len() <= 1
            || (cfg.wallpaper.pause_in_fullscreen && fullscreen_active)
        {
            return false;
        }
        let interval_sec = cfg.wallpaper.effective_rotate_interval_seconds() as f32;
        self.elapsed_since_rotate += dt.max(0.0);
        if self.elapsed_since_rotate >= interval_sec {
            self.next_wallpaper();
            return true;
        }
        false
    }

    fn sync_video_player(&mut self, cfg: &MiniGlassConfig) {
        let configured = cfg
            .wallpaper
            .video_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        if configured != self.last_video_path {
            self.last_video_path = configured.clone();
            self.video_player = configured.map(VideoWallpaperPlayer::open);
        }
    }

    fn refresh_battery_state(&mut self) -> (bool, bool) {
        if let Some(pair) = self.battery_override {
            return pair;
        }
        let should_poll = self
            .last_power_poll
            .is_none_or(|t| t.elapsed() >= POWER_POLL_INTERVAL);
        if should_poll {
            let status = query_system_battery_status();
            self.cached_on_battery = status.has_battery && !status.ac_online;
            self.cached_battery_saver = status.battery_saver;
            self.last_power_poll = Some(Instant::now());
        }
        (self.cached_on_battery, self.cached_battery_saver)
    }

    fn resolve_cursor_screen_pos(&self) -> Option<[i32; 2]> {
        if let Some(pos) = self.cursor_override {
            return Some(pos);
        }
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt).is_ok() } {
            Some([pt.x, pt.y])
        } else {
            None
        }
    }

    fn effective_accent(&self) -> [f32; 4] {
        self.accent_color
            .unwrap_or_else(|| self.current_palette.accent.to_array())
    }

    fn render_video_surfaces(
        &mut self,
        video_srv: &ID3D11ShaderResourceView,
        video_aspect: f32,
        force_blur: bool,
    ) {
        for mw in &mut self.surfaces {
            if mw.surface.width == 0 || mw.surface.height == 0 {
                continue;
            }
            if !unsafe { IsWindowVisible(mw.surface.hwnd).as_bool() } {
                continue;
            }
            let Some(rtv) = mw.surface.rtv.as_ref() else {
                continue;
            };
            mw.needs_present = false;

            let w = mw.surface.width as f32;
            let h = mw.surface.height as f32;
            let uni = TransitionUniforms {
                resolution: [w, h],
                origin_uv: [0.5, 0.5],
                progress: 1.0,
                mode: 0,
                aspect: w / h.max(1.0),
                dither_amp: 1.0 / 255.0,
                old_tex_aspect: video_aspect,
                new_tex_aspect: video_aspect,
                _pad: [0.0, 0.0],
            };

            let _guard = self.device.lock.lock();
            unsafe {
                let ctx = &self.device.d3d_context;
                let vp = windows::Win32::Graphics::Direct3D11::D3D11_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: w,
                    Height: h,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                };
                self.device
                    .update_constant_buffer(&self.device.shaders.transition_cb, &uni);
                ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
                ctx.RSSetViewports(Some(&[vp]));
                ctx.IASetPrimitiveTopology(
                    windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                );
                ctx.VSSetShader(&self.device.shaders.transition_vs, None);
                ctx.PSSetShader(&self.device.shaders.transition_ps, None);
                ctx.PSSetConstantBuffers(
                    0,
                    Some(&[Some(self.device.shaders.transition_cb.clone())]),
                );
                ctx.PSSetSamplers(
                    0,
                    Some(&[Some(self.device.shaders.linear_clamp.clone())]),
                );
                ctx.PSSetShaderResources(
                    0,
                    Some(&[Some(video_srv.clone()), Some(video_srv.clone())]),
                );
                ctx.Draw(3, 0);
                ctx.PSSetShaderResources(0, Some(&[None, None]));
                ctx.OMSetRenderTargets(None, None);

                let hr = mw
                    .surface
                    .swapchain
                    .Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0));
                if miniglass_render::is_device_lost_hresult(hr.0) {
                    self.device.note_device_lost();
                    break;
                }

                let should_update_blur = force_blur
                    || mw.blurred_backdrop.is_none()
                    || mw
                        .last_blur_update
                        .is_none_or(|t| t.elapsed() >= DYNAMIC_BLUR_INTERVAL);
                if should_update_blur {
                    let qw = (mw.surface.width / 4).max(64);
                    let qh = (mw.surface.height / 4).max(64);
                    let need_new_rt = mw
                        .blur_src_rt
                        .as_ref()
                        .is_none_or(|(_, _, _, rw, rh)| *rw != qw || *rh != qh);
                    if need_new_rt {
                        mw.blur_src_rt = self
                            .device
                            .create_rt_pair(qw, qh)
                            .ok()
                            .map(|(t, r, s)| (t, r, s, qw, qh));
                    }
                    if let Some((_, q_rtv, q_srv, _, _)) = &mw.blur_src_rt {
                        let mut uni_q = uni;
                        uni_q.resolution = [qw as f32, qh as f32];
                        let qvp = windows::Win32::Graphics::Direct3D11::D3D11_VIEWPORT {
                            TopLeftX: 0.0,
                            TopLeftY: 0.0,
                            Width: qw as f32,
                            Height: qh as f32,
                            MinDepth: 0.0,
                            MaxDepth: 1.0,
                        };
                        self.device
                            .update_constant_buffer(&self.device.shaders.transition_cb, &uni_q);
                        ctx.OMSetRenderTargets(Some(&[Some(q_rtv.clone())]), None);
                        ctx.RSSetViewports(Some(&[qvp]));
                        ctx.PSSetShaderResources(
                            0,
                            Some(&[Some(video_srv.clone()), Some(video_srv.clone())]),
                        );
                        ctx.Draw(3, 0);
                        ctx.PSSetShaderResources(0, Some(&[None, None]));
                        ctx.OMSetRenderTargets(None, None);
                        if let Ok(blurred) = self.device.blur_backdrop_into(
                            q_srv,
                            qw,
                            qh,
                            1,
                            &mut mw.blur_scratch,
                        ) {
                            mw.blurred_backdrop = Some(blurred);
                            mw.last_blur_update = Some(Instant::now());
                            self.live_backdrops_updated = true;
                        }
                    }
                }
            }
        }
    }

    fn render_live_shader_surfaces(
        &mut self,
        cfg: &MiniGlassConfig,
        kind: LiveShaderKind,
        force_blur: bool,
    ) -> bool {
        if self.live_pipeline.is_none() {
            match LiveShaderPipeline::new(&self.device.d3d_device) {
                Ok(p) => self.live_pipeline = Some(p),
                Err(err) => {
                    tracing::warn!("failed to compile live wallpaper shaders: {err:?}");
                    return false;
                }
            }
        }
        let Some(pipeline) = self.live_pipeline.as_ref() else {
            return false;
        };

        let cursor_screen = self.resolve_cursor_screen_pos();
        let accent = self.effective_accent();
        let live_time = self.live_time;
        let weather = &self.weather;

        for mw in &mut self.surfaces {
            if mw.surface.width == 0 || mw.surface.height == 0 {
                continue;
            }
            if !unsafe { IsWindowVisible(mw.surface.hwnd).as_bool() } {
                continue;
            }
            let Some(rtv) = mw.surface.rtv.as_ref() else {
                continue;
            };
            mw.needs_present = false;

            let cursor_uv = cursor_screen
                .map(|[cx, cy]| {
                    let u = (cx - mw.monitor.x) as f32 / mw.monitor.width.max(1) as f32;
                    let v = (cy - mw.monitor.y) as f32 / mw.monitor.height.max(1) as f32;
                    [u.clamp(0.0, 1.0), v.clamp(0.0, 1.0)]
                })
                .unwrap_or([0.5, 0.5]);

            let uni = build_live_uniforms(
                kind,
                mw.surface.width,
                mw.surface.height,
                cursor_uv,
                live_time,
                cfg.theme,
                accent,
                weather,
            );

            let _guard = self.device.lock.lock();
            unsafe {
                pipeline.render_locked(
                    &self.device,
                    rtv,
                    mw.surface.width,
                    mw.surface.height,
                    &uni,
                );
                let hr = mw
                    .surface
                    .swapchain
                    .Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0));
                if miniglass_render::is_device_lost_hresult(hr.0) {
                    self.device.note_device_lost();
                    break;
                }

                let should_update_blur = force_blur
                    || mw.blurred_backdrop.is_none()
                    || mw
                        .last_blur_update
                        .is_none_or(|t| t.elapsed() >= DYNAMIC_BLUR_INTERVAL);
                if should_update_blur {
                    let qw = (mw.surface.width / 4).max(64);
                    let qh = (mw.surface.height / 4).max(64);
                    let need_new_rt = mw
                        .blur_src_rt
                        .as_ref()
                        .is_none_or(|(_, _, _, rw, rh)| *rw != qw || *rh != qh);
                    if need_new_rt {
                        mw.blur_src_rt = self
                            .device
                            .create_rt_pair(qw, qh)
                            .ok()
                            .map(|(t, r, s)| (t, r, s, qw, qh));
                    }
                    if let Some((_, q_rtv, q_srv, _, _)) = &mw.blur_src_rt {
                        let mut uni_q = uni;
                        uni_q.resolution = [qw as f32, qh as f32];
                        pipeline.render_locked(&self.device, q_rtv, qw, qh, &uni_q);
                        if let Ok(blurred) = self.device.blur_backdrop_into(
                            q_srv,
                            qw,
                            qh,
                            1,
                            &mut mw.blur_scratch,
                        ) {
                            mw.blurred_backdrop = Some(blurred);
                            mw.last_blur_update = Some(Instant::now());
                            self.live_backdrops_updated = true;
                        }
                    }
                }
            }
        }
        true
    }

    pub fn update_and_render(
        &mut self,
        cfg: &MiniGlassConfig,
        dt: f32,
        fullscreen_active: bool,
    ) -> Result<bool> {
        self.poll_loaded_wallpapers();
        if !cfg.wallpaper.enabled {
            if !self.surfaces.is_empty() {
                self.clear_surfaces_and_refresh_desktop();
                self.backdrop_invalidated = true;
            }
            if let Some(player) = &self.video_player {
                player.set_paused(true);
            }
            return Ok(false);
        }

        if self.sync_refresh_flag.swap(false, Ordering::AcqRel) {
            self.rescan_preserving_current(cfg);
        }

        let source_changed = self.refresh_source_if_needed(cfg);
        let shuffle_changed = self.refresh_shuffle_if_needed(cfg);
        let excluded_changed = self.refresh_exclusions_if_needed(cfg);
        let sync_mode_changed =
            self.last_sync_across_monitors != cfg.wallpaper.sync_across_monitors;
        self.last_sync_across_monitors = cfg.wallpaper.sync_across_monitors;

        // Sync video decoder and enforce strict priority:
        // valid video_path > live_shader != None > static image with transitions.
        self.sync_video_player(cfg);
        let (on_battery, battery_saver) = self.refresh_battery_state();
        let any_surface_visible = self.surfaces.iter().any(|mw| {
            mw.surface.width > 0
                && mw.surface.height > 0
                && unsafe { IsWindowVisible(mw.surface.hwnd).as_bool() }
        });
        let dynamic_paused = should_pause_live_wallpaper(
            cfg.wallpaper.pause_in_fullscreen,
            fullscreen_active,
            battery_saver,
            on_battery,
        ) || !any_surface_visible;

        let mut video_valid = self.video_player.as_ref().is_some_and(|p| !p.is_failed());
        let mut uploaded_video_frame = false;
        if video_valid {
            if let Some(player) = &mut self.video_player {
                player.set_paused(dynamic_paused);
                if !dynamic_paused {
                    match player.poll_upload(&self.device) {
                        Ok(uploaded) => uploaded_video_frame = uploaded,
                        Err(err) => {
                            tracing::warn!("video wallpaper texture upload error: {err:?}");
                        }
                    }
                }
                if player.is_failed() {
                    video_valid = false;
                }
            }
        } else if let Some(player) = &self.video_player {
            player.set_paused(true);
        }

        let target_mode = resolve_active_mode(video_valid, cfg.wallpaper.live_shader);
        let mode_changed = target_mode != self.active_mode;
        self.active_mode = target_mode;

        if self.surfaces.is_empty() {
            return Ok(false);
        }

        if target_mode == WallpaperActiveMode::Video {
            let any_needs_present = self.surfaces.iter().any(|mw| mw.needs_present);
            let video_srv = self
                .video_player
                .as_ref()
                .and_then(|p| p.current_srv());
            if let Some((srv, aspect)) = video_srv {
                if uploaded_video_frame || mode_changed || any_needs_present {
                    self.render_video_surfaces(&srv, aspect, mode_changed);
                    if mode_changed {
                        self.backdrop_invalidated = true;
                    }
                }
            }
            return Ok(!dynamic_paused);
        }

        if let WallpaperActiveMode::LiveShader(kind) = target_mode {
            if let Some(player) = &self.video_player {
                player.set_paused(true);
            }
            let any_needs_present = self.surfaces.iter().any(|mw| mw.needs_present);
            if dynamic_paused && !mode_changed && !any_needs_present {
                return Ok(false);
            }
            let due = mode_changed
                || any_needs_present
                || self
                    .last_live_render
                    .is_none_or(|t| t.elapsed() >= LIVE_SHADER_FRAME_INTERVAL);
            if due {
                if !dynamic_paused {
                    self.live_time = (self.live_time + dt.clamp(0.0, 0.1)) % 36_000.0;
                }
                if self.render_live_shader_surfaces(cfg, kind, mode_changed) {
                    self.last_live_render = Some(Instant::now());
                    if mode_changed {
                        self.backdrop_invalidated = true;
                    }
                    return Ok(!dynamic_paused);
                }
                // Non-fatal fallback to static image if live shader compilation failed.
                self.active_mode = WallpaperActiveMode::StaticImage;
            } else {
                return Ok(!dynamic_paused);
            }
        }

        // Static image mode with transitions
        if mode_changed {
            for mw in &mut self.surfaces {
                mw.needs_present = true;
            }
            if self.surfaces.iter().any(|mw| mw.new_srv.is_none()) && !self.image_paths.is_empty()
            {
                let _ = self.apply_current_wallpaper();
            }
        }

        if (source_changed || shuffle_changed || excluded_changed || sync_mode_changed)
            && !self.image_paths.is_empty()
        {
            if source_changed && cfg.wallpaper.online_sync_enabled {
                let active_theme = match cfg.wallpaper.pack_mode {
                    WallpaperPackMode::ThemePack(id) => id,
                    _ => cfg.theme,
                };
                self.sync_theme_pack(active_theme);
            }
            let _ = self.apply_current_wallpaper();
        }

        let paused = cfg.wallpaper.rotation_paused
            || (cfg.wallpaper.pause_in_fullscreen && fullscreen_active);
        if !paused && self.play_order.len() > 1 {
            let interval_sec = cfg.wallpaper.effective_rotate_interval_seconds() as f32;
            self.elapsed_since_rotate += dt.max(0.0);
            if self.elapsed_since_rotate >= interval_sec {
                self.next_wallpaper();
            }
        }

        let mut any_animating = false;
        let mut any_finished = false;
        let dur_sec = (cfg.wallpaper.transition_duration_ms.max(150) as f32) / 1000.0;
        let mode = cfg.wallpaper.transition.shader_mode();

        for mw in &mut self.surfaces {
            let is_transitioning = mw.transition_progress < 1.0;
            if !is_transitioning && !mw.needs_present {
                continue;
            }

            if is_transitioning {
                mw.transition_progress = (mw.transition_progress + dt.max(0.0) / dur_sec).min(1.0);
                if mw.transition_progress < 1.0 {
                    any_animating = true;
                }
            }
            mw.needs_present = false;

            let (Some(old_srv), Some(new_srv)) = (&mw.old_srv, &mw.new_srv) else {
                continue;
            };
            let Some(rtv) = mw.surface.rtv.as_ref() else {
                continue;
            };

            let w = mw.surface.width as f32;
            let h = mw.surface.height as f32;
            let uni = TransitionUniforms {
                resolution: [w, h],
                origin_uv: [0.5, 0.5],
                progress: ease_in_out_cubic(mw.transition_progress),
                mode,
                aspect: w / h.max(1.0),
                dither_amp: 1.0 / 255.0,
                old_tex_aspect: mw.old_aspect,
                new_tex_aspect: mw.new_aspect,
                _pad: [0.0, 0.0],
            };

            let _guard = self.device.lock.lock();
            unsafe {
                let ctx = &self.device.d3d_context;
                let vp = windows::Win32::Graphics::Direct3D11::D3D11_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: w,
                    Height: h,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                };
                self.device
                    .update_constant_buffer(&self.device.shaders.transition_cb, &uni);
                ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
                ctx.RSSetViewports(Some(&[vp]));
                ctx.IASetPrimitiveTopology(
                    windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                );
                ctx.VSSetShader(&self.device.shaders.transition_vs, None);
                ctx.PSSetShader(&self.device.shaders.transition_ps, None);
                ctx.PSSetConstantBuffers(
                    0,
                    Some(&[Some(self.device.shaders.transition_cb.clone())]),
                );
                ctx.PSSetSamplers(
                    0,
                    Some(&[Some(self.device.shaders.linear_clamp.clone())]),
                );
                ctx.PSSetShaderResources(
                    0,
                    Some(&[Some(old_srv.clone()), Some(new_srv.clone())]),
                );
                ctx.Draw(3, 0);
                ctx.PSSetShaderResources(0, Some(&[None, None]));
                ctx.OMSetRenderTargets(None, None);
                let hr = mw
                    .surface
                    .swapchain
                    .Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0));
                if miniglass_render::is_device_lost_hresult(hr.0) {
                    self.device.note_device_lost();
                    break;
                }

                let should_update_blur = mw.transition_progress >= 1.0
                    || mw.blurred_backdrop.is_none()
                    || mw
                        .last_blur_update
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(100));
                if should_update_blur {
                    let qw = (mw.surface.width / 4).max(64);
                    let qh = (mw.surface.height / 4).max(64);
                    let need_new_rt = mw
                        .blur_src_rt
                        .as_ref()
                        .is_none_or(|(_, _, _, rw, rh)| *rw != qw || *rh != qh);
                    if need_new_rt {
                        mw.blur_src_rt = self
                            .device
                            .create_rt_pair(qw, qh)
                            .ok()
                            .map(|(t, r, s)| (t, r, s, qw, qh));
                    }
                    if let Some((_, q_rtv, q_srv, _, _)) = &mw.blur_src_rt {
                        let mut uni_q = uni;
                        uni_q.resolution = [qw as f32, qh as f32];
                        let qvp = windows::Win32::Graphics::Direct3D11::D3D11_VIEWPORT {
                            TopLeftX: 0.0,
                            TopLeftY: 0.0,
                            Width: qw as f32,
                            Height: qh as f32,
                            MinDepth: 0.0,
                            MaxDepth: 1.0,
                        };
                        self.device
                            .update_constant_buffer(&self.device.shaders.transition_cb, &uni_q);
                        ctx.OMSetRenderTargets(Some(&[Some(q_rtv.clone())]), None);
                        ctx.RSSetViewports(Some(&[qvp]));
                        ctx.PSSetShaderResources(
                            0,
                            Some(&[Some(old_srv.clone()), Some(new_srv.clone())]),
                        );
                        ctx.Draw(3, 0);
                        ctx.PSSetShaderResources(0, Some(&[None, None]));
                        ctx.OMSetRenderTargets(None, None);
                        if let Ok(blurred) = self.device.blur_backdrop_into(
                            q_srv,
                            qw,
                            qh,
                            1,
                            &mut mw.blur_scratch,
                        ) {
                            mw.blurred_backdrop = Some(blurred);
                            mw.last_blur_update = Some(Instant::now());
                            self.live_backdrops_updated = true;
                        }
                    }
                }
            }

            if mw.transition_progress >= 1.0 {
                // Release previous texture reference once transition completes.
                mw.old_srv = Some(new_srv.clone());
                mw.old_aspect = mw.new_aspect;
                any_finished = true;
            }
        }

        if any_finished {
            self.backdrop_invalidated = true;
        }

        Ok(any_animating)
    }
}

impl Drop for WallpaperController {
    fn drop(&mut self) {
        self.clear_surfaces_and_refresh_desktop();
    }
}

fn build_play_order(
    paths: &[PathBuf],
    excluded_keys: &[String],
    shuffle: bool,
    first_index: Option<usize>,
) -> Vec<usize> {
    if paths.is_empty() {
        return Vec::new();
    }
    let mut order: Vec<usize> = paths
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            let key = miniglass_core::WallpaperConfig::wallpaper_key(p);
            !excluded_keys.iter().any(|k| k == &key)
        })
        .map(|(i, _)| i)
        .collect();
    if order.is_empty() {
        // Fallback so vetoing every wallpaper never leaves the desktop blank.
        order = (0..paths.len()).collect();
    }
    let len = order.len();
    if shuffle && len > 1 {
        let mut seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            ^ 0xA076_1D64_78BD_642F;
        for i in (1..len).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let j = (seed as usize) % (i + 1);
            order.swap(i, j);
        }
    }
    if let Some(first) = first_index.filter(|&i| i < paths.len()) {
        if let Some(pos) = order.iter().position(|&v| v == first) {
            order.swap(0, pos);
        } else if shuffle {
            order.insert(0, first);
        }
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniglass_core::WallpaperTransition;

    #[test]
    fn wallpaper_scan_filters_supported_images() {
        let dir = std::env::temp_dir().join("miniglass_wall_scan_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.png"), b"png").unwrap();
        fs::write(dir.join("b.JPG"), b"jpg").unwrap();
        fs::write(dir.join("c.webp"), b"webp").unwrap();
        fs::write(dir.join("ignore.txt"), b"txt").unwrap();

        let found = WallpaperController::scan_folder(&dir.to_string_lossy());
        assert_eq!(found.len(), 3);
        assert_eq!(WallpaperTransition::Fade.shader_mode(), 0);
        assert_eq!(WallpaperTransition::LiquidRipple.shader_mode(), 1);
        assert_eq!(WallpaperTransition::InkContagion.shader_mode(), 2);
        assert_eq!(WallpaperTransition::RadialWipe.shader_mode(), 3);
        assert_eq!(WallpaperTransition::GlassSlide.shader_mode(), 4);
        assert_eq!(WallpaperTransition::IrisBlur.shader_mode(), 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundled_theme_packs_extract_and_decode_for_all_themes() {
        let root = std::env::temp_dir().join("miniglass_pack_extract_test");
        let _ = fs::remove_dir_all(&root);
        for theme in ThemeId::all() {
            let dir = packs::ensure_theme_pack_installed_at(&root, theme).expect("install pack");
            let found = WallpaperController::scan_folder(&dir.to_string_lossy());
            assert_eq!(found.len(), 12, "expected 12 wallpapers for {:?}", theme);

            let first = image::open(&found[0]).expect("decode starter wallpaper");
            assert_eq!(first.width(), 2560);
            assert_eq!(first.height(), 1440);

            if theme == ThemeId::OledPure {
                let rgb = first.to_rgb8();
                let dark_pixels = rgb
                    .pixels()
                    .filter(|p| p[0] <= 4 && p[1] <= 4 && p[2] <= 4)
                    .count();
                let total = (rgb.width() * rgb.height()) as usize;
                assert!(
                    dark_pixels * 100 / total >= 70,
                    "OLED Pure wallpaper must stay majority true-black"
                );
            }
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn controller_navigation_and_pack_switching_work() {
        let dev = RenderDevice::new().expect("render device");
        let mut ctrl = WallpaperController::new(dev);

        let mut cfg = MiniGlassConfig::default();
        cfg.wallpaper.enabled = true;
        cfg.wallpaper.shuffle = false;
        cfg.wallpaper.pack_mode = WallpaperPackMode::AutoMatchTheme;
        cfg.theme = ThemeId::LiquidGlass;

        assert!(ctrl.refresh_source_if_needed(&cfg));
        let lg_count = ctrl.list_pack_wallpapers().len();
        assert!(lg_count >= 4);
        assert_eq!(ctrl.current_wallpaper_index(), 0);

        ctrl.next_wallpaper();
        assert_eq!(ctrl.current_wallpaper_index(), 1);
        ctrl.prev_wallpaper();
        assert_eq!(ctrl.current_wallpaper_index(), 0);
        ctrl.prev_wallpaper();
        assert_eq!(ctrl.current_wallpaper_index(), lg_count - 1);
        assert!(ctrl.select_wallpaper(2));
        assert_eq!(ctrl.current_wallpaper_index(), 2);
        assert!(!ctrl.select_wallpaper(99));

        cfg.theme = ThemeId::OledPure;
        assert!(ctrl.refresh_source_if_needed(&cfg));
        assert!(ctrl.list_pack_wallpapers().len() >= 4);
        assert!(ctrl
            .current_wallpaper_path()
            .unwrap()
            .to_string_lossy()
            .contains("oled_pure"));
    }

    #[test]
    fn wallpaper_config_rotation_interval_preserves_minutes_compatibility() {
        let mut cfg = miniglass_core::WallpaperConfig::default();
        assert_eq!(cfg.effective_rotate_interval_seconds(), 1800);

        cfg.rotate_interval_minutes = 10;
        assert_eq!(cfg.effective_rotate_interval_seconds(), 600);

        cfg.rotate_interval_seconds = 45;
        assert_eq!(cfg.effective_rotate_interval_seconds(), 45);
    }

    #[test]
    fn wallpaper_veto_excludes_from_play_order_and_falls_back_when_all_vetoed() {
        let paths = vec![
            PathBuf::from("packs/liquid_glass/01_cobalt_caustics.jpg"),
            PathBuf::from("packs/liquid_glass/02_ocean_refraction.jpg"),
            PathBuf::from("packs/liquid_glass/03_midnight_currents.jpg"),
        ];
        let mut wcfg = miniglass_core::WallpaperConfig::default();
        assert!(wcfg.toggle_wallpaper_excluded(&paths[1]));
        assert!(wcfg.is_wallpaper_excluded(&paths[1]));
        let order = build_play_order(&paths, &wcfg.excluded_wallpapers, false, None);
        assert_eq!(order, vec![0, 2]);

        // Unvetoing brings it back into rotation
        assert!(!wcfg.toggle_wallpaper_excluded(&paths[1]));
        let order_restored = build_play_order(&paths, &wcfg.excluded_wallpapers, false, None);
        assert_eq!(order_restored, vec![0, 1, 2]);

        // Vetoing every wallpaper falls back safely to all indices
        for p in &paths {
            wcfg.set_wallpaper_excluded(p, true);
        }
        let fallback = build_play_order(&paths, &wcfg.excluded_wallpapers, false, None);
        assert_eq!(fallback, vec![0, 1, 2]);
    }

    #[test]
    fn wallpaper_mode_priority_video_over_live_shader_over_static() {
        assert_eq!(
            resolve_active_mode(true, LiveShaderKind::AuroraDrift),
            WallpaperActiveMode::Video
        );
        assert_eq!(
            resolve_active_mode(true, LiveShaderKind::None),
            WallpaperActiveMode::Video
        );
        assert_eq!(
            resolve_active_mode(false, LiveShaderKind::LiquidCaustics),
            WallpaperActiveMode::LiveShader(LiveShaderKind::LiquidCaustics)
        );
        assert_eq!(
            resolve_active_mode(false, LiveShaderKind::WeatherSky),
            WallpaperActiveMode::LiveShader(LiveShaderKind::WeatherSky)
        );
        assert_eq!(
            resolve_active_mode(false, LiveShaderKind::None),
            WallpaperActiveMode::StaticImage
        );
    }

    #[test]
    fn controller_falls_back_from_invalid_video_to_live_shader_and_static() {
        let dev = RenderDevice::new().expect("render device");
        let mut ctrl = WallpaperController::new(dev);

        let mut cfg = MiniGlassConfig::default();
        cfg.wallpaper.enabled = true;
        cfg.wallpaper.video_path = Some("C:/nonexistent/missing_loop.mp4".into());
        cfg.wallpaper.live_shader = LiveShaderKind::AuroraDrift;

        let _ = ctrl.update_and_render(&cfg, 0.016, false).expect("render");
        assert_eq!(
            ctrl.active_mode(),
            WallpaperActiveMode::LiveShader(LiveShaderKind::AuroraDrift)
        );

        // Clearing live shader falls back cleanly to static image mode.
        cfg.wallpaper.live_shader = LiveShaderKind::None;
        let _ = ctrl.update_and_render(&cfg, 0.016, false).expect("render");
        assert_eq!(ctrl.active_mode(), WallpaperActiveMode::StaticImage);
    }

    #[test]
    fn rotation_paused_stops_idle_rotation_and_restores_pinned_wallpaper_with_shuffle() {
        let dev = RenderDevice::new().expect("render device");
        let mut ctrl = WallpaperController::new(dev);

        let mut cfg = MiniGlassConfig::default();
        cfg.wallpaper.enabled = true;
        cfg.wallpaper.shuffle = true;
        cfg.wallpaper.pack_mode = WallpaperPackMode::AutoMatchTheme;
        cfg.theme = ThemeId::LiquidGlass;
        cfg.wallpaper.rotate_interval_seconds = 5;

        assert!(ctrl.refresh_source_if_needed(&cfg));
        let all_paths = ctrl.list_pack_wallpapers().to_vec();
        assert!(all_paths.len() >= 4);

        let target_idx = 3;
        let target_key = miniglass_core::WallpaperConfig::wallpaper_key(&all_paths[target_idx]);
        cfg.wallpaper.rotation_paused = true;
        cfg.wallpaper.pinned_wallpaper = Some(target_key.clone());

        // Simulate restart: reset last_source and refresh again with shuffle=true.
        ctrl.last_source = None;
        assert!(ctrl.refresh_source_if_needed(&cfg));
        assert_eq!(ctrl.current_wallpaper_index(), target_idx);
        assert_eq!(
            ctrl.current_wallpaper_path()
                .map(miniglass_core::WallpaperConfig::wallpaper_key),
            Some(target_key)
        );

        // Even after advancing far past the rotation interval, paused rotation must stay put.
        assert!(!ctrl.tick_idle_rotation(&cfg, 9999.0, false));
        assert_eq!(ctrl.current_wallpaper_index(), target_idx);
    }
}
