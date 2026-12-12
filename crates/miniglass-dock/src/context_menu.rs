use std::sync::Arc;

use miniglass_core::{DockMonitorConfig, DockWidgetConfig, DockWidgetKind, DockZone};
use miniglass_render::{
    show_glass_context_menu, GlassMenuTheme, MenuIcon, MenuItem, RenderDevice,
};

#[derive(Debug, Clone)]
pub struct AppMenuTarget {
    pub is_pinned: bool,
    pub pinned_index: Option<usize>,
    pub pinned_count: usize,
    pub id: String,
    pub name: String,
    pub exec_path: String,
    pub args: String,
    pub icon_path: String,
    pub running_hwnd: Option<isize>,
    pub is_foreground: bool,
    pub is_minimized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockContextChoice {
    OpenLauncher,
    OpenSettings,
    ToggleDesktopWidgetsEdit,
    OpenTrayMenu,
    LaunchOrFocusApp,
    PinApp,
    UnpinApp,
    MoveAppLeft,
    MoveAppRight,
    EditApp,
    CloseAppWindow,
    ConfigureWidget,
    MoveWidgetLeft,
    MoveWidgetRight,
    SetWidgetZone(DockZone),
    HideWidget,
    AddWidget(DockWidgetKind),
    AddCustomButton,
}

const CMD_OPEN_LAUNCHER: u32 = 2001;
const CMD_OPEN_SETTINGS: u32 = 2002;
const CMD_TOGGLE_WIDGET_EDIT: u32 = 2003;
const CMD_OPEN_TRAY_MENU: u32 = 2004;

const CMD_APP_LAUNCH_FOCUS: u32 = 2010;
const CMD_APP_PIN_UNPIN: u32 = 2011;
const CMD_APP_MOVE_LEFT: u32 = 2012;
const CMD_APP_MOVE_RIGHT: u32 = 2013;
const CMD_APP_EDIT: u32 = 2014;
const CMD_APP_CLOSE: u32 = 2015;

const CMD_WIDGET_CONFIGURE: u32 = 2020;
const CMD_WIDGET_MOVE_LEFT: u32 = 2021;
const CMD_WIDGET_MOVE_RIGHT: u32 = 2022;
const CMD_WIDGET_HIDE: u32 = 2023;

const CMD_ZONE_LEFT: u32 = 2030;
const CMD_ZONE_CENTER: u32 = 2031;
const CMD_ZONE_RIGHT: u32 = 2032;

const CMD_ADD_CUSTOM_BTN: u32 = 2040;
const CMD_ADD_NOTIFICATIONS: u32 = 2041;
const CMD_ADD_WIDGET_BASE: u32 = 2100;

fn dock_widget_icon(kind: DockWidgetKind) -> MenuIcon {
    match kind {
        DockWidgetKind::Launcher => MenuIcon::Launcher,
        DockWidgetKind::Power => MenuIcon::Power,
        DockWidgetKind::TraySettings => MenuIcon::Settings,
        DockWidgetKind::Battery | DockWidgetKind::SystemBattery => MenuIcon::Sparkles,
        DockWidgetKind::Connectivity => MenuIcon::External,
        DockWidgetKind::Notifications => MenuIcon::Sparkles,
        _ => MenuIcon::Widgets,
    }
}

fn build_add_widget_items(mcfg: &DockMonitorConfig) -> Vec<MenuItem> {
    let mut items = Vec::new();
    for (idx, kind) in DockWidgetKind::toggleable_modules().iter().enumerate() {
        let active = mcfg.legacy_flag_visible(*kind);
        items.push(
            MenuItem::action((CMD_ADD_WIDGET_BASE as usize + idx) as u32, kind.display_name())
                .with_icon(dock_widget_icon(*kind))
                .checked(active),
        );
    }
    let notif_active = mcfg
        .widgets
        .iter()
        .find(|w| w.kind == DockWidgetKind::Notifications)
        .is_some_and(|w| w.visible);
    items.push(
        MenuItem::action(
            CMD_ADD_NOTIFICATIONS,
            DockWidgetKind::Notifications.display_name(),
        )
        .with_icon(dock_widget_icon(DockWidgetKind::Notifications))
        .checked(notif_active),
    );
    items.push(MenuItem::separator());
    items.push(
        MenuItem::action(CMD_ADD_CUSTOM_BTN, "Custom Shortcut Button...")
            .with_icon(MenuIcon::Plus),
    );
    items
}

fn map_common_choice(cmd: u32) -> Option<DockContextChoice> {
    match cmd {
        CMD_OPEN_LAUNCHER => Some(DockContextChoice::OpenLauncher),
        CMD_OPEN_SETTINGS => Some(DockContextChoice::OpenSettings),
        CMD_TOGGLE_WIDGET_EDIT => Some(DockContextChoice::ToggleDesktopWidgetsEdit),
        CMD_OPEN_TRAY_MENU => Some(DockContextChoice::OpenTrayMenu),
        CMD_ADD_CUSTOM_BTN => Some(DockContextChoice::AddCustomButton),
        CMD_ADD_NOTIFICATIONS => Some(DockContextChoice::AddWidget(DockWidgetKind::Notifications)),
        c if c >= CMD_ADD_WIDGET_BASE => {
            let idx = (c - CMD_ADD_WIDGET_BASE) as usize;
            DockWidgetKind::toggleable_modules()
                .get(idx)
                .copied()
                .map(DockContextChoice::AddWidget)
        }
        _ => None,
    }
}

pub fn show_general_dock_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    mcfg: &DockMonitorConfig,
    widgets_edit_mode: bool,
) -> Option<DockContextChoice> {
    let items = vec![
        MenuItem::header(format!("MiniGlass v{}", env!("CARGO_PKG_VERSION"))),
        MenuItem::separator(),
        MenuItem::action(CMD_OPEN_LAUNCHER, "Open Launchpad")
            .with_icon(MenuIcon::Launcher)
            .with_shortcut("Win"),
        MenuItem::action(CMD_OPEN_SETTINGS, "MiniGlass Settings...")
            .with_icon(MenuIcon::Settings),
        MenuItem::submenu("Add Dock Widget", build_add_widget_items(mcfg))
            .with_icon(MenuIcon::Plus),
        MenuItem::action(CMD_TOGGLE_WIDGET_EDIT, "Edit Desktop Widgets")
            .with_icon(MenuIcon::Widgets)
            .checked(widgets_edit_mode),
        MenuItem::separator(),
        MenuItem::action(CMD_OPEN_TRAY_MENU, "More Options (Tray Menu)...")
            .with_icon(MenuIcon::More),
    ];

    let cmd = show_glass_context_menu(device, theme, &items, None)?;
    map_common_choice(cmd)
}

pub fn show_dock_app_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    target: &AppMenuTarget,
) -> Option<DockContextChoice> {
    let header = if target.name.trim().is_empty() {
        "Application".to_string()
    } else {
        target.name.clone()
    };

    let primary_label = if target.running_hwnd.is_some() {
        if target.is_foreground && !target.is_minimized {
            "Minimize Window"
        } else {
            "Focus Window"
        }
    } else {
        "Launch"
    };

    let mut items = vec![
        MenuItem::header(header),
        MenuItem::separator(),
        MenuItem::action(CMD_APP_LAUNCH_FOCUS, primary_label).with_icon(MenuIcon::External),
    ];

    if target.is_pinned {
        items.push(
            MenuItem::action(CMD_APP_PIN_UNPIN, "Unpin from Dock").with_icon(MenuIcon::Unpin),
        );
        let idx = target.pinned_index.unwrap_or(0);
        items.push(
            MenuItem::action(CMD_APP_MOVE_LEFT, "Move Left")
                .with_icon(MenuIcon::ArrowLeft)
                .enabled(idx > 0),
        );
        items.push(
            MenuItem::action(CMD_APP_MOVE_RIGHT, "Move Right")
                .with_icon(MenuIcon::ArrowRight)
                .enabled(idx + 1 < target.pinned_count),
        );
        items.push(
            MenuItem::action(CMD_APP_EDIT, "Edit (Name / Icon / Command)...")
                .with_icon(MenuIcon::Edit),
        );
    } else {
        items.push(MenuItem::action(CMD_APP_PIN_UNPIN, "Pin to Dock").with_icon(MenuIcon::Pin));
    }

    if target.running_hwnd.is_some() {
        items.push(MenuItem::separator());
        items.push(
            MenuItem::action(CMD_APP_CLOSE, "Close Window")
                .with_icon(MenuIcon::Close)
                .danger(true),
        );
    }

    let cmd = show_glass_context_menu(device, theme, &items, None)?;
    match cmd {
        CMD_APP_LAUNCH_FOCUS => Some(DockContextChoice::LaunchOrFocusApp),
        CMD_APP_PIN_UNPIN => Some(if target.is_pinned {
            DockContextChoice::UnpinApp
        } else {
            DockContextChoice::PinApp
        }),
        CMD_APP_MOVE_LEFT => Some(DockContextChoice::MoveAppLeft),
        CMD_APP_MOVE_RIGHT => Some(DockContextChoice::MoveAppRight),
        CMD_APP_EDIT => Some(DockContextChoice::EditApp),
        CMD_APP_CLOSE => Some(DockContextChoice::CloseAppWindow),
        _ => None,
    }
}

pub fn show_dock_widget_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    widget: &DockWidgetConfig,
    mcfg: &DockMonitorConfig,
) -> Option<DockContextChoice> {
    let header = if widget.label.trim().is_empty() {
        widget.kind.display_name().to_string()
    } else {
        widget.label.clone()
    };

    let zone_items = vec![
        MenuItem::action(CMD_ZONE_LEFT, DockZone::Left.display_name())
            .checked(widget.zone == DockZone::Left),
        MenuItem::action(CMD_ZONE_CENTER, DockZone::Center.display_name())
            .checked(widget.zone == DockZone::Center),
        MenuItem::action(CMD_ZONE_RIGHT, DockZone::Right.display_name())
            .checked(widget.zone == DockZone::Right),
    ];

    let hide_label = if widget.kind == DockWidgetKind::CustomButton {
        "Remove from Dock"
    } else {
        "Hide from Dock"
    };

    let items = vec![
        MenuItem::header(header),
        MenuItem::separator(),
        MenuItem::action(CMD_WIDGET_CONFIGURE, "Configure...").with_icon(MenuIcon::Settings),
        MenuItem::action(CMD_WIDGET_MOVE_LEFT, "Move Left").with_icon(MenuIcon::ArrowLeft),
        MenuItem::action(CMD_WIDGET_MOVE_RIGHT, "Move Right").with_icon(MenuIcon::ArrowRight),
        MenuItem::submenu("Zone", zone_items).with_icon(MenuIcon::Layout),
        MenuItem::action(CMD_WIDGET_HIDE, hide_label)
            .with_icon(if widget.kind == DockWidgetKind::CustomButton {
                MenuIcon::Trash
            } else {
                MenuIcon::Eye
            })
            .danger(true),
        MenuItem::separator(),
        MenuItem::submenu("Add Dock Widget...", build_add_widget_items(mcfg))
            .with_icon(MenuIcon::Plus),
    ];

    let cmd = show_glass_context_menu(device, theme, &items, None)?;
    match cmd {
        CMD_WIDGET_CONFIGURE => Some(DockContextChoice::ConfigureWidget),
        CMD_WIDGET_MOVE_LEFT => Some(DockContextChoice::MoveWidgetLeft),
        CMD_WIDGET_MOVE_RIGHT => Some(DockContextChoice::MoveWidgetRight),
        CMD_ZONE_LEFT => Some(DockContextChoice::SetWidgetZone(DockZone::Left)),
        CMD_ZONE_CENTER => Some(DockContextChoice::SetWidgetZone(DockZone::Center)),
        CMD_ZONE_RIGHT => Some(DockContextChoice::SetWidgetZone(DockZone::Right)),
        CMD_WIDGET_HIDE => Some(DockContextChoice::HideWidget),
        other => map_common_choice(other),
    }
}
