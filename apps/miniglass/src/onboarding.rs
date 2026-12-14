use anyhow::Result;
use std::sync::Arc;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT,
};
use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;

use miniglass_core::config::LauncherHotkeyMode;
use miniglass_core::i18n::{tr, Language};
use miniglass_core::{
    cursor_monitor, glass_presets_for_theme, recommended_glass_preset, MiniGlassConfig,
    MonitorInfo, ThemeId, ThemeTokens,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, draw_brand_mark, draw_close_icon, draw_glass_pill, draw_hairline_h,
    draw_text, draw_text_centered, hairline_color, surface_fill, CompositionSurface, RenderDevice,
    SharedBackdrop, SpringValue, UiTokens, WindowPlacement,
};

const WIZARD_W_DIP: f32 = 640.0;
const WIZARD_H_DIP: f32 = 490.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingStep {
    Language = 0,
    ThemeOpacity = 1,
    TaskbarLauncher = 2,
}

impl OnboardingStep {
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn next(self) -> Self {
        match self {
            Self::Language => Self::ThemeOpacity,
            Self::ThemeOpacity => Self::TaskbarLauncher,
            Self::TaskbarLauncher => Self::TaskbarLauncher,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Language => Self::Language,
            Self::ThemeOpacity => Self::Language,
            Self::TaskbarLauncher => Self::ThemeOpacity,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingEvent {
    None,
    ConfigChanged,
    Completed,
    Skipped,
}

#[derive(Debug, Clone)]
enum HitAction {
    Close,
    Skip,
    Back,
    Next,
    Finish,
    SetLanguage(Language),
    SetTheme(ThemeId),
    ApplyGlassPreset(usize),
    OpacitySlider { track_x: f32, track_w: f32 },
    ToggleHideTaskbar,
    ToggleWinKeyLauncher,
}

struct HitZone {
    rect: [f32; 4],
    action: HitAction,
}

pub struct OnboardingWindow {
    device: Arc<RenderDevice>,
    surface: Option<CompositionSurface>,
    is_open: bool,
    is_closing: bool,
    open_spring: SpringValue,
    step: OnboardingStep,
    scale: f32,
    win_pos: [i32; 2],
    cursor_dip: Option<[f32; 2]>,
    dragging_slider: Option<(f32, f32)>,
    hits: Vec<HitZone>,
    cached_backdrops: Vec<(MonitorInfo, SharedBackdrop)>,
    dirty: bool,
    last_hovered: Option<usize>,
}

impl OnboardingWindow {
    pub fn new(device: Arc<RenderDevice>) -> Self {
        Self {
            device,
            surface: None,
            is_open: false,
            is_closing: false,
            open_spring: SpringValue::with_params(0.0, 360.0, 26.0),
            step: OnboardingStep::Language,
            scale: 1.0,
            win_pos: [160, 120],
            cursor_dip: None,
            dragging_slider: None,
            hits: Vec::new(),
            cached_backdrops: Vec::new(),
            dirty: true,
            last_hovered: None,
        }
    }

    pub fn replace_device(&mut self, device: Arc<RenderDevice>) {
        self.finish_close();
        self.device = device;
        self.surface = None;
        self.cached_backdrops.clear();
        self.dirty = true;
    }

    pub fn is_open(&self) -> bool {
        self.is_open && !self.is_closing
    }

    pub fn needs_render(&self) -> bool {
        self.is_open
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn step(&self) -> OnboardingStep {
        self.step
    }

    pub fn hwnd(&self) -> Option<HWND> {
        if self.is_open {
            self.surface.as_ref().map(|s| s.hwnd)
        } else {
            None
        }
    }

    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.hwnd.0 as isize == hwnd_raw)
    }

    pub fn apply_monitor_backdrops(&mut self, backdrops: &[(MonitorInfo, SharedBackdrop)]) {
        self.cached_backdrops = backdrops.to_vec();
        if !self.is_open() || backdrops.is_empty() {
            return;
        }
        let Some(surf) = &mut self.surface else {
            return;
        };
        let cx = self.win_pos[0] + (surf.width as i32) / 2;
        let cy = self.win_pos[1] + (surf.height as i32) / 2;
        if let Some((_, bd)) = backdrops
            .iter()
            .find(|(m, _)| m.contains_point(cx, cy))
            .or_else(|| backdrops.first())
        {
            surf.set_shared_backdrop(
                bd,
                self.win_pos[0],
                self.win_pos[1],
                surf.width as i32,
                surf.height as i32,
            );
            self.dirty = true;
        }
    }

    pub fn open(&mut self, monitors: &[MonitorInfo]) -> Result<()> {
        self.step = OnboardingStep::Language;
        let cur_mon = cursor_monitor();
        let mon = cur_mon.as_ref().or_else(|| monitors.first());
        self.scale = mon.map(|m| m.scale_factor).unwrap_or(1.0).max(0.5);
        let w = (WIZARD_W_DIP * self.scale).round() as i32;
        let h = (WIZARD_H_DIP * self.scale).round() as i32;
        if let Some(m) = mon {
            self.win_pos = [
                m.work_x + (m.work_width - w) / 2,
                m.work_y + (m.work_height - h) / 2,
            ];
        }

        self.is_closing = false;
        self.is_open = true;
        self.open_spring = SpringValue::with_params(0.0, 360.0, 26.0);
        self.open_spring.set_target(1.0);
        self.dragging_slider = None;

        let existing_surface = self.surface.is_some();
        if existing_surface {
            if let Some(surf) = &mut self.surface {
                surf.set_bounds(self.win_pos[0], self.win_pos[1], w, h, self.scale)?;
            }
            self.bind_backdrop_to_surface();
            if let Some(surf) = &mut self.surface {
                surf.show();
                unsafe {
                    let _ = SetForegroundWindow(surf.hwnd);
                }
            }
        } else {
            let mut surf = CompositionSurface::new(
                self.device.clone(),
                "MiniGlassOnboardingWindow",
                "Welcome to MiniGlass",
                WindowPlacement {
                    x: self.win_pos[0],
                    y: self.win_pos[1],
                    width: w,
                    height: h,
                    topmost: true,
                    click_through: false,
                    no_activate: false,
                },
                self.scale,
                None,
            )?;
            let _ = surf.render_frame(&[], |_, _, _| {});
            surf.show();
            unsafe {
                let _ = SetForegroundWindow(surf.hwnd);
            }
            self.surface = Some(surf);
            self.bind_backdrop_to_surface();
        }
        self.dirty = true;
        self.last_hovered = None;
        Ok(())
    }

    fn bind_backdrop_to_surface(&mut self) {
        let Some(surf) = &mut self.surface else {
            return;
        };
        let cx = self.win_pos[0] + (surf.width as i32) / 2;
        let cy = self.win_pos[1] + (surf.height as i32) / 2;
        if let Some((_, bd)) = self
            .cached_backdrops
            .iter()
            .find(|(m, _)| m.contains_point(cx, cy))
            .or_else(|| self.cached_backdrops.first())
        {
            surf.set_shared_backdrop(
                bd,
                self.win_pos[0],
                self.win_pos[1],
                surf.width as i32,
                surf.height as i32,
            );
        } else {
            surf.refresh_backdrop_blur(2);
        }
    }

    pub fn close(&mut self) {
        if !self.is_open {
            return;
        }
        self.dragging_slider = None;
        self.is_closing = true;
        self.open_spring.set_target(0.0);
        self.dirty = true;
    }

    fn finish_close(&mut self) {
        self.is_open = false;
        self.is_closing = false;
        self.dragging_slider = None;
        self.hits.clear();
        if let Some(surf) = &mut self.surface {
            surf.hide();
        }
    }

    fn opacity_from_x(dip_x: f32, track_x: f32, track_w: f32) -> f32 {
        let t = ((dip_x - track_x) / track_w.max(1.0)).clamp(0.0, 1.0);
        ((t * 100.0).round() / 100.0).clamp(0.15, 1.0)
    }

    fn apply_master_opacity(cfg: &mut MiniGlassConfig, value: f32) -> bool {
        let clamped = value.clamp(0.15, 1.0);
        if (cfg.glass.master - clamped).abs() > 0.004 || !cfg.glass.sync_all {
            cfg.glass.sync_all = true;
            cfg.glass.master = clamped;
            cfg.glass.dock = clamped;
            cfg.glass.widgets = clamped;
            cfg.glass.launcher = clamped;
            cfg.glass.popups = clamped;
            cfg.glass.context_menu = clamped;
            cfg.glass.settings = clamped;
            true
        } else {
            false
        }
    }

    pub fn on_mouse_move(
        &mut self,
        px: i32,
        py: i32,
        cfg: &mut MiniGlassConfig,
    ) -> OnboardingEvent {
        if !self.is_open() {
            return OnboardingEvent::None;
        }
        let dip = [px as f32 / self.scale, py as f32 / self.scale];
        self.cursor_dip = Some(dip);

        if let Some((track_x, track_w)) = self.dragging_slider {
            let val = Self::opacity_from_x(dip[0], track_x, track_w);
            if Self::apply_master_opacity(cfg, val) {
                self.dirty = true;
                return OnboardingEvent::ConfigChanged;
            }
            return OnboardingEvent::None;
        }

        let hovered = self.hits.iter().position(|h| pt_in(Some(dip), h.rect));
        if hovered != self.last_hovered {
            self.last_hovered = hovered;
            self.dirty = true;
        }
        OnboardingEvent::None
    }

    pub fn on_mouse_down(
        &mut self,
        px: i32,
        py: i32,
        cfg: &mut MiniGlassConfig,
    ) -> OnboardingEvent {
        if !self.is_open() {
            return OnboardingEvent::None;
        }
        let dip = [px as f32 / self.scale, py as f32 / self.scale];
        self.cursor_dip = Some(dip);

        let clicked = self
            .hits
            .iter()
            .rev()
            .find(|h| pt_in(Some(dip), h.rect))
            .map(|h| h.action.clone());

        let Some(action) = clicked else {
            return OnboardingEvent::None;
        };

        self.dirty = true;
        match action {
            HitAction::Close | HitAction::Skip => {
                cfg.onboarding_completed = true;
                self.close();
                OnboardingEvent::Skipped
            }
            HitAction::Back => {
                self.step = self.step.prev();
                OnboardingEvent::None
            }
            HitAction::Next => {
                self.step = self.step.next();
                OnboardingEvent::None
            }
            HitAction::Finish => {
                cfg.onboarding_completed = true;
                self.close();
                OnboardingEvent::Completed
            }
            HitAction::SetLanguage(lang) => {
                cfg.language = lang;
                OnboardingEvent::ConfigChanged
            }
            HitAction::SetTheme(theme) => {
                cfg.theme = theme;
                cfg.active_custom_theme = None;
                cfg.glass = recommended_glass_preset(theme).to_glass_config();
                OnboardingEvent::ConfigChanged
            }
            HitAction::ApplyGlassPreset(idx) => {
                if let Some(preset) = glass_presets_for_theme(cfg.theme).get(idx) {
                    cfg.glass = preset.to_glass_config();
                }
                OnboardingEvent::ConfigChanged
            }
            HitAction::OpacitySlider { track_x, track_w } => {
                self.dragging_slider = Some((track_x, track_w));
                if let Some(surf) = &self.surface {
                    unsafe {
                        SetCapture(surf.hwnd);
                    }
                }
                let val = Self::opacity_from_x(dip[0], track_x, track_w);
                if Self::apply_master_opacity(cfg, val) {
                    OnboardingEvent::ConfigChanged
                } else {
                    OnboardingEvent::None
                }
            }
            HitAction::ToggleHideTaskbar => {
                cfg.taskbar.hide_native = !cfg.taskbar.hide_native;
                OnboardingEvent::ConfigChanged
            }
            HitAction::ToggleWinKeyLauncher => {
                cfg.launcher.hotkey_mode = match cfg.launcher.hotkey_mode {
                    LauncherHotkeyMode::WinKeySolo | LauncherHotkeyMode::Both => {
                        LauncherHotkeyMode::AltSpace
                    }
                    LauncherHotkeyMode::AltSpace => LauncherHotkeyMode::WinKeySolo,
                };
                OnboardingEvent::ConfigChanged
            }
        }
    }

    pub fn on_mouse_up(&mut self) {
        if self.dragging_slider.take().is_some() {
            unsafe {
                let _ = ReleaseCapture();
            }
            self.dirty = true;
        }
    }

    pub fn on_key_down(&mut self, vk: u32, cfg: &mut MiniGlassConfig) -> OnboardingEvent {
        if !self.is_open() {
            return OnboardingEvent::None;
        }
        self.dirty = true;
        if vk == VK_ESCAPE.0 as u32 {
            cfg.onboarding_completed = true;
            self.close();
            return OnboardingEvent::Skipped;
        }
        if vk == VK_RIGHT.0 as u32 || vk == VK_RETURN.0 as u32 {
            if self.step == OnboardingStep::TaskbarLauncher {
                cfg.onboarding_completed = true;
                self.close();
                return OnboardingEvent::Completed;
            }
            self.step = self.step.next();
            return OnboardingEvent::None;
        }
        if vk == VK_LEFT.0 as u32 {
            self.step = self.step.prev();
        }
        OnboardingEvent::None
    }

    pub fn render(
        &mut self,
        cfg: &MiniGlassConfig,
        tokens: &ThemeTokens,
        accent: [f32; 4],
        dt: f32,
        time_sec: f32,
    ) -> Result<bool> {
        if !self.is_open {
            return Ok(false);
        }

        let animating = self.open_spring.step(dt);
        if self.is_closing && self.open_spring.value <= 0.02 {
            self.finish_close();
            return Ok(false);
        }

        if !self.dirty && !animating {
            return Ok(false);
        }
        self.dirty = false;

        let Some(surf) = &mut self.surface else {
            return Ok(false);
        };

        let sw = surf.width as f32;
        let sh = surf.height as f32;
        let scale = self.scale;
        let pad = UiTokens::SHADOW_PAD;
        let win_w = sw / scale - pad * 2.0;
        let win_h = sh / scale - pad * 2.0;

        let mut uni = make_glass_uniforms_from_theme(
            tokens,
            accent,
            sw,
            sh,
            [
                pad * scale,
                pad * scale,
                (win_w * scale).max(16.0),
                (win_h * scale).max(16.0),
            ],
            22.0 * scale,
            time_sec,
            0.12,
            [sw * 0.25, sh * 0.15],
        );
        apply_surface_opacity(&mut uni, tokens, cfg.glass.effective_settings());
        let alpha_scale = self.open_spring.value.clamp(0.0, 1.0);
        uni.tint_color[3] *= alpha_scale;
        uni.specular_color[3] *= alpha_scale;
        uni.accent_color[3] *= alpha_scale;
        uni.blur_mix *= alpha_scale;

        let dwrite = surf.device.dwrite_factory.clone();
        let d2d_factory = surf.device.d2d_factory.clone();
        let lang = cfg.language;
        let step = self.step;
        let cursor = self.cursor_dip;
        let mut new_hits: Vec<HitZone> = Vec::with_capacity(24);

        surf.render_frame(&[uni], |ctx, _w_dip, _h_dip| {
            let dwrite = &dwrite;
            let d2d_factory = &d2d_factory;
            let x0 = pad;
            let y0 = pad;

            // Header
            draw_brand_mark(
                ctx,
                [x0 + 24.0, y0 + 22.0, 26.0, 26.0],
                accent,
                tokens.specular,
            );
            draw_text(
                ctx,
                dwrite,
                tr(lang, "onboarding.title"),
                [x0 + 58.0, y0 + 20.0, win_w - 120.0, 24.0],
                18.0,
                700,
                tokens.text_primary,
                false,
                false,
            );
            let step_subtitle = match step {
                OnboardingStep::Language => tr(lang, "onboarding.step_language"),
                OnboardingStep::ThemeOpacity => tr(lang, "onboarding.step_theme"),
                OnboardingStep::TaskbarLauncher => tr(lang, "onboarding.step_taskbar"),
            };
            draw_text(
                ctx,
                dwrite,
                step_subtitle,
                [x0 + 58.0, y0 + 44.0, win_w - 120.0, 18.0],
                12.2,
                500,
                tokens.text_secondary,
                false,
                false,
            );

            // Close button
            let close_r = [x0 + win_w - 44.0, y0 + 18.0, 28.0, 28.0];
            let close_hov = pt_in(cursor, close_r);
            draw_glass_pill(
                ctx,
                close_r,
                9.0,
                surface_fill(tokens, if close_hov { 0.16 } else { 0.08 }),
                hairline_color(tokens, 0.14),
                0.7,
            );
            draw_close_icon(
                ctx,
                d2d_factory,
                [close_r[0] + 6.0, close_r[1] + 6.0, 16.0, 16.0],
                tokens.text_primary,
            );
            new_hits.push(HitZone {
                rect: close_r,
                action: HitAction::Close,
            });

            draw_hairline_h(
                ctx,
                x0 + 20.0,
                y0 + 74.0,
                win_w - 40.0,
                hairline_color(tokens, 0.14),
            );

            // Body
            let bx = x0 + 24.0;
            let by = y0 + 90.0;
            let bw = win_w - 48.0;

            match step {
                OnboardingStep::Language => {
                    let langs = Language::all();
                    let cols = 3usize;
                    let gap = 10.0;
                    let pill_w = (bw - gap * (cols as f32 - 1.0)) / cols as f32;
                    let pill_h = 44.0;
                    for (i, &item) in langs.iter().enumerate() {
                        let col = i % cols;
                        let row = i / cols;
                        let r = [
                            bx + col as f32 * (pill_w + gap),
                            by + row as f32 * (pill_h + gap),
                            pill_w,
                            pill_h,
                        ];
                        let selected = cfg.language == item;
                        let hov = pt_in(cursor, r);
                        let fill = if selected {
                            [accent[0], accent[1], accent[2], if tokens.dark { 0.28 } else { 0.18 }]
                        } else {
                            surface_fill(tokens, if hov { 0.13 } else { 0.07 })
                        };
                        let border = if selected {
                            [accent[0], accent[1], accent[2], 0.65]
                        } else {
                            hairline_color(tokens, if hov { 0.24 } else { 0.14 })
                        };
                        draw_glass_pill(ctx, r, 11.0, fill, border, if selected { 1.2 } else { 0.8 });
                        draw_text_centered(
                            ctx,
                            dwrite,
                            item.display_name(),
                            r,
                            13.0,
                            if selected { 700 } else { 500 },
                            tokens.text_primary,
                        );
                        new_hits.push(HitZone {
                            rect: r,
                            action: HitAction::SetLanguage(item),
                        });
                    }
                }
                OnboardingStep::ThemeOpacity => {
                    // 4 built-in themes
                    let themes = ThemeId::all();
                    let gap = 10.0;
                    let card_w = (bw - gap * 3.0) / 4.0;
                    let card_h = 84.0;
                    for (i, &tid) in themes.iter().enumerate() {
                        let r = [bx + i as f32 * (card_w + gap), by, card_w, card_h];
                        let selected = cfg.theme == tid && cfg.active_custom_theme.is_none();
                        let hov = pt_in(cursor, r);
                        let preview = ThemeTokens::from_preset(tid);
                        let fill = if selected {
                            [accent[0], accent[1], accent[2], if tokens.dark { 0.26 } else { 0.16 }]
                        } else {
                            surface_fill(tokens, if hov { 0.13 } else { 0.07 })
                        };
                        let border = if selected {
                            [accent[0], accent[1], accent[2], 0.7]
                        } else {
                            hairline_color(tokens, 0.14)
                        };
                        draw_glass_pill(ctx, r, 12.0, fill, border, if selected { 1.2 } else { 0.8 });
                        // Color swatch preview inside card
                        draw_glass_pill(
                            ctx,
                            [r[0] + 12.0, r[1] + 12.0, r[2] - 24.0, 28.0],
                            7.0,
                            [preview.tint[0], preview.tint[1], preview.tint[2], 0.92],
                            preview.specular,
                            0.9,
                        );
                        draw_text_centered(
                            ctx,
                            dwrite,
                            tid.display_name(),
                            [r[0] + 4.0, r[1] + 48.0, r[2] - 8.0, 26.0],
                            12.0,
                            if selected { 700 } else { 500 },
                            tokens.text_primary,
                        );
                        new_hits.push(HitZone {
                            rect: r,
                            action: HitAction::SetTheme(tid),
                        });
                    }

                    // Glass presets for chosen theme
                    let presets = glass_presets_for_theme(cfg.theme);
                    let py = by + card_h + 18.0;
                    let pw = (bw - gap * 2.0) / 3.0;
                    let ph = 56.0;
                    for (idx, preset) in presets.iter().enumerate() {
                        let r = [bx + idx as f32 * (pw + gap), py, pw, ph];
                        let active = preset.matches(&cfg.glass);
                        let hov = pt_in(cursor, r);
                        let fill = if active {
                            [accent[0], accent[1], accent[2], if tokens.dark { 0.24 } else { 0.15 }]
                        } else {
                            surface_fill(tokens, if hov { 0.12 } else { 0.07 })
                        };
                        let border = if active {
                            [accent[0], accent[1], accent[2], 0.55]
                        } else {
                            hairline_color(tokens, 0.14)
                        };
                        draw_glass_pill(ctx, r, 10.0, fill, border, 0.9);
                        draw_text(
                            ctx,
                            dwrite,
                            preset.name,
                            [r[0] + 10.0, r[1] + 10.0, r[2] - 20.0, 18.0],
                            12.2,
                            600,
                            tokens.text_primary,
                            false,
                            false,
                        );
                        draw_text(
                            ctx,
                            dwrite,
                            preset.subtitle,
                            [r[0] + 10.0, r[1] + 30.0, r[2] - 20.0, 18.0],
                            10.2,
                            400,
                            tokens.text_secondary,
                            false,
                            true,
                        );
                        new_hits.push(HitZone {
                            rect: r,
                            action: HitAction::ApplyGlassPreset(idx),
                        });
                    }

                    // Master opacity slider
                    let sy = py + ph + 24.0;
                    let op = cfg.glass.master.clamp(0.15, 1.0);
                    let pct = format!("{}%", (op * 100.0).round() as u32);
                    draw_text(
                        ctx,
                        dwrite,
                        tr(lang, "themes.glass_opacity"),
                        [bx, sy, bw - 70.0, 20.0],
                        13.0,
                        600,
                        tokens.text_primary,
                        false,
                        false,
                    );
                    draw_text(
                        ctx,
                        dwrite,
                        &pct,
                        [bx + bw - 64.0, sy, 64.0, 20.0],
                        12.8,
                        700,
                        accent,
                        true,
                        false,
                    );
                    let track_y = sy + 30.0;
                    let track_h = 8.0;
                    draw_glass_pill(
                        ctx,
                        [bx, track_y, bw, track_h],
                        4.0,
                        surface_fill(tokens, 0.14),
                        hairline_color(tokens, 0.14),
                        0.6,
                    );
                    draw_glass_pill(
                        ctx,
                        [bx, track_y, (bw * op).max(track_h), track_h],
                        4.0,
                        accent,
                        [0.0; 4],
                        0.0,
                    );
                    let knob = 16.0;
                    let kx = (bx + bw * op - knob * 0.5).clamp(bx, bx + bw - knob);
                    draw_glass_pill(
                        ctx,
                        [kx, track_y - 4.0, knob, knob],
                        8.0,
                        [0.98, 0.99, 1.0, 0.98],
                        hairline_color(tokens, 0.30),
                        0.9,
                    );
                    new_hits.push(HitZone {
                        rect: [bx - 4.0, track_y - 10.0, bw + 8.0, 28.0],
                        action: HitAction::OpacitySlider {
                            track_x: bx,
                            track_w: bw,
                        },
                    });
                }
                OnboardingStep::TaskbarLauncher => {
                    draw_text(
                        ctx,
                        dwrite,
                        tr(lang, "onboarding.taskbar_hint"),
                        [bx, by, bw, 36.0],
                        13.0,
                        500,
                        tokens.text_secondary,
                        false,
                        false,
                    );

                    // Toggle 1: Hide native Windows taskbar
                    let r1 = [bx, by + 48.0, bw, 60.0];
                    draw_toggle_card(
                        ctx,
                        dwrite,
                        r1,
                        tr(lang, "settings.hide_taskbar"),
                        tr(lang, "settings.hide_taskbar_desc"),
                        cfg.taskbar.hide_native,
                        pt_in(cursor, r1),
                        tokens,
                        accent,
                    );
                    new_hits.push(HitZone {
                        rect: r1,
                        action: HitAction::ToggleHideTaskbar,
                    });

                    // Toggle 2: Win key solo for Launcher
                    let win_key_on = !matches!(
                        cfg.launcher.hotkey_mode,
                        LauncherHotkeyMode::AltSpace
                    );
                    let r2 = [bx, by + 120.0, bw, 60.0];
                    draw_toggle_card(
                        ctx,
                        dwrite,
                        r2,
                        tr(lang, "launcher.hotkey"),
                        if win_key_on {
                            tr(lang, "onboarding.hotkey_win")
                        } else {
                            tr(lang, "onboarding.hotkey_alt_space")
                        },
                        win_key_on,
                        pt_in(cursor, r2),
                        tokens,
                        accent,
                    );
                    new_hits.push(HitZone {
                        rect: r2,
                        action: HitAction::ToggleWinKeyLauncher,
                    });

                    // Reversibility guarantee card
                    let r3 = [bx, by + 198.0, bw, 58.0];
                    draw_glass_pill(
                        ctx,
                        r3,
                        12.0,
                        [accent[0], accent[1], accent[2], if tokens.dark { 0.14 } else { 0.10 }],
                        [accent[0], accent[1], accent[2], 0.35],
                        0.9,
                    );
                    draw_text(
                        ctx,
                        dwrite,
                        tr(lang, "onboarding.reversible"),
                        [r3[0] + 16.0, r3[1] + 18.0, r3[2] - 32.0, 24.0],
                        12.6,
                        600,
                        tokens.text_primary,
                        false,
                        false,
                    );
                }
            }

            // Footer separator & controls
            let fy = y0 + win_h - 68.0;
            draw_hairline_h(
                ctx,
                x0 + 20.0,
                fy,
                win_w - 40.0,
                hairline_color(tokens, 0.14),
            );

            // Skip button (left)
            let skip_r = [bx, fy + 16.0, 96.0, 34.0];
            draw_footer_btn(
                ctx,
                dwrite,
                skip_r,
                tr(lang, "onboarding.skip"),
                false,
                pt_in(cursor, skip_r),
                tokens,
                accent,
            );
            new_hits.push(HitZone {
                rect: skip_r,
                action: HitAction::Skip,
            });

            // Step indicator dots (center)
            let dots_w = 3.0 * 10.0 + 2.0 * 10.0;
            let dx0 = x0 + (win_w - dots_w) * 0.5;
            let dy = fy + 28.0;
            for i in 0..3 {
                let active = i == step.index();
                let col = if active {
                    accent
                } else {
                    hairline_color(tokens, 0.25)
                };
                draw_glass_pill(
                    ctx,
                    [dx0 + i as f32 * 20.0, dy, if active { 18.0 } else { 8.0 }, 8.0],
                    4.0,
                    col,
                    [0.0; 4],
                    0.0,
                );
            }

            // Primary action (Next / Finish) on right
            let primary_r = [x0 + win_w - 24.0 - 116.0, fy + 16.0, 116.0, 34.0];
            let (primary_label, primary_action) = if step == OnboardingStep::TaskbarLauncher {
                (tr(lang, "onboarding.finish"), HitAction::Finish)
            } else {
                (tr(lang, "onboarding.next"), HitAction::Next)
            };
            draw_footer_btn(
                ctx,
                dwrite,
                primary_r,
                primary_label,
                true,
                pt_in(cursor, primary_r),
                tokens,
                accent,
            );
            new_hits.push(HitZone {
                rect: primary_r,
                action: primary_action,
            });

            // Back button (steps 2 & 3)
            if step != OnboardingStep::Language {
                let back_r = [primary_r[0] - 106.0, fy + 16.0, 96.0, 34.0];
                draw_footer_btn(
                    ctx,
                    dwrite,
                    back_r,
                    tr(lang, "onboarding.back"),
                    false,
                    pt_in(cursor, back_r),
                    tokens,
                    accent,
                );
                new_hits.push(HitZone {
                    rect: back_r,
                    action: HitAction::Back,
                });
            }
        })?;

        self.hits = new_hits;
        Ok(animating)
    }
}

fn pt_in(pt: Option<[f32; 2]>, r: [f32; 4]) -> bool {
    pt.is_some_and(|[x, y]| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3])
}

#[allow(clippy::too_many_arguments)]
fn draw_toggle_card(
    ctx: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
    dwrite: &windows::Win32::Graphics::DirectWrite::IDWriteFactory,
    rect: [f32; 4],
    title: &str,
    subtitle: &str,
    on: bool,
    hovered: bool,
    tokens: &ThemeTokens,
    accent: [f32; 4],
) {
    draw_glass_pill(
        ctx,
        rect,
        12.0,
        surface_fill(tokens, if hovered { 0.13 } else { 0.08 }),
        hairline_color(tokens, if hovered { 0.22 } else { 0.14 }),
        0.85,
    );
    draw_text(
        ctx,
        dwrite,
        title,
        [rect[0] + 16.0, rect[1] + 11.0, rect[2] - 88.0, 18.0],
        13.2,
        600,
        tokens.text_primary,
        false,
        false,
    );
    draw_text(
        ctx,
        dwrite,
        subtitle,
        [rect[0] + 16.0, rect[1] + 32.0, rect[2] - 88.0, 18.0],
        11.2,
        400,
        tokens.text_secondary,
        false,
        true,
    );
    let sw_w = 42.0;
    let sw_h = 22.0;
    let sw_x = rect[0] + rect[2] - sw_w - 16.0;
    let sw_y = rect[1] + (rect[3] - sw_h) * 0.5;
    let track = if on { accent } else { surface_fill(tokens, 0.18) };
    draw_glass_pill(
        ctx,
        [sw_x, sw_y, sw_w, sw_h],
        sw_h * 0.5,
        track,
        hairline_color(tokens, 0.2),
        0.7,
    );
    let knob = 16.0;
    let kx = if on {
        sw_x + sw_w - knob - 3.0
    } else {
        sw_x + 3.0
    };
    draw_glass_pill(
        ctx,
        [kx, sw_y + 3.0, knob, knob],
        knob * 0.5,
        [0.98, 0.99, 1.0, 0.98],
        [0.0; 4],
        0.0,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_footer_btn(
    ctx: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
    dwrite: &windows::Win32::Graphics::DirectWrite::IDWriteFactory,
    rect: [f32; 4],
    label: &str,
    primary: bool,
    hovered: bool,
    tokens: &ThemeTokens,
    accent: [f32; 4],
) {
    let fill = if primary {
        [
            accent[0],
            accent[1],
            accent[2],
            if hovered { 0.96 } else { 0.84 },
        ]
    } else {
        surface_fill(tokens, if hovered { 0.15 } else { 0.08 })
    };
    let border = if primary {
        [1.0, 1.0, 1.0, 0.30]
    } else {
        hairline_color(tokens, if hovered { 0.24 } else { 0.14 })
    };
    let text_col = if primary {
        [0.05, 0.07, 0.10, 0.98]
    } else {
        tokens.text_primary
    };
    draw_glass_pill(ctx, rect, 10.0, fill, border, 0.85);
    draw_text_centered(ctx, dwrite, label, rect, 12.6, 600, text_col);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn onboarding_steps_advance_and_retreat_clamped() {
        let s = OnboardingStep::Language;
        assert_eq!(s.prev(), OnboardingStep::Language);
        assert_eq!(s.next(), OnboardingStep::ThemeOpacity);
        assert_eq!(s.next().next(), OnboardingStep::TaskbarLauncher);
        assert_eq!(s.next().next().next(), OnboardingStep::TaskbarLauncher);
        assert_eq!(s.next().next().prev(), OnboardingStep::ThemeOpacity);
    }

    #[test]
    fn opacity_slider_clamps_within_safe_bounds() {
        assert!((OnboardingWindow::opacity_from_x(0.0, 100.0, 200.0) - 0.15).abs() < 1e-4);
        assert!((OnboardingWindow::opacity_from_x(200.0, 100.0, 200.0) - 0.50).abs() < 1e-4);
        assert!((OnboardingWindow::opacity_from_x(400.0, 100.0, 200.0) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn apply_master_opacity_syncs_all_surfaces() {
        let mut cfg = MiniGlassConfig::default();
        assert!(OnboardingWindow::apply_master_opacity(&mut cfg, 0.72));
        assert!(cfg.glass.sync_all);
        assert!((cfg.glass.dock - 0.72).abs() < 1e-4);
        assert!((cfg.glass.settings - 0.72).abs() < 1e-4);
    }
}
