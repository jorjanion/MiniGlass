use miniglass_core::{DockMonitorConfig, DockWidgetConfig, DockWidgetKind, DockZone};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, PostMessageW, SetForegroundWindow,
    TrackPopupMenu, HMENU, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN,
    WM_NULL,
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
const CMD_ADD_WIDGET_BASE: u32 = 2100;

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn append_str(menu: HMENU, flags: u32, id: usize, text: &str) {
    let w = to_wide(text);
    let _ = AppendMenuW(
        menu,
        windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS(flags),
        id,
        PCWSTR(w.as_ptr()),
    );
}

unsafe fn build_add_widget_submenu(mcfg: &DockMonitorConfig) -> Option<HMENU> {
    let sub = CreatePopupMenu().ok()?;
    for (idx, kind) in DockWidgetKind::toggleable_modules().iter().enumerate() {
        let active = mcfg.legacy_flag_visible(*kind);
        let flags = MF_STRING.0 | if active { MF_CHECKED.0 } else { MF_UNCHECKED.0 };
        append_str(
            sub,
            flags,
            (CMD_ADD_WIDGET_BASE as usize) + idx,
            kind.display_name(),
        );
    }
    let _ = AppendMenuW(sub, MF_SEPARATOR, 0, None);
    append_str(
        sub,
        MF_STRING.0,
        CMD_ADD_CUSTOM_BTN as usize,
        "Custom Shortcut Button...",
    );
    Some(sub)
}

unsafe fn cursor_in_upper_half(pt: POINT) -> bool {
    let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(hmon, &mut mi).as_bool() {
        let mid_y = (mi.rcMonitor.top + mi.rcMonitor.bottom) / 2;
        return pt.y < mid_y;
    }
    false
}

unsafe fn track_menu(hwnd: HWND, menu: HMENU) -> u32 {
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let valign = if cursor_in_upper_half(pt) {
        TPM_TOPALIGN
    } else {
        TPM_BOTTOMALIGN
    };
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | valign,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    );
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    cmd.0 as u32
}

fn map_common_choice(cmd: u32) -> Option<DockContextChoice> {
    match cmd {
        CMD_OPEN_LAUNCHER => Some(DockContextChoice::OpenLauncher),
        CMD_OPEN_SETTINGS => Some(DockContextChoice::OpenSettings),
        CMD_TOGGLE_WIDGET_EDIT => Some(DockContextChoice::ToggleDesktopWidgetsEdit),
        CMD_OPEN_TRAY_MENU => Some(DockContextChoice::OpenTrayMenu),
        CMD_ADD_CUSTOM_BTN => Some(DockContextChoice::AddCustomButton),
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
    hwnd: HWND,
    mcfg: &DockMonitorConfig,
    widgets_edit_mode: bool,
) -> Option<DockContextChoice> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let version_lbl = format!("MiniGlass v{}", env!("CARGO_PKG_VERSION"));
        append_str(menu, MF_STRING.0 | MF_GRAYED.0, 0, &version_lbl);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        append_str(menu, MF_STRING.0, CMD_OPEN_LAUNCHER as usize, "Open Launchpad (Win)");
        append_str(menu, MF_STRING.0, CMD_OPEN_SETTINGS as usize, "MiniGlass Settings...");
        if let Some(add_sub) = build_add_widget_submenu(mcfg) {
            append_str(
                menu,
                MF_POPUP.0,
                add_sub.0 as usize,
                "Add Dock Widget",
            );
        }
        let edit_flags = MF_STRING.0 | if widgets_edit_mode { MF_CHECKED.0 } else { MF_UNCHECKED.0 };
        append_str(
            menu,
            edit_flags,
            CMD_TOGGLE_WIDGET_EDIT as usize,
            "Edit Desktop Widgets",
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        append_str(menu, MF_STRING.0, CMD_OPEN_TRAY_MENU as usize, "More Options (Tray Menu)...");

        let cmd = track_menu(hwnd, menu);
        let _ = DestroyMenu(menu);
        map_common_choice(cmd)
    }
}

pub fn show_dock_app_menu(hwnd: HWND, target: &AppMenuTarget) -> Option<DockContextChoice> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let header = if target.name.trim().is_empty() {
            "Application".to_string()
        } else {
            target.name.clone()
        };
        append_str(menu, MF_STRING.0 | MF_GRAYED.0, 0, &header);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

        let primary_label = if target.running_hwnd.is_some() {
            if target.is_foreground && !target.is_minimized {
                "Minimize Window"
            } else {
                "Focus Window"
            }
        } else {
            "Launch"
        };
        append_str(menu, MF_STRING.0, CMD_APP_LAUNCH_FOCUS as usize, primary_label);

        if target.is_pinned {
            append_str(menu, MF_STRING.0, CMD_APP_PIN_UNPIN as usize, "Unpin from Dock");
            let idx = target.pinned_index.unwrap_or(0);
            let left_flags = MF_STRING.0 | if idx == 0 { MF_GRAYED.0 } else { 0 };
            let right_flags =
                MF_STRING.0 | if idx + 1 >= target.pinned_count { MF_GRAYED.0 } else { 0 };
            append_str(menu, left_flags, CMD_APP_MOVE_LEFT as usize, "Move Left");
            append_str(menu, right_flags, CMD_APP_MOVE_RIGHT as usize, "Move Right");
            append_str(
                menu,
                MF_STRING.0,
                CMD_APP_EDIT as usize,
                "Edit (Name / Icon / Command)...",
            );
        } else {
            append_str(menu, MF_STRING.0, CMD_APP_PIN_UNPIN as usize, "Pin to Dock");
        }

        if target.running_hwnd.is_some() {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
            append_str(menu, MF_STRING.0, CMD_APP_CLOSE as usize, "Close Window");
        }

        let cmd = track_menu(hwnd, menu);
        let _ = DestroyMenu(menu);
        match cmd {
            CMD_APP_LAUNCH_FOCUS => Some(DockContextChoice::LaunchOrFocusApp),
            CMD_APP_PIN_UNPIN => {
                if target.is_pinned {
                    Some(DockContextChoice::UnpinApp)
                } else {
                    Some(DockContextChoice::PinApp)
                }
            }
            CMD_APP_MOVE_LEFT => Some(DockContextChoice::MoveAppLeft),
            CMD_APP_MOVE_RIGHT => Some(DockContextChoice::MoveAppRight),
            CMD_APP_EDIT => Some(DockContextChoice::EditApp),
            CMD_APP_CLOSE => Some(DockContextChoice::CloseAppWindow),
            _ => None,
        }
    }
}

pub fn show_dock_widget_menu(
    hwnd: HWND,
    widget: &DockWidgetConfig,
    mcfg: &DockMonitorConfig,
) -> Option<DockContextChoice> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let header = if widget.label.trim().is_empty() {
            widget.kind.display_name().to_string()
        } else {
            widget.label.clone()
        };
        append_str(menu, MF_STRING.0 | MF_GRAYED.0, 0, &header);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

        append_str(menu, MF_STRING.0, CMD_WIDGET_CONFIGURE as usize, "Configure...");
        append_str(menu, MF_STRING.0, CMD_WIDGET_MOVE_LEFT as usize, "Move Left");
        append_str(menu, MF_STRING.0, CMD_WIDGET_MOVE_RIGHT as usize, "Move Right");

        if let Ok(zone_sub) = CreatePopupMenu() {
            for (cid, z) in [
                (CMD_ZONE_LEFT, DockZone::Left),
                (CMD_ZONE_CENTER, DockZone::Center),
                (CMD_ZONE_RIGHT, DockZone::Right),
            ] {
                let flags = MF_STRING.0 | if widget.zone == z { MF_CHECKED.0 } else { MF_UNCHECKED.0 };
                append_str(zone_sub, flags, cid as usize, z.display_name());
            }
            append_str(menu, MF_POPUP.0, zone_sub.0 as usize, "Zone");
        }

        append_str(
            menu,
            MF_STRING.0,
            CMD_WIDGET_HIDE as usize,
            if widget.kind == DockWidgetKind::CustomButton {
                "Remove from Dock"
            } else {
                "Hide from Dock"
            },
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        if let Some(add_sub) = build_add_widget_submenu(mcfg) {
            append_str(menu, MF_POPUP.0, add_sub.0 as usize, "Add Dock Widget...");
        }

        let cmd = track_menu(hwnd, menu);
        let _ = DestroyMenu(menu);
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
}
