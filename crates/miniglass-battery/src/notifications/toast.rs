use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIIF_WARNING, NIM_ADD,
    NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    LoadIconW, RegisterClassExW, SetTimer, TranslateMessage, IDI_INFORMATION, IDI_WARNING, MSG,
    WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};

const TOAST_TIMER_ID: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastSeverity {
    Info,
    Critical,
}

static NEXT_TOAST_ID: AtomicU32 = AtomicU32::new(100);
static TOAST_CLASS_ATOM: OnceLock<Result<u16, u32>> = OnceLock::new();

unsafe extern "system" fn toast_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

fn ensure_toast_window_class() -> Result<u16, u32> {
    *TOAST_CLASS_ATOM.get_or_init(|| unsafe {
        let hinstance = GetModuleHandleW(None).map_err(|e| e.code().0 as u32)?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(toast_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: w!("MiniGlassBatteryToastHelper"),
            ..Default::default()
        };
        let atom = RegisterClassExW(&wc);
        if atom == 0 {
            Err(GetLastError().0)
        } else {
            Ok(atom)
        }
    })
}

pub fn copy_wide_truncated(dst: &mut [u16], text: &str) {
    dst.fill(0);
    if dst.is_empty() {
        return;
    }
    let max_units = dst.len() - 1;
    let mut wide: Vec<u16> = OsStr::new(text).encode_wide().take(max_units).collect();
    if wide.len() == max_units {
        if let Some(&last) = wide.last() {
            if (0xD800..=0xDBFF).contains(&last) {
                wide.pop();
            }
        }
    }
    let n = wide.len();
    dst[..n].copy_from_slice(&wide);
    dst[n] = 0;
}

pub fn show_toast_with_hold(
    title: &str,
    message: &str,
    hold_duration: Duration,
    severity: ToastSeverity,
) -> Result<(), u32> {
    let _atom = ensure_toast_window_class()?;
    let is_critical = severity == ToastSeverity::Critical;

    unsafe {
        let hinstance = GetModuleHandleW(None).map_err(|e| e.code().0 as u32)?;
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("MiniGlassBatteryToastHelper"),
            w!("MiniGlass Notification"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        )
        .map_err(|_| GetLastError().0)?;

        if hwnd.0.is_null() {
            return Err(GetLastError().0);
        }

        let icon = LoadIconW(hinstance, PCWSTR(std::ptr::without_provenance(1)))
            .or_else(|_| {
                LoadIconW(
                    None,
                    if is_critical {
                        IDI_WARNING
                    } else {
                        IDI_INFORMATION
                    },
                )
            })
            .unwrap_or_default();

        let uid = NEXT_TOAST_ID.fetch_add(1, Ordering::Relaxed);
        let base_flag = if is_critical { NIIF_WARNING } else { NIIF_INFO };

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: uid,
            uFlags: NIF_ICON | NIF_TIP | NIF_INFO,
            hIcon: icon,
            dwInfoFlags: base_flag | NIIF_NOSOUND,
            ..Default::default()
        };

        copy_wide_truncated(&mut nid.szTip, "MiniGlass");
        copy_wide_truncated(&mut nid.szInfoTitle, title);
        copy_wide_truncated(&mut nid.szInfo, message);

        let added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        if !added {
            let err = GetLastError().0;
            let _ = DestroyWindow(hwnd);
            return Err(if err == 0 { 1 } else { err });
        }

        let hold_ms = hold_duration.as_millis().clamp(1, u32::MAX as u128) as u32;
        let timer_id = SetTimer(hwnd, TOAST_TIMER_ID, hold_ms, None);
        if timer_id != 0 {
            let mut msg = MSG::default();
            loop {
                let status = GetMessageW(&mut msg, hwnd, 0, 0).0;
                if status <= 0 {
                    break;
                }
                if msg.message == WM_TIMER && msg.wParam.0 == TOAST_TIMER_ID {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = KillTimer(hwnd, TOAST_TIMER_ID);
        }

        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let _ = DestroyWindow(hwnd);
        Ok(())
    }
}

pub fn show_toast(title: &str, message: &str, severity: ToastSeverity) {
    let title = title.to_string();
    let message = message.to_string();

    std::thread::spawn(move || {
        let _ = show_toast_with_hold(&title, &message, Duration::from_secs(7), severity);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

    #[test]
    fn test_copy_wide_truncated_guarantees_null_termination_and_valid_utf16() {
        let mut buf = [0xFFFFu16; 64];
        let long_title = format!("Alert {}", "A".repeat(100));
        copy_wide_truncated(&mut buf, &long_title);
        assert_eq!(buf[63], 0);
        let nul_pos = buf.iter().position(|&c| c == 0).unwrap();
        assert!(nul_pos <= 63);
        assert!(String::from_utf16(&buf[..nul_pos]).is_ok());

        let mut small = [0xFFFFu16; 4];
        copy_wide_truncated(&mut small, "AB🔋C");
        assert_eq!(small[3], 0);
        let nul = small.iter().position(|&c| c == 0).unwrap();
        let decoded = String::from_utf16(&small[..nul]).expect("Must not split surrogate pair");
        assert_eq!(decoded, "AB");
    }

    #[test]
    fn test_show_toast_with_hold_creates_valid_window() {
        let has_tray = unsafe {
            FindWindowW(w!("Shell_TrayWnd"), None)
                .map(|h| !h.0.is_null())
                .unwrap_or(false)
        };

        let res = show_toast_with_hold(
            "MiniGlass Test",
            "Toast helper window verification",
            Duration::from_millis(50),
            ToastSeverity::Info,
        );

        if has_tray {
            assert_eq!(res, Ok(()));
        } else {
            assert_ne!(res, Err(203));
        }
    }
}
