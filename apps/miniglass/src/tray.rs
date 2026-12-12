use std::sync::Arc;

use miniglass_core::i18n::{tr, Language};
use miniglass_render::{
    show_glass_context_menu, GlassMenuTheme, MenuIcon, MenuItem, RenderDevice,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, DestroyIcon, HICON, LR_DEFAULTCOLOR, WM_USER,
};

pub const WM_TRAY_CALLBACK: u32 = WM_USER + 42;
pub const WM_OPEN_SETTINGS: u32 = WM_USER + 43;

const ICON_BYTES: &[u8] = include_bytes!("../../../assets/icons/miniglass.ico");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    OpenLauncher = 1001,
    OpenSettings = 1002,
    ToggleWidgetEdit = 1003,
    NextWallpaper = 1004,
    PreviewScreensaver = 1005,
    RestoreTaskbar = 1006,
    RestoreAllDefaults = 1007,
    CheckUpdates = 1008,
    Exit = 1009,
}

pub fn tray_version_label() -> String {
    format!("MiniGlass v{}", env!("CARGO_PKG_VERSION"))
}

/// Parses a standard `.ico` (`ICONDIR` + 16-byte `ICONDIRENTRY`) and creates a 32x32 `HICON`.
pub fn load_embedded_hicon() -> Option<HICON> {
    if ICON_BYTES.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ICON_BYTES[0], ICON_BYTES[1]]);
    let ico_type = u16::from_le_bytes([ICON_BYTES[2], ICON_BYTES[3]]);
    let count = u16::from_le_bytes([ICON_BYTES[4], ICON_BYTES[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 || ICON_BYTES.len() < 6 + count * 16 {
        return None;
    }

    let mut best: Option<(i32, usize, usize, i32, i32)> = None;
    for i in 0..count {
        let off = 6 + i * 16;
        let w = if ICON_BYTES[off] == 0 { 256 } else { ICON_BYTES[off] as i32 };
        let h = if ICON_BYTES[off + 1] == 0 { 256 } else { ICON_BYTES[off + 1] as i32 };
        let size = u32::from_le_bytes([
            ICON_BYTES[off + 8],
            ICON_BYTES[off + 9],
            ICON_BYTES[off + 10],
            ICON_BYTES[off + 11],
        ]) as usize;
        let img_off = u32::from_le_bytes([
            ICON_BYTES[off + 12],
            ICON_BYTES[off + 13],
            ICON_BYTES[off + 14],
            ICON_BYTES[off + 15],
        ]) as usize;
        if size == 0 || img_off.saturating_add(size) > ICON_BYTES.len() {
            continue;
        }
        let score = -(w - 32).abs();
        if best.is_none_or(|(bscore, ..)| score > bscore) {
            best = Some((score, img_off, size, w, h));
        }
    }

    let (_, img_off, size, w, h) = best?;
    let slice = &ICON_BYTES[img_off..img_off + size];
    unsafe { CreateIconFromResourceEx(slice, true, 0x0003_0000, w, h, LR_DEFAULTCOLOR).ok() }
}

pub struct TrayIcon {
    hwnd: HWND,
    hicon: Option<HICON>,
    added: bool,
}

pub fn build_tray_menu_items(
    taskbar_hidden: bool,
    edit_mode: bool,
    language: Language,
) -> Vec<MenuItem> {
    vec![
        MenuItem::header(tray_version_label()),
        MenuItem::separator(),
        MenuItem::action(TrayCommand::OpenLauncher as u32, tr(language, "tray.open_launcher"))
            .with_icon(MenuIcon::Launcher)
            .with_shortcut("Win"),
        MenuItem::action(TrayCommand::OpenSettings as u32, tr(language, "tray.open_settings"))
            .with_icon(MenuIcon::Settings),
        MenuItem::action(
            TrayCommand::ToggleWidgetEdit as u32,
            tr(language, "tray.toggle_widget_edit"),
        )
        .with_icon(MenuIcon::Widgets)
        .checked(edit_mode),
        MenuItem::action(TrayCommand::NextWallpaper as u32, tr(language, "tray.next_wallpaper"))
            .with_icon(MenuIcon::Wallpaper),
        MenuItem::action(
            TrayCommand::PreviewScreensaver as u32,
            tr(language, "tray.preview_screensaver"),
        )
        .with_icon(MenuIcon::Sparkles),
        MenuItem::separator(),
        MenuItem::action(
            TrayCommand::RestoreTaskbar as u32,
            if taskbar_hidden {
                tr(language, "tray.restore_taskbar")
            } else {
                tr(language, "settings.hide_taskbar")
            },
        )
        .with_icon(MenuIcon::Restore),
        MenuItem::action(
            TrayCommand::RestoreAllDefaults as u32,
            tr(language, "tray.restore_defaults"),
        )
        .with_icon(MenuIcon::Restore)
        .danger(true),
        MenuItem::action(TrayCommand::CheckUpdates as u32, tr(language, "tray.check_updates"))
            .with_icon(MenuIcon::Update),
        MenuItem::separator(),
        MenuItem::action(TrayCommand::Exit as u32, tr(language, "tray.exit"))
            .with_icon(MenuIcon::Exit)
            .danger(true),
    ]
}

impl TrayIcon {
    pub fn new(hwnd: HWND) -> Self {
        let hicon = load_embedded_hicon();
        let mut tray = Self {
            hwnd,
            hicon,
            added: false,
        };
        tray.readd();
        tray
    }

    pub fn is_added(&self) -> bool {
        self.added
    }

    pub fn readd(&mut self) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_TIP | if self.hicon.is_some() { NIF_ICON } else { Default::default() },
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: self.hicon.unwrap_or_default(),
            ..Default::default()
        };
        let tip = "MiniGlass Liquid Glass Suite";
        for (dst, ch) in nid.szTip.iter_mut().zip(tip.encode_utf16()) {
            *dst = ch;
        }
        unsafe {
            if self.added && Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() {
                return;
            }
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            self.added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        }
        tracing::info!("TrayIcon::readd added={}", self.added);
    }

    pub fn show_context_menu(
        &self,
        device: &Arc<RenderDevice>,
        theme: &GlassMenuTheme,
        taskbar_hidden: bool,
        edit_mode: bool,
        language: Language,
    ) -> Option<TrayCommand> {
        let items = build_tray_menu_items(taskbar_hidden, edit_mode, language);

        match show_glass_context_menu(device, theme, &items, None)? {
            1001 => Some(TrayCommand::OpenLauncher),
            1002 => Some(TrayCommand::OpenSettings),
            1003 => Some(TrayCommand::ToggleWidgetEdit),
            1004 => Some(TrayCommand::NextWallpaper),
            1005 => Some(TrayCommand::PreviewScreensaver),
            1006 => Some(TrayCommand::RestoreTaskbar),
            1007 => Some(TrayCommand::RestoreAllDefaults),
            1008 => Some(TrayCommand::CheckUpdates),
            1009 => Some(TrayCommand::Exit),
            _ => None,
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            if self.added {
                let nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: self.hwnd,
                    uID: 1,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            if let Some(h) = self.hicon {
                let _ = DestroyIcon(h);
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_tray_icon_loads_valid_hicon() {
        let icon = load_embedded_hicon().expect("embedded miniglass.ico must produce a valid HICON");
        unsafe {
            let _ = DestroyIcon(icon);
        }
    }

    #[test]
    fn tray_version_label_uses_pkg_version() {
        assert_eq!(
            tray_version_label(),
            format!("MiniGlass v{}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn tray_menu_items_localize_labels_and_taskbar_toggle() {
        let en_hidden = build_tray_menu_items(true, false, Language::En);
        let es_visible = build_tray_menu_items(false, true, Language::Es);

        let label_for = |items: &[MenuItem], target_id: TrayCommand| -> Option<String> {
            items.iter().find_map(|item| match item {
                MenuItem::Action { id, label, .. } if *id == target_id as u32 => Some(label.clone()),
                _ => None,
            })
        };

        assert_eq!(
            label_for(&en_hidden, TrayCommand::OpenLauncher).as_deref(),
            Some(tr(Language::En, "tray.open_launcher"))
        );
        assert_eq!(
            label_for(&en_hidden, TrayCommand::RestoreTaskbar).as_deref(),
            Some(tr(Language::En, "tray.restore_taskbar"))
        );
        assert_eq!(
            label_for(&es_visible, TrayCommand::OpenSettings).as_deref(),
            Some(tr(Language::Es, "tray.open_settings"))
        );
        assert_eq!(
            label_for(&es_visible, TrayCommand::RestoreTaskbar).as_deref(),
            Some(tr(Language::Es, "settings.hide_taskbar"))
        );
        assert_ne!(
            label_for(&en_hidden, TrayCommand::Exit),
            label_for(&es_visible, TrayCommand::Exit)
        );
    }
}
