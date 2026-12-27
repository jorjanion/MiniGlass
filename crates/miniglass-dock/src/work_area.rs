use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::RECT;

use miniglass_core::{
    appbar_edge_for_position, current_work_area_for_monitor, sync_reserved_appbars_async,
    AppBarReservation, DockMonitorConfig, DockPosition, DockVisibilityMode, MiniGlassConfig,
    MonitorInfo,
};

use crate::layout::{compute_dock_reserve_px, compute_reserved_work_area};
use crate::{capsule_thick_dip, compact_capsule_thick_dip, rect_to_arr};

pub(crate) fn work_area_cfg_and_thick(
    mcfg: &DockMonitorConfig,
    is_vertical: bool,
) -> (DockMonitorConfig, f32) {
    if mcfg.adaptive_compact_bar && matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea) {
        let mut compact_cfg = mcfg.clone();
        compact_cfg.edge_margin = 0;
        (compact_cfg, compact_capsule_thick_dip(is_vertical))
    } else {
        (mcfg.clone(), capsule_thick_dip(is_vertical))
    }
}

pub(crate) fn compute_desired_work_area(
    monitor: &MonitorInfo,
    cfg: &MiniGlassConfig,
    mcfg: &DockMonitorConfig,
) -> Option<RECT> {
    let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
    if cfg.dock.enabled
        && mcfg.enabled
        && matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea)
    {
        let (wa_cfg, wa_thick) = work_area_cfg_and_thick(mcfg, is_vertical);
        Some(compute_reserved_work_area(monitor, &wa_cfg, wa_thick))
    } else if cfg.taskbar.hide_native {
        Some(RECT {
            left: monitor.x,
            top: monitor.y,
            right: monitor.x + monitor.width,
            bottom: monitor.y + monitor.height,
        })
    } else {
        None
    }
}

/// Tracks per-monitor AppBar reservations and cooldown/backoff state to prevent
/// thrashing when Explorer or another shell event reverts `rcWork`.
#[derive(Default)]
pub(crate) struct WorkAreaTracker {
    pub(crate) last_work_area_applied_at: HashMap<String, (Instant, [i32; 4], u8)>,
    pub(crate) last_reservations: Vec<AppBarReservation>,
    pub(crate) any_work_reserved: bool,
}

impl WorkAreaTracker {
    pub(crate) fn reset_backoff(&mut self) {
        self.last_work_area_applied_at.clear();
    }

    pub(crate) fn collect_updates(
        &mut self,
        cfg: &MiniGlassConfig,
        monitors: &[MonitorInfo],
        now: Instant,
    ) -> (Vec<AppBarReservation>, Vec<RECT>, bool) {
        const REAPPLY_COOLDOWN: Duration = Duration::from_millis(1200);
        const MAX_CONSECUTIVE_REAPPLIES: u8 = 3;
        const BACKOFF_COOLDOWN: Duration = Duration::from_secs(30);
        self.last_work_area_applied_at
            .retain(|id, _| monitors.iter().any(|m| &m.id == id));

        let mut reservations = Vec::new();
        let mut fallback_rects = Vec::new();
        let mut any_changed = false;
        let mut any_reserved_now = false;
        for m in monitors {
            let mcfg = cfg.dock.config_for_monitor(&m.id);
            let is_reserved = cfg.dock.enabled
                && mcfg.enabled
                && matches!(mcfg.visibility, DockVisibilityMode::ReserveWorkArea);
            if is_reserved {
                any_reserved_now = true;
                let is_vertical = matches!(mcfg.position, DockPosition::Left | DockPosition::Right);
                let (wa_cfg, thick) = work_area_cfg_and_thick(&mcfg, is_vertical);
                let reserve_px = compute_dock_reserve_px(m, &wa_cfg, thick);
                let work_rect = compute_reserved_work_area(m, &wa_cfg, thick);
                reservations.push(AppBarReservation {
                    monitor_id: m.id.clone(),
                    edge: appbar_edge_for_position(mcfg.position),
                    monitor_rect: RECT {
                        left: m.x,
                        top: m.y,
                        right: m.x + m.width,
                        bottom: m.y + m.height,
                    },
                    reserve_px,
                    work_rect,
                });
            }

            if let Some(desired) = compute_desired_work_area(m, cfg, &mcfg) {
                let desired_arr = rect_to_arr(desired);
                let current_arr = rect_to_arr(current_work_area_for_monitor(m));
                if current_arr != desired_arr {
                    let next_attempts = match self.last_work_area_applied_at.get(&m.id) {
                        Some((last_at, last_rect, attempts)) => {
                            if *last_rect != desired_arr {
                                Some(1)
                            } else {
                                let elapsed = now.saturating_duration_since(*last_at);
                                if *attempts < MAX_CONSECUTIVE_REAPPLIES {
                                    (elapsed >= REAPPLY_COOLDOWN)
                                        .then_some(attempts.saturating_add(1))
                                } else {
                                    (elapsed >= BACKOFF_COOLDOWN).then_some(*attempts)
                                }
                            }
                        }
                        None => Some(1),
                    };
                    if let Some(attempts) = next_attempts {
                        any_changed = true;
                        if !is_reserved {
                            fallback_rects.push(desired);
                        }
                        self.last_work_area_applied_at
                            .insert(m.id.clone(), (now, desired_arr, attempts));
                    }
                } else {
                    self.last_work_area_applied_at
                        .insert(m.id.clone(), (now, desired_arr, 0));
                }
            } else {
                self.last_work_area_applied_at.remove(&m.id);
            }
        }
        let had_reserved = self.any_work_reserved;
        self.any_work_reserved = any_reserved_now;
        if had_reserved && !any_reserved_now {
            any_changed = true;
        }
        if reservations != self.last_reservations {
            self.last_reservations = reservations.clone();
            any_changed = true;
        }
        (reservations, fallback_rects, any_changed)
    }

    pub(crate) fn reconcile(&mut self, cfg: &MiniGlassConfig, monitors: &[MonitorInfo]) -> bool {
        if monitors.is_empty() {
            return false;
        }
        let (reservations, fallback_rects, changed) =
            self.collect_updates(cfg, monitors, Instant::now());
        if !changed {
            return false;
        }
        sync_reserved_appbars_async(reservations, fallback_rects, cfg.taskbar.hide_native);
        true
    }
}
