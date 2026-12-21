//! Live desktop backdrop through the DXGI Desktop Duplication API.
//!
//! `DesktopDuplicator` acquires one GPU frame per monitor with
//! `IDXGIOutput1::DuplicateOutput` and copies it GPU to GPU into a texture owned by the
//! duplicator, so there is never a CPU readback. The resulting shader resource views can be
//! bound as the live backdrop of a `CompositionSurface`.
//!
//! Design goals:
//! - Frame budget: `min_interval_ms` caps how often the desktop is polled.
//! - 0% idle cost: when the desktop stops changing the duplicator drops to a slow idle poll
//!   rate, and callers can pause it completely with `set_paused`.
//! - Recovery: `DXGI_ERROR_ACCESS_LOST` (mode change, UAC prompt, lock screen, ...) tears the
//!   duplication down and rebuilds it with exponential backoff.
//! - Graceful fallback: when duplication is unavailable (remote session, unsupported driver,
//!   secure desktop) `backdrop_for_rect` returns `None` and callers keep using the static
//!   GDI capture path.
//!
//! Windows that should not feed back into their own backdrop must use
//! `WDA_EXCLUDEFROMCAPTURE`, which Desktop Duplication also honors.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use windows::core::Interface;
use windows::Win32::Foundation::E_ACCESSDENIED;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_NOT_CURRENTLY_AVAILABLE, DXGI_ERROR_SESSION_DISCONNECTED, DXGI_ERROR_UNSUPPORTED,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};

use crate::device::{BlurScratch, RenderDevice};
use crate::surface::SharedBackdrop;

/// Tunables for `DesktopDuplicator`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DuplicationConfig {
    /// Minimum time between two polls of the desktop while it is active.
    pub min_interval_ms: u32,
    /// How long the desktop must stay unchanged before the duplicator is considered idle.
    pub idle_after_ms: u32,
    /// Poll interval used while idle. Never faster than `min_interval_ms`.
    pub idle_poll_interval_ms: u32,
    /// Dual-Kawase blur passes applied to each acquired frame (0 keeps the sharp frame).
    pub blur_passes: u32,
}

impl Default for DuplicationConfig {
    fn default() -> Self {
        Self {
            min_interval_ms: 33,
            idle_after_ms: 1500,
            idle_poll_interval_ms: 250,
            blur_passes: 0,
        }
    }
}

/// Result of one `DesktopDuplicator::update` call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuplicationStatus {
    /// At least one monitor received a new desktop image.
    Updated,
    /// Polled, but the desktop did not change.
    NoChange,
    /// Skipped because the frame budget has not elapsed yet.
    Throttled,
    /// Skipped because the duplicator was paused by the caller.
    Paused,
    /// No monitor can currently be duplicated. Callers should use their static backdrop.
    Unavailable,
}

/// Coarse classification of a duplication HRESULT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DupErrorKind {
    /// No new frame within the timeout. Not an error.
    Timeout,
    /// The duplication object was invalidated and must be recreated.
    AccessLost,
    /// The underlying D3D11/DXGI device was removed or reset.
    DeviceLost,
    /// Duplication cannot be used right now (remote session, secure desktop, no permission).
    Unavailable,
    /// Anything else.
    Other,
}

/// Maps a raw HRESULT from the duplication API to a `DupErrorKind`.
pub fn classify_dup_error(code: i32) -> DupErrorKind {
    if code == DXGI_ERROR_WAIT_TIMEOUT.0 {
        DupErrorKind::Timeout
    } else if code == DXGI_ERROR_ACCESS_LOST.0 {
        DupErrorKind::AccessLost
    } else if code == DXGI_ERROR_DEVICE_REMOVED.0 || code == DXGI_ERROR_DEVICE_RESET.0 {
        DupErrorKind::DeviceLost
    } else if code == DXGI_ERROR_NOT_CURRENTLY_AVAILABLE.0
        || code == DXGI_ERROR_UNSUPPORTED.0
        || code == DXGI_ERROR_SESSION_DISCONNECTED.0
        || code == E_ACCESSDENIED.0
    {
        DupErrorKind::Unavailable
    } else {
        DupErrorKind::Other
    }
}

/// Delay before the next rebuild attempt after `attempts` consecutive failures.
pub fn rebuild_backoff(attempts: u32, kind: DupErrorKind) -> Duration {
    let (base_ms, cap_ms) = match kind {
        DupErrorKind::Unavailable => (2_000u64, 30_000u64),
        _ => (250u64, 5_000u64),
    };
    let shift = attempts.min(8);
    Duration::from_millis((base_ms << shift).min(cap_ms))
}

/// Frame budget and idle tracking, kept free of any GPU state so it can be unit tested.
#[derive(Debug, Clone)]
pub struct FrameGate {
    min_interval: Duration,
    idle_after: Duration,
    idle_interval: Duration,
    last_poll: Option<Instant>,
    last_change: Instant,
    paused: bool,
}

impl FrameGate {
    pub fn new(config: &DuplicationConfig, now: Instant) -> Self {
        let min_interval = Duration::from_millis(config.min_interval_ms.max(1) as u64);
        Self {
            min_interval,
            idle_after: Duration::from_millis(config.idle_after_ms as u64),
            idle_interval: Duration::from_millis(config.idle_poll_interval_ms as u64)
                .max(min_interval),
            last_poll: None,
            last_change: now,
            paused: false,
        }
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn is_idle(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.last_change) >= self.idle_after
    }

    /// Interval that currently applies between two polls.
    pub fn current_interval(&self, now: Instant) -> Duration {
        if self.is_idle(now) {
            self.idle_interval
        } else {
            self.min_interval
        }
    }

    pub fn should_poll(&self, now: Instant) -> bool {
        if self.paused {
            return false;
        }
        match self.last_poll {
            None => true,
            Some(last) => now.saturating_duration_since(last) >= self.current_interval(now),
        }
    }

    /// Time left until the next poll is allowed, or `None` while paused.
    pub fn time_until_next_poll(&self, now: Instant) -> Option<Duration> {
        if self.paused {
            return None;
        }
        Some(match self.last_poll {
            None => Duration::ZERO,
            Some(last) => self
                .current_interval(now)
                .saturating_sub(now.saturating_duration_since(last)),
        })
    }

    pub fn note_poll(&mut self, now: Instant) {
        self.last_poll = Some(now);
    }

    pub fn note_change(&mut self, now: Instant) {
        self.last_change = now;
    }

    /// Leaves the idle state so the next poll uses the fast interval again.
    pub fn wake(&mut self, now: Instant) {
        self.last_change = now;
        self.last_poll = None;
    }
}

struct OutputSlot {
    name: String,
    origin_x: i32,
    origin_y: i32,
    width: i32,
    height: i32,
    duplication: Option<IDXGIOutputDuplication>,
    texture: Option<ID3D11Texture2D>,
    raw_srv: Option<ID3D11ShaderResourceView>,
    blurred_srv: Option<ID3D11ShaderResourceView>,
    scratch: Option<BlurScratch>,
    tex_size: (u32, u32),
    tex_format: Option<DXGI_FORMAT>,
    has_frame: bool,
    serial: u64,
}

impl OutputSlot {
    fn current_srv(&self) -> Option<&ID3D11ShaderResourceView> {
        if !self.has_frame {
            return None;
        }
        self.blurred_srv.as_ref().or(self.raw_srv.as_ref())
    }

    fn to_backdrop(&self) -> Option<SharedBackdrop> {
        Some(SharedBackdrop {
            srv: self.current_srv()?.clone(),
            origin_x: self.origin_x,
            origin_y: self.origin_y,
            width: self.width,
            height: self.height,
        })
    }
}

/// Acquires live desktop frames for every monitor without CPU readback.
pub struct DesktopDuplicator {
    device: Arc<RenderDevice>,
    config: DuplicationConfig,
    gate: FrameGate,
    slots: Vec<OutputSlot>,
    rebuild_at: Option<Instant>,
    rebuild_attempts: u32,
}

impl DesktopDuplicator {
    /// Creates a duplicator and tries to attach to every monitor of the render adapter.
    ///
    /// This never fails: when duplication is unavailable the duplicator reports
    /// `is_available() == false` and keeps retrying in the background with backoff.
    pub fn new(device: Arc<RenderDevice>, config: DuplicationConfig) -> Self {
        let now = Instant::now();
        let mut this = Self {
            device,
            config,
            gate: FrameGate::new(&config, now),
            slots: Vec::new(),
            rebuild_at: None,
            rebuild_attempts: 0,
        };
        this.rebuild(now);
        this
    }

    pub fn config(&self) -> DuplicationConfig {
        self.config
    }

    /// Changes the frame budget at runtime.
    pub fn set_config(&mut self, config: DuplicationConfig) {
        let paused = self.gate.is_paused();
        self.config = config;
        self.gate = FrameGate::new(&config, Instant::now());
        self.gate.set_paused(paused);
    }

    /// Pauses or resumes polling. When paused, active duplication handles are released so
    /// DirectFlip/MPO in fullscreen games is not penalized, while the last frame is kept.
    pub fn set_paused(&mut self, paused: bool) {
        let was_paused = self.gate.is_paused();
        self.gate.set_paused(paused);
        if paused && !was_paused {
            for slot in &mut self.slots {
                slot.duplication = None;
            }
            self.rebuild_at = None;
        } else if !paused && was_paused {
            let now = Instant::now();
            self.gate.wake(now);
            if !self.is_available() {
                self.rebuild_at = Some(now);
            }
        }
    }

    pub fn is_paused(&self) -> bool {
        self.gate.is_paused()
    }

    /// True while the desktop has been unchanged for longer than `idle_after_ms`.
    pub fn is_idle(&self) -> bool {
        self.gate.is_idle(Instant::now())
    }

    /// Returns to the fast poll rate, for example after user input.
    pub fn wake(&mut self) {
        self.gate.wake(Instant::now());
    }

    /// True when at least one monitor currently has a working duplication.
    pub fn is_available(&self) -> bool {
        self.slots.iter().any(|s| s.duplication.is_some())
    }

    pub fn monitor_count(&self) -> usize {
        self.slots.len()
    }

    /// How long a caller may sleep before the next `update` can do any work.
    /// `None` means nothing will happen until the caller resumes the duplicator.
    pub fn next_poll_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let poll = self.gate.time_until_next_poll(now)?;
        match self.rebuild_at {
            Some(at) if !self.is_available() => {
                Some(poll.min(at.saturating_duration_since(now)))
            }
            _ => Some(poll),
        }
    }

    /// Polls every monitor once, honoring the frame budget.
    pub fn update(&mut self) -> DuplicationStatus {
        self.update_at(Instant::now())
    }

    fn update_at(&mut self, now: Instant) -> DuplicationStatus {
        if self.gate.is_paused() {
            return DuplicationStatus::Paused;
        }
        if let Some(at) = self.rebuild_at {
            if now >= at {
                self.rebuild(now);
            }
        }
        if !self.gate.should_poll(now) {
            return DuplicationStatus::Throttled;
        }
        self.gate.note_poll(now);

        let mut updated = false;
        let mut lost: Option<DupErrorKind> = None;
        for idx in 0..self.slots.len() {
            if self.slots[idx].duplication.is_none() {
                continue;
            }
            match self.acquire_slot(idx) {
                Ok(true) => updated = true,
                Ok(false) => {}
                Err(kind) => {
                    self.slots[idx].duplication = None;
                    lost = Some(kind);
                }
            }
        }

        if let Some(kind) = lost {
            if kind == DupErrorKind::DeviceLost {
                self.device.note_device_lost();
            }
            // Mode changes can add or remove monitors, so rebuild every output.
            self.schedule_rebuild(now, kind);
        }

        if updated {
            self.gate.note_change(now);
            self.rebuild_attempts = 0;
            DuplicationStatus::Updated
        } else if self.is_available() {
            DuplicationStatus::NoChange
        } else {
            DuplicationStatus::Unavailable
        }
    }

    fn schedule_rebuild(&mut self, now: Instant, kind: DupErrorKind) {
        let delay = rebuild_backoff(self.rebuild_attempts, kind);
        self.rebuild_attempts = self.rebuild_attempts.saturating_add(1);
        self.rebuild_at = Some(now + delay);
    }

    /// Re-enumerates monitors and recreates every duplication.
    /// Previously acquired frames are kept until the new duplication delivers a fresh one.
    pub fn rebuild(&mut self, now: Instant) {
        self.rebuild_at = None;
        let mut old = std::mem::take(&mut self.slots);
        let outputs = match enumerate_outputs(&self.device) {
            Ok(list) => list,
            Err(err) => {
                tracing::debug!("desktop duplication: output enumeration failed: {err:#}");
                self.schedule_rebuild(now, DupErrorKind::Other);
                self.slots = old;
                for s in &mut self.slots {
                    s.duplication = None;
                }
                return;
            }
        };

        let mut any_failed = false;
        let mut worst = DupErrorKind::Other;
        let mut slots = Vec::with_capacity(outputs.len());
        for info in outputs {
            let duplication = match unsafe { info.output1.DuplicateOutput(&self.device.d3d_device) }
            {
                Ok(dup) => Some(dup),
                Err(err) => {
                    let kind = classify_dup_error(err.code().0);
                    if kind == DupErrorKind::DeviceLost {
                        self.device.note_device_lost();
                    }
                    tracing::debug!(
                        "desktop duplication unavailable for {}: {err} ({kind:?})",
                        info.name
                    );
                    any_failed = true;
                    if kind == DupErrorKind::Unavailable {
                        worst = kind;
                    }
                    None
                }
            };
            let previous = old
                .iter()
                .position(|s| s.name == info.name)
                .map(|i| old.swap_remove(i));
            let mut slot = OutputSlot {
                name: info.name,
                origin_x: info.origin_x,
                origin_y: info.origin_y,
                width: info.width,
                height: info.height,
                duplication,
                texture: None,
                raw_srv: None,
                blurred_srv: None,
                scratch: None,
                tex_size: (0, 0),
                tex_format: None,
                has_frame: false,
                serial: 0,
            };
            if let Some(prev) = previous {
                if prev.width == slot.width && prev.height == slot.height {
                    slot.texture = prev.texture;
                    slot.raw_srv = prev.raw_srv;
                    slot.blurred_srv = prev.blurred_srv;
                    slot.scratch = prev.scratch;
                    slot.tex_size = prev.tex_size;
                    slot.tex_format = prev.tex_format;
                    slot.has_frame = prev.has_frame;
                    slot.serial = prev.serial;
                }
            }
            slots.push(slot);
        }
        self.slots = slots;

        if any_failed || self.slots.is_empty() {
            self.schedule_rebuild(now, worst);
        }
    }

    /// Returns `Ok(true)` when a new image was copied, `Ok(false)` when nothing changed.
    fn acquire_slot(&mut self, idx: usize) -> std::result::Result<bool, DupErrorKind> {
        let dup = self.slots[idx]
            .duplication
            .clone()
            .ok_or(DupErrorKind::Unavailable)?;

        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        if let Err(err) = unsafe { dup.AcquireNextFrame(0, &mut info, &mut resource) } {
            return match classify_dup_error(err.code().0) {
                DupErrorKind::Timeout => Ok(false),
                DupErrorKind::DeviceLost => {
                    self.device.note_device_lost();
                    Err(DupErrorKind::DeviceLost)
                }
                kind => Err(kind),
            };
        }

        // Pointer-only updates carry no new desktop image.
        let has_image = info.LastPresentTime != 0;
        let result = match (has_image, resource) {
            (true, Some(res)) => self.copy_frame(idx, &res),
            _ => Ok(false),
        };
        unsafe {
            let _ = dup.ReleaseFrame();
        }
        match result {
            Ok(changed) => Ok(changed),
            Err(err) => {
                if err
                    .downcast_ref::<windows::core::Error>()
                    .is_some_and(|e| crate::surface::is_device_lost_hresult(e.code().0))
                {
                    self.device.note_device_lost();
                    return Err(DupErrorKind::DeviceLost);
                }
                tracing::debug!("desktop duplication frame copy failed: {err:#}");
                Err(DupErrorKind::Other)
            }
        }
    }

    fn copy_frame(&mut self, idx: usize, resource: &IDXGIResource) -> Result<bool> {
        let source: ID3D11Texture2D = resource.cast().context("frame is not a texture")?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { source.GetDesc(&mut desc) };

        let device = self.device.clone();
        let passes = self.config.blur_passes;
        let slot = &mut self.slots[idx];

        let _guard = device.lock.lock();
        if slot.texture.is_none()
            || slot.tex_size != (desc.Width, desc.Height)
            || slot.tex_format != Some(desc.Format)
        {
            let tex_desc = D3D11_TEXTURE2D_DESC {
                Width: desc.Width,
                Height: desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            let mut tex = None;
            let mut srv = None;
            unsafe {
                device
                    .d3d_device
                    .CreateTexture2D(&tex_desc, None, Some(&mut tex))?;
                let tex = tex.context("texture creation returned null")?;
                device
                    .d3d_device
                    .CreateShaderResourceView(&tex, None, Some(&mut srv))?;
                slot.texture = Some(tex);
            }
            slot.raw_srv = srv;
            slot.blurred_srv = None;
            slot.scratch = None;
            slot.tex_size = (desc.Width, desc.Height);
            slot.tex_format = Some(desc.Format);
        }

        let (Some(texture), Some(raw_srv)) = (slot.texture.as_ref(), slot.raw_srv.as_ref()) else {
            return Ok(false);
        };
        unsafe { device.d3d_context.CopyResource(texture, &source) };

        if passes > 0 {
            let blurred = device.blur_backdrop_into(
                raw_srv,
                desc.Width,
                desc.Height,
                passes,
                &mut slot.scratch,
            )?;
            slot.blurred_srv = Some(blurred);
        } else {
            slot.blurred_srv = None;
        }
        slot.has_frame = true;
        slot.serial = slot.serial.wrapping_add(1);
        Ok(true)
    }

    /// Backdrops of every monitor that already received a frame.
    pub fn backdrops(&self) -> Vec<SharedBackdrop> {
        self.slots.iter().filter_map(|s| s.to_backdrop()).collect()
    }

    /// Backdrop of the monitor with the largest overlap with the given virtual-screen rect.
    /// Returns `None` when duplication has no frame for that area, so callers can fall back.
    pub fn backdrop_for_rect(&self, x: i32, y: i32, w: i32, h: i32) -> Option<SharedBackdrop> {
        let mut best: Option<(i64, &OutputSlot)> = None;
        for slot in self.slots.iter().filter(|s| s.has_frame) {
            let ox = overlap_1d(x, w, slot.origin_x, slot.width);
            let oy = overlap_1d(y, h, slot.origin_y, slot.height);
            let area = ox as i64 * oy as i64;
            if area > 0 && best.as_ref().is_none_or(|(a, _)| area > *a) {
                best = Some((area, slot));
            }
        }
        best.and_then(|(_, s)| s.to_backdrop())
    }

    /// Backdrop of the monitor containing the point, if it has a frame.
    pub fn backdrop_for_point(&self, x: i32, y: i32) -> Option<SharedBackdrop> {
        self.backdrop_for_rect(x, y, 1, 1)
    }

    /// Monotonic counter bumped for every new image of the monitor at `index`.
    /// Useful to skip re-rendering when nothing changed.
    pub fn frame_serial(&self, index: usize) -> u64 {
        self.slots.get(index).map_or(0, |s| s.serial)
    }

    /// Sum of all monitor serials, changes whenever any monitor delivered a new image.
    pub fn total_serial(&self) -> u64 {
        self.slots
            .iter()
            .fold(0u64, |acc, s| acc.wrapping_add(s.serial))
    }
}

fn overlap_1d(a_start: i32, a_len: i32, b_start: i32, b_len: i32) -> i32 {
    let start = a_start.max(b_start);
    let end = (a_start.saturating_add(a_len)).min(b_start.saturating_add(b_len));
    (end - start).max(0)
}

struct OutputInfo {
    name: String,
    origin_x: i32,
    origin_y: i32,
    width: i32,
    height: i32,
    output1: IDXGIOutput1,
}

fn enumerate_outputs(device: &RenderDevice) -> Result<Vec<OutputInfo>> {
    let dxgi_device: IDXGIDevice = device.d3d_device.cast()?;
    let adapter: IDXGIAdapter = unsafe { dxgi_device.GetAdapter()? };
    let mut list = Vec::new();
    for index in 0u32.. {
        let Ok(output) = (unsafe { adapter.EnumOutputs(index) }) else {
            break;
        };
        let Ok(desc) = (unsafe { output.GetDesc() }) else {
            continue;
        };
        if !desc.AttachedToDesktop.as_bool() {
            continue;
        }
        let Ok(output1) = output.cast::<IDXGIOutput1>() else {
            continue;
        };
        let end = desc
            .DeviceName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.DeviceName.len());
        let rect = desc.DesktopCoordinates;
        list.push(OutputInfo {
            name: String::from_utf16_lossy(&desc.DeviceName[..end]),
            origin_x: rect.left,
            origin_y: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
            output1,
        });
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> DuplicationConfig {
        DuplicationConfig {
            min_interval_ms: 33,
            idle_after_ms: 1000,
            idle_poll_interval_ms: 250,
            blur_passes: 0,
        }
    }

    #[test]
    fn classifies_known_hresults() {
        assert_eq!(
            classify_dup_error(DXGI_ERROR_WAIT_TIMEOUT.0),
            DupErrorKind::Timeout
        );
        assert_eq!(
            classify_dup_error(DXGI_ERROR_ACCESS_LOST.0),
            DupErrorKind::AccessLost
        );
        assert_eq!(
            classify_dup_error(DXGI_ERROR_DEVICE_REMOVED.0),
            DupErrorKind::DeviceLost
        );
        assert_eq!(
            classify_dup_error(DXGI_ERROR_DEVICE_RESET.0),
            DupErrorKind::DeviceLost
        );
        assert_eq!(
            classify_dup_error(DXGI_ERROR_NOT_CURRENTLY_AVAILABLE.0),
            DupErrorKind::Unavailable
        );
        assert_eq!(
            classify_dup_error(E_ACCESSDENIED.0),
            DupErrorKind::Unavailable
        );
        assert_eq!(classify_dup_error(0x8000_4005u32 as i32), DupErrorKind::Other);
    }

    #[test]
    fn backoff_grows_and_is_capped() {
        let a = rebuild_backoff(0, DupErrorKind::AccessLost);
        let b = rebuild_backoff(1, DupErrorKind::AccessLost);
        assert_eq!(a, Duration::from_millis(250));
        assert_eq!(b, Duration::from_millis(500));
        assert_eq!(
            rebuild_backoff(40, DupErrorKind::AccessLost),
            Duration::from_millis(5_000)
        );
        assert_eq!(
            rebuild_backoff(40, DupErrorKind::Unavailable),
            Duration::from_millis(30_000)
        );
        assert!(
            rebuild_backoff(0, DupErrorKind::Unavailable)
                > rebuild_backoff(0, DupErrorKind::AccessLost)
        );
    }

    #[test]
    fn gate_throttles_to_min_interval() {
        let t0 = Instant::now();
        let mut gate = FrameGate::new(&cfg(), t0);
        assert!(gate.should_poll(t0));
        gate.note_poll(t0);
        assert!(!gate.should_poll(t0 + Duration::from_millis(10)));
        assert!(gate.should_poll(t0 + Duration::from_millis(33)));
    }

    #[test]
    fn gate_slows_down_when_idle_and_wakes_on_change() {
        let t0 = Instant::now();
        let mut gate = FrameGate::new(&cfg(), t0);
        let later = t0 + Duration::from_millis(1200);
        gate.note_poll(later);
        assert!(gate.is_idle(later));
        assert_eq!(gate.current_interval(later), Duration::from_millis(250));
        assert!(!gate.should_poll(later + Duration::from_millis(100)));
        assert!(gate.should_poll(later + Duration::from_millis(250)));

        gate.note_change(later);
        assert!(!gate.is_idle(later));
        assert_eq!(gate.current_interval(later), Duration::from_millis(33));

        gate.note_poll(later);
        gate.wake(later);
        assert!(gate.should_poll(later));
    }

    #[test]
    fn gate_pause_blocks_polling_and_reports_no_deadline() {
        let t0 = Instant::now();
        let mut gate = FrameGate::new(&cfg(), t0);
        gate.set_paused(true);
        assert!(!gate.should_poll(t0 + Duration::from_secs(10)));
        assert!(gate.time_until_next_poll(t0).is_none());
        gate.set_paused(false);
        assert_eq!(gate.time_until_next_poll(t0), Some(Duration::ZERO));
    }

    #[test]
    fn idle_interval_is_never_faster_than_min_interval() {
        let c = DuplicationConfig {
            min_interval_ms: 100,
            idle_after_ms: 0,
            idle_poll_interval_ms: 10,
            blur_passes: 0,
        };
        let t0 = Instant::now();
        let gate = FrameGate::new(&c, t0);
        assert_eq!(gate.current_interval(t0), Duration::from_millis(100));
    }

    #[test]
    fn overlap_picks_the_monitor_with_most_area() {
        assert_eq!(overlap_1d(0, 100, 50, 100), 50);
        assert_eq!(overlap_1d(0, 10, 20, 10), 0);
        assert_eq!(overlap_1d(-30, 100, 0, 50), 50);
    }

    #[test]
    fn duplicator_never_panics_and_respects_pause() {
        let Ok(device) = RenderDevice::new() else {
            return;
        };
        let mut dup = DesktopDuplicator::new(device, cfg());
        dup.set_paused(true);
        assert_eq!(dup.update(), DuplicationStatus::Paused);
        assert!(dup.next_poll_in().is_none());
        dup.set_paused(false);
        let status = dup.update();
        assert_ne!(status, DuplicationStatus::Paused);
        // Without duplication support (headless CI) there is simply no backdrop.
        if !dup.is_available() {
            assert!(dup.backdrop_for_rect(0, 0, 100, 100).is_none());
        }
    }
}
