use miniglass_core::{
    extract_aumid_from_exec_path, extract_clean_hicon, query_process_aumid, resolve_shortcut_lnk,
    ExtractedIconHandle, PinnedApp,
};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{BOOL, FILETIME, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, GetProcessTimes, OpenProcess,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    IsWindowEnabled, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VK_LWIN, VK_N,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, EnumChildWindows, EnumWindows, GetClassNameW,
    GetForegroundWindow, GetLastActivePopup, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, PostMessageW, SetForegroundWindow, ShowWindow, ShowWindowAsync,
    SwitchToThisWindow, ASFW_ANY, GWL_EXSTYLE, GW_OWNER, SW_MINIMIZE, SW_RESTORE, WM_CLOSE,
    WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

#[derive(Debug, Clone)]
pub struct RunningWindow {
    pub hwnd_raw: isize,
    pub title: String,
    pub exe_path: String,
    pub aumid: Option<String>,
    pub is_foreground: bool,
    pub is_minimized: bool,
    pub rect: [i32; 4],
}

type PidCacheKey = (u32, u64);

struct EnumWindowsState {
    list: Vec<RunningWindow>,
    seen_pids: HashSet<PidCacheKey>,
}

type PidProcessCache = Mutex<HashMap<PidCacheKey, (String, Option<String>)>>;

fn pid_process_cache() -> &'static PidProcessCache {
    static CACHE: OnceLock<PidProcessCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

unsafe fn query_pid_creation_time(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let ok = GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user).is_ok();
    let _ = windows::Win32::Foundation::CloseHandle(handle);
    if ok {
        Some((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
    } else {
        None
    }
}

unsafe fn cached_pid_exe_and_aumid(
    pid: u32,
    seen_pids: &mut HashSet<PidCacheKey>,
) -> (String, Option<String>) {
    if pid == 0 {
        return (String::new(), None);
    }
    let Some(creation_time) = query_pid_creation_time(pid) else {
        let exe = query_pid_exe(pid).unwrap_or_default();
        let aumid = query_process_aumid(pid);
        return (exe, aumid);
    };
    let key = (pid, creation_time);
    seen_pids.insert(key);
    if let Ok(guard) = pid_process_cache().lock() {
        if let Some(entry) = guard.get(&key) {
            return entry.clone();
        }
    }
    let exe = query_pid_exe(pid).unwrap_or_default();
    let aumid = query_process_aumid(pid);
    if let Ok(mut guard) = pid_process_cache().lock() {
        guard.insert(key, (exe.clone(), aumid.clone()));
    }
    (exe, aumid)
}

pub fn enumerate_running_windows() -> Vec<RunningWindow> {
    let fg = unsafe { GetForegroundWindow() };
    let mut state = EnumWindowsState {
        list: Vec::new(),
        seen_pids: HashSet::new(),
    };
    let ptr = &mut state as *mut EnumWindowsState as isize;
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(ptr));
    }
    for w in &mut state.list {
        w.is_foreground = w.hwnd_raw == fg.0 as isize;
    }
    if let Ok(mut guard) = pid_process_cache().lock() {
        guard.retain(|pid, _| state.seen_pids.contains(pid));
    }
    state.list
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenWindowRect {
    pub rect: [i32; 4],
    pub is_maximized: bool,
}

/// Returns visible screen bounding rectangles (`[left, top, right, bottom]` in px)
/// and maximized state for all currently visible, non-minimized desktop application windows.
pub fn enumerate_open_window_states() -> Vec<OpenWindowRect> {
    let mut rects = Vec::new();
    let ptr = &mut rects as *mut Vec<OpenWindowRect> as isize;
    unsafe {
        let _ = EnumWindows(Some(open_window_rect_enum_proc), LPARAM(ptr));
    }
    rects
}

/// Returns visible screen bounding rectangles (`[left, top, right, bottom]` in px)
/// for all currently visible, non-minimized desktop application windows.
pub fn enumerate_open_window_rects() -> Vec<[i32; 4]> {
    enumerate_open_window_states()
        .into_iter()
        .map(|w| w.rect)
        .collect()
}

unsafe extern "system" fn open_window_rect_enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let rects = &mut *(lparam.0 as *mut Vec<OpenWindowRect>);
    if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return BOOL(1);
    }

    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    if (ex & WS_EX_TOOLWINDOW.0) != 0 && (ex & WS_EX_APPWINDOW.0) == 0 {
        return BOOL(1);
    }

    let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
    if !owner.0.is_null() && (ex & WS_EX_APPWINDOW.0) == 0 {
        return BOOL(1);
    }

    let mut class_buf = [0u16; 128];
    let clen = GetClassNameW(hwnd, &mut class_buf).clamp(0, class_buf.len() as i32) as usize;
    let class_name = String::from_utf16_lossy(&class_buf[..clen]);
    if matches!(
        class_name.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
            | "ApplicationManager_ImmersiveShellWindow"
    ) || class_name.starts_with("MiniGlass")
    {
        return BOOL(1);
    }

    let mut cloaked = 0u32;
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut _,
        std::mem::size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0
    {
        return BOOL(1);
    }

    if GetWindowTextLengthW(hwnd) <= 0 {
        return BOOL(1);
    }

    let mut rect = RECT::default();
    let got_extended = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        &mut rect as *mut RECT as *mut _,
        std::mem::size_of::<RECT>() as u32,
    )
    .is_ok();
    if !got_extended && GetWindowRect(hwnd, &mut rect).is_err() {
        return BOOL(1);
    }
    if (rect.right - rect.left) <= 1 || (rect.bottom - rect.top) <= 1 {
        return BOOL(1);
    }

    rects.push(OpenWindowRect {
        rect: [rect.left, rect.top, rect.right, rect.bottom],
        is_maximized: IsZoomed(hwnd).as_bool(),
    });
    BOOL(1)
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let state = &mut *(lparam.0 as *mut EnumWindowsState);
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }

    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
    if (ex & WS_EX_TOOLWINDOW.0) != 0 && (ex & WS_EX_APPWINDOW.0) == 0 {
        return BOOL(1);
    }

    let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
    if !owner.0.is_null() && (ex & WS_EX_APPWINDOW.0) == 0 {
        return BOOL(1);
    }

    let mut class_buf = [0u16; 128];
    let clen = GetClassNameW(hwnd, &mut class_buf).clamp(0, class_buf.len() as i32) as usize;
    let class_name = String::from_utf16_lossy(&class_buf[..clen]);
    if matches!(
        class_name.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
    ) || class_name.starts_with("MiniGlass")
    {
        return BOOL(1);
    }

    let mut cloaked = 0u32;
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut _,
        std::mem::size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0
    {
        return BOOL(1);
    }

    let tlen = GetWindowTextLengthW(hwnd);
    if tlen <= 0 {
        return BOOL(1);
    }
    let mut tbuf = vec![0u16; (tlen + 1) as usize];
    let got = GetWindowTextW(hwnd, &mut tbuf).clamp(0, tbuf.len() as i32) as usize;
    let title = String::from_utf16_lossy(&tbuf[..got]);
    if title.trim().is_empty() {
        return BOOL(1);
    }

    let (exe_path, aumid) = query_hwnd_exe_and_aumid(hwnd, &mut state.seen_pids);
    let mut win_rect = RECT::default();
    let rect = if GetWindowRect(hwnd, &mut win_rect).is_ok() {
        [win_rect.left, win_rect.top, win_rect.right, win_rect.bottom]
    } else {
        [0; 4]
    };

    state.list.push(RunningWindow {
        hwnd_raw: hwnd.0 as isize,
        title,
        exe_path,
        aumid,
        is_foreground: false,
        is_minimized: IsIconic(hwnd).as_bool(),
        rect,
    });

    BOOL(1)
}

unsafe fn query_pid_exe(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf_len = 512usize;
    let result = loop {
        let mut buf = vec![0u16; buf_len];
        let mut size = buf.len() as u32;
        match QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut size,
        ) {
            Ok(()) => {
                let end = (size as usize).min(buf.len());
                break Some(String::from_utf16_lossy(&buf[..end]));
            }
            Err(err)
                if err.code()
                    == windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER.to_hresult()
                    && buf_len < 32_768 =>
            {
                buf_len = (buf_len * 2).min(32_768);
            }
            Err(_) => break None,
        }
    };
    let _ = windows::Win32::Foundation::CloseHandle(handle);
    result
}

unsafe fn find_hosted_uwp_child_pid(parent: HWND, host_pid: u32) -> Option<u32> {
    struct State {
        host_pid: u32,
        child_pid: Option<u32>,
    }
    unsafe extern "system" fn child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let st = &mut *(lparam.0 as *mut State);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 && pid != st.host_pid {
            st.child_pid = Some(pid);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut st = State {
        host_pid,
        child_pid: None,
    };
    let _ = EnumChildWindows(parent, Some(child_proc), LPARAM(&mut st as *mut State as isize));
    st.child_pid
}

unsafe fn query_hwnd_exe_and_aumid(
    hwnd: HWND,
    seen_pids: &mut HashSet<PidCacheKey>,
) -> (String, Option<String>) {
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return (String::new(), None);
    }
    let (exe, aumid) = cached_pid_exe_and_aumid(pid, seen_pids);
    if exe.to_ascii_lowercase().ends_with("applicationframehost.exe") {
        if let Some(child_pid) = find_hosted_uwp_child_pid(hwnd, pid) {
            let (child_exe, child_aumid) = cached_pid_exe_and_aumid(child_pid, seen_pids);
            let resolved_exe = if child_exe.is_empty() { exe } else { child_exe };
            return (resolved_exe, child_aumid);
        }
    }
    (exe, aumid)
}

pub type ExtractedIcon = ExtractedIconHandle;

pub fn app_matches_window(
    pinned: &miniglass_core::PinnedApp,
    window_exe: &str,
    window_aumid: Option<&str>,
) -> bool {
    if pinned.exec_path.is_empty() {
        return false;
    }
    if let (Some(pin_aumid), Some(win_aumid)) = (
        extract_aumid_from_exec_path(&pinned.exec_path),
        window_aumid,
    ) {
        if pin_aumid.eq_ignore_ascii_case(win_aumid) {
            return true;
        }
    }
    if window_exe.is_empty() {
        return false;
    }
    let p = pinned.exec_path.to_ascii_lowercase();
    let w = window_exe.to_ascii_lowercase();
    if let (Some(win_aumid), Some(pkg_family)) = (
        window_aumid,
        extract_windowsapps_package_prefix(&p),
    ) {
        if win_aumid
            .to_ascii_lowercase()
            .starts_with(&format!("{pkg_family}!"))
        {
            return true;
        }
    }
    if w.contains(&p) || p == w {
        return true;
    }
    if p.ends_with("wt.exe") && w.ends_with("windowsterminal.exe") {
        return true;
    }

    let w_file = std::path::Path::new(&w)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let p_file = std::path::Path::new(&p)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();

    if !p_file.is_empty()
        && p_file.ends_with(".exe")
        && p_file != "update.exe"
        && p_file != "cmd.exe"
        && p_file == w_file
    {
        return true;
    }

    // Handle Squirrel launchers like `Update.exe --processStart Discord.exe`
    let args_lower = pinned.args.to_ascii_lowercase();
    if let Some(idx) = args_lower.find("--processstart") {
        let rest = args_lower[idx + "--processstart".len()..].trim_start();
        let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
        let token = if let Some(stripped) = rest.strip_prefix('"') {
            stripped.split('"').next().unwrap_or_default()
        } else {
            rest.split_whitespace().next().unwrap_or_default()
        };
        let tok_file = std::path::Path::new(token)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(token);
        if !tok_file.is_empty() && tok_file == w_file {
            return true;
        }
    }

    false
}

fn extract_windowsapps_package_prefix(lower_path: &str) -> Option<String> {
    let marker = "\\windowsapps\\";
    let start = lower_path.find(marker)? + marker.len();
    let rest = &lower_path[start..];
    let folder = rest.split('\\').next()?;
    let (pkg_name, after_first_us) = folder.split_once('_')?;
    let publisher_id = after_first_us.rsplit('_').next()?;
    if pkg_name.is_empty() || publisher_id.is_empty() {
        return None;
    }
    Some(format!("{pkg_name}_{publisher_id}"))
}

pub fn extract_window_hicon(hwnd_raw: isize, exe_path: &str, icon_path: &str) -> Option<ExtractedIcon> {
    extract_clean_hicon(hwnd_raw, exe_path, icon_path, 64)
}

pub fn close_window(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

fn is_uac_prompt_metadata(exe_path: &str, class_name: &str, title: &str) -> bool {
    let exe_lower = exe_path.trim().to_ascii_lowercase();
    if exe_lower == "consent.exe" || exe_lower.ends_with("\\consent.exe") {
        return true;
    }
    if class_name.to_ascii_lowercase().contains("credential dialog") {
        return true;
    }
    let title_lower = title.trim().to_ascii_lowercase();
    matches!(
        title_lower.as_str(),
        "user account control"
            | "control de cuentas de usuario"
            | "benutzerkontensteuerung"
            | "contrôle de compte d'utilisateur"
            | "controle de conta de usuário"
            | "controllo dell'account utente"
    )
}

pub fn is_uac_prompt_window(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut _);
        if !IsWindow(hwnd).as_bool() {
            return false;
        }
        let mut class_buf = [0u16; 128];
        let clen = GetClassNameW(hwnd, &mut class_buf).clamp(0, class_buf.len() as i32) as usize;
        let class_name = String::from_utf16_lossy(&class_buf[..clen]);

        let tlen = GetWindowTextLengthW(hwnd);
        let title = if tlen > 0 {
            let mut tbuf = vec![0u16; (tlen + 1) as usize];
            let got = GetWindowTextW(hwnd, &mut tbuf).clamp(0, tbuf.len() as i32) as usize;
            String::from_utf16_lossy(&tbuf[..got])
        } else {
            String::new()
        };

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let exe = query_pid_exe(pid).unwrap_or_default();

        is_uac_prompt_metadata(&exe, &class_name, &title)
    }
}

pub fn focus_window_restore(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut _);
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let popup = GetLastActivePopup(hwnd);
        let target = if !popup.0.is_null()
            && popup != hwnd
            && IsWindowVisible(popup).as_bool()
            && IsWindowEnabled(popup).as_bool()
        {
            popup
        } else {
            hwnd
        };

        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let mut target_pid = 0u32;
        let target_tid = GetWindowThreadProcessId(target, Some(&mut target_pid));
        if target_pid != 0 {
            let _ = AllowSetForegroundWindow(target_pid);
        }

        if IsIconic(target).as_bool() {
            let _ = ShowWindowAsync(target, SW_RESTORE);
            let _ = ShowWindow(target, SW_RESTORE);
        }

        SwitchToThisWindow(target, true);

        if GetForegroundWindow() != target {
            let cur_tid = GetCurrentThreadId();
            let fg_hwnd = GetForegroundWindow();
            let fg_tid = if !fg_hwnd.0.is_null() {
                GetWindowThreadProcessId(fg_hwnd, None)
            } else {
                0
            };

            let attached_fg =
                fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
            let attached_target = target_tid != 0
                && target_tid != cur_tid
                && target_tid != fg_tid
                && AttachThreadInput(cur_tid, target_tid, true).as_bool();

            let _ = BringWindowToTop(target);
            let _ = SetForegroundWindow(target);

            if attached_target {
                let _ = AttachThreadInput(cur_tid, target_tid, false);
            }
            if attached_fg {
                let _ = AttachThreadInput(cur_tid, fg_tid, false);
            }
        }
    }
}

pub fn activate_or_toggle_window(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    if is_uac_prompt_window(hwnd_raw) {
        focus_window_restore(hwnd_raw);
        return;
    }
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut _);
        if !IsWindow(hwnd).as_bool() {
            return;
        }
        let fg = GetForegroundWindow();
        if fg == hwnd && !IsIconic(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
        } else {
            focus_window_restore(hwnd_raw);
        }
    }
}

/// Triggers Windows 11 Notification Center using an injected `Win+N` chord (`SendInput`).
/// Injected events carry `LLKHF_INJECTED` so MiniGlass's low-level Win key hook ignores them.
pub fn trigger_windows_notification_center() {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_LWIN,
                    dwFlags: KEYEVENTF_EXTENDEDKEY,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_N,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_N,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_LWIN,
                    dwFlags: KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        },
    ];
    unsafe {
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

pub(crate) fn quote_windows_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

pub fn launch_app(exec_path: &str, args: &str) {
    let exec_w: Vec<u16> = exec_path.encode_utf16().chain(std::iter::once(0)).collect();
    let args_w: Vec<u16> = args.encode_utf16().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    unsafe {
        if extract_aumid_from_exec_path(exec_path).is_some() {
            let explorer = miniglass_core::windows_exe("explorer.exe");
            let explorer_w: Vec<u16> = explorer
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let quoted_param = quote_windows_arg(exec_path);
            let param_w: Vec<u16> = quoted_param
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let _ = windows::Win32::UI::Shell::ShellExecuteW(
                None,
                PCWSTR(verb.as_ptr()),
                PCWSTR(explorer_w.as_ptr()),
                PCWSTR(param_w.as_ptr()),
                PCWSTR::null(),
                windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            );
            return;
        }
        let _ = windows::Win32::UI::Shell::ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(exec_w.as_ptr()),
            if args.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(args_w.as_ptr())
            },
            PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
    }
}

/// Formats file paths as safely quoted Windows command-line arguments.
pub fn format_dropped_file_args(base_args: &str, files: &[String]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let trimmed_base = base_args.trim();
    if !trimmed_base.is_empty() {
        parts.push(trimmed_base.to_string());
    }
    for file in files {
        let trimmed = file.trim();
        if trimmed.is_empty() {
            continue;
        }
        parts.push(quote_windows_arg(trimmed));
    }
    parts.join(" ")
}

/// Launches an app with dropped file paths as arguments (falling back to opening files via ShellExecuteW).
pub fn launch_app_with_files(exec_path: &str, base_args: &str, files: &[String]) {
    if files.is_empty() {
        return;
    }
    let trimmed_exec = exec_path.trim();
    if trimmed_exec.is_empty()
        || trimmed_exec.eq_ignore_ascii_case("miniglass://settings")
        || extract_aumid_from_exec_path(trimmed_exec).is_some()
        || trimmed_exec
            .to_ascii_lowercase()
            .ends_with("applicationframehost.exe")
    {
        open_files_with_shell(files);
        return;
    }
    let is_batch_script = Path::new(trimmed_exec)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("bat") || e.eq_ignore_ascii_case("cmd"));
    if is_batch_script {
        tracing::warn!(
            "Refusing to pass dropped file arguments to batch interpreter: {}",
            trimmed_exec
        );
        return;
    }
    let combined_args = format_dropped_file_args(base_args, files);
    launch_app(trimmed_exec, &combined_args);
}

pub fn open_files_with_shell(files: &[String]) {
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    for file in files {
        let trimmed = file.trim();
        if trimmed.is_empty() {
            continue;
        }
        let file_w: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let _ = windows::Win32::UI::Shell::ShellExecuteW(
                None,
                PCWSTR(verb.as_ptr()),
                PCWSTR(file_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            );
        }
    }
}

/// Resolves a dropped `.exe` or `.lnk` file into a `PinnedApp` descriptor.
pub fn resolve_dropped_app_to_pinned(path: &Path) -> Option<PinnedApp> {
    let ext = path.extension()?.to_str()?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();

    let (exec_path, args, icon_path) = if ext.eq_ignore_ascii_case("lnk") {
        if let Some(resolved) = resolve_shortcut_lnk(path) {
            let icon = if !resolved.icon_location_path.is_empty() {
                if resolved.icon_index != 0 {
                    format!("{},{}", resolved.icon_location_path, resolved.icon_index)
                } else {
                    resolved.icon_location_path
                }
            } else {
                String::new()
            };
            (resolved.target_path, resolved.args, icon)
        } else {
            (path.to_string_lossy().into_owned(), String::new(), String::new())
        }
    } else if ext.eq_ignore_ascii_case("exe") {
        (path.to_string_lossy().into_owned(), String::new(), String::new())
    } else {
        return None;
    };

    if exec_path.trim().is_empty() {
        return None;
    }

    let id = slug_for_app_name(&stem);
    Some(PinnedApp {
        id,
        name: stem,
        exec_path,
        args,
        icon_path,
    })
}

fn slug_for_app_name(name: &str) -> String {
    let base: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if base.is_empty() {
        "pinned-app".to_string()
    } else {
        base
    }
}

/// Returns all open windows matching a pinned dock app.
pub fn windows_for_pinned_app<'a>(
    pinned: &PinnedApp,
    running: &'a [RunningWindow],
) -> Vec<&'a RunningWindow> {
    running
        .iter()
        .filter(|w| app_matches_window(pinned, &w.exe_path, w.aumid.as_deref()))
        .collect()
}

/// Returns all open windows belonging to the same app as `target` (always including `target` if present).
pub fn windows_for_running_window<'a>(
    target_hwnd: isize,
    target_exe: &str,
    target_aumid: Option<&str>,
    running: &'a [RunningWindow],
) -> Vec<&'a RunningWindow> {
    let mut matches: Vec<&'a RunningWindow> = running
        .iter()
        .filter(|w| {
            if w.hwnd_raw == target_hwnd {
                return true;
            }
            if let (Some(a), Some(b)) = (target_aumid, w.aumid.as_deref()) {
                return a.eq_ignore_ascii_case(b);
            }
            !target_exe.is_empty() && w.exe_path.eq_ignore_ascii_case(target_exe)
        })
        .collect();
    if matches.is_empty() {
        if let Some(exact) = running.iter().find(|w| w.hwnd_raw == target_hwnd) {
            matches.push(exact);
        }
    }
    matches
}

/// Parses a progress percentage from a window title (e.g. `"42% - Copying"`, `"Build (78%)"`, `"65% complete"`)
/// into a normalized `0.0..=1.0` ratio.
pub fn extract_title_progress(title: &str) -> Option<f32> {
    let bytes = title.as_bytes();
    for (pct_idx, &b) in bytes.iter().enumerate() {
        if b != b'%' {
            continue;
        }
        // Check trailing boundary after `%`
        if let Some(after) = title[pct_idx + 1..].chars().next() {
            if after.is_alphanumeric() {
                continue;
            }
        }
        // Walk backwards over digits and at most one decimal dot
        let mut start = pct_idx;
        let mut dot_count = 0usize;
        let mut digit_count = 0usize;
        while start > 0 {
            let prev = bytes[start - 1];
            if prev.is_ascii_digit() {
                digit_count += 1;
                start -= 1;
            } else if prev == b'.' && dot_count == 0 && digit_count > 0 {
                dot_count += 1;
                start -= 1;
            } else {
                break;
            }
        }
        if digit_count == 0 {
            continue;
        }
        // Reject leading dot without integer digits (e.g. `.5%`)
        if bytes[start] == b'.' {
            continue;
        }
        // Check leading boundary before the number (reject alphanumeric, `-`, `+`)
        if start > 0 {
            if let Some(before) = title[..start].chars().next_back() {
                if before.is_alphanumeric() || before == '-' || before == '+' {
                    continue;
                }
            }
        }
        if let Ok(val) = title[start..pct_idx].parse::<f32>() {
            if (0.0..=100.0).contains(&val) {
                return Some((val / 100.0).clamp(0.0, 1.0));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniglass_core::PinnedApp;

    #[test]
    fn app_matches_window_supports_paths_basenames_terminal_squirrel_and_store_aumid() {
        let explorer = PinnedApp {
            id: "explorer".into(),
            name: "File Explorer".into(),
            exec_path: "explorer.exe".into(),
            args: String::new(),
            icon_path: String::new(),
        };
        assert!(app_matches_window(
            &explorer,
            r"C:\Windows\explorer.exe",
            None
        ));

        let terminal = PinnedApp {
            id: "wt".into(),
            name: "Terminal".into(),
            exec_path: "wt.exe".into(),
            args: String::new(),
            icon_path: String::new(),
        };
        assert!(app_matches_window(
            &terminal,
            r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.0\WindowsTerminal.exe",
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")
        ));

        let discord = PinnedApp {
            id: "discord".into(),
            name: "Discord".into(),
            exec_path: r"C:\Users\u\AppData\Local\Discord\Update.exe".into(),
            args: "--processStart Discord.exe".into(),
            icon_path: String::new(),
        };
        assert!(app_matches_window(
            &discord,
            r"C:\Users\u\AppData\Local\Discord\app-1.0\Discord.exe",
            None
        ));
        assert!(!app_matches_window(
            &discord,
            r"C:\Users\u\AppData\Local\Slack\Update.exe",
            None
        ));

        let whatsapp = PinnedApp {
            id: "whatsapp".into(),
            name: "WhatsApp".into(),
            exec_path: r"shell:AppsFolder\5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App".into(),
            args: String::new(),
            icon_path: String::new(),
        };
        assert!(app_matches_window(
            &whatsapp,
            r"C:\Program Files\WindowsApps\5319275A.WhatsAppDesktop_2.25.0_x64__cv1g1gvanyjgm\WhatsApp.Root.exe",
            Some("5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App")
        ));
        assert!(!app_matches_window(
            &whatsapp,
            r"C:\Windows\System32\notepad.exe",
            None
        ));
    }

    #[test]
    fn detects_uac_prompt_by_exe_class_or_localized_title() {
        assert!(is_uac_prompt_metadata(
            r"C:\Windows\System32\consent.exe",
            "Credential Dialog Xaml Host",
            "User Account Control"
        ));
        assert!(is_uac_prompt_metadata(
            "",
            "Credential Dialog Xaml Host",
            ""
        ));
        assert!(is_uac_prompt_metadata(
            "",
            "SomeClass",
            "Control de cuentas de usuario"
        ));
        assert!(is_uac_prompt_metadata(
            "",
            "SomeClass",
            "User Account Control"
        ));
        assert!(!is_uac_prompt_metadata(
            r"C:\Windows\System32\notepad.exe",
            "Notepad",
            "Untitled - Notepad"
        ));
        assert!(!is_uac_prompt_metadata(
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            "Chrome_WidgetWin_1",
            "New Tab"
        ));
    }

    #[test]
    fn format_dropped_file_args_escapes_trailing_backslashes_quotes_and_spaces() {
        let files = vec![
            r"C:\".to_string(),
            r"D:\folder\".to_string(),
            r#"C:\dir with spaces\file "name".txt"#.to_string(),
            r#"C:\edge\"case\"#.to_string(),
        ];
        assert_eq!(
            format_dropped_file_args("--open", &files),
            r#"--open "C:\\" "D:\folder\\" "C:\dir with spaces\file \"name\".txt" "C:\edge\\\"case\\""#
        );
    }
}
