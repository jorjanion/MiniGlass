pub mod progman;

use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use miniglass_core::{
    extract_adaptive_palette, AdaptivePalette, MiniGlassConfig, MonitorInfo,
};
use miniglass_render::shaders::TransitionUniforms;
use miniglass_render::{ease_in_out_cubic, CompositionSurface, RenderDevice, WindowPlacement};

use crate::progman::attach_to_desktop_layer;

struct MonitorWallpaper {
    _monitor: MonitorInfo,
    surface: CompositionSurface,
    old_srv: Option<ID3D11ShaderResourceView>,
    new_srv: Option<ID3D11ShaderResourceView>,
    transition_progress: f32,
}

pub struct WallpaperController {
    device: Arc<RenderDevice>,
    surfaces: Vec<MonitorWallpaper>,
    image_paths: Vec<PathBuf>,
    current_index: usize,
    elapsed_since_rotate: f32,
    last_folder: String,
    pub current_palette: AdaptivePalette,
}

impl WallpaperController {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        Self {
            device,
            surfaces: Vec::new(),
            image_paths: Vec::new(),
            current_index: 0,
            elapsed_since_rotate: 0.0,
            last_folder: String::new(),
            current_palette: AdaptivePalette::default(),
        }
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

    pub fn sync_monitors(&mut self, cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Result<()> {
        if !cfg.wallpaper.enabled {
            self.surfaces.clear();
            return Ok(());
        }

        let mut folder_changed = false;
        if cfg.wallpaper.folder_path != self.last_folder {
            self.last_folder = cfg.wallpaper.folder_path.clone();
            self.image_paths = Self::scan_folder(&self.last_folder);
            self.current_index = 0;
            self.elapsed_since_rotate = 0.0;
            folder_changed = true;
        }

        let layout_changed = self.surfaces.len() != monitors.len()
            || self.surfaces.iter().zip(monitors.iter()).any(|(s, m)| {
                s._monitor.id != m.id
                    || s._monitor.x != m.x
                    || s._monitor.y != m.y
                    || s._monitor.width != m.width
                    || s._monitor.height != m.height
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
                    _monitor: m.clone(),
                    surface: surf,
                    old_srv: None,
                    new_srv: None,
                    transition_progress: 1.0,
                });
            }
            if !self.image_paths.is_empty() {
                let _ = self.apply_current_wallpaper();
            }
        } else if folder_changed && !self.image_paths.is_empty() {
            let _ = self.apply_current_wallpaper();
        }
        Ok(())
    }

    pub fn next_wallpaper(&mut self) {
        if self.image_paths.is_empty() {
            return;
        }
        self.current_index = (self.current_index + 1) % self.image_paths.len();
        self.elapsed_since_rotate = 0.0;
        let _ = self.apply_current_wallpaper();
    }

    fn apply_current_wallpaper(&mut self) -> Result<()> {
        let Some(path) = self.image_paths.get(self.current_index) else {
            return Ok(());
        };
        let img = image::open(path)?.to_rgba8();
        let (w, h) = img.dimensions();
        self.current_palette = extract_adaptive_palette(img.as_raw(), w, h);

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

        for mw in &mut self.surfaces {
            mw.old_srv = mw.new_srv.clone().or_else(|| Some(srv.clone()));
            mw.new_srv = Some(srv.clone());
            mw.transition_progress = 0.0;
        }
        Ok(())
    }

    pub fn update_and_render(
        &mut self,
        cfg: &MiniGlassConfig,
        dt: f32,
        fullscreen_active: bool,
    ) -> Result<bool> {
        if !cfg.wallpaper.enabled || self.surfaces.is_empty() {
            return Ok(false);
        }
        if cfg.wallpaper.pause_in_fullscreen && fullscreen_active {
            return Ok(false);
        }

        let interval_sec = (cfg.wallpaper.rotate_interval_minutes.max(1) * 60) as f32;
        self.elapsed_since_rotate += dt;
        if self.elapsed_since_rotate >= interval_sec && self.image_paths.len() > 1 {
            self.next_wallpaper();
        }

        let mut any_animating = false;
        let dur_sec = (cfg.wallpaper.transition_duration_ms.max(150) as f32) / 1000.0;
        let mode = cfg.wallpaper.transition.shader_mode();

        for mw in &mut self.surfaces {
            if mw.transition_progress < 1.0 {
                mw.transition_progress = (mw.transition_progress + dt / dur_sec).min(1.0);
                any_animating = true;

                let (Some(old_srv), Some(new_srv)) = (&mw.old_srv, &mw.new_srv) else {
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
                };

                let Some(rtv) = mw.surface.rtv.as_ref() else {
                    continue;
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
                }
            }
        }

        Ok(any_animating)
    }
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
        assert_eq!(WallpaperTransition::LiquidRipple.shader_mode(), 1);
        assert_eq!(WallpaperTransition::InkContagion.shader_mode(), 2);
        let _ = fs::remove_dir_all(&dir);
    }
}
