//! Windows virtual desktop information and switching.
//!
//! Windows exposes no public API for virtual desktops, so the state is read from the registry
//! values Explorer maintains under
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops`, and the actions
//! are performed by injecting the standard keyboard shortcuts (`Win+Ctrl+Left/Right`,
//! `Win+Ctrl+D`). No undocumented COM interfaces and no kernel components are involved.

use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    REG_VALUE_TYPE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_CONTROL, VK_LEFT, VK_LWIN, VK_RIGHT,
};

const VIRTUAL_DESKTOPS_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\VirtualDesktops";
/// Upper bound of repeated switch shortcuts for one call.
const MAX_SWITCH_STEPS: i32 = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualDesktopSnapshot {
    /// Zero based index of the active desktop.
    pub current_index: usize,
    pub count: usize,
    /// One display name per desktop (`Desktop N` when the user never renamed it).
    pub names: Vec<String>,
}

impl Default for VirtualDesktopSnapshot {
    fn default() -> Self {
        Self {
            current_index: 0,
            count: 1,
            names: vec!["Desktop 1".to_string()],
        }
    }
}

impl VirtualDesktopSnapshot {
    pub fn current_name(&self) -> &str {
        self.names
            .get(self.current_index)
            .map(String::as_str)
            .unwrap_or("")
    }
}

type RawGuid = [u8; 16];

/// Splits the `VirtualDesktopIDs` blob into 16 byte GUIDs, ignoring a trailing partial chunk.
fn parse_desktop_ids(blob: &[u8]) -> Vec<RawGuid> {
    blob.as_chunks::<16>().0.to_vec()
}

/// Formats a registry stored GUID (little endian fields) as `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`.
fn format_guid(raw: &RawGuid) -> String {
    let d1 = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    let d2 = u16::from_le_bytes([raw[4], raw[5]]);
    let d3 = u16::from_le_bytes([raw[6], raw[7]]);
    format!(
        "{{{d1:08X}-{d2:04X}-{d3:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        raw[8], raw[9], raw[10], raw[11], raw[12], raw[13], raw[14], raw[15]
    )
}

/// Builds a snapshot from the registry blobs; `name_of` returns a custom name for a GUID string.
fn build_snapshot(
    ids_blob: &[u8],
    current_blob: &[u8],
    name_of: impl Fn(&str) -> Option<String>,
) -> VirtualDesktopSnapshot {
    let ids = parse_desktop_ids(ids_blob);
    if ids.is_empty() {
        return VirtualDesktopSnapshot::default();
    }
    let current_index = if current_blob.len() >= 16 {
        ids.iter()
            .position(|id| id[..] == current_blob[..16])
            .unwrap_or(0)
    } else {
        0
    };
    let names = ids
        .iter()
        .enumerate()
        .map(|(i, id)| {
            name_of(&format_guid(id))
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("Desktop {}", i + 1))
        })
        .collect();
    VirtualDesktopSnapshot {
        current_index,
        count: ids.len(),
        names,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn read_registry_value(subkey: &str, value: &str) -> Option<Vec<u8>> {
    unsafe {
        let subkey_w = wide(subkey);
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            0,
            KEY_READ,
            &mut key,
        ) != ERROR_SUCCESS
        {
            return None;
        }
        let value_w = wide(value);
        let mut kind = REG_VALUE_TYPE(0);
        let mut size = 0u32;
        let mut result = None;
        if RegQueryValueExW(
            key,
            PCWSTR(value_w.as_ptr()),
            None,
            Some(&mut kind),
            None,
            Some(&mut size),
        ) == ERROR_SUCCESS
            && size > 0
        {
            let mut buf = vec![0u8; size as usize];
            if RegQueryValueExW(
                key,
                PCWSTR(value_w.as_ptr()),
                None,
                Some(&mut kind),
                Some(buf.as_mut_ptr()),
                Some(&mut size),
            ) == ERROR_SUCCESS
            {
                buf.truncate(size as usize);
                result = Some(buf);
            }
        }
        let _ = RegCloseKey(key);
        result
    }
}

fn utf16_blob_to_string(blob: &[u8]) -> String {
    let units: Vec<u16> = blob
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .take_while(|u| *u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// Reads the current virtual desktop layout. Falls back to a single `Desktop 1` when the
/// registry has no virtual desktop data (for example before the user ever created a second one).
pub fn query_virtual_desktops() -> VirtualDesktopSnapshot {
    let ids = read_registry_value(VIRTUAL_DESKTOPS_KEY, "VirtualDesktopIDs").unwrap_or_default();
    let current = read_registry_value(VIRTUAL_DESKTOPS_KEY, "CurrentVirtualDesktop")
        .unwrap_or_default();
    build_snapshot(&ids, &current, |guid| {
        let key = format!(r"{VIRTUAL_DESKTOPS_KEY}\Desktops\{guid}");
        read_registry_value(&key, "Name").map(|b| utf16_blob_to_string(&b))
    })
}

fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    }
}

/// Presses `keys` in order and releases them in reverse order (a keyboard chord).
pub(crate) fn send_key_chord(keys: &[VIRTUAL_KEY]) -> bool {
    let mut inputs: Vec<INPUT> = keys.iter().map(|k| key_input(*k, false)).collect();
    inputs.extend(keys.iter().rev().map(|k| key_input(*k, true)));
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    sent as usize == inputs.len()
}

/// Switches `delta` desktops to the right (positive) or left (negative).
pub fn switch_virtual_desktop(delta: i32) -> bool {
    if delta == 0 {
        return true;
    }
    let arrow = if delta > 0 { VK_RIGHT } else { VK_LEFT };
    let steps = delta.abs().min(MAX_SWITCH_STEPS);
    let mut ok = true;
    for step in 0..steps {
        if step > 0 {
            std::thread::sleep(Duration::from_millis(60));
        }
        ok &= send_key_chord(&[VK_LWIN, VK_CONTROL, arrow]);
    }
    ok
}

/// Creates a new virtual desktop and switches to it (`Win+Ctrl+D`).
pub fn create_virtual_desktop() -> bool {
    send_key_chord(&[VK_LWIN, VK_CONTROL, VIRTUAL_KEY(b'D' as u16)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guid_bytes(seed: u8) -> RawGuid {
        let mut g = [0u8; 16];
        for (i, b) in g.iter_mut().enumerate() {
            *b = seed.wrapping_add(i as u8);
        }
        g
    }

    #[test]
    fn parses_concatenated_guids_and_ignores_trailing_bytes() {
        let mut blob = Vec::new();
        blob.extend_from_slice(&guid_bytes(1));
        blob.extend_from_slice(&guid_bytes(50));
        blob.extend_from_slice(&[9, 9, 9]);
        let ids = parse_desktop_ids(&blob);
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[1], guid_bytes(50));
    }

    #[test]
    fn formats_guid_with_little_endian_fields() {
        let raw = [
            0x78, 0x56, 0x34, 0x12, 0xBC, 0x9A, 0xF0, 0xDE, 0x01, 0x23, 0x45, 0x67, 0x89, 0xAB,
            0xCD, 0xEF,
        ];
        assert_eq!(format_guid(&raw), "{12345678-9ABC-DEF0-0123-456789ABCDEF}");
    }

    #[test]
    fn snapshot_finds_current_desktop_and_names() {
        let mut ids = Vec::new();
        for seed in [1u8, 40, 80] {
            ids.extend_from_slice(&guid_bytes(seed));
        }
        let current = guid_bytes(40);
        let second = format_guid(&guid_bytes(40));
        let snap = build_snapshot(&ids, &current, |g| (g == second).then(|| "Work".to_string()));
        assert_eq!(snap.count, 3);
        assert_eq!(snap.current_index, 1);
        assert_eq!(snap.names, vec!["Desktop 1", "Work", "Desktop 3"]);
        assert_eq!(snap.current_name(), "Work");
    }

    #[test]
    fn missing_data_falls_back_to_single_desktop() {
        let snap = build_snapshot(&[], &[], |_| None);
        assert_eq!(snap, VirtualDesktopSnapshot::default());
        assert_eq!(snap.count, 1);
    }

    #[test]
    fn unknown_current_guid_defaults_to_first_desktop() {
        let ids = guid_bytes(1).to_vec();
        let snap = build_snapshot(&ids, &guid_bytes(200), |_| None);
        assert_eq!(snap.current_index, 0);
    }

    #[test]
    fn registry_query_is_always_coherent() {
        let snap = query_virtual_desktops();
        assert!(snap.count >= 1);
        assert_eq!(snap.names.len(), snap.count);
        assert!(snap.current_index < snap.count);
    }

    #[test]
    fn utf16_blob_stops_at_nul() {
        let blob: Vec<u8> = "Dev\0junk".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(utf16_blob_to_string(&blob), "Dev");
    }

    #[test]
    fn zero_delta_is_a_no_op() {
        assert!(switch_virtual_desktop(0));
    }
}
