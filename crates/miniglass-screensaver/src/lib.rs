mod renderer;

use anyhow::Result;
use std::sync::Arc;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_RBUTTONDOWN,
};

use miniglass_core::{MediaSnapshot, MiniGlassConfig, MonitorInfo};
use miniglass_render::{ease_in_out_cubic, render_offscreen_glass_bgra, CompositionSurface, RenderDevice, WindowPlacement};

pub use renderer::cap_oled_color;
use renderer::{draw_screensaver_d2d, make_screensaver_panels};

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

    pub fn trigger_preview(
        &mut self,
        cfg: &MiniGlassConfig,
        monitors: &[MonitorInfo],
    ) -> Result<()> {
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
            // Capture live desktop frame and Dual-Kawase blur it before showing the HWND
            // for a seamless cinematic dissolve from desktop into pure OLED black.
            surf.refresh_backdrop_blur(3);
            let panels = make_screensaver_panels(
                surf.width as f32,
                surf.height as f32,
                m.scale_factor,
                cfg,
                [0.42, 0.73, 0.98, 0.92],
                &MediaSnapshot::default(),
                [0.0, 0.0],
                0.0,
                0.0,
                0.0,
            );
            let _ = surf.render_frame(&panels, |_ctx, _w, _h| {});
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
        let animating = match self.state {
            ScreensaverState::FadingIn => {
                self.progress = (self.progress + dt.max(0.0) / dur).min(1.0);
                if self.progress >= 1.0 {
                    self.state = ScreensaverState::Active;
                }
                true
            }
            ScreensaverState::FadingOut => {
                self.progress = (self.progress - dt.max(0.0) / (dur * 0.58)).max(0.0);
                if self.progress <= 0.0 {
                    self.state = ScreensaverState::Inactive;
                    self.surfaces.clear();
                    return Ok(false);
                }
                true
            }
            ScreensaverState::Active => true,
            ScreensaverState::Inactive => false,
        };

        let eased = ease_in_out_cubic(self.progress);
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let clock_str = format!("{:02}:{:02}", st.wHour, st.wMinute);
        let date_str = format_oled_date(&st);
        let seconds_frac = (st.wSecond as f32 + st.wMilliseconds as f32 / 1000.0) / 60.0;

        for ss in &mut self.surfaces {
            let sw = ss.surface.width as f32;
            let sh = ss.surface.height as f32;
            let scale = ss.monitor.scale_factor;
            let orbit = if cfg.screensaver.oled_pixel_shift {
                compute_oled_orbit(time_sec, (sw / scale) * 0.12, (sh / scale) * 0.09)
            } else {
                [0.0, 0.0]
            };

            let panels = make_screensaver_panels(
                sw,
                sh,
                scale,
                cfg,
                accent,
                media,
                orbit,
                time_sec,
                self.progress,
                eased,
            );
            let dwrite = ss.surface.device.dwrite_factory.clone();
            let d2d_factory = ss.surface.device.d2d_factory.clone();
            ss.surface.render_frame(&panels, |ctx, dip_w, dip_h| {
                draw_screensaver_d2d(
                    ctx,
                    &dwrite,
                    &d2d_factory,
                    dip_w,
                    dip_h,
                    cfg,
                    accent,
                    media,
                    orbit,
                    time_sec,
                    seconds_frac,
                    eased,
                    &clock_str,
                    &date_str,
                );
            })?;
        }

        Ok(animating)
    }

    /// Renders the OLED Screensaver offscreen on the real GPU pipeline for `--render-snapshot`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_snapshot(
        device: &RenderDevice,
        width_dip: u32,
        height_dip: u32,
        scale_factor: f32,
        cfg: &MiniGlassConfig,
        accent: [f32; 4],
        media: &MediaSnapshot,
        time_sec: f32,
        progress: f32,
        clock_str: &str,
        date_str: &str,
        backdrop_srv: Option<&ID3D11ShaderResourceView>,
    ) -> Result<Vec<u8>> {
        let w_px = (width_dip as f32 * scale_factor).round().max(16.0) as u32;
        let h_px = (height_dip as f32 * scale_factor).round().max(16.0) as u32;
        let clamped_p = progress.clamp(0.0, 1.0);
        let eased = ease_in_out_cubic(clamped_p);
        let orbit = if cfg.screensaver.oled_pixel_shift {
            compute_oled_orbit(time_sec, width_dip as f32 * 0.06, height_dip as f32 * 0.05)
        } else {
            [0.0, 0.0]
        };
        let seconds_frac = if time_sec > 0.05 {
            (time_sec % 60.0) / 60.0
        } else {
            0.70
        };
        let panels = make_screensaver_panels(
            w_px as f32,
            h_px as f32,
            scale_factor,
            cfg,
            accent,
            media,
            orbit,
            time_sec,
            clamped_p,
            eased,
        );
        let dwrite = device.dwrite_factory.clone();
        let d2d_factory = device.d2d_factory.clone();
        render_offscreen_glass_bgra(
            device,
            w_px,
            h_px,
            scale_factor,
            backdrop_srv,
            &panels,
            |ctx, dip_w, dip_h| {
                draw_screensaver_d2d(
                    ctx,
                    &dwrite,
                    &d2d_factory,
                    dip_w,
                    dip_h,
                    cfg,
                    accent,
                    media,
                    orbit,
                    time_sec,
                    seconds_frac,
                    eased,
                    clock_str,
                    date_str,
                );
            },
        )
    }
}

pub fn format_oled_date(st: &SYSTEMTIME) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let dow = DAYS.get(st.wDayOfWeek as usize).copied().unwrap_or("");
    let mon = st
        .wMonth
        .checked_sub(1)
        .and_then(|i| MONTHS.get(i as usize).copied())
        .unwrap_or("");
    if dow.is_empty() || mon.is_empty() {
        format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
    } else {
        format!("{dow}, {:02} {mon}", st.wDay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniglass_core::config::ScreensaverStyle;

    #[test]
    fn oled_orbit_stays_bounded_and_moves_over_time() {
        let p0 = compute_oled_orbit(0.0, 80.0, 50.0);
        let p1 = compute_oled_orbit(25.0, 80.0, 50.0);
        assert!(p0[0].abs() <= 80.0 && p0[1].abs() <= 50.0);
        assert!(p1[0].abs() <= 80.0 && p1[1].abs() <= 50.0);
        assert!((p0[0] - p1[0]).abs() > 1.0);
    }

    #[test]
    fn format_oled_date_produces_readable_day_and_month() {
        let st = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDayOfWeek: 2,
            wDay: 1,
            ..Default::default()
        };
        assert_eq!(format_oled_date(&st), "Tue, 01 Dec");
    }

    #[test]
    fn oled_luminance_cap_enforces_max_brightness() {
        let c = cap_oled_color([1.0, 0.8, 0.5], 0.4, 0.9);
        assert!(c[0] <= 0.401 && c[1] <= 0.321 && c[2] <= 0.201);
        assert!((c[3] - 0.9).abs() < 1e-4);
    }

    #[test]
    fn all_screensaver_styles_render_oled_safe_snapshots() {
        let dev = RenderDevice::new().expect("render device");
        let media = MediaSnapshot {
            active: true,
            is_playing: true,
            title: "Midnight City".into(),
            artist: "M83".into(),
            position_sec: 72.0,
            duration_sec: 243.0,
            ..Default::default()
        };

        for style in ScreensaverStyle::all() {
            let mut cfg = MiniGlassConfig::default();
            cfg.screensaver.style = style;
            cfg.screensaver.max_brightness = 0.68;

            let bgra = ScreensaverController::render_snapshot(
                &dev,
                640,
                360,
                1.0,
                &cfg,
                [0.38, 0.74, 1.0, 0.92],
                &media,
                12.5,
                1.0,
                "21:42",
                "Tue, 01 Dec",
                None,
            )
            .expect("render style snapshot");

            assert_eq!(bgra.len(), 640 * 360 * 4);
            let true_black_px = bgra
                .chunks_exact(4)
                .filter(|px| px[0] <= 2 && px[1] <= 2 && px[2] <= 2)
                .count();
            let total_px = 640 * 360;
            assert!(
                true_black_px * 100 / total_px >= 60,
                "style {:?} must keep majority of screen true black for OLED safety (got {}%)",
                style,
                true_black_px * 100 / total_px
            );
            let lit_px = bgra
                .chunks_exact(4)
                .filter(|px| px[0] > 18 || px[1] > 18 || px[2] > 18)
                .count();
            assert!(lit_px > 100, "style {:?} should render visible elements", style);
        }
    }
}
