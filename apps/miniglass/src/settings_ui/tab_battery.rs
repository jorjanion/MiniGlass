use miniglass_core::i18n::tr;
use miniglass_render::{battery_status_color, draw_battery_meter, draw_glass_pill, draw_hairline_h, draw_peripheral_icon, draw_text, draw_text_centered, draw_toggle_switch_animated, surface_fill};
use super::state::{step_toggle, HitBtn, TabDrawCtx};
use super::widgets_helpers::{draw_compact_btn, draw_section_label, draw_value_pill, push_clipped_hit};

pub(super) fn draw(c: &mut TabDrawCtx<'_>) {
    let ctx = c.ctx;
    let dwrite = c.dwrite;
    let d2d_factory = c.d2d_factory;
    let cfg = c.cfg;
    let battery = c.battery;
    let tokens = c.tokens;
    let accent = c.accent;
    let view = c.view;
    let cursor_dip = c.view.cursor_dip;
    let vp = c.vp;
    let cx = c.cx;
    let cw = c.cw;
    let dt = c.dt;
    let pri = c.pri;
    let sec = c.sec;
    let soft_group = c.soft_group;
    let card_border = c.card_border;
    let row_divider = c.row_divider;
    let toggle_anim = &mut *c.toggle_anim;
    let any_anim = &mut *c.any_anim;
    let hits = &mut *c.hits;
    let mut cy = c.cy;
    let lang = cfg.language;

    draw_section_label(ctx, dwrite, tr(lang, "widgets.battery"), cx, cy, cw, sec);
    cy += 22.0;
    let row_h = 42.0;
    let engine_rows: [(&str, &str, bool, HitBtn); 4] = [
        ("batt_enabled", tr(lang, "widgets.battery"), cfg.battery.enabled, HitBtn::ToggleBatteryModule),
        ("batt_hide_empty", "Hide Dock Pill When No Devices Connected", cfg.battery.hide_when_empty, HitBtn::ToggleBatteryHideWhenEmpty),
        ("batt_pct", "Show Percentage Text in Dock", cfg.battery.show_percentage_text, HitBtn::ToggleBatteryShowPct),
        ("batt_compact", "Auto-Compact Dock Pills When Crowded", cfg.battery.auto_compact_when_crowded, HitBtn::ToggleBatteryAutoCompact),
    ];
    let card1_h = engine_rows.len() as f32 * row_h + row_h + 46.0;
    draw_glass_pill(ctx, [cx, cy, cw, card1_h], 14.0, soft_group, card_border, 0.75);
    for (tkey, lbl, on, act) in engine_rows {
        let r = [cx, cy, cw, row_h];
        draw_text(ctx, dwrite, lbl, [r[0] + 16.0, r[1] + 12.0, cw - 92.0, 20.0], 12.8, 500, pri, false, false);
        let prog = step_toggle(toggle_anim, tkey, on, dt, any_anim);
        draw_toggle_switch_animated(ctx, [r[0] + cw - 58.0, r[1] + 10.0, 42.0, 22.0], prog, accent, tokens);
        draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
        push_clipped_hit(hits, r, act, vp.top, vp.bottom);
        cy += row_h;
    }
    let poll_r = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, "Hardware Poll Interval", [poll_r[0] + 16.0, poll_r[1] + 12.0, cw * 0.56, 20.0], 12.8, 500, pri, false, false);
    draw_value_pill(ctx, dwrite, poll_r, &format!("{}s", cfg.battery.poll_interval_secs), tokens, accent, true);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    push_clipped_hit(hits, poll_r, HitBtn::CycleBatteryPollInterval, vp.top, vp.bottom);
    cy += row_h;

    let btn_w = (cw - 36.0) * 0.5;
    let scan_r = [cx + 12.0, cy + 8.0, btn_w, 30.0];
    let diag_r = [cx + 24.0 + btn_w, cy + 8.0, btn_w, 30.0];
    draw_glass_pill(ctx, scan_r, 8.0, [accent[0], accent[1], accent[2], if tokens.dark { 0.22 } else { 0.16 }], [accent[0], accent[1], accent[2], 0.36], 0.75);
    draw_text_centered(ctx, dwrite, tr(lang, "common.refresh"), scan_r, 11.8, 600, pri);
    push_clipped_hit(hits, scan_r, HitBtn::RefreshBatteryNow, vp.top, vp.bottom);

    draw_glass_pill(ctx, diag_r, 8.0, surface_fill(tokens, 0.08), card_border, 0.75);
    draw_text_centered(ctx, dwrite, tr(lang, "common.export"), diag_r, 11.8, 600, pri);
    push_clipped_hit(hits, diag_r, HitBtn::ExportBatteryDiagnostics, vp.top, vp.bottom);
    cy += 58.0;

    draw_section_label(ctx, dwrite, "Alerts & Global Thresholds", cx, cy, cw, sec);
    cy += 22.0;
    let card2_h = 6.0 * row_h;
    draw_glass_pill(ctx, [cx, cy, cw, card2_h], 14.0, soft_group, card_border, 0.75);

    // Low battery threshold stepper
    let low_r = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "battery.low"), [low_r[0] + 16.0, low_r[1] + 12.0, cw - 170.0, 20.0], 12.8, 500, pri, false, false);
    draw_compact_btn(ctx, dwrite, hits, [cx + cw - 134.0, cy + 9.0, 28.0, 24.0], "-", HitBtn::AdjustBatteryLowThreshold(-5), tokens, accent, false, false, cursor_dip, vp.top, vp.bottom);
    draw_text_centered(ctx, dwrite, &format!("{}%", cfg.battery.low_battery_threshold), [cx + cw - 102.0, cy + 9.0, 52.0, 24.0], 12.2, 600, pri);
    draw_compact_btn(ctx, dwrite, hits, [cx + cw - 46.0, cy + 9.0, 28.0, 24.0], "+", HitBtn::AdjustBatteryLowThreshold(5), tokens, accent, false, false, cursor_dip, vp.top, vp.bottom);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    cy += row_h;

    // Critical battery threshold stepper
    let crit_r = [cx, cy, cw, row_h];
    draw_text(ctx, dwrite, tr(lang, "battery.critical"), [crit_r[0] + 16.0, crit_r[1] + 12.0, cw - 170.0, 20.0], 12.8, 500, pri, false, false);
    draw_compact_btn(ctx, dwrite, hits, [cx + cw - 134.0, cy + 9.0, 28.0, 24.0], "-", HitBtn::AdjustBatteryCriticalThreshold(-2), tokens, accent, false, false, cursor_dip, vp.top, vp.bottom);
    draw_text_centered(ctx, dwrite, &format!("{}%", cfg.battery.critical_battery_threshold), [cx + cw - 102.0, cy + 9.0, 52.0, 24.0], 12.2, 600, pri);
    draw_compact_btn(ctx, dwrite, hits, [cx + cw - 46.0, cy + 9.0, 28.0, 24.0], "+", HitBtn::AdjustBatteryCriticalThreshold(2), tokens, accent, false, false, cursor_dip, vp.top, vp.bottom);
    draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
    cy += row_h;

    let alert_rows: [(&str, &str, bool, HitBtn); 4] = [
        ("batt_vis_alert", "Visual Desktop Toast Alerts", cfg.battery.visual_alert_enabled, HitBtn::ToggleBatteryVisualAlert),
        ("batt_aud_alert", "Gentle Audio Chime on Low/Critical", cfg.battery.audio_alert_enabled, HitBtn::ToggleBatteryAudioAlert),
        ("batt_full_alert", "Alert When Fully Charged (100%)", cfg.battery.full_charge_alert_enabled, HitBtn::ToggleBatteryFullChargeAlert),
        ("batt_defer_fs", "Defer Alerts During Fullscreen Apps/Games", cfg.battery.defer_alerts_in_fullscreen, HitBtn::ToggleBatteryDeferFullscreen),
    ];
    for (idx, (tkey, lbl, on, act)) in alert_rows.iter().enumerate() {
        let r = [cx, cy, cw, row_h];
        draw_text(ctx, dwrite, lbl, [r[0] + 16.0, r[1] + 12.0, cw - 92.0, 20.0], 12.8, 500, pri, false, false);
        let prog = step_toggle(toggle_anim, tkey, *on, dt, any_anim);
        draw_toggle_switch_animated(ctx, [r[0] + cw - 58.0, r[1] + 10.0, 42.0, 22.0], prog, accent, tokens);
        if idx + 1 < alert_rows.len() {
            draw_hairline_h(ctx, cx + 16.0, cy + row_h, cw - 32.0, row_divider);
        }
        push_clipped_hit(hits, r, act.clone(), vp.top, vp.bottom);
        cy += row_h;
    }

    cy += 16.0;
    draw_section_label(ctx, dwrite, "Devices (Connected & Saved Overrides)", cx, cy, cw, sec);
    cy += 22.0;

    let mut ordered_devices: Vec<(String, String, Option<&miniglass_core::DeviceBattery>)> =
        Vec::new();
    let mut sorted_live: Vec<&miniglass_core::DeviceBattery> = battery.devices.iter().collect();
    sorted_live.sort_by(|a, b| {
        cfg.battery
            .device_sort_key(&a.id)
            .cmp(&cfg.battery.device_sort_key(&b.id))
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    for d in sorted_live {
        ordered_devices.push((d.id.clone(), d.name.clone(), Some(d)));
    }
    let mut offline_ids: Vec<String> = cfg
        .battery
        .device_configs
        .keys()
        .filter(|id| !ordered_devices.iter().any(|(oid, _, _)| oid == *id))
        .cloned()
        .collect();
    offline_ids.sort_by_key(|id| cfg.battery.device_sort_key(id));
    for oid in offline_ids {
        ordered_devices.push((oid.clone(), oid, None));
    }

    if ordered_devices.is_empty() {
        draw_glass_pill(ctx, [cx, cy, cw, 64.0], 14.0, soft_group, card_border, 0.75);
        draw_text_centered(
            ctx,
            dwrite,
            "No wireless peripherals detected yet. Connect a device and click Scan Devices Now.",
            [cx + 16.0, cy + 12.0, cw - 32.0, 40.0],
            11.8,
            400,
            sec,
        );
        cy += 76.0;
    } else {
        let d_card_h = 98.0;
        for (d_idx, (dev_id, raw_name, live_opt)) in ordered_devices.iter().enumerate() {
            let dr = [cx, cy, cw, d_card_h];
            draw_glass_pill(ctx, dr, 13.0, soft_group, card_border, 0.75);
            let dev_cfg = cfg.battery.device_configs.get(dev_id);
            let hidden = dev_cfg.is_some_and(|c| c.hidden);
            let muted = dev_cfg.is_some_and(|c| c.mute_alerts);
            let custom_name = dev_cfg.and_then(|c| c.custom_name.as_deref()).unwrap_or("");
            let display_name = cfg.battery.get_device_display_name(dev_id, raw_name);
            let is_editing = view.editing_battery_device_id == Some(dev_id.as_str());

            let (dev_type, pct, chg, asleep, status_sub, st_col) = if let Some(live) = live_opt {
                let (lth, cth) = cfg.battery.get_device_thresholds(dev_id);
                let col = battery_status_color(live.percentage, live.is_charging, live.is_asleep, lth, cth, tokens, accent, 0.5);
                (
                    live.device_type,
                    live.percentage,
                    live.is_charging,
                    live.is_asleep,
                    format!("{}% · {}", live.percentage, live.source.display_name()),
                    col,
                )
            } else {
                (
                    miniglass_core::DeviceType::guess_from_name(display_name),
                    0,
                    false,
                    true,
                    "Offline (saved configuration)".to_string(),
                    sec,
                )
            };

            draw_peripheral_icon(ctx, d2d_factory, [cx + 14.0, cy + 14.0, 20.0, 20.0], dev_type, pri);
            draw_text(ctx, dwrite, display_name, [cx + 42.0, cy + 10.0, cw - 240.0, 18.0], 12.6, 600, pri, false, true);
            draw_text(ctx, dwrite, &status_sub, [cx + 42.0, cy + 28.0, cw - 240.0, 15.0], 10.2, 400, st_col, false, true);

            if live_opt.is_some() {
                let (lth, cth) = cfg.battery.get_device_thresholds(dev_id);
                draw_battery_meter(ctx, d2d_factory, [cx + cw - 190.0, cy + 16.0, 24.0, 12.0], pct, chg, asleep, lth, cth, tokens, accent, 0.5);
            }

            // Order, Visible, Mute pills on top right
            let up_r = [cx + cw - 154.0, cy + 10.0, 24.0, 22.0];
            let dn_r = [cx + cw - 126.0, cy + 10.0, 24.0, 22.0];
            let vis_r = [cx + cw - 98.0, cy + 10.0, 44.0, 22.0];
            let mute_r = [cx + cw - 50.0, cy + 10.0, 40.0, 22.0];
            draw_compact_btn(ctx, dwrite, hits, up_r, "▲", HitBtn::MoveBatteryDevice { device_id: dev_id.clone(), delta: -1 }, tokens, accent, false, d_idx == 0, cursor_dip, vp.top, vp.bottom);
            draw_compact_btn(ctx, dwrite, hits, dn_r, "▼", HitBtn::MoveBatteryDevice { device_id: dev_id.clone(), delta: 1 }, tokens, accent, false, d_idx + 1 >= ordered_devices.len(), cursor_dip, vp.top, vp.bottom);
            draw_compact_btn(ctx, dwrite, hits, vis_r, if hidden { "Hidden" } else { "Shown" }, HitBtn::ToggleBatteryDeviceHidden { device_id: dev_id.clone() }, tokens, accent, !hidden, false, cursor_dip, vp.top, vp.bottom);
            draw_compact_btn(ctx, dwrite, hits, mute_r, if muted { "Muted" } else { "Alert" }, HitBtn::ToggleBatteryDeviceMute { device_id: dev_id.clone() }, tokens, accent, !muted, false, cursor_dip, vp.top, vp.bottom);

            // Bottom row: Inline nickname input + Clear + Low/Crit override pills
            let name_box = [cx + 14.0, cy + 54.0, (cw - 246.0).max(140.0), 28.0];
            let name_border = if is_editing { [accent[0], accent[1], accent[2], 0.72] } else { card_border };
            draw_glass_pill(ctx, name_box, 7.0, surface_fill(tokens, if is_editing { 0.14 } else { 0.06 }), name_border, if is_editing { 1.2 } else { 0.7 });
            let box_text = if is_editing {
                format!("{}|", view.editing_battery_name_buf)
            } else if !custom_name.is_empty() {
                custom_name.to_string()
            } else {
                "Click to set custom name...".to_string()
            };
            let box_col = if is_editing || !custom_name.is_empty() { pri } else { sec };
            draw_text(ctx, dwrite, &box_text, [name_box[0] + 8.0, name_box[1] + 6.0, name_box[2] - 16.0, 16.0], 11.0, 500, box_col, false, true);
            push_clipped_hit(
                hits,
                name_box,
                HitBtn::StartEditBatteryName {
                    device_id: dev_id.clone(),
                    current_name: custom_name.to_string(),
                },
                vp.top,
                vp.bottom,
            );

            let clr_r = [name_box[0] + name_box[2] + 6.0, cy + 56.0, 44.0, 24.0];
            draw_compact_btn(ctx, dwrite, hits, clr_r, "Clear", HitBtn::ClearBatteryCustomName { device_id: dev_id.clone() }, tokens, accent, false, custom_name.is_empty() && !is_editing, cursor_dip, vp.top, vp.bottom);

            let low_lbl = match dev_cfg.and_then(|c| c.low_threshold) {
                Some(v) => format!("Low {v}%"),
                None => "Low: Glob".to_string(),
            };
            let crit_lbl = match dev_cfg.and_then(|c| c.critical_threshold) {
                Some(v) => format!("Crit {v}%"),
                None => "Crit: Glob".to_string(),
            };
            let low_pill = [cx + cw - 172.0, cy + 56.0, 78.0, 24.0];
            let crit_pill = [cx + cw - 90.0, cy + 56.0, 78.0, 24.0];
            draw_compact_btn(ctx, dwrite, hits, low_pill, &low_lbl, HitBtn::CycleBatteryDeviceLow { device_id: dev_id.clone() }, tokens, accent, dev_cfg.and_then(|c| c.low_threshold).is_some(), false, cursor_dip, vp.top, vp.bottom);
            draw_compact_btn(ctx, dwrite, hits, crit_pill, &crit_lbl, HitBtn::CycleBatteryDeviceCritical { device_id: dev_id.clone() }, tokens, accent, dev_cfg.and_then(|c| c.critical_threshold).is_some(), false, cursor_dip, vp.top, vp.bottom);

            cy += d_card_h + 10.0;
        }
    }

    c.cy = cy;
}
