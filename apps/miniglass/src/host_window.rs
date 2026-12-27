use anyhow::Result;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_NOREPEAT, MOD_WIN, VK_DOWN,
    VK_LEFT, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetWindowLongPtrW, PostMessageW, PostQuitMessage,
    RegisterClassExW, SetWindowLongPtrW, CREATESTRUCTW, EVENT_OBJECT_LOCATIONCHANGE,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MOVESIZEEND,
    EVENT_SYSTEM_MOVESIZESTART, GWLP_USERDATA, OBJID_WINDOW, SPI_SETDESKWALLPAPER, SPI_SETWORKAREA,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CLIPBOARDUPDATE, WM_CONTEXTMENU,
    WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONDBLCLK,
    WM_LBUTTONUP, WM_NCCREATE, WM_NULL, WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_THEMECHANGED, WNDCLASSEXW,
};

use miniglass_core::{remove_all_reserved_appbars, restore_native_taskbar, MiniGlassConfig};

use crate::tiling_overlay::TilingDirection;
use crate::tray::{WM_OPEN_SETTINGS, WM_TRAY_CALLBACK};

const HSHELL_FLASH: usize = 0x8006;
const HOTKEY_TILE_LEFT: i32 = 9101;
const HOTKEY_TILE_RIGHT: i32 = 9102;
const HOTKEY_TILE_UP: i32 = 9103;
const HOTKEY_TILE_DOWN: i32 = 9104;

const PBT_APMSUSPEND: usize = 0x0004;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

#[derive(Debug, Clone, Copy)]
pub(crate) enum HostEvent {
    TrayClick(u32),
    OpenSettings,
    DisplayChanged,
    WorkAreaChanged,
    WallpaperChanged,
    TaskbarCreated,
    ClipboardUpdated,
    WindowFlashing(isize),
    ThemeSettingChanged,
    PowerStatusChanged,
    PowerSuspend,
    TilingArrow(TilingDirection),
}

pub(crate) struct HostState {
    pub tx: mpsc::Sender<HostEvent>,
    pub wm_taskbar_created: u32,
    pub wm_shell_hook: u32,
    pub cfg_path: PathBuf,
    pub shutdown_cfg: Arc<Mutex<MiniGlassConfig>>,
}

pub(crate) static WIN_GEOMETRY_DIRTY: AtomicBool = AtomicBool::new(false);
pub(crate) static WINDOW_MOVESIZE_ACTIVE: AtomicBool = AtomicBool::new(false);
static WIN_EVENT_WAKE_HWND: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    if event == EVENT_SYSTEM_MOVESIZESTART {
        WINDOW_MOVESIZE_ACTIVE.store(true, Ordering::Release);
        let hwnd_raw = WIN_EVENT_WAKE_HWND.load(Ordering::Acquire);
        if hwnd_raw != 0 {
            let _ = PostMessageW(
                HWND(hwnd_raw as *mut std::ffi::c_void),
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
        }
        return;
    }
    if event == EVENT_SYSTEM_MOVESIZEEND {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        let hwnd_raw = WIN_EVENT_WAKE_HWND.load(Ordering::Acquire);
        if hwnd_raw != 0 {
            let _ = PostMessageW(
                HWND(hwnd_raw as *mut std::ffi::c_void),
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
        }
        return;
    }
    if event == EVENT_OBJECT_LOCATIONCHANGE && (id_object != OBJID_WINDOW.0 || id_child != 0) {
        return;
    }
    WIN_GEOMETRY_DIRTY.store(true, Ordering::Release);
}

pub(crate) struct WinEventHookGuard {
    system_hook: HWINEVENTHOOK,
    location_hook: HWINEVENTHOOK,
}

impl WinEventHookGuard {
    pub(crate) fn install() -> Self {
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let system_hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_MINIMIZEEND,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            )
        };
        let location_hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(win_event_proc),
                0,
                0,
                flags,
            )
        };
        Self {
            system_hook,
            location_hook,
        }
    }

    pub(crate) fn set_wake_hwnd(&self, hwnd_raw: isize) {
        WIN_EVENT_WAKE_HWND.store(hwnd_raw, Ordering::Release);
    }
}

impl Drop for WinEventHookGuard {
    fn drop(&mut self) {
        WIN_EVENT_WAKE_HWND.store(0, Ordering::Release);
        WINDOW_MOVESIZE_ACTIVE.store(false, Ordering::Release);
        unsafe {
            if !self.system_hook.0.is_null() {
                let _ = UnhookWinEvent(self.system_hook);
            }
            if !self.location_hook.0.is_null() {
                let _ = UnhookWinEvent(self.location_hook);
            }
        }
    }
}

pub(crate) fn create_hidden_host_window(
    tx: mpsc::Sender<HostEvent>,
    wm_taskbar_created: u32,
    wm_shell_hook: u32,
    cfg_path: PathBuf,
    shutdown_cfg: Arc<Mutex<MiniGlassConfig>>,
) -> Result<(HWND, Box<HostState>)> {
    let mut state = Box::new(HostState {
        tx,
        wm_taskbar_created,
        wm_shell_hook,
        cfg_path,
        shutdown_cfg,
    });
    let state_ptr = &mut *state as *mut HostState as isize;
    unsafe {
        let hinst = GetModuleHandleW(None)?;
        let cls = w!("MiniGlassHostWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: cls,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            Default::default(),
            cls,
            w!("MiniGlassHost"),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            Some(state_ptr as *const _),
        )?;
        Ok((hwnd, state))
    }
}

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
    if !ptr.is_null() {
        let st = &*ptr;
        if st.wm_taskbar_created != 0 && msg == st.wm_taskbar_created {
            let _ = st.tx.send(HostEvent::TaskbarCreated);
            return LRESULT(0);
        }
        if st.wm_shell_hook != 0 && msg == st.wm_shell_hook {
            if wparam.0 == HSHELL_FLASH {
                let _ = st.tx.send(HostEvent::WindowFlashing(lparam.0));
            }
            return LRESULT(0);
        }
        if msg == WM_CLIPBOARDUPDATE {
            let _ = st.tx.send(HostEvent::ClipboardUpdated);
            return LRESULT(0);
        }
        if msg == WM_POWERBROADCAST {
            let _ = st.tx.send(HostEvent::PowerStatusChanged);
            if wparam.0 == PBT_APMSUSPEND {
                let _ = st.tx.send(HostEvent::PowerSuspend);
            } else if matches!(wparam.0, PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC) {
                let _ = st.tx.send(HostEvent::DisplayChanged);
            }
        }
        if msg == WM_HOTKEY {
            let dir = match wparam.0 as i32 {
                HOTKEY_TILE_LEFT => Some(TilingDirection::Left),
                HOTKEY_TILE_RIGHT => Some(TilingDirection::Right),
                HOTKEY_TILE_UP => Some(TilingDirection::Up),
                HOTKEY_TILE_DOWN => Some(TilingDirection::Down),
                _ => None,
            };
            if let Some(dir) = dir {
                let _ = st.tx.send(HostEvent::TilingArrow(dir));
                return LRESULT(0);
            }
        }
        if msg == WM_OPEN_SETTINGS {
            let _ = st.tx.send(HostEvent::OpenSettings);
            return LRESULT(0);
        }
        if msg == WM_DISPLAYCHANGE || msg == WM_DPICHANGED {
            let _ = st.tx.send(HostEvent::DisplayChanged);
        }
        if msg == WM_SETTINGCHANGE && wparam.0 == SPI_SETWORKAREA.0 as usize {
            let _ = st.tx.send(HostEvent::WorkAreaChanged);
        }
        if (msg == WM_SETTINGCHANGE && wparam.0 == SPI_SETDESKWALLPAPER.0 as usize)
            || msg == WM_THEMECHANGED
        {
            let _ = st.tx.send(HostEvent::WallpaperChanged);
        }
        if msg == WM_SETTINGCHANGE || msg == WM_THEMECHANGED {
            let _ = st.tx.send(HostEvent::ThemeSettingChanged);
        }
        if msg == WM_TRAY_CALLBACK {
            let event = (lparam.0 & 0xFFFF) as u32;
            if matches!(
                event,
                WM_RBUTTONUP | WM_LBUTTONUP | WM_CONTEXTMENU | WM_LBUTTONDBLCLK
            ) {
                let _ = st.tx.send(HostEvent::TrayClick(event));
            }
            return LRESULT(0);
        }
    }

    if msg == WM_QUERYENDSESSION {
        return LRESULT(1);
    }
    if msg == WM_ENDSESSION {
        if wparam.0 != 0 {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HostState;
            if let Some(st) = ptr.as_ref() {
                if let Ok(guard) = st.shutdown_cfg.try_lock() {
                    let _ = guard.save(&st.cfg_path);
                }
            }
            remove_all_reserved_appbars();
            restore_native_taskbar();
        }
        return LRESULT(0);
    }
    if msg == WM_DESTROY {
        PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub(crate) fn sync_tiling_hotkeys(host_hwnd: HWND, enabled: bool, registered: &mut bool) {
    if host_hwnd.0.is_null() || enabled == *registered {
        return;
    }
    let bindings = [
        (HOTKEY_TILE_LEFT, VK_LEFT.0 as u32),
        (HOTKEY_TILE_RIGHT, VK_RIGHT.0 as u32),
        (HOTKEY_TILE_UP, VK_UP.0 as u32),
        (HOTKEY_TILE_DOWN, VK_DOWN.0 as u32),
    ];
    if enabled {
        let mods = HOT_KEY_MODIFIERS(MOD_WIN.0 | MOD_ALT.0 | MOD_NOREPEAT.0);
        for (id, vk) in bindings {
            unsafe {
                if let Err(err) = RegisterHotKey(host_hwnd, id, mods, vk) {
                    tracing::debug!("Could not register tiling hotkey id={id} vk={vk}: {err}");
                }
            }
        }
        *registered = true;
    } else {
        for (id, _) in bindings {
            unsafe {
                let _ = UnregisterHotKey(host_hwnd, id);
            }
        }
        *registered = false;
    }
}
