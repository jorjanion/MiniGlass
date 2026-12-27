use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

use miniglass_core::MonitorInfo;
use miniglass_render::{CompositionSurface, RenderDevice, SharedBackdrop, WindowPlacement};

use crate::widgets_render::{
    force_foreground, make_deactivate_callback, FlyoutPlacement, FlyoutTransition,
};

/// Shared hit-test helper for point-in-rectangle checks.
pub(crate) fn pt_in_xy(x: f32, y: f32, r: [f32; 4]) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

/// Shared window lifecycle, deactivation, transition, and backdrop state for dock flyouts.
pub(crate) struct FlyoutShell<K> {
    pub(crate) open_key: Option<K>,
    pub(crate) monitor_id: String,
    pub(crate) surface: Option<CompositionSurface>,
    pub(crate) monitor: Option<MonitorInfo>,
    pub(crate) deactivated_flag: Arc<AtomicBool>,
    pub(crate) opened_at: Instant,
    pub(crate) closed_at: Option<Instant>,
    pub(crate) closed_key: Option<K>,
    pub(crate) closed_monitor_id: String,
    pub(crate) transition: FlyoutTransition,
}

impl<K> Default for FlyoutShell<K> {
    fn default() -> Self {
        Self {
            open_key: None,
            monitor_id: String::new(),
            surface: None,
            monitor: None,
            deactivated_flag: Arc::new(AtomicBool::new(false)),
            opened_at: Instant::now(),
            closed_at: None,
            closed_key: None,
            closed_monitor_id: String::new(),
            transition: FlyoutTransition::default(),
        }
    }
}

impl<K: PartialEq + Clone> FlyoutShell<K> {
    pub(crate) fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.hwnd.0 as isize == hwnd_raw)
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.open_key.is_some() || self.transition.closing
    }

    pub(crate) fn is_open_active(&self) -> bool {
        self.open_key.is_some() && !self.transition.closing
    }

    pub(crate) fn opened_elapsed(&self) -> Duration {
        self.opened_at.elapsed()
    }

    pub(crate) fn take_deactivated(&mut self, suppressed: bool) -> bool {
        if suppressed || self.opened_at.elapsed() < Duration::from_millis(120) {
            self.deactivated_flag.store(false, Ordering::Release);
            return false;
        }
        self.deactivated_flag.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn window_rect(&self) -> Option<RECT> {
        let surf = self.surface.as_ref()?;
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(surf.hwnd, &mut rect).ok()?;
        }
        Some(rect)
    }

    pub(crate) fn hwnd(&self) -> Option<HWND> {
        self.surface.as_ref().map(|s| s.hwnd)
    }

    pub(crate) fn apply_shared_backdrop(&mut self, bd: &SharedBackdrop) {
        if let Some(surf) = &mut self.surface {
            let [x, y] = self.transition.target_pos;
            let [w, h] = self.transition.size_px;
            surf.set_shared_backdrop(bd, x, y, w, h);
        }
    }

    pub(crate) fn active_monitor_id(&self) -> Option<&str> {
        if self.is_visible() && !self.monitor_id.is_empty() {
            Some(self.monitor_id.as_str())
        } else {
            None
        }
    }

    pub(crate) fn should_suppress_reopen(&self, key: &K, monitor_id: &str) -> bool {
        if self.open_key.as_ref() == Some(key) && self.monitor_id == monitor_id {
            return true;
        }
        self.closed_key.as_ref() == Some(key)
            && self.closed_monitor_id == monitor_id
            && self
                .closed_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(280))
    }

    /// Records close metadata and starts an animated close if a surface is active.
    /// Returns `true` when the animated close started, or `false` when the caller
    /// should finish tearing down state immediately.
    pub(crate) fn begin_close(&mut self, always_stamp_closed: bool) -> bool {
        if always_stamp_closed || self.open_key.is_some() {
            if self.open_key.is_some() {
                self.closed_key = self.open_key.clone();
            }
            if !self.monitor_id.is_empty() {
                self.closed_monitor_id = self.monitor_id.clone();
            }
            self.closed_at = Some(Instant::now());
        }
        if self.open_key.is_some() && self.surface.is_some() {
            self.transition.start_close();
            true
        } else {
            false
        }
    }

    pub(crate) fn close_immediately(&mut self, always_record_monitor: bool) {
        if always_record_monitor && !self.monitor_id.is_empty() {
            self.closed_monitor_id = self.monitor_id.clone();
        }
        if self.open_key.is_some() || self.transition.closing {
            if self.open_key.is_some() {
                self.closed_key = self.open_key.clone();
            }
            if !always_record_monitor && !self.monitor_id.is_empty() {
                self.closed_monitor_id = self.monitor_id.clone();
            }
            self.closed_at = Some(Instant::now());
        }
        self.open_key = None;
        self.transition.closing = false;
        self.surface = None;
    }

    pub(crate) fn should_deactivate(&self, hwnd_raw: isize, suppressed: bool) -> bool {
        self.owns_hwnd(hwnd_raw) && !suppressed
    }

    pub(crate) fn is_escape_key(&self, hwnd_raw: isize, vk: u16) -> bool {
        self.owns_hwnd(hwnd_raw) && vk == 0x1B
    }

    pub(crate) fn open_surface(
        &mut self,
        device: &Arc<RenderDevice>,
        class_name: &str,
        window_title: &str,
        monitor: &MonitorInfo,
        pl: &FlyoutPlacement,
        initial_backdrop: Option<&SharedBackdrop>,
    ) -> Result<()> {
        self.transition.start_open(pl);
        self.deactivated_flag.store(false, Ordering::Release);
        let mut surface = CompositionSurface::new(
            device.clone(),
            class_name,
            window_title,
            WindowPlacement {
                x: self.transition.last_pos[0],
                y: self.transition.last_pos[1],
                width: pl.width,
                height: pl.height,
                topmost: true,
                click_through: false,
                no_activate: false,
            },
            monitor.scale_factor,
            Some(make_deactivate_callback(self.deactivated_flag.clone())),
        )?;
        if let Some(bd) = initial_backdrop {
            surface.set_shared_backdrop(bd, pl.x, pl.y, pl.width, pl.height);
        } else {
            surface.refresh_backdrop_blur_rect(pl.x, pl.y, pl.width, pl.height, 2);
        }
        surface.show();
        force_foreground(surface.hwnd);
        self.deactivated_flag.store(false, Ordering::Release);
        self.opened_at = Instant::now();
        self.surface = Some(surface);
        self.monitor = Some(monitor.clone());
        Ok(())
    }
}
