//! Tiling layouts: zone math plus a helper that snaps a top level window into a zone.
//!
//! Zones are computed inside the monitor work area (so the taskbar or dock reservations are
//! respected) in physical pixels, which is what a Per-Monitor DPI V2 process works with.

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, IsIconic, IsWindow, IsZoomed, SetWindowPos, ShowWindow, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_RESTORE,
};

use crate::monitors::MonitorInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TilingLayout {
    /// Two side by side panes (top and bottom panes on portrait monitors).
    #[default]
    Halves,
    /// Three equal columns, meant for ultrawide monitors.
    Thirds,
    /// Two by two grid.
    Quadrants,
    /// Two stacked panes (left and right panes on portrait monitors).
    VerticalSplit,
}

impl TilingLayout {
    pub const ALL: [TilingLayout; 4] = [
        TilingLayout::Halves,
        TilingLayout::Thirds,
        TilingLayout::Quadrants,
        TilingLayout::VerticalSplit,
    ];

    /// Number of columns and rows for the layout on a landscape monitor.
    fn grid(self, portrait: bool) -> (usize, usize) {
        match self {
            TilingLayout::Halves => {
                if portrait {
                    (1, 2)
                } else {
                    (2, 1)
                }
            }
            TilingLayout::Thirds => {
                if portrait {
                    (1, 3)
                } else {
                    (3, 1)
                }
            }
            TilingLayout::Quadrants => (2, 2),
            TilingLayout::VerticalSplit => {
                if portrait {
                    (2, 1)
                } else {
                    (1, 2)
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TilingZone {
    pub id: usize,
    pub label: String,
    pub rect_px: RECT,
}

impl TilingZone {
    pub fn contains_point(&self, x: i32, y: i32) -> bool {
        x >= self.rect_px.left
            && x < self.rect_px.right
            && y >= self.rect_px.top
            && y < self.rect_px.bottom
    }
}

/// Splits `total` pixels into `n` spans separated by `gap`, returning `(start_offset, len)` pairs.
fn split_span(total: i32, n: usize, gap: i32) -> Vec<(i32, i32)> {
    let n = n.max(1) as i32;
    let usable = (total - gap * (n - 1)).max(n);
    let base = usable / n;
    let mut extra = usable % n;
    let mut out = Vec::with_capacity(n as usize);
    let mut pos = 0;
    for _ in 0..n {
        let mut len = base;
        if extra > 0 {
            len += 1;
            extra -= 1;
        }
        out.push((pos, len));
        pos += len + gap;
    }
    out
}

fn zone_label(layout: TilingLayout, col: usize, row: usize, cols: usize, rows: usize) -> String {
    match (cols, rows) {
        (2, 1) => ["Left", "Right"][col].to_string(),
        (1, 2) => ["Top", "Bottom"][row].to_string(),
        (3, 1) => ["Left", "Center", "Right"][col].to_string(),
        (1, 3) => ["Top", "Middle", "Bottom"][row].to_string(),
        (2, 2) => [
            ["Top left", "Top right"],
            ["Bottom left", "Bottom right"],
        ][row][col]
            .to_string(),
        _ => format!("{layout:?} {}", row * cols + col + 1),
    }
}

/// Computes the zones of `layout` inside the work area of `monitor`.
///
/// `gap_px` is applied both around the work area and between neighbouring zones.
pub fn compute_tiling_zones(
    monitor: &MonitorInfo,
    layout: TilingLayout,
    gap_px: i32,
) -> Vec<TilingZone> {
    let gap = gap_px.max(0);
    let (wx, wy, ww, wh) = if monitor.work_width > 0 && monitor.work_height > 0 {
        (
            monitor.work_x,
            monitor.work_y,
            monitor.work_width,
            monitor.work_height,
        )
    } else {
        (monitor.x, monitor.y, monitor.width, monitor.height)
    };
    let origin_x = wx + gap;
    let origin_y = wy + gap;
    let inner_w = (ww - gap * 2).max(1);
    let inner_h = (wh - gap * 2).max(1);

    let portrait = monitor.is_portrait || monitor.height > monitor.width;
    let (cols, rows) = layout.grid(portrait);
    let col_spans = split_span(inner_w, cols, gap);
    let row_spans = split_span(inner_h, rows, gap);

    let mut zones = Vec::with_capacity(cols * rows);
    for (row, &(ry, rh)) in row_spans.iter().enumerate() {
        for (col, &(cx, cw)) in col_spans.iter().enumerate() {
            zones.push(TilingZone {
                id: row * cols + col,
                label: zone_label(layout, col, row, cols, rows),
                rect_px: RECT {
                    left: origin_x + cx,
                    top: origin_y + ry,
                    right: origin_x + cx + cw,
                    bottom: origin_y + ry + rh,
                },
            });
        }
    }
    zones
}

/// Returns the zone under the given screen point, if any.
pub fn zone_at_point(zones: &[TilingZone], x: i32, y: i32) -> Option<&TilingZone> {
    zones.iter().find(|z| z.contains_point(x, y))
}

/// Expands `target` so that the *visible* frame (`frame`) of a window ends up exactly on it.
///
/// Windows 10 and 11 add invisible resize borders, so `GetWindowRect` (`window`) is slightly
/// larger than the visible frame reported by `DWMWA_EXTENDED_FRAME_BOUNDS`.
pub fn compensate_frame_bounds(target: RECT, window: RECT, frame: RECT) -> RECT {
    RECT {
        left: target.left - (frame.left - window.left),
        top: target.top - (frame.top - window.top),
        right: target.right + (window.right - frame.right),
        bottom: target.bottom + (window.bottom - frame.bottom),
    }
}

/// Moves and resizes `hwnd` so its visible frame fills `target_rect` (physical pixels).
///
/// Maximized and minimized windows are restored first. Returns `false` when the handle is not a
/// valid window or Windows refuses to move it (for example an elevated window).
pub fn snap_window_to_rect(hwnd: HWND, target_rect: RECT) -> bool {
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return false;
        }
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let mut window = RECT::default();
        if GetWindowRect(hwnd, &mut window).is_err() {
            return false;
        }
        let mut frame = RECT::default();
        let have_frame = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut frame as *mut RECT as *mut std::ffi::c_void,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok();
        let adjusted = if have_frame {
            compensate_frame_bounds(target_rect, window, frame)
        } else {
            target_rect
        };
        SetWindowPos(
            hwnd,
            None,
            adjusted.left,
            adjusted.top,
            (adjusted.right - adjusted.left).max(1),
            (adjusted.bottom - adjusted.top).max(1),
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(w: i32, h: i32) -> MonitorInfo {
        MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: w,
            height: h,
            work_x: 0,
            work_y: 0,
            work_width: w,
            work_height: h,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: h > w,
            hmonitor_raw: 0,
        }
    }

    #[test]
    fn halves_split_the_work_area() {
        let zones = compute_tiling_zones(&monitor(1920, 1080), TilingLayout::Halves, 0);
        assert_eq!(zones.len(), 2);
        assert_eq!(zones[0].rect_px, RECT { left: 0, top: 0, right: 960, bottom: 1080 });
        assert_eq!(zones[1].rect_px, RECT { left: 960, top: 0, right: 1920, bottom: 1080 });
        assert_eq!(zones[0].label, "Left");
    }

    #[test]
    fn gap_is_applied_outside_and_between() {
        let zones = compute_tiling_zones(&monitor(1000, 600), TilingLayout::Halves, 10);
        assert_eq!(zones[0].rect_px, RECT { left: 10, top: 10, right: 495, bottom: 590 });
        assert_eq!(zones[1].rect_px, RECT { left: 505, top: 10, right: 990, bottom: 590 });
    }

    #[test]
    fn thirds_cover_ultrawide_without_losing_pixels() {
        let zones = compute_tiling_zones(&monitor(3440, 1440), TilingLayout::Thirds, 0);
        assert_eq!(zones.len(), 3);
        let total: i32 = zones.iter().map(|z| z.rect_px.right - z.rect_px.left).sum();
        assert_eq!(total, 3440);
        assert_eq!(zones[0].rect_px.right, zones[1].rect_px.left);
        assert_eq!(zones[2].rect_px.right, 3440);
    }

    #[test]
    fn quadrants_have_four_zones_with_unique_ids() {
        let zones = compute_tiling_zones(&monitor(1920, 1080), TilingLayout::Quadrants, 8);
        assert_eq!(zones.len(), 4);
        let ids: Vec<usize> = zones.iter().map(|z| z.id).collect();
        assert_eq!(ids, vec![0, 1, 2, 3]);
        assert_eq!(zones[3].label, "Bottom right");
        for z in &zones {
            assert!(z.rect_px.right > z.rect_px.left && z.rect_px.bottom > z.rect_px.top);
        }
    }

    #[test]
    fn vertical_split_stacks_two_panes() {
        let zones = compute_tiling_zones(&monitor(1920, 1080), TilingLayout::VerticalSplit, 0);
        assert_eq!(zones.len(), 2);
        assert_eq!(zones[0].rect_px.bottom, zones[1].rect_px.top);
        assert_eq!(zones[0].label, "Top");
    }

    #[test]
    fn portrait_monitor_swaps_axes_for_halves() {
        let zones = compute_tiling_zones(&monitor(1080, 1920), TilingLayout::Halves, 0);
        assert_eq!(zones[0].label, "Top");
        assert_eq!(zones[1].rect_px.bottom, 1920);
    }

    #[test]
    fn respects_work_area_offset() {
        let mut m = monitor(1920, 1080);
        m.work_y = 48;
        m.work_height = 1032;
        let zones = compute_tiling_zones(&m, TilingLayout::Halves, 0);
        assert_eq!(zones[0].rect_px.top, 48);
        assert_eq!(zones[0].rect_px.bottom, 1080);
    }

    #[test]
    fn hit_testing_finds_zone() {
        let zones = compute_tiling_zones(&monitor(1920, 1080), TilingLayout::Halves, 0);
        assert_eq!(zone_at_point(&zones, 100, 100).map(|z| z.id), Some(0));
        assert_eq!(zone_at_point(&zones, 1500, 100).map(|z| z.id), Some(1));
        assert!(zone_at_point(&zones, 5000, 100).is_none());
    }

    #[test]
    fn frame_compensation_grows_the_window_rect() {
        let window = RECT { left: 92, top: 100, right: 908, bottom: 708 };
        let frame = RECT { left: 100, top: 100, right: 900, bottom: 700 };
        let target = RECT { left: 0, top: 0, right: 960, bottom: 1080 };
        let adjusted = compensate_frame_bounds(target, window, frame);
        assert_eq!(adjusted, RECT { left: -8, top: 0, right: 968, bottom: 1088 });
    }

    #[test]
    fn snapping_an_invalid_window_fails_gracefully() {
        let target = RECT { left: 0, top: 0, right: 100, bottom: 100 };
        assert!(!snap_window_to_rect(HWND::default(), target));
    }
}
