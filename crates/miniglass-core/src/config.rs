use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeId {
    #[default]
    LiquidGlass,
    FrostedMatte,
    OledPure,
    CrystalLight,
}

impl ThemeId {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::LiquidGlass => "Liquid Glass",
            Self::FrostedMatte => "Frosted Matte",
            Self::OledPure => "OLED Pure",
            Self::CrystalLight => "Crystal Light",
        }
    }

    pub fn all() -> [Self; 4] {
        [
            Self::LiquidGlass,
            Self::FrostedMatte,
            Self::OledPure,
            Self::CrystalLight,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AccentMode {
    #[default]
    AdaptiveWallpaper,
    Manual,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DockPosition {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DockVisibilityMode {
    AlwaysOnTop,
    #[default]
    ReserveWorkArea,
    AutoHide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DockZone {
    Left,
    Center,
    #[default]
    Right,
}

impl DockZone {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Left => "Left Zone",
            Self::Center => "Center Zone",
            Self::Right => "Right Zone",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockWidgetKind {
    Launcher,
    AppsStrip,
    MediaLyrics,
    Weather,
    AlarmsTimers,
    HardwareStats,
    Battery,
    SystemBattery,
    Connectivity,
    QuickControls,
    Clock,
    Notifications,
    TrayOverflow,
    TraySettings,
    Power,
    CustomButton,
    FolderStack,
    VirtualDesktops,
    FocusMode,
}

impl DockWidgetKind {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Launcher => "Launchpad Button",
            Self::AppsStrip => "Pinned & Running Apps",
            Self::MediaLyrics => "Media & Lyrics",
            Self::Weather => "Weather",
            Self::AlarmsTimers => "Alarms, Stopwatch & Timers",
            Self::HardwareStats => "System Telemetry",
            Self::Battery => "Peripheral Batteries",
            Self::SystemBattery => "Laptop Battery & Power Mode",
            Self::Connectivity => "Network & Bluetooth",
            Self::QuickControls => "Volume Control",
            Self::Clock => "Clock & Date",
            Self::Notifications => "Notification Center",
            Self::TrayOverflow => "System Tray (^)",
            Self::TraySettings => "Settings Button",
            Self::Power => "Power & Session",
            Self::CustomButton => "Custom Shortcut",
            Self::FolderStack => "Folder Stack",
            Self::VirtualDesktops => "Virtual Desktops",
            Self::FocusMode => "Focus Mode",
        }
    }

    pub fn default_id(self) -> &'static str {
        match self {
            Self::Launcher => "launcher",
            Self::AppsStrip => "apps_strip",
            Self::MediaLyrics => "media_lyrics",
            Self::Weather => "weather",
            Self::AlarmsTimers => "alarms_timers",
            Self::HardwareStats => "hardware_stats",
            Self::Battery => "battery",
            Self::SystemBattery => "system_battery",
            Self::Connectivity => "connectivity",
            Self::QuickControls => "quick_controls",
            Self::Clock => "clock",
            Self::Notifications => "notifications",
            Self::TrayOverflow => "tray_overflow",
            Self::TraySettings => "tray_settings",
            Self::Power => "power",
            Self::CustomButton => "custom_button",
            Self::FolderStack => "folder_stack",
            Self::VirtualDesktops => "virtual_desktops",
            Self::FocusMode => "focus_mode",
        }
    }

    pub fn default_zone(self) -> DockZone {
        match self {
            Self::Launcher => DockZone::Left,
            Self::AppsStrip => DockZone::Center,
            _ => DockZone::Right,
        }
    }

    pub fn toggleable_modules() -> &'static [Self] {
        &[
            Self::MediaLyrics,
            Self::Weather,
            Self::AlarmsTimers,
            Self::HardwareStats,
            Self::Battery,
            Self::SystemBattery,
            Self::Connectivity,
            Self::QuickControls,
            Self::Clock,
            Self::TrayOverflow,
            Self::TraySettings,
            Self::Power,
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CustomDockButton {
    pub id: String,
    pub label: String,
    pub icon_path: String,
    pub command: String,
    pub args: String,
    pub zone: DockZone,
    pub visible: bool,
}

impl Default for CustomDockButton {
    fn default() -> Self {
        Self {
            id: "custom-1".into(),
            label: "Shortcut".into(),
            icon_path: String::new(),
            command: "explorer.exe".into(),
            args: String::new(),
            zone: DockZone::Right,
            visible: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DockWidgetConfig {
    pub id: String,
    pub kind: DockWidgetKind,
    pub zone: DockZone,
    pub visible: bool,
    pub label: String,
    pub command: String,
    pub args: String,
    pub icon_path: String,
}

impl Default for DockWidgetConfig {
    fn default() -> Self {
        Self {
            id: "weather".into(),
            kind: DockWidgetKind::Weather,
            zone: DockZone::Right,
            visible: true,
            label: String::new(),
            command: String::new(),
            args: String::new(),
            icon_path: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DockAlarmItem {
    pub id: String,
    pub label: String,
    pub hour: u8,
    pub minute: u8,
    pub enabled: bool,
}

impl Default for DockAlarmItem {
    fn default() -> Self {
        Self {
            id: "alarm-1".into(),
            label: "Alarm".into(),
            hour: 9,
            minute: 0,
            enabled: false,
        }
    }
}

pub fn default_dock_widgets() -> Vec<DockWidgetConfig> {
    [
        DockWidgetKind::Launcher,
        DockWidgetKind::AppsStrip,
        DockWidgetKind::MediaLyrics,
        DockWidgetKind::Weather,
        DockWidgetKind::AlarmsTimers,
        DockWidgetKind::HardwareStats,
        DockWidgetKind::Battery,
        DockWidgetKind::SystemBattery,
        DockWidgetKind::Connectivity,
        DockWidgetKind::QuickControls,
        DockWidgetKind::Clock,
        DockWidgetKind::TrayOverflow,
        DockWidgetKind::TraySettings,
        DockWidgetKind::Power,
    ]
    .into_iter()
    .map(|kind| DockWidgetConfig {
        id: kind.default_id().into(),
        kind,
        zone: kind.default_zone(),
        visible: true,
        label: String::new(),
        command: String::new(),
        args: String::new(),
        icon_path: String::new(),
    })
    .collect()
}

fn ensure_dock_widget_entry(
    widgets: &mut Vec<DockWidgetConfig>,
    kind: DockWidgetKind,
    visible: bool,
    insert_before: &[DockWidgetKind],
) {
    if widgets.iter().any(|w| w.kind == kind) {
        return;
    }
    let pos = if insert_before.is_empty() {
        widgets.len()
    } else {
        widgets
            .iter()
            .position(|w| insert_before.contains(&w.kind))
            .unwrap_or(widgets.len())
    };
    widgets.insert(
        pos,
        DockWidgetConfig {
            id: kind.default_id().into(),
            kind,
            zone: kind.default_zone(),
            visible,
            label: String::new(),
            command: String::new(),
            args: String::new(),
            icon_path: String::new(),
        },
    );
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DockMonitorConfig {
    pub enabled: bool,
    pub position: DockPosition,
    pub visibility: DockVisibilityMode,
    pub scale: f32,
    pub edge_margin: i32,
    pub auto_hide_delay_ms: u32,
    pub auto_hide_show_on_desktop: bool,
    pub adaptive_compact_bar: bool,
    pub show_running_apps: bool,
    pub show_clock: bool,
    pub show_hardware_stats: bool,
    pub show_battery: bool,
    pub show_system_battery: bool,
    pub show_connectivity: bool,
    pub show_media_controls: bool,
    pub show_quick_controls: bool,
    pub show_alarms_badge: bool,
    pub show_tray_button: bool,
    pub show_tray_overflow: bool,
    pub show_power: bool,
    pub show_weather: bool,
    pub show_lyrics: bool,
    pub widgets: Vec<DockWidgetConfig>,
}

impl Default for DockMonitorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            position: DockPosition::Bottom,
            visibility: DockVisibilityMode::ReserveWorkArea,
            scale: 1.0,
            edge_margin: 12,
            auto_hide_delay_ms: 1400,
            auto_hide_show_on_desktop: false,
            adaptive_compact_bar: true,
            show_running_apps: true,
            show_clock: true,
            show_hardware_stats: true,
            show_battery: true,
            show_system_battery: true,
            show_connectivity: true,
            show_media_controls: true,
            show_quick_controls: true,
            show_alarms_badge: true,
            show_tray_button: true,
            show_tray_overflow: true,
            show_power: true,
            show_weather: true,
            show_lyrics: true,
            widgets: default_dock_widgets(),
        }
    }
}

impl DockMonitorConfig {
    pub fn legacy_flag_visible(&self, kind: DockWidgetKind) -> bool {
        match kind {
            DockWidgetKind::MediaLyrics => self.show_media_controls,
            DockWidgetKind::Weather => self.show_weather,
            DockWidgetKind::AlarmsTimers => self.show_alarms_badge,
            DockWidgetKind::HardwareStats => self.show_hardware_stats,
            DockWidgetKind::Battery => self.show_battery,
            DockWidgetKind::SystemBattery => self.show_system_battery,
            DockWidgetKind::Connectivity => self.show_connectivity,
            DockWidgetKind::QuickControls => self.show_quick_controls,
            DockWidgetKind::Clock => self.show_clock,
            DockWidgetKind::TrayOverflow => self.show_tray_overflow,
            DockWidgetKind::TraySettings => self.show_tray_button,
            DockWidgetKind::Power => self.show_power,
            DockWidgetKind::Launcher
            | DockWidgetKind::AppsStrip
            | DockWidgetKind::Notifications
            | DockWidgetKind::CustomButton
            | DockWidgetKind::FolderStack
            | DockWidgetKind::VirtualDesktops
            | DockWidgetKind::FocusMode => true,
        }
    }

    pub fn set_legacy_flag(&mut self, kind: DockWidgetKind, visible: bool) {
        match kind {
            DockWidgetKind::MediaLyrics => self.show_media_controls = visible,
            DockWidgetKind::Weather => self.show_weather = visible,
            DockWidgetKind::AlarmsTimers => self.show_alarms_badge = visible,
            DockWidgetKind::HardwareStats => self.show_hardware_stats = visible,
            DockWidgetKind::Battery => self.show_battery = visible,
            DockWidgetKind::SystemBattery => self.show_system_battery = visible,
            DockWidgetKind::Connectivity => self.show_connectivity = visible,
            DockWidgetKind::QuickControls => self.show_quick_controls = visible,
            DockWidgetKind::Clock => self.show_clock = visible,
            DockWidgetKind::TrayOverflow => self.show_tray_overflow = visible,
            DockWidgetKind::TraySettings => self.show_tray_button = visible,
            DockWidgetKind::Power => self.show_power = visible,
            DockWidgetKind::Launcher
            | DockWidgetKind::AppsStrip
            | DockWidgetKind::Notifications
            | DockWidgetKind::CustomButton
            | DockWidgetKind::FolderStack
            | DockWidgetKind::VirtualDesktops
            | DockWidgetKind::FocusMode => {}
        }
    }

    fn inject_default_optional_widgets(&self, list: &mut Vec<DockWidgetConfig>) {
        ensure_dock_widget_entry(
            list,
            DockWidgetKind::Battery,
            self.show_battery,
            &[DockWidgetKind::QuickControls, DockWidgetKind::Clock],
        );
        ensure_dock_widget_entry(
            list,
            DockWidgetKind::SystemBattery,
            self.show_system_battery,
            &[
                DockWidgetKind::Connectivity,
                DockWidgetKind::QuickControls,
                DockWidgetKind::Clock,
            ],
        );
        ensure_dock_widget_entry(
            list,
            DockWidgetKind::Connectivity,
            self.show_connectivity,
            &[DockWidgetKind::QuickControls, DockWidgetKind::Clock],
        );
        ensure_dock_widget_entry(
            list,
            DockWidgetKind::TrayOverflow,
            self.show_tray_overflow,
            &[DockWidgetKind::TraySettings],
        );
        ensure_dock_widget_entry(list, DockWidgetKind::Power, self.show_power, &[]);
    }

    pub fn ensure_widgets_initialized(&mut self) {
        if self.widgets.is_empty() {
            self.widgets = default_dock_widgets();
        } else {
            let mut list = std::mem::take(&mut self.widgets);
            self.inject_default_optional_widgets(&mut list);
            self.widgets = list;
        }
    }

    pub fn effective_widgets(&self, custom_buttons: &[CustomDockButton]) -> Vec<DockWidgetConfig> {
        let mut out = if self.widgets.is_empty() {
            default_dock_widgets()
        } else {
            self.widgets.clone()
        };
        self.inject_default_optional_widgets(&mut out);
        for w in &mut out {
            if w.kind != DockWidgetKind::CustomButton {
                w.visible = w.visible && self.legacy_flag_visible(w.kind);
            }
        }
        for btn in custom_buttons {
            if !out.iter().any(|w| w.id == btn.id) {
                out.push(DockWidgetConfig {
                    id: btn.id.clone(),
                    kind: DockWidgetKind::CustomButton,
                    zone: btn.zone,
                    visible: btn.visible,
                    label: btn.label.clone(),
                    command: btn.command.clone(),
                    args: btn.args.clone(),
                    icon_path: btn.icon_path.clone(),
                });
            }
        }
        out
    }

    pub fn set_widget_visible(&mut self, widget_id: &str, kind: DockWidgetKind, visible: bool) {
        self.ensure_widgets_initialized();
        self.set_legacy_flag(kind, visible);
        if let Some(w) = self.widgets.iter_mut().find(|w| w.id == widget_id) {
            w.visible = visible;
        } else if visible {
            self.widgets.push(DockWidgetConfig {
                id: widget_id.to_string(),
                kind,
                zone: kind.default_zone(),
                visible: true,
                label: String::new(),
                command: String::new(),
                args: String::new(),
                icon_path: String::new(),
            });
        }
    }

    pub fn move_widget(&mut self, widget_id: &str, delta: isize) -> bool {
        self.ensure_widgets_initialized();
        let Some(pos) = self.widgets.iter().position(|w| w.id == widget_id) else {
            return false;
        };
        let zone = self.widgets[pos].zone;
        let same_zone_indices: Vec<usize> = self
            .widgets
            .iter()
            .enumerate()
            .filter_map(|(i, w)| if w.zone == zone && w.visible { Some(i) } else { None })
            .collect();
        let Some(zone_pos) = same_zone_indices.iter().position(|&i| i == pos) else {
            return false;
        };
        let target_zone_pos = (zone_pos as isize + delta).clamp(0, (same_zone_indices.len() - 1) as isize) as usize;
        if target_zone_pos == zone_pos {
            return false;
        }
        let target_idx = same_zone_indices[target_zone_pos];
        self.widgets.swap(pos, target_idx);
        true
    }

    pub fn set_widget_zone(&mut self, widget_id: &str, zone: DockZone) -> bool {
        self.ensure_widgets_initialized();
        if let Some(w) = self.widgets.iter_mut().find(|w| w.id == widget_id) {
            w.zone = zone;
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PinnedApp {
    pub id: String,
    pub name: String,
    pub exec_path: String,
    pub args: String,
    #[serde(default)]
    pub icon_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldClockEntry {
    pub id: String,
    pub city: String,
    pub utc_offset_minutes: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockStackConfig {
    pub id: String,
    pub name: String,
    pub folder_path: String,
    pub max_items: usize,
}

impl Default for DockStackConfig {
    fn default() -> Self {
        Self {
            id: "stack-downloads".into(),
            name: "Downloads".into(),
            folder_path: String::new(),
            max_items: 12,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DockConfig {
    pub enabled: bool,
    pub icon_size: f32,
    pub hover_magnification: f32,
    pub clock_24h: bool,
    pub clock_show_seconds: bool,
    pub world_clocks: Vec<WorldClockEntry>,
    pub show_lyrics_in_dock: bool,
    pub weather_city: String,
    pub weather_fahrenheit: bool,
    pub show_window_previews: bool,
    pub enable_drag_drop: bool,
    pub show_attention_badges: bool,
    pub show_progress_indicators: bool,
    pub custom_buttons: Vec<CustomDockButton>,
    pub alarms: Vec<DockAlarmItem>,
    pub stacks: Vec<DockStackConfig>,
    pub pinned_apps: Vec<PinnedApp>,
    pub per_monitor: BTreeMap<String, DockMonitorConfig>,
    pub default_monitor: DockMonitorConfig,
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            icon_size: 32.0,
            hover_magnification: 1.18,
            clock_24h: true,
            clock_show_seconds: false,
            world_clocks: Vec::new(),
            show_lyrics_in_dock: true,
            weather_city: String::new(),
            weather_fahrenheit: false,
            show_window_previews: true,
            enable_drag_drop: true,
            show_attention_badges: true,
            show_progress_indicators: true,
            custom_buttons: Vec::new(),
            alarms: Vec::new(),
            stacks: Vec::new(),
            pinned_apps: vec![
                PinnedApp {
                    id: "explorer".into(),
                    name: "Explorer".into(),
                    exec_path: "explorer.exe".into(),
                    args: String::new(),
                    icon_path: String::new(),
                },
                PinnedApp {
                    id: "terminal".into(),
                    name: "Terminal".into(),
                    exec_path: "wt.exe".into(),
                    args: String::new(),
                    icon_path: String::new(),
                },
                PinnedApp {
                    id: "settings".into(),
                    name: "MiniGlass Settings".into(),
                    exec_path: "miniglass://settings".into(),
                    args: String::new(),
                    icon_path: String::new(),
                },
            ],
            per_monitor: BTreeMap::new(),
            default_monitor: DockMonitorConfig::default(),
        }
    }
}

impl DockConfig {
    pub fn config_for_monitor(&self, monitor_id: &str) -> DockMonitorConfig {
        self.per_monitor
            .get(monitor_id)
            .cloned()
            .unwrap_or_else(|| self.default_monitor.clone())
    }

    pub fn config_for_monitor_mut(&mut self, monitor_id: &str) -> &mut DockMonitorConfig {
        if self.per_monitor.contains_key(monitor_id) {
            self.per_monitor
                .get_mut(monitor_id)
                .expect("checked contains_key")
        } else {
            &mut self.default_monitor
        }
    }

    pub fn reorder_pinned_app(&mut self, from_index: usize, to_index: usize) -> bool {
        if from_index >= self.pinned_apps.len()
            || to_index >= self.pinned_apps.len()
            || from_index == to_index
        {
            return false;
        }
        let item = self.pinned_apps.remove(from_index);
        self.pinned_apps.insert(to_index, item);
        true
    }

    pub fn move_pinned_app_by(&mut self, index: usize, delta: isize) -> bool {
        if index >= self.pinned_apps.len() {
            return false;
        }
        let target = (index as isize + delta).clamp(0, (self.pinned_apps.len() - 1) as isize) as usize;
        self.reorder_pinned_app(index, target)
    }

    pub fn pin_app(&mut self, app: PinnedApp) -> bool {
        let exec_low = app.exec_path.to_ascii_lowercase();
        let args_low = app.args.to_ascii_lowercase();
        if self
            .pinned_apps
            .iter()
            .any(|p| p.exec_path.to_ascii_lowercase() == exec_low && p.args.to_ascii_lowercase() == args_low)
        {
            return false;
        }
        self.pinned_apps.push(app);
        true
    }

    pub fn unpin_app_at(&mut self, index: usize) -> Option<PinnedApp> {
        if index < self.pinned_apps.len() {
            Some(self.pinned_apps.remove(index))
        } else {
            None
        }
    }

    pub fn update_pinned_app(&mut self, index: usize, app: PinnedApp) -> bool {
        if let Some(slot) = self.pinned_apps.get_mut(index) {
            *slot = app;
            true
        } else {
            false
        }
    }

    pub fn add_custom_button(&mut self, monitor_id: &str, mut btn: CustomDockButton) -> String {
        if btn.id.is_empty() {
            let mut n = self.custom_buttons.len() + 1;
            loop {
                let cand = format!("custom-{n}");
                if !self.custom_buttons.iter().any(|b| b.id == cand) {
                    btn.id = cand;
                    break;
                }
                n += 1;
            }
        }
        let id = btn.id.clone();
        let w = DockWidgetConfig {
            id: id.clone(),
            kind: DockWidgetKind::CustomButton,
            zone: btn.zone,
            visible: btn.visible,
            label: btn.label.clone(),
            command: btn.command.clone(),
            args: btn.args.clone(),
            icon_path: btn.icon_path.clone(),
        };
        self.custom_buttons.push(btn);
        let mcfg = self.config_for_monitor_mut(monitor_id);
        mcfg.ensure_widgets_initialized();
        mcfg.widgets.push(w);
        id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LauncherHotkeyMode {
    #[default]
    WinKeySolo,
    AltSpace,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LaunchpadSectionKind {
    #[default]
    TileGrid,
    WidgetsStrip,
    ShortcutsBar,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LaunchpadTile {
    pub id: String,
    pub label: String,
    pub action: String,
    pub tile_kind: String, // "app", "shortcut", "url", "command", "button", "widget"
    pub page: usize,
    pub icon_path: Option<String>,
    pub accent_hex: Option<String>,
    pub subtitle: Option<String>,
    pub order: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LaunchpadSection {
    pub id: String,
    pub title: String,
    pub kind: LaunchpadSectionKind,
    pub columns: usize,
    pub collapsed: bool,
    pub order: usize,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub tiles: Vec<LaunchpadTile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LauncherConfig {
    pub enabled: bool,
    pub hotkey_mode: LauncherHotkeyMode,
    pub open_on_cursor_monitor: bool,
    pub fixed_monitor_id: Option<String>,
    pub columns: usize,
    pub rows: usize,
    pub web_search_template: String,
    pub enable_frecency: bool,
    pub enable_open_windows_search: bool,
    pub enable_file_search: bool,
    pub enable_clipboard_history: bool,
    pub persist_clipboard_history: bool,
    pub clipboard_max_items: usize,
    pub enable_unit_converter: bool,
    pub enable_currency_converter: bool,
    pub tiles: Vec<LaunchpadTile>,
    #[serde(default = "Vec::new")]
    pub sections: Vec<LaunchpadSection>,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        let default_tiles = vec![
            LaunchpadTile {
                id: "tile-clock".into(),
                label: "Clock".into(),
                action: "widget:clock_calendar".into(),
                tile_kind: "widget".into(),
                page: 0,
                order: 0,
                ..Default::default()
            },
            LaunchpadTile {
                id: "tile-media".into(),
                label: "Now Playing".into(),
                action: "widget:media_player".into(),
                tile_kind: "widget".into(),
                page: 0,
                order: 1,
                ..Default::default()
            },
            LaunchpadTile {
                id: "tile-stats".into(),
                label: "System Stats".into(),
                action: "widget:system_monitor".into(),
                tile_kind: "widget".into(),
                page: 0,
                order: 2,
                ..Default::default()
            },
            LaunchpadTile {
                id: "tile-explorer".into(),
                label: "Files".into(),
                action: "explorer.exe".into(),
                tile_kind: "app".into(),
                page: 0,
                order: 0,
                ..Default::default()
            },
            LaunchpadTile {
                id: "tile-terminal".into(),
                label: "Terminal".into(),
                action: "wt.exe".into(),
                tile_kind: "app".into(),
                page: 0,
                order: 1,
                ..Default::default()
            },
            LaunchpadTile {
                id: "tile-settings".into(),
                label: "MiniGlass".into(),
                action: "miniglass://settings".into(),
                tile_kind: "command".into(),
                page: 0,
                order: 0,
                ..Default::default()
            },
        ];

        let default_sections = vec![
            LaunchpadSection {
                id: "sec-widgets".into(),
                title: "Quick Widgets".into(),
                kind: LaunchpadSectionKind::WidgetsStrip,
                columns: 3,
                collapsed: false,
                order: 0,
                x: None,
                y: None,
                width: None,
                height: None,
                tiles: vec![
                    LaunchpadTile {
                        id: "tile-clock".into(),
                        label: "Clock".into(),
                        action: "widget:clock_calendar".into(),
                        tile_kind: "widget".into(),
                        order: 0,
                        ..Default::default()
                    },
                    LaunchpadTile {
                        id: "tile-media".into(),
                        label: "Now Playing".into(),
                        action: "widget:media_player".into(),
                        tile_kind: "widget".into(),
                        order: 1,
                        ..Default::default()
                    },
                    LaunchpadTile {
                        id: "tile-stats".into(),
                        label: "System Stats".into(),
                        action: "widget:system_monitor".into(),
                        tile_kind: "widget".into(),
                        order: 2,
                        ..Default::default()
                    },
                ],
            },
            LaunchpadSection {
                id: "sec-pinned".into(),
                title: "Pinned & Apps".into(),
                kind: LaunchpadSectionKind::TileGrid,
                columns: 6,
                collapsed: false,
                order: 1,
                x: None,
                y: None,
                width: None,
                height: None,
                tiles: vec![
                    LaunchpadTile {
                        id: "tile-explorer".into(),
                        label: "Files".into(),
                        action: "explorer.exe".into(),
                        tile_kind: "app".into(),
                        order: 0,
                        ..Default::default()
                    },
                    LaunchpadTile {
                        id: "tile-terminal".into(),
                        label: "Terminal".into(),
                        action: "wt.exe".into(),
                        tile_kind: "app".into(),
                        order: 1,
                        ..Default::default()
                    },
                    LaunchpadTile {
                        id: "tile-notepad".into(),
                        label: "Notepad".into(),
                        action: "notepad.exe".into(),
                        tile_kind: "app".into(),
                        order: 2,
                        ..Default::default()
                    },
                    LaunchpadTile {
                        id: "tile-calc".into(),
                        label: "Calculator".into(),
                        action: "calc.exe".into(),
                        tile_kind: "app".into(),
                        order: 3,
                        ..Default::default()
                    },
                ],
            },
            LaunchpadSection {
                id: "sec-actions".into(),
                title: "Shortcuts & Actions".into(),
                kind: LaunchpadSectionKind::ShortcutsBar,
                columns: 6,
                collapsed: false,
                order: 2,
                x: None,
                y: None,
                width: None,
                height: None,
                tiles: vec![
                    LaunchpadTile {
                        id: "tile-settings".into(),
                        label: "MiniGlass".into(),
                        action: "miniglass://settings".into(),
                        tile_kind: "command".into(),
                        order: 0,
                        ..Default::default()
                    },
                    LaunchpadTile {
                        id: "tile-next-wall".into(),
                        label: "Next Wallpaper".into(),
                        action: "miniglass://next_wallpaper".into(),
                        tile_kind: "button".into(),
                        order: 1,
                        ..Default::default()
                    },
                    LaunchpadTile {
                        id: "tile-edit-widgets".into(),
                        label: "Edit Widgets".into(),
                        action: "miniglass://edit_widgets".into(),
                        tile_kind: "button".into(),
                        order: 2,
                        ..Default::default()
                    },
                    LaunchpadTile {
                        id: "tile-web-docs".into(),
                        label: "DuckDuckGo".into(),
                        action: "https://duckduckgo.com".into(),
                        tile_kind: "url".into(),
                        order: 3,
                        ..Default::default()
                    },
                ],
            },
        ];

        Self {
            enabled: true,
            hotkey_mode: LauncherHotkeyMode::WinKeySolo,
            open_on_cursor_monitor: true,
            fixed_monitor_id: None,
            columns: 6,
            rows: 3,
            web_search_template: "https://duckduckgo.com/?q={query}".into(),
            enable_frecency: true,
            enable_open_windows_search: true,
            enable_file_search: true,
            enable_clipboard_history: true,
            persist_clipboard_history: false,
            clipboard_max_items: 30,
            enable_unit_converter: true,
            enable_currency_converter: true,
            tiles: default_tiles,
            sections: default_sections,
        }
    }
}

impl LauncherConfig {
    /// Returns sections ordered by `order`, migrating legacy `tiles` when `sections` is empty.
    pub fn resolved_sections(&self) -> Vec<LaunchpadSection> {
        if !self.sections.is_empty() {
            let mut secs = self.sections.clone();
            secs.sort_by_key(|s| s.order);
            for sec in &mut secs {
                sec.tiles.sort_by_key(|t| t.order);
            }
            return secs;
        }
        let mut widgets = Vec::new();
        let mut pinned = Vec::new();
        let mut actions = Vec::new();
        for (idx, mut tile) in self.tiles.clone().into_iter().enumerate() {
            tile.order = idx;
            match tile.tile_kind.as_str() {
                "widget" => widgets.push(tile),
                "command" | "button" | "url" | "shortcut" => actions.push(tile),
                _ => pinned.push(tile),
            }
        }
        let mut out = Vec::new();
        if !widgets.is_empty() {
            out.push(LaunchpadSection {
                id: "sec-widgets".into(),
                title: "Quick Widgets".into(),
                kind: LaunchpadSectionKind::WidgetsStrip,
                columns: 3,
                collapsed: false,
                order: 0,
                x: None,
                y: None,
                width: None,
                height: None,
                tiles: widgets,
            });
        }
        if !pinned.is_empty() {
            out.push(LaunchpadSection {
                id: "sec-pinned".into(),
                title: "Pinned & Apps".into(),
                kind: LaunchpadSectionKind::TileGrid,
                columns: self.columns.max(3),
                collapsed: false,
                order: 1,
                x: None,
                y: None,
                width: None,
                height: None,
                tiles: pinned,
            });
        }
        if !actions.is_empty() {
            out.push(LaunchpadSection {
                id: "sec-actions".into(),
                title: "Shortcuts & Actions".into(),
                kind: LaunchpadSectionKind::ShortcutsBar,
                columns: self.columns.max(3),
                collapsed: false,
                order: 2,
                x: None,
                y: None,
                width: None,
                height: None,
                tiles: actions,
            });
        }
        out
    }

    pub fn ensure_sections_initialized(&mut self) {
        if self.sections.is_empty() {
            self.sections = self.resolved_sections();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetKind {
    MediaPlayer,
    ClockCalendar,
    TodoNotes,
    Calculator,
    AlarmStopwatch,
    SystemMonitor,
    Battery,
}

impl WidgetKind {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::MediaPlayer => "Media Player",
            Self::ClockCalendar => "Clock & Calendar",
            Self::TodoNotes => "To-Dos & Notes",
            Self::Calculator => "Calculator",
            Self::AlarmStopwatch => "Alarms & Stopwatch",
            Self::SystemMonitor => "System Monitor",
            Self::Battery => "Peripheral Batteries",
        }
    }

    pub fn default_size(self) -> (i32, i32) {
        match self {
            Self::MediaPlayer => (340, 148),
            Self::ClockCalendar => (300, 320),
            Self::TodoNotes => (300, 310),
            Self::Calculator => (260, 330),
            Self::AlarmStopwatch => (290, 220),
            Self::SystemMonitor => (310, 210),
            Self::Battery => (310, 230),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WidgetInstanceConfig {
    pub id: String,
    pub kind: WidgetKind,
    pub monitor_id: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub opacity: f32,
    pub theme_override: Option<ThemeId>,
    pub visible: bool,
}

impl Default for WidgetInstanceConfig {
    fn default() -> Self {
        Self {
            id: "widget-default".into(),
            kind: WidgetKind::MediaPlayer,
            monitor_id: String::new(),
            x: 64,
            y: 64,
            width: 340,
            height: 148,
            opacity: 1.0,
            theme_override: None,
            visible: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WidgetsConfig {
    pub enabled: bool,
    pub edit_mode: bool,
    pub snap_enabled: bool,
    pub grid_size: i32,
    pub instances: Vec<WidgetInstanceConfig>,
    pub todos: Vec<TodoItem>,
    pub quick_note: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TodoItem {
    pub id: String,
    pub text: String,
    pub done: bool,
    pub deadline: Option<String>,
}

impl Default for WidgetsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            edit_mode: false,
            snap_enabled: true,
            grid_size: 16,
            instances: vec![
                WidgetInstanceConfig {
                    id: "w-clock".into(),
                    kind: WidgetKind::ClockCalendar,
                    monitor_id: String::new(),
                    x: 48,
                    y: 48,
                    width: 296,
                    height: 312,
                    opacity: 1.0,
                    theme_override: None,
                    visible: true,
                },
                WidgetInstanceConfig {
                    id: "w-media".into(),
                    kind: WidgetKind::MediaPlayer,
                    monitor_id: String::new(),
                    x: 48,
                    y: 380,
                    width: 344,
                    height: 148,
                    opacity: 1.0,
                    theme_override: None,
                    visible: true,
                },
            ],
            todos: vec![TodoItem {
                id: "t1".into(),
                text: "Customize MiniGlass widgets".into(),
                done: false,
                deadline: None,
            }],
            quick_note: String::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperTransition {
    Fade,
    #[default]
    LiquidRipple,
    InkContagion,
    RadialWipe,
    GlassSlide,
    IrisBlur,
}

impl WallpaperTransition {
    pub fn shader_mode(self) -> u32 {
        match self {
            Self::Fade => 0,
            Self::LiquidRipple => 1,
            Self::InkContagion => 2,
            Self::RadialWipe => 3,
            Self::GlassSlide => 4,
            Self::IrisBlur => 5,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Fade => "Crossfade",
            Self::LiquidRipple => "Liquid Ripple",
            Self::InkContagion => "Ink Contagion",
            Self::RadialWipe => "Radial Wipe",
            Self::GlassSlide => "Glass Slide",
            Self::IrisBlur => "Iris Blur",
        }
    }

    pub fn all() -> [Self; 6] {
        [
            Self::Fade,
            Self::LiquidRipple,
            Self::InkContagion,
            Self::RadialWipe,
            Self::GlassSlide,
            Self::IrisBlur,
        ]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperPackMode {
    #[default]
    AutoMatchTheme,
    ThemePack(ThemeId),
    CustomFolder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LiveShaderKind {
    #[default]
    None,
    LiquidCaustics,
    AuroraDrift,
    WeatherSky,
}

impl LiveShaderKind {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::LiquidCaustics => "Liquid Caustics",
            Self::AuroraDrift => "Aurora Drift",
            Self::WeatherSky => "Weather Sky",
        }
    }

    pub fn all() -> [Self; 4] {
        [
            Self::None,
            Self::LiquidCaustics,
            Self::AuroraDrift,
            Self::WeatherSky,
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WallpaperConfig {
    pub enabled: bool,
    pub pack_mode: WallpaperPackMode,
    pub folder_path: String,
    pub rotate_interval_seconds: u32,
    pub rotate_interval_minutes: u32,
    pub transition: WallpaperTransition,
    pub transition_duration_ms: u32,
    pub sync_across_monitors: bool,
    pub pause_in_fullscreen: bool,
    pub rotation_paused: bool,
    pub pinned_wallpaper: Option<String>,
    pub shuffle: bool,
    pub online_sync_enabled: bool,
    #[serde(default)]
    pub excluded_wallpapers: Vec<String>,
    pub live_shader: LiveShaderKind,
    pub video_path: Option<String>,
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        Self {
            enabled: true, // Automatic theme-matched starter packs enabled out-of-the-box
            pack_mode: WallpaperPackMode::AutoMatchTheme,
            folder_path: String::new(),
            rotate_interval_seconds: 1800,
            rotate_interval_minutes: 30,
            transition: WallpaperTransition::LiquidRipple,
            transition_duration_ms: 950,
            sync_across_monitors: true,
            pause_in_fullscreen: true,
            rotation_paused: false,
            pinned_wallpaper: None,
            shuffle: true,
            online_sync_enabled: false,
            excluded_wallpapers: Vec::new(),
            live_shader: LiveShaderKind::None,
            video_path: None,
        }
    }
}

impl WallpaperConfig {
    pub fn wallpaper_key(path: &Path) -> String {
        let parent = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("");
        let file = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if parent.is_empty() {
            file.to_ascii_lowercase()
        } else {
            format!(
                "{}/{}",
                parent.to_ascii_lowercase(),
                file.to_ascii_lowercase()
            )
        }
    }

    pub fn is_wallpaper_excluded(&self, path: &Path) -> bool {
        let key = Self::wallpaper_key(path);
        self.excluded_wallpapers.iter().any(|k| k == &key)
    }

    pub fn set_wallpaper_excluded(&mut self, path: &Path, excluded: bool) {
        let key = Self::wallpaper_key(path);
        if excluded {
            if !self.excluded_wallpapers.iter().any(|k| k == &key) {
                self.excluded_wallpapers.push(key);
            }
        } else {
            self.excluded_wallpapers.retain(|k| k != &key);
        }
    }

    pub fn toggle_wallpaper_excluded(&mut self, path: &Path) -> bool {
        let next = !self.is_wallpaper_excluded(path);
        self.set_wallpaper_excluded(path, next);
        next
    }

    /// Resolves the effective rotation interval in seconds while preserving
    /// backward compatibility with legacy `rotate_interval_minutes` configs.
    pub fn effective_rotate_interval_seconds(&self) -> u32 {
        if self.rotate_interval_seconds == 0 {
            self.rotate_interval_minutes.max(1) * 60
        } else if self.rotate_interval_seconds == 1800
            && self.rotate_interval_minutes != 30
            && self.rotate_interval_minutes > 0
        {
            self.rotate_interval_minutes * 60
        } else {
            self.rotate_interval_seconds.max(5)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ScreensaverStyle {
    #[default]
    LiquidAurora,
    CosmicOrbit,
    BreathingHalo,
}

impl ScreensaverStyle {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::LiquidAurora => "Liquid Aurora",
            Self::CosmicOrbit => "Cosmic Orbit",
            Self::BreathingHalo => "Breathing Halo",
        }
    }

    pub fn all() -> [Self; 3] {
        [Self::LiquidAurora, Self::CosmicOrbit, Self::BreathingHalo]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ScreensaverConfig {
    pub enabled: bool,
    pub style: ScreensaverStyle,
    pub idle_timeout_seconds: u32,
    pub transition_duration_ms: u32,
    pub max_brightness: f32,
    pub show_clock: bool,
    pub show_date: bool,
    pub show_seconds_arc: bool,
    pub show_media: bool,
    pub oled_pixel_shift: bool,
    pub block_on_fullscreen: bool,
    pub block_on_media_playback: bool,
    pub disabled_monitors: Vec<String>,
}

impl Default for ScreensaverConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            style: ScreensaverStyle::LiquidAurora,
            idle_timeout_seconds: 300,
            transition_duration_ms: 1400,
            max_brightness: 0.72,
            show_clock: true,
            show_date: true,
            show_seconds_arc: true,
            show_media: true,
            oled_pixel_shift: true,
            block_on_fullscreen: true,
            block_on_media_playback: true,
            disabled_monitors: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UpdaterConfig {
    pub enabled: bool,
    pub check_interval_minutes: u32,
    pub auto_install_silent: bool,
    pub defer_in_fullscreen: bool,
    pub github_repo: String,
}

impl Default for UpdaterConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            check_interval_minutes: 90,
            auto_install_silent: true,
            defer_in_fullscreen: true,
            github_repo: "jorjanion/MiniGlass".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TaskbarConfig {
    pub hide_native: bool,
}

impl Default for TaskbarConfig {
    fn default() -> Self {
        Self { hide_native: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct GlassOpacityConfig {
    pub sync_all: bool,
    pub master: f32,
    pub dock: f32,
    pub widgets: f32,
    pub launcher: f32,
    pub popups: f32,
    pub context_menu: f32,
    pub settings: f32,
}

impl Default for GlassOpacityConfig {
    fn default() -> Self {
        Self {
            sync_all: false,
            master: 0.74,
            dock: 0.62,
            widgets: 0.62,
            launcher: 0.84,
            popups: 0.84,
            context_menu: 0.86,
            settings: 0.86,
        }
    }
}

impl GlassOpacityConfig {
    pub fn clamp_opacity(v: f32) -> f32 {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.74
        }
    }

    pub fn effective_dock(&self) -> f32 {
        Self::clamp_opacity(if self.sync_all { self.master } else { self.dock })
    }

    pub fn effective_widgets(&self) -> f32 {
        Self::clamp_opacity(if self.sync_all { self.master } else { self.widgets })
    }

    pub fn effective_launcher(&self) -> f32 {
        Self::clamp_opacity(if self.sync_all {
            self.master
        } else {
            self.launcher
        })
    }

    pub fn effective_popups(&self) -> f32 {
        Self::clamp_opacity(if self.sync_all { self.master } else { self.popups })
    }

    pub fn effective_context_menu(&self) -> f32 {
        Self::clamp_opacity(if self.sync_all {
            self.master
        } else {
            self.context_menu
        })
    }

    pub fn effective_settings(&self) -> f32 {
        Self::clamp_opacity(if self.sync_all {
            self.master
        } else {
            self.settings
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct BatteryDeviceConfig {
    pub low_threshold: Option<u8>,
    pub critical_threshold: Option<u8>,
    pub mute_alerts: bool,
    pub custom_name: Option<String>,
    pub hidden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct BatteryConfig {
    pub enabled: bool,
    pub poll_interval_secs: u64,
    pub low_battery_threshold: u8,
    pub critical_battery_threshold: u8,
    pub audio_alert_enabled: bool,
    pub visual_alert_enabled: bool,
    pub full_charge_alert_enabled: bool,
    pub defer_alerts_in_fullscreen: bool,
    pub show_percentage_text: bool,
    pub auto_compact_when_crowded: bool,
    pub hide_when_empty: bool,
    pub device_order: Vec<String>,
    pub device_configs: BTreeMap<String, BatteryDeviceConfig>,
}

impl Default for BatteryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_interval_secs: 4,
            low_battery_threshold: 20,
            critical_battery_threshold: 10,
            audio_alert_enabled: true,
            visual_alert_enabled: true,
            full_charge_alert_enabled: false,
            defer_alerts_in_fullscreen: false,
            show_percentage_text: true,
            auto_compact_when_crowded: true,
            hide_when_empty: true,
            device_order: Vec::new(),
            device_configs: BTreeMap::new(),
        }
    }
}

impl BatteryConfig {
    pub fn get_device_thresholds(&self, device_id: &str) -> (u8, u8) {
        if let Some(cfg) = self.device_configs.get(device_id) {
            let low = cfg.low_threshold.unwrap_or(self.low_battery_threshold);
            let crit = cfg
                .critical_threshold
                .unwrap_or(self.critical_battery_threshold)
                .min(low);
            (low, crit)
        } else {
            (self.low_battery_threshold, self.critical_battery_threshold)
        }
    }

    pub fn is_device_muted(&self, device_id: &str) -> bool {
        self.device_configs
            .get(device_id)
            .map(|c| c.mute_alerts)
            .unwrap_or(false)
    }

    pub fn is_device_hidden(&self, device_id: &str) -> bool {
        self.device_configs
            .get(device_id)
            .map(|c| c.hidden)
            .unwrap_or(false)
    }

    pub fn get_device_display_name<'a>(
        &'a self,
        device_id: &str,
        fallback_name: &'a str,
    ) -> &'a str {
        if let Some(cfg) = self.device_configs.get(device_id) {
            if let Some(ref custom) = cfg.custom_name {
                let trimmed = custom.trim();
                if !trimmed.is_empty() {
                    return trimmed;
                }
            }
        }
        fallback_name
    }

    pub fn device_sort_key(&self, device_id: &str) -> usize {
        self.device_order
            .iter()
            .position(|id| id == device_id)
            .unwrap_or(usize::MAX)
    }

    pub fn move_device_order(
        &mut self,
        current_ids: &[String],
        device_id: &str,
        delta: isize,
    ) -> bool {
        let Some(pos) = current_ids.iter().position(|id| id == device_id) else {
            return false;
        };
        let target_isize = pos as isize + delta;
        if target_isize < 0 || (target_isize as usize) >= current_ids.len() {
            return false;
        }
        let target_pos = target_isize as usize;

        for id in current_ids {
            if !self.device_order.iter().any(|existing| existing == id) {
                self.device_order.push(id.clone());
            }
        }

        let id_a = &current_ids[pos];
        let id_b = &current_ids[target_pos];
        if let (Some(idx_a), Some(idx_b)) = (
            self.device_order.iter().position(|x| x == id_a),
            self.device_order.iter().position(|x| x == id_b),
        ) {
            self.device_order.swap(idx_a, idx_b);
            return true;
        }
        false
    }

    pub fn visible_sorted_devices<'a>(
        &self,
        devices: &'a [crate::battery::DeviceBattery],
    ) -> Vec<&'a crate::battery::DeviceBattery> {
        let mut out: Vec<&'a crate::battery::DeviceBattery> = devices
            .iter()
            .filter(|d| !self.is_device_hidden(&d.id))
            .collect();
        out.sort_by(|a, b| {
            self.device_sort_key(&a.id)
                .cmp(&self.device_sort_key(&b.id))
                .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
        });
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ContextMenuScope {
    DesktopOnly,
    #[default]
    DesktopAndExplorer,
    SystemWide,
}

impl ContextMenuScope {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::DesktopOnly => "Desktop Only",
            Self::DesktopAndExplorer => "Desktop & Explorer",
            Self::SystemWide => "System-Wide (All Apps)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::DesktopOnly => Self::DesktopAndExplorer,
            Self::DesktopAndExplorer => Self::SystemWide,
            Self::SystemWide => Self::DesktopOnly,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ContextMenuConfig {
    pub desktop_enabled: bool,
    pub scope: ContextMenuScope,
    pub show_open_section: bool,
    pub show_clipboard_section: bool,
    pub show_archive_section: bool,
    pub show_manage_section: bool,
    pub show_window_section: bool,
    pub show_tools_section: bool,
    pub show_miniglass_section: bool,
    pub show_classic_fallback: bool,
}

impl Default for ContextMenuConfig {
    fn default() -> Self {
        Self {
            desktop_enabled: true,
            scope: ContextMenuScope::DesktopAndExplorer,
            show_open_section: true,
            show_clipboard_section: true,
            show_archive_section: true,
            show_manage_section: true,
            show_window_section: true,
            show_tools_section: true,
            show_miniglass_section: true,
            show_classic_fallback: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeScheduleMode {
    #[default]
    Manual,
    SyncWindows,
    TimeOfDay,
}

impl ThemeScheduleMode {
    pub fn all() -> [Self; 3] {
        [Self::Manual, Self::SyncWindows, Self::TimeOfDay]
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Manual => "Manual",
            Self::SyncWindows => "Sync with Windows",
            Self::TimeOfDay => "Time of Day",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AutomationConfig {
    pub battery_saver_enabled: bool,
    pub battery_reduce_blur: bool,
    pub battery_pause_wallpaper_rotation: bool,
    pub battery_target_theme: Option<ThemeId>,
    pub theme_schedule_mode: ThemeScheduleMode,
    pub day_theme: ThemeId,
    pub night_theme: ThemeId,
    pub day_start_hour: u8,
    pub night_start_hour: u8,
}

impl Default for AutomationConfig {
    fn default() -> Self {
        Self {
            battery_saver_enabled: false,
            battery_reduce_blur: true,
            battery_pause_wallpaper_rotation: true,
            battery_target_theme: None,
            theme_schedule_mode: ThemeScheduleMode::Manual,
            day_theme: ThemeId::CrystalLight,
            night_theme: ThemeId::LiquidGlass,
            day_start_hour: 7,
            night_start_hour: 19,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TilingConfig {
    pub enabled: bool,
    pub default_layout: crate::tiling::TilingLayout,
    pub gap_px: i32,
    pub hold_shift_to_tile: bool,
}

impl Default for TilingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            default_layout: crate::tiling::TilingLayout::Halves,
            gap_px: 8,
            hold_shift_to_tile: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct FocusConfig {
    pub work_minutes: u32,
    pub short_break_minutes: u32,
    pub long_break_minutes: u32,
    pub sessions_before_long_break: u32,
    pub dim_secondary_widgets: bool,
}

impl Default for FocusConfig {
    fn default() -> Self {
        Self {
            work_minutes: 25,
            short_break_minutes: 5,
            long_break_minutes: 15,
            sessions_before_long_break: 4,
            dim_secondary_widgets: true,
        }
    }
}

impl FocusConfig {
    pub fn to_durations(&self) -> crate::focus_mode::FocusDurations {
        crate::focus_mode::FocusDurations {
            work_min: self.work_minutes,
            short_break_min: self.short_break_minutes,
            long_break_min: self.long_break_minutes,
            sessions_before_long_break: self.sessions_before_long_break,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MiniGlassConfig {
    pub schema_version: u32,
    pub onboarding_completed: bool,
    pub live_refraction_enabled: bool,
    pub enable_audio_visualizer: bool,
    pub tiling: TilingConfig,
    pub focus: FocusConfig,
    pub language: crate::i18n::Language,
    pub theme: ThemeId,
    pub active_custom_theme: Option<String>,
    pub active_profile: Option<String>,
    pub automation: AutomationConfig,
    pub accent_mode: AccentMode,
    pub manual_accent_hex: String,
    pub glass_opacity: f32,
    pub blur_strength: f32,
    pub glass: GlassOpacityConfig,
    pub context_menu: ContextMenuConfig,
    pub enable_nvidia_nvml: bool,
    pub taskbar: TaskbarConfig,
    pub dock: DockConfig,
    pub launcher: LauncherConfig,
    pub widgets: WidgetsConfig,
    pub wallpaper: WallpaperConfig,
    pub screensaver: ScreensaverConfig,
    pub updater: UpdaterConfig,
    pub battery: BatteryConfig,
}

impl Default for MiniGlassConfig {
    fn default() -> Self {
        Self {
            schema_version: 5,
            onboarding_completed: false,
            live_refraction_enabled: false,
            enable_audio_visualizer: true,
            tiling: TilingConfig::default(),
            focus: FocusConfig::default(),
            language: crate::i18n::Language::Auto,
            theme: ThemeId::LiquidGlass,
            active_custom_theme: None,
            active_profile: None,
            automation: AutomationConfig::default(),
            accent_mode: AccentMode::AdaptiveWallpaper,
            manual_accent_hex: "#6BB8FF".into(),
            glass_opacity: 1.0,
            blur_strength: 1.0,
            glass: GlassOpacityConfig::default(),
            context_menu: ContextMenuConfig::default(),
            enable_nvidia_nvml: true,
            taskbar: TaskbarConfig::default(),
            dock: DockConfig::default(),
            launcher: LauncherConfig::default(),
            widgets: WidgetsConfig::default(),
            wallpaper: WallpaperConfig::default(),
            screensaver: ScreensaverConfig::default(),
            updater: UpdaterConfig::default(),
            battery: BatteryConfig::default(),
        }
    }
}

impl MiniGlassConfig {
    pub fn config_dir() -> PathBuf {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if dir.join("portable.flag").is_file() {
                    return dir.join("data");
                }
            }
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            PathBuf::from(appdata).join("MiniGlass")
        } else {
            PathBuf::from(".miniglass")
        }
    }

    pub fn default_config_path() -> PathBuf {
        Self::config_dir().join("config.toml")
    }

    pub fn load_or_default(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => {
                let mut cfg: Self = match toml::from_str(&raw) {
                    Ok(parsed) => parsed,
                    Err(err) => {
                        let mut bak_os = path.as_os_str().to_os_string();
                        bak_os.push(".bak");
                        let bak_path = PathBuf::from(bak_os);
                        tracing::error!(
                            "Failed to parse config at {}: {err}; backing up corrupted file to {}",
                            path.display(),
                            bak_path.display()
                        );
                        if let Err(copy_err) = fs::copy(path, &bak_path) {
                            if let Err(write_err) = fs::write(&bak_path, &raw) {
                                tracing::error!(
                                    "Failed to write corrupted config backup to {}: copy={copy_err}, write={write_err}",
                                    bak_path.display()
                                );
                            }
                        }
                        return Self::default();
                    }
                };
                let mut dirty = false;
                if cfg.schema_version < 2 {
                    if matches!(cfg.dock.default_monitor.visibility, DockVisibilityMode::AlwaysOnTop) {
                        cfg.dock.default_monitor.visibility = DockVisibilityMode::ReserveWorkArea;
                    }
                    if cfg.dock.hover_magnification > 1.25 {
                        cfg.dock.hover_magnification = 1.18;
                    }
                    dirty = true;
                }
                if cfg.schema_version < 3 {
                    cfg.schema_version = 3;
                    let is_untouched_defaults = cfg.dock.pinned_apps.len() == 3
                        && cfg.dock.pinned_apps[0].id == "explorer"
                        && cfg.dock.pinned_apps[1].id == "terminal"
                        && cfg.dock.pinned_apps[2].id == "settings";
                    if is_untouched_defaults {
                        let imported = crate::pinned_apps::import_windows_pinned_taskbar_apps();
                        if !imported.is_empty() {
                            cfg.dock.pinned_apps = imported;
                        }
                    }
                    dirty = true;
                }
                if cfg.schema_version < 4 {
                    cfg.schema_version = 4;
                    dirty = true;
                }
                if cfg.schema_version < 5 {
                    cfg.schema_version = 5;
                    cfg.onboarding_completed = true;
                    dirty = true;
                }
                if dirty {
                    let _ = cfg.save(path);
                }
                cfg
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let mut cfg = Self::default();
                let imported = crate::pinned_apps::import_windows_pinned_taskbar_apps();
                if !imported.is_empty() {
                    cfg.dock.pinned_apps = imported;
                }
                let _ = cfg.save(path);
                cfg
            }
            Err(err) => {
                tracing::error!(
                    "Failed to read config at {}: {err}; returning defaults without overwriting file",
                    path.display()
                );
                Self::default()
            }
        }
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let serialized = toml::to_string_pretty(self)?;
        crate::win32_safe::atomic_write_file(path, serialized.as_bytes())
    }

    /// Restores every module to native Windows-friendly defaults (does not touch user todos/notes unless requested).
    pub fn restore_windows_defaults(&mut self) {
        self.taskbar.hide_native = false;
        self.dock.enabled = false;
        self.launcher.enabled = false;
        self.widgets.enabled = false;
        self.wallpaper.enabled = false;
        self.screensaver.enabled = false;
        self.battery.enabled = false;
        self.context_menu.desktop_enabled = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_toml() {
        let mut cfg = MiniGlassConfig {
            theme: ThemeId::OledPure,
            manual_accent_hex: "#FF5588".into(),
            ..Default::default()
        };
        cfg.dock.per_monitor.insert(
            "DISPLAY1".into(),
            DockMonitorConfig {
                position: DockPosition::Left,
                visibility: DockVisibilityMode::ReserveWorkArea,
                ..Default::default()
            },
        );

        let dir = std::env::temp_dir().join("miniglass_cfg_test");
        let path = dir.join("config.toml");
        cfg.save(&path).expect("save config");

        let loaded = MiniGlassConfig::load_or_default(&path);
        assert_eq!(loaded, cfg);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_windows_defaults_disables_all_overrides() {
        let mut cfg = MiniGlassConfig::default();
        cfg.restore_windows_defaults();
        assert!(!cfg.taskbar.hide_native);
        assert!(!cfg.dock.enabled);
        assert!(!cfg.launcher.enabled);
        assert!(!cfg.widgets.enabled);
        assert!(!cfg.wallpaper.enabled);
        assert!(!cfg.screensaver.enabled);
        assert!(!cfg.battery.enabled);
        assert!(!cfg.context_menu.desktop_enabled);
    }

    #[test]
    fn battery_config_defaults_order_and_legacy_dock_injection_work() {
        use crate::battery::{BatterySource, DeviceBattery, DeviceType};

        let mut cfg = MiniGlassConfig::default();
        assert!(cfg.battery.enabled);
        assert!(cfg.battery.hide_when_empty);
        assert_eq!(cfg.battery.low_battery_threshold, 20);
        assert_eq!(cfg.battery.critical_battery_threshold, 10);

        let d1 = DeviceBattery::new(
            "dev_b",
            "B Mouse",
            DeviceType::Mouse,
            70,
            false,
            true,
            BatterySource::LogitechHidpp,
        );
        let d2 = DeviceBattery::new(
            "dev_a",
            "A Headset",
            DeviceType::Headset,
            40,
            false,
            true,
            BatterySource::AudioHeadsetHid,
        );
        let d3 = DeviceBattery::new(
            "dev_hidden",
            "Hidden Pad",
            DeviceType::Gamepad,
            90,
            false,
            true,
            BatterySource::XInput,
        );
        cfg.battery.device_configs.insert(
            "dev_hidden".into(),
            BatteryDeviceConfig {
                hidden: true,
                ..Default::default()
            },
        );
        let devices = vec![d1, d2, d3];
        let ids: Vec<String> = vec!["dev_a".into(), "dev_b".into()];
        assert!(cfg.battery.move_device_order(&ids, "dev_b", -1));
        let vis = cfg.battery.visible_sorted_devices(&devices);
        assert_eq!(vis.len(), 2);
        assert_eq!(vis[0].id, "dev_b");
        assert_eq!(vis[1].id, "dev_a");

        // Legacy TOML without [battery] parses cleanly with defaults
        let legacy: MiniGlassConfig =
            toml::from_str("schema_version = 3\n").expect("legacy config without battery");
        assert!(legacy.battery.enabled);

        // Legacy DockMonitorConfig without Battery widget injects it automatically
        let mut legacy_mon = DockMonitorConfig {
            widgets: vec![DockWidgetConfig {
                id: "clock".into(),
                kind: DockWidgetKind::Clock,
                zone: DockZone::Right,
                visible: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        legacy_mon.ensure_widgets_initialized();
        assert!(legacy_mon
            .widgets
            .iter()
            .any(|w| w.kind == DockWidgetKind::Battery));
        assert!(legacy_mon
            .widgets
            .iter()
            .any(|w| w.kind == DockWidgetKind::SystemBattery));
        assert!(legacy_mon
            .widgets
            .iter()
            .any(|w| w.kind == DockWidgetKind::Connectivity));
        assert!(legacy_mon
            .widgets
            .iter()
            .any(|w| w.kind == DockWidgetKind::Power));
    }

    #[test]
    fn glass_opacity_config_sync_all_clamping_and_compat_work() {
        let mut g = GlassOpacityConfig::default();
        assert!(!g.sync_all);
        assert!(g.effective_launcher() >= 0.80);
        assert!((g.effective_dock() - 0.62).abs() < 1e-6);

        g.sync_all = true;
        g.master = 0.90;
        assert!((g.effective_dock() - 0.90).abs() < 1e-6);
        assert!((g.effective_widgets() - 0.90).abs() < 1e-6);
        assert!((g.effective_launcher() - 0.90).abs() < 1e-6);
        assert!((g.effective_popups() - 0.90).abs() < 1e-6);
        assert!((g.effective_context_menu() - 0.90).abs() < 1e-6);
        assert!((g.effective_settings() - 0.90).abs() < 1e-6);

        g.sync_all = false;
        g.context_menu = 0.65;
        assert!((g.effective_context_menu() - 0.65).abs() < 1e-6);
        g.sync_all = true;

        g.master = 0.0;
        assert!((g.effective_dock() - 0.0).abs() < 1e-6);
        g.master = -0.25;
        assert!((g.effective_dock() - 0.0).abs() < 1e-6);
        g.master = 2.5;
        assert!((g.effective_dock() - 1.0).abs() < 1e-6);

        let parsed: MiniGlassConfig =
            toml::from_str("schema_version = 3\nmanual_accent_hex = \"#6BB8FF\"\n")
                .expect("legacy config without [glass] parses");
        assert_eq!(parsed.glass, GlassOpacityConfig::default());
        assert!(parsed.context_menu.desktop_enabled);
    }

    #[test]
    fn corrupt_toml_is_backed_up_to_bak_and_returns_default() {
        let dir = std::env::temp_dir().join(format!(
            "miniglass_corrupt_cfg_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("config.toml");
        let corrupt = "schema_version = [not valid toml\naccent = \"oops";
        fs::write(&path, corrupt).expect("write corrupt config");

        let loaded = MiniGlassConfig::load_or_default(&path);
        assert_eq!(loaded, MiniGlassConfig::default());

        let bak_path = dir.join("config.toml.bak");
        assert!(bak_path.exists(), "expected backup at {}", bak_path.display());
        let bak_contents = fs::read_to_string(&bak_path).expect("read backup");
        assert_eq!(bak_contents, corrupt);
        assert_eq!(
            fs::read_to_string(&path).expect("read original corrupt file"),
            corrupt,
            "corrupt config file must be preserved"
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn read_error_does_not_overwrite_existing_config_file() {
        let dir = std::env::temp_dir().join(format!(
            "miniglass_read_err_cfg_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("config.toml");
        // Invalid UTF-8 bytes cause ErrorKind::InvalidData (non-NotFound IO error).
        let raw_bytes = [0xFFu8, 0xFE, 0x80, 0x81, 0xFF];
        fs::write(&path, raw_bytes).expect("write non-utf8 config");

        let loaded = MiniGlassConfig::load_or_default(&path);
        assert_eq!(loaded, MiniGlassConfig::default());
        assert_eq!(
            fs::read(&path).expect("read file after load"),
            raw_bytes,
            "existing file must not be overwritten on read error"
        );

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn atomic_save_overwrites_existing_file_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "miniglass_atomic_save_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");

        let mut cfg1 = MiniGlassConfig {
            theme: ThemeId::FrostedMatte,
            language: crate::i18n::Language::Es,
            active_custom_theme: Some("midnight_glass".into()),
            active_profile: Some("gaming".into()),
            ..Default::default()
        };
        cfg1.automation.theme_schedule_mode = ThemeScheduleMode::TimeOfDay;
        cfg1.dock.show_window_previews = false;
        cfg1.launcher.persist_clipboard_history = true;
        cfg1.launcher.clipboard_max_items = 50;
        cfg1.save(&path).expect("first atomic save");
        assert!(!path.with_extension("toml.tmp").exists());

        let mut cfg2 = cfg1.clone();
        cfg2.theme = ThemeId::CrystalLight;
        cfg2.manual_accent_hex = "#112233".into();
        cfg2.save(&path).expect("second atomic save overwriting existing");
        assert!(!path.with_extension("toml.tmp").exists());

        let loaded = MiniGlassConfig::load_or_default(&path);
        assert_eq!(loaded, cfg2);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn schema_v3_migrates_to_v4_preserving_existing_data() {
        let dir = std::env::temp_dir().join(format!(
            "miniglass_migrate_v3_v4_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("config.toml");

        let v3_toml = r##"
schema_version = 3
theme = "oled_pure"
manual_accent_hex = "#AA44FF"

[dock]
icon_size = 40.0
clock_24h = false

[launcher]
columns = 8
rows = 4
"##;
        fs::write(&path, v3_toml).expect("write v3 config");

        let migrated = MiniGlassConfig::load_or_default(&path);
        assert_eq!(migrated.schema_version, 5);
        assert!(migrated.onboarding_completed);
        assert!(!migrated.live_refraction_enabled);
        assert!(migrated.enable_audio_visualizer);
        assert_eq!(migrated.theme, ThemeId::OledPure);
        assert_eq!(migrated.manual_accent_hex, "#AA44FF");
        assert!((migrated.dock.icon_size - 40.0).abs() < 1e-6);
        assert!(!migrated.dock.clock_24h);
        assert_eq!(migrated.launcher.columns, 8);
        assert_eq!(migrated.launcher.rows, 4);

        // New v4 defaults populated cleanly
        assert_eq!(migrated.language, crate::i18n::Language::Auto);
        assert_eq!(migrated.active_custom_theme, None);
        assert_eq!(migrated.active_profile, None);
        assert_eq!(migrated.automation, AutomationConfig::default());
        assert!(migrated.dock.show_window_previews);
        assert!(migrated.dock.enable_drag_drop);
        assert!(migrated.dock.show_attention_badges);
        assert!(migrated.dock.show_progress_indicators);
        assert!(migrated.launcher.enable_frecency);
        assert!(migrated.launcher.enable_open_windows_search);
        assert!(migrated.launcher.enable_file_search);
        assert!(migrated.launcher.enable_clipboard_history);
        assert!(!migrated.launcher.persist_clipboard_history);
        assert_eq!(migrated.launcher.clipboard_max_items, 30);
        assert!(migrated.launcher.enable_unit_converter);
        assert!(migrated.launcher.enable_currency_converter);

        // Persisted on disk with schema_version = 5
        let raw_after = fs::read_to_string(&path).expect("read migrated file");
        assert!(raw_after.contains("schema_version = 5"));
        assert!(raw_after.contains("onboarding_completed = true"));

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn schema_v4_migrates_to_v5_and_fresh_default_starts_onboarding() {
        let fresh = MiniGlassConfig::default();
        assert_eq!(fresh.schema_version, 5);
        assert!(!fresh.onboarding_completed);
        assert!(!fresh.live_refraction_enabled);
        assert!(fresh.enable_audio_visualizer);
        assert_eq!(fresh.wallpaper.live_shader, LiveShaderKind::None);
        assert_eq!(fresh.wallpaper.video_path, None);
        assert!(fresh.dock.stacks.is_empty());

        let dir = std::env::temp_dir().join(format!(
            "miniglass_migrate_v4_v5_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("config.toml");
        fs::write(&path, "schema_version = 4\n").expect("write v4 config");

        let migrated = MiniGlassConfig::load_or_default(&path);
        assert_eq!(migrated.schema_version, 5);
        assert!(migrated.onboarding_completed);
        assert_eq!(migrated.tiling, TilingConfig::default());
        assert_eq!(migrated.focus, FocusConfig::default());

        let _ = fs::remove_dir_all(dir);
    }
}
