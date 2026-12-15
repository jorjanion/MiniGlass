use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE;

use miniglass_core::i18n::tr;
use miniglass_core::{format_estimated_seconds, format_estimated_time, PowerPerformanceMode};
use miniglass_render::{
    battery_status_color, draw_battery_meter, draw_battery_sparkline, draw_charging_bolt_icon,
    draw_glass_pill, draw_peripheral_icon, draw_progress_bar, draw_text, draw_text_centered,
    hairline_color, surface_fill,
};

use super::{draw_popup_header, pt_in, PopupDrawState, PopupHit, PopupHitKind, PopupRenderContext};

pub(super) fn draw_battery_popup(s: &mut PopupDrawState<'_>, input: &PopupRenderContext<'_>) {
    let lang = input.cfg.language;
    let (px, py, pw, ph) = draw_popup_header(
        s,
        input.tokens,
        tr(lang, "widgets.battery"),
        Some((tr(lang, "common.refresh"), PopupHitKind::RefreshBattery)),
    );
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    let settings_btn = [px + pw - 134.0, py - 27.0, 66.0, 22.0];
    let set_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, settings_btn));
    draw_glass_pill(
        s.ctx,
        settings_btn,
        8.0,
        surface_fill(input.tokens, if set_hov { 0.14 } else { 0.07 }),
        line,
        0.75,
    );
    draw_text_centered(s.ctx, s.dwrite, "Settings", settings_btn, 10.0, 600, pri);
    s.hits.push(PopupHit {
        rect: settings_btn,
        kind: PopupHitKind::OpenBatterySettings,
    });

    let visible = input
        .cfg
        .battery
        .visible_sorted_devices(&input.battery.devices);
    let has_hidden = input
        .cfg
        .battery
        .device_configs
        .values()
        .any(|c| c.hidden);

    if visible.is_empty() {
        *s.max_scroll_y = 0.0;
        *s.scroll_y = 0.0;
        let card_h = 152.0;
        draw_glass_pill(s.ctx, [px, py + 8.0, pw, card_h], 14.0, soft, line, 0.8);
        draw_text_centered(
            s.ctx,
            s.dwrite,
            if !input.cfg.battery.enabled {
                "Peripheral Batteries module is disabled"
            } else {
                "No wireless peripherals detected"
            },
            [px + 16.0, py + 30.0, pw - 32.0, 22.0],
            12.2,
            600,
            pri,
        );
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Supported: Logitech, Razer, VXE/ATK, Xbox, DualSense & Bluetooth",
            [px + 16.0, py + 56.0, pw - 32.0, 32.0],
            10.2,
            400,
            sec,
        );
        let scan_r = [px + pw * 0.5 - 56.0, py + 102.0, 112.0, 28.0];
        let scan_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, scan_r));
        draw_glass_pill(
            s.ctx,
            scan_r,
            9.0,
            [accent[0], accent[1], accent[2], if scan_hov { 0.28 } else { 0.18 }],
            [accent[0], accent[1], accent[2], 0.40],
            0.8,
        );
        draw_text_centered(s.ctx, s.dwrite, "Scan Now", scan_r, 11.0, 600, pri);
        s.hits.push(PopupHit {
            rect: scan_r,
            kind: PopupHitKind::RefreshBattery,
        });

        if has_hidden {
            let unhide_r = [px + pw * 0.5 - 64.0, py + 174.0, 128.0, 26.0];
            let uh_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, unhide_r));
            draw_glass_pill(
                s.ctx,
                unhide_r,
                8.0,
                surface_fill(input.tokens, if uh_hov { 0.14 } else { 0.08 }),
                line,
                0.75,
            );
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "Show Hidden Devices",
                unhide_r,
                10.2,
                500,
                pri,
            );
            s.hits.push(PopupHit {
                rect: unhide_r,
                kind: PopupHitKind::UnhideAllBatteryDevices,
            });
        }
        return;
    }

    let pulse = (input.time_sec * 4.2).sin() * 0.5 + 0.5;
    let card_gap = 10.0;
    let card_heights: Vec<f32> = visible
        .iter()
        .map(|d| {
            let has_hist = input
                .battery
                .history
                .get(&d.id)
                .is_some_and(|pts| pts.len() >= 2);
            if has_hist { 126.0 } else { 94.0 }
        })
        .collect();
    let total_h: f32 =
        card_heights.iter().sum::<f32>() + card_gap * (visible.len().saturating_sub(1) as f32);
    *s.max_scroll_y = (total_h - ph).max(0.0);
    *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

    let clip_rect = D2D_RECT_F {
        left: px - 2.0,
        top: py - 2.0,
        right: px + pw + 2.0,
        bottom: py + ph + 2.0,
    };
    unsafe {
        s.ctx.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }

    let mut cy = py - *s.scroll_y;
    for (idx, dev) in visible.iter().enumerate() {
        let ch = card_heights[idx];
        if cy + ch >= py - 4.0 && cy <= py + ph + 4.0 {
            let card_r = [px, cy, pw, ch];
            draw_glass_pill(s.ctx, card_r, 13.0, soft, line, 0.75);

            let (low_th, crit_th) = input.cfg.battery.get_device_thresholds(&dev.id);
            let status_col = battery_status_color(
                dev.percentage,
                dev.is_charging,
                dev.is_asleep,
                low_th,
                crit_th,
                input.tokens,
                accent,
                pulse,
            );
            let muted = input.cfg.battery.is_device_muted(&dev.id);
            let display_name = input
                .cfg
                .battery
                .get_device_display_name(&dev.id, &dev.name);

            draw_peripheral_icon(
                s.ctx,
                s.d2d_factory,
                [px + 12.0, cy + 12.0, 22.0, 22.0],
                dev.device_type,
                if dev.is_asleep && !dev.is_charging { sec } else { pri },
            );
            draw_text(
                s.ctx,
                s.dwrite,
                display_name,
                [px + 42.0, cy + 10.0, pw - 112.0, 18.0],
                12.2,
                600,
                pri,
                false,
                true,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                dev.source.display_name(),
                [px + 42.0, cy + 27.0, pw - 112.0, 14.0],
                9.6,
                400,
                sec,
                false,
                true,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                &format!("{}%", dev.percentage),
                [px + pw - 66.0, cy + 11.0, 54.0, 20.0],
                14.5,
                700,
                status_col,
                true,
                false,
            );

            let bx = px + 12.0;
            let bw = pw - 24.0;
            let by = cy + 48.0;
            draw_glass_pill(
                s.ctx,
                [bx, by, bw, 5.0],
                2.5,
                surface_fill(input.tokens, 0.14),
                [0.0; 4],
                0.0,
            );
            let frac = (dev.percentage.min(100) as f32) / 100.0;
            if frac > 0.01 {
                draw_glass_pill(
                    s.ctx,
                    [bx, by, (bw * frac).max(5.0), 5.0],
                    2.5,
                    status_col,
                    [0.0; 4],
                    0.0,
                );
            }

            let state_tag = if dev.is_charging {
                tr(lang, "battery.charging")
            } else if dev.is_asleep {
                "Asleep · Zzz"
            } else if dev.percentage <= crit_th {
                tr(lang, "battery.critical")
            } else if dev.percentage <= low_th {
                tr(lang, "battery.low")
            } else {
                "Connected"
            };
            let status_line = match dev.estimated_minutes_left {
                Some(mins) if dev.is_charging && dev.percentage < 100 => {
                    format!("{state_tag} · {} to full", format_estimated_time(mins))
                }
                Some(mins) if !dev.is_charging => {
                    format!("{state_tag} · {} left", format_estimated_time(mins))
                }
                _ => state_tag.to_string(),
            };
            draw_text(
                s.ctx,
                s.dwrite,
                &status_line,
                [px + 12.0, cy + 59.0, pw - 168.0, 16.0],
                9.8,
                500,
                sec,
                false,
                true,
            );

            let act_y = cy + 57.0;
            let mut ax = px + pw - 12.0;
            let act_btns: [(&str, f32, PopupHitKind, bool); 4] = [
                (
                    "Hide",
                    36.0,
                    PopupHitKind::ToggleBatteryDeviceHidden {
                        device_id: dev.id.clone(),
                    },
                    false,
                ),
                (
                    if muted { "Muted" } else { "Mute" },
                    42.0,
                    PopupHitKind::ToggleBatteryDeviceMute {
                        device_id: dev.id.clone(),
                    },
                    muted,
                ),
                (
                    "▼",
                    22.0,
                    PopupHitKind::MoveBatteryDevice {
                        device_id: dev.id.clone(),
                        delta: 1,
                    },
                    false,
                ),
                (
                    "▲",
                    22.0,
                    PopupHitKind::MoveBatteryDevice {
                        device_id: dev.id.clone(),
                        delta: -1,
                    },
                    false,
                ),
            ];
            for (lbl, bw_btn, kind, active_flag) in act_btns {
                ax -= bw_btn;
                let br = [ax, act_y, bw_btn, 18.0];
                let hov = s.cursor.is_some_and(|[cx, cy_cur]| pt_in(cx, cy_cur, br));
                let fill = if active_flag {
                    [accent[0], accent[1], accent[2], 0.22]
                } else {
                    surface_fill(input.tokens, if hov { 0.16 } else { 0.07 })
                };
                draw_glass_pill(s.ctx, br, 6.0, fill, line, 0.6);
                draw_text_centered(
                    s.ctx,
                    s.dwrite,
                    lbl,
                    br,
                    8.8,
                    600,
                    if active_flag { accent } else { sec },
                );
                if cy + ch >= py && cy <= py + ph {
                    s.hits.push(PopupHit { rect: br, kind });
                }
                ax -= 4.0;
            }

            if let Some(pts) = input.battery.history.get(&dev.id) {
                if pts.len() >= 2 {
                    draw_battery_sparkline(
                        s.ctx,
                        s.d2d_factory,
                        [px + 12.0, cy + 84.0, pw - 24.0, 32.0],
                        pts,
                        status_col,
                        input.tokens,
                    );
                }
            }
        }
        cy += ch + card_gap;
    }

    unsafe {
        s.ctx.PopAxisAlignedClip();
    }
}

pub(super) fn draw_system_battery_popup(s: &mut PopupDrawState<'_>, input: &PopupRenderContext<'_>) {
    let lang = input.cfg.language;
    let (px, py, pw, _ph) = draw_popup_header(s, input.tokens, tr(lang, "settings.tab.battery"), None);
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;
    let batt = input.system_battery;

    *s.max_scroll_y = 0.0;
    *s.scroll_y = 0.0;

    // Power source pill in header right
    let source_lbl = if batt.ac_online {
        tr(lang, "battery.plugged_in")
    } else {
        tr(lang, "battery.on_battery")
    };
    let source_pill = [px + pw - 86.0, py - 27.0, 86.0, 20.0];
    let source_fill = if batt.ac_online {
        [accent[0], accent[1], accent[2], 0.18]
    } else {
        soft
    };
    let source_border = if batt.ac_online {
        [accent[0], accent[1], accent[2], 0.38]
    } else {
        line
    };
    draw_glass_pill(s.ctx, source_pill, 8.0, source_fill, source_border, 0.75);
    draw_text_centered(
        s.ctx,
        s.dwrite,
        source_lbl,
        source_pill,
        9.6,
        600,
        if batt.ac_online { accent } else { pri },
    );

    // Hero battery card
    let card_y = py + 2.0;
    let card_h = 92.0;
    draw_glass_pill(s.ctx, [px, card_y, pw, card_h], 13.0, soft, line, 0.8);

    let pct_col = battery_status_color(
        batt.percent,
        batt.is_charging,
        false,
        20,
        10,
        input.tokens,
        accent,
        1.0,
    );
    let meter_r = [px + 14.0, card_y + 16.0, 44.0, 22.0];
    draw_battery_meter(
        s.ctx,
        s.d2d_factory,
        meter_r,
        batt.percent,
        batt.is_charging,
        false,
        20,
        10,
        input.tokens,
        accent,
        1.0,
    );
    if batt.is_charging {
        draw_charging_bolt_icon(
            s.ctx,
            s.d2d_factory,
            [meter_r[0] + 15.0, meter_r[1] + 4.0, 12.0, 14.0],
            [1.0, 1.0, 1.0, 0.96],
        );
    }

    draw_text(
        s.ctx,
        s.dwrite,
        &format!("{}%", batt.percent),
        [px + 68.0, card_y + 11.0, 90.0, 30.0],
        23.0,
        700,
        pct_col,
        false,
        false,
    );

    if batt.battery_saver {
        let saver_r = [px + pw - 104.0, card_y + 14.0, 90.0, 20.0];
        draw_glass_pill(
            s.ctx,
            saver_r,
            8.0,
            [0.24, 0.82, 0.48, 0.18],
            [0.24, 0.82, 0.48, 0.42],
            0.75,
        );
        draw_text_centered(
            s.ctx,
            s.dwrite,
            tr(lang, "battery.saver_active"),
            saver_r,
            9.2,
            600,
            [0.42, 0.92, 0.62, 1.0],
        );
    }

    let status_text = if batt.is_charging {
        "Charging via AC adapter".to_string()
    } else if batt.ac_online && batt.percent >= 99 {
        "Fully charged · Plugged in".to_string()
    } else if batt.ac_online {
        "Plugged in · Not charging".to_string()
    } else if let Some(secs) = batt.remaining_secs {
        format!("{} remaining", format_estimated_seconds(secs))
    } else {
        "Discharging · Estimating time...".to_string()
    };
    draw_text(
        s.ctx,
        s.dwrite,
        &status_text,
        [px + 14.0, card_y + 47.0, pw - 28.0, 16.0],
        10.6,
        500,
        sec,
        false,
        false,
    );

    draw_progress_bar(
        s.ctx,
        [px + 14.0, card_y + 72.0, pw - 28.0, 6.0],
        (f32::from(batt.percent) / 100.0).clamp(0.0, 1.0),
        surface_fill(input.tokens, 0.12),
        pct_col,
    );

    // Performance mode section
    let mut cur_y = card_y + card_h + 12.0;
    draw_text(
        s.ctx,
        s.dwrite,
        "POWER MODE",
        [px + 2.0, cur_y, pw - 114.0, 14.0],
        9.2,
        600,
        sec,
        false,
        false,
    );
    let display_meta = match (batt.display_hz, batt.brightness_percent) {
        (Some(hz), Some(br)) => Some(format!("{hz} Hz · {br}%")),
        (Some(hz), None) => Some(format!("{hz} Hz")),
        (None, Some(br)) => Some(format!("{br}%")),
        (None, None) => None,
    };
    if let Some(meta) = display_meta {
        draw_text(
            s.ctx,
            s.dwrite,
            &meta,
            [px + pw - 110.0, cur_y, 108.0, 14.0],
            9.2,
            500,
            sec,
            true,
            false,
        );
    }
    cur_y += 18.0;

    let mode_h = 44.0;
    let mode_gap = 7.0;
    for mode in PowerPerformanceMode::all() {
        let mr = [px, cur_y, pw, mode_h];
        let active = batt.power_mode == mode;
        let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, mr));
        let fill = if active {
            [accent[0], accent[1], accent[2], if hov { 0.22 } else { 0.16 }]
        } else {
            surface_fill(input.tokens, if hov { 0.13 } else { 0.06 })
        };
        let border = if active {
            [accent[0], accent[1], accent[2], 0.48]
        } else if hov {
            hairline_color(input.tokens, 0.24)
        } else {
            line
        };
        draw_glass_pill(s.ctx, mr, 10.0, fill, border, 0.8);

        let dot_r = [mr[0] + 12.0, mr[1] + 16.0, 11.0, 11.0];
        if active {
            draw_glass_pill(s.ctx, dot_r, 5.5, accent, accent, 0.8);
        } else {
            draw_glass_pill(s.ctx, dot_r, 5.5, [0.0; 4], hairline_color(input.tokens, 0.34), 1.0);
        }

        draw_text(
            s.ctx,
            s.dwrite,
            mode.label(),
            [mr[0] + 32.0, mr[1] + 6.0, pw - 44.0, 16.0],
            11.0,
            600,
            pri,
            false,
            false,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            mode.subtitle(),
            [mr[0] + 32.0, mr[1] + 23.0, pw - 44.0, 14.0],
            9.2,
            400,
            sec,
            false,
            false,
        );
        s.hits.push(PopupHit {
            rect: mr,
            kind: PopupHitKind::SelectPowerMode(mode),
        });
        cur_y += mode_h + mode_gap;
    }

    let footer_y = cur_y + 3.0;
    let footer_btn = [px, footer_y, pw, 32.0];
    let f_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, footer_btn));
    draw_glass_pill(
        s.ctx,
        footer_btn,
        9.0,
        surface_fill(input.tokens, if f_hov { 0.14 } else { 0.08 }),
        hairline_color(input.tokens, if f_hov { 0.26 } else { 0.16 }),
        0.75,
    );
    draw_text_centered(
        s.ctx,
        s.dwrite,
        "Windows Power Settings",
        footer_btn,
        10.4,
        600,
        pri,
    );
    s.hits.push(PopupHit {
        rect: footer_btn,
        kind: PopupHitKind::OpenWindowsPowerSettings,
    });
}
