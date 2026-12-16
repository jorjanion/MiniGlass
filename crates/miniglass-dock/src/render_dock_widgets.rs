use std::collections::{HashMap, HashSet};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, ID2D1RenderTarget, D2D1_ARC_SEGMENT,
    D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_LINE_JOIN_ROUND,
    D2D1_STROKE_STYLE_PROPERTIES1, D2D1_SWEEP_DIRECTION_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
};

use miniglass_core::i18n::{month_short_name, tr, truncate_chars, Language};
use miniglass_core::{
    AudioStatus, BatterySnapshot, ConnectivitySnapshot, DockMonitorConfig, DockPosition,
    DockWidgetConfig, DockWidgetKind, DockZone, FocusModeState, FocusPhase, HardwareSnapshot,
    MediaSnapshot, MiniGlassConfig, NetworkKind, PinnedApp, SystemBatteryStatus, ThemeTokens,
    VirtualDesktopSnapshot, WeatherSnapshot,
};
use miniglass_render::d2d_helpers::{create_text_format, d2d_color, draw_external_icon};
use miniglass_render::{
    battery_status_color, draw_battery_meter, draw_bluetooth_icon, draw_charging_bolt_icon,
    draw_ethernet_icon, draw_gear_icon, draw_glass_pill, draw_hairline_h, draw_hairline_v,
    draw_media_glyph, draw_power_icon, draw_speaker_icon, draw_text, draw_text_centered,
    draw_timer_icon, draw_wifi_icon, draw_win11_logo, hairline_color, surface_fill, MediaGlyph,
};

use crate::events::{DockHitZone, HitAction, PinnedDragState};
use crate::render_strip::{draw_app_icon, draw_apps_strip, draw_status_dot};
use crate::widget_popups::format_unread_badge;
use crate::widgets_render::{
    battery_widget_has_content, draw_battery_pill_h, draw_battery_pill_v, draw_rounded_album_art,
    draw_tray_chevron_icon, draw_weather_pill_h, draw_weather_pill_v, resolve_battery_dock_layout,
};
use crate::windows_enum::RunningWindow;
use crate::{pt_in_rect, step_hover, SHADOW_PAD_DIP};

pub(crate) struct DockExtraState<'a> {
    pub(crate) virtual_desktops: &'a VirtualDesktopSnapshot,
    pub(crate) focus: &'a FocusModeState,
    pub(crate) audio_spectrum: &'a [f32; 16],
}

pub(crate) fn spectrum_has_signal(spectrum: &[f32; 16]) -> bool {
    spectrum.iter().any(|&v| v > 0.02)
}

fn draw_mini_spectrum_bars(
    ctx: &ID2D1DeviceContext,
    rect: [f32; 4],
    spectrum: &[f32; 16],
    accent: [f32; 4],
) {
    const BARS: usize = 6;
    let gap = 1.6;
    let bar_w = ((rect[2] - gap * (BARS as f32 - 1.0)) / BARS as f32).clamp(1.6, 3.0);
    let total_w = bar_w * BARS as f32 + gap * (BARS as f32 - 1.0);
    let start_x = rect[0] + (rect[2] - total_w) * 0.5;
    let max_h = rect[3].max(4.0);
    for i in 0..BARS {
        let lo = (i * 16) / BARS;
        let hi = (((i + 1) * 16) / BARS).max(lo + 1).min(16);
        let avg: f32 = spectrum[lo..hi].iter().copied().sum::<f32>() / (hi - lo) as f32;
        let level = avg.clamp(0.0, 1.0);
        let bh = (2.2 + level * (max_h - 2.2)).clamp(2.2, max_h);
        let bx = start_x + i as f32 * (bar_w + gap);
        let by = rect[1] + max_h - bh;
        let alpha = 0.42 + 0.54 * level;
        draw_glass_pill(
            ctx,
            [bx, by, bar_w, bh],
            bar_w * 0.5,
            [accent[0], accent[1], accent[2], alpha],
            [0.0; 4],
            0.0,
        );
    }
}

fn horizontal_media_width_dip(media: &MediaSnapshot, lyric: Option<&str>) -> f32 {
    if media.active && !media.title.is_empty() {
        if lyric.is_some() {
            254.0
        } else {
            222.0
        }
    } else {
        76.0
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn horizontal_widget_width_dip(
    w: &DockWidgetConfig,
    cfg: &MiniGlassConfig,
    clock_is_wide: bool,
    media: &MediaSnapshot,
    lyric: Option<&str>,
    weather: &WeatherSnapshot,
    battery: &BatterySnapshot,
    system_battery: &SystemBatteryStatus,
    alarm_lbl: Option<&str>,
    battery_max_w: f32,
) -> f32 {
    match w.kind {
        DockWidgetKind::Launcher => 34.0,
        DockWidgetKind::AppsStrip => 0.0,
        DockWidgetKind::MediaLyrics => horizontal_media_width_dip(media, lyric),
        DockWidgetKind::Weather => {
            if weather.available {
                56.0
            } else {
                48.0
            }
        }
        DockWidgetKind::AlarmsTimers => {
            if alarm_lbl.is_some() {
                68.0
            } else {
                30.0
            }
        }
        DockWidgetKind::HardwareStats => 138.0,
        DockWidgetKind::Battery => resolve_battery_dock_layout(cfg, battery, battery_max_w).0,
        DockWidgetKind::SystemBattery => {
            if system_battery.has_battery {
                58.0
            } else {
                0.0
            }
        }
        DockWidgetKind::Connectivity => 54.0,
        DockWidgetKind::QuickControls => 60.0,
        DockWidgetKind::Clock => {
            if !cfg.dock.clock_24h && cfg.dock.clock_show_seconds {
                92.0
            } else if clock_is_wide {
                70.0
            } else {
                58.0
            }
        }
        DockWidgetKind::Notifications => 32.0,
        DockWidgetKind::TrayOverflow => 28.0,
        DockWidgetKind::TraySettings => 32.0,
        DockWidgetKind::Power => 32.0,
        DockWidgetKind::CustomButton => {
            if w.label.trim().is_empty() {
                32.0
            } else {
                78.0
            }
        }
        DockWidgetKind::FolderStack => 32.0,
        DockWidgetKind::VirtualDesktops => 78.0,
        DockWidgetKind::FocusMode => 106.0,
    }
}

pub(crate) fn vertical_widget_height_dip(
    w: &DockWidgetConfig,
    cfg: &MiniGlassConfig,
    battery: &BatterySnapshot,
    system_battery: &SystemBatteryStatus,
    alarm_lbl: Option<&str>,
) -> f32 {
    match w.kind {
        DockWidgetKind::Launcher => 34.0,
        DockWidgetKind::AppsStrip => 0.0,
        DockWidgetKind::MediaLyrics => 44.0,
        DockWidgetKind::Weather => 30.0,
        DockWidgetKind::AlarmsTimers => {
            if alarm_lbl.is_some() {
                22.0
            } else {
                24.0
            }
        }
        DockWidgetKind::HardwareStats => 32.0,
        DockWidgetKind::Battery => {
            if battery_widget_has_content(cfg, battery) {
                34.0
            } else {
                0.0
            }
        }
        DockWidgetKind::SystemBattery => {
            if system_battery.has_battery {
                34.0
            } else {
                0.0
            }
        }
        DockWidgetKind::Connectivity => 32.0,
        DockWidgetKind::QuickControls => 34.0,
        DockWidgetKind::Clock => 31.0,
        DockWidgetKind::Notifications => 32.0,
        DockWidgetKind::TrayOverflow => 28.0,
        DockWidgetKind::TraySettings => 32.0,
        DockWidgetKind::Power => 32.0,
        DockWidgetKind::CustomButton => 32.0,
        DockWidgetKind::FolderStack => 32.0,
        DockWidgetKind::VirtualDesktops => 36.0,
        DockWidgetKind::FocusMode => 46.0,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_dock_length_dip(
    cfg: &MiniGlassConfig,
    mcfg: &DockMonitorConfig,
    widgets: &[DockWidgetConfig],
    unpinned_count: usize,
    media: &MediaSnapshot,
    lyric: Option<&str>,
    weather: &WeatherSnapshot,
    battery: &BatterySnapshot,
    system_battery: &SystemBatteryStatus,
    alarm_lbl: Option<&str>,
) -> f32 {
    let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
    let app_count = cfg.dock.pinned_apps.len() + unpinned_count;
    let slot_step = 42.0f32;
    let apps_len = app_count as f32 * slot_step;

    let clock_is_wide = cfg.dock.clock_show_seconds || !cfg.dock.clock_24h;
    let zone_len = |zone: DockZone| -> f32 {
        let items: Vec<&DockWidgetConfig> = widgets
            .iter()
            .filter(|w| {
                w.visible
                    && w.zone == zone
                    && w.kind != DockWidgetKind::AppsStrip
                    && (w.kind != DockWidgetKind::Battery || battery_widget_has_content(cfg, battery))
                    && (w.kind != DockWidgetKind::SystemBattery || system_battery.has_battery)
            })
            .collect();
        if items.is_empty() {
            return 0.0;
        }
        let mut total = 0.0f32;
        for (idx, w) in items.iter().enumerate() {
            if idx > 0 {
                total += if is_vertical { 10.0 } else { 14.0 };
            }
            total += if is_vertical {
                vertical_widget_height_dip(w, cfg, battery, system_battery, alarm_lbl)
            } else {
                horizontal_widget_width_dip(
                    w,
                    cfg,
                    clock_is_wide,
                    media,
                    lyric,
                    weather,
                    battery,
                    system_battery,
                    alarm_lbl,
                    260.0,
                )
            };
        }
        total
    };

    let left_z = zone_len(DockZone::Left);
    let center_z = zone_len(DockZone::Center);
    let right_z = zone_len(DockZone::Right);

    let mut capsule_len = if is_vertical { 20.0 } else { 24.0 };
    if left_z > 0.0 {
        capsule_len += left_z + if is_vertical { 16.0 } else { 17.0 };
    }
    capsule_len += apps_len + center_z;
    if right_z > 0.0 {
        capsule_len += right_z + if is_vertical { 14.0 } else { 17.0 };
    }
    let min_len = if is_vertical { 220.0 } else { 250.0 };
    capsule_len.max(min_len) + SHADOW_PAD_DIP * 2.0
}

fn measure_text_width(dwrite: &IDWriteFactory, text: &str, size: f32, weight: u16) -> f32 {
    let Some(fmt) = create_text_format(dwrite, size, weight, false, false) else {
        return text.len() as f32 * size * 0.58;
    };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let Ok(layout) = dwrite.CreateTextLayout(&wide, &fmt, 400.0, 40.0) else {
            return text.len() as f32 * size * 0.58;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut metrics).is_ok() {
            metrics.widthIncludingTrailingWhitespace
        } else {
            text.len() as f32 * size * 0.58
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text_vcenter(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    rect: [f32; 4],
    size: f32,
    weight: u16,
    color: [f32; 4],
    align_right: bool,
) {
    let Some(fmt) = create_text_format(dwrite, size, weight, false, false) else {
        return;
    };
    unsafe {
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        if align_right {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
        }
        if let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let drect = D2D_RECT_F {
                left: rect[0],
                top: rect[1],
                right: rect[0] + rect[2],
                bottom: rect[1] + rect[3],
            };
            let rt: &ID2D1RenderTarget = ctx;
            rt.DrawText(
                &wide,
                &fmt,
                &drect,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

pub(crate) fn draw_bell_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let sz = rect[2].min(rect[3]);
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let sw = (sz * 0.088).clamp(1.35, 2.0);
    let r = sz * 0.27;
    let dome_cy = cy - sz * 0.08;
    let base_y = cy + sz * 0.24;
    let flare = sz * 0.08;

    unsafe {
        let stroke = d2d_factory
            .CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )
            .ok();
        let brush = ctx.CreateSolidColorBrush(&d2d_color(color), None).ok();
        let path = d2d_factory.CreatePathGeometry().ok();
        if let (Some(brush), Some(stroke), Some(path)) = (brush, stroke, path) {
            if let Ok(sink) = path.Open() {
                sink.BeginFigure(
                    D2D_POINT_2F {
                        x: cx - r - flare,
                        y: base_y,
                    },
                    D2D1_FIGURE_BEGIN_HOLLOW,
                );
                sink.AddLine(D2D_POINT_2F {
                    x: cx - r,
                    y: base_y - sz * 0.10,
                });
                sink.AddLine(D2D_POINT_2F {
                    x: cx - r,
                    y: dome_cy,
                });
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: D2D_POINT_2F {
                        x: cx + r,
                        y: dome_cy,
                    },
                    size: D2D_SIZE_F {
                        width: r,
                        height: r,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.AddLine(D2D_POINT_2F {
                    x: cx + r,
                    y: base_y - sz * 0.10,
                });
                sink.AddLine(D2D_POINT_2F {
                    x: cx + r + flare,
                    y: base_y,
                });
                sink.AddLine(D2D_POINT_2F {
                    x: cx - r - flare,
                    y: base_y,
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                let _ = sink.Close();
            }
            ctx.DrawGeometry(&path, &brush, sw, &stroke);

            ctx.DrawLine(
                D2D_POINT_2F {
                    x: cx,
                    y: dome_cy - r - sz * 0.07,
                },
                D2D_POINT_2F {
                    x: cx,
                    y: dome_cy - r,
                },
                &brush,
                sw,
                &stroke,
            );

            let clapper_r = (sz * 0.085).max(1.3);
            ctx.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: cx,
                        y: base_y + sz * 0.12,
                    },
                    radiusX: clapper_r,
                    radiusY: clapper_r,
                },
                &brush,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_widget_h(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    w: &DockWidgetConfig,
    r: [f32; 4],
    center_y: f32,
    cfg: &MiniGlassConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    album_bmp: Option<&ID2D1Bitmap1>,
    lyric: Option<&str>,
    weather: &WeatherSnapshot,
    battery: &BatterySnapshot,
    system_battery: &SystemBatteryStatus,
    connectivity: &ConnectivitySnapshot,
    battery_mode: crate::widgets_render::BatteryPillMode,
    battery_pulse: f32,
    audio: &AudioStatus,
    now_str: &(String, String),
    alarm_lbl: Option<&str>,
    alarm_active: bool,
    cursor_dip: Option<[f32; 2]>,
    dt: f32,
    hits: &mut Vec<DockHitZone>,
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hover_weights: &mut HashMap<String, f32>,
    extra: &DockExtraState<'_>,
    any_animating: &mut bool,
) {
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let hover_bg = surface_fill(tokens, 0.14);
    let soft_bg = surface_fill(tokens, 0.08);
    let soft_border = hairline_color(tokens, 0.16);

    match w.kind {
        DockWidgetKind::Launcher => {
            let h_win = step_hover(
                hover_weights,
                "launcher",
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if h_win > 0.01 {
                draw_glass_pill(
                    ctx,
                    r,
                    10.5,
                    [accent[0], accent[1], accent[2], 0.16 * h_win],
                    [accent[0], accent[1], accent[2], 0.32 * h_win],
                    0.8,
                );
            }
            draw_win11_logo(ctx, r, 1.0 + 0.08 * h_win);
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Launcher,
            });
        }
        DockWidgetKind::AppsStrip => {}
        DockWidgetKind::VirtualDesktops => {
            let h = step_hover(
                hover_weights,
                &format!("vdesk:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            let pill = [r[0], center_y - 13.0, r[2], 26.0];
            let bg = if h > 0.01 {
                [
                    soft_bg[0] + (hover_bg[0] - soft_bg[0]) * h,
                    soft_bg[1] + (hover_bg[1] - soft_bg[1]) * h,
                    soft_bg[2] + (hover_bg[2] - soft_bg[2]) * h,
                    soft_bg[3] + (hover_bg[3] - soft_bg[3]) * h,
                ]
            } else {
                soft_bg
            };
            let border = if h > 0.01 {
                [accent[0], accent[1], accent[2], 0.18 + 0.24 * h]
            } else {
                soft_border
            };
            draw_glass_pill(ctx, pill, 9.0, bg, border, 0.75);

            let vd = extra.virtual_desktops;
            let idx_str = format!("{}/{}", vd.current_index + 1, vd.count.max(1));
            let badge_r = [pill[0] + 5.0, pill[1] + 5.0, 24.0, 16.0];
            draw_glass_pill(
                ctx,
                badge_r,
                5.0,
                [accent[0], accent[1], accent[2], 0.24 + 0.14 * h],
                [accent[0], accent[1], accent[2], 0.42],
                0.6,
            );
            draw_text_centered(ctx, dwrite, &idx_str, badge_r, 8.8, 700, text_pri);

            let raw_name = vd.current_name();
            let display_name = if raw_name.is_empty() {
                format!("D{}", vd.current_index + 1)
            } else {
                raw_name.to_string()
            };
            draw_text(
                ctx,
                dwrite,
                &display_name,
                [pill[0] + 33.0, pill[1] + 5.0, (pill[2] - 38.0).max(20.0), 16.0],
                9.8,
                600,
                text_pri,
                false,
                true,
            );
            hits.push(DockHitZone {
                rect: pill,
                kind: HitAction::VirtualDesktops {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::FocusMode => {
            let focus = extra.focus;
            let phase = focus.phase();
            let pill = [r[0], center_y - 13.0, r[2], 26.0];
            let reset_btn = [pill[0] + pill[2] - 22.0, pill[1] + 3.0, 19.0, 20.0];
            let main_zone = [pill[0], pill[1], (pill[2] - 24.0).max(40.0), pill[3]];

            let h_main = step_hover(
                hover_weights,
                &format!("focus_main:{}", w.id),
                pt_in_rect(cursor_dip, main_zone),
                dt,
                any_animating,
            );
            let h_reset = step_hover(
                hover_weights,
                &format!("focus_reset:{}", w.id),
                pt_in_rect(cursor_dip, reset_btn),
                dt,
                any_animating,
            );
            let phase_col = match phase {
                FocusPhase::Idle => text_sec,
                FocusPhase::Work => accent,
                FocusPhase::ShortBreak | FocusPhase::LongBreak => [0.30, 0.85, 0.56, 1.0],
            };
            let bg = if phase != FocusPhase::Idle {
                [
                    phase_col[0],
                    phase_col[1],
                    phase_col[2],
                    0.15 + 0.10 * h_main,
                ]
            } else if h_main > 0.01 {
                [
                    soft_bg[0] + (hover_bg[0] - soft_bg[0]) * h_main,
                    soft_bg[1] + (hover_bg[1] - soft_bg[1]) * h_main,
                    soft_bg[2] + (hover_bg[2] - soft_bg[2]) * h_main,
                    soft_bg[3] + (hover_bg[3] - soft_bg[3]) * h_main,
                ]
            } else {
                soft_bg
            };
            let border = if phase != FocusPhase::Idle {
                [phase_col[0], phase_col[1], phase_col[2], 0.38]
            } else {
                soft_border
            };
            draw_glass_pill(ctx, pill, 9.0, bg, border, 0.75);

            if phase != FocusPhase::Idle {
                let prog = focus.progress();
                if prog > 0.01 {
                    let bar_w = ((pill[2] - 12.0) * prog).max(4.0);
                    draw_glass_pill(
                        ctx,
                        [pill[0] + 6.0, pill[1] + pill[3] - 3.0, bar_w, 2.0],
                        1.0,
                        phase_col,
                        [0.0; 4],
                        0.0,
                    );
                }
            }

            let dot_col = if focus.is_running() {
                phase_col
            } else if focus.is_paused() {
                [0.98, 0.76, 0.24, 0.95]
            } else {
                [text_sec[0], text_sec[1], text_sec[2], 0.75]
            };
            draw_glass_pill(
                ctx,
                [pill[0] + 7.0, pill[1] + 9.5, 7.0, 7.0],
                3.5,
                dot_col,
                [0.0; 4],
                0.0,
            );
            let label = if phase == FocusPhase::Idle {
                tr(cfg.language, "focus.work").to_string()
            } else {
                focus.format_remaining()
            };
            draw_text(
                ctx,
                dwrite,
                &label,
                [pill[0] + 18.0, pill[1] + 5.0, (main_zone[2] - 20.0).max(34.0), 16.0],
                10.4,
                700,
                text_pri,
                false,
                true,
            );

            draw_glass_pill(
                ctx,
                reset_btn,
                6.0,
                surface_fill(tokens, if h_reset > 0.01 { 0.18 } else { 0.08 }),
                [0.0; 4],
                0.0,
            );
            draw_text_centered(
                ctx,
                dwrite,
                "R",
                reset_btn,
                8.8,
                700,
                if phase == FocusPhase::Idle {
                    text_sec
                } else {
                    text_pri
                },
            );

            hits.push(DockHitZone {
                rect: main_zone,
                kind: HitAction::FocusTogglePause {
                    widget_id: w.id.clone(),
                },
            });
            hits.push(DockHitZone {
                rect: reset_btn,
                kind: HitAction::FocusReset {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::FolderStack => {
            let open = hover_weights
                .get("_stacks_flyout_open")
                .copied()
                .unwrap_or(0.0)
                > 0.5;
            let h = step_hover(
                hover_weights,
                &format!("stack:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            let bg_mix = if open { 1.0 } else { h };
            if bg_mix > 0.01 {
                draw_glass_pill(
                    ctx,
                    r,
                    10.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * bg_mix],
                    [
                        accent[0],
                        accent[1],
                        accent[2],
                        if open { 0.36 } else { 0.24 * h },
                    ],
                    0.7,
                );
            }
            let cx = r[0] + r[2] * 0.5;
            let cy = center_y;
            let back_col = [
                text_sec[0] + (accent[0] - text_sec[0]) * (0.25 + 0.45 * bg_mix),
                text_sec[1] + (accent[1] - text_sec[1]) * (0.25 + 0.45 * bg_mix),
                text_sec[2] + (accent[2] - text_sec[2]) * (0.25 + 0.45 * bg_mix),
                0.55,
            ];
            let front_col = [
                text_sec[0] + (text_pri[0] - text_sec[0]) * (0.55 + 0.45 * bg_mix),
                text_sec[1] + (text_pri[1] - text_sec[1]) * (0.55 + 0.45 * bg_mix),
                text_sec[2] + (text_pri[2] - text_sec[2]) * (0.55 + 0.45 * bg_mix),
                0.94,
            ];
            draw_glass_pill(
                ctx,
                [cx - 7.5, cy - 8.5, 15.0, 11.0],
                3.0,
                back_col,
                [1.0, 1.0, 1.0, 0.20],
                0.6,
            );
            draw_glass_pill(
                ctx,
                [cx - 8.5, cy - 5.5, 7.5, 4.0],
                1.8,
                front_col,
                [0.0; 4],
                0.0,
            );
            draw_glass_pill(
                ctx,
                [cx - 9.0, cy - 3.5, 18.0, 12.5],
                3.5,
                [accent[0], accent[1], accent[2], 0.28 + 0.22 * bg_mix],
                front_col,
                1.1,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::FolderStack {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Notifications => {
            let open = hover_weights
                .get("_notif_popup_open")
                .copied()
                .unwrap_or(0.0)
                > 0.5;
            let unread = hover_weights
                .get("_notif_unread_count")
                .copied()
                .unwrap_or(0.0)
                .round()
                .max(0.0) as usize;
            let h = step_hover(
                hover_weights,
                &format!("notif:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            let bg_mix = if open { 1.0 } else { h };
            if bg_mix > 0.01 {
                draw_glass_pill(
                    ctx,
                    r,
                    10.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * bg_mix],
                    [
                        accent[0],
                        accent[1],
                        accent[2],
                        if open { 0.36 } else { 0.24 * h },
                    ],
                    0.7,
                );
            }
            let bell_col = [
                text_sec[0] + (text_pri[0] - text_sec[0]) * (0.50 + 0.50 * bg_mix),
                text_sec[1] + (text_pri[1] - text_sec[1]) * (0.50 + 0.50 * bg_mix),
                text_sec[2] + (text_pri[2] - text_sec[2]) * (0.50 + 0.50 * bg_mix),
                0.94,
            ];
            draw_bell_icon(
                ctx,
                d2d_factory,
                [r[0] + (r[2] - 20.0) * 0.5, center_y - 10.0, 20.0, 20.0],
                bell_col,
            );
            if let Some(badge) = format_unread_badge(unread) {
                let bw = if badge.len() >= 3 {
                    20.0
                } else if badge.len() == 2 {
                    16.0
                } else {
                    13.0
                };
                let bh = 12.5;
                let badge_rect = [r[0] + r[2] - bw - 1.0, r[1] + 1.5, bw, bh];
                draw_glass_pill(
                    ctx,
                    badge_rect,
                    bh * 0.5,
                    [0.95, 0.28, 0.34, 0.96],
                    [1.0, 1.0, 1.0, 0.28],
                    0.6,
                );
                draw_text_centered(
                    ctx,
                    dwrite,
                    &badge,
                    [
                        badge_rect[0],
                        badge_rect[1] - 0.5,
                        badge_rect[2],
                        badge_rect[3],
                    ],
                    8.0,
                    700,
                    [1.0, 1.0, 1.0, 0.98],
                );
            }
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Notifications {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::TrayOverflow => {
            let open = hover_weights.get("_tray_flyout_open").copied().unwrap_or(0.0) > 0.5;
            let h = step_hover(
                hover_weights,
                "tray_overflow",
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if open || h > 0.01 {
                let fill = if open {
                    [accent[0], accent[1], accent[2], 0.22]
                } else {
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                };
                let border = if open {
                    [accent[0], accent[1], accent[2], 0.42]
                } else {
                    [0.0; 4]
                };
                draw_glass_pill(ctx, r, 9.0, fill, border, if open { 0.8 } else { 0.0 });
            }
            let chev_col = if open {
                accent
            } else {
                [
                    text_sec[0] + (text_pri[0] - text_sec[0]) * (0.45 + 0.55 * h),
                    text_sec[1] + (text_pri[1] - text_sec[1]) * (0.45 + 0.55 * h),
                    text_sec[2] + (text_pri[2] - text_sec[2]) * (0.45 + 0.55 * h),
                    0.92,
                ]
            };
            draw_tray_chevron_icon(
                ctx,
                d2d_factory,
                [r[0] + 4.0, center_y - 10.0, 20.0, 20.0],
                open,
                chev_col,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::TrayOverflow {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::TraySettings => {
            let h = step_hover(
                hover_weights,
                "settings",
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if h > 0.01 {
                draw_glass_pill(
                    ctx,
                    r,
                    10.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h],
                    [0.0; 4],
                    0.0,
                );
            }
            let gear_col = [
                text_sec[0] + (text_pri[0] - text_sec[0]) * (0.45 + 0.55 * h),
                text_sec[1] + (text_pri[1] - text_sec[1]) * (0.45 + 0.55 * h),
                text_sec[2] + (text_pri[2] - text_sec[2]) * (0.45 + 0.55 * h),
                0.92,
            ];
            draw_gear_icon(
                ctx,
                d2d_factory,
                [r[0] + 4.0, center_y - 12.0, 24.0, 24.0],
                gear_col,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Settings {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Power => {
            let open = hover_weights.get("_power_popup_open").copied().unwrap_or(0.0) > 0.5;
            let h = step_hover(
                hover_weights,
                &format!("power:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if open || h > 0.01 {
                let fill = if open {
                    [accent[0], accent[1], accent[2], 0.22]
                } else {
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                };
                let border = if open {
                    [accent[0], accent[1], accent[2], 0.42]
                } else {
                    [0.0; 4]
                };
                draw_glass_pill(ctx, r, 10.0, fill, border, if open { 0.75 } else { 0.0 });
            }
            let pwr_col = if open {
                accent
            } else {
                [
                    text_sec[0] + (text_pri[0] - text_sec[0]) * (0.55 + 0.45 * h),
                    text_sec[1] + (text_pri[1] - text_sec[1]) * (0.55 + 0.45 * h),
                    text_sec[2] + (text_pri[2] - text_sec[2]) * (0.55 + 0.45 * h),
                    0.94,
                ]
            };
            draw_power_icon(
                ctx,
                d2d_factory,
                [r[0] + 6.0, center_y - 10.0, 20.0, 20.0],
                pwr_col,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Power {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Clock => {
            draw_text_centered(
                ctx,
                dwrite,
                &now_str.0,
                [r[0], r[1], r[2], 18.0],
                13.0,
                600,
                text_pri,
            );
            draw_text_centered(
                ctx,
                dwrite,
                &now_str.1,
                [r[0], r[1] + 16.5, r[2], 14.0],
                9.5,
                500,
                text_sec,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Clock {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::AlarmsTimers => {
            let h = step_hover(
                hover_weights,
                &format!("w:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if let Some(lbl) = alarm_lbl {
                let fill_a = if alarm_active { 0.19 + 0.08 * h } else { 0.10 + 0.08 * h };
                draw_glass_pill(
                    ctx,
                    r,
                    12.5,
                    [accent[0], accent[1], accent[2], fill_a],
                    [accent[0], accent[1], accent[2], if alarm_active { 0.42 } else { 0.22 }],
                    0.75,
                );
                draw_timer_icon(
                    ctx,
                    d2d_factory,
                    [r[0] + 7.0, center_y - 7.0, 14.0, 14.0],
                    accent,
                );
                draw_text_vcenter(
                    ctx,
                    dwrite,
                    lbl,
                    [r[0] + 23.0, r[1], (r[2] - 26.0).max(20.0), r[3]],
                    10.5,
                    600,
                    text_pri,
                    false,
                );
            } else {
                if h > 0.01 {
                    draw_glass_pill(
                        ctx,
                        r,
                        10.0,
                        [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h],
                        [0.0; 4],
                        0.0,
                    );
                }
                draw_timer_icon(
                    ctx,
                    d2d_factory,
                    [r[0] + (r[2] - 16.0) * 0.5, center_y - 8.0, 16.0, 16.0],
                    text_sec,
                );
            }
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::AlarmsTimers {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Weather => {
            let h = step_hover(
                hover_weights,
                &format!("w:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            draw_weather_pill_h(ctx, dwrite, d2d_factory, r, weather, tokens, accent, h);
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Weather {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::QuickControls => {
            let h = step_hover(
                hover_weights,
                "volume",
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if h > 0.01 {
                draw_glass_pill(
                    ctx,
                    r,
                    10.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h],
                    [0.0; 4],
                    0.0,
                );
            }
            let lbl = if audio.muted {
                "Mute".to_string()
            } else {
                format!("{}%", audio.volume_percent.round() as i32)
            };
            let lbl_w = measure_text_width(dwrite, &lbl, 10.5, 500);
            let icon_w = 16.0;
            let gap = 4.5;
            let group_w = icon_w + gap + lbl_w;
            let start_x = r[0] + (r[2] - group_w).max(4.0) * 0.5;
            draw_speaker_icon(
                ctx,
                d2d_factory,
                [start_x, center_y - 8.0, icon_w, 16.0],
                text_pri,
                audio.muted,
            );
            draw_text_vcenter(
                ctx,
                dwrite,
                &lbl,
                [
                    start_x + icon_w + gap,
                    r[1],
                    (lbl_w + 4.0).min(r[2] - icon_w - gap),
                    r[3],
                ],
                10.5,
                500,
                text_pri,
                false,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::VolumeMute {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Battery => {
            if battery_widget_has_content(cfg, battery) && r[2] > 1.0 {
                let h = step_hover(
                    hover_weights,
                    &format!("batt:{}", w.id),
                    pt_in_rect(cursor_dip, r),
                    dt,
                    any_animating,
                );
                draw_battery_pill_h(
                    ctx,
                    dwrite,
                    d2d_factory,
                    r,
                    cfg,
                    battery,
                    battery_mode,
                    tokens,
                    accent,
                    h,
                    battery_pulse,
                );
                hits.push(DockHitZone {
                    rect: r,
                    kind: HitAction::Battery {
                        widget_id: w.id.clone(),
                    },
                });
            }
        }
        DockWidgetKind::SystemBattery => {
            if system_battery.has_battery && r[2] > 1.0 {
                let open = hover_weights
                    .get("_sys_batt_popup_open")
                    .copied()
                    .unwrap_or(0.0)
                    > 0.5;
                let h = step_hover(
                    hover_weights,
                    &format!("sys_batt:{}", w.id),
                    pt_in_rect(cursor_dip, r),
                    dt,
                    any_animating,
                );
                if open || h > 0.01 {
                    let fill = if open {
                        [accent[0], accent[1], accent[2], 0.20]
                    } else {
                        [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                    };
                    let border = if open {
                        [accent[0], accent[1], accent[2], 0.40]
                    } else {
                        [0.0; 4]
                    };
                    draw_glass_pill(ctx, r, 10.0, fill, border, if open { 0.75 } else { 0.0 });
                }
                let meter_r = [r[0] + 6.0, center_y - 6.0, 20.0, 12.0];
                draw_battery_meter(
                    ctx,
                    d2d_factory,
                    meter_r,
                    system_battery.percent,
                    system_battery.is_charging,
                    false,
                    20,
                    10,
                    tokens,
                    accent,
                    1.0,
                );
                if system_battery.is_charging {
                    draw_charging_bolt_icon(
                        ctx,
                        d2d_factory,
                        [meter_r[0] + 5.0, meter_r[1] + 2.0, 8.0, 8.0],
                        [1.0, 1.0, 1.0, 0.96],
                    );
                }
                let pct_col = if !system_battery.is_charging && system_battery.percent <= 20 {
                    battery_status_color(
                        system_battery.percent,
                        false,
                        false,
                        20,
                        10,
                        tokens,
                        accent,
                        1.0,
                    )
                } else {
                    text_pri
                };
                draw_text(
                    ctx,
                    dwrite,
                    &format!("{}%", system_battery.percent),
                    [r[0] + 28.0, center_y - 7.5, 26.0, 15.0],
                    9.8,
                    600,
                    pct_col,
                    false,
                    true,
                );
                hits.push(DockHitZone {
                    rect: r,
                    kind: HitAction::SystemBattery {
                        widget_id: w.id.clone(),
                    },
                });
            }
        }
        DockWidgetKind::Connectivity => {
            let open = hover_weights.get("_conn_popup_open").copied().unwrap_or(0.0) > 0.5;
            let h = step_hover(
                hover_weights,
                &format!("conn:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            if open || h > 0.01 {
                let fill = if open {
                    [accent[0], accent[1], accent[2], 0.20]
                } else {
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                };
                let border = if open {
                    [accent[0], accent[1], accent[2], 0.40]
                } else {
                    [0.0; 4]
                };
                draw_glass_pill(ctx, r, 10.0, fill, border, if open { 0.75 } else { 0.0 });
            }
            let muted_col = [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.45];
            let net_rect = [r[0] + 6.0, center_y - 8.5, 17.0, 17.0];
            match connectivity.primary_network {
                NetworkKind::Ethernet => {
                    draw_ethernet_icon(ctx, d2d_factory, net_rect, true, text_pri);
                }
                NetworkKind::Wifi => {
                    draw_wifi_icon(
                        ctx,
                        d2d_factory,
                        net_rect,
                        connectivity.wifi.signal_percent,
                        true,
                        true,
                        text_pri,
                        muted_col,
                    );
                }
                NetworkKind::Disconnected => {
                    draw_wifi_icon(
                        ctx,
                        d2d_factory,
                        net_rect,
                        0,
                        false,
                        connectivity.wifi.adapter_present && connectivity.wifi.enabled,
                        text_pri,
                        muted_col,
                    );
                }
            }
            let bt_rect = [r[0] + 30.0, center_y - 8.5, 17.0, 17.0];
            let bt_connected = connectivity.bluetooth.devices.iter().any(|d| d.connected);
            draw_bluetooth_icon(
                ctx,
                d2d_factory,
                bt_rect,
                connectivity.bluetooth.adapter_present && connectivity.bluetooth.enabled,
                bt_connected,
                text_pri,
                accent,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::Connectivity {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::HardwareStats => {
            let font_sz = 10.5;
            let cpu_val = format!("{:.0}%", hw.cpu_percent);
            let (dot_col, lbl2, val2) = match (hw.gpu_percent, hw.gpu_name.as_ref()) {
                (Some(pct), _) => {
                    let c = if pct >= 80.0 {
                        [0.98, 0.45, 0.42, 0.95]
                    } else if pct >= 1.0 {
                        [0.35, 0.88, 0.65, 0.95]
                    } else {
                        [0.55, 0.62, 0.72, 0.85]
                    };
                    (c, "GPU", format!("{pct:.0}%"))
                }
                (None, Some(_)) => ([0.55, 0.62, 0.72, 0.85], "GPU", "OFF".to_string()),
                (None, None) => (
                    [0.52, 0.80, 0.98, 0.92],
                    "RAM",
                    format!("{:.0}%", hw.ram_percent),
                ),
            };

            let dot_d = 5.5;
            let dot_gap = 5.0;
            let kv_gap = 4.0;
            let cluster_gap = 12.0;

            let w_cpu_lbl = measure_text_width(dwrite, "CPU", font_sz, 500);
            let w_cpu_val = measure_text_width(dwrite, &cpu_val, font_sz, 600);
            let w_gpu_lbl = measure_text_width(dwrite, lbl2, font_sz, 500);
            let w_gpu_val = measure_text_width(dwrite, &val2, font_sz, 600);

            let total_w = dot_d
                + dot_gap
                + w_cpu_lbl
                + kv_gap
                + w_cpu_val
                + cluster_gap
                + dot_d
                + dot_gap
                + w_gpu_lbl
                + kv_gap
                + w_gpu_val;
            let mut sx = r[0] + (r[2] - total_w) * 0.5;
            let dot_y = center_y + 0.5;

            draw_status_dot(ctx, sx + dot_d * 0.5, dot_y, dot_d, accent);
            sx += dot_d + dot_gap;
            draw_text_vcenter(
                ctx,
                dwrite,
                "CPU",
                [sx, r[1], w_cpu_lbl + 2.0, r[3]],
                font_sz,
                500,
                text_sec,
                false,
            );
            sx += w_cpu_lbl + kv_gap;
            draw_text_vcenter(
                ctx,
                dwrite,
                &cpu_val,
                [sx, r[1], w_cpu_val + 2.0, r[3]],
                font_sz,
                600,
                text_pri,
                false,
            );
            sx += w_cpu_val + cluster_gap;

            draw_status_dot(ctx, sx + dot_d * 0.5, dot_y, dot_d, dot_col);
            sx += dot_d + dot_gap;
            draw_text_vcenter(
                ctx,
                dwrite,
                lbl2,
                [sx, r[1], w_gpu_lbl + 2.0, r[3]],
                font_sz,
                500,
                text_sec,
                false,
            );
            sx += w_gpu_lbl + kv_gap;
            draw_text_vcenter(
                ctx,
                dwrite,
                &val2,
                [sx, r[1], w_gpu_val + 2.0, r[3]],
                font_sz,
                600,
                text_pri,
                false,
            );
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::HardwareStats {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::MediaLyrics => {
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::MediaWidgetZone {
                    widget_id: w.id.clone(),
                },
            });
            let ctrl_x = if media.active && !media.title.is_empty() && r[2] >= 135.0 {
                let art_sz = 22.0;
                let art_r = [r[0] + 2.0, center_y - art_sz * 0.5, art_sz, art_sz];
                draw_rounded_album_art(
                    ctx,
                    d2d_factory,
                    art_r,
                    6.0,
                    tokens,
                    accent,
                    album_bmp,
                    media.is_playing,
                );
                let txt_x = art_r[0] + art_sz + 7.0;
                let show_spec = cfg.enable_audio_visualizer
                    && media.is_playing
                    && spectrum_has_signal(extra.audio_spectrum);
                let spec_reserve = if show_spec { 24.0 } else { 0.0 };
                let text_w = (r[2] - 78.0 - spec_reserve - (txt_x - r[0])).max(58.0);
                let title = truncate_chars(&media.title, if lyric.is_some() { 22 } else { 16 });
                let sub = lyric
                    .filter(|l| !l.trim().is_empty())
                    .map(|l| (truncate_chars(l, 26), accent))
                    .or_else(|| {
                        (!media.artist.trim().is_empty())
                            .then(|| (truncate_chars(&media.artist, 22), text_sec))
                    });
                if let Some((sub_txt, sub_col)) = sub {
                    draw_text(
                        ctx,
                        dwrite,
                        &title,
                        [txt_x, r[1] + 1.0, text_w, 15.0],
                        10.4,
                        600,
                        text_pri,
                        false,
                        false,
                    );
                    draw_text(
                        ctx,
                        dwrite,
                        &sub_txt,
                        [txt_x, r[1] + 15.5, text_w, 14.0],
                        9.2,
                        500,
                        sub_col,
                        false,
                        false,
                    );
                } else {
                    draw_text_vcenter(
                        ctx,
                        dwrite,
                        &title,
                        [txt_x, r[1], text_w, r[3]],
                        10.8,
                        500,
                        text_pri,
                        false,
                    );
                }
                if show_spec {
                    let spec_x = r[0] + r[2] - 75.0 - 23.0;
                    draw_mini_spectrum_bars(
                        ctx,
                        [spec_x, center_y - 7.5, 20.0, 15.0],
                        extra.audio_spectrum,
                        accent,
                    );
                }
                r[0] + r[2] - 75.0
            } else {
                r[0] + 1.0
            };

            let prev_r = [ctrl_x, center_y - 13.0, 22.0, 26.0];
            let play_r = [ctrl_x + 24.0, center_y - 13.0, 26.0, 26.0];
            let next_r = [ctrl_x + 52.0, center_y - 13.0, 22.0, 26.0];

            let hp = step_hover(
                hover_weights,
                "m_prev",
                pt_in_rect(cursor_dip, prev_r),
                dt,
                any_animating,
            );
            let hl = step_hover(
                hover_weights,
                "m_play",
                pt_in_rect(cursor_dip, play_r),
                dt,
                any_animating,
            );
            let hn = step_hover(
                hover_weights,
                "m_next",
                pt_in_rect(cursor_dip, next_r),
                dt,
                any_animating,
            );
            if hp > 0.01 {
                draw_glass_pill(
                    ctx,
                    prev_r,
                    8.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * hp],
                    [0.0; 4],
                    0.0,
                );
            }
            let play_alpha = if media.is_playing {
                0.13 + 0.10 * hl
            } else {
                0.06 + 0.10 * hl
            };
            draw_glass_pill(
                ctx,
                play_r,
                9.0,
                [accent[0], accent[1], accent[2], play_alpha],
                [
                    accent[0],
                    accent[1],
                    accent[2],
                    if media.is_playing { 0.24 } else { 0.0 },
                ],
                0.7,
            );
            if hn > 0.01 {
                draw_glass_pill(
                    ctx,
                    next_r,
                    8.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * hn],
                    [0.0; 4],
                    0.0,
                );
            }

            draw_media_glyph(ctx, d2d_factory, prev_r, MediaGlyph::Prev, text_sec);
            draw_media_glyph(
                ctx,
                d2d_factory,
                play_r,
                if media.is_playing {
                    MediaGlyph::Pause
                } else {
                    MediaGlyph::Play
                },
                if media.is_playing { accent } else { text_pri },
            );
            draw_media_glyph(ctx, d2d_factory, next_r, MediaGlyph::Next, text_sec);

            hits.push(DockHitZone {
                rect: prev_r,
                kind: HitAction::MediaPrev,
            });
            hits.push(DockHitZone {
                rect: play_r,
                kind: HitAction::MediaPlayPause,
            });
            hits.push(DockHitZone {
                rect: next_r,
                kind: HitAction::MediaNext,
            });
        }
        DockWidgetKind::CustomButton => {
            let h = step_hover(
                hover_weights,
                &format!("cb:{}", w.id),
                pt_in_rect(cursor_dip, r),
                dt,
                any_animating,
            );
            draw_glass_pill(
                ctx,
                r,
                10.0,
                [
                    hover_bg[0],
                    hover_bg[1],
                    hover_bg[2],
                    hover_bg[3] * (0.45 + 0.55 * h),
                ],
                [accent[0], accent[1], accent[2], 0.22 * h],
                0.7,
            );
            let has_lbl = !w.label.trim().is_empty();
            let icon_r = if has_lbl {
                [r[0] + 6.0, center_y - 9.0, 18.0, 18.0]
            } else {
                [r[0] + (r[2] - 20.0) * 0.5, center_y - 10.0, 20.0, 20.0]
            };
            if !w.icon_path.trim().is_empty()
                || (!w.command.trim().is_empty() && !w.command.contains("://"))
            {
                let ckey = format!("cb:{}:{}:{}", w.id, w.command, w.icon_path);
                draw_app_icon(
                    ctx,
                    d2d_factory,
                    &ckey,
                    &w.command,
                    &w.icon_path,
                    None,
                    0,
                    icon_r,
                    accent,
                    icon_cache,
                );
            } else {
                draw_external_icon(ctx, d2d_factory, icon_r, accent);
            }
            if has_lbl {
                draw_text_vcenter(
                    ctx,
                    dwrite,
                    &truncate_chars(w.label.trim(), 7),
                    [r[0] + 27.0, r[1], (r[2] - 31.0).max(20.0), r[3]],
                    10.2,
                    500,
                    text_pri,
                    false,
                );
            }
            hits.push(DockHitZone {
                rect: r,
                kind: HitAction::CustomButton {
                    widget_id: w.id.clone(),
                    command: w.command.clone(),
                    args: w.args.clone(),
                },
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_widget_v(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    w: &DockWidgetConfig,
    r: [f32; 4],
    cap_x: f32,
    cap_w: f32,
    cfg: &MiniGlassConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    weather: &WeatherSnapshot,
    battery: &BatterySnapshot,
    system_battery: &SystemBatteryStatus,
    connectivity: &ConnectivitySnapshot,
    battery_pulse: f32,
    audio: &AudioStatus,
    now_str: &(String, String),
    alarm_lbl: Option<&str>,
    alarm_active: bool,
    cursor_dip: Option<[f32; 2]>,
    dt: f32,
    hits: &mut Vec<DockHitZone>,
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hover_weights: &mut HashMap<String, f32>,
    extra: &DockExtraState<'_>,
    any_animating: &mut bool,
) {
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let hover_bg = surface_fill(tokens, 0.14);
    let center_x = cap_x + cap_w * 0.5;
    let top = r[1];

    match w.kind {
        DockWidgetKind::Launcher => {
            let orb_rect = [center_x - 17.0, top, 34.0, 34.0];
            let h_win = step_hover(
                hover_weights,
                "launcher",
                pt_in_rect(cursor_dip, orb_rect),
                dt,
                any_animating,
            );
            if h_win > 0.01 {
                draw_glass_pill(
                    ctx,
                    orb_rect,
                    10.5,
                    [accent[0], accent[1], accent[2], 0.16 * h_win],
                    [accent[0], accent[1], accent[2], 0.30 * h_win],
                    0.8,
                );
            }
            draw_win11_logo(ctx, orb_rect, 1.0 + 0.08 * h_win);
            hits.push(DockHitZone {
                rect: orb_rect,
                kind: HitAction::Launcher,
            });
        }
        DockWidgetKind::AppsStrip => {}
        DockWidgetKind::VirtualDesktops => {
            let btn = [cap_x + 5.0, top, cap_w - 10.0, 34.0];
            let h = step_hover(
                hover_weights,
                &format!("vdesk:{}", w.id),
                pt_in_rect(cursor_dip, btn),
                dt,
                any_animating,
            );
            draw_glass_pill(
                ctx,
                btn,
                9.0,
                surface_fill(tokens, 0.08 + 0.08 * h),
                [accent[0], accent[1], accent[2], 0.18 + 0.24 * h],
                0.75,
            );
            let vd = extra.virtual_desktops;
            let idx_str = format!("{}/{}", vd.current_index + 1, vd.count.max(1));
            draw_text_centered(
                ctx,
                dwrite,
                tr(cfg.language, "virtual_desktops.short"),
                [btn[0], btn[1] + 3.0, btn[2], 12.0],
                7.6,
                700,
                text_sec,
            );
            draw_text_centered(
                ctx,
                dwrite,
                &idx_str,
                [btn[0], btn[1] + 15.0, btn[2], 16.0],
                10.2,
                700,
                text_pri,
            );
            hits.push(DockHitZone {
                rect: btn,
                kind: HitAction::VirtualDesktops {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::FocusMode => {
            let focus = extra.focus;
            let phase = focus.phase();
            let box_r = [cap_x + 5.0, top, cap_w - 10.0, 44.0];
            let top_btn = [box_r[0], box_r[1], box_r[2], 26.0];
            let reset_btn = [box_r[0], box_r[1] + 28.0, box_r[2], 16.0];
            let h_main = step_hover(
                hover_weights,
                &format!("focus_main:{}", w.id),
                pt_in_rect(cursor_dip, top_btn),
                dt,
                any_animating,
            );
            let h_reset = step_hover(
                hover_weights,
                &format!("focus_reset:{}", w.id),
                pt_in_rect(cursor_dip, reset_btn),
                dt,
                any_animating,
            );
            let phase_col = match phase {
                FocusPhase::Idle => text_sec,
                FocusPhase::Work => accent,
                FocusPhase::ShortBreak | FocusPhase::LongBreak => [0.30, 0.85, 0.56, 1.0],
            };
            draw_glass_pill(
                ctx,
                top_btn,
                8.0,
                if phase != FocusPhase::Idle {
                    [phase_col[0], phase_col[1], phase_col[2], 0.16 + 0.10 * h_main]
                } else {
                    surface_fill(tokens, 0.08 + 0.08 * h_main)
                },
                [phase_col[0], phase_col[1], phase_col[2], 0.32],
                0.7,
            );
            let lbl = if phase == FocusPhase::Idle {
                tr(cfg.language, "focus.work").to_string()
            } else {
                focus.format_remaining()
            };
            draw_text_centered(ctx, dwrite, &lbl, top_btn, 9.6, 700, text_pri);

            draw_glass_pill(
                ctx,
                reset_btn,
                6.0,
                surface_fill(tokens, 0.06 + 0.10 * h_reset),
                [0.0; 4],
                0.0,
            );
            draw_text_centered(
                ctx,
                dwrite,
                tr(cfg.language, "focus.reset"),
                reset_btn,
                7.8,
                600,
                text_sec,
            );

            hits.push(DockHitZone {
                rect: top_btn,
                kind: HitAction::FocusTogglePause {
                    widget_id: w.id.clone(),
                },
            });
            hits.push(DockHitZone {
                rect: reset_btn,
                kind: HitAction::FocusReset {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::FolderStack => {
            let open = hover_weights
                .get("_stacks_flyout_open")
                .copied()
                .unwrap_or(0.0)
                > 0.5;
            let btn = [center_x - 16.0, top, 32.0, 32.0];
            let h = step_hover(
                hover_weights,
                &format!("stack:{}", w.id),
                pt_in_rect(cursor_dip, btn),
                dt,
                any_animating,
            );
            let bg_mix = if open { 1.0 } else { h };
            if bg_mix > 0.01 {
                draw_glass_pill(
                    ctx,
                    btn,
                    10.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * bg_mix],
                    [
                        accent[0],
                        accent[1],
                        accent[2],
                        if open { 0.36 } else { 0.24 * h },
                    ],
                    0.7,
                );
            }
            let cx = center_x;
            let cy = top + 16.0;
            let back_col = [
                text_sec[0] + (accent[0] - text_sec[0]) * (0.25 + 0.45 * bg_mix),
                text_sec[1] + (accent[1] - text_sec[1]) * (0.25 + 0.45 * bg_mix),
                text_sec[2] + (accent[2] - text_sec[2]) * (0.25 + 0.45 * bg_mix),
                0.55,
            ];
            let front_col = [
                text_sec[0] + (text_pri[0] - text_sec[0]) * (0.55 + 0.45 * bg_mix),
                text_sec[1] + (text_pri[1] - text_sec[1]) * (0.55 + 0.45 * bg_mix),
                text_sec[2] + (text_pri[2] - text_sec[2]) * (0.55 + 0.45 * bg_mix),
                0.94,
            ];
            draw_glass_pill(
                ctx,
                [cx - 7.5, cy - 8.5, 15.0, 11.0],
                3.0,
                back_col,
                [1.0, 1.0, 1.0, 0.20],
                0.6,
            );
            draw_glass_pill(
                ctx,
                [cx - 8.5, cy - 5.5, 7.5, 4.0],
                1.8,
                front_col,
                [0.0; 4],
                0.0,
            );
            draw_glass_pill(
                ctx,
                [cx - 9.0, cy - 3.5, 18.0, 12.5],
                3.5,
                [accent[0], accent[1], accent[2], 0.28 + 0.22 * bg_mix],
                front_col,
                1.1,
            );
            hits.push(DockHitZone {
                rect: btn,
                kind: HitAction::FolderStack {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Notifications => {
            let open = hover_weights
                .get("_notif_popup_open")
                .copied()
                .unwrap_or(0.0)
                > 0.5;
            let unread = hover_weights
                .get("_notif_unread_count")
                .copied()
                .unwrap_or(0.0)
                .round()
                .max(0.0) as usize;
            let btn = [center_x - 16.0, top, 32.0, 32.0];
            let h = step_hover(
                hover_weights,
                &format!("notif:{}", w.id),
                pt_in_rect(cursor_dip, btn),
                dt,
                any_animating,
            );
            let bg_mix = if open { 1.0 } else { h };
            if bg_mix > 0.01 {
                draw_glass_pill(
                    ctx,
                    btn,
                    10.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * bg_mix],
                    [
                        accent[0],
                        accent[1],
                        accent[2],
                        if open { 0.36 } else { 0.24 * h },
                    ],
                    0.7,
                );
            }
            let bell_col = [
                text_sec[0] + (text_pri[0] - text_sec[0]) * (0.50 + 0.50 * bg_mix),
                text_sec[1] + (text_pri[1] - text_sec[1]) * (0.50 + 0.50 * bg_mix),
                text_sec[2] + (text_pri[2] - text_sec[2]) * (0.50 + 0.50 * bg_mix),
                0.94,
            ];
            draw_bell_icon(
                ctx,
                d2d_factory,
                [center_x - 10.0, top + 6.0, 20.0, 20.0],
                bell_col,
            );
            if let Some(badge) = format_unread_badge(unread) {
                let bw = if badge.len() >= 3 {
                    20.0
                } else if badge.len() == 2 {
                    16.0
                } else {
                    13.0
                };
                let bh = 12.5;
                let badge_rect = [btn[0] + btn[2] - bw - 1.0, btn[1] + 1.5, bw, bh];
                draw_glass_pill(
                    ctx,
                    badge_rect,
                    bh * 0.5,
                    [0.95, 0.28, 0.34, 0.96],
                    [1.0, 1.0, 1.0, 0.28],
                    0.6,
                );
                draw_text_centered(
                    ctx,
                    dwrite,
                    &badge,
                    [
                        badge_rect[0],
                        badge_rect[1] - 0.5,
                        badge_rect[2],
                        badge_rect[3],
                    ],
                    8.0,
                    700,
                    [1.0, 1.0, 1.0, 0.98],
                );
            }
            hits.push(DockHitZone {
                rect: btn,
                kind: HitAction::Notifications {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::TrayOverflow => {
            let open = hover_weights.get("_tray_flyout_open").copied().unwrap_or(0.0) > 0.5;
            let btn = [center_x - 14.0, top, 28.0, 28.0];
            let h = step_hover(
                hover_weights,
                "tray_overflow",
                pt_in_rect(cursor_dip, btn),
                dt,
                any_animating,
            );
            if open || h > 0.01 {
                let fill = if open {
                    [accent[0], accent[1], accent[2], 0.22]
                } else {
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                };
                let border = if open {
                    [accent[0], accent[1], accent[2], 0.42]
                } else {
                    [0.0; 4]
                };
                draw_glass_pill(ctx, btn, 9.0, fill, border, if open { 0.8 } else { 0.0 });
            }
            let chev_col = if open {
                accent
            } else {
                [
                    text_sec[0] + (text_pri[0] - text_sec[0]) * (0.45 + 0.55 * h),
                    text_sec[1] + (text_pri[1] - text_sec[1]) * (0.45 + 0.55 * h),
                    text_sec[2] + (text_pri[2] - text_sec[2]) * (0.45 + 0.55 * h),
                    0.92,
                ]
            };
            draw_tray_chevron_icon(
                ctx,
                d2d_factory,
                [center_x - 10.0, top + 4.0, 20.0, 20.0],
                open,
                chev_col,
            );
            hits.push(DockHitZone {
                rect: btn,
                kind: HitAction::TrayOverflow {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::TraySettings => {
            let btn = [center_x - 16.0, top, 32.0, 32.0];
            let h = step_hover(
                hover_weights,
                "settings",
                pt_in_rect(cursor_dip, btn),
                dt,
                any_animating,
            );
            if h > 0.01 {
                draw_glass_pill(
                    ctx,
                    btn,
                    10.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h],
                    [0.0; 4],
                    0.0,
                );
            }
            let gear_col = [
                text_sec[0] + (text_pri[0] - text_sec[0]) * (0.45 + 0.55 * h),
                text_sec[1] + (text_pri[1] - text_sec[1]) * (0.45 + 0.55 * h),
                text_sec[2] + (text_pri[2] - text_sec[2]) * (0.45 + 0.55 * h),
                0.92,
            ];
            draw_gear_icon(
                ctx,
                d2d_factory,
                [center_x - 12.0, top + 4.0, 24.0, 24.0],
                gear_col,
            );
            hits.push(DockHitZone {
                rect: btn,
                kind: HitAction::Settings {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Power => {
            let btn = [center_x - 16.0, top, 32.0, 32.0];
            let open = hover_weights.get("_power_popup_open").copied().unwrap_or(0.0) > 0.5;
            let h = step_hover(
                hover_weights,
                &format!("power:{}", w.id),
                pt_in_rect(cursor_dip, btn),
                dt,
                any_animating,
            );
            if open || h > 0.01 {
                let fill = if open {
                    [accent[0], accent[1], accent[2], 0.22]
                } else {
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                };
                let border = if open {
                    [accent[0], accent[1], accent[2], 0.42]
                } else {
                    [0.0; 4]
                };
                draw_glass_pill(ctx, btn, 10.0, fill, border, if open { 0.75 } else { 0.0 });
            }
            let pwr_col = if open {
                accent
            } else {
                [
                    text_sec[0] + (text_pri[0] - text_sec[0]) * (0.55 + 0.45 * h),
                    text_sec[1] + (text_pri[1] - text_sec[1]) * (0.55 + 0.45 * h),
                    text_sec[2] + (text_pri[2] - text_sec[2]) * (0.55 + 0.45 * h),
                    0.94,
                ]
            };
            draw_power_icon(
                ctx,
                d2d_factory,
                [center_x - 10.0, top + 6.0, 20.0, 20.0],
                pwr_col,
            );
            hits.push(DockHitZone {
                rect: btn,
                kind: HitAction::Power {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Clock => {
            let cr = [cap_x + 4.0, top, cap_w - 8.0, 31.0];
            let time_size = if now_str.0.len() > 8 {
                8.6
            } else if now_str.0.len() > 5 {
                10.0
            } else {
                12.5
            };
            draw_text_centered(
                ctx,
                dwrite,
                &now_str.0,
                [cr[0], cr[1], cr[2], 17.0],
                time_size,
                600,
                text_pri,
            );
            draw_text_centered(
                ctx,
                dwrite,
                &now_str.1,
                [cr[0], cr[1] + 16.0, cr[2], 14.0],
                9.0,
                500,
                text_sec,
            );
            hits.push(DockHitZone {
                rect: cr,
                kind: HitAction::Clock {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::AlarmsTimers => {
            let ar = [cap_x + 6.0, top, cap_w - 12.0, r[3]];
            let h = step_hover(
                hover_weights,
                &format!("w:{}", w.id),
                pt_in_rect(cursor_dip, ar),
                dt,
                any_animating,
            );
            if let Some(lbl) = alarm_lbl {
                draw_glass_pill(
                    ctx,
                    ar,
                    11.0,
                    [accent[0], accent[1], accent[2], if alarm_active { 0.19 } else { 0.11 }],
                    [accent[0], accent[1], accent[2], 0.34],
                    0.75,
                );
                draw_text_centered(ctx, dwrite, lbl, ar, 9.5, 600, text_pri);
            } else {
                if h > 0.01 {
                    draw_glass_pill(
                        ctx,
                        ar,
                        9.0,
                        [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h],
                        [0.0; 4],
                        0.0,
                    );
                }
                draw_timer_icon(
                    ctx,
                    d2d_factory,
                    [center_x - 7.0, top + (r[3] - 14.0) * 0.5, 14.0, 14.0],
                    text_sec,
                );
            }
            hits.push(DockHitZone {
                rect: ar,
                kind: HitAction::AlarmsTimers {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Weather => {
            let wr = [cap_x + 5.0, top, cap_w - 10.0, r[3]];
            let h = step_hover(
                hover_weights,
                &format!("w:{}", w.id),
                pt_in_rect(cursor_dip, wr),
                dt,
                any_animating,
            );
            draw_weather_pill_v(ctx, dwrite, d2d_factory, wr, weather, tokens, accent, h);
            hits.push(DockHitZone {
                rect: wr,
                kind: HitAction::Weather {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::QuickControls => {
            let vr = [center_x - 19.0, top, 38.0, 34.0];
            let h = step_hover(
                hover_weights,
                "volume",
                pt_in_rect(cursor_dip, vr),
                dt,
                any_animating,
            );
            if h > 0.01 {
                draw_glass_pill(
                    ctx,
                    vr,
                    10.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h],
                    [0.0; 4],
                    0.0,
                );
            }
            draw_speaker_icon(
                ctx,
                d2d_factory,
                [center_x - 8.5, top + 2.0, 17.0, 16.0],
                text_pri,
                audio.muted,
            );
            let lbl = if audio.muted {
                "Mute".to_string()
            } else {
                format!("{}%", audio.volume_percent.round() as i32)
            };
            draw_text_centered(
                ctx,
                dwrite,
                &lbl,
                [cap_x + 4.0, top + 18.0, cap_w - 8.0, 14.0],
                9.2,
                500,
                text_sec,
            );
            hits.push(DockHitZone {
                rect: vr,
                kind: HitAction::VolumeMute {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::Battery => {
            if battery_widget_has_content(cfg, battery) && r[3] > 1.0 {
                let br = [cap_x + 5.0, top, cap_w - 10.0, r[3]];
                let h = step_hover(
                    hover_weights,
                    &format!("batt:{}", w.id),
                    pt_in_rect(cursor_dip, br),
                    dt,
                    any_animating,
                );
                draw_battery_pill_v(
                    ctx,
                    dwrite,
                    d2d_factory,
                    br,
                    cfg,
                    battery,
                    tokens,
                    accent,
                    h,
                    battery_pulse,
                );
                hits.push(DockHitZone {
                    rect: br,
                    kind: HitAction::Battery {
                        widget_id: w.id.clone(),
                    },
                });
            }
        }
        DockWidgetKind::SystemBattery => {
            if system_battery.has_battery && r[3] > 1.0 {
                let br = [cap_x + 5.0, top, cap_w - 10.0, r[3]];
                let open = hover_weights
                    .get("_sys_batt_popup_open")
                    .copied()
                    .unwrap_or(0.0)
                    > 0.5;
                let h = step_hover(
                    hover_weights,
                    &format!("sys_batt:{}", w.id),
                    pt_in_rect(cursor_dip, br),
                    dt,
                    any_animating,
                );
                if open || h > 0.01 {
                    let fill = if open {
                        [accent[0], accent[1], accent[2], 0.20]
                    } else {
                        [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                    };
                    let border = if open {
                        [accent[0], accent[1], accent[2], 0.40]
                    } else {
                        [0.0; 4]
                    };
                    draw_glass_pill(ctx, br, 10.0, fill, border, if open { 0.75 } else { 0.0 });
                }
                let meter_r = [center_x - 10.0, top + 5.0, 20.0, 11.0];
                draw_battery_meter(
                    ctx,
                    d2d_factory,
                    meter_r,
                    system_battery.percent,
                    system_battery.is_charging,
                    false,
                    20,
                    10,
                    tokens,
                    accent,
                    1.0,
                );
                if system_battery.is_charging {
                    draw_charging_bolt_icon(
                        ctx,
                        d2d_factory,
                        [meter_r[0] + 5.0, meter_r[1] + 1.5, 8.0, 8.0],
                        [1.0, 1.0, 1.0, 0.96],
                    );
                }
                let pct_col = if !system_battery.is_charging && system_battery.percent <= 20 {
                    battery_status_color(
                        system_battery.percent,
                        false,
                        false,
                        20,
                        10,
                        tokens,
                        accent,
                        1.0,
                    )
                } else {
                    text_pri
                };
                draw_text_centered(
                    ctx,
                    dwrite,
                    &format!("{}%", system_battery.percent),
                    [br[0], top + 18.0, br[2], 12.0],
                    9.2,
                    600,
                    pct_col,
                );
                hits.push(DockHitZone {
                    rect: br,
                    kind: HitAction::SystemBattery {
                        widget_id: w.id.clone(),
                    },
                });
            }
        }
        DockWidgetKind::Connectivity => {
            let cr = [center_x - 21.0, top, 42.0, 32.0];
            let open = hover_weights.get("_conn_popup_open").copied().unwrap_or(0.0) > 0.5;
            let h = step_hover(
                hover_weights,
                &format!("conn:{}", w.id),
                pt_in_rect(cursor_dip, cr),
                dt,
                any_animating,
            );
            if open || h > 0.01 {
                let fill = if open {
                    [accent[0], accent[1], accent[2], 0.20]
                } else {
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * h]
                };
                let border = if open {
                    [accent[0], accent[1], accent[2], 0.40]
                } else {
                    [0.0; 4]
                };
                draw_glass_pill(ctx, cr, 10.0, fill, border, if open { 0.75 } else { 0.0 });
            }
            let muted_col = [text_sec[0], text_sec[1], text_sec[2], text_sec[3] * 0.45];
            let net_rect = [center_x - 16.5, top + 8.0, 15.0, 15.0];
            match connectivity.primary_network {
                NetworkKind::Ethernet => {
                    draw_ethernet_icon(ctx, d2d_factory, net_rect, true, text_pri);
                }
                NetworkKind::Wifi => {
                    draw_wifi_icon(
                        ctx,
                        d2d_factory,
                        net_rect,
                        connectivity.wifi.signal_percent,
                        true,
                        true,
                        text_pri,
                        muted_col,
                    );
                }
                NetworkKind::Disconnected => {
                    draw_wifi_icon(
                        ctx,
                        d2d_factory,
                        net_rect,
                        0,
                        false,
                        connectivity.wifi.adapter_present && connectivity.wifi.enabled,
                        text_pri,
                        muted_col,
                    );
                }
            }
            let bt_rect = [center_x + 2.0, top + 8.0, 15.0, 15.0];
            let bt_connected = connectivity.bluetooth.devices.iter().any(|d| d.connected);
            draw_bluetooth_icon(
                ctx,
                d2d_factory,
                bt_rect,
                connectivity.bluetooth.adapter_present && connectivity.bluetooth.enabled,
                bt_connected,
                text_pri,
                accent,
            );
            hits.push(DockHitZone {
                rect: cr,
                kind: HitAction::Connectivity {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::HardwareStats => {
            let row1 = [cap_x + 7.0, top, cap_w - 14.0, 15.0];
            let row2 = [cap_x + 7.0, top + 16.0, cap_w - 14.0, 15.0];
            draw_text_vcenter(ctx, dwrite, "CPU", row1, 8.8, 500, text_sec, false);
            draw_text_vcenter(
                ctx,
                dwrite,
                &format!("{:.0}%", hw.cpu_percent),
                row1,
                8.8,
                600,
                text_pri,
                true,
            );
            let (lbl2, val2, col2) = match (hw.gpu_percent, hw.gpu_name.as_ref()) {
                (Some(pct), _) => {
                    let c = if pct >= 80.0 {
                        [0.98, 0.45, 0.42, 0.95]
                    } else if pct >= 1.0 {
                        [0.35, 0.88, 0.65, 0.95]
                    } else {
                        [0.55, 0.62, 0.72, 0.85]
                    };
                    ("GPU", format!("{pct:.0}%"), c)
                }
                (None, Some(_)) => ("GPU", "OFF".to_string(), [0.55, 0.62, 0.72, 0.85]),
                (None, None) => (
                    "RAM",
                    format!("{:.0}%", hw.ram_percent),
                    [0.52, 0.80, 0.98, 0.92],
                ),
            };
            draw_text_vcenter(ctx, dwrite, lbl2, row2, 8.8, 500, col2, false);
            draw_text_vcenter(ctx, dwrite, &val2, row2, 8.8, 600, text_pri, true);
            hits.push(DockHitZone {
                rect: [cap_x + 4.0, top, cap_w - 8.0, 32.0],
                kind: HitAction::HardwareStats {
                    widget_id: w.id.clone(),
                },
            });
        }
        DockWidgetKind::MediaLyrics => {
            let mr = [cap_x + 4.0, top, cap_w - 8.0, 44.0];
            hits.push(DockHitZone {
                rect: mr,
                kind: HitAction::MediaWidgetZone {
                    widget_id: w.id.clone(),
                },
            });
            let play_r = [center_x - 19.0, top, 38.0, 22.0];
            let prev_r = [center_x - 19.0, top + 24.0, 18.0, 18.0];
            let next_r = [center_x + 1.0, top + 24.0, 18.0, 18.0];

            let hl = step_hover(
                hover_weights,
                "m_play",
                pt_in_rect(cursor_dip, play_r),
                dt,
                any_animating,
            );
            let hp = step_hover(
                hover_weights,
                "m_prev",
                pt_in_rect(cursor_dip, prev_r),
                dt,
                any_animating,
            );
            let hn = step_hover(
                hover_weights,
                "m_next",
                pt_in_rect(cursor_dip, next_r),
                dt,
                any_animating,
            );
            let play_fill_alpha = if media.is_playing {
                0.15 + 0.10 * hl
            } else {
                0.08 + 0.08 * hl
            };
            draw_glass_pill(
                ctx,
                play_r,
                9.0,
                [accent[0], accent[1], accent[2], play_fill_alpha],
                [
                    accent[0],
                    accent[1],
                    accent[2],
                    if media.is_playing { 0.30 } else { 0.14 },
                ],
                0.7,
            );
            draw_media_glyph(
                ctx,
                d2d_factory,
                play_r,
                if media.is_playing {
                    MediaGlyph::Pause
                } else {
                    MediaGlyph::Play
                },
                if media.is_playing { accent } else { text_pri },
            );
            if cfg.enable_audio_visualizer
                && media.is_playing
                && spectrum_has_signal(extra.audio_spectrum)
            {
                draw_mini_spectrum_bars(
                    ctx,
                    [play_r[0] + 6.0, play_r[1] + play_r[3] - 6.0, play_r[2] - 12.0, 5.0],
                    extra.audio_spectrum,
                    accent,
                );
            }
            if hp > 0.01 {
                draw_glass_pill(
                    ctx,
                    prev_r,
                    6.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * hp],
                    [0.0; 4],
                    0.0,
                );
            }
            if hn > 0.01 {
                draw_glass_pill(
                    ctx,
                    next_r,
                    6.0,
                    [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * hn],
                    [0.0; 4],
                    0.0,
                );
            }
            let skip_col = [text_pri[0], text_pri[1], text_pri[2], 0.72];
            draw_media_glyph(ctx, d2d_factory, prev_r, MediaGlyph::Prev, skip_col);
            draw_media_glyph(ctx, d2d_factory, next_r, MediaGlyph::Next, skip_col);

            hits.push(DockHitZone {
                rect: play_r,
                kind: HitAction::MediaPlayPause,
            });
            hits.push(DockHitZone {
                rect: prev_r,
                kind: HitAction::MediaPrev,
            });
            hits.push(DockHitZone {
                rect: next_r,
                kind: HitAction::MediaNext,
            });
        }
        DockWidgetKind::CustomButton => {
            let br = [center_x - 16.0, top, 32.0, 32.0];
            let h = step_hover(
                hover_weights,
                &format!("cb:{}", w.id),
                pt_in_rect(cursor_dip, br),
                dt,
                any_animating,
            );
            draw_glass_pill(
                ctx,
                br,
                10.0,
                [
                    hover_bg[0],
                    hover_bg[1],
                    hover_bg[2],
                    hover_bg[3] * (0.45 + 0.55 * h),
                ],
                [accent[0], accent[1], accent[2], 0.22 * h],
                0.7,
            );
            let icon_r = [br[0] + 6.0, br[1] + 6.0, 20.0, 20.0];
            if !w.icon_path.trim().is_empty()
                || (!w.command.trim().is_empty() && !w.command.contains("://"))
            {
                let ckey = format!("cb:{}:{}:{}", w.id, w.command, w.icon_path);
                draw_app_icon(
                    ctx,
                    d2d_factory,
                    &ckey,
                    &w.command,
                    &w.icon_path,
                    None,
                    0,
                    icon_r,
                    accent,
                    icon_cache,
                );
            } else {
                draw_external_icon(ctx, d2d_factory, icon_r, accent);
            }
            hits.push(DockHitZone {
                rect: br,
                kind: HitAction::CustomButton {
                    widget_id: w.id.clone(),
                    command: w.command.clone(),
                    args: w.args.clone(),
                },
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_dock_d2d(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    position: DockPosition,
    mcfg: &DockMonitorConfig,
    compact_morph: f32,
    widgets: &[DockWidgetConfig],
    cfg: &MiniGlassConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    hw: &HardwareSnapshot,
    media: &MediaSnapshot,
    album_bmp: Option<&ID2D1Bitmap1>,
    lyric: Option<&str>,
    weather: &WeatherSnapshot,
    battery: &BatterySnapshot,
    system_battery: &SystemBatteryStatus,
    connectivity: &ConnectivitySnapshot,
    battery_pulse: f32,
    audio: &AudioStatus,
    now_str: &(String, String),
    pinned: &[PinnedApp],
    all_running: &[RunningWindow],
    unpinned_running: &[&RunningWindow],
    flashing_hwnds: &HashSet<isize>,
    attention_pulse: f32,
    alarm_lbl: Option<&str>,
    alarm_active: bool,
    cursor_dip: Option<[f32; 2]>,
    max_mag: f32,
    dt: f32,
    drag_state: Option<&PinnedDragState>,
    last_pinned_slots: &mut Vec<[f32; 4]>,
    last_apps_strip_rect: &mut [f32; 4],
    hits: &mut Vec<DockHitZone>,
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hover_weights: &mut HashMap<String, f32>,
    extra: &DockExtraState<'_>,
    any_animating: &mut bool,
) {
    let is_vertical = matches!(position, DockPosition::Left | DockPosition::Right);
    let pad = SHADOW_PAD_DIP * (1.0 - compact_morph.clamp(0.0, 1.0));
    let cap_x = pad;
    let cap_y = pad;
    let cap_w = (dip_w - pad * 2.0).max(20.0);
    let cap_h = (dip_h - pad * 2.0).max(20.0);
    if (is_vertical && cap_w > cap_h) || (!is_vertical && cap_h > cap_w) {
        return;
    }
    let div_col = hairline_color(tokens, 0.17);
    let cap_bounds = [cap_x, cap_y, cap_w, cap_h];

    let include_widget = |w: &&DockWidgetConfig, zone: DockZone| {
        w.visible
            && w.zone == zone
            && w.kind != DockWidgetKind::AppsStrip
            && (w.kind != DockWidgetKind::Battery || battery_widget_has_content(cfg, battery))
            && (w.kind != DockWidgetKind::SystemBattery || system_battery.has_battery)
    };
    let left_widgets: Vec<&DockWidgetConfig> = widgets
        .iter()
        .filter(|w| include_widget(w, DockZone::Left))
        .collect();
    let center_widgets: Vec<&DockWidgetConfig> = widgets
        .iter()
        .filter(|w| include_widget(w, DockZone::Center))
        .collect();
    let right_widgets: Vec<&DockWidgetConfig> = widgets
        .iter()
        .filter(|w| include_widget(w, DockZone::Right))
        .collect();

    if is_vertical {
        let mut cur = cap_y + 10.0;
        if !left_widgets.is_empty() {
            for (idx, w) in left_widgets.iter().enumerate() {
                if idx > 0 {
                    cur += 4.0;
                    draw_hairline_h(ctx, cap_x + 12.0, cur, cap_w - 24.0, div_col);
                    cur += 5.0;
                }
                let h = vertical_widget_height_dip(w, cfg, battery, system_battery, alarm_lbl);
                draw_widget_v(
                    ctx,
                    dwrite,
                    d2d_factory,
                    w,
                    [cap_x + 4.0, cur, cap_w - 8.0, h],
                    cap_x,
                    cap_w,
                    cfg,
                    tokens,
                    accent,
                    hw,
                    media,
                    weather,
                    battery,
                    system_battery,
                    connectivity,
                    battery_pulse,
                    audio,
                    now_str,
                    alarm_lbl,
                    alarm_active,
                    cursor_dip,
                    dt,
                    hits,
                    icon_cache,
                    hover_weights,
                    extra,
                    any_animating,
                );
                cur += h;
            }
            cur += 7.0;
            draw_hairline_h(ctx, cap_x + 12.0, cur, cap_w - 24.0, div_col);
            cur += 9.0;
        }

        let mut bottom = cap_y + cap_h - 10.0;
        if !right_widgets.is_empty() {
            for (idx, w) in right_widgets.iter().rev().enumerate() {
                if idx > 0 {
                    bottom -= 5.0;
                    draw_hairline_h(ctx, cap_x + 12.0, bottom, cap_w - 24.0, div_col);
                    bottom -= 5.0;
                }
                let h = vertical_widget_height_dip(w, cfg, battery, system_battery, alarm_lbl);
                bottom -= h;
                draw_widget_v(
                    ctx,
                    dwrite,
                    d2d_factory,
                    w,
                    [cap_x + 4.0, bottom, cap_w - 8.0, h],
                    cap_x,
                    cap_w,
                    cfg,
                    tokens,
                    accent,
                    hw,
                    media,
                    weather,
                    battery,
                    system_battery,
                    connectivity,
                    battery_pulse,
                    audio,
                    now_str,
                    alarm_lbl,
                    alarm_active,
                    cursor_dip,
                    dt,
                    hits,
                    icon_cache,
                    hover_weights,
                    extra,
                    any_animating,
                );
            }
            bottom -= 7.0;
            draw_hairline_h(ctx, cap_x + 12.0, bottom, cap_w - 24.0, div_col);
            bottom -= 6.0;
        }

        let mut center_reserve = 0.0;
        for w in &center_widgets {
            center_reserve += vertical_widget_height_dip(w, cfg, battery, system_battery, alarm_lbl) + 10.0;
        }
        let apps_end = draw_apps_strip(
            ctx,
            d2d_factory,
            position,
            cap_bounds,
            cur,
            (bottom - center_reserve).max(cur),
            true,
            mcfg,
            tokens,
            accent,
            pinned,
            all_running,
            unpinned_running,
            flashing_hwnds,
            cfg.dock.show_attention_badges,
            attention_pulse,
            cfg.dock.show_progress_indicators,
            cursor_dip,
            max_mag,
            dt,
            drag_state,
            last_pinned_slots,
            last_apps_strip_rect,
            hits,
            icon_cache,
            hover_weights,
            any_animating,
        );
        let mut cy = apps_end + 4.0;
        for w in center_widgets {
            let h = vertical_widget_height_dip(w, cfg, battery, system_battery, alarm_lbl);
            if cy + h > bottom {
                break;
            }
            draw_widget_v(
                ctx,
                dwrite,
                d2d_factory,
                w,
                [cap_x + 4.0, cy, cap_w - 8.0, h],
                cap_x,
                cap_w,
                cfg,
                tokens,
                accent,
                hw,
                media,
                weather,
                battery,
                system_battery,
                connectivity,
                battery_pulse,
                audio,
                now_str,
                alarm_lbl,
                alarm_active,
                cursor_dip,
                dt,
                hits,
                icon_cache,
                hover_weights,
                extra,
                any_animating,
            );
            cy += h + 10.0;
        }
        return;
    }

    // === HORIZONTAL HALOBAR-INSPIRED DOCK ===
    let mut cur = cap_x + 12.0;
    let center_y = cap_y + cap_h * 0.5;
    let batt_budget = 260.0_f32.min((cap_w * 0.28).max(74.0));
    let (_, batt_mode) = resolve_battery_dock_layout(cfg, battery, batt_budget);

    let clock_is_wide = now_str.0.len() > 5;
    if !left_widgets.is_empty() {
        for (idx, w) in left_widgets.iter().enumerate() {
            if idx > 0 {
                cur += 7.0;
                draw_hairline_v(ctx, cur, center_y - 11.0, 22.0, div_col);
                cur += 7.0;
            }
            let ww = horizontal_widget_width_dip(
                w,
                cfg,
                clock_is_wide,
                media,
                lyric,
                weather,
                battery,
                system_battery,
                alarm_lbl,
                batt_budget,
            );
            let h = if w.kind == DockWidgetKind::Launcher { 34.0 } else { 30.0 };
            draw_widget_h(
                ctx,
                dwrite,
                d2d_factory,
                w,
                [cur, center_y - h * 0.5, ww, h],
                center_y,
                cfg,
                tokens,
                accent,
                hw,
                media,
                album_bmp,
                lyric,
                weather,
                battery,
                system_battery,
                connectivity,
                batt_mode,
                battery_pulse,
                audio,
                now_str,
                alarm_lbl,
                alarm_active,
                cursor_dip,
                dt,
                hits,
                icon_cache,
                hover_weights,
                extra,
                any_animating,
            );
            cur += ww;
        }
        cur += 8.0;
        draw_hairline_v(ctx, cur, center_y - 11.0, 22.0, div_col);
        cur += 9.0;
    }

    let total_apps = pinned.len()
        + if mcfg.show_running_apps {
            unpinned_running.len()
        } else {
            0
        };
    let min_apps_reserve = (total_apps.min(8) as f32) * 32.0;
    let full_right_w: f32 = right_widgets
        .iter()
        .enumerate()
        .map(|(i, w)| {
            horizontal_widget_width_dip(
                w,
                cfg,
                clock_is_wide,
                media,
                lyric,
                weather,
                battery,
                system_battery,
                alarm_lbl,
                batt_budget,
            ) + if i > 0 { 14.0 } else { 0.0 }
        })
        .sum();
    let compact_media = media.active
        && !media.title.is_empty()
        && right_widgets
            .iter()
            .any(|w| w.kind == DockWidgetKind::MediaLyrics)
        && ((cap_x + cap_w - 12.0 - full_right_w - 17.0) - cur) < min_apps_reserve;

    let mut right = cap_x + cap_w - 12.0;
    let mut has_right = false;
    for w in right_widgets.iter().rev() {
        let mut cur_batt_mode = batt_mode;
        let ww = if compact_media && w.kind == DockWidgetKind::MediaLyrics {
            76.0
        } else {
            horizontal_widget_width_dip(
                w,
                cfg,
                clock_is_wide,
                media,
                lyric,
                weather,
                battery,
                system_battery,
                alarm_lbl,
                batt_budget,
            )
        };
        let sep_cost = if has_right { 14.0 } else { 0.0 };
        let ww = if w.kind == DockWidgetKind::Battery && right - cur < ww + sep_cost + 24.0 {
            let avail = (right - cur - sep_cost - 24.0).max(0.0);
            let (cw, cm) = resolve_battery_dock_layout(cfg, battery, avail);
            cur_batt_mode = cm;
            cw
        } else {
            ww
        };
        if right - cur < ww + sep_cost + 24.0 {
            continue;
        }
        if has_right {
            right -= 7.0;
            draw_hairline_v(ctx, right, center_y - 11.0, 22.0, div_col);
            right -= 7.0;
        }
        right -= ww;
        let h = match w.kind {
            DockWidgetKind::TraySettings
            | DockWidgetKind::Power
            | DockWidgetKind::Clock
            | DockWidgetKind::Notifications => 32.0,
            DockWidgetKind::AlarmsTimers if alarm_lbl.is_some() => 25.0,
            _ => 30.0,
        };
        draw_widget_h(
            ctx,
            dwrite,
            d2d_factory,
            w,
            [right, center_y - h * 0.5, ww, h],
            center_y,
            cfg,
            tokens,
            accent,
            hw,
            media,
            album_bmp,
            lyric,
            weather,
            battery,
            system_battery,
            connectivity,
            cur_batt_mode,
            battery_pulse,
            audio,
            now_str,
            alarm_lbl,
            alarm_active,
            cursor_dip,
            dt,
            hits,
            icon_cache,
            hover_weights,
            extra,
            any_animating,
        );
        has_right = true;
    }

    let apps_limit = if has_right {
        right -= 8.5;
        draw_hairline_v(ctx, right, center_y - 11.0, 22.0, div_col);
        right - 8.5
    } else {
        cap_x + cap_w - 10.0
    };

    let mut center_reserve = 0.0;
    for w in &center_widgets {
        center_reserve += horizontal_widget_width_dip(
            w,
            cfg,
            clock_is_wide,
            media,
            lyric,
            weather,
            battery,
            system_battery,
            alarm_lbl,
            batt_budget,
        ) + 14.0;
    }

    let apps_end = draw_apps_strip(
        ctx,
        d2d_factory,
        position,
        cap_bounds,
        cur,
        (apps_limit - center_reserve).max(cur),
        false,
        mcfg,
        tokens,
        accent,
        pinned,
        all_running,
        unpinned_running,
        flashing_hwnds,
        cfg.dock.show_attention_badges,
        attention_pulse,
        cfg.dock.show_progress_indicators,
        cursor_dip,
        max_mag,
        dt,
        drag_state,
        last_pinned_slots,
        last_apps_strip_rect,
        hits,
        icon_cache,
        hover_weights,
        any_animating,
    );

    let mut cx = apps_end + 4.0;
    for w in center_widgets {
        let ww = horizontal_widget_width_dip(
            w,
            cfg,
            clock_is_wide,
            media,
            lyric,
            weather,
            battery,
            system_battery,
            alarm_lbl,
            batt_budget,
        );
        if cx + ww > apps_limit {
            break;
        }
        draw_hairline_v(ctx, cx, center_y - 11.0, 22.0, div_col);
        cx += 7.0;
        draw_widget_h(
            ctx,
            dwrite,
            d2d_factory,
            w,
            [cx, center_y - 15.0, ww, 30.0],
            center_y,
            cfg,
            tokens,
            accent,
            hw,
            media,
            album_bmp,
            lyric,
            weather,
            battery,
            system_battery,
            connectivity,
            batt_mode,
            battery_pulse,
            audio,
            now_str,
            alarm_lbl,
            alarm_active,
            cursor_dip,
            dt,
            hits,
            icon_cache,
            hover_weights,
            extra,
            any_animating,
        );
        cx += ww + 7.0;
    }
}

pub(crate) fn format_clock_strings(
    st: &windows::Win32::Foundation::SYSTEMTIME,
    use_24h: bool,
    show_seconds: bool,
    lang: Language,
) -> (String, String) {
    let time = if use_24h {
        if show_seconds {
            format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond)
        } else {
            format!("{:02}:{:02}", st.wHour, st.wMinute)
        }
    } else {
        let ampm = if st.wHour >= 12 { "PM" } else { "AM" };
        let h12 = match st.wHour % 12 {
            0 => 12,
            h => h,
        };
        if show_seconds {
            format!("{:02}:{:02}:{:02} {}", h12, st.wMinute, st.wSecond, ampm)
        } else {
            format!("{:02}:{:02} {}", h12, st.wMinute, ampm)
        }
    };
    let month_num = if (1..=12).contains(&st.wMonth) {
        st.wMonth
    } else {
        12
    };
    let month_name = month_short_name(lang, month_num);
    let date = format!("{:02} {}", st.wDay, month_name);
    (time, date)
}

pub(crate) fn current_clock_strings(
    use_24h: bool,
    show_seconds: bool,
    lang: Language,
) -> (String, String) {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format_clock_strings(&st, use_24h, show_seconds, lang)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::SYSTEMTIME;

    #[test]
    fn format_clock_strings_supports_12h_with_and_without_seconds() {
        let midnight = SYSTEMTIME {
            wMonth: 1,
            wDay: 5,
            wHour: 0,
            wMinute: 9,
            wSecond: 7,
            ..Default::default()
        };
        assert_eq!(
            format_clock_strings(&midnight, false, true, Language::En),
            ("12:09:07 AM".to_string(), "05 Jan".to_string())
        );
        assert_eq!(
            format_clock_strings(&midnight, false, false, Language::En),
            ("12:09 AM".to_string(), "05 Jan".to_string())
        );

        let afternoon = SYSTEMTIME {
            wMonth: 12,
            wDay: 25,
            wHour: 15,
            wMinute: 42,
            wSecond: 58,
            ..Default::default()
        };
        assert_eq!(
            format_clock_strings(&afternoon, false, true, Language::En),
            ("03:42:58 PM".to_string(), "25 Dec".to_string())
        );
        assert_eq!(
            format_clock_strings(&afternoon, true, true, Language::En),
            ("15:42:58".to_string(), "25 Dec".to_string())
        );
        assert_eq!(
            format_clock_strings(&afternoon, true, false, Language::En),
            ("15:42".to_string(), "25 Dec".to_string())
        );
    }

    #[test]
    fn format_clock_strings_localizes_months_in_spanish_and_japanese() {
        let jan = SYSTEMTIME {
            wMonth: 1,
            wDay: 5,
            wHour: 9,
            wMinute: 30,
            ..Default::default()
        };
        let dec = SYSTEMTIME {
            wMonth: 12,
            wDay: 25,
            wHour: 18,
            wMinute: 45,
            ..Default::default()
        };
        assert_eq!(
            format_clock_strings(&jan, true, false, Language::Es),
            ("09:30".to_string(), format!("05 {}", month_short_name(Language::Es, 1)))
        );
        assert_eq!(
            format_clock_strings(&dec, true, false, Language::Ja),
            ("18:45".to_string(), format!("25 {}", month_short_name(Language::Ja, 12)))
        );
        assert_ne!(
            format_clock_strings(&jan, true, false, Language::Es).1,
            format_clock_strings(&jan, true, false, Language::En).1
        );
        assert_ne!(
            format_clock_strings(&dec, true, false, Language::Ja).1,
            format_clock_strings(&dec, true, false, Language::En).1
        );
    }

    #[test]
    fn horizontal_clock_width_expands_for_12h_with_seconds() {
        let mut cfg = MiniGlassConfig::default();
        cfg.dock.clock_24h = false;
        cfg.dock.clock_show_seconds = true;
        let clock = DockWidgetConfig {
            id: "clock".into(),
            kind: DockWidgetKind::Clock,
            zone: DockZone::Right,
            visible: true,
            ..Default::default()
        };
        let w_12h_sec = horizontal_widget_width_dip(
            &clock,
            &cfg,
            true,
            &MediaSnapshot::default(),
            None,
            &WeatherSnapshot::default(),
            &BatterySnapshot::default(),
            &SystemBatteryStatus::default(),
            None,
            200.0,
        );
        cfg.dock.clock_show_seconds = false;
        let w_12h_min = horizontal_widget_width_dip(
            &clock,
            &cfg,
            true,
            &MediaSnapshot::default(),
            None,
            &WeatherSnapshot::default(),
            &BatterySnapshot::default(),
            &SystemBatteryStatus::default(),
            None,
            200.0,
        );
        assert!(w_12h_sec >= 90.0);
        assert!(w_12h_sec > w_12h_min);
    }
}
