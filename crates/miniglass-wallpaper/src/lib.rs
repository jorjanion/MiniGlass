pub mod packs;
pub mod progman;

use anyhow::Result;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use miniglass_core::config::WallpaperPackMode;
use miniglass_core::{
    extract_adaptive_palette, AdaptivePalette, MiniGlassConfig, MonitorInfo, ThemeId,
};
use miniglass_render::shaders::TransitionUniforms;
use miniglass_render::{
    ease_in_out_cubic, CompositionSurface, RenderDevice, SharedBackdrop, WindowPlacement,
};

pub use packs::{
    ensure_starter_packs_installed, resolve_pack_folder, theme_pack_dir, ThemeSyncState,
};
use progman::{attach_to_desktop_layer, ensure_desktop_layer_attached};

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
    blurred_backdrop: Option<ID3D11ShaderResourceView>,
    transition_progress: f32,
    needs_present: bool,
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
    sync_state: Arc<Mutex<ThemeSyncState>>,
    sync_refresh_flag: Arc<AtomicBool>,
    backdrop_invalidated: bool,
    live_backdrops_updated: bool,
    pub current_palette: AdaptivePalette,
}

impl WallpaperController {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        ensure_starter_packs_installed();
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
            sync_state: Arc::new(Mutex::new(ThemeSyncState::Idle)),
            sync_refresh_flag: Arc::new(AtomicBool::new(false)),
            backdrop_invalidated: false,
            live_backdrops_updated: false,
            current_palette: AdaptivePalette::default(),
        }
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
            self.surfaces.clear();
            return Ok(());
        }

        let source_changed = self.refresh_source_if_needed(cfg);
        let shuffle_changed = self.refresh_shuffle_if_needed(cfg.wallpaper.shuffle);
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
                    blurred_backdrop: None,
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
            if (source_changed || shuffle_changed || sync_mode_changed)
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
            self.play_order = build_play_order(self.image_paths.len(), self.last_shuffle, Some(index));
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
        self.play_order = build_play_order(self.image_paths.len(), cfg.wallpaper.shuffle, None);
        self.order_cursor = 0;
        self.current_index = self.play_order.first().copied().unwrap_or(0);
        self.elapsed_since_rotate = 0.0;
        true
    }

    fn refresh_shuffle_if_needed(&mut self, shuffle: bool) -> bool {
        if self.last_shuffle == shuffle {
            return false;
        }
        self.last_shuffle = shuffle;
        self.play_order = build_play_order(
            self.image_paths.len(),
            shuffle,
            Some(self.current_index),
        );
        self.order_cursor = 0;
        false
    }

    fn rescan_preserving_current(&mut self, cfg: &MiniGlassConfig) {
        let current_path = self.current_wallpaper_path().map(Path::to_path_buf);
        let folder = resolve_pack_folder(cfg);
        self.image_paths = Self::scan_folder(&folder.to_string_lossy());
        let preferred_idx = current_path
            .as_ref()
            .and_then(|p| self.image_paths.iter().position(|x| x == p));
        self.play_order =
            build_play_order(self.image_paths.len(), cfg.wallpaper.shuffle, preferred_idx);
        self.order_cursor = 0;
        self.current_index = self.play_order.first().copied().unwrap_or(0);
    }

    fn load_srv_for_index(
        &self,
        index: usize,
        update_palette: bool,
    ) -> Result<(ID3D11ShaderResourceView, f32, Option<AdaptivePalette>)> {
        let path = self
            .image_paths
            .get(index)
            .ok_or_else(|| anyhow::anyhow!("wallpaper index out of bounds"))?;
        let img = image::open(path)?.to_rgba8();
        let (w, h) = img.dimensions();
        let tex_aspect = w as f32 / h.max(1) as f32;
        let palette = if update_palette {
            Some(extract_adaptive_palette(img.as_raw(), w, h))
        } else {
            None
        };

        let mut bgra = vec![0u8; (w * h * 4) as usize];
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
        let srv = unsafe {
            RenderDevice::create_srv_from_bgra(&self.device.d3d_device, w, h, &bgra)?
        };
        Ok((srv, tex_aspect, palette))
    }

    fn apply_current_wallpaper(&mut self) -> Result<()> {
        if self.image_paths.is_empty() || self.surfaces.is_empty() {
            return Ok(());
        }

        let per_monitor = !self.last_sync_across_monitors && self.image_paths.len() > 1;
        let mut cache: HashMap<usize, (ID3D11ShaderResourceView, f32)> = HashMap::new();

        for m_idx in 0..self.surfaces.len() {
            let img_idx = if per_monitor && !self.play_order.is_empty() {
                let slot = (self.order_cursor + m_idx) % self.play_order.len();
                self.play_order[slot]
            } else {
                self.current_index
            };

            let (srv, tex_aspect) = if let Some((existing, asp)) = cache.get(&img_idx) {
                (existing.clone(), *asp)
            } else {
                let (loaded, asp, palette) = self.load_srv_for_index(img_idx, m_idx == 0)?;
                if let Some(pal) = palette {
                    self.current_palette = pal;
                }
                cache.insert(img_idx, (loaded.clone(), asp));
                (loaded, asp)
            };

            let mw = &mut self.surfaces[m_idx];
            if let Some(prev) = mw.new_srv.take() {
                mw.old_srv = Some(prev);
                mw.old_aspect = mw.new_aspect;
                mw.new_srv = Some(srv);
                mw.new_aspect = tex_aspect;
                mw.transition_progress = 0.0;
                mw.needs_present = true;
            } else {
                // First presentation: display immediately without crossfading from itself.
                mw.old_srv = Some(srv.clone());
                mw.old_aspect = tex_aspect;
                mw.new_srv = Some(srv);
                mw.new_aspect = tex_aspect;
                mw.transition_progress = 1.0;
                mw.needs_present = true;
            }
        }
        Ok(())
    }

    pub fn update_and_render(
        &mut self,
        cfg: &MiniGlassConfig,
        dt: f32,
        fullscreen_active: bool,
    ) -> Result<bool> {
        if !cfg.wallpaper.enabled {
            if !self.surfaces.is_empty() {
                self.surfaces.clear();
                self.backdrop_invalidated = true;
            }
            return Ok(false);
        }

        if self.sync_refresh_flag.swap(false, Ordering::AcqRel) {
            self.rescan_preserving_current(cfg);
        }

        let source_changed = self.refresh_source_if_needed(cfg);
        let shuffle_changed = self.refresh_shuffle_if_needed(cfg.wallpaper.shuffle);
        let sync_mode_changed =
            self.last_sync_across_monitors != cfg.wallpaper.sync_across_monitors;
        self.last_sync_across_monitors = cfg.wallpaper.sync_across_monitors;

        if self.surfaces.is_empty() {
            return Ok(false);
        }

        if (source_changed || shuffle_changed || sync_mode_changed) && !self.image_paths.is_empty()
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

        let paused = cfg.wallpaper.pause_in_fullscreen && fullscreen_active;
        if !paused && self.image_paths.len() > 1 {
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
                let _ = mw
                    .surface
                    .swapchain
                    .Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0));
                let _ = self.device.dcomp_device.Commit();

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
                    if let Ok(blurred) = self.device.blur_backdrop(q_srv, qw, qh, 1) {
                        mw.blurred_backdrop = Some(blurred);
                        self.live_backdrops_updated = true;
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

fn build_play_order(len: usize, shuffle: bool, first_index: Option<usize>) -> Vec<usize> {
    if len == 0 {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..len).collect();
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
    if let Some(first) = first_index.filter(|&i| i < len) {
        if let Some(pos) = order.iter().position(|&v| v == first) {
            order.swap(0, pos);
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
            assert_eq!(found.len(), 4, "expected 4 wallpapers for {:?}", theme);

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
}
