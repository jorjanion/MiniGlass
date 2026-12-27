use std::collections::{HashMap, HashSet};
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use miniglass_core::{
    AudioStatus, BatterySnapshot, ConnectivitySnapshot, DockMonitorConfig, DockPosition,
    DockWidgetConfig, DockWidgetKind, DockZone, HardwareSnapshot, MediaSnapshot, MiniGlassConfig,
    PinnedApp, SystemBatteryStatus, ThemeTokens, WeatherSnapshot,
};
use miniglass_render::{draw_hairline_h, draw_hairline_v, hairline_color};

use crate::events::{DockHitZone, PinnedDragState};
use crate::render_dock_widgets::{
    draw_widget_h, draw_widget_v, horizontal_widget_width_dip, vertical_widget_height_dip,
    DockExtraState,
};
use crate::render_strip::draw_apps_strip;
use crate::widgets_render::{battery_widget_has_content, resolve_battery_dock_layout};
use crate::windows_enum::RunningWindow;
use crate::SHADOW_PAD_DIP;

/// Bundled drawing inputs and mutable output buffers for rendering a single dock surface frame.
pub(crate) struct DockDrawContext<'a> {
    pub ctx: &'a ID2D1DeviceContext,
    pub dwrite: &'a IDWriteFactory,
    pub d2d_factory: &'a ID2D1Factory1,
    pub dip_w: f32,
    pub dip_h: f32,
    pub position: DockPosition,
    pub mcfg: &'a DockMonitorConfig,
    pub compact_morph: f32,
    pub widgets: &'a [DockWidgetConfig],
    pub cfg: &'a MiniGlassConfig,
    pub tokens: &'a ThemeTokens,
    pub accent: [f32; 4],
    pub hw: &'a HardwareSnapshot,
    pub media: &'a MediaSnapshot,
    pub album_bmp: Option<&'a ID2D1Bitmap1>,
    pub lyric: Option<&'a str>,
    pub weather: &'a WeatherSnapshot,
    pub battery: &'a BatterySnapshot,
    pub system_battery: &'a SystemBatteryStatus,
    pub connectivity: &'a ConnectivitySnapshot,
    pub battery_pulse: f32,
    pub audio: &'a AudioStatus,
    pub now_str: &'a (String, String),
    pub pinned: &'a [PinnedApp],
    pub all_running: &'a [RunningWindow],
    pub unpinned_running: &'a [&'a RunningWindow],
    pub flashing_hwnds: &'a HashSet<isize>,
    pub attention_pulse: f32,
    pub alarm_lbl: Option<&'a str>,
    pub alarm_active: bool,
    pub cursor_dip: Option<[f32; 2]>,
    pub max_mag: f32,
    pub dt: f32,
    pub drag_state: Option<&'a PinnedDragState>,
    pub last_pinned_slots: &'a mut Vec<[f32; 4]>,
    pub last_apps_strip_rect: &'a mut [f32; 4],
    pub hits: &'a mut Vec<DockHitZone>,
    pub icon_cache: &'a mut HashMap<String, Option<ID2D1Bitmap1>>,
    pub hover_weights: &'a mut HashMap<String, f32>,
    pub extra: &'a DockExtraState<'a>,
    pub any_animating: &'a mut bool,
}

pub(crate) fn draw_dock_d2d(d: &mut DockDrawContext<'_>) {
    let is_vertical = matches!(d.position, DockPosition::Left | DockPosition::Right);
    let pad = SHADOW_PAD_DIP * (1.0 - d.compact_morph.clamp(0.0, 1.0));
    let cap_x = pad;
    let cap_y = pad;
    let cap_w = (d.dip_w - pad * 2.0).max(20.0);
    let cap_h = (d.dip_h - pad * 2.0).max(20.0);
    if (is_vertical && cap_w > cap_h) || (!is_vertical && cap_h > cap_w) {
        return;
    }
    let div_col = hairline_color(d.tokens, 0.17);
    let cap_bounds = [cap_x, cap_y, cap_w, cap_h];

    let include_widget = |w: &&DockWidgetConfig, zone: DockZone| {
        w.visible
            && w.zone == zone
            && w.kind != DockWidgetKind::AppsStrip
            && (w.kind != DockWidgetKind::Battery || battery_widget_has_content(d.cfg, d.battery))
            && (w.kind != DockWidgetKind::SystemBattery || d.system_battery.has_battery)
    };
    let left_widgets: Vec<&DockWidgetConfig> = d
        .widgets
        .iter()
        .filter(|w| include_widget(w, DockZone::Left))
        .collect();
    let center_widgets: Vec<&DockWidgetConfig> = d
        .widgets
        .iter()
        .filter(|w| include_widget(w, DockZone::Center))
        .collect();
    let right_widgets: Vec<&DockWidgetConfig> = d
        .widgets
        .iter()
        .filter(|w| include_widget(w, DockZone::Right))
        .collect();

    if is_vertical {
        let mut cur = cap_y + 10.0;
        if !left_widgets.is_empty() {
            for (idx, w) in left_widgets.iter().enumerate() {
                if idx > 0 {
                    cur += 4.0;
                    draw_hairline_h(d.ctx, cap_x + 12.0, cur, cap_w - 24.0, div_col);
                    cur += 5.0;
                }
                let h = vertical_widget_height_dip(
                    w,
                    d.cfg,
                    d.battery,
                    d.system_battery,
                    d.alarm_lbl,
                );
                draw_widget_v(
                    d.ctx,
                    d.dwrite,
                    d.d2d_factory,
                    w,
                    [cap_x + 4.0, cur, cap_w - 8.0, h],
                    cap_x,
                    cap_w,
                    d.cfg,
                    d.tokens,
                    d.accent,
                    d.hw,
                    d.media,
                    d.weather,
                    d.battery,
                    d.system_battery,
                    d.connectivity,
                    d.battery_pulse,
                    d.audio,
                    d.now_str,
                    d.alarm_lbl,
                    d.alarm_active,
                    d.cursor_dip,
                    d.dt,
                    d.hits,
                    d.icon_cache,
                    d.hover_weights,
                    d.extra,
                    d.any_animating,
                );
                cur += h;
            }
            cur += 7.0;
            draw_hairline_h(d.ctx, cap_x + 12.0, cur, cap_w - 24.0, div_col);
            cur += 9.0;
        }

        let mut bottom = cap_y + cap_h - 10.0;
        if !right_widgets.is_empty() {
            for (idx, w) in right_widgets.iter().rev().enumerate() {
                if idx > 0 {
                    bottom -= 5.0;
                    draw_hairline_h(d.ctx, cap_x + 12.0, bottom, cap_w - 24.0, div_col);
                    bottom -= 5.0;
                }
                let h = vertical_widget_height_dip(
                    w,
                    d.cfg,
                    d.battery,
                    d.system_battery,
                    d.alarm_lbl,
                );
                bottom -= h;
                draw_widget_v(
                    d.ctx,
                    d.dwrite,
                    d.d2d_factory,
                    w,
                    [cap_x + 4.0, bottom, cap_w - 8.0, h],
                    cap_x,
                    cap_w,
                    d.cfg,
                    d.tokens,
                    d.accent,
                    d.hw,
                    d.media,
                    d.weather,
                    d.battery,
                    d.system_battery,
                    d.connectivity,
                    d.battery_pulse,
                    d.audio,
                    d.now_str,
                    d.alarm_lbl,
                    d.alarm_active,
                    d.cursor_dip,
                    d.dt,
                    d.hits,
                    d.icon_cache,
                    d.hover_weights,
                    d.extra,
                    d.any_animating,
                );
            }
            bottom -= 7.0;
            draw_hairline_h(d.ctx, cap_x + 12.0, bottom, cap_w - 24.0, div_col);
            bottom -= 6.0;
        }

        let mut center_reserve = 0.0;
        for w in &center_widgets {
            center_reserve += vertical_widget_height_dip(
                w,
                d.cfg,
                d.battery,
                d.system_battery,
                d.alarm_lbl,
            ) + 10.0;
        }
        let apps_end = draw_apps_strip(
            d.ctx,
            d.d2d_factory,
            d.position,
            cap_bounds,
            cur,
            (bottom - center_reserve).max(cur),
            true,
            d.mcfg,
            d.tokens,
            d.accent,
            d.pinned,
            d.all_running,
            d.unpinned_running,
            d.flashing_hwnds,
            d.cfg.dock.show_attention_badges,
            d.attention_pulse,
            d.cfg.dock.show_progress_indicators,
            d.cursor_dip,
            d.max_mag,
            d.dt,
            d.drag_state,
            d.last_pinned_slots,
            d.last_apps_strip_rect,
            d.hits,
            d.icon_cache,
            d.hover_weights,
            d.any_animating,
        );
        let mut cy = apps_end + 4.0;
        for w in center_widgets {
            let h = vertical_widget_height_dip(
                w,
                d.cfg,
                d.battery,
                d.system_battery,
                d.alarm_lbl,
            );
            if cy + h > bottom {
                break;
            }
            draw_widget_v(
                d.ctx,
                d.dwrite,
                d.d2d_factory,
                w,
                [cap_x + 4.0, cy, cap_w - 8.0, h],
                cap_x,
                cap_w,
                d.cfg,
                d.tokens,
                d.accent,
                d.hw,
                d.media,
                d.weather,
                d.battery,
                d.system_battery,
                d.connectivity,
                d.battery_pulse,
                d.audio,
                d.now_str,
                d.alarm_lbl,
                d.alarm_active,
                d.cursor_dip,
                d.dt,
                d.hits,
                d.icon_cache,
                d.hover_weights,
                d.extra,
                d.any_animating,
            );
            cy += h + 10.0;
        }
        return;
    }

    // Horizontal dock layout
    let mut cur = cap_x + 12.0;
    let center_y = cap_y + cap_h * 0.5;
    let batt_budget = 260.0_f32.min((cap_w * 0.28).max(74.0));
    let (_, batt_mode) = resolve_battery_dock_layout(d.cfg, d.battery, batt_budget);

    let clock_is_wide = d.now_str.0.len() > 5;
    if !left_widgets.is_empty() {
        for (idx, w) in left_widgets.iter().enumerate() {
            if idx > 0 {
                cur += 7.0;
                draw_hairline_v(d.ctx, cur, center_y - 11.0, 22.0, div_col);
                cur += 7.0;
            }
            let ww = horizontal_widget_width_dip(
                w,
                d.cfg,
                clock_is_wide,
                d.media,
                d.lyric,
                d.weather,
                d.battery,
                d.system_battery,
                d.alarm_lbl,
                batt_budget,
            );
            let h = if w.kind == DockWidgetKind::Launcher {
                34.0
            } else {
                30.0
            };
            draw_widget_h(
                d.ctx,
                d.dwrite,
                d.d2d_factory,
                w,
                [cur, center_y - h * 0.5, ww, h],
                center_y,
                d.cfg,
                d.tokens,
                d.accent,
                d.hw,
                d.media,
                d.album_bmp,
                d.lyric,
                d.weather,
                d.battery,
                d.system_battery,
                d.connectivity,
                batt_mode,
                d.battery_pulse,
                d.audio,
                d.now_str,
                d.alarm_lbl,
                d.alarm_active,
                d.cursor_dip,
                d.dt,
                d.hits,
                d.icon_cache,
                d.hover_weights,
                d.extra,
                d.any_animating,
            );
            cur += ww;
        }
        cur += 8.0;
        draw_hairline_v(d.ctx, cur, center_y - 11.0, 22.0, div_col);
        cur += 9.0;
    }

    let total_apps = d.pinned.len()
        + if d.mcfg.show_running_apps {
            d.unpinned_running.len()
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
                d.cfg,
                clock_is_wide,
                d.media,
                d.lyric,
                d.weather,
                d.battery,
                d.system_battery,
                d.alarm_lbl,
                batt_budget,
            ) + if i > 0 { 14.0 } else { 0.0 }
        })
        .sum();
    let compact_media = d.media.active
        && !d.media.title.is_empty()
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
                d.cfg,
                clock_is_wide,
                d.media,
                d.lyric,
                d.weather,
                d.battery,
                d.system_battery,
                d.alarm_lbl,
                batt_budget,
            )
        };
        let sep_cost = if has_right { 14.0 } else { 0.0 };
        let ww = if w.kind == DockWidgetKind::Battery && right - cur < ww + sep_cost + 24.0 {
            let avail = (right - cur - sep_cost - 24.0).max(0.0);
            let (cw, cm) = resolve_battery_dock_layout(d.cfg, d.battery, avail);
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
            draw_hairline_v(d.ctx, right, center_y - 11.0, 22.0, div_col);
            right -= 7.0;
        }
        right -= ww;
        let h = match w.kind {
            DockWidgetKind::TraySettings
            | DockWidgetKind::Power
            | DockWidgetKind::Clock
            | DockWidgetKind::Notifications => 32.0,
            DockWidgetKind::AlarmsTimers if d.alarm_lbl.is_some() => 25.0,
            _ => 30.0,
        };
        draw_widget_h(
            d.ctx,
            d.dwrite,
            d.d2d_factory,
            w,
            [right, center_y - h * 0.5, ww, h],
            center_y,
            d.cfg,
            d.tokens,
            d.accent,
            d.hw,
            d.media,
            d.album_bmp,
            d.lyric,
            d.weather,
            d.battery,
            d.system_battery,
            d.connectivity,
            cur_batt_mode,
            d.battery_pulse,
            d.audio,
            d.now_str,
            d.alarm_lbl,
            d.alarm_active,
            d.cursor_dip,
            d.dt,
            d.hits,
            d.icon_cache,
            d.hover_weights,
            d.extra,
            d.any_animating,
        );
        has_right = true;
    }

    let apps_limit = if has_right {
        right -= 8.5;
        draw_hairline_v(d.ctx, right, center_y - 11.0, 22.0, div_col);
        right - 8.5
    } else {
        cap_x + cap_w - 10.0
    };

    let mut center_reserve = 0.0;
    for w in &center_widgets {
        center_reserve += horizontal_widget_width_dip(
            w,
            d.cfg,
            clock_is_wide,
            d.media,
            d.lyric,
            d.weather,
            d.battery,
            d.system_battery,
            d.alarm_lbl,
            batt_budget,
        ) + 14.0;
    }

    let apps_end = draw_apps_strip(
        d.ctx,
        d.d2d_factory,
        d.position,
        cap_bounds,
        cur,
        (apps_limit - center_reserve).max(cur),
        false,
        d.mcfg,
        d.tokens,
        d.accent,
        d.pinned,
        d.all_running,
        d.unpinned_running,
        d.flashing_hwnds,
        d.cfg.dock.show_attention_badges,
        d.attention_pulse,
        d.cfg.dock.show_progress_indicators,
        d.cursor_dip,
        d.max_mag,
        d.dt,
        d.drag_state,
        d.last_pinned_slots,
        d.last_apps_strip_rect,
        d.hits,
        d.icon_cache,
        d.hover_weights,
        d.any_animating,
    );

    let mut cx = apps_end + 4.0;
    for w in center_widgets {
        let ww = horizontal_widget_width_dip(
            w,
            d.cfg,
            clock_is_wide,
            d.media,
            d.lyric,
            d.weather,
            d.battery,
            d.system_battery,
            d.alarm_lbl,
            batt_budget,
        );
        if cx + ww > apps_limit {
            break;
        }
        draw_hairline_v(d.ctx, cx, center_y - 11.0, 22.0, div_col);
        cx += 7.0;
        draw_widget_h(
            d.ctx,
            d.dwrite,
            d.d2d_factory,
            w,
            [cx, center_y - 15.0, ww, 30.0],
            center_y,
            d.cfg,
            d.tokens,
            d.accent,
            d.hw,
            d.media,
            d.album_bmp,
            d.lyric,
            d.weather,
            d.battery,
            d.system_battery,
            d.connectivity,
            batt_mode,
            d.battery_pulse,
            d.audio,
            d.now_str,
            d.alarm_lbl,
            d.alarm_active,
            d.cursor_dip,
            d.dt,
            d.hits,
            d.icon_cache,
            d.hover_weights,
            d.extra,
            d.any_animating,
        );
        cx += ww + 7.0;
    }
}
