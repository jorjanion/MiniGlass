use miniglass_core::{ThemeId, WidgetInstanceConfig, WidgetKind};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, PostMessageW, SetForegroundWindow,
    TrackPopupMenu, HMENU, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR,
    MF_STRING, MF_UNCHECKED, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, WM_NULL,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetContextChoice {
    Configure,
    ToggleEditMode,
    SetThemeOverride(Option<ThemeId>),
    RemoveWidget,
    AddWidget(WidgetKind),
}

const CMD_CONFIGURE: u32 = 3001;
const CMD_TOGGLE_EDIT: u32 = 3002;
const CMD_REMOVE: u32 = 3003;
const CMD_THEME_GLOBAL: u32 = 3010;
const CMD_THEME_BASE: u32 = 3011;
const CMD_ADD_BASE: u32 = 3030;

const ALL_WIDGET_KINDS: [WidgetKind; 7] = [
    WidgetKind::MediaPlayer,
    WidgetKind::ClockCalendar,
    WidgetKind::TodoNotes,
    WidgetKind::Calculator,
    WidgetKind::AlarmStopwatch,
    WidgetKind::SystemMonitor,
    WidgetKind::Battery,
];

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn append_str(menu: HMENU, flags: u32, id: usize, text: &str) {
    let w = to_wide(text);
    let _ = AppendMenuW(menu, MENU_ITEM_FLAGS(flags), id, PCWSTR(w.as_ptr()));
}

pub fn show_widget_context_menu(
    hwnd: HWND,
    inst: &WidgetInstanceConfig,
    edit_mode: bool,
) -> Option<WidgetContextChoice> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let header = format!(
            "MiniGlass v{} · {}",
            env!("CARGO_PKG_VERSION"),
            inst.kind.display_name()
        );
        append_str(menu, MF_STRING.0 | MF_GRAYED.0, 0, &header);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

        append_str(menu, MF_STRING.0, CMD_CONFIGURE as usize, "Configure / Edit...");
        let edit_flags = MF_STRING.0 | if edit_mode { MF_CHECKED.0 } else { MF_UNCHECKED.0 };
        append_str(menu, edit_flags, CMD_TOGGLE_EDIT as usize, "Edit Mode");

        if let Ok(theme_sub) = CreatePopupMenu() {
            let global_flags = MF_STRING.0
                | if inst.theme_override.is_none() {
                    MF_CHECKED.0
                } else {
                    MF_UNCHECKED.0
                };
            append_str(
                theme_sub,
                global_flags,
                CMD_THEME_GLOBAL as usize,
                "Use Global Theme",
            );
            let _ = AppendMenuW(theme_sub, MF_SEPARATOR, 0, None);
            for (idx, theme) in ThemeId::all().iter().enumerate() {
                let flags = MF_STRING.0
                    | if inst.theme_override == Some(*theme) {
                        MF_CHECKED.0
                    } else {
                        MF_UNCHECKED.0
                    };
                append_str(
                    theme_sub,
                    flags,
                    (CMD_THEME_BASE as usize) + idx,
                    theme.display_name(),
                );
            }
            append_str(menu, MF_POPUP.0, theme_sub.0 as usize, "Theme Override");
        }

        append_str(menu, MF_STRING.0, CMD_REMOVE as usize, "Remove Widget");
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);

        if let Ok(add_sub) = CreatePopupMenu() {
            for (idx, kind) in ALL_WIDGET_KINDS.iter().enumerate() {
                append_str(
                    add_sub,
                    MF_STRING.0,
                    (CMD_ADD_BASE as usize) + idx,
                    kind.display_name(),
                );
            }
            append_str(menu, MF_POPUP.0, add_sub.0 as usize, "Add Widget...");
        }

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_TOPALIGN,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);

        match cmd.0 as u32 {
            CMD_CONFIGURE => Some(WidgetContextChoice::Configure),
            CMD_TOGGLE_EDIT => Some(WidgetContextChoice::ToggleEditMode),
            CMD_REMOVE => Some(WidgetContextChoice::RemoveWidget),
            CMD_THEME_GLOBAL => Some(WidgetContextChoice::SetThemeOverride(None)),
            c if c >= CMD_THEME_BASE && c < CMD_THEME_BASE + ThemeId::all().len() as u32 => {
                let idx = (c - CMD_THEME_BASE) as usize;
                ThemeId::all()
                    .get(idx)
                    .copied()
                    .map(|t| WidgetContextChoice::SetThemeOverride(Some(t)))
            }
            c if c >= CMD_ADD_BASE && c < CMD_ADD_BASE + ALL_WIDGET_KINDS.len() as u32 => {
                let idx = (c - CMD_ADD_BASE) as usize;
                ALL_WIDGET_KINDS
                    .get(idx)
                    .copied()
                    .map(WidgetContextChoice::AddWidget)
            }
            _ => None,
        }
    }
}
