use anyhow::Result;
use std::sync::Arc;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1Factory1};
use windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_RBUTTONDOWN};

use miniglass_core::{
    MediaSnapshot, MiniGlassConfig, MonitorInfo, ThemeId, ThemeTokens,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    draw_glass_pill, draw_hairline_h, draw_music_icon, draw_progress_bar, draw_text,
    draw_text_centered, ease_in_out_cubic, render_offscreen_glass_bgra, CompositionSurface,
    GlassUniforms, RenderDevice, WindowPlacement,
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
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let clock_str = format!("{:02}:{:02}", st.wHour, st.wMinute);
        let date_str = format_oled_date(&st);

        for ss in &mut self.surfaces {
            let sw = ss.surface.width as f32;
            let sh = ss.surface.height as f32;
            let scale = ss.monitor.scale_factor;
            let orbit = if cfg.screensaver.oled_pixel_shift {
                compute_oled_orbit(time_sec, (sw / scale) * 0.14, (sh / scale) * 0.12)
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
        let eased = ease_in_out_cubic(progress.clamp(0.0, 1.0));
        let orbit = if cfg.screensaver.oled_pixel_shift {
            compute_oled_orbit(time_sec, width_dip as f32 * 0.06, height_dip as f32 * 0.05)
        } else {
            [0.0, 0.0]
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

fn has_media_card(cfg: &MiniGlassConfig, media: &MediaSnapshot) -> bool {
    cfg.screensaver.show_media && media.active && !media.title.is_empty()
}

fn card_size_dip(cfg: &MiniGlassConfig, media: &MediaSnapshot) -> (f32, f32) {
    let show_clock = cfg.screensaver.show_clock;
    let show_media = has_media_card(cfg, media);
    match (show_clock, show_media) {
        (true, true) => (376.0, 212.0),
        (true, false) => (340.0, 134.0),
        (false, true) => (360.0, 100.0),
        (false, false) => (260.0, 88.0),
    }
}

#[allow(clippy::too_many_arguments)]
fn make_screensaver_panels(
    sw: f32,
    sh: f32,
    scale: f32,
    cfg: &MiniGlassConfig,
    accent: [f32; 4],
    media: &MediaSnapshot,
    orbit: [f32; 2],
    time_sec: f32,
    eased: f32,
) -> [GlassUniforms; 2] {
    let oled_tokens = ThemeTokens::from_preset(ThemeId::OledPure);
    let bright = cfg.screensaver.max_brightness.clamp(0.15, 1.0);
    let (cw, ch) = card_size_dip(cfg, media);
    let card_w_px = cw * scale;
    let card_h_px = ch * scale;
    let cx_px = (sw - card_w_px) * 0.5 + orbit[0] * scale;
    let cy_px = (sh - card_h_px) * 0.5 + orbit[1] * scale;

    // Dissolve smoothly from the blurred live desktop into true #000000 OLED canvas.
    // Zero accent/specular on the backdrop quad prevents edge glow on OLED panels.
    let mut bg_dissolve = make_glass_uniforms_from_theme(
        &oled_tokens,
        [0.0; 4],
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
    bg_dissolve.noise_dither = if eased >= 0.999 { 0.0 } else { 1.0 / 255.0 };
    bg_dissolve.blur_mix = eased;

    let mut glass = make_glass_uniforms_from_theme(
        &oled_tokens,
        [
            accent[0] * bright,
            accent[1] * bright,
            accent[2] * bright,
            0.36 * eased,
        ],
        sw,
        sh,
        [cx_px, cy_px, card_w_px, card_h_px],
        26.0 * scale,
        time_sec,
        0.0,
        [cx_px + card_w_px * 0.5, cy_px + card_h_px * 0.5],
    );
    glass.tint_color = [0.008, 0.010, 0.014, 0.92 * eased];
    glass.specular_color = [
        0.68 * bright,
        0.74 * bright,
        0.84 * bright,
        0.13 * eased,
    ];
    glass.refraction_strength = 0.14 * (1.0 - eased * 0.75);
    glass.chromatic_strength = 0.0;

    [bg_dissolve, glass]
}

#[allow(clippy::too_many_arguments)]
fn draw_screensaver_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    cfg: &MiniGlassConfig,
    accent: [f32; 4],
    media: &MediaSnapshot,
    orbit: [f32; 2],
    eased: f32,
    clock_str: &str,
    date_str: &str,
) {
    let bright = cfg.screensaver.max_brightness.clamp(0.15, 1.0);
    let (cw, ch) = card_size_dip(cfg, media);
    let cx = (dip_w - cw) * 0.5 + orbit[0];
    let cy = (dip_h - ch) * 0.5 + orbit[1];

    // Low-luminance hairline outline around floating OLED Liquid Glass card
    draw_glass_pill(
        ctx,
        [cx, cy, cw, ch],
        26.0,
        [0.0; 4],
        [1.0, 1.0, 1.0, 0.11 * bright * eased],
        0.9,
    );

    let show_clock = cfg.screensaver.show_clock;
    let show_media = has_media_card(cfg, media);

    if show_clock {
        draw_text_centered(
            ctx,
            dwrite,
            clock_str,
            [cx, cy + 16.0, cw, 62.0],
            54.0,
            600,
            [0.92 * bright, 0.94 * bright, 0.98 * bright, 0.94 * eased],
        );
        draw_text_centered(
            ctx,
            dwrite,
            date_str,
            [cx, cy + 82.0, cw, 22.0],
            13.5,
            500,
            [
                accent[0] * bright,
                accent[1] * bright,
                accent[2] * bright,
                0.86 * eased,
            ],
        );
    }

    if show_media {
        let media_y = if show_clock {
            draw_hairline_h(
                ctx,
                cx + 28.0,
                cy + 116.0,
                cw - 56.0,
                [1.0, 1.0, 1.0, 0.08 * bright * eased],
            );
            cy + 128.0
        } else {
            cy + 20.0
        };
        let card_x = cx + 22.0;
        let card_w = cw - 44.0;
        let card_h = 60.0;
        draw_glass_pill(
            ctx,
            [card_x, media_y, card_w, card_h],
            14.0,
            [1.0, 1.0, 1.0, 0.032 * eased],
            [1.0, 1.0, 1.0, 0.075 * bright * eased],
            0.8,
        );

        let badge = [card_x + 11.0, media_y + 10.0, 32.0, 32.0];
        draw_glass_pill(
            ctx,
            badge,
            9.0,
            [
                accent[0] * bright,
                accent[1] * bright,
                accent[2] * bright,
                0.18 * eased,
            ],
            [
                accent[0] * bright,
                accent[1] * bright,
                accent[2] * bright,
                0.28 * eased,
            ],
            0.8,
        );
        draw_music_icon(
            ctx,
            d2d_factory,
            [badge[0] + 5.0, badge[1] + 5.0, 22.0, 22.0],
            [
                accent[0] * bright,
                accent[1] * bright,
                accent[2] * bright,
                0.92 * eased,
            ],
        );

        let text_x = badge[0] + badge[2] + 11.0;
        let text_w = (card_x + card_w - 14.0 - text_x).max(40.0);
        draw_text(
            ctx,
            dwrite,
            &media.title,
            [text_x, media_y + 9.0, text_w, 18.0],
            12.5,
            600,
            [0.90 * bright, 0.93 * bright, 0.97 * bright, 0.92 * eased],
            false,
            false,
        );
        if !media.artist.is_empty() {
            draw_text(
                ctx,
                dwrite,
                &media.artist,
                [text_x, media_y + 27.0, text_w, 16.0],
                11.0,
                400,
                [0.64 * bright, 0.68 * bright, 0.75 * bright, 0.78 * eased],
                false,
                false,
            );
        }
        if media.duration_sec > 0.5 {
            let pct = (media.position_sec / media.duration_sec).clamp(0.0, 1.0) as f32;
            draw_progress_bar(
                ctx,
                [card_x + 12.0, media_y + card_h - 6.5, card_w - 24.0, 2.5],
                pct,
                [1.0, 1.0, 1.0, 0.08 * bright * eased],
                [
                    accent[0] * bright,
                    accent[1] * bright,
                    accent[2] * bright,
                    0.80 * eased,
                ],
            );
        }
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
        assert_eq!(format_oled_date(&st), "Tue, 01 Dec");
    }
}
