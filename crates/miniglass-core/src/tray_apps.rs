use std::collections::{HashMap, HashSet};
use std::path::Path;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    BOOL, CloseHandle, ERROR_MORE_DATA, HWND, LPARAM, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
    IUIAutomationLegacyIAccessiblePattern, TreeScope_Descendants, UIA_ButtonControlTypeId,
    UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEINPUT, VK_APPS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, SetCursorPos,
    SetForegroundWindow, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWL_STYLE, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW, WM_CLOSE, WS_CAPTION,
    WS_EX_TOOLWINDOW, WS_THICKFRAME,
};

use crate::icon_extract::expand_env_vars;

const NOTIFY_ICON_SETTINGS_SUBKEY: &str = r"Control Panel\NotifyIconSettings";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayInvokeAction {
    OpenOrFocus,
    NativeLeftClick,
    NativeRightClick,
}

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
            || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ)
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
            if res == ERROR_MORE_DATA {
                continue;
            }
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

fn is_show_hidden_icons_button(auto_id: &str, class_name: &str, name: &str) -> bool {
    let al = auto_id.to_ascii_lowercase();
    let cl = class_name.to_ascii_lowercase();
    let nl = name.to_ascii_lowercase();
    al == "showhiddeniconsbutton"
        || al.contains("showhiddenicons")
        || (al == "systemtrayicon" && cl == "systemtray.normalbutton")
        || nl.contains("show hidden icons")
        || nl.contains("mostrar iconos ocultos")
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

fn is_tray_notify_button(name: &str, auto_id: &str, class_name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || is_show_hidden_icons_button(auto_id, class_name, trimmed)
        || is_ignored_uia_tray_button(trimmed, auto_id)
    {
        return false;
    }

    let al = auto_id.to_ascii_lowercase();
    let cl = class_name.to_ascii_lowercase();
    if cl.contains("tasklistbutton") || al.starts_with("appid:") {
        return false;
    }
    if matches!(
        al.as_str(),
        "startbutton" | "searchbutton" | "taskviewbutton" | "widgetsbutton" | "systemtrayicon"
    ) {
        return false;
    }
    if matches!(
        cl.as_str(),
        "systemtray.showdesktopbutton"
            | "systemtray.omnibuttonleft"
            | "systemtray.omnibuttonright"
            | "systemtray.accentbutton"
            | "systemtray.accenttext"
    ) {
        return false;
    }

    true
}

fn split_tray_base_prefix(s: &str) -> &str {
    for sep in [" - ", " \u{2013} ", " | ", ":", "("] {
        if let Some((head, _)) = s.split_once(sep) {
            let trimmed = head.trim();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
    }
    s.trim()
}

fn significant_tray_tokens(s: &str) -> Vec<String> {
    s.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|tok| {
            tok.len() >= 4
                && !matches!(
                    *tok,
                    "windows"
                        | "system"
                        | "tray"
                        | "icon"
                        | "menu"
                        | "update"
                        | "status"
                        | "running"
                        | "connected"
                        | "disconnected"
                )
        })
        .map(str::to_string)
        .collect()
}

fn tray_element_matches_app(el_name: &str, app: &SystemTrayApp) -> bool {
    let el_trimmed = el_name.trim();
    if el_trimmed.is_empty() {
        return false;
    }
    let el_lower = el_trimmed.to_ascii_lowercase();
    let el_first_line = el_trimmed
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    if let Some(uia_name) = app.uia_name.as_deref() {
        let target = uia_name.trim().to_ascii_lowercase();
        if !target.is_empty() && el_lower == target {
            return true;
        }
    }

    let app_name = app.name.trim().to_ascii_lowercase();
    if !app_name.is_empty() {
        if el_lower == app_name
            || el_first_line == app_name
            || (app_name.len() >= 3 && el_lower.contains(&app_name))
            || (el_first_line.len() >= 3 && app_name.contains(&el_first_line))
        {
            return true;
        }

        let el_prefix = split_tray_base_prefix(&el_first_line);
        let app_prefix = split_tray_base_prefix(&app_name);
        if el_prefix.len() >= 3
            && app_prefix.len() >= 3
            && (el_prefix == app_prefix
                || el_prefix.contains(app_prefix)
                || app_prefix.contains(el_prefix))
        {
            return true;
        }
    }

    let stem = Path::new(&app.exe_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    if stem.len() >= 3 && el_lower.contains(&stem) {
        return true;
    }

    let el_tokens = significant_tray_tokens(&el_lower);
    if el_tokens.is_empty() {
        return false;
    }
    let app_tokens = significant_tray_tokens(&app_name);
    if el_tokens.iter().any(|t| app_tokens.contains(t)) {
        return true;
    }
    let stem_tokens = significant_tray_tokens(&stem);
    el_tokens.iter().any(|t| stem_tokens.contains(t))
}

unsafe fn push_bridge_and_host(
    containers: &mut Vec<(HWND, HWND, bool)>,
    host: HWND,
    is_overflow: bool,
) {
    if host.0.is_null() {
        return;
    }
    if let Ok(bridge) = FindWindowExW(
        host,
        None,
        w!("Windows.UI.Composition.DesktopWindowContentBridge"),
        None,
    ) {
        if !bridge.0.is_null() {
            containers.push((bridge, host, is_overflow));
        }
    }
    containers.push((host, host, is_overflow));
}

unsafe fn collect_tray_container_hwnds(include_shell_tray: bool) -> Vec<(HWND, HWND, bool)> {
    let mut containers = Vec::new();
    if let Ok(overflow) = FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), None) {
        push_bridge_and_host(&mut containers, overflow, true);
    }
    if let Ok(legacy_ov) = FindWindowW(w!("NotifyIconOverflowWindow"), None) {
        if !legacy_ov.0.is_null() {
            containers.push((legacy_ov, legacy_ov, true));
        }
    }
    if include_shell_tray {
        if let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), None) {
            if !tray.0.is_null() {
                if let Ok(notify) = FindWindowExW(tray, None, w!("TrayNotifyWnd"), None) {
                    if !notify.0.is_null() {
                        containers.push((notify, tray, false));
                    }
                }
                push_bridge_and_host(&mut containers, tray, false);
            }
        }
    }
    containers
}

fn collect_uia_tray_buttons() -> Vec<(String, u32, bool)> {
    let mut items = Vec::new();
    let _com = crate::ComGuard::apartment();
    unsafe {
        let Ok(ui): windows::core::Result<IUIAutomation> =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)
        else {
            return items;
        };
        let Ok(true_cond) = ui.CreateTrueCondition() else {
            return items;
        };

        let containers = collect_tray_container_hwnds(true);

        let mut seen = HashSet::new();
        for (hwnd, _, is_overflow) in containers {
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
                let class_name = el
                    .CurrentClassName()
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                if !is_tray_notify_button(&name, &auto_id, &class_name) {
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

unsafe fn invoke_show_hidden_icons_button(ui: &IUIAutomation) -> bool {
    let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), None) else {
        return false;
    };
    if tray.0.is_null() {
        return false;
    }
    let Ok(cond) = ui.CreateTrueCondition() else {
        return false;
    };
    let mut roots = Vec::new();
    if let Ok(bridge) = FindWindowExW(
        tray,
        None,
        w!("Windows.UI.Composition.DesktopWindowContentBridge"),
        None,
    ) {
        if !bridge.0.is_null() {
            roots.push(bridge);
        }
    }
    roots.push(tray);

    for root_hwnd in roots {
        let Ok(root) = ui.ElementFromHandle(root_hwnd) else {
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
            if el.CurrentControlType().ok() != Some(UIA_ButtonControlTypeId) {
                continue;
            }
            let aid = el
                .CurrentAutomationId()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let class_name = el
                .CurrentClassName()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let name = el
                .CurrentName()
                .map(|b| b.to_string())
                .unwrap_or_default();
            if is_show_hidden_icons_button(&aid, &class_name, &name) {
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
    false
}

unsafe fn find_matching_uia_in_containers(
    ui: &IUIAutomation,
    containers: &[(HWND, HWND, bool)],
    app: &SystemTrayApp,
    require_visible_rect: bool,
) -> Option<(IUIAutomationElement, HWND)> {
    let cond = ui.CreateTrueCondition().ok()?;
    for &(search_hwnd, host_hwnd, _) in containers {
        if require_visible_rect && !IsWindowVisible(host_hwnd).as_bool() {
            continue;
        }
        let Ok(root) = ui.ElementFromHandle(search_hwnd) else {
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
            if el.CurrentControlType().ok() != Some(UIA_ButtonControlTypeId) {
                continue;
            }
            let el_name = el
                .CurrentName()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let help_text = el
                .CurrentHelpText()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let auto_id = el
                .CurrentAutomationId()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let class_name = el
                .CurrentClassName()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let matched = (is_tray_notify_button(&el_name, &auto_id, &class_name)
                && tray_element_matches_app(&el_name, app))
                || (!help_text.trim().is_empty()
                    && is_tray_notify_button(&help_text, &auto_id, &class_name)
                    && tray_element_matches_app(&help_text, app));
            if !matched {
                continue;
            }
            if require_visible_rect {
                let Ok(rect) = el.CurrentBoundingRectangle() else {
                    continue;
                };
                if rect.right <= rect.left || rect.bottom <= rect.top {
                    continue;
                }
            }
            return Some((el, host_hwnd));
        }
    }
    None
}

unsafe fn send_key_tap(vk: u16) {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(vk),
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(vk),
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
    ];
    let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
}

unsafe fn send_mouse_click_at(x: i32, y: i32, right_button: bool) -> bool {
    if SetCursorPos(x, y).is_err() {
        return false;
    }
    std::thread::sleep(std::time::Duration::from_millis(25));
    let (down_flag, up_flag) = if right_button {
        (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
    } else {
        (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
    };
    let down = [INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: down_flag,
                ..Default::default()
            },
        },
    }];
    if SendInput(&down, std::mem::size_of::<INPUT>() as i32) != 1 {
        return false;
    }
    std::thread::sleep(std::time::Duration::from_millis(15));
    let up = [INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: up_flag,
                ..Default::default()
            },
        },
    }];
    SendInput(&up, std::mem::size_of::<INPUT>() as i32) == 1
}

unsafe fn send_context_menu_key() {
    send_key_tap(VK_APPS.0);
}

unsafe fn find_tray_uia_element_for_app(
    app: &SystemTrayApp,
    allow_open_overflow: bool,
    require_visible_rect: bool,
) -> Option<(IUIAutomationElement, HWND, bool)> {
    let _com = crate::ComGuard::apartment();
    let ui: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL).ok()?;

    let existing = collect_tray_container_hwnds(true);
    if let Some((el, host)) =
        find_matching_uia_in_containers(&ui, &existing, app, require_visible_rect)
    {
        return Some((el, host, false));
    }

    if !allow_open_overflow {
        return None;
    }

    if !invoke_show_hidden_icons_button(&ui) {
        return None;
    }

    for _ in 0..24 {
        std::thread::sleep(std::time::Duration::from_millis(25));
        let ov_containers = collect_tray_container_hwnds(false);
        if let Some((el, host)) =
            find_matching_uia_in_containers(&ui, &ov_containers, app, require_visible_rect)
        {
            return Some((el, host, true));
        }
    }

    None
}

unsafe fn is_restorable_app_window(hwnd: HWND) -> bool {
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex & WS_EX_TOOLWINDOW.0) != 0 {
        return false;
    }
    if IsWindowVisible(hwnd).as_bool() {
        let mut r = RECT::default();
        return GetWindowRect(hwnd, &mut r).is_ok()
            && (r.right - r.left) > 1
            && (r.bottom - r.top) > 1;
    }
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    IsIconic(hwnd).as_bool()
        || (style & WS_CAPTION.0) == WS_CAPTION.0
        || (style & WS_THICKFRAME.0) != 0
}

unsafe fn find_main_window_for_pid(pid: u32) -> Option<HWND> {
    struct Search {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn enum_visible_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let st = &mut *(lparam.0 as *mut Search);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid == st.pid && IsWindowVisible(hwnd).as_bool() && is_restorable_app_window(hwnd) {
            st.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut search = Search { pid, found: None };
    let _ = EnumWindows(
        Some(enum_visible_proc),
        LPARAM(&mut search as *mut Search as isize),
    );
    if search.found.is_some() {
        return search.found;
    }

    unsafe extern "system" fn enum_restorable_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let st = &mut *(lparam.0 as *mut Search);
        let mut wpid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        if wpid == st.pid && is_restorable_app_window(hwnd) {
            st.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
    let _ = EnumWindows(
        Some(enum_restorable_proc),
        LPARAM(&mut search as *mut Search as isize),
    );
    search.found
}

pub fn invoke_tray_app_action(app: &SystemTrayApp, action: TrayInvokeAction) -> bool {
    unsafe {
        match action {
            TrayInvokeAction::OpenOrFocus => {
                if let Some(hwnd) = find_main_window_for_pid(app.pid) {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                    return true;
                }
                invoke_tray_app_action(app, TrayInvokeAction::NativeLeftClick)
            }
            TrayInvokeAction::NativeLeftClick => {
                if let Some((el, host_hwnd, opened_overflow)) =
                    find_tray_uia_element_for_app(app, true, false)
                {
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
                    if let Ok(rect) = el.CurrentBoundingRectangle() {
                        if rect.right > rect.left
                            && rect.bottom > rect.top
                            && IsWindowVisible(host_hwnd).as_bool()
                        {
                            if opened_overflow {
                                std::thread::sleep(std::time::Duration::from_millis(30));
                            }
                            let cx = (rect.left + rect.right) / 2;
                            let cy = (rect.top + rect.bottom) / 2;
                            return send_mouse_click_at(cx, cy, false);
                        }
                    }
                }

                if let Some(hwnd) = find_main_window_for_pid(app.pid) {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                    return true;
                }
                false
            }
            TrayInvokeAction::NativeRightClick => {
                if let Some((el, host_hwnd, opened_overflow)) =
                    find_tray_uia_element_for_app(app, true, true)
                {
                    if let Ok(rect) = el.CurrentBoundingRectangle() {
                        if rect.right > rect.left
                            && rect.bottom > rect.top
                            && IsWindowVisible(host_hwnd).as_bool()
                        {
                            if opened_overflow {
                                std::thread::sleep(std::time::Duration::from_millis(60));
                            }
                            let cx = (rect.left + rect.right) / 2;
                            let cy = (rect.top + rect.bottom) / 2;
                            return send_mouse_click_at(cx, cy, true);
                        }
                    }
                    if el.SetFocus().is_ok() {
                        send_context_menu_key();
                        return true;
                    }
                }
                false
            }
        }
    }
}

pub fn invoke_tray_app(app: &SystemTrayApp, right_click: bool) -> bool {
    let action = if right_click {
        TrayInvokeAction::NativeRightClick
    } else {
        TrayInvokeAction::OpenOrFocus
    };
    invoke_tray_app_action(app, action)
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

        if let Ok(proc_h) = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
            false,
            app.pid,
        ) {
            if st.posted && WaitForSingleObject(proc_h, 400) == WAIT_OBJECT_0 {
                let _ = CloseHandle(proc_h);
                return true;
            }
            let mut buf = [0u16; 512];
            let mut len = buf.len() as u32;
            let live_ok = QueryFullProcessImageNameW(
                proc_h,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok();
            if !live_ok {
                let _ = CloseHandle(proc_h);
                return st.posted;
            }
            let live_exe = String::from_utf16_lossy(&buf[..len as usize]);
            if is_critical_system_exe(&live_exe) {
                let _ = CloseHandle(proc_h);
                return false;
            }
            let ok = TerminateProcess(proc_h, 0).is_ok();
            let _ = CloseHandle(proc_h);
            return ok || st.posted;
        }
        st.posted
    }
}

pub fn open_native_tray_overflow(anchor_x: i32, anchor_y: i32) -> bool {
    let _com = crate::ComGuard::apartment();
    unsafe {
        if let Ok(ui) = CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_ALL) {
            if invoke_show_hidden_icons_button(&ui) {
                return true;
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

    #[test]
    fn tray_notify_button_filters_taskbar_and_system_buttons() {
        assert!(is_tray_notify_button(
            "Tailscale",
            "NotifyItemIcon",
            "SystemTray.NormalButton"
        ));
        assert!(!is_tray_notify_button(
            "Mostrar iconos ocultos",
            "SystemTrayIcon",
            "SystemTray.NormalButton"
        ));
        assert!(!is_tray_notify_button(
            "Brave: 1 ventana",
            "Appid: Brave",
            "Taskbar.TaskListButtonAutomationPeer"
        ));
        assert!(!is_tray_notify_button(
            "Volumen 96%",
            "SystemTrayIcon",
            "SystemTray.OmniButtonRight"
        ));
        assert!(is_show_hidden_icons_button(
            "SystemTrayIcon",
            "SystemTray.NormalButton",
            "Show hidden icons"
        ));
    }

    #[test]
    fn tray_element_matches_app_by_uia_name_display_name_or_exe_stem() {
        let app = SystemTrayApp {
            id: "tray-1".into(),
            name: "Discord".into(),
            exe_path: r"C:\Users\jorge\AppData\Local\Discord\Discord.exe".into(),
            pid: 1234,
            uia_name: Some("Discord\nConnected".into()),
            is_overflow: true,
        };
        assert!(tray_element_matches_app("Discord\nConnected", &app));
        assert!(tray_element_matches_app("Discord - Voice", &app));
        assert!(!tray_element_matches_app("Steam", &app));
    }

    #[test]
    fn tray_element_matches_dynamic_tooltips_and_tokens() {
        let onedrive = SystemTrayApp {
            id: "tray-2".into(),
            name: "OneDrive - Personal".into(),
            exe_path: r"C:\Users\jorge\AppData\Local\Microsoft\OneDrive\OneDrive.exe".into(),
            pid: 2222,
            uia_name: None,
            is_overflow: true,
        };
        assert!(tray_element_matches_app("OneDrive - Actualizado", &onedrive));
        assert!(tray_element_matches_app("Microsoft OneDrive", &onedrive));

        let logi = SystemTrayApp {
            id: "tray-3".into(),
            name: "Logitech G HUB".into(),
            exe_path: r"C:\Program Files\LGHUB\lghub_system_tray.exe".into(),
            pid: 3333,
            uia_name: None,
            is_overflow: true,
        };
        assert!(tray_element_matches_app("LGHUB", &logi));
        assert!(!tray_element_matches_app("NVIDIA Settings", &logi));
    }
}
