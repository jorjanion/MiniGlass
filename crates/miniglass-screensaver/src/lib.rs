mod renderer;

use anyhow::Result;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    ShowCursor, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_RBUTTONDOWN, WM_SYSKEYDOWN,
};

use miniglass_core::{
    is_any_monitor_fullscreen, month_short_name, weekday_short_name, Language, MediaSnapshot,
    MiniGlassConfig, MonitorInfo,
};
use miniglass_render::{ease_in_out_cubic, CompositionSurface, RenderDevice, WindowPlacement};

pub use renderer::cap_oled_color;
use renderer::{draw_screensaver_d2d, make_screensaver_panels, ScreensaverRenderCache};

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

pub fn effective_idle_seconds(input_idle_secs: f32, secs_since_last_block: Option<f32>) -> f32 {
    secs_since_last_block.map_or(input_idle_secs, |b| input_idle_secs.min(b))
}

struct SaverSurface {
    monitor: MonitorInfo,
    surface: CompositionSurface,
}

pub struct ScreensaverController {
    device: Arc<RenderDevice>,
    surfaces: Vec<SaverSurface>,
    render_cache: ScreensaverRenderCache,
    pub state: ScreensaverState,
    progress: f32, // 0.0 = live desktop, 1.0 = pure OLED screensaver
    last_cursor: Option<[i32; 2]>,
    manual_trigger: bool,
    last_block_at: Option<Instant>,
    last_render_at: Option<Instant>,
    cursor_hidden: bool,
    audio_spectrum: [f32; 16],
}

impl Drop for ScreensaverController {
    fn drop(&mut self) {
        self.restore_cursor();
    }
}

impl ScreensaverController {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        Self {
            device,
            surfaces: Vec::new(),
            render_cache: ScreensaverRenderCache::default(),
            state: ScreensaverState::Inactive,
            progress: 0.0,
            last_cursor: None,
            manual_trigger: false,
            last_block_at: None,
            last_render_at: None,
            cursor_hidden: false,
            audio_spectrum: [0.0; 16],
        }
    }

    fn hide_cursor(&mut self) {
        if !self.cursor_hidden {
            unsafe {
                ShowCursor(false);
            }
            self.cursor_hidden = true;
        }
    }

    fn restore_cursor(&mut self) {
        if self.cursor_hidden {
            unsafe {
                ShowCursor(true);
            }
            self.cursor_hidden = false;
        }
    }

    pub fn set_audio_spectrum(&mut self, bands: &[f32; 16]) {
        for (dst, &src) in self.audio_spectrum.iter_mut().zip(bands.iter()) {
            *dst = if src.is_finite() {
                src.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
    }

    pub fn audio_spectrum(&self) -> &[f32; 16] {
        &self.audio_spectrum
    }

    pub fn replace_device(&mut self, device: Arc<RenderDevice>) {
        self.restore_cursor();
        self.device = device;
        self.surfaces.clear();
        self.render_cache = ScreensaverRenderCache::default();
        self.state = ScreensaverState::Inactive;
        self.progress = 0.0;
        self.manual_trigger = false;
        self.last_cursor = None;
        self.last_render_at = None;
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
        self.last_render_at = None;
        self.hide_cursor();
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
            WM_KEYDOWN | WM_SYSKEYDOWN | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN
            | WM_MOUSEWHEEL => {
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

    pub fn poll_idle_trigger(
        &mut self,
        cfg: &MiniGlassConfig,
        monitors: &[MonitorInfo],
        media: &MediaSnapshot,
        fullscreen_active: bool,
        audio_playing: bool,
    ) -> Result<bool> {
        if !cfg.screensaver.enabled && !self.manual_trigger {
            if self.is_active() {
                self.restore_cursor();
                self.surfaces.clear();
                self.state = ScreensaverState::Inactive;
                self.last_render_at = None;
            }
            return Ok(false);
        }

        let blocked_fs = cfg.screensaver.block_on_fullscreen && fullscreen_active;
        let blocked_media =
            cfg.screensaver.block_on_media_playback && (media.is_playing || audio_playing);
        if blocked_fs || blocked_media {
            self.last_block_at = Some(Instant::now());
            if !self.manual_trigger && self.state == ScreensaverState::FadingIn {
                self.wake_up();
            }
            return Ok(false);
        }

        if self.state == ScreensaverState::Inactive {
            let secs_since_block = self.last_block_at.map(|t| t.elapsed().as_secs_f32());
            let effective_idle = effective_idle_seconds(system_idle_seconds(), secs_since_block);
            if effective_idle >= cfg.screensaver.idle_timeout_seconds.max(15) as f32 {
                if cfg.screensaver.block_on_fullscreen && is_any_monitor_fullscreen() {
                    self.last_block_at = Some(Instant::now());
                    return Ok(false);
                }
                self.enter(cfg, monitors)?;
                return Ok(true);
            }
        }
        Ok(false)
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
        audio_playing: bool,
    ) -> Result<bool> {
        self.poll_idle_trigger(cfg, monitors, media, fullscreen_active, audio_playing)?;

        if self.state == ScreensaverState::Inactive {
            return Ok(false);
        }

        let dur = (cfg.screensaver.transition_duration_ms.max(250) as f32) / 1000.0;
        let animating = match self.state {
            ScreensaverState::FadingIn => {
                self.progress = (self.progress + dt.max(0.0) / dur).min(1.0);
                if self.progress >= 1.0 {
                    self.state = ScreensaverState::Active;
                    // Free the captured desktop backdrop texture once pure OLED black is reached.
                    for ss in &mut self.surfaces {
                        ss.surface.backdrop_srv = None;
                    }
                }
                true
            }
            ScreensaverState::FadingOut => {
                self.progress = (self.progress - dt.max(0.0) / (dur * 0.58)).max(0.0);
                if self.progress <= 0.0 {
                    self.state = ScreensaverState::Inactive;
                    self.restore_cursor();
                    self.surfaces.clear();
                    self.last_render_at = None;
                    return Ok(false);
                }
                true
            }
            ScreensaverState::Active => {
                let has_live_audio =
                    cfg.enable_audio_visualizer && self.audio_spectrum.iter().any(|&v| v > 0.005);
                let min_interval = if has_live_audio {
                    Duration::from_millis(16)
                } else {
                    Duration::from_millis(33)
                };
                if self
                    .last_render_at
                    .is_some_and(|t| t.elapsed() < min_interval)
                {
                    return Ok(true);
                }
                true
            }
            ScreensaverState::Inactive => false,
        };

        self.last_render_at = Some(Instant::now());

        let eased = ease_in_out_cubic(self.progress);
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let clock_str = format!("{:02}:{:02}", st.wHour, st.wMinute);
        let date_str = format_oled_date(&st, cfg.language);
        let seconds_frac = (st.wSecond as f32 + st.wMilliseconds as f32 / 1000.0) / 60.0;

        let effective_spectrum = if cfg.enable_audio_visualizer {
            self.audio_spectrum
        } else {
            [0.0; 16]
        };

        let render_cache = &mut self.render_cache;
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
            let outcome = ss.surface.render_frame_deferred_commit(&panels, |ctx, dip_w, dip_h| {
                draw_screensaver_d2d(
                    ctx,
                    &dwrite,
                    &d2d_factory,
                    render_cache,
                    dip_w,
                    dip_h,
                    cfg,
                    accent,
                    media,
                    &effective_spectrum,
                    orbit,
                    time_sec,
                    seconds_frac,
                    eased,
                    &clock_str,
                    &date_str,
                );
            })?;
            if outcome == miniglass_render::RenderOutcome::DeviceLost {
                break;
            }
        }

        Ok(animating)
    }
}

pub fn format_oled_date(st: &SYSTEMTIME, lang: Language) -> String {
    let dow = weekday_short_name(lang, st.wDayOfWeek);
    let mon = month_short_name(lang, st.wMonth);
    if dow.is_empty() || mon.is_empty() {
        format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
    } else {
        format!("{dow}, {:02} {mon}", st.wDay)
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

    #[test]
    fn format_oled_date_produces_readable_day_and_month() {
        let st = SYSTEMTIME {
            wYear: 2026,
            wMonth: 12,
            wDayOfWeek: 2,
            wDay: 1,
            ..Default::default()
        };
        assert_eq!(format_oled_date(&st, Language::En), "Tue, 01 Dec");
        let es = format_oled_date(&st, Language::Es);
        assert!(es.contains("01"));
    }

    #[test]
    fn effective_idle_resets_after_media_or_fullscreen_block() {
        // Without any prior media/fullscreen block, input idle passes through unchanged
        assert_eq!(effective_idle_seconds(420.0, None), 420.0);
        // Active block or block lifted 5s ago caps effective idle even if no mouse/keyboard input occurred for 10m
        assert_eq!(effective_idle_seconds(600.0, Some(0.0)), 0.0);
        assert_eq!(effective_idle_seconds(600.0, Some(5.0)), 5.0);
        // Recent user input wins when smaller than time elapsed since block ended
        assert_eq!(effective_idle_seconds(12.0, Some(300.0)), 12.0);
    }

    #[test]
    fn oled_luminance_cap_enforces_max_brightness() {
        let c = cap_oled_color([1.0, 0.8, 0.5], 0.4, 0.9);
        assert!(c[0] <= 0.401 && c[1] <= 0.321 && c[2] <= 0.201);
        assert!((c[3] - 0.9).abs() < 1e-4);
    }

    #[test]
    fn audio_spectrum_setter_sanitizes_and_clamps_bands() {
        let dev = RenderDevice::new().expect("render device");
        let mut ctrl = ScreensaverController::new(dev);

        let mut bands = [0.0f32; 16];
        bands[0] = -1.0;
        bands[4] = 0.72;
        bands[8] = 2.5;
        bands[15] = f32::INFINITY;
        ctrl.set_audio_spectrum(&bands);

        assert_eq!(ctrl.audio_spectrum()[0], 0.0);
        assert!((ctrl.audio_spectrum()[4] - 0.72).abs() < 1e-5);
        assert_eq!(ctrl.audio_spectrum()[8], 1.0);
        assert_eq!(ctrl.audio_spectrum()[15], 0.0);
    }
}
