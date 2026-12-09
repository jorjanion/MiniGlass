use miniglass_core::{DockMonitorConfig, DockPosition, MonitorInfo};
use windows::Win32::Foundation::RECT;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DockRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Parabolic macOS-style icon hover magnification factor.
pub fn hover_magnification_factor(distance_dip: f32, influence_radius: f32, max_scale: f32) -> f32 {
    if influence_radius <= 1.0 || max_scale <= 1.0 {
        return 1.0;
    }
    let norm = (distance_dip.abs() / influence_radius).clamp(0.0, 1.0);
    let curve = (1.0 - norm * norm).powi(2);
    1.0 + (max_scale - 1.0) * curve
}

pub fn compute_dock_rect(
    monitor: &MonitorInfo,
    cfg: &DockMonitorConfig,
    content_length_dip: f32,
    dock_thickness_dip: f32,
    hide_progress: f32, // 0.0 = shown, 1.0 = auto-hidden offscreen
) -> DockRect {
    let scale = cfg.scale.clamp(0.65, 1.8) * monitor.scale_factor;
    let margin_px = (cfg.edge_margin as f32 * monitor.scale_factor).round() as i32;

    let len_px = ((content_length_dip * scale).round() as i32)
        .min(match cfg.position {
            DockPosition::Bottom | DockPosition::Top => (monitor.width - margin_px * 2).max(200),
            DockPosition::Left | DockPosition::Right => (monitor.height - margin_px * 2).max(200),
        });
    let thick_px = (dock_thickness_dip * scale).round() as i32;
    let slide_px = ((thick_px + margin_px + 8) as f32 * hide_progress.clamp(0.0, 1.0)).round() as i32;

    match cfg.position {
        DockPosition::Bottom => DockRect {
            x: monitor.x + (monitor.width - len_px) / 2,
            y: monitor.y + monitor.height - thick_px - margin_px + slide_px,
            width: len_px,
            height: thick_px,
        },
        DockPosition::Top => DockRect {
            x: monitor.x + (monitor.width - len_px) / 2,
            y: monitor.y + margin_px - slide_px,
            width: len_px,
            height: thick_px,
        },
        DockPosition::Left => DockRect {
            x: monitor.x + margin_px - slide_px,
            y: monitor.y + (monitor.height - len_px) / 2,
            width: thick_px,
            height: len_px,
        },
        DockPosition::Right => DockRect {
            x: monitor.x + monitor.width - thick_px - margin_px + slide_px,
            y: monitor.y + (monitor.height - len_px) / 2,
            width: thick_px,
            height: len_px,
        },
    }
}

pub fn compute_dock_reserve_px(
    monitor: &MonitorInfo,
    cfg: &DockMonitorConfig,
    dock_thickness_dip: f32,
) -> i32 {
    let scale = cfg.scale.clamp(0.65, 1.8) * monitor.scale_factor;
    (dock_thickness_dip * scale).round() as i32
        + (cfg.edge_margin as f32 * monitor.scale_factor).round() as i32 * 2
}

pub fn compute_reserved_work_area(
    monitor: &MonitorInfo,
    cfg: &DockMonitorConfig,
    dock_thickness_dip: f32,
) -> RECT {
    let reserve_px = compute_dock_reserve_px(monitor, cfg, dock_thickness_dip);

    match cfg.position {
        DockPosition::Bottom => RECT {
            left: monitor.x,
            top: monitor.y,
            right: monitor.x + monitor.width,
            bottom: monitor.y + monitor.height - reserve_px,
        },
        DockPosition::Top => RECT {
            left: monitor.x,
            top: monitor.y + reserve_px,
            right: monitor.x + monitor.width,
            bottom: monitor.y + monitor.height,
        },
        DockPosition::Left => RECT {
            left: monitor.x + reserve_px,
            top: monitor.y,
            right: monitor.x + monitor.width,
            bottom: monitor.y + monitor.height,
        },
        DockPosition::Right => RECT {
            left: monitor.x,
            top: monitor.y,
            right: monitor.x + monitor.width - reserve_px,
            bottom: monitor.y + monitor.height,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnification_peaks_at_zero_distance() {
        let peak = hover_magnification_factor(0.0, 90.0, 1.4);
        let edge = hover_magnification_factor(90.0, 90.0, 1.4);
        let mid = hover_magnification_factor(45.0, 90.0, 1.4);
        assert!((peak - 1.4).abs() < 1e-5);
        assert!((edge - 1.0).abs() < 1e-5);
        assert!(mid > 1.0 && mid < peak);
    }

    #[test]
    fn dock_centered_bottom_and_work_area_consistent() {
        let mon = MonitorInfo {
            id: "DISPLAY1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            work_x: 0,
            work_y: 0,
            work_width: 2560,
            work_height: 1440,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 180,
            is_portrait: false,
            hmonitor_raw: 0,
        };
        let cfg = DockMonitorConfig::default();
        let rect = compute_dock_rect(&mon, &cfg, 700.0, 72.0, 0.0);
        assert_eq!(rect.x, (2560 - 700) / 2);
        assert_eq!(rect.y, 1440 - 72 - cfg.edge_margin);
        let work = compute_reserved_work_area(&mon, &cfg, 72.0);
        assert!(work.bottom < rect.y);
    }
}
