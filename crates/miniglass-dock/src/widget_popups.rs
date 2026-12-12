use anyhow::Result;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
};
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowRect, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
};

use miniglass_core::{
    current_windows_username, format_estimated_time, get_master_volume, list_audio_output_devices,
    seek_media_position, send_media_action, set_default_audio_output_device, set_master_volume,
    toggle_master_mute, AudioOutputDevice, AudioStatus, BatterySnapshot, ConnectivitySnapshot,
    DockConfig, DockPosition, HardwareSnapshot, LyricsState, LyricsStatus, MediaAction,
    MediaSnapshot, MiniGlassConfig, MonitorInfo, NetworkKind, PowerAction, PowerPerformanceMode,
    SystemBatteryStatus, ThemeTokens, WeatherSnapshot, WorldClockEntry,
};
use miniglass_render::surface::make_glass_uniforms_from_theme;
use miniglass_render::{
    apply_surface_opacity, battery_status_color, create_bitmap_from_rgba, draw_battery_meter,
    draw_battery_sparkline, draw_bluetooth_icon, draw_charging_bolt_icon, draw_ethernet_icon,
    draw_glass_pill, draw_hairline_h, draw_hairline_v, draw_media_glyph, draw_peripheral_icon,
    draw_power_action_icon, draw_progress_bar, draw_speaker_icon, draw_text, draw_text_centered,
    draw_toggle_switch, draw_wifi_icon, hairline_color, surface_fill, CompositionSurface,
    MediaGlyph, PowerGlyph, RenderDevice, SharedBackdrop, WindowPlacement,
};

use crate::layout::DockRect;
use crate::widgets_render::{
    compute_flyout_placement, draw_rounded_album_art, draw_weather_icon, force_foreground,
    make_deactivate_callback, pop_opacity_layer, push_opacity_layer, FlyoutTransition,
};

const POPUP_PAD_DIP: f32 = 10.0;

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
    Power,
}

impl WidgetPopupKind {
    fn dimensions_dip(self) -> (f32, f32) {
        match self {
            Self::Media => (344.0, 368.0),
            Self::Weather => (344.0, 386.0),
            Self::System => (344.0, 392.0),
            Self::Volume => (320.0, 324.0),
            Self::Clock => (344.0, 436.0),
            Self::Battery => (352.0, 416.0),
            Self::SystemBattery => (328.0, 366.0),
            Self::Connectivity => (348.0, 476.0),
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
    PowerAction(PowerAction),
}

#[derive(Debug, Clone)]
enum PopupHitKind {
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    MediaSeek,
    RefreshWeather,
    ToggleMute,
    VolumeSlider,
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
    PowerAction(PowerAction),
    CancelPowerConfirm,
}

#[derive(Debug, Clone)]
struct PopupHit {
    rect: [f32; 4],
    kind: PopupHitKind,
}

struct WorldCityPreset {
    id: &'static str,
    city: &'static str,
    utc_offset_minutes: i32,
}

const WORLD_CITY_PRESETS: &[WorldCityPreset] = &[
    WorldCityPreset { id: "utc", city: "UTC", utc_offset_minutes: 0 },
    WorldCityPreset { id: "london", city: "London", utc_offset_minutes: 0 },
    WorldCityPreset { id: "madrid", city: "Madrid", utc_offset_minutes: 60 },
    WorldCityPreset { id: "paris", city: "Paris", utc_offset_minutes: 60 },
    WorldCityPreset { id: "berlin", city: "Berlin", utc_offset_minutes: 60 },
    WorldCityPreset { id: "dubai", city: "Dubai", utc_offset_minutes: 240 },
    WorldCityPreset { id: "tokyo", city: "Tokyo", utc_offset_minutes: 540 },
    WorldCityPreset { id: "seoul", city: "Seoul", utc_offset_minutes: 540 },
    WorldCityPreset { id: "singapore", city: "Singapore", utc_offset_minutes: 480 },
    WorldCityPreset { id: "sydney", city: "Sydney", utc_offset_minutes: 660 },
    WorldCityPreset { id: "ny", city: "New York", utc_offset_minutes: -300 },
    WorldCityPreset { id: "la", city: "Los Angeles", utc_offset_minutes: -480 },
    WorldCityPreset { id: "cdmx", city: "Mexico City", utc_offset_minutes: -360 },
    WorldCityPreset { id: "sao", city: "Sao Paulo", utc_offset_minutes: -180 },
];

pub struct DockWidgetPopup {
    open_kind: Option<WidgetPopupKind>,
    monitor_id: String,
    surface: Option<CompositionSurface>,
    monitor: Option<MonitorInfo>,
    hits: Vec<PopupHit>,
    cursor_local: Option<[f32; 2]>,
    scroll_y: f32,
    max_scroll_y: f32,
    dragging_volume: bool,
    volume_slider_rect: [f32; 4],
    dragging_media_seek: bool,
    media_seek_bar_rect: [f32; 4],
    media_duration_sec: f64,
    media_seek_preview: Option<f64>,
    last_live_seek_sec: f64,
    audio_devices: Vec<AudioOutputDevice>,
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
            dragging_media_seek: false,
            media_seek_bar_rect: [0.0; 4],
            media_duration_sec: 0.0,
            media_seek_preview: None,
            last_live_seek_sec: 0.0,
            audio_devices: Vec::new(),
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
            if kind == WidgetPopupKind::Volume && self.volume_slider_rect[2] > 1.0 && dip_y < 145.0
            {
                let cur = get_master_volume();
                let step = (wheel_delta as f32 / 120.0) * 4.0;
                let st = set_master_volume(cur.volume_percent + step);
                return PopupOutcome::VolumeChanged(st);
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
            PopupHitKind::SelectAudioDevice(idx) => {
                if let Some(dev) = self.audio_devices.get(idx).cloned() {
                    if set_default_audio_output_device(&dev.id) {
                        self.audio_devices = list_audio_output_devices();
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

        let dwrite = surf.device.dwrite_factory.clone();
        let d2d_factory = surf.device.d2d_factory.clone();
        let hits = &mut self.hits;
        hits.clear();
        let cursor = self.cursor_local;
        let album_bmp = self.album_art_bmp.as_ref();
        let audio_devices = &self.audio_devices;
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
        let mut media_seek_bar_rect = self.media_seek_bar_rect;
        let mut media_duration_sec = self.media_duration_sec;
        let media_seek_preview = self.media_seek_preview;

        surf.render_frame(&[glass], |ctx, dip_w, dip_h| {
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
                media_seek_bar_rect: &mut media_seek_bar_rect,
                media_duration_sec: &mut media_duration_sec,
                media_seek_preview,
            };
            match kind {
                WidgetPopupKind::Media => draw_media_popup(&mut body, input, album_bmp),
                WidgetPopupKind::Weather => draw_weather_popup(&mut body, input),
                WidgetPopupKind::System => draw_system_popup(&mut body, input),
                WidgetPopupKind::Volume => draw_volume_popup(&mut body, input, audio_devices),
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
                WidgetPopupKind::Power => {
                    draw_power_popup(&mut body, input, pending_power_confirm);
                }
            }
            pop_opacity_layer(ctx, pushed);
        })?;

        self.scroll_y = scroll_y;
        self.max_scroll_y = max_scroll_y;
        self.volume_slider_rect = volume_slider_rect;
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

struct PopupDrawState<'a> {
    ctx: &'a ID2D1DeviceContext,
    dwrite: &'a IDWriteFactory,
    d2d_factory: &'a ID2D1Factory1,
    dip_w: f32,
    dip_h: f32,
    cursor: Option<[f32; 2]>,
    hits: &'a mut Vec<PopupHit>,
    scroll_y: &'a mut f32,
    max_scroll_y: &'a mut f32,
    volume_slider_rect: &'a mut [f32; 4],
    media_seek_bar_rect: &'a mut [f32; 4],
    media_duration_sec: &'a mut f64,
    media_seek_preview: Option<f64>,
}

fn pt_in(x: f32, y: f32, r: [f32; 4]) -> bool {
    x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]
}

fn format_mm_ss(sec: f64) -> String {
    let s = sec.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn draw_popup_header(
    s: &mut PopupDrawState<'_>,
    tokens: &ThemeTokens,
    title: &str,
    right_btn: Option<(&str, PopupHitKind)>,
) -> (f32, f32, f32, f32) {
    let px = POPUP_PAD_DIP + 14.0;
    let py = POPUP_PAD_DIP + 12.0;
    let pw = (s.dip_w - (POPUP_PAD_DIP + 14.0) * 2.0).max(120.0);
    let ph = (s.dip_h - (POPUP_PAD_DIP + 12.0) * 2.0).max(120.0);

    draw_text(
        s.ctx,
        s.dwrite,
        title,
        [px, py, pw - 96.0, 20.0],
        13.2,
        600,
        tokens.text_primary,
        false,
        true,
    );

    if let Some((lbl, hit_kind)) = right_btn {
        let btn_w = ((lbl.len() as f32) * 6.8 + 18.0).clamp(58.0, 128.0);
        let btn = [px + pw - btn_w, py - 1.0, btn_w, 22.0];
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
            kind: hit_kind,
        });
    }

    (px, py + 26.0, pw, ph - 26.0)
}

fn draw_media_popup(
    s: &mut PopupDrawState<'_>,
    input: &PopupRenderContext<'_>,
    album_bmp: Option<&ID2D1Bitmap1>,
) {
    let (px, py, pw, ph) = draw_popup_header(s, input.tokens, "Now Playing", None);
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    let card_h = 128.0;
    draw_glass_pill(s.ctx, [px, py, pw, card_h], 14.0, soft, line, 0.8);

    let art_r = [px + 10.0, py + 10.0, 74.0, 74.0];
    draw_rounded_album_art(
        s.ctx,
        s.d2d_factory,
        art_r,
        12.0,
        input.tokens,
        accent,
        album_bmp,
        input.media.is_playing,
    );

    let tx = px + 94.0;
    let tw = (pw - 104.0).max(80.0);
    if input.media.active && !input.media.title.is_empty() {
        draw_text(
            s.ctx,
            s.dwrite,
            &input.media.title,
            [tx, py + 11.0, tw, 20.0],
            13.6,
            600,
            pri,
            false,
            true,
        );
        let artist_txt = if input.media.artist.trim().is_empty() {
            "Unknown Artist"
        } else {
            &input.media.artist
        };
        draw_text(
            s.ctx,
            s.dwrite,
            artist_txt,
            [tx, py + 32.0, tw, 16.0],
            11.4,
            500,
            sec,
            false,
            true,
        );
        if !input.media.album.trim().is_empty() {
            draw_text(
                s.ctx,
                s.dwrite,
                &input.media.album,
                [tx, py + 49.0, tw, 15.0],
                10.2,
                400,
                [sec[0], sec[1], sec[2], 0.72],
                false,
                true,
            );
        }

        // Transport controls row inside right side of card
        let prev_r = [tx, py + 66.0, 28.0, 24.0];
        let play_r = [tx + 34.0, py + 65.0, 34.0, 26.0];
        let next_r = [tx + 74.0, py + 66.0, 28.0, 24.0];
        draw_glass_pill(
            s.ctx,
            prev_r,
            8.0,
            surface_fill(
                input.tokens,
                if s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, prev_r)) {
                    0.16
                } else {
                    0.07
                },
            ),
            [0.0; 4],
            0.0,
        );
        draw_glass_pill(
            s.ctx,
            play_r,
            9.0,
            [accent[0], accent[1], accent[2], 0.24],
            [accent[0], accent[1], accent[2], 0.40],
            0.8,
        );
        draw_glass_pill(
            s.ctx,
            next_r,
            8.0,
            surface_fill(
                input.tokens,
                if s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, next_r)) {
                    0.16
                } else {
                    0.07
                },
            ),
            [0.0; 4],
            0.0,
        );
        draw_media_glyph(s.ctx, s.d2d_factory, prev_r, MediaGlyph::Prev, pri);
        draw_media_glyph(
            s.ctx,
            s.d2d_factory,
            play_r,
            if input.media.is_playing {
                MediaGlyph::Pause
            } else {
                MediaGlyph::Play
            },
            pri,
        );
        draw_media_glyph(s.ctx, s.d2d_factory, next_r, MediaGlyph::Next, pri);
        s.hits.push(PopupHit {
            rect: prev_r,
            kind: PopupHitKind::MediaPrev,
        });
        s.hits.push(PopupHit {
            rect: play_r,
            kind: PopupHitKind::MediaPlayPause,
        });
        s.hits.push(PopupHit {
            rect: next_r,
            kind: PopupHitKind::MediaNext,
        });
    } else {
        draw_text(
            s.ctx,
            s.dwrite,
            "Nothing Playing",
            [tx, py + 22.0, tw, 20.0],
            13.2,
            600,
            pri,
            false,
            false,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            "Start playback on Spotify or browser",
            [tx, py + 44.0, tw, 16.0],
            10.8,
            400,
            sec,
            false,
            true,
        );
    }

    // Progress bar inside card bottom (click or drag to seek)
    let bar_x = px + 12.0;
    let bar_w = pw - 24.0;
    let bar_y = py + 102.0;
    let live_pos = s
        .media_seek_preview
        .unwrap_or_else(|| input.media.live_position_sec())
        .max(0.0);
    let can_seek = input.media.active && input.media.duration_sec > 0.5;
    let prog = if can_seek {
        (live_pos / input.media.duration_sec).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    *s.media_seek_bar_rect = [bar_x, bar_y, bar_w, 4.5];
    *s.media_duration_sec = input.media.duration_sec;

    draw_glass_pill(
        s.ctx,
        [bar_x, bar_y, bar_w, 4.5],
        2.25,
        surface_fill(input.tokens, 0.14),
        [0.0; 4],
        0.0,
    );
    let filled_w = if prog > 0.005 {
        let w = (bar_w * prog).max(4.5);
        draw_glass_pill(
            s.ctx,
            [bar_x, bar_y, w, 4.5],
            2.25,
            accent,
            [0.0; 4],
            0.0,
        );
        w
    } else {
        0.0
    };
    if can_seek {
        let hit_r = [bar_x, bar_y - 7.0, bar_w, 18.5];
        let hovering_seek = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, hit_r));
        let kd = if hovering_seek || s.media_seek_preview.is_some() {
            10.0
        } else {
            7.5
        };
        let kx = (bar_x + filled_w - kd * 0.5).clamp(bar_x, bar_x + bar_w - kd);
        let ky = bar_y + (4.5 - kd) * 0.5;
        draw_glass_pill(
            s.ctx,
            [kx, ky, kd, kd],
            kd * 0.5,
            [0.98, 0.99, 1.0, 0.96],
            [0.0; 4],
            0.0,
        );
        s.hits.push(PopupHit {
            rect: hit_r,
            kind: PopupHitKind::MediaSeek,
        });
    }
    draw_text(
        s.ctx,
        s.dwrite,
        &format_mm_ss(live_pos),
        [bar_x, bar_y + 7.0, 52.0, 14.0],
        9.6,
        500,
        sec,
        false,
        false,
    );
    draw_text(
        s.ctx,
        s.dwrite,
        &format_mm_ss(input.media.duration_sec),
        [bar_x + bar_w - 52.0, bar_y + 7.0, 52.0, 14.0],
        9.6,
        500,
        sec,
        true,
        false,
    );

    // Lyrics card below
    let ly_y = py + card_h + 10.0;
    let ly_h = (py + ph - ly_y).max(80.0);
    draw_glass_pill(s.ctx, [px, ly_y, pw, ly_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        if input.lyrics.is_synced {
            "Synced Lyrics"
        } else {
            "Lyrics"
        },
        [px + 12.0, ly_y + 8.0, pw - 24.0, 16.0],
        10.6,
        600,
        sec,
        false,
        false,
    );
    draw_hairline_h(s.ctx, px + 12.0, ly_y + 27.0, pw - 24.0, line);

    let body_y = ly_y + 33.0;
    let body_h = (ly_h - 40.0).max(40.0);
    let body_w = pw - 24.0;

    if !input.media.active || input.media.title.is_empty() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Play a track to see live lyrics",
            [px + 12.0, body_y, body_w, body_h],
            11.8,
            500,
            sec,
        );
        return;
    }

    if input.lyrics.is_synced && !input.lyrics.lines.is_empty() {
        let cur_idx = input.lyrics.active_index.unwrap_or(0);
        let start = cur_idx.saturating_sub(1);
        let mut cy = body_y + 2.0;
        for offset in 0..5usize {
            let idx = start + offset;
            let Some(l) = input.lyrics.lines.get(idx) else {
                break;
            };
            let is_cur = idx == cur_idx && input.lyrics.active_index.is_some();
            let row_h = if is_cur { 34.0 } else { 25.0 };
            if cy + row_h > body_y + body_h {
                break;
            }
            if is_cur {
                draw_glass_pill(
                    s.ctx,
                    [px + 8.0, cy, pw - 16.0, row_h],
                    9.0,
                    [accent[0], accent[1], accent[2], 0.18],
                    [accent[0], accent[1], accent[2], 0.34],
                    0.75,
                );
                draw_text(
                    s.ctx,
                    s.dwrite,
                    &l.text,
                    [px + 16.0, cy + 6.0, body_w - 8.0, row_h - 8.0],
                    12.6,
                    700,
                    pri,
                    false,
                    true,
                );
            } else {
                let alpha = if idx < cur_idx {
                    0.42
                } else {
                    match idx - cur_idx {
                        1 => 0.74,
                        2 => 0.54,
                        _ => 0.38,
                    }
                };
                draw_text(
                    s.ctx,
                    s.dwrite,
                    &l.text,
                    [px + 14.0, cy + 4.0, body_w - 4.0, row_h - 4.0],
                    11.0,
                    500,
                    [pri[0], pri[1], pri[2], alpha],
                    false,
                    true,
                );
            }
            cy += row_h + 3.0;
        }
    } else if !input.lyrics.plain_lines.is_empty() {
        let line_h = 20.0;
        let total_h = input.lyrics.plain_lines.len() as f32 * line_h;
        *s.max_scroll_y = (total_h - body_h).max(0.0);
        *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);
        for (i, txt) in input.lyrics.plain_lines.iter().enumerate() {
            let y = body_y + i as f32 * line_h - *s.scroll_y;
            if y + line_h < body_y || y > body_y + body_h - 14.0 {
                continue;
            }
            draw_text(
                s.ctx,
                s.dwrite,
                txt,
                [px + 12.0, y, body_w, line_h],
                11.0,
                400,
                [pri[0], pri[1], pri[2], 0.85],
                false,
                true,
            );
        }
    } else {
        let msg = match input.lyrics.status {
            LyricsStatus::Loading => "Searching lyrics on LRCLIB...",
            LyricsStatus::NotFound => "No lyrics found for this track",
            _ => "Waiting for lyrics...",
        };
        draw_text_centered(
            s.ctx,
            s.dwrite,
            msg,
            [px + 12.0, body_y, body_w, body_h],
            11.8,
            500,
            sec,
        );
    }
}

fn draw_weather_popup(s: &mut PopupDrawState<'_>, input: &PopupRenderContext<'_>) {
    let w = input.weather;
    let loc_title = if w.location.trim().is_empty() {
        "Weather Forecast"
    } else {
        w.location.as_str()
    };
    let (px, py, pw, _) = draw_popup_header(
        s,
        input.tokens,
        loc_title,
        Some(("Refresh", PopupHitKind::RefreshWeather)),
    );
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    let hero_h = 88.0;
    draw_glass_pill(s.ctx, [px, py, pw, hero_h], 14.0, soft, line, 0.8);
    draw_weather_icon(
        s.ctx,
        s.d2d_factory,
        [px + 14.0, py + 17.0, 52.0, 52.0],
        w.condition,
        w.is_day,
        accent,
        pri,
    );
    draw_text(
        s.ctx,
        s.dwrite,
        &w.temp_label(),
        [px + 76.0, py + 12.0, 108.0, 38.0],
        28.0,
        700,
        pri,
        false,
        false,
    );
    let cond_lbl = if w.available {
        format!(
            "{} · {}",
            w.condition.label(),
            if w.is_day { "Day" } else { "Night" }
        )
    } else {
        "Fetching forecast...".into()
    };
    draw_text(
        s.ctx,
        s.dwrite,
        &cond_lbl,
        [px + 76.0, py + 52.0, pw - 90.0, 18.0],
        11.8,
        500,
        sec,
        false,
        true,
    );
    if w.available {
        let stats = format!(
            "Feels {}° · {}% · {:.0} km/h",
            w.apparent_temperature.round() as i32,
            w.humidity,
            w.wind_kmh
        );
        draw_text(
            s.ctx,
            s.dwrite,
            &stats,
            [px + 168.0, py + 21.0, pw - 180.0, 18.0],
            10.4,
            500,
            sec,
            true,
            true,
        );
    }

    // Hourly forecast strip
    let hr_y = py + hero_h + 10.0;
    let hr_h = 84.0;
    draw_glass_pill(s.ctx, [px, hr_y, pw, hr_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        "Hourly",
        [px + 12.0, hr_y + 7.0, 120.0, 14.0],
        10.2,
        600,
        sec,
        false,
        false,
    );
    let hr_count = w.hourly.len().min(6);
    if hr_count > 0 {
        let col_w = (pw - 16.0) / hr_count as f32;
        for (i, h) in w.hourly.iter().take(hr_count).enumerate() {
            let cx = px + 8.0 + i as f32 * col_w;
            draw_text_centered(
                s.ctx,
                s.dwrite,
                &h.hour_label,
                [cx, hr_y + 23.0, col_w, 14.0],
                9.6,
                500,
                sec,
            );
            draw_weather_icon(
                s.ctx,
                s.d2d_factory,
                [cx + (col_w - 20.0) * 0.5, hr_y + 39.0, 20.0, 20.0],
                h.condition,
                h.is_day,
                accent,
                pri,
            );
            draw_text_centered(
                s.ctx,
                s.dwrite,
                &format!("{}°", h.temperature.round() as i32),
                [cx, hr_y + 62.0, col_w, 16.0],
                11.0,
                600,
                pri,
            );
        }
    } else {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Hourly data updates momentarily...",
            [px + 12.0, hr_y + 28.0, pw - 24.0, 44.0],
            11.0,
            500,
            sec,
        );
    }

    // 5-Day Forecast
    let dy_y = hr_y + hr_h + 10.0;
    let dy_h = 152.0;
    draw_glass_pill(s.ctx, [px, dy_y, pw, dy_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        "5-Day Forecast",
        [px + 12.0, dy_y + 7.0, 140.0, 14.0],
        10.2,
        600,
        sec,
        false,
        false,
    );

    if w.daily.is_empty() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Forecast loading...",
            [px + 12.0, dy_y + 28.0, pw - 24.0, 110.0],
            11.2,
            500,
            sec,
        );
        return;
    }

    let global_min = w
        .daily
        .iter()
        .map(|d| d.temp_min)
        .fold(f32::INFINITY, f32::min);
    let global_max = w
        .daily
        .iter()
        .map(|d| d.temp_max)
        .fold(f32::NEG_INFINITY, f32::max);
    let span = (global_max - global_min).max(1.0);

    for (i, d) in w.daily.iter().take(5).enumerate() {
        let ry = dy_y + 26.0 + i as f32 * 24.0;
        draw_text(
            s.ctx,
            s.dwrite,
            &d.day_label,
            [px + 12.0, ry + 3.0, 56.0, 18.0],
            11.2,
            if i == 0 { 600 } else { 500 },
            pri,
            false,
            false,
        );
        draw_weather_icon(
            s.ctx,
            s.d2d_factory,
            [px + 72.0, ry + 2.0, 18.0, 18.0],
            d.condition,
            true,
            accent,
            pri,
        );
        if d.precip_prob > 0 {
            draw_text(
                s.ctx,
                s.dwrite,
                &format!("{}%", d.precip_prob),
                [px + 94.0, ry + 3.0, 34.0, 16.0],
                9.8,
                600,
                [accent[0].max(0.45), accent[1].max(0.75), 1.0, 0.95],
                false,
                false,
            );
        }
        draw_text(
            s.ctx,
            s.dwrite,
            &format!("{}°", d.temp_min.round() as i32),
            [px + 132.0, ry + 3.0, 34.0, 18.0],
            10.8,
            500,
            sec,
            true,
            false,
        );

        let bar_x = px + 174.0;
        let bar_w = (pw - 224.0).max(40.0);
        let bar_y = ry + 9.0;
        draw_glass_pill(
            s.ctx,
            [bar_x, bar_y, bar_w, 4.5],
            2.25,
            surface_fill(input.tokens, 0.14),
            [0.0; 4],
            0.0,
        );
        let lo_frac = ((d.temp_min - global_min) / span).clamp(0.0, 1.0);
        let hi_frac = ((d.temp_max - global_min) / span).clamp(lo_frac, 1.0);
        let fill_x = bar_x + bar_w * lo_frac;
        let fill_w = (bar_w * (hi_frac - lo_frac)).max(6.0);
        draw_glass_pill(
            s.ctx,
            [fill_x, bar_y, fill_w, 4.5],
            2.25,
            accent,
            [0.0; 4],
            0.0,
        );

        draw_text(
            s.ctx,
            s.dwrite,
            &format!("{}°", d.temp_max.round() as i32),
            [px + pw - 44.0, ry + 3.0, 32.0, 18.0],
            11.0,
            600,
            pri,
            true,
            false,
        );
    }
}

fn draw_system_popup(s: &mut PopupDrawState<'_>, input: &PopupRenderContext<'_>) {
    let (px, py, pw, ph) = draw_popup_header(s, input.tokens, "System Telemetry", None);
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
            hw.gpu_temp_c
                .map(|t| format!("{t}°C"))
                .or_else(|| hw.gpu_percent.map(|g| format!("{g:.0}%")))
                .unwrap_or_else(|| "--".into()),
            match (hw.gpu_percent, hw.gpu_vram_used_gb, hw.gpu_vram_total_gb) {
                (Some(g), Some(u), Some(tot)) => format!("{g:.0}% · {u:.1}/{tot:.0} GB"),
                (Some(g), _, _) => format!("Load {g:.0}%"),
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

fn draw_volume_popup(
    s: &mut PopupDrawState<'_>,
    input: &PopupRenderContext<'_>,
    devices: &[AudioOutputDevice],
) {
    let mute_lbl = if input.audio.muted { "Unmute" } else { "Mute" };
    let (px, py, pw, ph) = draw_popup_header(
        s,
        input.tokens,
        "Audio & Output",
        Some((mute_lbl, PopupHitKind::ToggleMute)),
    );
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    let card_h = 74.0;
    draw_glass_pill(s.ctx, [px, py, pw, card_h], 14.0, soft, line, 0.8);
    draw_speaker_icon(
        s.ctx,
        s.d2d_factory,
        [px + 12.0, py + 12.0, 20.0, 20.0],
        if input.audio.muted { sec } else { accent },
        input.audio.muted,
    );
    draw_text(
        s.ctx,
        s.dwrite,
        if input.audio.muted {
            "Muted"
        } else {
            "Master Volume"
        },
        [px + 40.0, py + 13.0, 140.0, 18.0],
        12.0,
        600,
        pri,
        false,
        false,
    );
    draw_text(
        s.ctx,
        s.dwrite,
        &format!("{:.0}%", input.audio.volume_percent),
        [px + pw - 68.0, py + 12.0, 56.0, 20.0],
        13.2,
        700,
        pri,
        true,
        false,
    );

    let slider_x = px + 14.0;
    let slider_w = (pw - 28.0).max(80.0);
    let slider_hit = [slider_x, py + 38.0, slider_w, 26.0];
    *s.volume_slider_rect = slider_hit;
    s.hits.push(PopupHit {
        rect: slider_hit,
        kind: PopupHitKind::VolumeSlider,
    });

    let track_y = py + 48.0;
    draw_glass_pill(
        s.ctx,
        [slider_x, track_y, slider_w, 6.0],
        3.0,
        surface_fill(input.tokens, 0.16),
        [0.0; 4],
        0.0,
    );
    let frac = (input.audio.volume_percent / 100.0).clamp(0.0, 1.0);
    let fill_col = if input.audio.muted { sec } else { accent };
    if frac > 0.01 {
        draw_glass_pill(
            s.ctx,
            [slider_x, track_y, (slider_w * frac).max(6.0), 6.0],
            3.0,
            fill_col,
            [0.0; 4],
            0.0,
        );
    }
    let thumb_x = (slider_x + slider_w * frac - 7.5).clamp(slider_x - 2.0, slider_x + slider_w - 13.0);
    draw_glass_pill(
        s.ctx,
        [thumb_x, track_y - 4.5, 15.0, 15.0],
        7.5,
        pri,
        [accent[0], accent[1], accent[2], 0.45],
        1.0,
    );

    // Output devices list
    let dev_y = py + card_h + 10.0;
    let dev_h = (py + ph - dev_y).max(90.0);
    draw_glass_pill(s.ctx, [px, dev_y, pw, dev_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        &format!("Output Devices ({})", devices.len()),
        [px + 12.0, dev_y + 8.0, pw - 24.0, 15.0],
        10.4,
        600,
        sec,
        false,
        false,
    );
    draw_hairline_h(s.ctx, px + 12.0, dev_y + 27.0, pw - 24.0, line);

    let list_y = dev_y + 33.0;
    let list_h = (dev_h - 40.0).max(40.0);
    let row_h = 34.0;
    *s.max_scroll_y = (devices.len() as f32 * row_h - list_h).max(0.0);
    *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

    if devices.is_empty() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "No active output devices",
            [px + 12.0, list_y, pw - 24.0, list_h],
            11.0,
            500,
            sec,
        );
        return;
    }

    for (i, d) in devices.iter().enumerate() {
        let ry = list_y + i as f32 * row_h - *s.scroll_y;
        if ry + row_h < list_y || ry > list_y + list_h - 10.0 {
            continue;
        }
        let rr = [px + 8.0, ry, pw - 16.0, row_h - 4.0];
        let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, rr));
        let fill = if d.is_default {
            [accent[0], accent[1], accent[2], 0.18]
        } else if hov {
            surface_fill(input.tokens, 0.12)
        } else {
            surface_fill(input.tokens, 0.04)
        };
        let border = if d.is_default {
            [accent[0], accent[1], accent[2], 0.38]
        } else {
            [0.0; 4]
        };
        draw_glass_pill(s.ctx, rr, 9.0, fill, border, 0.8);
        if d.is_default {
            draw_glass_pill(
                s.ctx,
                [rr[0] + 9.0, rr[1] + (rr[3] - 7.0) * 0.5, 7.0, 7.0],
                3.5,
                accent,
                [0.0; 4],
                0.0,
            );
        }
        draw_text(
            s.ctx,
            s.dwrite,
            &d.name,
            [rr[0] + 22.0, rr[1] + 6.0, rr[2] - 32.0, 18.0],
            11.2,
            if d.is_default { 600 } else { 500 },
            pri,
            false,
            true,
        );
        s.hits.push(PopupHit {
            rect: rr,
            kind: PopupHitKind::SelectAudioDevice(i),
        });
    }
}

fn available_world_presets(existing: &[WorldClockEntry]) -> Vec<&'static WorldCityPreset> {
    WORLD_CITY_PRESETS
        .iter()
        .filter(|p| !existing.iter().any(|e| e.id == p.id || e.city.eq_ignore_ascii_case(p.city)))
        .collect()
}

pub(crate) fn is_leap_year(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub(crate) fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Returns Monday-first day index (`0 = Mon` .. `6 = Sun`).
pub(crate) fn weekday_monday_first(y: i32, m: u32, d: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let mut yy = y;
    let mm = m.clamp(1, 12) as usize;
    if mm < 3 {
        yy -= 1;
    }
    let sun_zero = (yy + yy / 4 - yy / 100 + yy / 400 + T[mm - 1] + d as i32).rem_euclid(7) as u32;
    (sun_zero + 6) % 7
}

pub(crate) fn calendar_month_cells(y: i32, m: u32) -> [Option<u32>; 42] {
    let mut cells = [None; 42];
    let first = weekday_monday_first(y, m, 1) as usize;
    let total = days_in_month(y, m);
    for day in 1..=total {
        let slot = first + (day as usize - 1);
        if slot < 42 {
            cells[slot] = Some(day);
        }
    }
    cells
}

pub(crate) fn format_world_clock_time(
    utc_h: u16,
    utc_m: u16,
    utc_s: u16,
    offset_minutes: i32,
    use_24h: bool,
) -> (String, &'static str) {
    let total =
        i32::from(utc_h) * 3600 + i32::from(utc_m) * 60 + i32::from(utc_s) + offset_minutes * 60;
    let day_tag = if total < 0 {
        "Yesterday"
    } else if total >= 86_400 {
        "Tomorrow"
    } else {
        "Today"
    };
    let rem = total.rem_euclid(86_400);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let txt = if use_24h {
        format!("{:02}:{:02}", hh, mm)
    } else {
        let ampm = if hh >= 12 { "PM" } else { "AM" };
        let h12 = match hh % 12 {
            0 => 12,
            v => v,
        };
        format!("{:02}:{:02} {}", h12, mm, ampm)
    };
    (txt, day_tag)
}

fn month_name(m: u32) -> &'static str {
    match m {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    }
}

fn format_utc_offset(offset_minutes: i32) -> String {
    if offset_minutes == 0 {
        return "UTC".into();
    }
    let sign = if offset_minutes >= 0 { "+" } else { "-" };
    let abs = offset_minutes.abs();
    if abs % 60 == 0 {
        format!("UTC{sign}{}", abs / 60)
    } else {
        format!("UTC{sign}{}:{:02}", abs / 60, abs % 60)
    }
}

fn draw_clock_popup(
    s: &mut PopupDrawState<'_>,
    input: &PopupRenderContext<'_>,
    cal_year: i32,
    cal_month: u32,
    adding_world_clock: bool,
) {
    let sec_lbl = if input.cfg.dock.clock_show_seconds {
        "Dock Sec: On"
    } else {
        "Dock Sec: Off"
    };
    let (px, py, pw, ph) = draw_popup_header(
        s,
        input.tokens,
        "Time & Calendar",
        Some((sec_lbl, PopupHitKind::ToggleClockSeconds)),
    );
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    let local = unsafe { GetLocalTime() };
    let utc = unsafe { GetSystemTime() };

    let time_str = if input.cfg.dock.clock_24h {
        format!("{:02}:{:02}:{:02}", local.wHour, local.wMinute, local.wSecond)
    } else {
        let ampm = if local.wHour >= 12 { "PM" } else { "AM" };
        let h12 = match local.wHour % 12 {
            0 => 12,
            v => v,
        };
        format!("{:02}:{:02}:{:02} {}", h12, local.wMinute, local.wSecond, ampm)
    };
    let date_str = format!(
        "{} {}, {}",
        month_name(u32::from(local.wMonth)),
        local.wDay,
        local.wYear
    );

    let clock_h = 64.0;
    draw_glass_pill(s.ctx, [px, py, pw, clock_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        &time_str,
        [px + 14.0, py + 7.0, pw - 28.0, 32.0],
        25.0,
        700,
        pri,
        false,
        false,
    );
    draw_text(
        s.ctx,
        s.dwrite,
        &date_str,
        [px + 14.0, py + 39.0, pw - 28.0, 18.0],
        11.4,
        500,
        sec,
        false,
        false,
    );

    // Monthly calendar
    let cal_y = py + clock_h + 10.0;
    let cal_h = 186.0;
    draw_glass_pill(s.ctx, [px, cal_y, pw, cal_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        &format!("{} {}", month_name(cal_month), cal_year),
        [px + 12.0, cal_y + 8.0, pw - 120.0, 18.0],
        12.0,
        600,
        pri,
        false,
        false,
    );

    for (btn_rect, lbl, kind) in [
        ([px + pw - 96.0, cal_y + 7.0, 22.0, 20.0], "<", PopupHitKind::CalendarPrevMonth),
        ([px + pw - 71.0, cal_y + 7.0, 42.0, 20.0], "Today", PopupHitKind::CalendarToday),
        ([px + pw - 26.0, cal_y + 7.0, 22.0, 20.0], ">", PopupHitKind::CalendarNextMonth),
    ] {
        let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, btn_rect));
        draw_glass_pill(
            s.ctx,
            btn_rect,
            6.0,
            surface_fill(input.tokens, if hov { 0.16 } else { 0.08 }),
            line,
            0.7,
        );
        draw_text_centered(s.ctx, s.dwrite, lbl, btn_rect, 9.8, 600, pri);
        s.hits.push(PopupHit {
            rect: btn_rect,
            kind,
        });
    }

    let col_w = (pw - 20.0) / 7.0;
    let grid_x = px + 10.0;
    for (idx, wd) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"].iter().enumerate() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            wd,
            [grid_x + idx as f32 * col_w, cal_y + 32.0, col_w, 16.0],
            9.6,
            600,
            sec,
        );
    }

    let cells = calendar_month_cells(cal_year, cal_month);
    let is_cur_month = cal_year == i32::from(local.wYear) && cal_month == u32::from(local.wMonth);
    for (slot, day_opt) in cells.iter().enumerate() {
        let Some(day) = day_opt else {
            continue;
        };
        let col = slot % 7;
        let row = slot / 7;
        let cr = [
            grid_x + col as f32 * col_w + 2.0,
            cal_y + 50.0 + row as f32 * 21.5,
            col_w - 4.0,
            19.5,
        ];
        let is_today = is_cur_month && *day == u32::from(local.wDay);
        if is_today {
            draw_glass_pill(
                s.ctx,
                cr,
                7.0,
                [accent[0], accent[1], accent[2], 0.28],
                [accent[0], accent[1], accent[2], 0.55],
                0.85,
            );
        }
        draw_text_centered(
            s.ctx,
            s.dwrite,
            &day.to_string(),
            cr,
            10.4,
            if is_today { 700 } else { 500 },
            if is_today { pri } else { [pri[0], pri[1], pri[2], 0.88] },
        );
    }

    // World Clocks section
    let wc_y = cal_y + cal_h + 10.0;
    let wc_h = (py + ph - wc_y).max(80.0);
    draw_glass_pill(s.ctx, [px, wc_y, pw, wc_h], 14.0, soft, line, 0.8);
    draw_text(
        s.ctx,
        s.dwrite,
        if adding_world_clock {
            "Select City to Add"
        } else {
            "World Clocks"
        },
        [px + 12.0, wc_y + 8.0, pw - 96.0, 16.0],
        10.6,
        600,
        sec,
        false,
        false,
    );

    let add_btn = [px + pw - 86.0, wc_y + 6.0, 76.0, 20.0];
    let add_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, add_btn));
    draw_glass_pill(
        s.ctx,
        add_btn,
        7.0,
        [accent[0], accent[1], accent[2], if add_hov { 0.26 } else { 0.16 }],
        [accent[0], accent[1], accent[2], 0.34],
        0.75,
    );
    draw_text_centered(
        s.ctx,
        s.dwrite,
        if adding_world_clock { "Done" } else { "+ Add City" },
        add_btn,
        9.8,
        600,
        pri,
    );
    s.hits.push(PopupHit {
        rect: add_btn,
        kind: PopupHitKind::ToggleAddWorldClock,
    });
    draw_hairline_h(s.ctx, px + 12.0, wc_y + 29.0, pw - 24.0, line);

    let list_y = wc_y + 34.0;
    let list_h = (wc_h - 40.0).max(40.0);

    if adding_world_clock {
        let presets = available_world_presets(&input.cfg.dock.world_clocks);
        let cols = 2;
        let rows = presets.len().div_ceil(cols);
        let chip_h = 24.0;
        let gap = 6.0;
        let total_h = rows as f32 * (chip_h + gap);
        *s.max_scroll_y = (total_h - list_h).max(0.0);
        *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

        let chip_w = (pw - 26.0 - gap) * 0.5;
        for (i, p) in presets.iter().enumerate() {
            let r = i / cols;
            let c = i % cols;
            let x = px + 12.0 + c as f32 * (chip_w + gap);
            let y = list_y + r as f32 * (chip_h + gap) - *s.scroll_y;
            if y + chip_h < list_y || y > list_y + list_h - 4.0 {
                continue;
            }
            let cr = [x, y, chip_w, chip_h];
            let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, cr));
            draw_glass_pill(
                s.ctx,
                cr,
                7.0,
                surface_fill(input.tokens, if hov { 0.14 } else { 0.06 }),
                line,
                0.7,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                &format!("{} ({})", p.city, format_utc_offset(p.utc_offset_minutes)),
                [cr[0] + 8.0, cr[1] + 4.0, cr[2] - 16.0, 16.0],
                9.8,
                500,
                pri,
                false,
                true,
            );
            s.hits.push(PopupHit {
                rect: cr,
                kind: PopupHitKind::AddWorldClockPreset(i),
            });
        }
        return;
    }

    let clocks = &input.cfg.dock.world_clocks;
    let row_h = 28.0;
    *s.max_scroll_y = (clocks.len() as f32 * row_h - list_h).max(0.0);
    *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

    if clocks.is_empty() {
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Click '+ Add City' to pin world clocks",
            [px + 12.0, list_y, pw - 24.0, list_h],
            10.8,
            500,
            sec,
        );
        return;
    }

    for (i, entry) in clocks.iter().enumerate() {
        let ry = list_y + i as f32 * row_h - *s.scroll_y;
        if ry + row_h < list_y || ry > list_y + list_h - 6.0 {
            continue;
        }
        let (t_str, day_tag) = format_world_clock_time(
            utc.wHour,
            utc.wMinute,
            utc.wSecond,
            entry.utc_offset_minutes,
            input.cfg.dock.clock_24h,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            &entry.city,
            [px + 12.0, ry + 5.0, 118.0, 18.0],
            11.4,
            600,
            pri,
            false,
            true,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            &format!("{} · {}", format_utc_offset(entry.utc_offset_minutes), day_tag),
            [px + 132.0, ry + 6.0, 96.0, 16.0],
            9.6,
            400,
            sec,
            false,
            true,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            &t_str,
            [px + pw - 96.0, ry + 5.0, 62.0, 18.0],
            11.6,
            700,
            pri,
            true,
            false,
        );
        let del_r = [px + pw - 28.0, ry + 4.0, 18.0, 18.0];
        let del_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, del_r));
        if del_hov {
            draw_glass_pill(s.ctx, del_r, 5.0, [0.95, 0.35, 0.40, 0.28], [0.0; 4], 0.0);
        }
        draw_text_centered(s.ctx, s.dwrite, "x", del_r, 9.8, 600, sec);
        s.hits.push(PopupHit {
            rect: del_r,
            kind: PopupHitKind::RemoveWorldClock(i),
        });
    }
}

fn draw_battery_popup(s: &mut PopupDrawState<'_>, input: &PopupRenderContext<'_>) {
    let (px, py, pw, ph) = draw_popup_header(
        s,
        input.tokens,
        "Peripheral Batteries",
        Some(("Refresh", PopupHitKind::RefreshBattery)),
    );
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    let settings_btn = [px + pw - 134.0, py - 27.0, 66.0, 22.0];
    let set_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, settings_btn));
    draw_glass_pill(
        s.ctx,
        settings_btn,
        8.0,
        surface_fill(input.tokens, if set_hov { 0.14 } else { 0.07 }),
        line,
        0.75,
    );
    draw_text_centered(s.ctx, s.dwrite, "Settings", settings_btn, 10.0, 600, pri);
    s.hits.push(PopupHit {
        rect: settings_btn,
        kind: PopupHitKind::OpenBatterySettings,
    });

    let visible = input
        .cfg
        .battery
        .visible_sorted_devices(&input.battery.devices);
    let has_hidden = input
        .cfg
        .battery
        .device_configs
        .values()
        .any(|c| c.hidden);

    if visible.is_empty() {
        *s.max_scroll_y = 0.0;
        *s.scroll_y = 0.0;
        let card_h = 152.0;
        draw_glass_pill(s.ctx, [px, py + 8.0, pw, card_h], 14.0, soft, line, 0.8);
        draw_text_centered(
            s.ctx,
            s.dwrite,
            if !input.cfg.battery.enabled {
                "Peripheral Batteries module is disabled"
            } else {
                "No wireless peripherals detected"
            },
            [px + 16.0, py + 30.0, pw - 32.0, 22.0],
            12.2,
            600,
            pri,
        );
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Supported: Logitech, Razer, VXE/ATK, Xbox, DualSense & Bluetooth",
            [px + 16.0, py + 56.0, pw - 32.0, 32.0],
            10.2,
            400,
            sec,
        );
        let scan_r = [px + pw * 0.5 - 56.0, py + 102.0, 112.0, 28.0];
        let scan_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, scan_r));
        draw_glass_pill(
            s.ctx,
            scan_r,
            9.0,
            [accent[0], accent[1], accent[2], if scan_hov { 0.28 } else { 0.18 }],
            [accent[0], accent[1], accent[2], 0.40],
            0.8,
        );
        draw_text_centered(s.ctx, s.dwrite, "Scan Now", scan_r, 11.0, 600, pri);
        s.hits.push(PopupHit {
            rect: scan_r,
            kind: PopupHitKind::RefreshBattery,
        });

        if has_hidden {
            let unhide_r = [px + pw * 0.5 - 64.0, py + 174.0, 128.0, 26.0];
            let uh_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, unhide_r));
            draw_glass_pill(
                s.ctx,
                unhide_r,
                8.0,
                surface_fill(input.tokens, if uh_hov { 0.14 } else { 0.08 }),
                line,
                0.75,
            );
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "Show Hidden Devices",
                unhide_r,
                10.2,
                500,
                pri,
            );
            s.hits.push(PopupHit {
                rect: unhide_r,
                kind: PopupHitKind::UnhideAllBatteryDevices,
            });
        }
        return;
    }

    let pulse = (input.time_sec * 4.2).sin() * 0.5 + 0.5;
    let card_gap = 10.0;
    let card_heights: Vec<f32> = visible
        .iter()
        .map(|d| {
            let has_hist = input
                .battery
                .history
                .get(&d.id)
                .is_some_and(|pts| pts.len() >= 2);
            if has_hist { 126.0 } else { 94.0 }
        })
        .collect();
    let total_h: f32 =
        card_heights.iter().sum::<f32>() + card_gap * (visible.len().saturating_sub(1) as f32);
    *s.max_scroll_y = (total_h - ph).max(0.0);
    *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

    let clip_rect = D2D_RECT_F {
        left: px - 2.0,
        top: py - 2.0,
        right: px + pw + 2.0,
        bottom: py + ph + 2.0,
    };
    unsafe {
        s.ctx.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }

    let mut cy = py - *s.scroll_y;
    for (idx, dev) in visible.iter().enumerate() {
        let ch = card_heights[idx];
        if cy + ch >= py - 4.0 && cy <= py + ph + 4.0 {
            let card_r = [px, cy, pw, ch];
            draw_glass_pill(s.ctx, card_r, 13.0, soft, line, 0.75);

            let (low_th, crit_th) = input.cfg.battery.get_device_thresholds(&dev.id);
            let status_col = battery_status_color(
                dev.percentage,
                dev.is_charging,
                dev.is_asleep,
                low_th,
                crit_th,
                input.tokens,
                accent,
                pulse,
            );
            let muted = input.cfg.battery.is_device_muted(&dev.id);
            let display_name = input
                .cfg
                .battery
                .get_device_display_name(&dev.id, &dev.name);

            draw_peripheral_icon(
                s.ctx,
                s.d2d_factory,
                [px + 12.0, cy + 12.0, 22.0, 22.0],
                dev.device_type,
                if dev.is_asleep && !dev.is_charging { sec } else { pri },
            );
            draw_text(
                s.ctx,
                s.dwrite,
                display_name,
                [px + 42.0, cy + 10.0, pw - 112.0, 18.0],
                12.2,
                600,
                pri,
                false,
                true,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                dev.source.display_name(),
                [px + 42.0, cy + 27.0, pw - 112.0, 14.0],
                9.6,
                400,
                sec,
                false,
                true,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                &format!("{}%", dev.percentage),
                [px + pw - 66.0, cy + 11.0, 54.0, 20.0],
                14.5,
                700,
                status_col,
                true,
                false,
            );

            let bx = px + 12.0;
            let bw = pw - 24.0;
            let by = cy + 48.0;
            draw_glass_pill(
                s.ctx,
                [bx, by, bw, 5.0],
                2.5,
                surface_fill(input.tokens, 0.14),
                [0.0; 4],
                0.0,
            );
            let frac = (dev.percentage.min(100) as f32) / 100.0;
            if frac > 0.01 {
                draw_glass_pill(
                    s.ctx,
                    [bx, by, (bw * frac).max(5.0), 5.0],
                    2.5,
                    status_col,
                    [0.0; 4],
                    0.0,
                );
            }

            let state_tag = if dev.is_charging {
                "Charging"
            } else if dev.is_asleep {
                "Asleep · Zzz"
            } else if dev.percentage <= crit_th {
                "Critical"
            } else if dev.percentage <= low_th {
                "Low"
            } else {
                "Connected"
            };
            let status_line = match dev.estimated_minutes_left {
                Some(mins) if dev.is_charging && dev.percentage < 100 => {
                    format!("{state_tag} · {} to full", format_estimated_time(mins))
                }
                Some(mins) if !dev.is_charging => {
                    format!("{state_tag} · {} left", format_estimated_time(mins))
                }
                _ => state_tag.to_string(),
            };
            draw_text(
                s.ctx,
                s.dwrite,
                &status_line,
                [px + 12.0, cy + 59.0, pw - 168.0, 16.0],
                9.8,
                500,
                sec,
                false,
                true,
            );

            let act_y = cy + 57.0;
            let mut ax = px + pw - 12.0;
            let act_btns: [(&str, f32, PopupHitKind, bool); 4] = [
                (
                    "Hide",
                    36.0,
                    PopupHitKind::ToggleBatteryDeviceHidden {
                        device_id: dev.id.clone(),
                    },
                    false,
                ),
                (
                    if muted { "Muted" } else { "Mute" },
                    42.0,
                    PopupHitKind::ToggleBatteryDeviceMute {
                        device_id: dev.id.clone(),
                    },
                    muted,
                ),
                (
                    "▼",
                    22.0,
                    PopupHitKind::MoveBatteryDevice {
                        device_id: dev.id.clone(),
                        delta: 1,
                    },
                    false,
                ),
                (
                    "▲",
                    22.0,
                    PopupHitKind::MoveBatteryDevice {
                        device_id: dev.id.clone(),
                        delta: -1,
                    },
                    false,
                ),
            ];
            for (lbl, bw_btn, kind, active_flag) in act_btns {
                ax -= bw_btn;
                let br = [ax, act_y, bw_btn, 18.0];
                let hov = s.cursor.is_some_and(|[cx, cy_cur]| pt_in(cx, cy_cur, br));
                let fill = if active_flag {
                    [accent[0], accent[1], accent[2], 0.22]
                } else {
                    surface_fill(input.tokens, if hov { 0.16 } else { 0.07 })
                };
                draw_glass_pill(s.ctx, br, 6.0, fill, line, 0.6);
                draw_text_centered(
                    s.ctx,
                    s.dwrite,
                    lbl,
                    br,
                    8.8,
                    600,
                    if active_flag { accent } else { sec },
                );
                if cy + ch >= py && cy <= py + ph {
                    s.hits.push(PopupHit { rect: br, kind });
                }
                ax -= 4.0;
            }

            if let Some(pts) = input.battery.history.get(&dev.id) {
                if pts.len() >= 2 {
                    draw_battery_sparkline(
                        s.ctx,
                        s.d2d_factory,
                        [px + 12.0, cy + 84.0, pw - 24.0, 32.0],
                        pts,
                        status_col,
                        input.tokens,
                    );
                }
            }
        }
        cy += ch + card_gap;
    }

    unsafe {
        s.ctx.PopAxisAlignedClip();
    }
}

fn draw_connectivity_popup(
    s: &mut PopupDrawState<'_>,
    input: &PopupRenderContext<'_>,
    tab: u8,
    copied_ip: Option<&str>,
) {
    let (px, py, pw, ph) = draw_popup_header(
        s,
        input.tokens,
        "Network & Bluetooth",
        Some(("Refresh", PopupHitKind::RefreshConnectivity)),
    );
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;
    let conn = input.connectivity;
    let muted_icon = [sec[0], sec[1], sec[2], sec[3] * 0.45];

    // Top 2 quick-toggle cards: Wi-Fi & Bluetooth
    let card_gap = 8.0;
    let card_w = (pw - card_gap) * 0.5;
    let card_h = 54.0;

    // Wi-Fi quick card
    let wifi_card = [px, py, card_w, card_h];
    let wifi_active_tab = tab == 0;
    let wifi_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, wifi_card));
    draw_glass_pill(
        s.ctx,
        wifi_card,
        12.0,
        if wifi_active_tab {
            [accent[0], accent[1], accent[2], if wifi_hov { 0.18 } else { 0.13 }]
        } else {
            surface_fill(input.tokens, if wifi_hov { 0.12 } else { 0.07 })
        },
        if wifi_active_tab {
            [accent[0], accent[1], accent[2], 0.36]
        } else {
            line
        },
        0.8,
    );
    draw_wifi_icon(
        s.ctx,
        s.d2d_factory,
        [wifi_card[0] + 10.0, wifi_card[1] + 11.0, 18.0, 18.0],
        conn.wifi.signal_percent,
        conn.wifi.connected_ssid.is_some(),
        conn.wifi.adapter_present && conn.wifi.enabled,
        if conn.wifi.enabled { pri } else { sec },
        muted_icon,
    );
    let wifi_toggle_r = [wifi_card[0] + card_w - 42.0, wifi_card[1] + 10.0, 32.0, 18.0];
    if conn.wifi.adapter_present {
        draw_toggle_switch(s.ctx, wifi_toggle_r, conn.wifi.enabled, accent, input.tokens);
    }
    draw_text(
        s.ctx,
        s.dwrite,
        "Wi-Fi",
        [wifi_card[0] + 32.0, wifi_card[1] + 9.0, card_w - 78.0, 16.0],
        11.2,
        600,
        pri,
        false,
        false,
    );
    let wifi_sub = if !conn.wifi.adapter_present {
        if conn.ethernet.as_ref().is_some_and(|e| e.connected) {
            "Ethernet".to_string()
        } else {
            "No adapter".to_string()
        }
    } else if !conn.wifi.enabled {
        "Off".to_string()
    } else if let Some(ssid) = &conn.wifi.connected_ssid {
        ssid.clone()
    } else {
        "Not connected".to_string()
    };
    draw_text(
        s.ctx,
        s.dwrite,
        &wifi_sub,
        [wifi_card[0] + 10.0, wifi_card[1] + 31.0, card_w - 20.0, 15.0],
        9.8,
        500,
        if conn.wifi.connected_ssid.is_some() {
            accent
        } else {
            sec
        },
        false,
        false,
    );
    s.hits.push(PopupHit {
        rect: wifi_card,
        kind: PopupHitKind::SelectConnectivityTab(0),
    });
    if conn.wifi.adapter_present {
        s.hits.push(PopupHit {
            rect: [
                wifi_toggle_r[0] - 4.0,
                wifi_toggle_r[1] - 4.0,
                wifi_toggle_r[2] + 8.0,
                wifi_toggle_r[3] + 8.0,
            ],
            kind: PopupHitKind::ToggleWifi(!conn.wifi.enabled),
        });
    }

    // Bluetooth quick card
    let bt_card = [px + card_w + card_gap, py, card_w, card_h];
    let bt_active_tab = tab == 1;
    let bt_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, bt_card));
    let bt_connected_cnt = conn.bluetooth.devices.iter().filter(|d| d.connected).count();
    draw_glass_pill(
        s.ctx,
        bt_card,
        12.0,
        if bt_active_tab {
            [accent[0], accent[1], accent[2], if bt_hov { 0.18 } else { 0.13 }]
        } else {
            surface_fill(input.tokens, if bt_hov { 0.12 } else { 0.07 })
        },
        if bt_active_tab {
            [accent[0], accent[1], accent[2], 0.36]
        } else {
            line
        },
        0.8,
    );
    draw_bluetooth_icon(
        s.ctx,
        s.d2d_factory,
        [bt_card[0] + 10.0, bt_card[1] + 10.0, 18.0, 18.0],
        conn.bluetooth.adapter_present && conn.bluetooth.enabled,
        bt_connected_cnt > 0,
        pri,
        accent,
    );
    let bt_toggle_r = [bt_card[0] + card_w - 42.0, bt_card[1] + 10.0, 32.0, 18.0];
    if conn.bluetooth.adapter_present {
        draw_toggle_switch(
            s.ctx,
            bt_toggle_r,
            conn.bluetooth.enabled,
            accent,
            input.tokens,
        );
    }
    draw_text(
        s.ctx,
        s.dwrite,
        "Bluetooth",
        [bt_card[0] + 32.0, bt_card[1] + 9.0, card_w - 78.0, 16.0],
        11.2,
        600,
        pri,
        false,
        false,
    );
    let bt_sub = if !conn.bluetooth.adapter_present {
        "No adapter".to_string()
    } else if !conn.bluetooth.enabled {
        "Off".to_string()
    } else if bt_connected_cnt > 0 {
        format!("{bt_connected_cnt} connected")
    } else {
        "On".to_string()
    };
    draw_text(
        s.ctx,
        s.dwrite,
        &bt_sub,
        [bt_card[0] + 10.0, bt_card[1] + 31.0, card_w - 20.0, 15.0],
        9.8,
        500,
        if bt_connected_cnt > 0 { accent } else { sec },
        false,
        false,
    );
    s.hits.push(PopupHit {
        rect: bt_card,
        kind: PopupHitKind::SelectConnectivityTab(1),
    });
    if conn.bluetooth.adapter_present {
        s.hits.push(PopupHit {
            rect: [
                bt_toggle_r[0] - 4.0,
                bt_toggle_r[1] - 4.0,
                bt_toggle_r[2] + 8.0,
                bt_toggle_r[3] + 8.0,
            ],
            kind: PopupHitKind::ToggleBluetooth(!conn.bluetooth.enabled),
        });
    }

    let mut cur_y = py + card_h + 8.0;

    if let Some(msg) = conn.status_message.as_deref() {
        let msg_r = [px, cur_y, pw, 22.0];
        draw_glass_pill(
            s.ctx,
            msg_r,
            8.0,
            [accent[0], accent[1], accent[2], 0.14],
            [accent[0], accent[1], accent[2], 0.28],
            0.7,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            msg,
            [msg_r[0] + 8.0, msg_r[1] + 4.0, pw - 16.0, 14.0],
            9.6,
            500,
            pri,
            false,
            false,
        );
        cur_y += 28.0;
    }

    // 2-segment tab switcher
    let seg_r = [px, cur_y, pw, 26.0];
    draw_glass_pill(s.ctx, seg_r, 9.0, soft, line, 0.7);
    let seg_w = (pw - 6.0) * 0.5;
    for (idx, lbl) in ["Network", "Bluetooth"].iter().enumerate() {
        let active = tab == idx as u8;
        let sr = [px + 3.0 + idx as f32 * seg_w, cur_y + 3.0, seg_w, 20.0];
        let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, sr));
        if active || hov {
            draw_glass_pill(
                s.ctx,
                sr,
                7.0,
                if active {
                    [accent[0], accent[1], accent[2], 0.24]
                } else {
                    surface_fill(input.tokens, 0.10)
                },
                if active {
                    [accent[0], accent[1], accent[2], 0.42]
                } else {
                    [0.0; 4]
                },
                if active { 0.7 } else { 0.0 },
            );
        }
        draw_text_centered(
            s.ctx,
            s.dwrite,
            lbl,
            sr,
            10.2,
            if active { 600 } else { 500 },
            if active { pri } else { sec },
        );
        s.hits.push(PopupHit {
            rect: sr,
            kind: PopupHitKind::SelectConnectivityTab(idx as u8),
        });
    }
    cur_y += 34.0;

    if tab == 0 {
        // Private IP + Public IP summary card
        let private_ip = conn
            .ethernet
            .as_ref()
            .filter(|e| e.connected)
            .and_then(|e| e.ipv4.as_deref())
            .or(conn.wifi.ipv4.as_deref());
        let public_ip = conn.public_ipv4.as_deref();
        let ip_card = [px, cur_y, pw, 44.0];
        let half_w = pw * 0.5;
        let priv_r = [px, cur_y, half_w, 44.0];
        let pub_r = [px + half_w, cur_y, half_w, 44.0];
        let priv_hov = private_ip.is_some() && s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, priv_r));
        let pub_hov = public_ip.is_some() && s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, pub_r));

        draw_glass_pill(s.ctx, ip_card, 11.0, soft, line, 0.75);
        if priv_hov {
            draw_glass_pill(s.ctx, [priv_r[0] + 2.0, priv_r[1] + 2.0, priv_r[2] - 4.0, priv_r[3] - 4.0], 9.0, surface_fill(input.tokens, 0.08), [0.0; 4], 0.0);
        }
        if pub_hov {
            draw_glass_pill(s.ctx, [pub_r[0] + 2.0, pub_r[1] + 2.0, pub_r[2] - 4.0, pub_r[3] - 4.0], 9.0, surface_fill(input.tokens, 0.08), [0.0; 4], 0.0);
        }
        draw_hairline_v(s.ctx, px + half_w, cur_y + 8.0, 28.0, line);

        let priv_copied = private_ip.is_some() && copied_ip == private_ip;
        let pub_copied = public_ip.is_some() && copied_ip == public_ip;

        draw_text(
            s.ctx,
            s.dwrite,
            if priv_copied { "PRIVATE IP · COPIED" } else { "PRIVATE IP" },
            [priv_r[0] + 10.0, priv_r[1] + 6.0, half_w - 18.0, 12.0],
            8.4,
            600,
            if priv_copied { accent } else { sec },
            false,
            false,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            private_ip.unwrap_or("--"),
            [priv_r[0] + 10.0, priv_r[1] + 20.0, half_w - 18.0, 17.0],
            11.0,
            600,
            if private_ip.is_some() { pri } else { sec },
            false,
            false,
        );
        if let Some(ip) = private_ip {
            s.hits.push(PopupHit {
                rect: priv_r,
                kind: PopupHitKind::CopyIp(ip.to_string()),
            });
        }

        let public_display = if let Some(ip) = public_ip {
            ip
        } else if conn.primary_network == NetworkKind::Disconnected {
            "--"
        } else if conn.public_ip_loading {
            "Fetching..."
        } else {
            "Unavailable"
        };
        draw_text(
            s.ctx,
            s.dwrite,
            if pub_copied { "PUBLIC IP · COPIED" } else { "PUBLIC IP" },
            [pub_r[0] + 10.0, pub_r[1] + 6.0, half_w - 18.0, 12.0],
            8.4,
            600,
            if pub_copied { accent } else { sec },
            false,
            false,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            public_display,
            [pub_r[0] + 10.0, pub_r[1] + 20.0, half_w - 18.0, 17.0],
            11.0,
            600,
            if public_ip.is_some() { pri } else { sec },
            false,
            false,
        );
        if let Some(ip) = public_ip {
            s.hits.push(PopupHit {
                rect: pub_r,
                kind: PopupHitKind::CopyIp(ip.to_string()),
            });
        }
        cur_y += 50.0;

        // Ethernet status card if connected
        if let Some(eth) = conn.ethernet.as_ref().filter(|e| e.connected) {
            let eth_r = [px, cur_y, pw, 44.0];
            draw_glass_pill(
                s.ctx,
                eth_r,
                11.0,
                [0.24, 0.86, 0.56, 0.10],
                [0.24, 0.86, 0.56, 0.30],
                0.75,
            );
            draw_ethernet_icon(
                s.ctx,
                s.d2d_factory,
                [eth_r[0] + 10.0, eth_r[1] + 12.0, 20.0, 20.0],
                true,
                [0.34, 0.92, 0.64, 0.98],
            );
            let title = if eth.interface_name.is_empty() {
                "Ethernet"
            } else {
                eth.interface_name.as_str()
            };
            draw_text(
                s.ctx,
                s.dwrite,
                title,
                [eth_r[0] + 36.0, eth_r[1] + 7.0, pw - 116.0, 16.0],
                11.0,
                600,
                pri,
                false,
                false,
            );
            let mut details = String::from("Connected");
            if let Some(ip) = &eth.ipv4 {
                details.push_str(&format!(" · {ip}"));
            }
            if let Some(sp) = eth.link_speed_mbps {
                if sp >= 1000 {
                    details.push_str(&format!(" · {:.1} Gbps", sp as f32 / 1000.0));
                } else {
                    details.push_str(&format!(" · {sp} Mbps"));
                }
            }
            draw_text(
                s.ctx,
                s.dwrite,
                &details,
                [eth_r[0] + 36.0, eth_r[1] + 24.0, pw - 48.0, 14.0],
                9.4,
                500,
                sec,
                false,
                false,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                "Active",
                [eth_r[0] + pw - 66.0, eth_r[1] + 7.0, 56.0, 16.0],
                9.6,
                600,
                [0.34, 0.92, 0.64, 0.98],
                true,
                false,
            );
            cur_y += 50.0;
        }

        // Wi-Fi section header + Scan + Settings buttons
        draw_text(
            s.ctx,
            s.dwrite,
            "Wi-Fi Networks",
            [px + 2.0, cur_y + 2.0, pw - 134.0, 16.0],
            10.6,
            600,
            sec,
            false,
            false,
        );
        let scan_btn = [px + pw - 124.0, cur_y, 56.0, 20.0];
        let scan_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, scan_btn));
        if conn.wifi.adapter_present && conn.wifi.enabled {
            draw_glass_pill(
                s.ctx,
                scan_btn,
                7.0,
                surface_fill(input.tokens, if scan_hov { 0.14 } else { 0.08 }),
                line,
                0.7,
            );
            draw_text_centered(
                s.ctx,
                s.dwrite,
                if conn.scanning_wifi { "Scan..." } else { "Scan" },
                scan_btn,
                9.6,
                600,
                pri,
            );
            s.hits.push(PopupHit {
                rect: scan_btn,
                kind: PopupHitKind::ScanWifi,
            });
        }
        let net_set_btn = [px + pw - 62.0, cur_y, 62.0, 20.0];
        let net_set_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, net_set_btn));
        draw_glass_pill(
            s.ctx,
            net_set_btn,
            7.0,
            surface_fill(input.tokens, if net_set_hov { 0.14 } else { 0.08 }),
            line,
            0.7,
        );
        draw_text_centered(s.ctx, s.dwrite, "Settings", net_set_btn, 9.6, 600, pri);
        s.hits.push(PopupHit {
            rect: net_set_btn,
            kind: PopupHitKind::OpenWindowsNetworkSettings,
        });
        cur_y += 26.0;

        let list_h = (py + ph - cur_y).max(60.0);
        if !conn.wifi.adapter_present {
            *s.max_scroll_y = 0.0;
            *s.scroll_y = 0.0;
            draw_glass_pill(s.ctx, [px, cur_y, pw, 96.0], 12.0, soft, line, 0.75);
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "No Wi-Fi adapter detected",
                [px + 12.0, cur_y + 18.0, pw - 24.0, 20.0],
                11.8,
                600,
                pri,
            );
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "Ethernet status is shown above when connected",
                [px + 12.0, cur_y + 42.0, pw - 24.0, 18.0],
                9.8,
                400,
                sec,
            );
            return;
        }
        if !conn.wifi.enabled {
            *s.max_scroll_y = 0.0;
            *s.scroll_y = 0.0;
            draw_glass_pill(s.ctx, [px, cur_y, pw, 108.0], 12.0, soft, line, 0.75);
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "Wi-Fi is turned off",
                [px + 12.0, cur_y + 18.0, pw - 24.0, 20.0],
                12.0,
                600,
                pri,
            );
            let on_btn = [px + pw * 0.5 - 58.0, cur_y + 52.0, 116.0, 28.0];
            let on_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, on_btn));
            draw_glass_pill(
                s.ctx,
                on_btn,
                9.0,
                [accent[0], accent[1], accent[2], if on_hov { 0.28 } else { 0.18 }],
                [accent[0], accent[1], accent[2], 0.42],
                0.8,
            );
            draw_text_centered(s.ctx, s.dwrite, "Turn On Wi-Fi", on_btn, 10.6, 600, pri);
            s.hits.push(PopupHit {
                rect: on_btn,
                kind: PopupHitKind::ToggleWifi(true),
            });
            return;
        }

        let nets = &conn.wifi.available_networks;
        if nets.is_empty() {
            *s.max_scroll_y = 0.0;
            *s.scroll_y = 0.0;
            draw_glass_pill(s.ctx, [px, cur_y, pw, 88.0], 12.0, soft, line, 0.75);
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "No Wi-Fi networks found nearby",
                [px + 12.0, cur_y + 30.0, pw - 24.0, 22.0],
                11.0,
                500,
                sec,
            );
            return;
        }

        let row_h = 42.0;
        let row_gap = 6.0;
        let total_h = nets.len() as f32 * row_h + (nets.len().saturating_sub(1) as f32) * row_gap;
        *s.max_scroll_y = (total_h - list_h).max(0.0);
        *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

        let clip_rect = D2D_RECT_F {
            left: px - 2.0,
            top: cur_y - 2.0,
            right: px + pw + 2.0,
            bottom: cur_y + list_h + 2.0,
        };
        unsafe {
            s.ctx
                .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }

        let mut ry = cur_y - *s.scroll_y;
        for net in nets {
            if ry + row_h >= cur_y - 4.0 && ry <= cur_y + list_h + 4.0 {
                let rr = [px, ry, pw, row_h];
                let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, rr));
                draw_glass_pill(
                    s.ctx,
                    rr,
                    10.0,
                    if net.connected {
                        [accent[0], accent[1], accent[2], if hov { 0.20 } else { 0.14 }]
                    } else {
                        surface_fill(input.tokens, if hov { 0.13 } else { 0.06 })
                    },
                    if net.connected {
                        [accent[0], accent[1], accent[2], 0.36]
                    } else {
                        line
                    },
                    0.75,
                );
                draw_wifi_icon(
                    s.ctx,
                    s.d2d_factory,
                    [rr[0] + 10.0, rr[1] + 12.0, 18.0, 18.0],
                    net.signal_percent,
                    true,
                    true,
                    if net.connected { accent } else { pri },
                    muted_icon,
                );
                draw_text(
                    s.ctx,
                    s.dwrite,
                    &net.ssid,
                    [rr[0] + 34.0, rr[1] + 6.0, pw - 122.0, 16.0],
                    11.0,
                    600,
                    pri,
                    false,
                    false,
                );
                let mut sub_parts = Vec::new();
                if net.connected {
                    sub_parts.push("Connected".to_string());
                    if let Some(ip) = &conn.wifi.ipv4 {
                        sub_parts.push(ip.clone());
                    }
                } else if net.has_profile {
                    sub_parts.push("Saved".to_string());
                }
                sub_parts.push(if net.secured { "Secured" } else { "Open" }.to_string());
                sub_parts.push(format!("{}%", net.signal_percent));
                draw_text(
                    s.ctx,
                    s.dwrite,
                    &sub_parts.join(" · "),
                    [rr[0] + 34.0, rr[1] + 22.0, pw - 122.0, 14.0],
                    9.4,
                    400,
                    if net.connected { accent } else { sec },
                    false,
                    false,
                );

                let act_r = [rr[0] + pw - 82.0, rr[1] + 10.0, 74.0, 22.0];
                let act_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, act_r));
                draw_glass_pill(
                    s.ctx,
                    act_r,
                    7.0,
                    if net.connected {
                        [0.95, 0.40, 0.44, if act_hov { 0.24 } else { 0.14 }]
                    } else {
                        [accent[0], accent[1], accent[2], if act_hov { 0.26 } else { 0.16 }]
                    },
                    if net.connected {
                        [0.95, 0.40, 0.44, 0.34]
                    } else {
                        [accent[0], accent[1], accent[2], 0.34]
                    },
                    0.7,
                );
                draw_text_centered(
                    s.ctx,
                    s.dwrite,
                    if net.connected { "Disconnect" } else { "Connect" },
                    act_r,
                    9.5,
                    600,
                    pri,
                );
                if ry + row_h >= cur_y && ry <= cur_y + list_h {
                    s.hits.push(PopupHit {
                        rect: act_r,
                        kind: if net.connected {
                            PopupHitKind::DisconnectWifi
                        } else {
                            PopupHitKind::ConnectWifi {
                                ssid: net.ssid.clone(),
                                profile_name: net.profile_name.clone(),
                            }
                        },
                    });
                }
            }
            ry += row_h + row_gap;
        }

        unsafe {
            s.ctx.PopAxisAlignedClip();
        }
    } else {
        // Bluetooth tab
        draw_text(
            s.ctx,
            s.dwrite,
            "Paired Devices",
            [px + 2.0, cur_y + 2.0, pw - 122.0, 16.0],
            10.6,
            600,
            sec,
            false,
            false,
        );
        let bt_set_btn = [px + pw - 114.0, cur_y, 114.0, 20.0];
        let bt_set_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, bt_set_btn));
        draw_glass_pill(
            s.ctx,
            bt_set_btn,
            7.0,
            surface_fill(input.tokens, if bt_set_hov { 0.14 } else { 0.08 }),
            line,
            0.7,
        );
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Windows Settings",
            bt_set_btn,
            9.6,
            600,
            pri,
        );
        s.hits.push(PopupHit {
            rect: bt_set_btn,
            kind: PopupHitKind::OpenWindowsBluetoothSettings,
        });
        cur_y += 26.0;

        let list_h = (py + ph - cur_y).max(60.0);
        if !conn.bluetooth.adapter_present {
            *s.max_scroll_y = 0.0;
            *s.scroll_y = 0.0;
            draw_glass_pill(s.ctx, [px, cur_y, pw, 96.0], 12.0, soft, line, 0.75);
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "No Bluetooth adapter detected",
                [px + 12.0, cur_y + 34.0, pw - 24.0, 20.0],
                11.8,
                600,
                pri,
            );
            return;
        }
        if !conn.bluetooth.enabled {
            *s.max_scroll_y = 0.0;
            *s.scroll_y = 0.0;
            draw_glass_pill(s.ctx, [px, cur_y, pw, 108.0], 12.0, soft, line, 0.75);
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "Bluetooth is turned off",
                [px + 12.0, cur_y + 18.0, pw - 24.0, 20.0],
                12.0,
                600,
                pri,
            );
            let on_btn = [px + pw * 0.5 - 66.0, cur_y + 52.0, 132.0, 28.0];
            let on_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, on_btn));
            draw_glass_pill(
                s.ctx,
                on_btn,
                9.0,
                [accent[0], accent[1], accent[2], if on_hov { 0.28 } else { 0.18 }],
                [accent[0], accent[1], accent[2], 0.42],
                0.8,
            );
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "Turn On Bluetooth",
                on_btn,
                10.6,
                600,
                pri,
            );
            s.hits.push(PopupHit {
                rect: on_btn,
                kind: PopupHitKind::ToggleBluetooth(true),
            });
            return;
        }

        let devs = &conn.bluetooth.devices;
        if devs.is_empty() {
            *s.max_scroll_y = 0.0;
            *s.scroll_y = 0.0;
            draw_glass_pill(s.ctx, [px, cur_y, pw, 96.0], 12.0, soft, line, 0.75);
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "No paired Bluetooth devices found",
                [px + 12.0, cur_y + 24.0, pw - 24.0, 20.0],
                11.4,
                600,
                pri,
            );
            draw_text_centered(
                s.ctx,
                s.dwrite,
                "Open Windows Settings above to pair a device",
                [px + 12.0, cur_y + 48.0, pw - 24.0, 18.0],
                9.8,
                400,
                sec,
            );
            return;
        }

        let row_h = 40.0;
        let row_gap = 6.0;
        let total_h = devs.len() as f32 * row_h + (devs.len().saturating_sub(1) as f32) * row_gap;
        *s.max_scroll_y = (total_h - list_h).max(0.0);
        *s.scroll_y = (*s.scroll_y).clamp(0.0, *s.max_scroll_y);

        let clip_rect = D2D_RECT_F {
            left: px - 2.0,
            top: cur_y - 2.0,
            right: px + pw + 2.0,
            bottom: cur_y + list_h + 2.0,
        };
        unsafe {
            s.ctx
                .PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }

        let mut ry = cur_y - *s.scroll_y;
        for dev in devs {
            if ry + row_h >= cur_y - 4.0 && ry <= cur_y + list_h + 4.0 {
                let rr = [px, ry, pw, row_h];
                let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, rr));
                draw_glass_pill(
                    s.ctx,
                    rr,
                    10.0,
                    if dev.connected {
                        [accent[0], accent[1], accent[2], if hov { 0.20 } else { 0.14 }]
                    } else {
                        surface_fill(input.tokens, if hov { 0.13 } else { 0.06 })
                    },
                    if dev.connected {
                        [accent[0], accent[1], accent[2], 0.36]
                    } else {
                        line
                    },
                    0.75,
                );
                draw_bluetooth_icon(
                    s.ctx,
                    s.d2d_factory,
                    [rr[0] + 10.0, rr[1] + 11.0, 18.0, 18.0],
                    true,
                    dev.connected,
                    pri,
                    accent,
                );
                draw_text(
                    s.ctx,
                    s.dwrite,
                    &dev.name,
                    [rr[0] + 34.0, rr[1] + 6.0, pw - 118.0, 16.0],
                    11.0,
                    600,
                    pri,
                    false,
                    false,
                );
                draw_text(
                    s.ctx,
                    s.dwrite,
                    if dev.is_ble { "Bluetooth LE" } else { "Bluetooth" },
                    [rr[0] + 34.0, rr[1] + 22.0, pw - 118.0, 14.0],
                    9.4,
                    400,
                    sec,
                    false,
                    false,
                );
                let badge_r = [rr[0] + pw - 80.0, rr[1] + 10.0, 72.0, 20.0];
                draw_glass_pill(
                    s.ctx,
                    badge_r,
                    7.0,
                    if dev.connected {
                        [0.24, 0.86, 0.56, 0.18]
                    } else {
                        surface_fill(input.tokens, 0.08)
                    },
                    if dev.connected {
                        [0.24, 0.86, 0.56, 0.36]
                    } else {
                        line
                    },
                    0.7,
                );
                draw_text_centered(
                    s.ctx,
                    s.dwrite,
                    if dev.connected { "Connected" } else { "Paired" },
                    badge_r,
                    9.3,
                    600,
                    if dev.connected {
                        [0.36, 0.94, 0.66, 0.98]
                    } else {
                        sec
                    },
                );
                if ry + row_h >= cur_y && ry <= cur_y + list_h {
                    s.hits.push(PopupHit {
                        rect: rr,
                        kind: PopupHitKind::OpenWindowsBluetoothSettings,
                    });
                }
            }
            ry += row_h + row_gap;
        }

        unsafe {
            s.ctx.PopAxisAlignedClip();
        }
    }
}

fn power_glyph_for(action: PowerAction) -> PowerGlyph {
    match action {
        PowerAction::Lock => PowerGlyph::Lock,
        PowerAction::SwitchUser => PowerGlyph::SwitchUser,
        PowerAction::SignOut => PowerGlyph::SignOut,
        PowerAction::Sleep => PowerGlyph::Sleep,
        PowerAction::Restart => PowerGlyph::Restart,
        PowerAction::ShutDown => PowerGlyph::Power,
    }
}

fn draw_power_popup(
    s: &mut PopupDrawState<'_>,
    input: &PopupRenderContext<'_>,
    pending_confirm: Option<PowerAction>,
) {
    let (px, py, pw, _ph) = draw_popup_header(s, input.tokens, "Power & Session", None);
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;

    *s.max_scroll_y = 0.0;
    *s.scroll_y = 0.0;

    let username = current_windows_username();
    draw_text(
        s.ctx,
        s.dwrite,
        &username,
        [px + pw - 110.0, py - 24.0, 110.0, 18.0],
        10.2,
        500,
        sec,
        true,
        false,
    );

    let actions = PowerAction::all();
    let row_h = 38.0;
    let gap = 5.0;
    let mut cy = py + 2.0;

    for (idx, action) in actions.iter().copied().enumerate() {
        if idx == 3 {
            draw_hairline_h(s.ctx, px + 4.0, cy + 3.0, pw - 8.0, line);
            cy += 11.0;
        }
        let rr = [px, cy, pw, row_h];
        let is_confirming = pending_confirm == Some(action);
        let hov = s.cursor.is_some_and(|[cx, cy_cur]| pt_in(cx, cy_cur, rr));

        if is_confirming {
            let warn = if action.is_destructive() {
                [0.96, 0.40, 0.44, 1.0]
            } else {
                accent
            };
            draw_glass_pill(
                s.ctx,
                rr,
                10.0,
                [warn[0], warn[1], warn[2], 0.18],
                [warn[0], warn[1], warn[2], 0.42],
                0.85,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                &format!("{}?", action.label()),
                [rr[0] + 10.0, rr[1] + 9.0, pw - 130.0, 20.0],
                11.0,
                600,
                pri,
                false,
                false,
            );
            let ok_r = [rr[0] + pw - 118.0, rr[1] + 7.0, 58.0, 24.0];
            let ok_hov = s.cursor.is_some_and(|[cx, cy_cur]| pt_in(cx, cy_cur, ok_r));
            draw_glass_pill(
                s.ctx,
                ok_r,
                7.0,
                [warn[0], warn[1], warn[2], if ok_hov { 0.42 } else { 0.28 }],
                [warn[0], warn[1], warn[2], 0.55],
                0.75,
            );
            draw_text_centered(s.ctx, s.dwrite, "Confirm", ok_r, 9.6, 600, pri);
            s.hits.push(PopupHit {
                rect: ok_r,
                kind: PopupHitKind::PowerAction(action),
            });

            let cancel_r = [rr[0] + pw - 56.0, rr[1] + 7.0, 50.0, 24.0];
            let c_hov = s.cursor.is_some_and(|[cx, cy_cur]| pt_in(cx, cy_cur, cancel_r));
            draw_glass_pill(
                s.ctx,
                cancel_r,
                7.0,
                surface_fill(input.tokens, if c_hov { 0.16 } else { 0.08 }),
                line,
                0.7,
            );
            draw_text_centered(s.ctx, s.dwrite, "Cancel", cancel_r, 9.5, 500, sec);
            s.hits.push(PopupHit {
                rect: cancel_r,
                kind: PopupHitKind::CancelPowerConfirm,
            });
        } else {
            let icon_col = if action.is_destructive() && hov {
                [0.98, 0.46, 0.48, 0.98]
            } else if hov {
                accent
            } else {
                pri
            };
            draw_glass_pill(
                s.ctx,
                rr,
                10.0,
                surface_fill(input.tokens, if hov { 0.14 } else { 0.06 }),
                if hov {
                    hairline_color(input.tokens, 0.22)
                } else {
                    line
                },
                0.75,
            );
            draw_power_action_icon(
                s.ctx,
                s.d2d_factory,
                [rr[0] + 10.0, rr[1] + 9.0, 20.0, 20.0],
                power_glyph_for(action),
                icon_col,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                action.label(),
                [rr[0] + 38.0, rr[1] + 5.0, pw - 48.0, 15.0],
                11.0,
                600,
                pri,
                false,
                false,
            );
            draw_text(
                s.ctx,
                s.dwrite,
                action.subtitle(),
                [rr[0] + 38.0, rr[1] + 20.0, pw - 48.0, 13.0],
                9.2,
                400,
                sec,
                false,
                false,
            );
            s.hits.push(PopupHit {
                rect: rr,
                kind: PopupHitKind::PowerAction(action),
            });
        }
        cy += row_h + gap;
    }
}

fn draw_system_battery_popup(s: &mut PopupDrawState<'_>, input: &PopupRenderContext<'_>) {
    let (px, py, pw, _ph) = draw_popup_header(s, input.tokens, "Laptop Battery", None);
    let pri = input.tokens.text_primary;
    let sec = input.tokens.text_secondary;
    let soft = surface_fill(input.tokens, 0.08);
    let line = hairline_color(input.tokens, 0.16);
    let accent = input.accent;
    let batt = input.system_battery;

    *s.max_scroll_y = 0.0;
    *s.scroll_y = 0.0;

    // Power source pill in header right
    let source_lbl = if batt.ac_online { "AC Power" } else { "On Battery" };
    let source_pill = [px + pw - 86.0, py - 27.0, 86.0, 20.0];
    let source_fill = if batt.ac_online {
        [accent[0], accent[1], accent[2], 0.18]
    } else {
        soft
    };
    let source_border = if batt.ac_online {
        [accent[0], accent[1], accent[2], 0.38]
    } else {
        line
    };
    draw_glass_pill(s.ctx, source_pill, 8.0, source_fill, source_border, 0.75);
    draw_text_centered(
        s.ctx,
        s.dwrite,
        source_lbl,
        source_pill,
        9.6,
        600,
        if batt.ac_online { accent } else { pri },
    );

    // Hero battery card
    let card_y = py + 2.0;
    let card_h = 92.0;
    draw_glass_pill(s.ctx, [px, card_y, pw, card_h], 13.0, soft, line, 0.8);

    let pct_col = battery_status_color(
        batt.percent,
        batt.is_charging,
        false,
        20,
        10,
        input.tokens,
        accent,
        1.0,
    );
    let meter_r = [px + 14.0, card_y + 16.0, 44.0, 22.0];
    draw_battery_meter(
        s.ctx,
        s.d2d_factory,
        meter_r,
        batt.percent,
        batt.is_charging,
        false,
        20,
        10,
        input.tokens,
        accent,
        1.0,
    );
    if batt.is_charging {
        draw_charging_bolt_icon(
            s.ctx,
            s.d2d_factory,
            [meter_r[0] + 15.0, meter_r[1] + 4.0, 12.0, 14.0],
            [1.0, 1.0, 1.0, 0.96],
        );
    }

    draw_text(
        s.ctx,
        s.dwrite,
        &format!("{}%", batt.percent),
        [px + 68.0, card_y + 11.0, 90.0, 30.0],
        23.0,
        700,
        pct_col,
        false,
        false,
    );

    if batt.battery_saver {
        let saver_r = [px + pw - 104.0, card_y + 14.0, 90.0, 20.0];
        draw_glass_pill(
            s.ctx,
            saver_r,
            8.0,
            [0.24, 0.82, 0.48, 0.18],
            [0.24, 0.82, 0.48, 0.42],
            0.75,
        );
        draw_text_centered(
            s.ctx,
            s.dwrite,
            "Battery Saver",
            saver_r,
            9.2,
            600,
            [0.42, 0.92, 0.62, 1.0],
        );
    }

    let status_text = if batt.is_charging {
        "Charging via AC adapter".to_string()
    } else if batt.ac_online && batt.percent >= 99 {
        "Fully charged · Plugged in".to_string()
    } else if batt.ac_online {
        "Plugged in · Not charging".to_string()
    } else if let Some(secs) = batt.remaining_secs {
        format!("{} remaining", format_estimated_time(secs))
    } else {
        "Discharging · Estimating time...".to_string()
    };
    draw_text(
        s.ctx,
        s.dwrite,
        &status_text,
        [px + 14.0, card_y + 47.0, pw - 28.0, 16.0],
        10.6,
        500,
        sec,
        false,
        false,
    );

    draw_progress_bar(
        s.ctx,
        [px + 14.0, card_y + 72.0, pw - 28.0, 6.0],
        (f32::from(batt.percent) / 100.0).clamp(0.0, 1.0),
        surface_fill(input.tokens, 0.12),
        pct_col,
    );

    // Performance mode section
    let mut cur_y = card_y + card_h + 12.0;
    draw_text(
        s.ctx,
        s.dwrite,
        "POWER MODE",
        [px + 2.0, cur_y, pw - 4.0, 14.0],
        9.2,
        600,
        sec,
        false,
        false,
    );
    cur_y += 18.0;

    let mode_h = 44.0;
    let mode_gap = 7.0;
    for mode in PowerPerformanceMode::all() {
        let mr = [px, cur_y, pw, mode_h];
        let active = batt.power_mode == mode;
        let hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, mr));
        let fill = if active {
            [accent[0], accent[1], accent[2], if hov { 0.22 } else { 0.16 }]
        } else {
            surface_fill(input.tokens, if hov { 0.13 } else { 0.06 })
        };
        let border = if active {
            [accent[0], accent[1], accent[2], 0.48]
        } else if hov {
            hairline_color(input.tokens, 0.24)
        } else {
            line
        };
        draw_glass_pill(s.ctx, mr, 10.0, fill, border, 0.8);

        let dot_r = [mr[0] + 12.0, mr[1] + 16.0, 11.0, 11.0];
        if active {
            draw_glass_pill(s.ctx, dot_r, 5.5, accent, accent, 0.8);
        } else {
            draw_glass_pill(s.ctx, dot_r, 5.5, [0.0; 4], hairline_color(input.tokens, 0.34), 1.0);
        }

        draw_text(
            s.ctx,
            s.dwrite,
            mode.label(),
            [mr[0] + 32.0, mr[1] + 6.0, pw - 44.0, 16.0],
            11.0,
            600,
            pri,
            false,
            false,
        );
        draw_text(
            s.ctx,
            s.dwrite,
            mode.subtitle(),
            [mr[0] + 32.0, mr[1] + 23.0, pw - 44.0, 14.0],
            9.2,
            400,
            sec,
            false,
            false,
        );
        s.hits.push(PopupHit {
            rect: mr,
            kind: PopupHitKind::SelectPowerMode(mode),
        });
        cur_y += mode_h + mode_gap;
    }

    let footer_y = cur_y + 3.0;
    let footer_btn = [px, footer_y, pw, 32.0];
    let f_hov = s.cursor.is_some_and(|[cx, cy]| pt_in(cx, cy, footer_btn));
    draw_glass_pill(
        s.ctx,
        footer_btn,
        9.0,
        surface_fill(input.tokens, if f_hov { 0.14 } else { 0.08 }),
        hairline_color(input.tokens, if f_hov { 0.26 } else { 0.16 }),
        0.75,
    );
    draw_text_centered(
        s.ctx,
        s.dwrite,
        "Windows Power Settings",
        footer_btn,
        10.4,
        600,
        pri,
    );
    s.hits.push(PopupHit {
        rect: footer_btn,
        kind: PopupHitKind::OpenWindowsPowerSettings,
    });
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
}
