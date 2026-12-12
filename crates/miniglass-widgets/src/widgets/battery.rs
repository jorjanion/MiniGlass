use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, ID2D1Factory1};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::i18n::tr;
use miniglass_core::{format_estimated_time, BatterySnapshot, MiniGlassConfig, ThemeTokens};
use miniglass_render::{
    battery_status_color, draw_battery_meter, draw_battery_sparkline, draw_charging_bolt_icon,
    draw_glass_pill, draw_hairline_h, draw_peripheral_icon, draw_text, draw_text_centered,
    hairline_color, surface_fill,
};

use crate::state::{WidgetHit, WidgetHitAction};

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_battery_widget(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    inner: [f32; 4],
    cfg: &MiniGlassConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    battery: &BatterySnapshot,
    time_sec: f32,
    hits: &mut Vec<WidgetHit>,
) {
    let [ix, iy, iw, ih] = inner;
    let lang = cfg.language;
    let text_pri = tokens.text_primary;
    let text_sec = tokens.text_secondary;
    let soft = surface_fill(tokens, 0.08);
    let line = hairline_color(tokens, 0.14);

    draw_text(
        ctx,
        dwrite,
        tr(lang, "widgets.battery"),
        [ix, iy + 2.0, iw - 74.0, 16.0],
        10.5,
        600,
        text_sec,
        false,
        false,
    );
    let ref_r = [ix + iw - 64.0, iy, 64.0, 19.0];
    draw_glass_pill(ctx, ref_r, 9.5, surface_fill(tokens, 0.08), line, 0.65);
    draw_text_centered(ctx, dwrite, tr(lang, "common.refresh"), ref_r, 9.6, 600, text_pri);
    hits.push(WidgetHit {
        rect: ref_r,
        action: WidgetHitAction::BatteryRefresh,
    });
    draw_hairline_h(ctx, ix, iy + 25.0, iw, hairline_color(tokens, 0.07));

    if !cfg.battery.enabled {
        draw_text_centered(
            ctx,
            dwrite,
            "Peripheral Batteries disabled in Settings",
            [ix, iy + 34.0, iw, (ih - 34.0).max(28.0)],
            11.0,
            500,
            text_sec,
        );
        return;
    }

    let visible = cfg.battery.visible_sorted_devices(&battery.devices);
    if visible.is_empty() {
        draw_text_centered(
            ctx,
            dwrite,
            "No wireless devices connected",
            [ix, iy + 34.0, iw, (ih - 34.0).max(28.0)],
            11.2,
            500,
            text_sec,
        );
        return;
    }

    let pulse = (time_sec * 4.2).sin() * 0.5 + 0.5;
    let avail_h = (ih - 32.0).max(40.0);
    let max_cards = ((avail_h / 42.0).floor() as usize).clamp(1, 6);
    let shown = visible.len().min(max_cards);
    let gap = 7.0;
    let card_h =
        ((avail_h - gap * (shown.saturating_sub(1) as f32)) / shown as f32).clamp(36.0, 74.0);
    let show_sparkline = card_h >= 62.0;

    let mut cy = iy + 32.0;
    for dev in visible.iter().take(shown) {
        let cr = [ix, cy, iw, card_h];
        draw_glass_pill(ctx, cr, 10.0, soft, line, 0.65);

        let (low_th, crit_th) = cfg.battery.get_device_thresholds(&dev.id);
        let status_col = battery_status_color(
            dev.percentage,
            dev.is_charging,
            dev.is_asleep,
            low_th,
            crit_th,
            tokens,
            accent,
            pulse,
        );
        let display_name = cfg.battery.get_device_display_name(&dev.id, &dev.name);

        draw_peripheral_icon(
            ctx,
            d2d_factory,
            [ix + 8.0, cy + 8.0, 18.0, 18.0],
            dev.device_type,
            if dev.is_asleep && !dev.is_charging {
                text_sec
            } else {
                text_pri
            },
        );
        draw_text(
            ctx,
            dwrite,
            display_name,
            [ix + 32.0, cy + 6.0, (iw - 118.0).max(40.0), 16.0],
            11.2,
            600,
            text_pri,
            false,
            true,
        );
        let sub = if dev.is_charging {
            let charging = tr(lang, "battery.charging");
            match dev.estimated_minutes_left {
                Some(m) if dev.percentage < 100 => {
                    format!("{charging} · {}", format_estimated_time(m))
                }
                _ => charging.into(),
            }
        } else if dev.is_asleep {
            "Asleep · Zzz".into()
        } else if let Some(m) = dev.estimated_minutes_left {
            format!("{} left", format_estimated_time(m))
        } else {
            dev.source.display_name().into()
        };
        draw_text(
            ctx,
            dwrite,
            &sub,
            [ix + 32.0, cy + 21.0, (iw - 118.0).max(40.0), 14.0],
            9.2,
            400,
            text_sec,
            false,
            true,
        );

        let meter_x = ix + iw - 78.0;
        draw_battery_meter(
            ctx,
            d2d_factory,
            [meter_x, cy + 12.0, 22.0, 11.0],
            dev.percentage,
            dev.is_charging,
            dev.is_asleep,
            low_th,
            crit_th,
            tokens,
            accent,
            pulse,
        );
        if dev.is_charging {
            draw_charging_bolt_icon(
                ctx,
                d2d_factory,
                [meter_x + 24.0, cy + 12.0, 9.0, 11.0],
                status_col,
            );
        }
        draw_text(
            ctx,
            dwrite,
            &format!("{}%", dev.percentage),
            [ix + iw - 44.0, cy + 9.0, 36.0, 16.0],
            11.2,
            700,
            status_col,
            true,
            false,
        );

        if show_sparkline {
            if let Some(pts) = battery.history.get(&dev.id) {
                if pts.len() >= 2 {
                    draw_battery_sparkline(
                        ctx,
                        d2d_factory,
                        [ix + 8.0, cy + 38.0, iw - 16.0, card_h - 44.0],
                        pts,
                        status_col,
                        tokens,
                    );
                }
            }
        }

        cy += card_h + gap;
    }
}
