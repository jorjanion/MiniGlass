use anyhow::Result;
use std::sync::Arc;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_RBUTTONDOWN};

use miniglass_core::{
    MediaSnapshot, MiniGlassConfig, MonitorInfo, ThemeId, ThemeTokens,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    draw_glass_pill, draw_music_icon, draw_text, draw_text_centered, ease_in_out_cubic,
    CompositionSurface, RenderDevice, WindowPlacement,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreensaverState {
    Inactive,
    FadingIn,
    Active,
    FadingOut,
}

/// Computes continuous slow Lissajous anti-burn-in orbit offsets in DIPs.
pub fn compute_oled_orbit(time_sec: f32, max_dx: f32, max_dy: f32) -> [f32; 2] {
    let ox = (time_sec * 0.045).sin() * max_dx;
    let oy = (time_sec * 0.031 + 1.1).sin() * max_dy;
    [ox, oy]
}

pub fn system_idle_seconds() -> f32 {
    unsafe {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            ..Default::default()
        };
        if GetLastInputInfo(&mut lii).as_bool() {
            let now = GetTickCount64();
            let last = lii.dwTime as u64;
            let elapsed_ms = (now as u32).wrapping_sub(last as u32);
            return elapsed_ms as f32 / 1000.0;
        }
    }
    0.0
}

struct SaverSurface {
    monitor: MonitorInfo,
    surface: CompositionSurface,
}

pub struct ScreensaverController {
    device: Arc<RenderDevice>,
    surfaces: Vec<SaverSurface>,
    pub state: ScreensaverState,
    progress: f32, // 0.0 = live desktop, 1.0 = pure OLED screensaver
    last_cursor: Option<[i32; 2]>,
    manual_trigger: bool,
}

impl ScreensaverController {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        Self {
            device,
            surfaces: Vec::new(),
            state: ScreensaverState::Inactive,
            progress: 0.0,
            last_cursor: None,
            manual_trigger: false,
        }
    }

    pub fn is_active(&self) -> bool {
        self.state != ScreensaverState::Inactive
    }

    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.surfaces
            .iter()
            .any(|s| s.surface.hwnd.0 as isize == hwnd_raw)
    }

    pub fn trigger_preview(&mut self, cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Result<()> {
        self.manual_trigger = true;
        self.enter(cfg, monitors)
    }

    fn enter(&mut self, cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> Result<()> {
        self.surfaces.clear();
        for m in monitors {
            if cfg.screensaver.disabled_monitors.contains(&m.id) {
                continue;
            }
            let mut surf = CompositionSurface::new(
                self.device.clone(),
                "MiniGlassScreensaverWindow",
                &format!("MiniGlass OLED Screensaver {}", m.id),
                WindowPlacement {
                    x: m.x,
                    y: m.y,
                    width: m.width,
                    height: m.height,
                    topmost: true,
                    click_through: false,
                    no_activate: false,
                },
                m.scale_factor,
                None,
            )?;
            // Capture live desktop frame and blur it for smooth transition into OLED black
            surf.refresh_backdrop_blur(3);
            surf.show();
            self.surfaces.push(SaverSurface {
                monitor: m.clone(),
                surface: surf,
            });
        }
        self.state = ScreensaverState::FadingIn;
        self.progress = 0.0;
        self.last_cursor = None;
        Ok(())
    }

    pub fn wake_up(&mut self) {
        if matches!(
            self.state,
            ScreensaverState::FadingIn | ScreensaverState::Active
        ) {
            self.state = ScreensaverState::FadingOut;
            self.manual_trigger = false;
        }
    }

    pub fn handle_input(&mut self, msg: u32, x: i32, y: i32) {
        if !self.is_active() {
            return;
        }
        match msg {
            WM_KEYDOWN | WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                self.wake_up();
            }
            WM_MOUSEMOVE => {
                if let Some([lx, ly]) = self.last_cursor {
                    if (x - lx).abs() > 14 || (y - ly).abs() > 14 {
                        self.wake_up();
                    }
                } else {
                    self.last_cursor = Some([x, y]);
                }
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_and_render(
        &mut self,
        cfg: &MiniGlassConfig,
        monitors: &[MonitorInfo],
        accent: [f32; 4],
        media: &MediaSnapshot,
        dt: f32,
        time_sec: f32,
        fullscreen_active: bool,
    ) -> Result<bool> {
        if !cfg.screensaver.enabled && !self.manual_trigger {
            if self.is_active() {
                self.surfaces.clear();
                self.state = ScreensaverState::Inactive;
            }
            return Ok(false);
        }

        if self.state == ScreensaverState::Inactive {
            let blocked_fs = cfg.screensaver.block_on_fullscreen && fullscreen_active;
            let blocked_media = cfg.screensaver.block_on_media_playback && media.is_playing;
            if !blocked_fs && !blocked_media {
                let idle = system_idle_seconds();
                if idle >= cfg.screensaver.idle_timeout_seconds.max(15) as f32 {
                    self.enter(cfg, monitors)?;
                }
            }
        }

        if self.state == ScreensaverState::Inactive {
            return Ok(false);
        }

        let dur = (cfg.screensaver.transition_duration_ms.max(250) as f32) / 1000.0;
        let mut animating = false;
        match self.state {
            ScreensaverState::FadingIn => {
                self.progress = (self.progress + dt / dur).min(1.0);
                animating = true;
                if self.progress >= 1.0 {
                    self.state = ScreensaverState::Active;
                }
            }
            ScreensaverState::FadingOut => {
                self.progress = (self.progress - dt / (dur * 0.55)).max(0.0);
                animating = true;
                if self.progress <= 0.0 {
                    self.state = ScreensaverState::Inactive;
                    self.surfaces.clear();
                    return Ok(false);
                }
            }
            ScreensaverState::Active => {
                // Slow anti-burn-in pixel-shift updates cleanly on the 1Hz main-loop tick
                // without spinning the GPU at 180Hz.
                animating = false;
            }
            ScreensaverState::Inactive => {}
        }

        let eased = ease_in_out_cubic(self.progress);
        let oled_tokens = ThemeTokens::from_preset(ThemeId::OledPure);
        let bright = cfg.screensaver.max_brightness.clamp(0.15, 1.0);
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let clock_str = format!("{:02}:{:02}", st.wHour, st.wMinute);
        let date_str = format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay);

        for ss in &mut self.surfaces {
            let sw = ss.surface.width as f32;
            let sh = ss.surface.height as f32;
            let scale = ss.monitor.scale_factor;
            let orbit = if cfg.screensaver.oled_pixel_shift {
                compute_oled_orbit(time_sec, (sw / scale) * 0.14, (sh / scale) * 0.12)
            } else {
                [0.0, 0.0]
            };

            let card_w_px = 340.0 * scale;
            let card_h_px = if cfg.screensaver.show_media && media.active {
                188.0 * scale
            } else {
                132.0 * scale
            };
            let cx_px = (sw - card_w_px) * 0.5 + orbit[0] * scale;
            let cy_px = (sh - card_h_px) * 0.5 + orbit[1] * scale;

            let mut glass = make_glass_uniforms_from_theme(
                &oled_tokens,
                [accent[0] * bright, accent[1] * bright, accent[2] * bright, 0.55 * eased],
                sw,
                sh,
                [cx_px, cy_px, card_w_px, card_h_px],
                24.0 * scale,
                time_sec,
                0.0,
                [cx_px + card_w_px * 0.5, cy_px + card_h_px * 0.5],
            );
            glass.tint_color = [0.008, 0.008, 0.012, 0.88 * eased];

            // Dissolve smoothly from the blurred live desktop into pure #000000 OLED canvas
            // behind the floating Liquid Glass OLED clock/media card.
            let mut bg_dissolve = make_glass_uniforms_from_theme(
                &oled_tokens,
                accent,
                sw,
                sh,
                [0.0, 0.0, sw, sh],
                0.0,
                time_sec,
                0.0,
                [sw * 0.5, sh * 0.5],
            );
            bg_dissolve.tint_color = [0.0, 0.0, 0.0, eased];
            bg_dissolve.specular_color = [0.0; 4];
            bg_dissolve.refraction_strength = 0.0;
            bg_dissolve.chromatic_strength = 0.0;
            bg_dissolve.blur_mix = eased;

            let panels = [bg_dissolve, glass];

            let dwrite = ss.surface.device.dwrite_factory.clone();
            let d2d_factory = ss.surface.device.d2d_factory.clone();
            ss.surface.render_frame(&panels, |ctx, dip_w, dip_h| {

                let cw = 340.0;
                let ch = if cfg.screensaver.show_media && media.active {
                    188.0
                } else {
                    132.0
                };
                let cx = (dip_w - cw) * 0.5 + orbit[0];
                let cy = (dip_h - ch) * 0.5 + orbit[1];

                // Subtle low-luminance hairline accent around Liquid Glass OLED pill
                draw_glass_pill(
                    ctx,
                    [cx, cy, cw, ch],
                    24.0,
                    [0.0; 4],
                    [1.0, 1.0, 1.0, 0.14 * bright * eased],
                    1.0,
                );

                if cfg.screensaver.show_clock {
                    draw_text_centered(
                        ctx,
                        &dwrite,
                        &clock_str,
                        [cx, cy + 16.0, cw, 64.0],
                        54.0,
                        600,
                        [0.92 * bright, 0.94 * bright, 0.98 * bright, 0.92 * eased],
                    );
                    draw_text_centered(
                        ctx,
                        &dwrite,
                        &date_str,
                        [cx, cy + 84.0, cw, 24.0],
                        13.5,
                        500,
                        [accent[0] * bright, accent[1] * bright, accent[2] * bright, 0.85 * eased],
                    );
                }

                if cfg.screensaver.show_media && media.active && !media.title.is_empty() {
                    let song = if media.artist.is_empty() {
                        media.title.clone()
                    } else {
                        format!("{} - {}", media.title, media.artist)
                    };
                    draw_glass_pill(
                        ctx,
                        [cx + 22.0, cy + 122.0, cw - 44.0, 38.0],
                        14.0,
                        [1.0, 1.0, 1.0, 0.04 * eased],
                        [1.0, 1.0, 1.0, 0.10 * eased],
                        1.0,
                    );
                    draw_music_icon(
                        ctx,
                        &d2d_factory,
                        [cx + 30.0, cy + 131.0, 20.0, 20.0],
                        [accent[0] * bright, accent[1] * bright, accent[2] * bright, 0.90 * eased],
                    );
                    draw_text(
                        ctx,
                        &dwrite,
                        &song,
                        [cx + 56.0, cy + 132.0, cw - 86.0, 20.0],
                        12.0,
                        500,
                        [0.82 * bright, 0.86 * bright, 0.92 * bright, 0.88 * eased],
                        false,
                        false,
                    );
                }
            })?;
            let _ = glass;
        }

        Ok(animating)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oled_orbit_stays_bounded_and_moves_over_time() {
        let p0 = compute_oled_orbit(0.0, 80.0, 50.0);
        let p1 = compute_oled_orbit(25.0, 80.0, 50.0);
        assert!(p0[0].abs() <= 80.0 && p0[1].abs() <= 50.0);
        assert!(p1[0].abs() <= 80.0 && p1[1].abs() <= 50.0);
        assert!((p0[0] - p1[0]).abs() > 1.0);
    }
}
