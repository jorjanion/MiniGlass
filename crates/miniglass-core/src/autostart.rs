use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
};

const RUN_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE_NAME: PCWSTR = w!("MiniGlass");

pub fn is_autostart_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_QUERY_VALUE, &mut hkey).is_ok() {
            let exists = RegQueryValueExW(hkey, VALUE_NAME, None, None, None, None).is_ok();
            let _ = RegCloseKey(hkey);
            return exists;
        }
    }
    false
}

pub fn set_autostart(enabled: bool, exe_path: &str) -> anyhow::Result<()> {
    unsafe {
        let mut hkey = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_SET_VALUE, &mut hkey).ok()?;
        if enabled {
            let quoted = format!("\"{}\"", exe_path);
            let mut wide: Vec<u16> = quoted.encode_utf16().collect();
            wide.push(0);
            let byte_slice =
                std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(hkey, VALUE_NAME, 0, REG_SZ, Some(byte_slice)).ok()?;
        } else {
            let _ = RegDeleteValueW(hkey, VALUE_NAME);
        }
        let _ = RegCloseKey(hkey);
    }
    Ok(())
}
