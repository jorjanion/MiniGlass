use miniglass_core::i18n::tr;
use miniglass_render::{
    draw_glass_pill, draw_hairline_h, draw_text, draw_text_centered, hairline_color, surface_fill,
};

use super::{draw_popup_header, PopupDrawState, PopupRenderContext};

pub(super) fn draw_system_popup(s: &mut PopupDrawState<'_>, input: &PopupRenderContext<'_>) {
    let lang = input.cfg.language;
    let (px, py, pw, ph) =
        draw_popup_header(s, input.tokens, tr(lang, "widgets.system_monitor"), None);
    let hw = input.hw;
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    let card_w = (pw - 10.0) * 0.5;
    let card_h = 64.0;
    let cards = [
        (
            "CPU",
            format!("{:.0}%", hw.cpu_percent),
            "Processor Load".into(),
            (hw.cpu_percent / 100.0).clamp(0.0, 1.0),
            accent,
        ),
        (
            "RAM",
            format!("{:.0}%", hw.ram_percent),
            format!("{:.1} / {:.0} GB", hw.ram_used_gb, hw.ram_total_gb),
            (hw.ram_percent / 100.0).clamp(0.0, 1.0),
            [0.35, 0.85, 0.65, 0.95],
        ),
        (
            "GPU",
            hw.gpu_percent
                .map(|g| format!("{g:.0}%"))
                .or_else(|| hw.gpu_name.as_ref().map(|_| "OFF".to_string()))
                .or_else(|| hw.gpu_temp_c.map(|t| format!("{t}°C")))
                .unwrap_or_else(|| "--".into()),
            match (hw.gpu_temp_c, hw.gpu_vram_used_gb, hw.gpu_vram_total_gb) {
                (Some(t), Some(u), Some(tot)) => format!("{t}°C · {u:.1}/{tot:.0} GB"),
                (Some(t), _, _) => format!("{t}°C"),
                (None, Some(u), Some(tot)) => format!("{u:.1}/{tot:.0} GB VRAM"),
                _ => hw.gpu_name.clone().unwrap_or_else(|| "Unavailable".into()),
            },
            (hw.gpu_percent.unwrap_or(0.0) / 100.0).clamp(0.0, 1.0),
            [0.95, 0.65, 0.25, 0.95],
        ),
        (
            "I/O & NET",
            format!("{:.0}%", hw.disk_percent),
            if hw.net_kb_per_sec >= 1024.0 {
                format!("{:.1} MB/s net", hw.net_kb_per_sec / 1024.0)
            } else {
                format!("{:.0} KB/s net", hw.net_kb_per_sec)
            },
            (hw.disk_percent / 100.0).clamp(0.0, 1.0),
            [0.64, 0.60, 0.98, 0.95],
        ),
    ];

    for (i, (label, big, sub, frac, col)) in cards.iter().enumerate() {
        let cx = px + (i % 2) as f32 * (card_w + 10.0);
        let cy = py + (i / 2) as f32 * (card_h + 10.0);
        draw_glass_pill(s.ctx, [cx, cy, card_w, card_h], 12.0, soft, line, 0.75);
        draw_text(
            s.ctx,
            s.dwrite,
            label,
            [cx + 10.0, cy + 8.0, 72.0, 14.0],
            9.8,
            600,
            sec,
            false,
            false,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            big,
            [cx + card_w - 64.0, cy + 6.0, 54.0, 20.0],
            14.2,
            700,
            pri,
            true,
            false,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            sub,
            [cx + 10.0, cy + 28.0, card_w - 20.0, 15.0],
            10.2,
            500,
            sec,
            false,
            true,
        );
        let bx = cx + 10.0;
        let bw = card_w - 20.0;
        draw_glass_pill(
            s.ctx,
            [bx, cy + card_h - 11.0, bw, 4.0],
            2.0,
            surface_fill(input.tokens, 0.14),
            [0.0; 4],
            0.0,
        );
        if *frac > 0.01 {
            draw_glass_pill(
                s.ctx,
                [bx, cy + card_h - 11.0, (bw * frac).max(4.0), 4.0],
                2.0,
                *col,
                [0.0; 4],
                0.0,
            );
        }
    }

    // Storage drives card
    let drv_y = py + (card_h + 10.0) * 2.0 + 2.0;
    let drv_h = (py + ph - drv_y).max(90.0);
    draw_glass_pill(s.ctx, [px, drv_y, pw, drv_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        &format!("Storage Drives ({})", hw.disks.len()),
        [px + 12.0, drv_y + 8.0, pw - 24.0, 15.0],
        10.4,
        600,
        sec,
        false,
        false,
    );
    draw_hairline_h(s.ctx, px + 12.0, drv_y + 27.0, pw - 24.0, line);

    let list_y = drv_y + 33.0;
    let list_h = (drv_h - 40.0).max(40.0);
    let row_h = 46.0;
    let total_h = hw.disks.len() as f32 * row_h;
    *s.max_scroll_y = (total_h - list_h).max(0.0);
    *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

    if hw.disks.is_empty() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "No local fixed disks found",
            [px + 12.0, list_y, pw - 24.0, list_h],
            11.0,
            500,
            sec,
        );
        return;
    }

    for (i, d) in hw.disks.iter().enumerate() {
        let ry = list_y + i as f32 * row_h - *s.scroll_y;
        if ry + row_h < list_y || ry > list_y + list_h - 14.0 {
            continue;
        }
        let title = if d.label.trim().is_empty() {
            format!("Local Disk ({})", d.mount)
        } else {
            format!("{} ({})", d.label, d.mount)
        };
        draw_text(
            s.ctx,
            s.dwrite,
            &title,
            [px + 12.0, ry + 2.0, pw - 116.0, 16.0],
            11.4,
            600,
            pri,
            false,
            true,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            &format!("{:.0}%", d.used_percent),
            [px + pw - 64.0, ry + 2.0, 52.0, 16.0],
            11.0,
            600,
            pri,
            true,
            false,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            &format!(
                "{:.0} / {:.0} GB ({:.0} GB free)",
                d.used_gb, d.total_gb, d.free_gb
            ),
            [px + 12.0, ry + 18.0, pw - 24.0, 14.0],
            9.8,
            400,
            sec,
            false,
            true,
        );
        let bar_col = if d.used_percent >= 92.0 {
            [0.98, 0.38, 0.42, 0.96]
        } else if d.used_percent >= 80.0 {
            [0.98, 0.72, 0.25, 0.96]
        } else {
            accent
        };
        let bx = px + 12.0;
        let bw = pw - 24.0;
        draw_glass_pill(
            s.ctx,
            [bx, ry + 36.0, bw, 4.5],
            2.25,
            surface_fill(input.tokens, 0.14),
            [0.0; 4],
            0.0,
        );
        let frac = (d.used_percent / 100.0).clamp(0.0, 1.0);
        if frac > 0.01 {
            draw_glass_pill(
                s.ctx,
                [bx, ry + 36.0, (bw * frac).max(4.5), 4.5],
                2.25,
                bar_col,
                [0.0; 4],
                0.0,
            );
        }
    }
}
