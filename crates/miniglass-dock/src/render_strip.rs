use std::collections::{HashMap, HashSet};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, D2D1_CAP_STYLE_ROUND,
    D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, D2D1_LINE_JOIN_ROUND,
    D2D1_STROKE_STYLE_PROPERTIES1,
};

use miniglass_core::{
    extract_aumid_from_exec_path, extract_store_app_icon_bgra, DockMonitorConfig, DockPosition,
    PinnedApp, ThemeTokens,
};
use miniglass_render::d2d_helpers::{d2d_color, draw_app_icon_fallback};
use miniglass_render::{
    create_bitmap_from_bgra, create_bitmap_from_hicon, draw_glass_pill, surface_fill,
};

use crate::events::{DockHitZone, HitAction, PinnedDragState};
use crate::layout::hover_magnification_factor;
use crate::windows_enum::{
    app_matches_window, extract_title_progress, extract_window_hicon, RunningWindow,
};
use crate::{pt_in_rect, step_hover, step_smooth_val};

fn step_scale(
    weights: &mut HashMap<String, f32>,
    key: &str,
    target_scale: f32,
    dt: f32,
    any_animating: &mut bool,
) -> f32 {
    let cur = weights.entry(key.to_string()).or_insert(1.0);
    if (*cur - target_scale).abs() > 0.002 {
        let rate = 1.0 - (-20.0 * dt).exp();
        *cur += (target_scale - *cur) * rate;
        if (*cur - target_scale).abs() <= 0.002 {
            *cur = target_scale;
        } else {
            *any_animating = true;
        }
    } else {
        *cur = target_scale;
    }
    *cur
}

fn draw_miniglass_lens_icon(ctx: &ID2D1DeviceContext, rect: [f32; 4], accent: [f32; 4]) {
    let sz = rect[2].min(rect[3]);
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let outer_r = sz * 0.47;
    draw_glass_pill(
        ctx,
        [cx - outer_r, cy - outer_r, outer_r * 2.0, outer_r * 2.0],
        outer_r,
        [0.06, 0.09, 0.15, 0.94],
        [accent[0], accent[1], accent[2], 0.48],
        0.9,
    );
    let core_r = sz * 0.32;
    draw_glass_pill(
        ctx,
        [cx - core_r, cy - core_r, core_r * 2.0, core_r * 2.0],
        core_r,
        [
            (accent[0] * 0.58 + 0.12).min(1.0),
            (accent[1] * 0.82 + 0.12).min(1.0),
            1.0,
            0.96,
        ],
        [1.0, 1.0, 1.0, 0.28],
        0.65,
    );
    draw_glass_pill(
        ctx,
        [
            cx - core_r * 0.54,
            cy - core_r * 0.64,
            core_r * 0.88,
            core_r * 0.44,
        ],
        core_r * 0.22,
        [1.0, 1.0, 1.0, 0.42],
        [0.0; 4],
        0.0,
    );
}

fn draw_dock_terminal_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    rect: [f32; 4],
    accent: [f32; 4],
) {
    let sz = rect[2].min(rect[3]);
    let r = sz * 0.25;
    draw_glass_pill(
        ctx,
        rect,
        r,
        [0.08, 0.10, 0.15, 0.94],
        [1.0, 1.0, 1.0, 0.08],
        0.75,
    );
    let x = rect[0] + rect[2] * 0.26;
    let y = rect[1] + rect[3] * 0.34;
    let w = rect[2] * 0.48;
    let h = rect[3] * 0.34;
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
        let brush = ctx
            .CreateSolidColorBrush(
                &d2d_color([accent[0].max(0.45), accent[1].max(0.84), 1.0, 0.98]),
                None,
            )
            .ok();
        if let (Some(brush), Some(stroke)) = (brush, stroke) {
            let sw = (sz * 0.078).max(1.5);
            ctx.DrawLine(
                D2D_POINT_2F { x, y },
                D2D_POINT_2F {
                    x: x + w * 0.34,
                    y: y + h * 0.44,
                },
                &brush,
                sw,
                &stroke,
            );
            ctx.DrawLine(
                D2D_POINT_2F {
                    x: x + w * 0.34,
                    y: y + h * 0.44,
                },
                D2D_POINT_2F { x, y: y + h * 0.88 },
                &brush,
                sw,
                &stroke,
            );
            ctx.DrawLine(
                D2D_POINT_2F {
                    x: x + w * 0.50,
                    y: y + h * 0.88,
                },
                D2D_POINT_2F {
                    x: x + w * 0.96,
                    y: y + h * 0.88,
                },
                &brush,
                sw,
                &stroke,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_app_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    cache_key: &str,
    exec_path: &str,
    icon_path: &str,
    aumid: Option<&str>,
    hwnd_raw: isize,
    icon_rect: [f32; 4],
    accent: [f32; 4],
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
) {
    if exec_path == "miniglass://settings" {
        draw_miniglass_lens_icon(ctx, icon_rect, accent);
        return;
    }

    if !icon_cache.contains_key(cache_key) {
        let effective_aumid = aumid.or_else(|| extract_aumid_from_exec_path(exec_path));
        let mut resolved = effective_aumid
            .and_then(|id| extract_store_app_icon_bgra(id, 64))
            .and_then(|data| create_bitmap_from_bgra(ctx, data.width, data.height, &data.bgra));
        if resolved.is_none() {
            resolved = extract_window_hicon(hwnd_raw, exec_path, icon_path)
                .and_then(|ext| create_bitmap_from_hicon(ctx, ext.hicon));
        }
        // Always cache even negative lookups (`None`) so Store/protected apps never re-query every frame.
        icon_cache.insert(cache_key.to_string(), resolved);
    }

    if let Some(Some(bmp)) = icon_cache.get(cache_key) {
        unsafe {
            ctx.DrawBitmap(
                bmp,
                Some(&D2D_RECT_F {
                    left: icon_rect[0],
                    top: icon_rect[1],
                    right: icon_rect[0] + icon_rect[2],
                    bottom: icon_rect[1] + icon_rect[3],
                }),
                1.0,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
        }
    } else if exec_path.eq_ignore_ascii_case("wt.exe") {
        draw_dock_terminal_icon(ctx, d2d_factory, icon_rect, accent);
    } else {
        draw_app_icon_fallback(ctx, icon_rect, [accent[0], accent[1], accent[2], 0.86]);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_app_slot(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    position: DockPosition,
    cap_bounds: [f32; 4],
    slot: [f32; 4],
    base_sz: f32,
    strip_active: bool,
    cursor_dip: Option<[f32; 2]>,
    max_mag: f32,
    dt: f32,
    cache_key: &str,
    exec_path: &str,
    icon_path: &str,
    aumid: Option<&str>,
    hwnd_raw: isize,
    is_running: bool,
    is_foreground: bool,
    is_flashing: bool,
    attention_pulse: f32,
    progress: Option<f32>,
    force_lift_scale: Option<f32>,
    accent: [f32; 4],
    text_sec: [f32; 4],
    hover_bg: [f32; 4],
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hover_weights: &mut HashMap<String, f32>,
    any_animating: &mut bool,
) {
    let is_vertical = matches!(position, DockPosition::Left | DockPosition::Right);
    let slot_cx = slot[0] + slot[2] * 0.5;
    let slot_cy = slot[1] + slot[3] * 0.5;

    let hovered = force_lift_scale.is_some() || pt_in_rect(cursor_dip, slot);
    let h_t = step_hover(hover_weights, cache_key, hovered, dt, any_animating);

    let target_scale = if let Some(forced) = force_lift_scale {
        forced
    } else if strip_active {
        if let Some([cx, cy]) = cursor_dip {
            let dist = if is_vertical { cy - slot_cy } else { cx - slot_cx };
            hover_magnification_factor(dist, 64.0, max_mag)
        } else {
            1.0
        }
    } else {
        1.0
    };
    let scale_t = step_scale(
        hover_weights,
        &format!("sc:{cache_key}"),
        target_scale,
        dt,
        any_animating,
    );

    let sz = base_sz * scale_t;
    let lift = 2.0 * h_t;
    let (icon_x, icon_y) = match position {
        DockPosition::Bottom => (slot_cx - sz * 0.5, slot_cy - sz * 0.5 - lift),
        DockPosition::Top => (slot_cx - sz * 0.5, slot_cy - sz * 0.5 + lift),
        DockPosition::Left => (slot_cx - sz * 0.5 + lift, slot_cy - sz * 0.5),
        DockPosition::Right => (slot_cx - sz * 0.5 - lift, slot_cy - sz * 0.5),
    };
    let icon_rect = [icon_x, icon_y, sz, sz];

    if is_flashing && force_lift_scale.is_none() {
        let halo_sz = (sz + 7.0 + 1.5 * attention_pulse)
            .min(slot[2].min(slot[3]) + 3.0)
            .min(43.0);
        let halo_cx = icon_x + sz * 0.5;
        let halo_cy = icon_y + sz * 0.5;
        let attn_col = [
            (accent[0] * 0.65 + 0.35).min(1.0),
            (accent[1] * 0.55 + 0.25).min(1.0),
            (accent[2] * 0.50 + 0.10).min(1.0),
            1.0,
        ];
        draw_glass_pill(
            ctx,
            [
                halo_cx - halo_sz * 0.5,
                halo_cy - halo_sz * 0.5,
                halo_sz,
                halo_sz,
            ],
            11.5,
            [
                attn_col[0],
                attn_col[1],
                attn_col[2],
                0.10 + 0.14 * attention_pulse,
            ],
            [
                attn_col[0],
                attn_col[1],
                attn_col[2],
                0.30 + 0.36 * attention_pulse,
            ],
            0.95,
        );
    }

    if h_t > 0.01 {
        let aura_sz = (sz + 6.0).min(slot[2].min(slot[3]) + 2.0).min(42.0);
        let aura_cx = icon_x + sz * 0.5;
        let aura_cy = icon_y + sz * 0.5;
        draw_glass_pill(
            ctx,
            [
                aura_cx - aura_sz * 0.5,
                aura_cy - aura_sz * 0.5,
                aura_sz,
                aura_sz,
            ],
            11.0,
            [hover_bg[0], hover_bg[1], hover_bg[2], hover_bg[3] * 0.85 * h_t],
            [accent[0], accent[1], accent[2], 0.25 * h_t],
            0.75,
        );
    }

    draw_app_icon(
        ctx,
        d2d_factory,
        cache_key,
        exec_path,
        icon_path,
        aumid,
        hwnd_raw,
        icon_rect,
        accent,
        icon_cache,
    );

    if is_flashing && force_lift_scale.is_none() {
        let dot_cx = (icon_x + sz - 2.0).min(slot[0] + slot[2] - 4.0);
        let dot_cy = (icon_y + 2.0).max(slot[1] + 4.0);
        let glow_d = 9.0 + 2.4 * attention_pulse;
        draw_status_dot(
            ctx,
            dot_cx,
            dot_cy,
            glow_d,
            [accent[0], accent[1], accent[2], 0.22 + 0.26 * attention_pulse],
        );
        draw_status_dot(
            ctx,
            dot_cx,
            dot_cy,
            5.4 + 0.8 * attention_pulse,
            [accent[0].max(0.45), accent[1].max(0.75), 1.0, 0.96],
        );
    }

    if let Some(pct) = progress.filter(|_| force_lift_scale.is_none()) {
        let p = pct.clamp(0.0, 1.0);
        let bar_w = (slot[2] - 8.0).clamp(18.0, 28.0);
        let bar_h = 3.2;
        let bar_x = slot_cx - bar_w * 0.5;
        let bar_y = match position {
            DockPosition::Top => cap_bounds[1] + 2.4,
            DockPosition::Bottom => cap_bounds[1] + cap_bounds[3] - 5.8,
            DockPosition::Left | DockPosition::Right => slot[1] + slot[3] - 5.2,
        };
        draw_glass_pill(
            ctx,
            [bar_x, bar_y, bar_w, bar_h],
            bar_h * 0.5,
            [0.08, 0.10, 0.14, 0.58],
            [1.0, 1.0, 1.0, 0.16],
            0.5,
        );
        let fill_w = (bar_w * p).max(if p > 0.0 { 3.5 } else { 0.0 });
        if fill_w > 0.1 {
            // Soft outer glow
            draw_glass_pill(
                ctx,
                [bar_x - 1.0, bar_y - 1.0, (fill_w + 2.0).min(bar_w + 2.0), bar_h + 2.0],
                (bar_h + 2.0) * 0.5,
                [accent[0], accent[1], accent[2], 0.30],
                [0.0; 4],
                0.0,
            );
            // Crisp progress fill
            draw_glass_pill(
                ctx,
                [bar_x, bar_y, fill_w, bar_h],
                bar_h * 0.5,
                [
                    (accent[0] * 0.85 + 0.15).min(1.0),
                    (accent[1] * 0.90 + 0.10).min(1.0),
                    (accent[2] * 0.90 + 0.10).min(1.0),
                    0.96,
                ],
                [0.0; 4],
                0.0,
            );
        }
    } else if is_running && force_lift_scale.is_none() {
        let dot_len = if is_foreground { 10.0 } else { 4.5 };
        let dot_col = if is_foreground {
            accent
        } else {
            [text_sec[0], text_sec[1], text_sec[2], 0.72]
        };
        let dot_rect = match position {
            DockPosition::Bottom => [
                slot_cx - dot_len * 0.5,
                cap_bounds[1] + cap_bounds[3] - 5.2,
                dot_len,
                2.5,
            ],
            DockPosition::Top => [slot_cx - dot_len * 0.5, cap_bounds[1] + 2.7, dot_len, 2.5],
            DockPosition::Left => [cap_bounds[0] + 2.7, slot_cy - dot_len * 0.5, 2.5, dot_len],
            DockPosition::Right => [
                cap_bounds[0] + cap_bounds[2] - 5.2,
                slot_cy - dot_len * 0.5,
                2.5,
                dot_len,
            ],
        };
        draw_glass_pill(ctx, dot_rect, 1.25, dot_col, [0.0; 4], 0.0);
    }
}

pub(crate) fn draw_status_dot(ctx: &ID2D1DeviceContext, cx: f32, cy: f32, diameter: f32, color: [f32; 4]) {
    let r = diameter * 0.5;
    draw_glass_pill(
        ctx,
        [cx - r, cy - r, diameter, diameter],
        r,
        color,
        [0.0; 4],
        0.0,
    );
}

pub(crate) fn compute_apps_strip_layout(
    apps_avail: f32,
    total_apps: usize,
    is_vertical: bool,
) -> (usize, f32, f32) {
    let default_step = 42.0f32;
    let min_step = if is_vertical { 32.0 } else { 30.0 };
    if total_apps == 0 || apps_avail < 16.0 {
        return (0, default_step, 1.0);
    }
    if (total_apps as f32) * default_step <= apps_avail + 1.0 {
        return (total_apps, default_step, 1.0);
    }
    let max_fit = ((apps_avail + 1.0) / min_step).floor().max(1.0) as usize;
    let visible_apps = total_apps.min(max_fit);
    let slot_step = (apps_avail / visible_apps as f32).clamp(min_step, default_step);
    let icon_scale = (slot_step / default_step).clamp(0.72, 1.0);
    (visible_apps, slot_step, icon_scale)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_apps_strip(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    position: DockPosition,
    cap_bounds: [f32; 4],
    mut cur: f32,
    apps_limit: f32,
    is_vertical: bool,
    mcfg: &DockMonitorConfig,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    pinned: &[PinnedApp],
    all_running: &[RunningWindow],
    unpinned_running: &[&RunningWindow],
    flashing_hwnds: &HashSet<isize>,
    show_attention_badges: bool,
    attention_pulse: f32,
    show_progress_indicators: bool,
    cursor_dip: Option<[f32; 2]>,
    max_mag: f32,
    dt: f32,
    drag_state: Option<&PinnedDragState>,
    last_pinned_slots: &mut Vec<[f32; 4]>,
    last_apps_strip_rect: &mut [f32; 4],
    hits: &mut Vec<DockHitZone>,
    icon_cache: &mut HashMap<String, Option<ID2D1Bitmap1>>,
    hover_weights: &mut HashMap<String, f32>,
    any_animating: &mut bool,
) -> f32 {
    let apps_avail = (apps_limit - cur).max(0.0);
    let total_apps = pinned.len()
        + if mcfg.show_running_apps {
            unpinned_running.len()
        } else {
            0
        };
    let (visible_apps, slot_step, icon_scale) =
        compute_apps_strip_layout(apps_avail, total_apps, is_vertical);
    let slot_len = (slot_step - 2.0).max(20.0);
    let text_sec = tokens.text_secondary;
    let hover_bg = surface_fill(tokens, 0.14);
    let [cap_x, cap_y, cap_w, cap_h] = cap_bounds;

    let apps_strip_rect = if is_vertical {
        [cap_x, cur, cap_w, apps_avail]
    } else {
        [cur, cap_y, apps_avail, cap_h]
    };
    *last_apps_strip_rect = apps_strip_rect;
    let strip_active = drag_state.is_none_or(|d| !d.active) && pt_in_rect(cursor_dip, apps_strip_rect);

    let active_drag = drag_state.filter(|d| d.active);
    let mut deferred_drag_draw: Option<(usize, &PinnedApp, [f32; 4])> = None;
    let mut drawn = 0usize;

    for (idx, app) in pinned.iter().enumerate() {
        if drawn >= visible_apps {
            break;
        }
        let base_slot = if is_vertical {
            [cap_x + 4.0, cur, cap_w - 8.0, slot_len]
        } else {
            [cur, cap_y + 3.0, slot_len, cap_h - 6.0]
        };
        last_pinned_slots.push(base_slot);

        let shift_slots = if let Some(ds) = active_drag {
            if idx == ds.from_index {
                deferred_drag_draw = Some((idx, app, base_slot));
                cur += slot_step;
                drawn += 1;
                continue;
            }
            if ds.from_index < ds.current_index && idx > ds.from_index && idx <= ds.current_index {
                -1.0
            } else if ds.from_index > ds.current_index
                && idx >= ds.current_index
                && idx < ds.from_index
            {
                1.0
            } else {
                0.0
            }
        } else {
            0.0
        };

        let target_offset = shift_slots * slot_step;
        let offset = step_smooth_val(
            hover_weights,
            &format!("drag_off:{}", app.id),
            target_offset,
            24.0,
            dt,
            any_animating,
        );
        let slot = if is_vertical {
            [base_slot[0], base_slot[1] + offset, base_slot[2], base_slot[3]]
        } else {
            [base_slot[0] + offset, base_slot[1], base_slot[2], base_slot[3]]
        };

        let matched_wins: Vec<&RunningWindow> = all_running
            .iter()
            .filter(|w| app_matches_window(app, &w.exe_path, w.aumid.as_deref()))
            .collect();
        let matched_win = matched_wins
            .iter()
            .copied()
            .find(|w| w.is_foreground)
            .or_else(|| matched_wins.first().copied());
        let win_hwnd = matched_win.map(|w| w.hwnd_raw).unwrap_or(0);
        let win_exe = matched_win
            .map(|w| w.exe_path.as_str())
            .unwrap_or(&app.exec_path);
        let win_aumid = matched_win
            .and_then(|w| w.aumid.as_deref())
            .or_else(|| extract_aumid_from_exec_path(&app.exec_path));
        let is_flashing = show_attention_badges
            && matched_wins
                .iter()
                .any(|w| flashing_hwnds.contains(&w.hwnd_raw));
        let progress = if show_progress_indicators {
            matched_wins
                .iter()
                .filter_map(|w| extract_title_progress(&w.title))
                .reduce(f32::max)
        } else {
            None
        };
        let cache_key = format!("pin:{}:{}:{}", app.exec_path, app.args, app.icon_path);

        draw_app_slot(
            ctx,
            d2d_factory,
            position,
            cap_bounds,
            slot,
            (if is_vertical { 29.0 } else { 29.5 }) * icon_scale,
            strip_active,
            cursor_dip,
            max_mag,
            dt,
            &cache_key,
            win_exe,
            &app.icon_path,
            win_aumid,
            win_hwnd,
            matched_win.is_some(),
            matched_win.is_some_and(|w| w.is_foreground),
            is_flashing,
            attention_pulse,
            progress,
            None,
            accent,
            text_sec,
            hover_bg,
            icon_cache,
            hover_weights,
            any_animating,
        );
        hits.push(DockHitZone {
            rect: base_slot,
            kind: HitAction::PinnedApp {
                pinned_index: idx,
                id: app.id.clone(),
                name: app.name.clone(),
                exec: app.exec_path.clone(),
                args: app.args.clone(),
                icon_path: app.icon_path.clone(),
                running_hwnd: matched_win.map(|w| w.hwnd_raw),
                is_foreground: matched_win.is_some_and(|w| w.is_foreground),
                is_minimized: matched_win.is_some_and(|w| w.is_minimized),
            },
        });
        cur += slot_step;
        drawn += 1;
    }

    if mcfg.show_running_apps {
        for w in unpinned_running {
            if drawn >= visible_apps {
                break;
            }
            let slot = if is_vertical {
                [cap_x + 4.0, cur, cap_w - 8.0, slot_len]
            } else {
                [cur, cap_y + 3.0, slot_len, cap_h - 6.0]
            };
            let cache_key = format!("hwnd:{}", w.hwnd_raw);
            let is_flashing = show_attention_badges && flashing_hwnds.contains(&w.hwnd_raw);
            let progress = if show_progress_indicators {
                extract_title_progress(&w.title)
            } else {
                None
            };

            draw_app_slot(
                ctx,
                d2d_factory,
                position,
                cap_bounds,
                slot,
                28.5 * icon_scale,
                strip_active,
                cursor_dip,
                max_mag,
                dt,
                &cache_key,
                &w.exe_path,
                "",
                w.aumid.as_deref(),
                w.hwnd_raw,
                true,
                w.is_foreground,
                is_flashing,
                attention_pulse,
                progress,
                None,
                accent,
                text_sec,
                hover_bg,
                icon_cache,
                hover_weights,
                any_animating,
            );
            hits.push(DockHitZone {
                rect: slot,
                kind: HitAction::RunningWin {
                    hwnd: w.hwnd_raw,
                    title: w.title.clone(),
                    exe_path: w.exe_path.clone(),
                    aumid: w.aumid.clone(),
                },
            });
            cur += slot_step;
            drawn += 1;
        }
    }

    // Draw floating dragged icon on top
    if let (Some(ds), Some((_idx, app, orig_slot))) = (active_drag, deferred_drag_draw) {
        let drag_slot = if is_vertical {
            let cy = ds.current_dip[1].clamp(cap_y + 20.0, apps_limit - 20.0);
            [orig_slot[0], cy - orig_slot[3] * 0.5, orig_slot[2], orig_slot[3]]
        } else {
            let cx = ds.current_dip[0].clamp(cap_x + 20.0, apps_limit - 20.0);
            [cx - orig_slot[2] * 0.5, orig_slot[1], orig_slot[2], orig_slot[3]]
        };
        let cache_key = format!("pin:{}:{}:{}", app.exec_path, app.args, app.icon_path);
        draw_app_slot(
            ctx,
            d2d_factory,
            position,
            cap_bounds,
            drag_slot,
            (if is_vertical { 29.0 } else { 29.5 }) * icon_scale,
            false,
            cursor_dip,
            max_mag,
            dt,
            &cache_key,
            &app.exec_path,
            &app.icon_path,
            extract_aumid_from_exec_path(&app.exec_path),
            0,
            false,
            false,
            false,
            0.0,
            None,
            Some(1.16),
            accent,
            text_sec,
            hover_bg,
            icon_cache,
            hover_weights,
            any_animating,
        );
    }

    cur
}
