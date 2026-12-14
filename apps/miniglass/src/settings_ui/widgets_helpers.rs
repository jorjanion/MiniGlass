use std::path::PathBuf;
use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D_POINT_2F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1Factory1, ID2D1StrokeStyle1, D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE,
    D2D1_LINE_JOIN_ROUND, D2D1_STROKE_STYLE_PROPERTIES1,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FileOpenDialog, FileSaveDialog, IFileOpenDialog, IFileSaveDialog, IShellItem, BROWSEINFOW,
    FOS_FILEMUSTEXIST, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, SHBrowseForFolderW,
    SHGetPathFromIDListW, SIGDN_FILESYSPATH,
};

use miniglass_core::i18n::{tr, Language};
use miniglass_core::{ThemeTokens, WidgetKind};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, d2d_color, draw_glass_pill, draw_hairline_h, draw_music_icon,
    draw_search_icon, draw_telemetry_icon, draw_text, draw_text_centered, draw_timer_icon,
    draw_widget_icon, hairline_color, surface_fill, GlassUniforms, UiTokens,
};

use super::state::{
    filter_search_entries, pt_in, GlassSliderKind, HitBtn, HitZone,
};
use super::SettingsTab;

pub(super) fn make_settings_glass_uniform(
    tokens: &ThemeTokens,
    accent: [f32; 4],
    opacity: f32,
    sw: f32,
    sh: f32,
    scale: f32,
    time_sec: f32,
) -> GlassUniforms {
    let pad = UiTokens::SHADOW_PAD * scale;
    let mut uni = make_glass_uniforms_from_theme(
        tokens,
        accent,
        sw,
        sh,
        [pad, pad, (sw - pad * 2.0).max(16.0), (sh - pad * 2.0).max(16.0)],
        22.0 * scale,
        time_sec,
        0.10,
        [sw * 0.3, sh * 0.2],
    );
    apply_surface_opacity(&mut uni, tokens, opacity);
    uni
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_glass_opacity_slider_row(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    hits: &mut Vec<HitZone>,
    row_rect: [f32; 4],
    label: &str,
    value: f32,
    kind: GlassSliderKind,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    cursor_dip: Option<[f32; 2]>,
    vp_top: f32,
    vp_bottom: f32,
) {
    let [rx, ry, rw, _rh] = row_rect;
    let clamped = value.clamp(0.0, 1.0);
    let pct = (clamped * 100.0).round() as u32;
    draw_text(
        ctx,
        dwrite,
        label,
        [rx + 16.0, ry + 8.0, rw - 92.0, 18.0],
        12.4,
        600,
        tokens.text_primary,
        false,
        false,
    );
    let pct_str = format!("{pct}%");
    draw_text(
        ctx,
        dwrite,
        &pct_str,
        [rx + rw - 72.0, ry + 8.0, 56.0, 18.0],
        12.0,
        600,
        accent,
        true,
        false,
    );

    let track_x = rx + 16.0;
    let track_w = (rw - 32.0).max(40.0);
    let track_y = ry + 33.0;
    let track_h = 6.0;
    let t = clamped.clamp(0.0, 1.0);

    draw_glass_pill(
        ctx,
        [track_x, track_y, track_w, track_h],
        3.0,
        surface_fill(tokens, 0.14),
        hairline_color(tokens, 0.12),
        0.5,
    );
    let fill_w = (track_w * t).max(track_h);
    draw_glass_pill(
        ctx,
        [track_x, track_y, fill_w, track_h],
        3.0,
        accent,
        [0.0; 4],
        0.0,
    );

    let hit_r = [track_x - 4.0, track_y - 10.0, track_w + 8.0, 26.0];
    let hov = pt_in(cursor_dip, hit_r);
    let knob = if hov { 15.0 } else { 13.0 };
    let kx = (track_x + track_w * t - knob * 0.5).clamp(track_x, track_x + track_w - knob);
    let ky = track_y + (track_h - knob) * 0.5;
    draw_glass_pill(
        ctx,
        [kx, ky, knob, knob],
        knob * 0.5,
        [0.98, 0.99, 1.0, 0.98],
        hairline_color(tokens, 0.30),
        0.9,
    );

    push_clipped_hit(
        hits,
        hit_r,
        HitBtn::GlassSlider {
            kind,
            track_x,
            track_w,
        },
        vp_top,
        vp_bottom,
    );
}

pub(super) fn sidebar_version_label() -> String {
    format!("v{}", env!("CARGO_PKG_VERSION"))
}

pub(super) fn draw_section_label(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    text: &str,
    x: f32,
    y: f32,
    w: f32,
    color: [f32; 4],
) {
    draw_text(ctx, dwrite, text, [x + 2.0, y, w - 4.0, 18.0], 11.5, 600, color, false, false);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_value_pill(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    row: [f32; 4],
    label: &str,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    accented: bool,
) {
    let min_w = (label.chars().count() as f32 * 7.4 + 26.0).clamp(76.0, 244.0);
    let ph = 26.0;
    let pr = [row[0] + row[2] - min_w - 14.0, row[1] + (row[3] - ph) * 0.5, min_w, ph];
    let fill = if accented {
        [accent[0], accent[1], accent[2], if tokens.dark { 0.20 } else { 0.14 }]
    } else {
        surface_fill(tokens, 0.08)
    };
    let border = if accented {
        [accent[0], accent[1], accent[2], 0.36]
    } else {
        hairline_color(tokens, 0.14)
    };
    let text_col = if accented && tokens.dark {
        [
            (accent[0] * 0.55 + 0.45).min(1.0),
            (accent[1] * 0.55 + 0.45).min(1.0),
            (accent[2] * 0.55 + 0.45).min(1.0),
            0.96,
        ]
    } else if accented {
        accent
    } else {
        tokens.text_primary
    };
    draw_glass_pill(ctx, pr, 8.0, fill, border, 0.8);
    draw_text_centered(ctx, dwrite, label, pr, 11.8, 600, text_col);
}

pub(super) fn create_round_stroke(d2d_factory: &ID2D1Factory1) -> Option<ID2D1StrokeStyle1> {
    unsafe {
        d2d_factory
            .CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES1 {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    ..Default::default()
                },
                None,
            )
            .ok()
    }
}

pub(super) fn draw_tab_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    tab: SettingsTab,
    rect: [f32; 4],
    color: [f32; 4],
) {
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5;
    let s = rect[2].min(rect[3]);
    match tab {
        SettingsTab::Modules => {
            // Two minimalist toggle tracks
            let tw = s * 0.72;
            let th = s * 0.28;
            let x0 = cx - tw * 0.5;
            draw_glass_pill(ctx, [x0, cy - th - 1.5, tw, th], th * 0.5, [0.0; 4], color, 1.3);
            draw_glass_pill(ctx, [x0 + tw - th + 1.0, cy - th - 0.5, th - 2.0, th - 2.0], (th - 2.0) * 0.5, color, [0.0; 4], 0.0);
            draw_glass_pill(ctx, [x0, cy + 1.5, tw, th], th * 0.5, [0.0; 4], color, 1.3);
            draw_glass_pill(ctx, [x0 + 1.0, cy + 2.5, th - 2.0, th - 2.0], (th - 2.0) * 0.5, color, [0.0; 4], 0.0);
        }
        SettingsTab::Themes => {
            // Overlapping glass circles
            let r = s * 0.25;
            unsafe {
                if let Ok(brush) = ctx.CreateSolidColorBrush(&d2d_color(color), None) {
                    ctx.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx - r * 0.48, y: cy + r * 0.25 },
                            radiusX: r,
                            radiusY: r,
                        },
                        &brush,
                        1.4,
                        None,
                    );
                    ctx.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx + r * 0.48, y: cy - r * 0.25 },
                            radiusX: r,
                            radiusY: r,
                        },
                        &brush,
                        1.4,
                        None,
                    );
                }
            }
        }
        SettingsTab::Dock => {
            draw_monitor_icon(ctx, rect, false, color);
        }
        SettingsTab::Launcher => {
            draw_search_icon(ctx, d2d_factory, [rect[0] - 1.0, rect[1] - 1.0, rect[2] + 2.0, rect[3] + 2.0], color);
        }
        SettingsTab::Widgets => {
            draw_widget_icon(ctx, [rect[0] - 2.0, rect[1] - 2.0, rect[2] + 4.0, rect[3] + 4.0], color);
        }
        SettingsTab::ContextMenu => {
            let mw = s * 0.72;
            let mh = s * 0.80;
            let x0 = cx - mw * 0.5;
            let y0 = cy - mh * 0.5;
            draw_glass_pill(ctx, [x0, y0, mw, mh], 2.8, [0.0; 4], color, 1.3);
            for i in 0..3 {
                let ly = y0 + mh * (0.28 + i as f32 * 0.22);
                draw_glass_pill(
                    ctx,
                    [x0 + 2.6, ly, mw - 5.2, 1.6],
                    0.8,
                    color,
                    [0.0; 4],
                    0.0,
                );
            }
        }
        SettingsTab::Battery => {
            let bw = s * 0.72;
            let bh = s * 0.48;
            let bx = cx - bw * 0.5 - 1.0;
            let by = cy - bh * 0.5;
            draw_glass_pill(ctx, [bx, by, bw, bh], 2.5, [0.0; 4], color, 1.35);
            draw_glass_pill(ctx, [bx + bw + 1.0, cy - bh * 0.24, 2.0, bh * 0.48], 0.9, color, [0.0; 4], 0.0);
            draw_glass_pill(ctx, [bx + 2.4, by + 2.4, (bw - 4.8) * 0.65, bh - 4.8], 1.2, color, [0.0; 4], 0.0);
        }
        SettingsTab::WallpaperOled => {
            // Framed horizon / OLED glow
            let w = s * 0.76;
            let h = s * 0.58;
            let x0 = cx - w * 0.5;
            let y0 = cy - h * 0.5;
            draw_glass_pill(ctx, [x0, y0, w, h], 3.0, [0.0; 4], color, 1.35);
            draw_glass_pill(
                ctx,
                [x0 + w * 0.22, y0 + h * 0.26, 3.2, 3.2],
                1.6,
                color,
                [0.0; 4],
                0.0,
            );
            unsafe {
                if let (Ok(brush), Some(stroke)) = (
                    ctx.CreateSolidColorBrush(&d2d_color(color), None),
                    create_round_stroke(d2d_factory),
                ) {
                    if let Ok(geom) = d2d_factory.CreatePathGeometry() {
                        if let Ok(sink) = geom.Open() {
                            sink.BeginFigure(
                                D2D_POINT_2F { x: x0 + 2.0, y: y0 + h * 0.78 },
                                D2D1_FIGURE_BEGIN_HOLLOW,
                            );
                            sink.AddLines(&[
                                D2D_POINT_2F { x: x0 + w * 0.42, y: y0 + h * 0.48 },
                                D2D_POINT_2F { x: x0 + w * 0.65, y: y0 + h * 0.68 },
                                D2D_POINT_2F { x: x0 + w - 2.0, y: y0 + h * 0.46 },
                            ]);
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            let _ = sink.Close();
                            ctx.DrawGeometry(&geom, &brush, 1.3, &stroke);
                        }
                    }
                }
            }
        }
        SettingsTab::Updates => {
            // Circular update ring + center arrow
            let r = s * 0.34;
            unsafe {
                if let (Ok(brush), Some(stroke)) = (
                    ctx.CreateSolidColorBrush(&d2d_color(color), None),
                    create_round_stroke(d2d_factory),
                ) {
                    ctx.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx, y: cy },
                            radiusX: r,
                            radiusY: r,
                        },
                        &brush,
                        1.35,
                        &stroke,
                    );
                    ctx.DrawLine(
                        D2D_POINT_2F { x: cx, y: cy - r * 0.45 },
                        D2D_POINT_2F { x: cx, y: cy + r * 0.45 },
                        &brush,
                        1.4,
                        &stroke,
                    );
                    ctx.DrawLine(
                        D2D_POINT_2F { x: cx - r * 0.35, y: cy + r * 0.12 },
                        D2D_POINT_2F { x: cx, y: cy + r * 0.48 },
                        &brush,
                        1.4,
                        &stroke,
                    );
                    ctx.DrawLine(
                        D2D_POINT_2F { x: cx + r * 0.35, y: cy + r * 0.12 },
                        D2D_POINT_2F { x: cx, y: cy + r * 0.48 },
                        &brush,
                        1.4,
                        &stroke,
                    );
                }
            }
        }
    }
}

pub(super) fn draw_monitor_icon(ctx: &ID2D1DeviceContext, rect: [f32; 4], portrait: bool, color: [f32; 4]) {
    let s = rect[2].min(rect[3]);
    let (w, h) = if portrait {
        (s * 0.54, s * 0.76)
    } else {
        (s * 0.80, s * 0.56)
    };
    let cx = rect[0] + rect[2] * 0.5;
    let cy = rect[1] + rect[3] * 0.5 - 1.0;
    let x0 = cx - w * 0.5;
    let y0 = cy - h * 0.5;
    draw_glass_pill(ctx, [x0, y0, w, h], 2.5, [0.0; 4], color, 1.35);
    // Mini dock pill inside bottom of monitor + stand base
    draw_glass_pill(
        ctx,
        [cx - w * 0.28, y0 + h - 3.6, w * 0.56, 1.8],
        0.9,
        color,
        [0.0; 4],
        0.0,
    );
    draw_glass_pill(
        ctx,
        [cx - w * 0.22, y0 + h + 1.8, w * 0.44, 1.5],
        0.75,
        color,
        [0.0; 4],
        0.0,
    );
}

pub(super) fn draw_widget_kind_icon(
    ctx: &ID2D1DeviceContext,
    d2d_factory: &ID2D1Factory1,
    kind: WidgetKind,
    rect: [f32; 4],
    color: [f32; 4],
) {
    match kind {
        WidgetKind::MediaPlayer => draw_music_icon(ctx, d2d_factory, rect, color),
        WidgetKind::ClockCalendar | WidgetKind::AlarmStopwatch => {
            draw_timer_icon(ctx, d2d_factory, rect, color);
        }
        WidgetKind::SystemMonitor => draw_telemetry_icon(ctx, rect, color),
        WidgetKind::Battery => {
            let bw = rect[2] * 0.78;
            let bh = rect[3] * 0.48;
            let bx = rect[0] + (rect[2] - bw) * 0.5 - 1.0;
            let by = rect[1] + (rect[3] - bh) * 0.5;
            draw_glass_pill(ctx, [bx, by, bw, bh], 2.5, [0.0; 4], color, 1.35);
            draw_glass_pill(
                ctx,
                [bx + bw + 1.0, by + bh * 0.26, 2.0, bh * 0.48],
                0.9,
                color,
                [0.0; 4],
                0.0,
            );
            draw_glass_pill(
                ctx,
                [bx + 2.5, by + 2.5, (bw - 5.0) * 0.68, bh - 5.0],
                1.2,
                color,
                [0.0; 4],
                0.0,
            );
        }
        WidgetKind::TodoNotes => {
            let x0 = rect[0] + rect[2] * 0.22;
            let w = rect[2] * 0.56;
            for row in 0..3 {
                let y = rect[1] + rect[3] * (0.28 + row as f32 * 0.21);
                draw_glass_pill(ctx, [x0, y, 3.0, 3.0], 1.5, color, [0.0; 4], 0.0);
                draw_glass_pill(ctx, [x0 + 5.5, y + 0.5, w - 5.5, 2.0], 1.0, color, [0.0; 4], 0.0);
            }
        }
        WidgetKind::Calculator => {
            // Minimalist calculator bezel: top readout bar + 3x2 keypad dots
            let w = rect[2] * 0.68;
            let h = rect[3] * 0.80;
            let x0 = rect[0] + (rect[2] - w) * 0.5;
            let y0 = rect[1] + (rect[3] - h) * 0.5;
            draw_glass_pill(ctx, [x0, y0, w, h], 3.0, [0.0; 4], color, 1.3);
            draw_glass_pill(
                ctx,
                [x0 + 2.5, y0 + 2.5, w - 5.0, (h * 0.24).max(3.0)],
                1.2,
                color,
                [0.0; 4],
                0.0,
            );
            let cols = 3;
            let rows = 2;
            let dot = 2.4;
            let gx = (w - 5.0 - cols as f32 * dot) / (cols - 1) as f32;
            let gy = (h * 0.44 - rows as f32 * dot) / (rows - 1).max(1) as f32;
            for r in 0..rows {
                for c in 0..cols {
                    let dx = x0 + 2.5 + c as f32 * (dot + gx);
                    let dy = y0 + h * 0.44 + r as f32 * (dot + gy);
                    draw_glass_pill(ctx, [dx, dy, dot, dot], dot * 0.5, color, [0.0; 4], 0.0);
                }
            }
        }
    }
}

pub(super) fn push_clipped_hit(
    hits: &mut Vec<HitZone>,
    rect: [f32; 4],
    btn: HitBtn,
    clip_top: f32,
    clip_bottom: f32,
) {
    let top = rect[1].max(clip_top);
    let bottom = (rect[1] + rect[3]).min(clip_bottom);
    if bottom - top > 1.0 && rect[2] > 1.0 {
        hits.push(HitZone {
            rect: [rect[0], top, rect[2], bottom - top],
            btn,
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_compact_btn(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    hits: &mut Vec<HitZone>,
    rect: [f32; 4],
    label: &str,
    btn: HitBtn,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    accented: bool,
    disabled: bool,
    cursor_dip: Option<[f32; 2]>,
    clip_top: f32,
    clip_bottom: f32,
) {
    let hovered = !disabled && pt_in(cursor_dip, rect);
    let fill = if accented {
        [
            accent[0],
            accent[1],
            accent[2],
            if tokens.dark {
                if hovered { 0.30 } else { 0.22 }
            } else if hovered {
                0.22
            } else {
                0.15
            },
        ]
    } else {
        surface_fill(tokens, if hovered { 0.13 } else { 0.075 })
    };
    let border = if accented {
        [accent[0], accent[1], accent[2], 0.38]
    } else {
        hairline_color(tokens, if hovered { 0.22 } else { 0.14 })
    };
    let mut text_col = if accented {
        tokens.text_primary
    } else {
        tokens.text_secondary
    };
    if disabled {
        text_col[3] *= 0.42;
    }
    draw_glass_pill(ctx, rect, 7.0, fill, border, 0.75);
    draw_text_centered(ctx, dwrite, label, rect, 11.0, 600, text_col);
    if !disabled {
        push_clipped_hit(hits, rect, btn, clip_top, clip_bottom);
    }
}

pub(super) fn browse_for_folder(owner: HWND) -> Option<String> {
    unsafe {
        let bi = BROWSEINFOW {
            hwndOwner: owner,
            lpszTitle: w!("Select Wallpaper Folder for MiniGlass"),
            ulFlags: 0x0041, // BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE
            ..Default::default()
        };
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() {
            return None;
        }
        let mut buf = [0u16; 260];
        let ok = SHGetPathFromIDListW(pidl, &mut buf).as_bool();
        CoTaskMemFree(Some(pidl as *const _));
        if ok {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..len]))
        } else {
            None
        }
    }
}

pub(super) fn pick_export_toml_path(owner: HWND) -> Option<PathBuf> {
    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let res = (|| -> Option<PathBuf> {
            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let filter = [COMDLG_FILTERSPEC {
                pszName: w!("MiniGlass Config (*.toml)"),
                pszSpec: w!("*.toml"),
            }];
            let _ = dialog.SetFileTypes(&filter);
            let _ = dialog.SetFileTypeIndex(1);
            let _ = dialog.SetDefaultExtension(w!("toml"));
            let _ = dialog.SetFileName(w!("miniglass-config.toml"));
            let _ = dialog.SetTitle(w!("Export MiniGlass Configuration"));
            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(opts | FOS_OVERWRITEPROMPT | FOS_PATHMUSTEXIST);
            }
            dialog.Show(owner).ok()?;
            let item: IShellItem = dialog.GetResult().ok()?;
            let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = pwstr.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(pwstr.0 as *const _));
            path
        })();
        if com_ok {
            CoUninitialize();
        }
        res
    }
}

pub(super) fn pick_import_toml_path(owner: HWND) -> Option<PathBuf> {
    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let res = (|| -> Option<PathBuf> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let filter = [COMDLG_FILTERSPEC {
                pszName: w!("MiniGlass Config (*.toml)"),
                pszSpec: w!("*.toml"),
            }];
            let _ = dialog.SetFileTypes(&filter);
            let _ = dialog.SetFileTypeIndex(1);
            let _ = dialog.SetDefaultExtension(w!("toml"));
            let _ = dialog.SetTitle(w!("Import MiniGlass Configuration"));
            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(opts | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST);
            }
            dialog.Show(owner).ok()?;
            let item: IShellItem = dialog.GetResult().ok()?;
            let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = pwstr.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(pwstr.0 as *const _));
            path
        })();
        if com_ok {
            CoUninitialize();
        }
        res
    }
}

pub(super) fn pick_export_diagnostics_zip_path(owner: HWND) -> Option<PathBuf> {
    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let res = (|| -> Option<PathBuf> {
            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let filter = [COMDLG_FILTERSPEC {
                pszName: w!("MiniGlass Diagnostics (*.zip)"),
                pszSpec: w!("*.zip"),
            }];
            let _ = dialog.SetFileTypes(&filter);
            let _ = dialog.SetFileTypeIndex(1);
            let _ = dialog.SetDefaultExtension(w!("zip"));
            let _ = dialog.SetFileName(w!("miniglass-diagnostics.zip"));
            let _ = dialog.SetTitle(w!("Export MiniGlass Diagnostics"));
            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(opts | FOS_OVERWRITEPROMPT | FOS_PATHMUSTEXIST);
            }
            dialog.Show(owner).ok()?;
            let item: IShellItem = dialog.GetResult().ok()?;
            let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = pwstr.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(pwstr.0 as *const _));
            path
        })();
        if com_ok {
            CoUninitialize();
        }
        res
    }
}

pub(super) fn pick_video_file_path(owner: HWND) -> Option<PathBuf> {
    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let res = (|| -> Option<PathBuf> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let filter = [COMDLG_FILTERSPEC {
                pszName: w!("Video Files (*.mp4, *.webm)"),
                pszSpec: w!("*.mp4;*.webm"),
            }];
            let _ = dialog.SetFileTypes(&filter);
            let _ = dialog.SetFileTypeIndex(1);
            let _ = dialog.SetTitle(w!("Select Video Wallpaper"));
            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(opts | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST);
            }
            dialog.Show(owner).ok()?;
            let item: IShellItem = dialog.GetResult().ok()?;
            let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = pwstr.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(pwstr.0 as *const _));
            path
        })();
        if com_ok {
            CoUninitialize();
        }
        res
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_search_bar(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    d2d_factory: &ID2D1Factory1,
    hits: &mut Vec<HitZone>,
    rect: [f32; 4],
    query: &str,
    focused: bool,
    lang: Language,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    cursor_dip: Option<[f32; 2]>,
) {
    let hovered = pt_in(cursor_dip, rect);
    let fill = if focused {
        surface_fill(tokens, if tokens.dark { 0.14 } else { 0.12 })
    } else if hovered {
        surface_fill(tokens, 0.10)
    } else {
        surface_fill(tokens, 0.07)
    };
    let border = if focused {
        [accent[0], accent[1], accent[2], 0.65]
    } else {
        hairline_color(tokens, if hovered { 0.24 } else { 0.14 })
    };
    draw_glass_pill(ctx, rect, 10.0, fill, border, if focused { 1.15 } else { 0.75 });

    let icon_col = if focused { accent } else { tokens.text_secondary };
    draw_search_icon(
        ctx,
        d2d_factory,
        [rect[0] + 9.0, rect[1] + 6.0, 18.0, 18.0],
        icon_col,
    );

    let has_text = !query.is_empty();
    let clear_reserve = if has_text { 32.0 } else { 62.0 };
    let text_rect = [
        rect[0] + 32.0,
        rect[1] + 6.5,
        (rect[2] - 38.0 - clear_reserve).max(40.0),
        18.0,
    ];
    let display = if has_text {
        if focused {
            format!("{query}|")
        } else {
            query.to_string()
        }
    } else if focused {
        "|".to_string()
    } else {
        format!("{}...", tr(lang, "common.search"))
    };
    let text_col = if has_text || focused {
        tokens.text_primary
    } else {
        tokens.text_secondary
    };
    draw_text(ctx, dwrite, &display, text_rect, 12.2, 500, text_col, false, true);

    hits.push(HitZone {
        rect,
        btn: HitBtn::FocusSearch,
    });

    if has_text {
        let clr_r = [rect[0] + rect[2] - 26.0, rect[1] + 5.0, 20.0, 20.0];
        let clr_hov = pt_in(cursor_dip, clr_r);
        draw_glass_pill(
            ctx,
            clr_r,
            6.0,
            surface_fill(tokens, if clr_hov { 0.18 } else { 0.08 }),
            [0.0; 4],
            0.0,
        );
        draw_text_centered(ctx, dwrite, "x", clr_r, 11.0, 600, tokens.text_primary);
        hits.push(HitZone {
            rect: clr_r,
            btn: HitBtn::ClearSearch,
        });
    } else {
        let hint_r = [rect[0] + rect[2] - 58.0, rect[1] + 5.0, 50.0, 20.0];
        draw_glass_pill(
            ctx,
            hint_r,
            6.0,
            surface_fill(tokens, 0.07),
            hairline_color(tokens, 0.12),
            0.6,
        );
        draw_text_centered(ctx, dwrite, "Ctrl+F", hint_r, 9.8, 600, tokens.text_secondary);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_search_dropdown(
    ctx: &ID2D1DeviceContext,
    dwrite: &IDWriteFactory,
    hits: &mut Vec<HitZone>,
    anchor_rect: [f32; 4],
    query: &str,
    selected_idx: usize,
    lang: Language,
    tokens: &ThemeTokens,
    accent: [f32; 4],
    cursor_dip: Option<[f32; 2]>,
) {
    if query.trim().is_empty() {
        return;
    }
    let results = filter_search_entries(query);
    let max_visible = results.len().min(7);
    let row_h = 44.0;
    let drop_y = anchor_rect[1] + anchor_rect[3] + 6.0;
    let drop_w = anchor_rect[2];
    let drop_h = if max_visible == 0 {
        44.0
    } else {
        max_visible as f32 * row_h + 8.0
    };
    let drop_rect = [anchor_rect[0], drop_y, drop_w, drop_h];

    let panel_fill = if tokens.oled_pure {
        [0.03, 0.03, 0.04, 0.97]
    } else if tokens.dark {
        [
            (tokens.tint[0] * 0.65).clamp(0.05, 0.18),
            (tokens.tint[1] * 0.65).clamp(0.06, 0.20),
            (tokens.tint[2] * 0.65).clamp(0.08, 0.24),
            0.96,
        ]
    } else {
        [0.95, 0.97, 1.0, 0.96]
    };
    draw_glass_pill(
        ctx,
        drop_rect,
        12.0,
        panel_fill,
        [accent[0], accent[1], accent[2], 0.34],
        1.0,
    );

    if max_visible == 0 {
        draw_text(
            ctx,
            dwrite,
            tr(lang, "launcher.no_results"),
            [drop_rect[0] + 14.0, drop_rect[1] + 13.0, drop_w - 28.0, 18.0],
            12.2,
            500,
            tokens.text_secondary,
            false,
            true,
        );
        return;
    }

    let sel_clamped = selected_idx.min(max_visible - 1);
    let divider = hairline_color(tokens, 0.09);
    for (idx, entry) in results.iter().take(max_visible).enumerate() {
        let ry = drop_y + 4.0 + idx as f32 * row_h;
        let r = [anchor_rect[0] + 4.0, ry, drop_w - 8.0, row_h];
        let hovered = pt_in(cursor_dip, r);
        let active = idx == sel_clamped || hovered;
        if active {
            draw_glass_pill(
                ctx,
                [r[0] + 2.0, r[1] + 2.0, r[2] - 4.0, r[3] - 4.0],
                8.0,
                [
                    accent[0],
                    accent[1],
                    accent[2],
                    if tokens.dark { 0.22 } else { 0.16 },
                ],
                [accent[0], accent[1], accent[2], 0.34],
                0.75,
            );
        }

        let badge_lbl = entry.tab.localized_short_name(lang);
        let badge_w = (badge_lbl.chars().count() as f32 * 6.5 + 18.0).clamp(58.0, 128.0);
        let badge_r = [r[0] + r[2] - badge_w - 10.0, r[1] + 11.0, badge_w, 22.0];
        draw_glass_pill(
            ctx,
            badge_r,
            6.0,
            surface_fill(tokens, 0.10),
            hairline_color(tokens, 0.14),
            0.65,
        );
        draw_text_centered(
            ctx,
            dwrite,
            badge_lbl,
            badge_r,
            10.2,
            600,
            if active { tokens.text_primary } else { tokens.text_secondary },
        );

        let text_w = (r[2] - badge_w - 30.0).max(80.0);
        draw_text(
            ctx,
            dwrite,
            entry.title,
            [r[0] + 12.0, r[1] + 6.0, text_w, 17.0],
            12.4,
            600,
            tokens.text_primary,
            false,
            true,
        );
        draw_text(
            ctx,
            dwrite,
            entry.subtitle,
            [r[0] + 12.0, r[1] + 23.0, text_w, 15.0],
            10.4,
            400,
            tokens.text_secondary,
            false,
            true,
        );

        if idx + 1 < max_visible {
            draw_hairline_h(ctx, r[0] + 10.0, ry + row_h, r[2] - 20.0, divider);
        }

        hits.push(HitZone {
            rect: r,
            btn: HitBtn::SelectSearchResult {
                tab: entry.tab,
                title: entry.title,
            },
        });
    }
}
