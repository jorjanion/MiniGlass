use miniglass_core::{
    AudioStatus, DockAlarmItem, DockWidgetKind, DockZone, MiniGlassConfig, PinnedApp, PowerAction,
    WorldClockEntry,
};

use crate::context_menu::DockContextChoice;

#[derive(Debug, Clone)]
pub enum DockEvent {
    OpenLauncher(String),
    OpenSettings,
    OpenContextMenu,
    NextMedia,
    PrevMedia,
    PlayPauseMedia,
    VolumeChanged(AudioStatus),
    ReorderPinnedApp {
        from_index: usize,
        to_index: usize,
    },
    MovePinnedAppLeft {
        index: usize,
    },
    MovePinnedAppRight {
        index: usize,
    },
    PinRunningApp {
        name: String,
        exec_path: String,
        args: String,
        icon_path: String,
    },
    UnpinApp {
        id: String,
        index: usize,
    },
    EditPinnedApp {
        id: String,
        index: usize,
    },
    CloseAppWindow {
        hwnd: isize,
    },
    ConfigureDockWidget {
        monitor_id: String,
        widget_id: String,
        kind: DockWidgetKind,
    },
    MoveDockWidgetLeft {
        monitor_id: String,
        widget_id: String,
    },
    MoveDockWidgetRight {
        monitor_id: String,
        widget_id: String,
    },
    SetDockWidgetZone {
        monitor_id: String,
        widget_id: String,
        zone: DockZone,
    },
    HideDockWidget {
        monitor_id: String,
        widget_id: String,
        kind: DockWidgetKind,
    },
    AddDockWidget {
        monitor_id: String,
        kind: DockWidgetKind,
    },
    AddCustomDockButton {
        monitor_id: String,
    },
    UpdateDockAlarms {
        alarms: Vec<DockAlarmItem>,
    },
    ToggleClockSeconds,
    UpdateWorldClocks {
        world_clocks: Vec<WorldClockEntry>,
    },
    ToggleDesktopWidgetsEdit,
    RefreshBattery,
    OpenBatterySettings,
    MoveBatteryDevice {
        device_id: String,
        delta: isize,
    },
    ToggleBatteryDeviceMute {
        device_id: String,
    },
    ToggleBatteryDeviceHidden {
        device_id: String,
    },
    UnhideAllBatteryDevices,
    RefreshConnectivity,
    ScanWifi,
    ToggleWifi(bool),
    ConnectWifi {
        ssid: String,
        profile_name: String,
    },
    DisconnectWifi,
    ToggleBluetooth(bool),
    OpenWindowsNetworkSettings,
    OpenWindowsBluetoothSettings,
    OpenWindowsPowerSettings,
    PowerAction(PowerAction),
}

/// Builds a `DockEvent` that pins a resolved dropped app if not already present.
pub fn pin_dropped_app_event(app: PinnedApp) -> DockEvent {
    DockEvent::PinRunningApp {
        name: app.name,
        exec_path: app.exec_path,
        args: app.args,
        icon_path: app.icon_path,
    }
}

/// Applies config-mutating `DockEvent`s cleanly to `MiniGlassConfig`.
/// Returns `true` if `cfg` was modified and should be saved/re-synced.
pub fn apply_dock_event(cfg: &mut MiniGlassConfig, event: &DockEvent) -> bool {
    match event {
        DockEvent::ReorderPinnedApp {
            from_index,
            to_index,
        } => cfg.dock.reorder_pinned_app(*from_index, *to_index),
        DockEvent::MovePinnedAppLeft { index } => cfg.dock.move_pinned_app_by(*index, -1),
        DockEvent::MovePinnedAppRight { index } => cfg.dock.move_pinned_app_by(*index, 1),
        DockEvent::PinRunningApp {
            name,
            exec_path,
            args,
            icon_path,
        } => {
            let clean_id = name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect::<String>()
                .trim_matches('-')
                .to_string();
            let id = if clean_id.is_empty() {
                format!("pinned-{}", cfg.dock.pinned_apps.len() + 1)
            } else {
                clean_id
            };
            cfg.dock.pin_app(PinnedApp {
                id,
                name: name.clone(),
                exec_path: exec_path.clone(),
                args: args.clone(),
                icon_path: icon_path.clone(),
            })
        }
        DockEvent::UnpinApp { index, .. } => cfg.dock.unpin_app_at(*index).is_some(),
        DockEvent::MoveDockWidgetLeft {
            monitor_id,
            widget_id,
        } => cfg
            .dock
            .config_for_monitor_mut(monitor_id)
            .move_widget(widget_id, -1),
        DockEvent::MoveDockWidgetRight {
            monitor_id,
            widget_id,
        } => cfg
            .dock
            .config_for_monitor_mut(monitor_id)
            .move_widget(widget_id, 1),
        DockEvent::SetDockWidgetZone {
            monitor_id,
            widget_id,
            zone,
        } => {
            if let Some(btn) = cfg.dock.custom_buttons.iter_mut().find(|b| &b.id == widget_id) {
                btn.zone = *zone;
            }
            cfg.dock
                .config_for_monitor_mut(monitor_id)
                .set_widget_zone(widget_id, *zone)
        }
        DockEvent::HideDockWidget {
            monitor_id,
            widget_id,
            kind,
        } => {
            if *kind == DockWidgetKind::CustomButton {
                cfg.dock.custom_buttons.retain(|b| &b.id != widget_id);
                cfg.dock
                    .config_for_monitor_mut(monitor_id)
                    .widgets
                    .retain(|w| &w.id != widget_id);
            } else {
                cfg.dock
                    .config_for_monitor_mut(monitor_id)
                    .set_widget_visible(widget_id, *kind, false);
            }
            true
        }
        DockEvent::AddDockWidget { monitor_id, kind } => {
            let mcfg = cfg.dock.config_for_monitor_mut(monitor_id);
            let cur = if *kind == DockWidgetKind::Notifications {
                mcfg.widgets
                    .iter()
                    .find(|w| w.kind == DockWidgetKind::Notifications)
                    .is_some_and(|w| w.visible)
            } else {
                mcfg.legacy_flag_visible(*kind)
            };
            mcfg.set_widget_visible(kind.default_id(), *kind, !cur);
            true
        }
        DockEvent::UpdateDockAlarms { alarms } => {
            cfg.dock.alarms = alarms.clone();
            true
        }
        DockEvent::ToggleClockSeconds => {
            cfg.dock.clock_show_seconds = !cfg.dock.clock_show_seconds;
            true
        }
        DockEvent::UpdateWorldClocks { world_clocks } => {
            cfg.dock.world_clocks = world_clocks.clone();
            true
        }
        DockEvent::ToggleDesktopWidgetsEdit => {
            cfg.widgets.edit_mode = !cfg.widgets.edit_mode;
            true
        }
        DockEvent::MoveBatteryDevice { device_id, delta } => {
            let current_ids: Vec<String> = cfg
                .battery
                .device_order
                .iter()
                .cloned()
                .chain(
                    cfg.battery
                        .device_configs
                        .keys()
                        .filter(|id| !cfg.battery.device_order.contains(*id))
                        .cloned(),
                )
                .collect();
            let mut ids = current_ids;
            if !ids.iter().any(|id| id == device_id) {
                ids.push(device_id.clone());
            }
            cfg.battery.move_device_order(&ids, device_id, *delta)
        }
        DockEvent::ToggleBatteryDeviceMute { device_id } => {
            let entry = cfg.battery.device_configs.entry(device_id.clone()).or_default();
            entry.mute_alerts = !entry.mute_alerts;
            true
        }
        DockEvent::ToggleBatteryDeviceHidden { device_id } => {
            let entry = cfg.battery.device_configs.entry(device_id.clone()).or_default();
            entry.hidden = !entry.hidden;
            true
        }
        DockEvent::UnhideAllBatteryDevices => {
            let mut changed = false;
            for dev_cfg in cfg.battery.device_configs.values_mut() {
                if dev_cfg.hidden {
                    dev_cfg.hidden = false;
                    changed = true;
                }
            }
            changed
        }
        _ => false,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct DockHitZone {
    pub(crate) rect: [f32; 4],
    pub(crate) kind: HitAction,
}

#[derive(Debug, Clone)]
pub(crate) enum HitAction {
    Launcher,
    PinnedApp {
        pinned_index: usize,
        id: String,
        name: String,
        exec: String,
        args: String,
        icon_path: String,
        running_hwnd: Option<isize>,
        is_foreground: bool,
        is_minimized: bool,
    },
    RunningWin {
        hwnd: isize,
        title: String,
        exe_path: String,
        aumid: Option<String>,
    },
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    MediaWidgetZone {
        widget_id: String,
    },
    Weather {
        widget_id: String,
    },
    AlarmsTimers {
        widget_id: String,
    },
    HardwareStats {
        widget_id: String,
    },
    Battery {
        widget_id: String,
    },
    SystemBattery {
        widget_id: String,
    },
    Connectivity {
        widget_id: String,
    },
    VolumeMute {
        widget_id: String,
    },
    Clock {
        widget_id: String,
    },
    Notifications {
        widget_id: String,
    },
    TrayOverflow {
        widget_id: String,
    },
    Settings {
        widget_id: String,
    },
    Power {
        widget_id: String,
    },
    CustomButton {
        widget_id: String,
        command: String,
        args: String,
    },
    FolderStack {
        widget_id: String,
    },
    VirtualDesktops {
        widget_id: String,
    },
    FocusTogglePause {
        widget_id: String,
    },
    FocusReset {
        widget_id: String,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct PinnedDragState {
    pub(crate) from_index: usize,
    pub(crate) current_index: usize,
    pub(crate) start_dip: [f32; 2],
    pub(crate) current_dip: [f32; 2],
    pub(crate) active: bool,
    pub(crate) slot_rects: Vec<[f32; 4]>,
    pub(crate) is_vertical: bool,
}

pub(crate) fn push_context_choice_event(
    choice: DockContextChoice,
    mon_id: &str,
    widget: Option<(String, DockWidgetKind)>,
    out: &mut Vec<DockEvent>,
) {
    match choice {
        DockContextChoice::OpenLauncher => out.push(DockEvent::OpenLauncher(mon_id.to_string())),
        DockContextChoice::OpenSettings => out.push(DockEvent::OpenSettings),
        DockContextChoice::ToggleDesktopWidgetsEdit => {
            out.push(DockEvent::ToggleDesktopWidgetsEdit)
        }
        DockContextChoice::OpenTrayMenu => out.push(DockEvent::OpenContextMenu),
        DockContextChoice::ConfigureWidget => {
            if let Some((wid, kind)) = widget {
                out.push(DockEvent::ConfigureDockWidget {
                    monitor_id: mon_id.to_string(),
                    widget_id: wid,
                    kind,
                });
            }
        }
        DockContextChoice::MoveWidgetLeft => {
            if let Some((wid, _)) = widget {
                out.push(DockEvent::MoveDockWidgetLeft {
                    monitor_id: mon_id.to_string(),
                    widget_id: wid,
                });
            }
        }
        DockContextChoice::MoveWidgetRight => {
            if let Some((wid, _)) = widget {
                out.push(DockEvent::MoveDockWidgetRight {
                    monitor_id: mon_id.to_string(),
                    widget_id: wid,
                });
            }
        }
        DockContextChoice::SetWidgetZone(zone) => {
            if let Some((wid, _)) = widget {
                out.push(DockEvent::SetDockWidgetZone {
                    monitor_id: mon_id.to_string(),
                    widget_id: wid,
                    zone,
                });
            }
        }
        DockContextChoice::HideWidget => {
            if let Some((wid, kind)) = widget {
                out.push(DockEvent::HideDockWidget {
                    monitor_id: mon_id.to_string(),
                    widget_id: wid,
                    kind,
                });
            }
        }
        DockContextChoice::AddWidget(kind) => {
            out.push(DockEvent::AddDockWidget {
                monitor_id: mon_id.to_string(),
                kind,
            });
        }
        DockContextChoice::AddCustomButton => {
            out.push(DockEvent::AddCustomDockButton {
                monitor_id: mon_id.to_string(),
            });
        }
        _ => {}
    }
}
