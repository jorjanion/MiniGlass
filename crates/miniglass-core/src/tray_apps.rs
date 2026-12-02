use std::collections::{HashMap, HashSet};
use std::path::Path;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
    IUIAutomationLegacyIAccessiblePattern, TreeScope_Descendants, UIA_ButtonControlTypeId,
    UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetWindowThreadProcessId, IsWindowVisible,
    PostMessageW, SetForegroundWindow, SetWindowPos, ShowWindow, HWND_TOPMOST, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW, WM_CLOSE,
};

use crate::icon_extract::expand_env_vars;

const NOTIFY_ICON_SETTINGS_SUBKEY: &str = r"Control Panel\NotifyIconSettings";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemTrayApp {
    pub id: String,
    pub name: String,
    pub exe_path: String,
    pub pid: u32,
    pub uia_name: Option<String>,
    pub is_overflow: bool,
}

#[derive(Debug, Clone)]
struct RunningProc {
    pid: u32,
    exe_path: String,
    exe_lower: String,
    base_lower: String,
}

#[derive(Debug, Clone)]
struct NotifySettingEntry {
    exe_path: String,
    tooltip: String,
}

pub fn is_critical_system_exe(exe_path: &str) -> bool {
    let base = Path::new(exe_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(exe_path)
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
        "explorer.exe"
            | "dwm.exe"
            | "csrss.exe"
            | "svchost.exe"
            | "winlogon.exe"
            | "lsass.exe"
            | "sihost.exe"
            | "shellexperiencehost.exe"
            | "startmenuexperiencehost.exe"
            | "system"
            | "services.exe"
            | "smss.exe"
            | "wininit.exe"
    )
}

pub fn normalize_tray_display_name(raw_tooltip: &str, exe_path: &str) -> String {
    let trimmed = raw_tooltip
        .lines()
        .next()
        .unwrap_or("")
        .trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    Path::new(exe_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Tray App")
        .to_string()
}

fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

fn query_reg_sz(hkey: HKEY, value_name: &str) -> Option<String> {
    let name_w: Vec<u16> = value_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut reg_type = REG_VALUE_TYPE::default();
    let mut size = 0u32;
    unsafe {
        if RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut reg_type),
            None,
            Some(&mut size),
        )
        .is_err()
            || size < 2
            || reg_type != REG_SZ
        {
            return None;
        }
        let mut buf = vec![0u16; (size as usize / 2) + 2];
        if RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut size),
        )
        .is_ok()
        {
            Some(wide_to_string(&buf))
        } else {
            None
        }
    }
}

fn read_notify_icon_settings() -> Vec<NotifySettingEntry> {
    let mut out = Vec::new();
    let sub_w: Vec<u16> = NOTIFY_ICON_SETTINGS_SUBKEY
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut root = HKEY::default();
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            0,
            KEY_READ,
            &mut root,
        )
        .is_err()
        {
            return out;
        }
        let mut idx = 0u32;
        loop {
            let mut name_buf = [0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let res = RegEnumKeyExW(
                root,
                idx,
                PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                PWSTR::null(),
                None,
                None,
            );
            idx += 1;
            if res.is_err() {
                break;
            }
            let sub_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let sub_key_w: Vec<u16> = sub_name
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut hk = HKEY::default();
            if RegOpenKeyExW(root, PCWSTR(sub_key_w.as_ptr()), 0, KEY_READ, &mut hk).is_ok() {
                let raw_exe = query_reg_sz(hk, "ExecutablePath").unwrap_or_default();
                let exe_path = expand_env_vars(&raw_exe);
                let tooltip = query_reg_sz(hk, "InitialTooltip").unwrap_or_default();
                let _ = RegCloseKey(hk);
                if !exe_path.is_empty() {
                    out.push(NotifySettingEntry { exe_path, tooltip });
                }
            }
        }
        let _ = RegCloseKey(root);
    }
    out
}

fn snapshot_running_processes() -> Vec<RunningProc> {
    let mut out = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                if pid > 4 {
                    if let Ok(proc_h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                        let mut buf = [0u16; 512];
                        let mut len = buf.len() as u32;
                        if QueryFullProcessImageNameW(
                            proc_h,
                            PROCESS_NAME_WIN32,
                            PWSTR(buf.as_mut_ptr()),
                            &mut len,
                        )
                        .is_ok()
                        {
                            let exe_path =
                                String::from_utf16_lossy(&buf[..len as usize]).to_string();
                            let exe_lower = exe_path.to_ascii_lowercase();
                            let base_lower = Path::new(&exe_path)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            out.push(RunningProc {
                                pid,
                                exe_path,
                                exe_lower,
                                base_lower,
                            });
                        }
                        let _ = CloseHandle(proc_h);
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out
}

fn is_ignored_uia_tray_button(name: &str, auto_id: &str) -> bool {
    let nl = name.to_ascii_lowercase();
    let al = auto_id.to_ascii_lowercase();
    nl.is_empty()
        || al.contains("showhiddenicons")
        || nl.contains("show hidden icons")
        || nl.contains("mostrar iconos ocultos")
        || nl.contains("system tray overflow")
        || nl.contains("desbordamiento")
}

fn collect_uia_tray_buttons() -> Vec<(String, u32, bool)> {
    let mut items = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(ui): windows::core::Result<IUIAutomation> =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)
        else {
            return items;
        };
        let Ok(true_cond) = ui.CreateTrueCondition() else {
            return items;
        };

        let mut containers: Vec<(HWND, bool)> = Vec::new();
        if let Ok(overflow) = FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), None) {
            if !overflow.0.is_null() {
                containers.push((overflow, true));
            }
        }
        if let Ok(legacy_ov) = FindWindowW(w!("NotifyIconOverflowWindow"), None) {
            if !legacy_ov.0.is_null() {
                containers.push((legacy_ov, true));
            }
        }
        if let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), None) {
            if !tray.0.is_null() {
                if let Ok(notify) = FindWindowExW(tray, None, w!("TrayNotifyWnd"), None) {
                    if !notify.0.is_null() {
                        containers.push((notify, false));
                    }
                }
                containers.push((tray, false));
            }
        }

        let mut seen = HashSet::new();
        for (hwnd, is_overflow) in containers {
            let Ok(root) = ui.ElementFromHandle(hwnd) else {
                continue;
            };
            let Ok(arr) = root.FindAll(TreeScope_Descendants, &true_cond) else {
                continue;
            };
            let len = arr.Length().unwrap_or(0);
            for i in 0..len {
                let Ok(el) = arr.GetElement(i) else {
                    continue;
                };
                if el.CurrentControlType().ok() != Some(UIA_ButtonControlTypeId) {
                    continue;
                }
                let name = el
                    .CurrentName()
                    .map(|b| b.to_string())
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let auto_id = el
                    .CurrentAutomationId()
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                if is_ignored_uia_tray_button(&name, &auto_id) {
                    continue;
                }
                let pid = el.CurrentProcessId().unwrap_or(0).max(0) as u32;
                let key = name.to_ascii_lowercase();
                if seen.insert(key) {
                    items.push((name, pid, is_overflow));
                }
            }
        }
    }
    items
}

pub fn enumerate_system_tray_apps() -> Vec<SystemTrayApp> {
    let procs = snapshot_running_processes();
    let mut by_exe_lower: HashMap<String, &RunningProc> = HashMap::new();
    let mut by_base_lower: HashMap<String, &RunningProc> = HashMap::new();
    let mut by_pid: HashMap<u32, &RunningProc> = HashMap::new();
    for p in &procs {
        by_exe_lower.entry(p.exe_lower.clone()).or_insert(p);
        by_base_lower.entry(p.base_lower.clone()).or_insert(p);
        by_pid.insert(p.pid, p);
    }

    let self_pid = std::process::id();
    let mut out = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();

    let uia_buttons = collect_uia_tray_buttons();
    let notify_entries = read_notify_icon_settings();

    // Match UIA buttons with NotifyIconSettings / running processes first
    for (uia_name, uia_pid, is_overflow) in &uia_buttons {
        let matched_proc = by_pid
            .get(uia_pid)
            .copied()
            .filter(|p| !is_critical_system_exe(&p.exe_path))
            .or_else(|| {
                let nl = uia_name.to_ascii_lowercase();
                notify_entries.iter().find_map(|ne| {
                    let tip = ne.tooltip.to_ascii_lowercase();
                    let stem = Path::new(&ne.exe_path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if (!tip.is_empty() && (nl.contains(&tip) || tip.contains(&nl)))
                        || (!stem.is_empty() && stem.len() >= 3 && nl.contains(&stem))
                    {
                        let exe_l = ne.exe_path.to_ascii_lowercase();
                        by_exe_lower.get(&exe_l).copied().or_else(|| {
                            let base = Path::new(&ne.exe_path)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            by_base_lower.get(&base).copied()
                        })
                    } else {
                        None
                    }
                })
            });

        if let Some(p) = matched_proc {
            if p.pid == self_pid || is_critical_system_exe(&p.exe_path) {
                continue;
            }
            if seen_keys.insert(p.exe_lower.clone()) {
                out.push(SystemTrayApp {
                    id: format!("tray-{}", p.pid),
                    name: normalize_tray_display_name(uia_name, &p.exe_path),
                    exe_path: p.exe_path.clone(),
                    pid: p.pid,
                    uia_name: Some(uia_name.clone()),
                    is_overflow: *is_overflow,
                });
            }
        }
    }

    // Correlate NotifyIconSettings with currently running user processes so background
    // tray apps (Discord, Steam, Logitech, Nvidia, etc.) appear reliably even when the XAML
    // overflow island is collapsed and unpopulated.
    for entry in notify_entries {
        if is_critical_system_exe(&entry.exe_path) {
            continue;
        }
        let exe_l = entry.exe_path.to_ascii_lowercase();
        let base = Path::new(&entry.exe_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let Some(proc_info) = by_exe_lower
            .get(&exe_l)
            .copied()
            .or_else(|| by_base_lower.get(&base).copied())
        else {
            continue;
        };
        if proc_info.pid == self_pid || is_critical_system_exe(&proc_info.exe_path) {
            continue;
        }
        if seen_keys.insert(proc_info.exe_lower.clone()) {
            let matching_uia = uia_buttons
                .iter()
                .find(|(n, _, _)| {
                    let nl = n.to_ascii_lowercase();
                    let stem = Path::new(&proc_info.exe_path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    !stem.is_empty() && nl.contains(&stem)
                })
                .map(|(n, _, _)| n.clone());
            out.push(SystemTrayApp {
                id: format!("tray-{}", proc_info.pid),
                name: normalize_tray_display_name(
                    matching_uia.as_deref().unwrap_or(&entry.tooltip),
                    &proc_info.exe_path,
                ),
                exe_path: proc_info.exe_path.clone(),
                pid: proc_info.pid,
                uia_name: matching_uia,
                is_overflow: true,
            });
        }
    }

    out.sort_by_key(|a| a.name.to_ascii_lowercase());
    out
}

unsafe fn find_uia_element_by_name(name: &str) -> Option<IUIAutomationElement> {
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    let ui: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL).ok()?;
    let cond = ui.CreateTrueCondition().ok()?;
    let target_l = name.to_ascii_lowercase();

    for class in [
        w!("TopLevelWindowForOverflowXamlIsland"),
        w!("NotifyIconOverflowWindow"),
        w!("Shell_TrayWnd"),
    ] {
        let Ok(hwnd) = FindWindowW(class, None) else {
            continue;
        };
        if hwnd.0.is_null() {
            continue;
        }
        let Ok(root) = ui.ElementFromHandle(hwnd) else {
            continue;
        };
        let Ok(arr) = root.FindAll(TreeScope_Descendants, &cond) else {
            continue;
        };
        let len = arr.Length().unwrap_or(0);
        for i in 0..len {
            let Ok(el) = arr.GetElement(i) else {
                continue;
            };
            if let Ok(el_name) = el.CurrentName() {
                if el_name.to_string().trim().to_ascii_lowercase() == target_l {
                    return Some(el);
                }
            }
        }
    }
    None
}

unsafe fn find_main_window_for_pid(pid: u32) -> Option<HWND> {
    struct Search {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let st = &mut *(lparam.0 as *mut Search);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid == st.pid && IsWindowVisible(hwnd).as_bool() {
            st.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut search = Search { pid, found: None };
    let _ = EnumWindows(Some(enum_proc), LPARAM(&mut search as *mut Search as isize));
    if search.found.is_some() {
        return search.found;
    }

    unsafe extern "system" fn enum_any_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let st = &mut *(lparam.0 as *mut Search);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid == st.pid {
            st.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
    let _ = EnumWindows(
        Some(enum_any_proc),
        LPARAM(&mut search as *mut Search as isize),
    );
    search.found
}

pub fn invoke_tray_app(app: &SystemTrayApp, right_click: bool) -> bool {
    unsafe {
        if let Some(uia_name) = app.uia_name.as_deref() {
            if let Some(el) = find_uia_element_by_name(uia_name) {
                if right_click {
                    if let Ok(legacy) =
                        el.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
                            UIA_LegacyIAccessiblePatternId,
                        )
                    {
                        if legacy.DoDefaultAction().is_ok() {
                            return true;
                        }
                    }
                } else {
                    if let Ok(inv) =
                        el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    {
                        if inv.Invoke().is_ok() {
                            return true;
                        }
                    }
                    if let Ok(legacy) =
                        el.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
                            UIA_LegacyIAccessiblePatternId,
                        )
                    {
                        if legacy.DoDefaultAction().is_ok() {
                            return true;
                        }
                    }
                }
            }
        }

        if let Some(hwnd) = find_main_window_for_pid(app.pid) {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
            return true;
        }
    }
    false
}

pub fn close_tray_app(app: &SystemTrayApp) -> bool {
    if is_critical_system_exe(&app.exe_path) || app.pid <= 4 || app.pid == std::process::id() {
        return false;
    }
    unsafe {
        struct CloseState {
            pid: u32,
            posted: bool,
        }
        unsafe extern "system" fn enum_close(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let st = &mut *(lparam.0 as *mut CloseState);
            let mut wpid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut wpid));
            if wpid == st.pid {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                st.posted = true;
            }
            BOOL(1)
        }
        let mut st = CloseState {
            pid: app.pid,
            posted: false,
        };
        let _ = EnumWindows(Some(enum_close), LPARAM(&mut st as *mut CloseState as isize));

        if let Ok(proc_h) = OpenProcess(PROCESS_TERMINATE, false, app.pid) {
            let ok = TerminateProcess(proc_h, 0).is_ok();
            let _ = CloseHandle(proc_h);
            return ok || st.posted;
        }
        st.posted
    }
}

pub fn open_native_tray_overflow(anchor_x: i32, anchor_y: i32) -> bool {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Ok(ui) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_ALL) {
            if let (Ok(tray), Ok(cond)) = (
                FindWindowW(w!("Shell_TrayWnd"), None),
                ui.CreateTrueCondition(),
            ) {
                if !tray.0.is_null() {
                    if let (Ok(root), Ok(arr)) = (
                        ui.ElementFromHandle(tray),
                        ui.ElementFromHandle(tray)
                            .and_then(|r| r.FindAll(TreeScope_Descendants, &cond)),
                    ) {
                        let _ = root;
                        let len = arr.Length().unwrap_or(0);
                        for i in 0..len {
                            let Ok(el) = arr.GetElement(i) else {
                                continue;
                            };
                            let aid = el
                                .CurrentAutomationId()
                                .map(|b| b.to_string())
                                .unwrap_or_default();
                            if aid.eq_ignore_ascii_case("ShowHiddenIconsButton")
                                || aid.to_ascii_lowercase().contains("showhiddenicons")
                            {
                                if let Ok(inv) = el
                                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(
                                        UIA_InvokePatternId,
                                    )
                                {
                                    if inv.Invoke().is_ok() {
                                        return true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        for class in [
            w!("TopLevelWindowForOverflowXamlIsland"),
            w!("NotifyIconOverflowWindow"),
        ] {
            if let Ok(hwnd) = FindWindowW(class, None) {
                if !hwnd.0.is_null() {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        (anchor_x - 160).max(8),
                        (anchor_y - 220).max(8),
                        0,
                        0,
                        SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE,
                    );
                    let _ = ShowWindow(hwnd, SW_SHOW);
                    let _ = SetForegroundWindow(hwnd);
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critical_system_exes_are_protected_from_termination() {
        assert!(is_critical_system_exe(r"C:\Windows\explorer.exe"));
        assert!(is_critical_system_exe(r"C:\Windows\System32\dwm.exe"));
        assert!(is_critical_system_exe("sihost.exe"));
        assert!(!is_critical_system_exe(r"C:\Program Files\Brave\brave.exe"));
        assert!(!is_critical_system_exe(r"C:\Users\jorge\AppData\Local\Discord\Discord.exe"));

        let protected = SystemTrayApp {
            id: "exp".into(),
            name: "Explorer".into(),
            exe_path: r"C:\Windows\explorer.exe".into(),
            pid: 999999,
            uia_name: None,
            is_overflow: false,
        };
        assert!(!close_tray_app(&protected));
    }

    #[test]
    fn normalize_tray_display_name_prefers_tooltip_first_line_then_exe_stem() {
        assert_eq!(
            normalize_tray_display_name("Discord\nConnected", r"C:\Discord.exe"),
            "Discord"
        );
        assert_eq!(
            normalize_tray_display_name("   \n ", r"C:\Program Files\Steam\steam.exe"),
            "steam"
        );
    }
}
