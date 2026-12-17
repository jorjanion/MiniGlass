mod audio;
mod battery;
mod clock;
mod connectivity;
mod media;
mod notifications;
mod power;
mod telemetry;
mod weather;

use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
};

use miniglass_core::{
    get_master_volume, list_audio_app_sessions, list_audio_output_devices, seek_media_position,
    send_media_action, set_app_session_mute, set_app_session_volume,
    set_default_audio_output_device, set_master_volume, toggle_master_mute, AudioAppSession,
    AudioOutputDevice, AudioStatus, BatterySnapshot, ConnectivitySnapshot, DockConfig, DockPosition,
    HardwareSnapshot, LyricsState, MediaAction, MediaSnapshot, MiniGlassConfig, MonitorInfo,
    NotificationsSnapshot, PowerAction, PowerPerformanceMode, SystemBatteryStatus, ThemeTokens,
    WeatherSnapshot, WorldClockEntry,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, create_bitmap_from_rgba, draw_glass_pill, draw_text, draw_text_centered,
    hairline_color, surface_fill, CompositionSurface, RenderDevice, SharedBackdrop,
    WindowPlacement,
};

use crate::layout::DockRect;
use crate::widgets_render::{
    compute_flyout_placement, force_foreground, make_deactivate_callback, pop_opacity_layer,
    pop_origin_transform, push_opacity_layer, push_origin_transform, FlyoutTransition,
};

use audio::{draw_volume_popup, session_target_id, sort_app_sessions};
use battery::{draw_battery_popup, draw_system_battery_popup};
use clock::{available_world_presets, draw_clock_popup};
#[allow(unused_imports)]
pub(crate) use clock::{
    calendar_month_cells, days_in_month, format_world_clock_time, is_leap_year,
    weekday_monday_first,
};
use connectivity::draw_connectivity_popup;
use media::draw_media_popup;
use notifications::draw_notifications_popup;
pub(crate) use notifications::format_unread_badge;
use power::draw_power_popup;
use telemetry::draw_system_popup;
use weather::draw_weather_popup;

pub(super) const POPUP_PAD_DIP: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetPopupKind {
    Media,
    Weather,
    System,
    Volume,
    Clock,
    Battery,
    SystemBattery,
    Connectivity,
    Notifications,
    Power,
}

impl WidgetPopupKind {
    fn dimensions_dip(self) -> (f32, f32) {
        match self {
            Self::Media => (344.0, 368.0),
            Self::Weather => (344.0, 386.0),
            Self::System => (344.0, 392.0),
            Self::Volume => (336.0, 448.0),
            Self::Clock => (344.0, 436.0),
            Self::Battery => (352.0, 416.0),
            Self::SystemBattery => (328.0, 366.0),
            Self::Connectivity => (348.0, 476.0),
            Self::Notifications => (348.0, 412.0),
            Self::Power => (256.0, 326.0),
        }
    }

    fn window_title(self) -> &'static str {
        match self {
            Self::Media => "MiniGlass Media & Lyrics",
            Self::Weather => "MiniGlass Weather Forecast",
            Self::System => "MiniGlass System & Disks",
            Self::Volume => "MiniGlass Audio & Output",
            Self::Clock => "MiniGlass Clock & Calendar",
            Self::Battery => "MiniGlass Peripheral Batteries",
            Self::SystemBattery => "MiniGlass Laptop Battery",
            Self::Connectivity => "MiniGlass Network & Bluetooth",
            Self::Notifications => "MiniGlass Notifications",
            Self::Power => "MiniGlass Power & Session",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PopupOutcome {
    None,
    VolumeChanged(AudioStatus),
    ToggleClockSeconds,
    UpdateWorldClocks(Vec<WorldClockEntry>),
    RefreshWeather,
    MediaAction(MediaAction),
    RefreshBattery,
    OpenBatterySettings,
    MoveBatteryDevice { device_id: String, delta: isize },
    ToggleBatteryDeviceMute { device_id: String },
    ToggleBatteryDeviceHidden { device_id: String },
    UnhideAllBatteryDevices,
    SetPowerPerformanceMode(PowerPerformanceMode),
    OpenWindowsPowerSettings,
    RefreshConnectivity,
    ScanWifi,
    ToggleWifi(bool),
    ConnectWifi { ssid: String, profile_name: String },
    DisconnectWifi,
    ToggleBluetooth(bool),
    OpenWindowsNetworkSettings,
    OpenWindowsBluetoothSettings,
    DismissNotification(u32),
    ClearAllNotifications,
    OpenNativeNotifications,
    PowerAction(PowerAction),
}

#[derive(Debug, Clone)]
pub(super) enum PopupHitKind {
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    MediaSeek,
    RefreshWeather,
    ToggleMute,
    VolumeSlider,
    AppVolumeSlider(usize),
    ToggleAppMute(usize),
    SelectAudioDevice(usize),
    ToggleClockSeconds,
    CalendarPrevMonth,
    CalendarToday,
    CalendarNextMonth,
    ToggleAddWorldClock,
    AddWorldClockPreset(usize),
    RemoveWorldClock(usize),
    RefreshBattery,
    OpenBatterySettings,
    MoveBatteryDevice { device_id: String, delta: isize },
    ToggleBatteryDeviceMute { device_id: String },
    ToggleBatteryDeviceHidden { device_id: String },
    UnhideAllBatteryDevices,
    SelectPowerMode(PowerPerformanceMode),
    OpenWindowsPowerSettings,
    RefreshConnectivity,
    SelectConnectivityTab(u8),
    CopyIp(String),
    ScanWifi,
    ToggleWifi(bool),
    ConnectWifi { ssid: String, profile_name: String },
    DisconnectWifi,
    ToggleBluetooth(bool),
    OpenWindowsNetworkSettings,
    OpenWindowsBluetoothSettings,
    DismissNotification(u32),
    ClearAllNotifications,
    OpenNativeNotifications,
    PowerAction(PowerAction),
    CancelPowerConfirm,
}

#[derive(Debug, Clone)]
pub(super) struct PopupHit {
    pub(super) rect: [f32; 4],
    pub(super) kind: PopupHitKind,
}

pub struct DockWidgetPopup {
    open_kind: Option<WidgetPopupKind>,
    monitor_id: String,
    surface: Option<CompositionSurface>,
    monitor: Option<MonitorInfo>,
    pub(super) hits: Vec<PopupHit>,
    cursor_local: Option<[f32; 2]>,
    pub(super) scroll_y: f32,
    pub(super) max_scroll_y: f32,
    dragging_volume: bool,
    pub(super) volume_slider_rect: [f32; 4],
    dragging_app_volume: Option<usize>,
    pub(super) app_slider_rects: Vec<(usize, [f32; 4])>,
    pub(super) app_mixer_rect: [f32; 4],
    pub(super) app_mixer_scroll_y: f32,
    pub(super) app_mixer_max_scroll_y: f32,
    dragging_media_seek: bool,
    pub(super) media_seek_bar_rect: [f32; 4],
    pub(super) media_duration_sec: f64,
    pub(super) media_seek_preview: Option<f64>,
    last_live_seek_sec: f64,
    audio_devices: Vec<AudioOutputDevice>,
    audio_app_sessions: Vec<AudioAppSession>,
    album_art_bmp: Option<ID2D1Bitmap1>,
    last_album_sig: String,
    cal_year: i32,
    cal_month: u32,
    adding_world_clock: bool,
    connectivity_tab: u8,
    copied_ip_feedback: Option<(String, Instant)>,
    pending_power_confirm: Option<PowerAction>,
    deactivated_flag: Arc<AtomicBool>,
    opened_at: Instant,
    closed_at: Option<Instant>,
    closed_kind: Option<WidgetPopupKind>,
    closed_monitor_id: String,
    transition: FlyoutTransition,
}

impl Default for DockWidgetPopup {
    fn default() -> Self {
        let st = unsafe { GetLocalTime() };
        Self {
            open_kind: None,
            monitor_id: String::new(),
            surface: None,
            monitor: None,
            hits: Vec::new(),
            cursor_local: None,
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            dragging_volume: false,
            volume_slider_rect: [0.0; 4],
            dragging_app_volume: None,
            app_slider_rects: Vec::new(),
            app_mixer_rect: [0.0; 4],
            app_mixer_scroll_y: 0.0,
            app_mixer_max_scroll_y: 0.0,
            dragging_media_seek: false,
            media_seek_bar_rect: [0.0; 4],
            media_duration_sec: 0.0,
            media_seek_preview: None,
            last_live_seek_sec: 0.0,
            audio_devices: Vec::new(),
            audio_app_sessions: Vec::new(),
            album_art_bmp: None,
            last_album_sig: String::new(),
            cal_year: i32::from(st.wYear),
            cal_month: u32::from(st.wMonth).clamp(1, 12),
            adding_world_clock: false,
            connectivity_tab: 0,
            copied_ip_feedback: None,
            pending_power_confirm: None,
            deactivated_flag: Arc::new(AtomicBool::new(false)),
            opened_at: Instant::now(),
            closed_at: None,
            closed_kind: None,
            closed_monitor_id: String::new(),
            transition: FlyoutTransition::default(),
        }
    }
}

pub(crate) struct PopupRenderContext<'a> {
    pub cfg: &'a MiniGlassConfig,
    pub tokens: &'a ThemeTokens,
    pub accent: [f32; 4],
    pub hw: &'a HardwareSnapshot,
    pub media: &'a MediaSnapshot,
    pub lyrics: &'a LyricsState,
    pub weather: &'a WeatherSnapshot,
    pub battery: &'a BatterySnapshot,
    pub system_battery: &'a SystemBatteryStatus,
    pub connectivity: &'a ConnectivitySnapshot,
    pub notifications: &'a NotificationsSnapshot,
    pub audio: AudioStatus,
    pub time_sec: f32,
    pub dt: f32,
}

impl DockWidgetPopup {
    pub fn owns_hwnd(&self, hwnd_raw: isize) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|s| s.hwnd.0 as isize == hwnd_raw)
    }

    pub fn is_visible(&self) -> bool {
        self.open_kind.is_some() || self.transition.closing
    }

    pub fn is_open_active(&self) -> bool {
        self.open_kind.is_some() && !self.transition.closing
    }

    pub fn open_kind(&self) -> Option<WidgetPopupKind> {
        if self.is_open_active() {
            self.open_kind
        } else {
            None
        }
    }

    pub fn opened_elapsed(&self) -> Duration {
        self.opened_at.elapsed()
    }

    pub fn take_deactivated(&mut self) -> bool {
        if self.opened_at.elapsed() < Duration::from_millis(120) {
            self.deactivated_flag.store(false, Ordering::Release);
            return false;
        }
        self.deactivated_flag.swap(false, Ordering::AcqRel)
    }

    pub fn window_rect(&self) -> Option<RECT> {
        let surf = self.surface.as_ref()?;
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(surf.hwnd, &mut rect).ok()?;
        }
        Some(rect)
    }

    pub fn hwnd(&self) -> Option<HWND> {
        self.surface.as_ref().map(|s| s.hwnd)
    }

    pub fn apply_shared_backdrop(&mut self, bd: &SharedBackdrop) {
        if let Some(surf) = &mut self.surface {
            let [x, y] = self.transition.target_pos;
            let [w, h] = self.transition.size_px;
            surf.set_shared_backdrop(bd, x, y, w, h);
        }
    }

    pub fn active_monitor_id(&self) -> Option<&str> {
        if self.is_visible() && !self.monitor_id.is_empty() {
            Some(self.monitor_id.as_str())
        } else {
            None
        }
    }

    pub fn close_popup(&mut self) {
        if self.open_kind.is_some() {
            self.closed_kind = self.open_kind;
            if !self.monitor_id.is_empty() {
                self.closed_monitor_id = self.monitor_id.clone();
            }
            self.closed_at = Some(Instant::now());
        }
        if self.open_kind.is_some() && self.surface.is_some() {
            self.transition.start_close();
            self.hits.clear();
            self.cursor_local = None;
            self.dragging_volume = false;
            self.dragging_app_volume = None;
            self.dragging_media_seek = false;
            self.media_seek_preview = None;
        } else {
            self.close_immediately();
        }
    }

    pub fn close_immediately(&mut self) {
        if self.open_kind.is_some() || self.transition.closing {
            if self.open_kind.is_some() {
                self.closed_kind = self.open_kind;
            }
            if !self.monitor_id.is_empty() {
                self.closed_monitor_id = self.monitor_id.clone();
            }
            self.closed_at = Some(Instant::now());
        }
        self.open_kind = None;
        self.transition.closing = false;
        self.surface = None;
        self.hits.clear();
        self.cursor_local = None;
        self.scroll_y = 0.0;
        self.max_scroll_y = 0.0;
        self.dragging_volume = false;
        self.dragging_app_volume = None;
        self.app_slider_rects.clear();
        self.app_mixer_rect = [0.0; 4];
        self.app_mixer_scroll_y = 0.0;
        self.app_mixer_max_scroll_y = 0.0;
        self.dragging_media_seek = false;
        self.media_seek_bar_rect = [0.0; 4];
        self.media_duration_sec = 0.0;
        self.media_seek_preview = None;
        self.last_live_seek_sec = 0.0;
        self.adding_world_clock = false;
        self.connectivity_tab = 0;
        self.copied_ip_feedback = None;
        self.pending_power_confirm = None;
        self.album_art_bmp = None;
        self.last_album_sig.clear();
    }

    pub fn handle_deactivate(&mut self, hwnd_raw: isize) {
        if self.owns_hwnd(hwnd_raw) {
            self.close_popup();
        }
    }

    pub fn handle_key(&mut self, hwnd_raw: isize, vk: u16) -> bool {
        if self.owns_hwnd(hwnd_raw) && vk == 0x1B {
            if self.pending_power_confirm.take().is_some() {
                return true;
            }
            self.close_popup();
            return true;
        }
        false
    }

    fn should_suppress_reopen(&self, kind: WidgetPopupKind, monitor_id: &str) -> bool {
        if self.open_kind == Some(kind) && self.monitor_id == monitor_id {
            return true;
        }
        self.closed_kind == Some(kind)
            && self.closed_monitor_id == monitor_id
            && self
                .closed_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(280))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn toggle_popup(
        &mut self,
        device: &Arc<RenderDevice>,
        kind: WidgetPopupKind,
        monitor: &MonitorInfo,
        position: DockPosition,
        dock_rect: DockRect,
        anchor_x_dip: f32,
        anchor_y_dip: f32,
        initial_backdrop: Option<&SharedBackdrop>,
    ) -> Result<()> {
        if self.open_kind == Some(kind) && self.monitor_id == monitor.id {
            if !self.transition.closing {
                self.close_popup();
            }
            return Ok(());
        }
        if self.should_suppress_reopen(kind, &monitor.id) {
            return Ok(());
        }
        self.closed_at = None;
        self.closed_kind = None;

        // Destroy any previous popup surface cleanly before creating the new kind.
        self.close_immediately();

        let (w_dip, h_dip) = kind.dimensions_dip();
        let pl = compute_flyout_placement(
            monitor,
            position,
            dock_rect,
            anchor_x_dip,
            anchor_y_dip,
            w_dip,
            h_dip,
            POPUP_PAD_DIP,
        );
        self.transition.start_open(&pl);

        self.deactivated_flag.store(false, Ordering::Release);
        let mut surface = CompositionSurface::new(
            device.clone(),
            "MiniGlassDockWidgetPopup",
            kind.window_title(),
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

        if kind == WidgetPopupKind::Volume {
            self.audio_devices = list_audio_output_devices();
            self.audio_app_sessions = list_audio_app_sessions();
            sort_app_sessions(&mut self.audio_app_sessions);
            self.app_mixer_scroll_y = 0.0;
        } else if kind == WidgetPopupKind::Clock {
            let st = unsafe { GetLocalTime() };
            self.cal_year = i32::from(st.wYear);
            self.cal_month = u32::from(st.wMonth).clamp(1, 12);
        }

        self.surface = Some(surface);
        self.monitor = Some(monitor.clone());
        self.open_kind = Some(kind);
        self.monitor_id = monitor.id.clone();
        Ok(())
    }

    pub fn handle_mouse(
        &mut self,
        hwnd_raw: isize,
        msg: u32,
        x_px: i32,
        y_px: i32,
        wheel_delta: i16,
        dock_cfg: &DockConfig,
    ) -> PopupOutcome {
        if !self.owns_hwnd(hwnd_raw) {
            return PopupOutcome::None;
        }
        let Some(kind) = self.open_kind else {
            return PopupOutcome::None;
        };
        let scale = self
            .monitor
            .as_ref()
            .map(|m| m.scale_factor.max(0.5))
            .unwrap_or(1.0);
        let dip_x = x_px as f32 / scale;
        let dip_y = y_px as f32 / scale;
        self.cursor_local = Some([dip_x, dip_y]);

        if msg == WM_MOUSEWHEEL {
            if kind == WidgetPopupKind::Volume && self.volume_slider_rect[2] > 1.0 && dip_y < 126.0
            {
                let cur = get_master_volume();
                let step = (wheel_delta as f32 / 120.0) * 4.0;
                let st = set_master_volume(cur.volume_percent + step);
                return PopupOutcome::VolumeChanged(st);
            }
            if kind == WidgetPopupKind::Volume && pt_in(dip_x, dip_y, self.app_mixer_rect) {
                let step = -(wheel_delta as f32 / 120.0) * 42.0;
                self.app_mixer_scroll_y =
                    (self.app_mixer_scroll_y + step).clamp(0.0, self.app_mixer_max_scroll_y);
                return PopupOutcome::None;
            }
            let step = -(wheel_delta as f32 / 120.0) * 42.0;
            self.scroll_y = (self.scroll_y + step).clamp(0.0, self.max_scroll_y);
            return PopupOutcome::None;
        }

        if self.dragging_media_seek {
            if msg == WM_MOUSEMOVE {
                let target = self.seek_pos_from_x(dip_x);
                self.media_seek_preview = Some(target);
                if (target - self.last_live_seek_sec).abs() >= 0.4 {
                    self.last_live_seek_sec = target;
                    let _ = seek_media_position(target);
                }
                return PopupOutcome::None;
            }
            if msg == WM_LBUTTONUP || msg == WM_CAPTURECHANGED {
                self.dragging_media_seek = false;
                if msg == WM_LBUTTONUP {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    let target = self.seek_pos_from_x(dip_x);
                    let _ = seek_media_position(target);
                }
                self.media_seek_preview = None;
                return PopupOutcome::None;
            }
        }

        if let Some(app_idx) = self.dragging_app_volume {
            if msg == WM_MOUSEMOVE {
                self.apply_app_volume_slider_x(app_idx, dip_x);
                return PopupOutcome::None;
            }
            if msg == WM_LBUTTONUP || msg == WM_CAPTURECHANGED {
                self.dragging_app_volume = None;
                if msg == WM_LBUTTONUP {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    self.apply_app_volume_slider_x(app_idx, dip_x);
                }
                return PopupOutcome::None;
            }
        }

        if self.dragging_volume {
            if msg == WM_MOUSEMOVE {
                let st = self.apply_volume_slider_x(dip_x);
                return PopupOutcome::VolumeChanged(st);
            }
            if msg == WM_LBUTTONUP || msg == WM_CAPTURECHANGED {
                self.dragging_volume = false;
                if msg == WM_LBUTTONUP {
                    let st = self.apply_volume_slider_x(dip_x);
                    return PopupOutcome::VolumeChanged(st);
                }
                return PopupOutcome::None;
            }
        }

        if msg == WM_LBUTTONDOWN {
            if kind == WidgetPopupKind::Media
                && self.media_duration_sec > 0.5
                && self
                    .hits
                    .iter()
                    .any(|h| matches!(h.kind, PopupHitKind::MediaSeek) && pt_in(dip_x, dip_y, h.rect))
            {
                let target = self.seek_pos_from_x(dip_x);
                self.dragging_media_seek = true;
                self.media_seek_preview = Some(target);
                self.last_live_seek_sec = target;
                if let Some(surf) = &self.surface {
                    unsafe {
                        SetCapture(surf.hwnd);
                    }
                }
                let _ = seek_media_position(target);
                return PopupOutcome::None;
            }
            if kind == WidgetPopupKind::Volume && pt_in(dip_x, dip_y, self.volume_slider_rect) {
                self.dragging_volume = true;
                let st = self.apply_volume_slider_x(dip_x);
                return PopupOutcome::VolumeChanged(st);
            }
            if kind == WidgetPopupKind::Volume {
                if let Some((idx, _)) = self
                    .app_slider_rects
                    .iter()
                    .find(|(_, r)| pt_in(dip_x, dip_y, *r))
                    .copied()
                {
                    self.dragging_app_volume = Some(idx);
                    if let Some(surf) = &self.surface {
                        unsafe {
                            SetCapture(surf.hwnd);
                        }
                    }
                    self.apply_app_volume_slider_x(idx, dip_x);
                    return PopupOutcome::None;
                }
            }
            return PopupOutcome::None;
        }

        if msg != WM_LBUTTONUP {
            return PopupOutcome::None;
        }

        let Some(hit) = self
            .hits
            .iter()
            .rev()
            .find(|h| pt_in(dip_x, dip_y, h.rect))
            .cloned()
        else {
            return PopupOutcome::None;
        };

        match hit.kind {
            PopupHitKind::MediaPrev => {
                send_media_action(MediaAction::Previous);
                PopupOutcome::MediaAction(MediaAction::Previous)
            }
            PopupHitKind::MediaPlayPause => {
                send_media_action(MediaAction::PlayPause);
                PopupOutcome::MediaAction(MediaAction::PlayPause)
            }
            PopupHitKind::MediaNext => {
                send_media_action(MediaAction::Next);
                PopupOutcome::MediaAction(MediaAction::Next)
            }
            PopupHitKind::MediaSeek => PopupOutcome::None,
            PopupHitKind::RefreshWeather => PopupOutcome::RefreshWeather,
            PopupHitKind::ToggleMute => PopupOutcome::VolumeChanged(toggle_master_mute()),
            PopupHitKind::VolumeSlider => {
                PopupOutcome::VolumeChanged(self.apply_volume_slider_x(dip_x))
            }
            PopupHitKind::AppVolumeSlider(idx) => {
                self.apply_app_volume_slider_x(idx, dip_x);
                PopupOutcome::None
            }
            PopupHitKind::ToggleAppMute(idx) => {
                if let Some(sess) = self.audio_app_sessions.get_mut(idx) {
                    let next_muted = !sess.muted;
                    let target = session_target_id(sess);
                    if set_app_session_mute(&target, next_muted) {
                        sess.muted = next_muted;
                    }
                }
                PopupOutcome::None
            }
            PopupHitKind::SelectAudioDevice(idx) => {
                if let Some(dev) = self.audio_devices.get(idx).cloned() {
                    if set_default_audio_output_device(&dev.id) {
                        self.audio_devices = list_audio_output_devices();
                        self.audio_app_sessions = list_audio_app_sessions();
                        sort_app_sessions(&mut self.audio_app_sessions);
                        self.app_mixer_scroll_y = 0.0;
                        return PopupOutcome::VolumeChanged(get_master_volume());
                    }
                }
                PopupOutcome::None
            }
            PopupHitKind::ToggleClockSeconds => PopupOutcome::ToggleClockSeconds,
            PopupHitKind::CalendarPrevMonth => {
                if self.cal_month <= 1 {
                    self.cal_month = 12;
                    self.cal_year -= 1;
                } else {
                    self.cal_month -= 1;
                }
                PopupOutcome::None
            }
            PopupHitKind::CalendarToday => {
                let st = unsafe { GetLocalTime() };
                self.cal_year = i32::from(st.wYear);
                self.cal_month = u32::from(st.wMonth).clamp(1, 12);
                PopupOutcome::None
            }
            PopupHitKind::CalendarNextMonth => {
                if self.cal_month >= 12 {
                    self.cal_month = 1;
                    self.cal_year += 1;
                } else {
                    self.cal_month += 1;
                }
                PopupOutcome::None
            }
            PopupHitKind::ToggleAddWorldClock => {
                self.adding_world_clock = !self.adding_world_clock;
                self.scroll_y = 0.0;
                PopupOutcome::None
            }
            PopupHitKind::AddWorldClockPreset(idx) => {
                let presets = available_world_presets(&dock_cfg.world_clocks);
                if let Some(p) = presets.get(idx) {
                    let mut next = dock_cfg.world_clocks.clone();
                    next.push(WorldClockEntry {
                        id: p.id.into(),
                        city: p.city.into(),
                        utc_offset_minutes: p.utc_offset_minutes,
                    });
                    self.adding_world_clock = false;
                    self.scroll_y = 0.0;
                    return PopupOutcome::UpdateWorldClocks(next);
                }
                PopupOutcome::None
            }
            PopupHitKind::RemoveWorldClock(idx) => {
                if idx < dock_cfg.world_clocks.len() {
                    let mut next = dock_cfg.world_clocks.clone();
                    next.remove(idx);
                    return PopupOutcome::UpdateWorldClocks(next);
                }
                PopupOutcome::None
            }
            PopupHitKind::RefreshBattery => PopupOutcome::RefreshBattery,
            PopupHitKind::OpenBatterySettings => {
                self.close_popup();
                PopupOutcome::OpenBatterySettings
            }
            PopupHitKind::MoveBatteryDevice { device_id, delta } => {
                PopupOutcome::MoveBatteryDevice { device_id, delta }
            }
            PopupHitKind::ToggleBatteryDeviceMute { device_id } => {
                PopupOutcome::ToggleBatteryDeviceMute { device_id }
            }
            PopupHitKind::ToggleBatteryDeviceHidden { device_id } => {
                PopupOutcome::ToggleBatteryDeviceHidden { device_id }
            }
            PopupHitKind::UnhideAllBatteryDevices => PopupOutcome::UnhideAllBatteryDevices,
            PopupHitKind::SelectPowerMode(mode) => PopupOutcome::SetPowerPerformanceMode(mode),
            PopupHitKind::OpenWindowsPowerSettings => {
                self.close_popup();
                PopupOutcome::OpenWindowsPowerSettings
            }
            PopupHitKind::RefreshConnectivity => PopupOutcome::RefreshConnectivity,
            PopupHitKind::SelectConnectivityTab(tab) => {
                if self.connectivity_tab != tab {
                    self.connectivity_tab = tab;
                    self.scroll_y = 0.0;
                }
                PopupOutcome::None
            }
            PopupHitKind::CopyIp(ip) => {
                copy_text_to_clipboard(&ip);
                self.copied_ip_feedback = Some((ip, Instant::now()));
                PopupOutcome::None
            }
            PopupHitKind::ScanWifi => PopupOutcome::ScanWifi,
            PopupHitKind::ToggleWifi(enabled) => PopupOutcome::ToggleWifi(enabled),
            PopupHitKind::ConnectWifi { ssid, profile_name } => {
                PopupOutcome::ConnectWifi { ssid, profile_name }
            }
            PopupHitKind::DisconnectWifi => PopupOutcome::DisconnectWifi,
            PopupHitKind::ToggleBluetooth(enabled) => PopupOutcome::ToggleBluetooth(enabled),
            PopupHitKind::OpenWindowsNetworkSettings => {
                self.close_popup();
                PopupOutcome::OpenWindowsNetworkSettings
            }
            PopupHitKind::OpenWindowsBluetoothSettings => {
                self.close_popup();
                PopupOutcome::OpenWindowsBluetoothSettings
            }
            PopupHitKind::DismissNotification(id) => PopupOutcome::DismissNotification(id),
            PopupHitKind::ClearAllNotifications => PopupOutcome::ClearAllNotifications,
            PopupHitKind::OpenNativeNotifications => {
                self.close_popup();
                PopupOutcome::OpenNativeNotifications
            }
            PopupHitKind::PowerAction(action) => {
                if action.needs_confirmation() && self.pending_power_confirm != Some(action) {
                    self.pending_power_confirm = Some(action);
                    PopupOutcome::None
                } else {
                    self.pending_power_confirm = None;
                    self.close_popup();
                    PopupOutcome::PowerAction(action)
                }
            }
            PopupHitKind::CancelPowerConfirm => {
                self.pending_power_confirm = None;
                PopupOutcome::None
            }
        }
    }

    fn seek_pos_from_x(&self, dip_x: f32) -> f64 {
        let r = self.media_seek_bar_rect;
        if r[2] > 1.0 && self.media_duration_sec > 0.0 {
            let ratio = ((dip_x - r[0]) / r[2]).clamp(0.0, 1.0) as f64;
            ratio * self.media_duration_sec
        } else {
            0.0
        }
    }

    fn apply_volume_slider_x(&self, dip_x: f32) -> AudioStatus {
        let r = self.volume_slider_rect;
        let pct = if r[2] > 1.0 {
            ((dip_x - r[0]) / r[2]).clamp(0.0, 1.0) * 100.0
        } else {
            50.0
        };
        set_master_volume(pct)
    }

    fn apply_app_volume_slider_x(&mut self, idx: usize, dip_x: f32) {
        let Some((_, r)) = self
            .app_slider_rects
            .iter()
            .find(|(i, _)| *i == idx)
            .copied()
        else {
            return;
        };
        let Some(sess) = self.audio_app_sessions.get_mut(idx) else {
            return;
        };
        let pct = if r[2] > 1.0 {
            ((dip_x - r[0]) / r[2]).clamp(0.0, 1.0) * 100.0
        } else {
            sess.volume
        };
        let target = session_target_id(sess);
        if set_app_session_volume(&target, pct) {
            sess.volume = pct;
        }
    }

    pub(crate) fn render_popup(&mut self, input: &PopupRenderContext<'_>) -> Result<bool> {
        let Some(kind) = self.open_kind else {
            return Ok(false);
        };
        let Some(surf) = self.surface.as_mut() else {
            return Ok(false);
        };
        let Some(mon) = self.monitor.as_ref() else {
            return Ok(false);
        };

        let scale = mon.scale_factor.max(0.5);
        if kind == WidgetPopupKind::Media {
            let thumb_len = input
                .media
                .thumbnail_bytes
                .as_ref()
                .map(|b| b.len())
                .unwrap_or(0);
            let sig = format!("{}:{}:{}", input.media.title, input.media.artist, thumb_len);
            if sig != self.last_album_sig {
                self.last_album_sig = sig;
                self.album_art_bmp = input.media.thumbnail_bytes.as_ref().and_then(|bytes| {
                    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
                    let (aw, ah) = img.dimensions();
                    create_bitmap_from_rgba(&surf.d2d_ctx, aw, ah, img.as_raw())
                });
            }
        }

        let sw = surf.width as f32;
        let sh = surf.height as f32;
        let pad_px = POPUP_PAD_DIP * scale;
        let cursor_px = self
            .cursor_local
            .map(|[x, y]| [x * scale, y * scale])
            .unwrap_or([sw * 0.5, sh * 0.25]);
        let mut glass = make_glass_uniforms_from_theme(
            input.tokens,
            input.accent,
            sw,
            sh,
            [
                pad_px,
                pad_px,
                (sw - pad_px * 2.0).max(20.0),
                (sh - pad_px * 2.0).max(20.0),
            ],
            input.tokens.corner_radius.min(20.0) * scale,
            input.time_sec,
            if self.cursor_local.is_some() { 0.22 } else { 0.08 },
            cursor_px,
        );
        apply_surface_opacity(&mut glass, input.tokens, input.cfg.glass.effective_popups());

        let (animating, fade, finished_closing) =
            self.transition
                .step_and_apply(surf, scale, input.dt, &mut glass);
        if finished_closing {
            self.close_immediately();
            return Ok(false);
        }
        let origin_sample = self.transition.current_sample();

        let dwrite = surf.device.dwrite_factory.clone();
        let d2d_factory = surf.device.d2d_factory.clone();
        let hits = &mut self.hits;
        hits.clear();
        let cursor = self.cursor_local;
        let album_bmp = self.album_art_bmp.as_ref();
        let audio_devices = &self.audio_devices;
        let audio_app_sessions = &self.audio_app_sessions;
        let cal_year = self.cal_year;
        let cal_month = self.cal_month;
        let adding_world_clock = self.adding_world_clock;
        let connectivity_tab = self.connectivity_tab;
        if self
            .copied_ip_feedback
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() >= Duration::from_millis(1800))
        {
            self.copied_ip_feedback = None;
        }
        let copied_ip_active = self
            .copied_ip_feedback
            .as_ref()
            .map(|(ip, _)| ip.clone());
        let pending_power_confirm = self.pending_power_confirm;
        let mut scroll_y = self.scroll_y;
        let mut max_scroll_y = self.max_scroll_y;
        let mut volume_slider_rect = self.volume_slider_rect;
        let mut app_slider_rects = std::mem::take(&mut self.app_slider_rects);
        let mut app_mixer_rect = self.app_mixer_rect;
        let mut app_mixer_scroll_y = self.app_mixer_scroll_y;
        let mut app_mixer_max_scroll_y = self.app_mixer_max_scroll_y;
        let mut media_seek_bar_rect = self.media_seek_bar_rect;
        let mut media_duration_sec = self.media_duration_sec;
        let media_seek_preview = self.media_seek_preview;

        surf.render_frame(&[glass], |ctx, dip_w, dip_h| {
            let xform_pushed = push_origin_transform(ctx, origin_sample);
            let pushed = push_opacity_layer(ctx, fade);
            let mut body = PopupDrawState {
                ctx,
                dwrite: &dwrite,
                d2d_factory: &d2d_factory,
                dip_w,
                dip_h,
                cursor,
                hits,
                scroll_y: &mut scroll_y,
                max_scroll_y: &mut max_scroll_y,
                volume_slider_rect: &mut volume_slider_rect,
                app_slider_rects: &mut app_slider_rects,
                app_mixer_rect: &mut app_mixer_rect,
                app_mixer_scroll_y: &mut app_mixer_scroll_y,
                app_mixer_max_scroll_y: &mut app_mixer_max_scroll_y,
                media_seek_bar_rect: &mut media_seek_bar_rect,
                media_duration_sec: &mut media_duration_sec,
                media_seek_preview,
            };
            match kind {
                WidgetPopupKind::Media => draw_media_popup(&mut body, input, album_bmp),
                WidgetPopupKind::Weather => draw_weather_popup(&mut body, input),
                WidgetPopupKind::System => draw_system_popup(&mut body, input),
                WidgetPopupKind::Volume => {
                    draw_volume_popup(&mut body, input, audio_devices, audio_app_sessions);
                }
                WidgetPopupKind::Clock => {
                    draw_clock_popup(&mut body, input, cal_year, cal_month, adding_world_clock);
                }
                WidgetPopupKind::Battery => {
                    draw_battery_popup(&mut body, input);
                }
                WidgetPopupKind::SystemBattery => {
                    draw_system_battery_popup(&mut body, input);
                }
                WidgetPopupKind::Connectivity => {
                    draw_connectivity_popup(
                        &mut body,
                        input,
                        connectivity_tab,
                        copied_ip_active.as_deref(),
                    );
                }
                WidgetPopupKind::Notifications => {
                    draw_notifications_popup(&mut body, input);
                }
                WidgetPopupKind::Power => {
                    draw_power_popup(&mut body, input, pending_power_confirm);
                }
            }
            pop_opacity_layer(ctx, pushed);
            pop_origin_transform(ctx, xform_pushed);
        })?;

        self.scroll_y = scroll_y;
        self.max_scroll_y = max_scroll_y;
        self.volume_slider_rect = volume_slider_rect;
        self.app_slider_rects = app_slider_rects;
        self.app_mixer_rect = app_mixer_rect;
        self.app_mixer_scroll_y = app_mixer_scroll_y;
        self.app_mixer_max_scroll_y = app_mixer_max_scroll_y;
        self.media_seek_bar_rect = media_seek_bar_rect;
        self.media_duration_sec = media_duration_sec;
        Ok(animating || copied_ip_active.is_some())
    }
}

fn copy_text_to_clipboard(text: &str) {
    unsafe {
        if OpenClipboard(None).is_ok() {
            let _ = EmptyClipboard();
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = wide.len() * 2;
            if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
                let ptr = GlobalLock(hmem);
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
                    let _ = GlobalUnlock(hmem);
                    let _ = SetClipboardData(13, windows::Win32::Foundation::HANDLE(hmem.0));
                }
            }
            let _ = CloseClipboard();
        }
    }
}

pub(super) struct PopupDrawState<'a> {
    pub(super) ctx: &'a ID2D1DeviceContext,
    pub(super) dwrite: &'a IDWriteFactory,
    pub(super) d2d_factory: &'a ID2D1Factory1,
    pub(super) dip_w: f32,
    pub(super) dip_h: f32,
    pub(super) cursor: Option<[f32; 2]>,
    pub(super) hits: &'a mut Vec<PopupHit>,
    pub(super) scroll_y: &'a mut f32,
    pub(super) max_scroll_y: &'a mut f32,
    pub(super) volume_slider_rect: &'a mut [f32; 4],
    pub(super) app_slider_rects: &'a mut Vec<(usize, [f32; 4])>,
    pub(super) app_mixer_rect: &'a mut [f32; 4],
    pub(super) app_mixer_scroll_y: &'a mut f32,
    pub(super) app_mixer_max_scroll_y: &'a mut f32,
    pub(super) media_seek_bar_rect: &'a mut [f32; 4],
    pub(super) media_duration_sec: &'a mut f64,
    pub(super) media_seek_preview: Option<f64>,
}

pub(super) fn pt_in(x: f32, y: f32, r: [f32; 4]) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

pub(super) fn header_button_width(label: &str) -> f32 {
    ((label.chars().count() as f32) * 6.8 + 18.0).clamp(58.0, 128.0)
}

pub(super) fn layout_header_buttons(
    px: f32,
    py: f32,
    pw: f32,
    labels: &[&str],
) -> (f32, Vec<[f32; 4]>) {
    if labels.is_empty() {
        return (pw, Vec::new());
    }
    let gap = 6.0;
    let widths: Vec<f32> = labels.iter().map(|lbl| header_button_width(lbl)).collect();
    let total_btns_w: f32 =
        widths.iter().sum::<f32>() + gap * (widths.len().saturating_sub(1) as f32);
    let title_w = (pw - total_btns_w - 10.0).max(40.0);

    let mut rects = vec![[0.0; 4]; labels.len()];
    let mut right = px + pw;
    for (idx, w) in widths.into_iter().enumerate().rev() {
        right -= w;
        rects[idx] = [right, py - 1.0, w, 22.0];
        right -= gap;
    }
    (title_w, rects)
}

pub(super) fn draw_popup_header_actions(
    s: &mut PopupDrawState<'_>,
    tokens: &ThemeTokens,
    title: &str,
    actions: &[(&str, PopupHitKind)],
) -> (f32, f32, f32, f32) {
    let px = POPUP_PAD_DIP + 14.0;
    let py = POPUP_PAD_DIP + 12.0;
    let pw = (s.dip_w - (POPUP_PAD_DIP + 14.0) * 2.0).max(120.0);
    let ph = (s.dip_h - (POPUP_PAD_DIP + 12.0) * 2.0).max(120.0);

    let labels: Vec<&str> = actions.iter().map(|(lbl, _)| *lbl).collect();
    let (title_w, btn_rects) = layout_header_buttons(px, py, pw, &labels);

    draw_text(
        s.ctx,
        s.dwrite,
        title,
        [px, py, title_w, 20.0],
        13.2,
        600,
        tokens.text_primary,
        false,
        true,
    );

    for ((lbl, hit_kind), btn) in actions.iter().zip(btn_rects) {
        let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, btn));
        draw_glass_pill(
            s.ctx,
            btn,
            8.0,
            surface_fill(tokens, if hov { 0.14 } else { 0.08 }),
            hairline_color(tokens, 0.20),
            0.75,
        );
        draw_text_centered(s.ctx, s.dwrite, lbl, btn, 10.4, 600, tokens.text_primary);
        s.hits.push(PopupHit {
            rect: btn,
            kind: hit_kind.clone(),
        });
    }

    (px, py + 26.0, pw, ph - 26.0)
}

pub(super) fn draw_popup_header(
    s: &mut PopupDrawState<'_>,
    tokens: &ThemeTokens,
    title: &str,
    right_btn: Option<(&str, PopupHitKind)>,
) -> (f32, f32, f32, f32) {
    match right_btn {
        Some((lbl, hit_kind)) => draw_popup_header_actions(s, tokens, title, &[(lbl, hit_kind)]),
        None => draw_popup_header_actions(s, tokens, title, &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniglass_core::DockPosition;

    #[test]
    fn calendar_month_grid_places_days_accurately() {
        // Dec 1, 2026 is a Tuesday -> slot 1 (0=Mon, 1=Tue); Dec has 31 days.
        let cells = calendar_month_cells(2026, 12);
        assert_eq!(cells[0], None);
        assert_eq!(cells[1], Some(1));
        assert_eq!(cells[2], Some(2));
        assert_eq!(cells[31], Some(31));
        assert_eq!(cells[32], None);
        // Feb 2024 leap year check
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
    }

    #[test]
    fn world_clock_time_applies_utc_offset_and_day_rollover() {
        // 20:30 UTC + 9h (Tokyo) = 05:30 Tomorrow
        let (tokyo, tag_next) = format_world_clock_time(20, 30, 0, 540, true);
        assert_eq!(tokyo, "05:30");
        assert_eq!(tag_next, "Tomorrow");

        // 02:15 UTC - 5h (New York) = 21:15 Yesterday (09:15 PM)
        let (ny, tag_prev) = format_world_clock_time(2, 15, 0, -300, false);
        assert_eq!(ny, "09:15 PM");
        assert_eq!(tag_prev, "Yesterday");
    }

    #[test]
    fn popup_anchor_clamps_within_monitor_bounds() {
        let mon = MonitorInfo {
            id: "M1".into(),
            is_primary: true,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            work_x: 0,
            work_y: 0,
            work_width: 1920,
            work_height: 1080,
            dpi_x: 96,
            dpi_y: 96,
            scale_factor: 1.0,
            refresh_hz: 60,
            is_portrait: false,
            hmonitor_raw: 0,
        };
        let dock_rect = DockRect {
            x: 100,
            y: 1008,
            width: 1720,
            height: 72,
        };
        let pl = compute_flyout_placement(
            &mon,
            DockPosition::Bottom,
            dock_rect,
            1700.0,
            30.0,
            344.0,
            386.0,
            10.0,
        );
        assert!(pl.x >= mon.x + 8);
        assert!(pl.x + pl.width <= mon.x + mon.width - 8);
        assert!(pl.y >= mon.y + 8);
        assert!(pl.y + pl.height <= mon.y + mon.height);
    }

    #[test]
    fn widget_popup_suppresses_immediate_reopen_for_same_kind_only() {
        let mut popup = DockWidgetPopup {
            open_kind: Some(WidgetPopupKind::Volume),
            monitor_id: "DISPLAY1".into(),
            ..Default::default()
        };
        popup.close_popup();

        assert!(popup.should_suppress_reopen(WidgetPopupKind::Volume, "DISPLAY1"));
        assert!(!popup.should_suppress_reopen(WidgetPopupKind::Clock, "DISPLAY1"));
        assert!(!popup.should_suppress_reopen(WidgetPopupKind::Volume, "DISPLAY2"));

        popup.closed_at = Some(Instant::now() - Duration::from_millis(320));
        assert!(!popup.should_suppress_reopen(WidgetPopupKind::Volume, "DISPLAY1"));
    }

    #[test]
    fn header_buttons_layout_without_overlap_for_long_localized_labels() {
        let px = 22.0;
        let py = 20.0;
        let pw = 300.0;

        for pair in [["Settings", "Actualizar"], ["Ajustes", "Actualizar"]] {
            let (title_w, rects) = layout_header_buttons(px, py, pw, &pair);
            assert_eq!(rects.len(), 2);
            let left_btn = rects[0];
            let right_btn = rects[1];

            assert!(left_btn[0] >= px + title_w + 10.0 - 0.01);
            assert!(left_btn[0] + left_btn[2] + 6.0 <= right_btn[0] + 0.01);
            assert!((right_btn[0] + right_btn[2] - (px + pw)).abs() < 0.01);
            assert!(left_btn[0] >= px);
        }
    }
}
