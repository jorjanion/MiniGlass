use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use miniglass_core::config::ContextMenuScope;
use miniglass_core::i18n::{tr, truncate_chars, Language};
use miniglass_core::{MiniGlassConfig, ThemeId, WidgetKind};
use miniglass_render::{
    show_glass_context_menu, GlassMenuTheme, MenuIcon, MenuItem, RenderDevice,
};
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, GetCurrentThreadId, SetEvent, WaitForMultipleObjects,
    INFINITE,
};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Children};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_KEYUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT, VIRTUAL_KEY,
    VK_CONTROL, VK_F2, VK_F5, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    DragQueryFileW, FOLDERID_Desktop, FOLDERID_PublicDesktop, Folder2, IShellFolderViewDual,
    IShellWindows, IWebBrowserApp, SHChangeNotify, SHFileOperationW, SHGetKnownFolderPath,
    ShellExecuteExW, ShellExecuteW, ShellWindows, DROPFILES, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FOF_SILENT, FO_COPY, FO_DELETE, FO_MOVE, HDROP, KF_FLAG_DEFAULT, SEE_MASK_INVOKEIDLIST,
    SHCNE_CREATE, SHCNE_MKDIR, SHCNF_PATHW, SHELLEXECUTEINFOW, SHFILEOPSTRUCTW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, EnumWindows, FindWindowExW, FindWindowW, GetAncestor, GetClassNameW,
    GetMessageW, GetParent, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, IsZoomed, PeekMessageW, PostMessageW,
    PostThreadMessageW, SetCursorPos, SetForegroundWindow, SetWindowPos, SetWindowsHookExW,
    ShowWindow, UnhookWindowsHookEx, WindowFromPoint, GA_ROOT, GWL_EXSTYLE, HWND_NOTOPMOST,
    HWND_TOPMOST, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNORMAL, WH_MOUSE_LL, WM_CLOSE, WM_COMMAND,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_NULL, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WS_EX_TOPMOST,
};
use windows_core::VARIANT;

const LLMHF_INJECTED: u32 = 0x0000_0001;
const CF_UNICODETEXT_ID: u32 = 13;
const CF_HDROP_ID: u32 = 15;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextMenuTrigger {
    pub anchor_px: [i32; 2],
    pub target_hwnd: isize,
    pub root_hwnd: isize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopMenuOutcome {
    None,
    HandledLocally,
    NextWallpaper,
    PrevWallpaper,
    ExcludeCurrentWallpaper,
    ToggleWidgetEdit,
    AddWidget(WidgetKind),
    PreviewScreensaver,
    SetTheme(ThemeId),
    OpenSettings,
    OpenColorPicker,
    ToggleFocusMode,
}

#[derive(Debug, Clone)]
enum ContextTarget {
    DesktopEmpty,
    DesktopItem {
        path: PathBuf,
        root_hwnd: HWND,
    },
    ExplorerItems {
        paths: Vec<PathBuf>,
        root_hwnd: HWND,
    },
    ExplorerBackground {
        folder: PathBuf,
        root_hwnd: HWND,
    },
    AppWindow {
        root_hwnd: HWND,
        title: String,
    },
}

static HOOK_ENABLED: AtomicBool = AtomicBool::new(false);
static HOOK_SCOPE: AtomicU8 = AtomicU8::new(1);
static CURRENT_PID: AtomicU32 = AtomicU32::new(0);
static CAPTURED_DOWN: AtomicBool = AtomicBool::new(false);
static CAPTURED_AT_MS: AtomicU64 = AtomicU64::new(0);
static CAPTURED_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static CAPTURED_ROOT_HWND: AtomicIsize = AtomicIsize::new(0);
static HOST_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static CACHE_WAKE_HANDLE: AtomicIsize = AtomicIsize::new(0);
static TRIGGER_TX: LazyLock<Mutex<Option<mpsc::Sender<ContextMenuTrigger>>>> =
    LazyLock::new(|| Mutex::new(None));
static DESKTOP_ICON_RECTS: LazyLock<Mutex<Vec<RECT>>> = LazyLock::new(|| Mutex::new(Vec::new()));
static BOOT_INSTANT: LazyLock<Instant> = LazyLock::new(Instant::now);

fn scope_to_u8(scope: ContextMenuScope) -> u8 {
    match scope {
        ContextMenuScope::DesktopOnly => 0,
        ContextMenuScope::DesktopAndExplorer => 1,
        ContextMenuScope::SystemWide => 2,
    }
}

fn scope_from_u8(val: u8) -> ContextMenuScope {
    match val {
        0 => ContextMenuScope::DesktopOnly,
        1 => ContextMenuScope::DesktopAndExplorer,
        _ => ContextMenuScope::SystemWide,
    }
}

pub struct DesktopContextHookGuard {
    hook_tid: u32,
    hook_thread: Option<std::thread::JoinHandle<()>>,
    worker_stop: std::sync::Arc<AtomicBool>,
    worker_thread: Option<std::thread::JoinHandle<()>>,
}

impl DesktopContextHookGuard {
    pub fn install(
        enabled: bool,
        scope: ContextMenuScope,
        host_hwnd: HWND,
        tx: mpsc::Sender<ContextMenuTrigger>,
    ) -> anyhow::Result<Self> {
        let _ = *BOOT_INSTANT;
        let wake_event = unsafe { CreateEventW(None, false, false, None)? };

        CURRENT_PID.store(unsafe { GetCurrentProcessId() }, Ordering::Release);
        if let Ok(mut guard) = TRIGGER_TX.lock() {
            *guard = Some(tx);
        }
        HOST_HWND_RAW.store(host_hwnd.0 as isize, Ordering::Release);
        HOOK_SCOPE.store(scope_to_u8(scope), Ordering::Release);
        HOOK_ENABLED.store(enabled, Ordering::Release);
        CAPTURED_DOWN.store(false, Ordering::Release);

        let (ready_tx, ready_rx) = mpsc::sync_channel::<anyhow::Result<u32>>(1);
        let hook_thread = match std::thread::Builder::new()
            .name("miniglass-mouse-hook".into())
            .spawn(move || unsafe {
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);

                let hook = match SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), None, 0) {
                    Ok(h) => h,
                    Err(err) => {
                        let _ = ready_tx.send(Err(err.into()));
                        return;
                    }
                };

                let tid = GetCurrentThreadId();
                if ready_tx.send(Ok(tid)).is_err() {
                    let _ = UnhookWindowsHookEx(hook);
                    return;
                }

                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
                let _ = UnhookWindowsHookEx(hook);
            }) {
            Ok(handle) => handle,
            Err(err) => {
                HOOK_ENABLED.store(false, Ordering::SeqCst);
                unsafe {
                    let _ = CloseHandle(wake_event);
                }
                if let Ok(mut guard) = TRIGGER_TX.try_lock() {
                    *guard = None;
                }
                return Err(err.into());
            }
        };

        let hook_tid = match ready_rx.recv() {
            Ok(Ok(tid)) => tid,
            Ok(Err(err)) => {
                HOOK_ENABLED.store(false, Ordering::SeqCst);
                let _ = hook_thread.join();
                unsafe {
                    let _ = CloseHandle(wake_event);
                }
                if let Ok(mut guard) = TRIGGER_TX.try_lock() {
                    *guard = None;
                }
                return Err(err);
            }
            Err(err) => {
                HOOK_ENABLED.store(false, Ordering::SeqCst);
                let _ = hook_thread.join();
                unsafe {
                    let _ = CloseHandle(wake_event);
                }
                if let Ok(mut guard) = TRIGGER_TX.try_lock() {
                    *guard = None;
                }
                return Err(anyhow::anyhow!(
                    "mouse hook thread exited before signaling readiness: {err}"
                ));
            }
        };

        CACHE_WAKE_HANDLE.store(wake_event.0 as isize, Ordering::Release);

        let worker_stop = std::sync::Arc::new(AtomicBool::new(false));
        let stop_flag = worker_stop.clone();
        let wake_raw = wake_event.0 as isize;
        let worker_thread = std::thread::Builder::new()
            .name("miniglass-desktop-icons".into())
            .spawn(move || desktop_icon_cache_worker(stop_flag, wake_raw))
            .ok();

        if let Some(wake) = current_wake_event() {
            unsafe {
                let _ = SetEvent(wake);
            }
        }

        Ok(Self {
            hook_tid,
            hook_thread: Some(hook_thread),
            worker_stop,
            worker_thread,
        })
    }

    pub fn set_enabled(&self, enabled: bool) {
        let prev = HOOK_ENABLED.swap(enabled, Ordering::AcqRel);
        if !enabled {
            CAPTURED_DOWN.store(false, Ordering::Release);
        } else if !prev {
            if let Some(wake) = current_wake_event() {
                unsafe {
                    let _ = SetEvent(wake);
                }
            }
        }
    }

    pub fn set_scope(&self, scope: ContextMenuScope) {
        HOOK_SCOPE.store(scope_to_u8(scope), Ordering::Release);
    }
}

impl Drop for DesktopContextHookGuard {
    fn drop(&mut self) {
        HOOK_ENABLED.store(false, Ordering::SeqCst);
        CAPTURED_DOWN.store(false, Ordering::SeqCst);
        if self.hook_tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.hook_tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.hook_thread.take() {
            if std::thread::current().id() != handle.thread().id() {
                let _ = handle.join();
            }
        }
        self.worker_stop.store(true, Ordering::Release);
        let raw_wake = CACHE_WAKE_HANDLE.swap(0, Ordering::AcqRel);
        if raw_wake != 0 {
            unsafe {
                let _ = SetEvent(HANDLE(raw_wake as *mut _));
            }
        }
        if let Some(handle) = self.worker_thread.take() {
            let _ = handle.join();
        }
        if raw_wake != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(raw_wake as *mut _));
            }
        }
        if let Ok(mut guard) = TRIGGER_TX.try_lock() {
            *guard = None;
        }
    }
}

fn current_wake_event() -> Option<HANDLE> {
    let raw = CACHE_WAKE_HANDLE.load(Ordering::Acquire);
    (raw != 0).then_some(HANDLE(raw as *mut _))
}

fn now_ms() -> u64 {
    BOOT_INSTANT.elapsed().as_millis() as u64
}

fn class_name_of(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 96];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn window_title_of(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 128];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn is_desktop_window(hwnd: HWND) -> (bool, bool) {
    let cls = class_name_of(hwnd);
    if cls == "SysListView32" {
        let parent = unsafe { GetParent(hwnd).unwrap_or_default() };
        let parent_cls = class_name_of(parent);
        if parent_cls == "SHELLDLL_DefView" {
            return (true, true);
        }
    } else if cls == "SHELLDLL_DefView" || cls == "WorkerW" || cls == "Progman" {
        return (true, false);
    }
    (false, false)
}

fn is_explorer_class(cls: &str) -> bool {
    cls == "CabinetWClass" || cls == "ExploreWClass"
}

fn is_excluded_shell_class(cls: &str) -> bool {
    matches!(
        cls,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "Windows.UI.Core.CoreWindow"
            | "Xaml_WindowedPopupClass"
            | "#32768"
            | "TaskListThumbnailWnd"
            | "MultitaskingViewFrame"
            | "Shell_InputSwitchTopLevelWindow"
            | "ForegroundStaging"
    )
}

pub fn should_intercept_for_scope(
    scope: ContextMenuScope,
    is_desktop: bool,
    is_explorer: bool,
    is_own_process: bool,
    is_excluded_shell: bool,
) -> bool {
    if is_own_process || is_excluded_shell {
        return false;
    }
    match scope {
        ContextMenuScope::DesktopOnly => is_desktop,
        ContextMenuScope::DesktopAndExplorer => is_desktop || is_explorer,
        ContextMenuScope::SystemWide => true,
    }
}

pub fn point_in_any_icon_rect(rects: &[RECT], pt: POINT) -> bool {
    rects
        .iter()
        .any(|r| pt.x >= r.left && pt.x <= r.right && pt.y >= r.top && pt.y <= r.bottom)
}

fn modifier_blocks_interception() -> bool {
    unsafe {
        (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0
    }
}

fn should_capture_point(pt: POINT) -> Option<(HWND, HWND)> {
    let hwnd = unsafe { WindowFromPoint(pt) };
    if hwnd.0.is_null() {
        return None;
    }
    let root = unsafe {
        let r = GetAncestor(hwnd, GA_ROOT);
        if r.0.is_null() {
            hwnd
        } else {
            r
        }
    };

    let mut pid = 0u32;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let own_pid = CURRENT_PID.load(Ordering::Relaxed);
    let is_own = own_pid != 0 && pid == own_pid;

    let hwnd_cls = class_name_of(hwnd);
    let root_cls = class_name_of(root);
    let is_excluded_shell = is_excluded_shell_class(&hwnd_cls) || is_excluded_shell_class(&root_cls);

    let (is_desktop, _) = is_desktop_window(hwnd);
    let is_explorer = is_explorer_class(&root_cls);
    let scope = scope_from_u8(HOOK_SCOPE.load(Ordering::Relaxed));

    if should_intercept_for_scope(scope, is_desktop, is_explorer, is_own, is_excluded_shell) {
        Some((hwnd, root))
    } else {
        None
    }
}

unsafe extern "system" fn ll_mouse_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 {
        let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        if (ms.flags & LLMHF_INJECTED) == 0 {
            let msg = wparam.0 as u32;
            if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
                miniglass_launcher::win_hook::notify_mouse_click();
            }
            if HOOK_ENABLED.load(Ordering::Relaxed) {
                match msg {
                    WM_LBUTTONUP => {
                        let hwnd = WindowFromPoint(ms.pt);
                        let (is_desktop, is_listview) = is_desktop_window(hwnd);
                        if is_desktop && is_listview {
                            if let Some(wake) = current_wake_event() {
                                let _ = SetEvent(wake);
                            }
                        }
                    }
                    WM_RBUTTONDOWN => {
                        if !modifier_blocks_interception() {
                            if let Some((target_hwnd, root_hwnd)) = should_capture_point(ms.pt) {
                                CAPTURED_DOWN.store(true, Ordering::Release);
                                CAPTURED_AT_MS.store(now_ms(), Ordering::Release);
                                CAPTURED_TARGET_HWND
                                    .store(target_hwnd.0 as isize, Ordering::Release);
                                CAPTURED_ROOT_HWND.store(root_hwnd.0 as isize, Ordering::Release);
                                return LRESULT(1);
                            }
                        }
                        CAPTURED_DOWN.store(false, Ordering::Release);
                    }
                    WM_RBUTTONUP if CAPTURED_DOWN.swap(false, Ordering::AcqRel) => {
                        let age_ms = now_ms().saturating_sub(CAPTURED_AT_MS.load(Ordering::Acquire));
                        if age_ms <= 3000 {
                            let target_hwnd = CAPTURED_TARGET_HWND.load(Ordering::Acquire);
                            let root_hwnd = CAPTURED_ROOT_HWND.load(Ordering::Acquire);
                            if let Ok(guard) = TRIGGER_TX.try_lock() {
                                if let Some(tx) = guard.as_ref() {
                                    let _ = tx.send(ContextMenuTrigger {
                                        anchor_px: [ms.pt.x, ms.pt.y],
                                        target_hwnd,
                                        root_hwnd,
                                    });
                                }
                            }
                            let host = HOST_HWND_RAW.load(Ordering::Acquire);
                            if host != 0 {
                                let _ = PostMessageW(
                                    HWND(host as *mut _),
                                    WM_NULL,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                        return LRESULT(1);
                    }
                    _ => {}
                }
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

fn known_desktop_dir(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const _));
        s.map(PathBuf::from)
    }
}

fn user_desktop_dir() -> PathBuf {
    known_desktop_dir(&FOLDERID_Desktop).unwrap_or_else(|| {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Desktop")
    })
}

fn watch_dir_notification(path: &Path) -> Option<HANDLE> {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let h = unsafe {
        FindFirstChangeNotificationW(
            PCWSTR(wide.as_mut_ptr()),
            false,
            FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME,
        )
        .ok()?
    };
    (!h.is_invalid()).then_some(h)
}

fn find_desktop_defview_and_listview() -> (Option<HWND>, Option<HWND>) {
    unsafe {
        let mut defview = HWND::default();
        if let Ok(progman) = FindWindowW(w!("Progman"), None) {
            if !progman.0.is_null() {
                defview = FindWindowExW(progman, HWND::default(), w!("SHELLDLL_DefView"), None)
                    .unwrap_or_default();
            }
        }
        if defview.0.is_null() {
            let ptr = &mut defview as *mut HWND as isize;
            let _ = EnumWindows(Some(find_defview_proc), LPARAM(ptr));
        }
        if defview.0.is_null() {
            return (None, None);
        }
        let listview = FindWindowExW(defview, HWND::default(), w!("SysListView32"), None)
            .ok()
            .filter(|h| !h.0.is_null());
        (Some(defview), listview)
    }
}

unsafe extern "system" fn find_defview_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if class_name_of(hwnd) == "WorkerW" {
        if let Ok(dv) = FindWindowExW(hwnd, HWND::default(), w!("SHELLDLL_DefView"), None) {
            if !dv.0.is_null() {
                let out = &mut *(lparam.0 as *mut HWND);
                *out = dv;
                return BOOL(0);
            }
        }
    }
    BOOL(1)
}

fn refresh_icon_rects_with_uia(automation: Option<&IUIAutomation>) {
    let (_, listview_opt) = find_desktop_defview_and_listview();
    let Some(listview) = listview_opt else {
        if let Ok(mut g) = DESKTOP_ICON_RECTS.lock() {
            g.clear();
        }
        return;
    };
    if unsafe { !IsWindowVisible(listview).as_bool() } {
        if let Ok(mut g) = DESKTOP_ICON_RECTS.lock() {
            g.clear();
        }
        return;
    }

    let Some(uia) = automation else {
        return;
    };

    let mut next_rects = Vec::new();
    unsafe {
        if let Ok(root) = uia.ElementFromHandle(listview) {
            if let Ok(cond) = uia.CreateTrueCondition() {
                if let Ok(children) = root.FindAll(TreeScope_Children, &cond) {
                    let count = children.Length().unwrap_or(0);
                    for i in 0..count {
                        if let Ok(item) = children.GetElement(i) {
                            if let Ok(r) = item.CurrentBoundingRectangle() {
                                if r.right > r.left && r.bottom > r.top {
                                    next_rects.push(RECT {
                                        left: r.left - 4,
                                        top: r.top - 4,
                                        right: r.right + 4,
                                        bottom: r.bottom + 4,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Ok(mut g) = DESKTOP_ICON_RECTS.lock() {
        *g = next_rects;
    }
}

fn desktop_icon_cache_worker(stop: std::sync::Arc<AtomicBool>, wake_raw: isize) {
    let coinit_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
    let automation: Option<IUIAutomation> =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok() };

    refresh_icon_rects_with_uia(automation.as_ref());

    let user_dir = user_desktop_dir();
    let mut watch_handles: Vec<HANDLE> = Vec::new();
    if let Some(h) = watch_dir_notification(&user_dir) {
        watch_handles.push(h);
    }
    if let Some(pub_dir) = known_desktop_dir(&FOLDERID_PublicDesktop) {
        if pub_dir != user_dir {
            if let Some(h) = watch_dir_notification(&pub_dir) {
                watch_handles.push(h);
            }
        }
    }

    let wake_handle = HANDLE(wake_raw as *mut _);
    while !stop.load(Ordering::Acquire) {
        let mut wait_handles = vec![wake_handle];
        wait_handles.extend_from_slice(&watch_handles);
        let signaled = unsafe { WaitForMultipleObjects(&wait_handles, false, INFINITE) };
        if stop.load(Ordering::Acquire) {
            break;
        }
        let idx = signaled.0.saturating_sub(WAIT_OBJECT_0.0) as usize;
        if idx >= 1 && idx <= watch_handles.len() {
            unsafe {
                let _ = FindNextChangeNotification(watch_handles[idx - 1]);
            }
        }
        std::thread::sleep(Duration::from_millis(180));
        if stop.load(Ordering::Acquire) {
            break;
        }
        if HOOK_ENABLED.load(Ordering::Acquire) {
            refresh_icon_rects_with_uia(automation.as_ref());
        }
    }

    for h in watch_handles {
        unsafe {
            let _ = FindCloseChangeNotification(h);
        }
    }
    drop(automation);
    if coinit_ok {
        unsafe {
            CoUninitialize();
        }
    }
}

fn uia_element_name_at(pt: POINT) -> Option<String> {
    unsafe {
        let coinit_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let res = (|| -> Option<String> {
            let uia: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let el = uia.ElementFromPoint(pt).ok()?;
            let name = el.CurrentName().ok()?;
            let s = name.to_string().trim().to_string();
            (!s.is_empty()).then_some(s)
        })();
        if coinit_ok {
            CoUninitialize();
        }
        res
    }
}

fn match_entry_in_dir(dir: &Path, name: &str) -> Option<PathBuf> {
    let direct = dir.join(name);
    if direct.exists() {
        return Some(direct);
    }
    for ext in ["lnk", "url", "exe", "bat", "cmd", "msi"] {
        let cand = dir.join(format!("{name}.{ext}"));
        if cand.exists() {
            return Some(cand);
        }
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        let lower = name.to_ascii_lowercase();
        for entry in entries.flatten() {
            let p = entry.path();
            if p.file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.to_ascii_lowercase() == lower)
            {
                return Some(p);
            }
        }
    }
    None
}

fn resolve_desktop_item_at(pt: POINT) -> Option<PathBuf> {
    let on_icon = DESKTOP_ICON_RECTS
        .try_lock()
        .map(|rects| point_in_any_icon_rect(&rects, pt))
        .unwrap_or(false);
    if !on_icon {
        return None;
    }
    let name = uia_element_name_at(pt)?;
    let user_dir = user_desktop_dir();
    if let Some(p) = match_entry_in_dir(&user_dir, &name) {
        return Some(p);
    }
    if let Some(pub_dir) = known_desktop_dir(&FOLDERID_PublicDesktop) {
        if let Some(p) = match_entry_in_dir(&pub_dir, &name) {
            return Some(p);
        }
    }
    None
}

fn query_explorer_window(root_hwnd: HWND) -> Option<(PathBuf, Vec<PathBuf>)> {
    unsafe {
        let coinit_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let root_title = window_title_of(root_hwnd);
        let result = (|| -> Option<(PathBuf, Vec<PathBuf>)> {
            let sw: IShellWindows =
                CoCreateInstance(&ShellWindows, None, CLSCTX_INPROC_SERVER).ok()?;
            let count = sw.Count().ok()?;
            let mut fallback: Option<(PathBuf, Vec<PathBuf>)> = None;

            for i in 0..count {
                let Ok(disp) = sw.Item(&VARIANT::from(i)) else {
                    continue;
                };
                let Ok(wb) = disp.cast::<IWebBrowserApp>() else {
                    continue;
                };
                let Ok(wb_hwnd) = wb.HWND() else {
                    continue;
                };
                if wb_hwnd.0 != root_hwnd.0 as isize {
                    continue;
                }
                let Ok(doc) = wb.Document() else {
                    continue;
                };
                let Ok(view) = doc.cast::<IShellFolderViewDual>() else {
                    continue;
                };
                let Ok(folder) = view.Folder() else {
                    continue;
                };
                let Ok(folder2) = folder.cast::<Folder2>() else {
                    continue;
                };
                let Ok(self_item) = folder2.Self_() else {
                    continue;
                };
                let Ok(folder_path_bstr) = self_item.Path() else {
                    continue;
                };
                let folder_path = PathBuf::from(folder_path_bstr.to_string());
                if !folder_path.is_dir() {
                    continue;
                }

                let mut selected = Vec::new();
                if let Ok(items) = view.SelectedItems() {
                    let item_count = items.Count().unwrap_or(0);
                    for idx in 0..item_count {
                        if let Ok(it) = items.Item(&VARIANT::from(idx)) {
                            if let Ok(p) = it.Path() {
                                let pb = PathBuf::from(p.to_string());
                                if pb.exists() {
                                    selected.push(pb);
                                }
                            }
                        }
                    }
                }

                let folder_title = folder.Title().map(|b| b.to_string()).unwrap_or_default();
                let title_matches = !folder_title.is_empty()
                    && (root_title == folder_title || root_title.starts_with(&folder_title));
                let pair = (folder_path, selected);
                if title_matches {
                    return Some(pair);
                }
                if fallback.is_none() {
                    fallback = Some(pair);
                }
            }
            fallback
        })();
        if coinit_ok {
            CoUninitialize();
        }
        result
    }
}

fn is_explorer_view_hwnd(cls: &str) -> bool {
    matches!(
        cls,
        "DirectUIHWND" | "SHELLDLL_DefView" | "SysListView32" | "UIItemsView"
    )
}

fn resolve_context_target(trigger: ContextMenuTrigger) -> ContextTarget {
    let pt = POINT {
        x: trigger.anchor_px[0],
        y: trigger.anchor_px[1],
    };
    let target_hwnd = HWND(trigger.target_hwnd as *mut _);
    let root_hwnd = HWND(trigger.root_hwnd as *mut _);
    let (is_desktop, is_listview) = is_desktop_window(target_hwnd);
    if is_desktop {
        if is_listview {
            if let Some(path) = resolve_desktop_item_at(pt) {
                return ContextTarget::DesktopItem { path, root_hwnd };
            }
        }
        return ContextTarget::DesktopEmpty;
    }

    let root_cls = class_name_of(root_hwnd);
    let target_cls = class_name_of(target_hwnd);
    if is_explorer_class(&root_cls) && is_explorer_view_hwnd(&target_cls) {
        if let Some((folder, mut paths)) = query_explorer_window(root_hwnd) {
            if let Some(clicked_name) = uia_element_name_at(pt) {
                if let Some(clicked_path) = match_entry_in_dir(&folder, &clicked_name) {
                    if !paths.iter().any(|p| p == &clicked_path) {
                        paths = vec![clicked_path];
                    }
                }
            }
            if !paths.is_empty() {
                return ContextTarget::ExplorerItems { paths, root_hwnd };
            }
            return ContextTarget::ExplorerBackground { folder, root_hwnd };
        }
    }

    let mut title = window_title_of(root_hwnd);
    if title.is_empty() {
        title = "Application".to_string();
    }
    ContextTarget::AppWindow { root_hwnd, title }
}

pub fn unique_desktop_entry_name(dir: &Path, base: &str, ext: Option<&str>) -> PathBuf {
    let make_candidate = |n: usize| -> PathBuf {
        let stem = if n == 1 {
            base.to_string()
        } else {
            format!("{base} ({n})")
        };
        let filename = match ext {
            Some(e) if !e.is_empty() => format!("{stem}.{e}"),
            _ => stem,
        };
        dir.join(filename)
    };

    for n in 1..1000 {
        let p = make_candidate(n);
        if !p.exists() {
            return p;
        }
    }
    make_candidate(1000)
}

fn to_wide_z(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn to_double_null_wide_paths(paths: &[PathBuf]) -> Vec<u16> {
    let mut wide = Vec::new();
    for p in paths {
        wide.extend(p.as_os_str().encode_wide());
        wide.push(0);
    }
    wide.push(0);
    wide
}

pub fn build_hdrop_bytes(paths: &[PathBuf]) -> Vec<u8> {
    let header_size = std::mem::size_of::<DROPFILES>();
    let wide = to_double_null_wide_paths(paths);
    let mut out = vec![0u8; header_size + wide.len() * 2];
    let df = DROPFILES {
        pFiles: header_size as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: BOOL(0),
        fWide: BOOL(1),
    };
    unsafe {
        std::ptr::copy_nonoverlapping(
            &df as *const DROPFILES as *const u8,
            out.as_mut_ptr(),
            header_size,
        );
        std::ptr::copy_nonoverlapping(
            wide.as_ptr() as *const u8,
            out.as_mut_ptr().add(header_size),
            wide.len() * 2,
        );
    }
    out
}

fn alloc_global_bytes(bytes: &[u8]) -> Option<HGLOBAL> {
    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()).ok()?;
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        let _ = GlobalUnlock(hmem);
        Some(hmem)
    }
}

fn set_clipboard_files(paths: &[PathBuf], is_cut: bool) -> bool {
    if paths.is_empty() {
        return false;
    }
    let hdrop_bytes = build_hdrop_bytes(paths);
    let drop_effect: u32 = if is_cut { 2 } else { 1 };
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let mut ok = false;
        if let Some(hdrop_mem) = alloc_global_bytes(&hdrop_bytes) {
            if SetClipboardData(CF_HDROP_ID, HANDLE(hdrop_mem.0)).is_ok() {
                ok = true;
            }
        }
        let fmt_drop_effect = RegisterClipboardFormatW(w!("Preferred DropEffect"));
        if fmt_drop_effect != 0 {
            if let Some(eff_mem) = alloc_global_bytes(&drop_effect.to_le_bytes()) {
                let _ = SetClipboardData(fmt_drop_effect, HANDLE(eff_mem.0));
            }
        }
        let _ = CloseClipboard();
        ok
    }
}

fn set_clipboard_text(text: &str) -> bool {
    let wide = to_wide_z(OsStr::new(text));
    let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = alloc_global_bytes(bytes)
            .and_then(|h| SetClipboardData(CF_UNICODETEXT_ID, HANDLE(h.0)).ok())
            .is_some();
        let _ = CloseClipboard();
        ok
    }
}

fn clipboard_has_files() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_HDROP_ID).is_ok() }
}

fn paste_clipboard_files_to_dir(dest_dir: &Path) -> bool {
    if !dest_dir.is_dir() || !clipboard_has_files() {
        return false;
    }
    let (sources, is_move) = unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let mut sources = Vec::new();
        if let Ok(handle) = GetClipboardData(CF_HDROP_ID) {
            let hdrop = HDROP(handle.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len > 0 {
                    let mut buf = vec![0u16; len as usize + 1];
                    let copied = DragQueryFileW(hdrop, i, Some(&mut buf));
                    if copied > 0 {
                        let p = PathBuf::from(String::from_utf16_lossy(&buf[..copied as usize]));
                        if p.exists() {
                            sources.push(p);
                        }
                    }
                }
            }
        }
        let mut is_move = false;
        let fmt_drop_effect = RegisterClipboardFormatW(w!("Preferred DropEffect"));
        if fmt_drop_effect != 0 {
            if let Ok(eff_handle) = GetClipboardData(fmt_drop_effect) {
                let hg = HGLOBAL(eff_handle.0);
                if GlobalSize(hg) >= 4 {
                    let ptr = GlobalLock(hg) as *const u32;
                    if !ptr.is_null() {
                        is_move = (*ptr & 2) != 0;
                        let _ = GlobalUnlock(hg);
                    }
                }
            }
        }
        let _ = CloseClipboard();
        (sources, is_move)
    };

    if sources.is_empty() {
        return false;
    }

    let from_w = to_double_null_wide_paths(&sources);
    let to_w = to_double_null_wide_paths(&[dest_dir.to_path_buf()]);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: if is_move { FO_MOVE } else { FO_COPY },
        pFrom: PCWSTR(from_w.as_ptr()),
        pTo: PCWSTR(to_w.as_ptr()),
        fFlags: FOF_ALLOWUNDO.0 as u16,
        ..Default::default()
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    rc == 0
}

fn delete_paths_to_recycle_bin(paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let from_w = to_double_null_wide_paths(paths);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from_w.as_ptr()),
        fFlags: (FOF_ALLOWUNDO.0 | FOF_NOCONFIRMATION.0 | FOF_SILENT.0) as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else {
            std::fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

fn duplicate_path(src: &Path) -> Option<PathBuf> {
    let parent = src.parent()?;
    let stem = src.file_stem()?.to_string_lossy();
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .filter(|_| !src.is_dir());
    let base = format!("{stem} - Copy");
    let dst = unique_desktop_entry_name(parent, &base, ext);
    let ok = if src.is_dir() {
        copy_dir_recursive(src, &dst).is_ok()
    } else {
        std::fs::copy(src, &dst).is_ok()
    };
    if ok {
        let w = to_wide_z(dst.as_os_str());
        unsafe {
            SHChangeNotify(
                if dst.is_dir() { SHCNE_MKDIR } else { SHCNE_CREATE },
                SHCNF_PATHW,
                Some(w.as_ptr() as *const _),
                None,
            );
        }
        Some(dst)
    } else {
        None
    }
}

fn show_path_properties(path: &Path) {
    let w_path = to_wide_z(path.as_os_str());
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        lpVerb: w!("properties"),
        lpFile: PCWSTR(w_path.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        let _ = ShellExecuteExW(&mut sei);
    }
}

fn open_with_dialog(path: &Path) {
    let _ = Command::new("rundll32.exe")
        .arg("shell32.dll,OpenAs_RunDLL")
        .arg(path)
        .spawn();
}

pub fn is_run_as_admin_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "exe" | "bat" | "cmd" | "ps1" | "msi" | "lnk"
            )
        })
}

fn run_as_admin(path: &Path) {
    let w_path = to_wide_z(path.as_os_str());
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(w_path.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

pub fn is_archive_path(path: &Path) -> bool {
    path.is_file()
        && path.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz"
            )
        })
}

fn extract_archive(archive: &Path, into_subfolder: bool) {
    let Some(parent) = archive.parent() else {
        return;
    };
    let dest = if into_subfolder {
        let stem = archive
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Extracted");
        let dir = unique_desktop_entry_name(parent, stem, None);
        let _ = std::fs::create_dir_all(&dir);
        dir
    } else {
        parent.to_path_buf()
    };
    let arch_s = archive.to_path_buf();
    std::thread::spawn(move || {
        // Windows 10/11 built-in bsdtar handles zip, 7z, rar, tar, gz, xz natively.
        let ok = Command::new("tar.exe")
            .arg("-xf")
            .arg(&arch_s)
            .arg("-C")
            .arg(&dest)
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .is_ok_and(|s| s.success());
        if !ok && arch_s.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
            let a_esc = arch_s.to_string_lossy().replace('\'', "''");
            let d_esc = dest.to_string_lossy().replace('\'', "''");
            let _ = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-Command",
                    &format!("Expand-Archive -LiteralPath '{a_esc}' -DestinationPath '{d_esc}' -Force"),
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
    });
}

fn compress_to_zip(paths: &[PathBuf]) {
    let Some(first) = paths.first() else {
        return;
    };
    let Some(parent) = first.parent().map(Path::to_path_buf) else {
        return;
    };
    let stem = if paths.len() == 1 {
        first
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Archive")
            .to_string()
    } else {
        "Archive".to_string()
    };
    let zip_path = unique_desktop_entry_name(&parent, &stem, Some("zip"));
    let names: Vec<String> = paths
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    if names.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let mut cmd = Command::new("tar.exe");
        cmd.current_dir(&parent)
            .arg("-a")
            .arg("-c")
            .arg("-f")
            .arg(&zip_path);
        for name in &names {
            cmd.arg(name);
        }
        let ok = cmd
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .is_ok_and(|s| s.success());
        if !ok {
            let quoted_src: Vec<String> = paths_to_ps_array(&parent, &names);
            let dst_esc = zip_path.to_string_lossy().replace('\'', "''");
            let script = format!(
                "Compress-Archive -LiteralPath @({}) -DestinationPath '{dst_esc}' -Force",
                quoted_src.join(", ")
            );
            let _ = Command::new("powershell.exe")
                .args(["-NoProfile", "-Command", &script])
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
    });
}

fn paths_to_ps_array(parent: &Path, names: &[String]) -> Vec<String> {
    names
        .iter()
        .map(|n| {
            let full = parent.join(n);
            format!("'{}'", full.to_string_lossy().replace('\'', "''"))
        })
        .collect()
}

fn send_defview_cmd(cmd_id: usize) {
    let (defview_opt, _) = find_desktop_defview_and_listview();
    if let Some(defview) = defview_opt {
        unsafe {
            let _ = PostMessageW(defview, WM_COMMAND, WPARAM(cmd_id), LPARAM(0));
        }
    }
}

fn shell_open_target(target: &str) {
    let w_target = to_wide_z(OsStr::new(target));
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(w_target.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn open_terminal_in_dir(dir: &Path) {
    if Command::new("wt.exe").arg("-d").arg(dir).spawn().is_ok() {
        return;
    }
    let dir_esc = dir.to_string_lossy().replace('\'', "''");
    let _ = Command::new("powershell.exe")
        .args(["-NoExit", "-Command", &format!("Set-Location '{dir_esc}'")])
        .spawn();
}

fn replay_native_right_click(anchor_px: [i32; 2]) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(35));
        unsafe {
            let _ = SetCursorPos(anchor_px[0], anchor_px[1]);
            let inputs = [
                INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            mouseData: 0,
                            dwFlags: MOUSEEVENTF_RIGHTDOWN,
                            ..Default::default()
                        },
                    },
                },
                INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            mouseData: 0,
                            dwFlags: MOUSEEVENTF_RIGHTUP,
                            ..Default::default()
                        },
                    },
                },
            ];
            let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    });
}

fn send_hotkey_to_window(target: HWND, vk: u16, ctrl: bool, shift: bool, win: bool) {
    let target_raw = target.0 as isize;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(35));
        unsafe {
            if target_raw != 0 {
                let _ = SetForegroundWindow(HWND(target_raw as *mut _));
                std::thread::sleep(Duration::from_millis(25));
            }
            let mut inputs = Vec::new();
            let push_key = |list: &mut Vec<INPUT>, key: u16, up: bool| {
                list.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(key),
                            dwFlags: if up {
                                KEYEVENTF_KEYUP
                            } else {
                                Default::default()
                            },
                            ..Default::default()
                        },
                    },
                });
            };
            if ctrl {
                push_key(&mut inputs, VK_CONTROL.0, false);
            }
            if shift {
                push_key(&mut inputs, VK_SHIFT.0, false);
            }
            if win {
                push_key(&mut inputs, VK_LWIN.0, false);
            }
            push_key(&mut inputs, vk, false);
            push_key(&mut inputs, vk, true);
            if win {
                push_key(&mut inputs, VK_LWIN.0, true);
            }
            if shift {
                push_key(&mut inputs, VK_SHIFT.0, true);
            }
            if ctrl {
                push_key(&mut inputs, VK_CONTROL.0, true);
            }
            let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    });
}

fn send_alt_enter_to_window(target: HWND) {
    let target_raw = target.0 as isize;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(35));
        unsafe {
            if target_raw != 0 {
                let _ = SetForegroundWindow(HWND(target_raw as *mut _));
                std::thread::sleep(Duration::from_millis(25));
            }
            let make = |vk: u16, up: bool| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(vk),
                        dwFlags: if up {
                            KEYEVENTF_KEYUP
                        } else {
                            Default::default()
                        },
                        ..Default::default()
                    },
                },
            };
            let inputs = [
                make(VK_MENU.0, false),
                make(0x0D, false),
                make(0x0D, true),
                make(VK_MENU.0, true),
            ];
            let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    });
}

fn is_window_topmost(hwnd: HWND) -> bool {
    unsafe { (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as isize) != 0 }
}

fn toggle_window_topmost(hwnd: HWND) {
    let insert_after = if is_window_topmost(hwnd) {
        HWND_NOTOPMOST
    } else {
        HWND_TOPMOST
    };
    unsafe {
        let _ = SetWindowPos(hwnd, insert_after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

fn toggle_window_maximize(hwnd: HWND) {
    unsafe {
        let cmd = if IsZoomed(hwnd).as_bool() {
            SW_RESTORE
        } else {
            SW_MAXIMIZE
        };
        let _ = ShowWindow(hwnd, cmd);
    }
}

fn center_window_on_monitor(hwnd: HWND) {
    unsafe {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return;
        }
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return;
        }
        if IsZoomed(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let w = wr.right - wr.left;
        let h = wr.bottom - wr.top;
        let x = mi.rcWork.left + ((mi.rcWork.right - mi.rcWork.left) - w) / 2;
        let y = mi.rcWork.top + ((mi.rcWork.bottom - mi.rcWork.top) - h) / 2;
        let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

fn truncate_header(raw: &str, max_chars: usize) -> String {
    truncate_chars(raw, max_chars)
}

fn localized_desktop_widget_name(kind: WidgetKind, lang: Language) -> &'static str {
    match kind {
        WidgetKind::MediaPlayer => tr(lang, "widgets.media_player"),
        WidgetKind::ClockCalendar => tr(lang, "widgets.clock_calendar"),
        WidgetKind::TodoNotes => tr(lang, "widgets.todo_notes"),
        WidgetKind::Calculator => tr(lang, "widgets.calculator"),
        WidgetKind::AlarmStopwatch => tr(lang, "widgets.alarm_stopwatch"),
        WidgetKind::SystemMonitor => tr(lang, "widgets.system_monitor"),
        WidgetKind::Battery => tr(lang, "widgets.battery"),
    }
}

const CMD_NEW_FOLDER: u32 = 5001;
const CMD_NEW_TEXT_DOC: u32 = 5002;
const CMD_REFRESH_DESKTOP: u32 = 5003;
const CMD_VIEW_TOGGLE_ICONS: u32 = 5010;
const CMD_VIEW_LARGE: u32 = 5011;
const CMD_VIEW_MEDIUM: u32 = 5012;
const CMD_VIEW_SMALL: u32 = 5013;
const CMD_VIEW_AUTO_ARRANGE: u32 = 5014;
const CMD_VIEW_ALIGN_GRID: u32 = 5015;
const CMD_SORT_NAME: u32 = 5020;
const CMD_SORT_SIZE: u32 = 5021;
const CMD_SORT_TYPE: u32 = 5022;
const CMD_SORT_DATE: u32 = 5023;
const CMD_OPEN_TERMINAL: u32 = 5030;
const CMD_OPEN_FOLDER: u32 = 5031;
const CMD_NEXT_WALLPAPER: u32 = 5040;
const CMD_PREV_WALLPAPER: u32 = 5041;
const CMD_TOGGLE_EDIT_WIDGETS: u32 = 5042;
const CMD_PREVIEW_SCREENSAVER: u32 = 5043;
const CMD_EXCLUDE_WALLPAPER: u32 = 5044;
const CMD_ADD_WIDGET_BASE: u32 = 5100;
const CMD_THEME_BASE: u32 = 5200;
const CMD_DISPLAY_SETTINGS: u32 = 5300;
const CMD_PERSONALIZE: u32 = 5301;
const CMD_MINIGLASS_SETTINGS: u32 = 5302;
const CMD_CLASSIC_WINDOWS_MENU: u32 = 5399;

// File / Folder / Explorer / System-Wide Commands
const CMD_ITEM_OPEN: u32 = 5401;
const CMD_ITEM_OPEN_WITH: u32 = 5402;
const CMD_ITEM_RUN_ADMIN: u32 = 5403;
const CMD_ITEM_TERMINAL: u32 = 5404;
const CMD_ITEM_CUT: u32 = 5410;
const CMD_ITEM_COPY: u32 = 5411;
const CMD_ITEM_PASTE: u32 = 5412;
const CMD_ITEM_COPY_PATH: u32 = 5413;
const CMD_ITEM_EXTRACT_HERE: u32 = 5420;
const CMD_ITEM_EXTRACT_SUBFOLDER: u32 = 5421;
const CMD_ITEM_COMPRESS_ZIP: u32 = 5422;
const CMD_ITEM_RENAME: u32 = 5430;
const CMD_ITEM_DUPLICATE: u32 = 5431;
const CMD_ITEM_DELETE: u32 = 5432;
const CMD_ITEM_PROPERTIES: u32 = 5433;
const CMD_EXPLORER_REFRESH: u32 = 5440;
const CMD_EXPLORER_PROPERTIES: u32 = 5441;

const CMD_APP_CUT: u32 = 5501;
const CMD_APP_COPY: u32 = 5502;
const CMD_APP_PASTE: u32 = 5503;
const CMD_APP_UNDO: u32 = 5504;
const CMD_APP_SELECT_ALL: u32 = 5505;
const CMD_WIN_TOPMOST: u32 = 5510;
const CMD_WIN_MAXIMIZE: u32 = 5511;
const CMD_WIN_MINIMIZE: u32 = 5512;
const CMD_WIN_CENTER: u32 = 5513;
const CMD_WIN_CLOSE: u32 = 5514;
const CMD_TOOL_SCREENSHOT: u32 = 5520;
const CMD_TOOL_CLIPBOARD_HIST: u32 = 5521;
const CMD_TOOL_TERMINAL: u32 = 5522;
const CMD_TOOL_TASKMGR: u32 = 5523;
const CMD_TOOL_COLOR_PICKER: u32 = 5524;
const CMD_TOOL_FOCUS_MODE: u32 = 5525;

const DESKTOP_WIDGET_KINDS: [WidgetKind; 7] = [
    WidgetKind::MediaPlayer,
    WidgetKind::ClockCalendar,
    WidgetKind::TodoNotes,
    WidgetKind::Calculator,
    WidgetKind::AlarmStopwatch,
    WidgetKind::SystemMonitor,
    WidgetKind::Battery,
];

fn make_theme_submenu(cfg: &MiniGlassConfig) -> Vec<MenuItem> {
    ThemeId::all()
        .iter()
        .enumerate()
        .map(|(i, t)| MenuItem::action(CMD_THEME_BASE + i as u32, t.display_name()).checked(cfg.theme == *t))
        .collect()
}

fn show_file_items_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    cfg: &MiniGlassConfig,
    anchor_px: [i32; 2],
    paths: &[PathBuf],
    root_hwnd: HWND,
) -> DesktopMenuOutcome {
    let lang = cfg.language;
    let first = &paths[0];
    let single = paths.len() == 1;
    let is_dir = single && first.is_dir();
    let has_clip = clipboard_has_files();
    let header_title = if single {
        let name = first
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Item".into());
        truncate_header(&name, 26)
    } else {
        format!("{} Items Selected", paths.len())
    };

    let mut open_items =
        vec![MenuItem::action(CMD_ITEM_OPEN, tr(lang, "context_menu.open")).with_icon(MenuIcon::External)];
    if single && !is_dir {
        open_items.push(MenuItem::action(CMD_ITEM_OPEN_WITH, "Open With...").with_icon(MenuIcon::More));
    }
    if single && is_run_as_admin_supported(first) {
        open_items.push(
            MenuItem::action(CMD_ITEM_RUN_ADMIN, "Run as Administrator").with_icon(MenuIcon::Shield),
        );
    }
    open_items.push(
        MenuItem::action(CMD_ITEM_TERMINAL, "Open in Terminal").with_icon(MenuIcon::Terminal),
    );

    let mut clip_items = vec![
        MenuItem::action(CMD_ITEM_CUT, tr(lang, "context_menu.cut"))
            .with_icon(MenuIcon::Cut)
            .with_shortcut("Ctrl+X"),
        MenuItem::action(CMD_ITEM_COPY, tr(lang, "context_menu.copy"))
            .with_icon(MenuIcon::Copy)
            .with_shortcut("Ctrl+C"),
    ];
    if is_dir {
        clip_items.push(
            MenuItem::action(CMD_ITEM_PASTE, tr(lang, "context_menu.paste"))
                .with_icon(MenuIcon::Paste)
                .with_shortcut("Ctrl+V")
                .enabled(has_clip),
        );
    }
    clip_items.push(MenuItem::action(CMD_ITEM_COPY_PATH, "Copy Path").with_icon(MenuIcon::FileText));

    let mut archive_items = Vec::new();
    if single && is_archive_path(first) {
        let stem = first
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Folder");
        archive_items.push(
            MenuItem::action(CMD_ITEM_EXTRACT_HERE, "Extract Here").with_icon(MenuIcon::Archive),
        );
        archive_items.push(
            MenuItem::action(
                CMD_ITEM_EXTRACT_SUBFOLDER,
                format!("Extract to \"{}/\"", truncate_header(stem, 18)),
            )
            .with_icon(MenuIcon::Folder),
        );
        archive_items.push(MenuItem::separator());
    }
    archive_items.push(
        MenuItem::action(CMD_ITEM_COMPRESS_ZIP, "Compress to ZIP").with_icon(MenuIcon::Archive),
    );

    let mut manage_items = Vec::new();
    if single {
        manage_items.push(
            MenuItem::action(CMD_ITEM_RENAME, tr(lang, "context_menu.rename"))
                .with_icon(MenuIcon::Edit)
                .with_shortcut("F2"),
        );
        manage_items.push(
            MenuItem::action(CMD_ITEM_DUPLICATE, "Duplicate").with_icon(MenuIcon::Plus),
        );
    }
    manage_items.push(
        MenuItem::action(CMD_ITEM_DELETE, tr(lang, "context_menu.delete"))
            .with_icon(MenuIcon::Trash)
            .with_shortcut("Del")
            .danger(true),
    );
    manage_items.push(MenuItem::separator());
    manage_items.push(
        MenuItem::action(CMD_ITEM_PROPERTIES, tr(lang, "context_menu.properties"))
            .with_icon(MenuIcon::Info)
            .with_shortcut("Alt+Enter"),
    );

    let mut items = Vec::with_capacity(10);
    items.push(MenuItem::header(header_title));
    items.push(MenuItem::separator());
    if cfg.context_menu.show_open_section {
        items.push(MenuItem::submenu(tr(lang, "context_menu.open"), open_items).with_icon(MenuIcon::External));
    }
    if cfg.context_menu.show_clipboard_section {
        items.push(MenuItem::submenu("Clipboard", clip_items).with_icon(MenuIcon::Copy));
    }
    if cfg.context_menu.show_archive_section {
        items.push(MenuItem::submenu("Archive", archive_items).with_icon(MenuIcon::Archive));
    }
    if cfg.context_menu.show_manage_section {
        items.push(MenuItem::submenu("Manage", manage_items).with_icon(MenuIcon::Edit));
    }
    if cfg.context_menu.show_classic_fallback {
        items.push(MenuItem::separator());
        items.push(
            MenuItem::action(CMD_CLASSIC_WINDOWS_MENU, tr(lang, "context_menu.classic_menu"))
                .with_icon(MenuIcon::More)
                .with_shortcut("Shift+RClick"),
        );
    }
    let items = cleanup_separators(items);

    let Some(cmd) = show_glass_context_menu(device, theme, &items, Some(anchor_px)) else {
        return DesktopMenuOutcome::None;
    };

    match cmd {
        CMD_ITEM_OPEN => {
            for p in paths {
                shell_open_target(&p.to_string_lossy());
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_OPEN_WITH => {
            open_with_dialog(first);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_RUN_ADMIN => {
            run_as_admin(first);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_TERMINAL => {
            let dir = if first.is_dir() {
                first.as_path()
            } else {
                first.parent().unwrap_or_else(|| Path::new("."))
            };
            open_terminal_in_dir(dir);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_CUT => {
            set_clipboard_files(paths, true);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_COPY => {
            set_clipboard_files(paths, false);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_PASTE => {
            if is_dir {
                paste_clipboard_files_to_dir(first);
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_COPY_PATH => {
            let joined = paths
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("\r\n");
            set_clipboard_text(&joined);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_EXTRACT_HERE => {
            extract_archive(first, false);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_EXTRACT_SUBFOLDER => {
            extract_archive(first, true);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_COMPRESS_ZIP => {
            compress_to_zip(paths);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_RENAME => {
            send_hotkey_to_window(root_hwnd, VK_F2.0, false, false, false);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_DUPLICATE => {
            let _ = duplicate_path(first);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_DELETE => {
            let _ = delete_paths_to_recycle_bin(paths);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_PROPERTIES => {
            if single {
                show_path_properties(first);
            } else {
                send_alt_enter_to_window(root_hwnd);
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_CLASSIC_WINDOWS_MENU => {
            replay_native_right_click(anchor_px);
            DesktopMenuOutcome::HandledLocally
        }
        _ => DesktopMenuOutcome::None,
    }
}

fn show_explorer_bg_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    cfg: &MiniGlassConfig,
    anchor_px: [i32; 2],
    folder: &Path,
    root_hwnd: HWND,
) -> DesktopMenuOutcome {
    let lang = cfg.language;
    let folder_name = folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| folder.to_string_lossy().into_owned());
    let has_clip = clipboard_has_files();

    let new_items = vec![
        MenuItem::action(CMD_NEW_FOLDER, tr(lang, "context_menu.new_folder")).with_icon(MenuIcon::Folder),
        MenuItem::action(CMD_NEW_TEXT_DOC, "New Text Document").with_icon(MenuIcon::FileText),
    ];

    let mut items = Vec::with_capacity(12);
    items.push(MenuItem::header(format!(
        "{} · MiniGlass",
        truncate_header(&folder_name, 20)
    )));
    items.push(MenuItem::separator());
    if cfg.context_menu.show_manage_section {
        items.push(MenuItem::submenu(tr(lang, "common.add"), new_items).with_icon(MenuIcon::Plus));
    }
    if cfg.context_menu.show_clipboard_section {
        items.push(
            MenuItem::action(CMD_ITEM_PASTE, tr(lang, "context_menu.paste"))
                .with_icon(MenuIcon::Paste)
                .with_shortcut("Ctrl+V")
                .enabled(has_clip),
        );
        items.push(MenuItem::action(CMD_ITEM_COPY_PATH, "Copy Folder Path").with_icon(MenuIcon::Copy));
    }
    if cfg.context_menu.show_tools_section {
        items.push(MenuItem::separator());
        items.push(MenuItem::action(CMD_OPEN_TERMINAL, "Open in Terminal").with_icon(MenuIcon::Terminal));
    }
    if cfg.context_menu.show_manage_section {
        items.push(
            MenuItem::action(CMD_EXPLORER_REFRESH, tr(lang, "context_menu.refresh"))
                .with_icon(MenuIcon::Refresh)
                .with_shortcut("F5"),
        );
        items.push(
            MenuItem::action(CMD_EXPLORER_PROPERTIES, tr(lang, "context_menu.properties"))
                .with_icon(MenuIcon::Info),
        );
    }
    if cfg.context_menu.show_classic_fallback {
        items.push(MenuItem::separator());
        items.push(
            MenuItem::action(CMD_CLASSIC_WINDOWS_MENU, tr(lang, "context_menu.classic_menu"))
                .with_icon(MenuIcon::More)
                .with_shortcut("Shift+RClick"),
        );
    }
    let items = cleanup_separators(items);

    let Some(cmd) = show_glass_context_menu(device, theme, &items, Some(anchor_px)) else {
        return DesktopMenuOutcome::None;
    };

    match cmd {
        CMD_NEW_FOLDER => {
            let target = unique_desktop_entry_name(folder, "New Folder", None);
            if std::fs::create_dir_all(&target).is_ok() {
                let w = to_wide_z(target.as_os_str());
                unsafe {
                    SHChangeNotify(SHCNE_MKDIR, SHCNF_PATHW, Some(w.as_ptr() as *const _), None);
                }
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_NEW_TEXT_DOC => {
            let target = unique_desktop_entry_name(folder, "New Text Document", Some("txt"));
            if std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&target)
                .is_ok()
            {
                let w = to_wide_z(target.as_os_str());
                unsafe {
                    SHChangeNotify(SHCNE_CREATE, SHCNF_PATHW, Some(w.as_ptr() as *const _), None);
                }
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_PASTE => {
            paste_clipboard_files_to_dir(folder);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_OPEN_TERMINAL => {
            open_terminal_in_dir(folder);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_COPY_PATH => {
            set_clipboard_text(&folder.to_string_lossy());
            DesktopMenuOutcome::HandledLocally
        }
        CMD_EXPLORER_REFRESH => {
            send_hotkey_to_window(root_hwnd, VK_F5.0, false, false, false);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_EXPLORER_PROPERTIES => {
            show_path_properties(folder);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_CLASSIC_WINDOWS_MENU => {
            replay_native_right_click(anchor_px);
            DesktopMenuOutcome::HandledLocally
        }
        _ => DesktopMenuOutcome::None,
    }
}

fn build_app_window_menu_items(
    cfg: &MiniGlassConfig,
    title: &str,
    topmost: bool,
    zoomed: bool,
) -> Vec<MenuItem> {
    let lang = cfg.language;
    let edit_items = vec![
        MenuItem::action(CMD_APP_CUT, tr(lang, "context_menu.cut"))
            .with_icon(MenuIcon::Cut)
            .with_shortcut("Ctrl+X"),
        MenuItem::action(CMD_APP_COPY, tr(lang, "context_menu.copy"))
            .with_icon(MenuIcon::Copy)
            .with_shortcut("Ctrl+C"),
        MenuItem::action(CMD_APP_PASTE, tr(lang, "context_menu.paste"))
            .with_icon(MenuIcon::Paste)
            .with_shortcut("Ctrl+V"),
        MenuItem::separator(),
        MenuItem::action(CMD_APP_UNDO, "Undo")
            .with_icon(MenuIcon::Undo)
            .with_shortcut("Ctrl+Z"),
        MenuItem::action(CMD_APP_SELECT_ALL, "Select All")
            .with_icon(MenuIcon::Check)
            .with_shortcut("Ctrl+A"),
    ];

    let window_items = vec![
        MenuItem::action(CMD_WIN_TOPMOST, tr(lang, "dock.visibility_always_on_top"))
            .with_icon(MenuIcon::Pin)
            .checked(topmost),
        MenuItem::action(
            CMD_WIN_MAXIMIZE,
            if zoomed { "Restore Window" } else { "Maximize Window" },
        )
        .with_icon(MenuIcon::Window),
        MenuItem::action(CMD_WIN_MINIMIZE, "Minimize Window").with_icon(MenuIcon::ArrowDown),
        MenuItem::action(CMD_WIN_CENTER, "Center on Monitor").with_icon(MenuIcon::Monitor),
        MenuItem::separator(),
        MenuItem::action(CMD_WIN_CLOSE, tr(lang, "dock.close_window"))
            .with_icon(MenuIcon::Close)
            .danger(true),
    ];

    let tools_items = vec![
        MenuItem::action(CMD_TOOL_COLOR_PICKER, tr(lang, "context_menu.color_picker"))
            .with_icon(MenuIcon::Palette),
        MenuItem::action(CMD_TOOL_FOCUS_MODE, tr(lang, "context_menu.focus_mode"))
            .with_icon(MenuIcon::Sparkles),
        MenuItem::separator(),
        MenuItem::action(CMD_TOOL_SCREENSHOT, "Screenshot (Snipping Tool)")
            .with_icon(MenuIcon::Sparkles)
            .with_shortcut("Win+Shift+S"),
        MenuItem::action(CMD_TOOL_CLIPBOARD_HIST, tr(lang, "launcher.clipboard_history"))
            .with_icon(MenuIcon::Paste)
            .with_shortcut("Win+V"),
        MenuItem::separator(),
        MenuItem::action(CMD_TOOL_TERMINAL, "Open Terminal").with_icon(MenuIcon::Terminal),
        MenuItem::action(CMD_TOOL_TASKMGR, "Task Manager").with_icon(MenuIcon::Widgets),
    ];

    let miniglass_items = vec![
        MenuItem::action(CMD_NEXT_WALLPAPER, tr(lang, "wallpaper.next"))
            .with_icon(MenuIcon::Wallpaper),
        MenuItem::submenu(tr(lang, "settings.tab.themes"), make_theme_submenu(cfg))
            .with_icon(MenuIcon::Palette),
        MenuItem::action(CMD_MINIGLASS_SETTINGS, tr(lang, "tray.open_settings"))
            .with_icon(MenuIcon::Settings),
    ];

    let mut items = Vec::with_capacity(8);
    items.push(MenuItem::header(truncate_header(title, 24)));
    items.push(MenuItem::separator());
    if cfg.context_menu.show_clipboard_section {
        items.push(MenuItem::submenu("Edit & Clipboard", edit_items).with_icon(MenuIcon::Edit));
    }
    if cfg.context_menu.show_window_section {
        items.push(MenuItem::submenu("Window", window_items).with_icon(MenuIcon::Window));
    }
    if cfg.context_menu.show_tools_section {
        items.push(MenuItem::submenu("Quick Tools", tools_items).with_icon(MenuIcon::Sparkles));
    }
    if cfg.context_menu.show_miniglass_section {
        items.push(MenuItem::submenu("MiniGlass", miniglass_items).with_icon(MenuIcon::Settings));
    }
    if cfg.context_menu.show_classic_fallback {
        items.push(MenuItem::separator());
        items.push(
            MenuItem::action(CMD_CLASSIC_WINDOWS_MENU, tr(lang, "context_menu.classic_menu"))
                .with_icon(MenuIcon::More)
                .with_shortcut("Shift+RClick"),
        );
    }
    cleanup_separators(items)
}

fn show_app_window_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    cfg: &MiniGlassConfig,
    anchor_px: [i32; 2],
    root_hwnd: HWND,
    title: &str,
) -> DesktopMenuOutcome {
    let topmost = is_window_topmost(root_hwnd);
    let zoomed = unsafe { IsZoomed(root_hwnd).as_bool() };
    let items = build_app_window_menu_items(cfg, title, topmost, zoomed);

    let Some(cmd) = show_glass_context_menu(device, theme, &items, Some(anchor_px)) else {
        return DesktopMenuOutcome::None;
    };

    match cmd {
        CMD_APP_CUT => {
            send_hotkey_to_window(root_hwnd, b'X' as u16, true, false, false);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_APP_COPY => {
            send_hotkey_to_window(root_hwnd, b'C' as u16, true, false, false);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_APP_PASTE => {
            send_hotkey_to_window(root_hwnd, b'V' as u16, true, false, false);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_APP_UNDO => {
            send_hotkey_to_window(root_hwnd, b'Z' as u16, true, false, false);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_APP_SELECT_ALL => {
            send_hotkey_to_window(root_hwnd, b'A' as u16, true, false, false);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_WIN_TOPMOST => {
            toggle_window_topmost(root_hwnd);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_WIN_MAXIMIZE => {
            toggle_window_maximize(root_hwnd);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_WIN_MINIMIZE => {
            unsafe {
                let _ = ShowWindow(root_hwnd, SW_MINIMIZE);
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_WIN_CENTER => {
            center_window_on_monitor(root_hwnd);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_WIN_CLOSE => {
            unsafe {
                let _ = PostMessageW(root_hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_TOOL_SCREENSHOT => {
            shell_open_target("ms-screenclip:");
            DesktopMenuOutcome::HandledLocally
        }
        CMD_TOOL_CLIPBOARD_HIST => {
            send_hotkey_to_window(root_hwnd, b'V' as u16, false, false, true);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_TOOL_TERMINAL => {
            let dir = user_desktop_dir();
            open_terminal_in_dir(&dir);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_TOOL_TASKMGR => {
            let _ = Command::new("taskmgr.exe").spawn();
            DesktopMenuOutcome::HandledLocally
        }
        CMD_NEXT_WALLPAPER => DesktopMenuOutcome::NextWallpaper,
        CMD_MINIGLASS_SETTINGS => DesktopMenuOutcome::OpenSettings,
        CMD_TOOL_COLOR_PICKER => DesktopMenuOutcome::OpenColorPicker,
        CMD_TOOL_FOCUS_MODE => DesktopMenuOutcome::ToggleFocusMode,
        CMD_CLASSIC_WINDOWS_MENU => {
            replay_native_right_click(anchor_px);
            DesktopMenuOutcome::HandledLocally
        }
        c if c >= CMD_THEME_BASE && (c - CMD_THEME_BASE) < ThemeId::all().len() as u32 => {
            DesktopMenuOutcome::SetTheme(ThemeId::all()[(c - CMD_THEME_BASE) as usize])
        }
        _ => DesktopMenuOutcome::None,
    }
}

fn build_desktop_empty_menu_items(
    cfg: &MiniGlassConfig,
    icons_visible: bool,
    has_clip: bool,
) -> Vec<MenuItem> {
    let lang = cfg.language;
    let new_items = vec![
        MenuItem::action(CMD_NEW_FOLDER, tr(lang, "context_menu.new_folder")).with_icon(MenuIcon::Folder),
        MenuItem::action(CMD_NEW_TEXT_DOC, "New Text Document").with_icon(MenuIcon::FileText),
    ];

    let view_items = vec![
        MenuItem::action(CMD_VIEW_TOGGLE_ICONS, "Show Desktop Icons")
            .with_icon(MenuIcon::Eye)
            .checked(icons_visible),
        MenuItem::separator(),
        MenuItem::action(CMD_VIEW_LARGE, "Large Icons"),
        MenuItem::action(CMD_VIEW_MEDIUM, "Medium Icons"),
        MenuItem::action(CMD_VIEW_SMALL, "Small Icons"),
        MenuItem::separator(),
        MenuItem::action(CMD_VIEW_AUTO_ARRANGE, "Auto Arrange Icons"),
        MenuItem::action(CMD_VIEW_ALIGN_GRID, "Align Icons to Grid"),
    ];

    let sort_items = vec![
        MenuItem::action(CMD_SORT_NAME, "Name"),
        MenuItem::action(CMD_SORT_SIZE, "Size"),
        MenuItem::action(CMD_SORT_TYPE, "Item Type"),
        MenuItem::action(CMD_SORT_DATE, "Date Modified"),
    ];

    let add_widget_items: Vec<MenuItem> = DESKTOP_WIDGET_KINDS
        .iter()
        .enumerate()
        .map(|(i, k)| {
            MenuItem::action(
                CMD_ADD_WIDGET_BASE + i as u32,
                localized_desktop_widget_name(*k, lang),
            )
            .with_icon(MenuIcon::Widgets)
        })
        .collect();

    let customize_items = vec![
        MenuItem::action(CMD_NEXT_WALLPAPER, tr(lang, "wallpaper.next"))
            .with_icon(MenuIcon::Wallpaper),
        MenuItem::action(CMD_PREV_WALLPAPER, tr(lang, "common.back"))
            .with_icon(MenuIcon::Wallpaper),
        MenuItem::action(CMD_EXCLUDE_WALLPAPER, "Exclude Current Wallpaper from Rotation")
            .with_icon(MenuIcon::Eye)
            .enabled(cfg.wallpaper.enabled),
        MenuItem::separator(),
        MenuItem::action(CMD_TOGGLE_EDIT_WIDGETS, tr(lang, "tray.toggle_widget_edit"))
            .with_icon(MenuIcon::Edit)
            .checked(cfg.widgets.edit_mode),
        MenuItem::submenu(tr(lang, "widgets.add_widget"), add_widget_items)
            .with_icon(MenuIcon::Plus),
        MenuItem::separator(),
        MenuItem::action(CMD_PREVIEW_SCREENSAVER, tr(lang, "screensaver.preview"))
            .with_icon(MenuIcon::Sparkles),
    ];

    let mut items = Vec::with_capacity(22);
    items.push(MenuItem::header("Desktop · MiniGlass"));
    items.push(MenuItem::separator());
    if cfg.context_menu.show_manage_section {
        items.push(MenuItem::submenu(tr(lang, "common.add"), new_items).with_icon(MenuIcon::Plus));
    }
    if cfg.context_menu.show_clipboard_section {
        items.push(
            MenuItem::action(CMD_ITEM_PASTE, tr(lang, "context_menu.paste"))
                .with_icon(MenuIcon::Paste)
                .with_shortcut("Ctrl+V")
                .enabled(has_clip),
        );
    }
    if cfg.context_menu.show_manage_section {
        items.push(
            MenuItem::action(CMD_REFRESH_DESKTOP, tr(lang, "context_menu.refresh"))
                .with_icon(MenuIcon::Refresh),
        );
        items.push(MenuItem::submenu("View", view_items).with_icon(MenuIcon::Eye));
        items.push(MenuItem::submenu("Sort By", sort_items).with_icon(MenuIcon::Sort));
    }
    if cfg.context_menu.show_tools_section {
        items.push(MenuItem::separator());
        items.push(MenuItem::action(CMD_OPEN_TERMINAL, "Open in Terminal").with_icon(MenuIcon::Terminal));
        items.push(MenuItem::action(CMD_OPEN_FOLDER, "Open Desktop Folder").with_icon(MenuIcon::Folder));
        items.push(MenuItem::action(CMD_DISPLAY_SETTINGS, "Display Settings").with_icon(MenuIcon::Monitor));
        items.push(MenuItem::action(CMD_PERSONALIZE, "Personalize").with_icon(MenuIcon::Palette));
    }
    if cfg.context_menu.show_miniglass_section {
        items.push(MenuItem::separator());
        items.push(
            MenuItem::action(CMD_TOOL_COLOR_PICKER, tr(lang, "context_menu.color_picker"))
                .with_icon(MenuIcon::Palette),
        );
        items.push(
            MenuItem::action(CMD_TOOL_FOCUS_MODE, tr(lang, "context_menu.focus_mode"))
                .with_icon(MenuIcon::Sparkles),
        );
        items.push(
            MenuItem::submenu(tr(lang, "widgets.title"), customize_items)
                .with_icon(MenuIcon::Widgets),
        );
        items.push(
            MenuItem::submenu(tr(lang, "settings.tab.themes"), make_theme_submenu(cfg))
                .with_icon(MenuIcon::Palette),
        );
        items.push(
            MenuItem::action(CMD_MINIGLASS_SETTINGS, tr(lang, "tray.open_settings"))
                .with_icon(MenuIcon::Settings),
        );
    }
    if cfg.context_menu.show_classic_fallback {
        items.push(MenuItem::separator());
        items.push(
            MenuItem::action(CMD_CLASSIC_WINDOWS_MENU, tr(lang, "context_menu.classic_menu"))
                .with_icon(MenuIcon::More)
                .with_shortcut("Shift+RClick"),
        );
    }
    cleanup_separators(items)
}

fn show_desktop_empty_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    cfg: &MiniGlassConfig,
    anchor_px: [i32; 2],
) -> DesktopMenuOutcome {
    let (_, listview_opt) = find_desktop_defview_and_listview();
    let icons_visible = listview_opt.is_some_and(|lv| unsafe { IsWindowVisible(lv).as_bool() });
    let has_clip = clipboard_has_files();
    let items = build_desktop_empty_menu_items(cfg, icons_visible, has_clip);

    let Some(cmd) = show_glass_context_menu(device, theme, &items, Some(anchor_px)) else {
        return DesktopMenuOutcome::None;
    };

    match cmd {
        CMD_NEW_FOLDER => {
            let dir = user_desktop_dir();
            let target = unique_desktop_entry_name(&dir, "New Folder", None);
            if std::fs::create_dir_all(&target).is_ok() {
                let w = to_wide_z(target.as_os_str());
                unsafe {
                    SHChangeNotify(SHCNE_MKDIR, SHCNF_PATHW, Some(w.as_ptr() as *const _), None);
                }
                if let Some(wake) = current_wake_event() {
                    unsafe {
                        let _ = SetEvent(wake);
                    }
                }
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_NEW_TEXT_DOC => {
            let dir = user_desktop_dir();
            let target = unique_desktop_entry_name(&dir, "New Text Document", Some("txt"));
            if std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&target)
                .is_ok()
            {
                let w = to_wide_z(target.as_os_str());
                unsafe {
                    SHChangeNotify(SHCNE_CREATE, SHCNF_PATHW, Some(w.as_ptr() as *const _), None);
                }
                if let Some(wake) = current_wake_event() {
                    unsafe {
                        let _ = SetEvent(wake);
                    }
                }
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_ITEM_PASTE => {
            let dir = user_desktop_dir();
            paste_clipboard_files_to_dir(&dir);
            if let Some(wake) = current_wake_event() {
                unsafe {
                    let _ = SetEvent(wake);
                }
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_REFRESH_DESKTOP => {
            send_defview_cmd(0x7103);
            if let Some(wake) = current_wake_event() {
                unsafe {
                    let _ = SetEvent(wake);
                }
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_VIEW_TOGGLE_ICONS => {
            send_defview_cmd(0x7402);
            if let Some(wake) = current_wake_event() {
                unsafe {
                    let _ = SetEvent(wake);
                }
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_VIEW_LARGE => {
            send_defview_cmd(0x704D);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_VIEW_MEDIUM => {
            send_defview_cmd(0x704E);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_VIEW_SMALL => {
            send_defview_cmd(0x704F);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_VIEW_AUTO_ARRANGE => {
            send_defview_cmd(0x7071);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_VIEW_ALIGN_GRID => {
            send_defview_cmd(0x7074);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_SORT_NAME => {
            send_defview_cmd(0x7051);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_SORT_SIZE => {
            send_defview_cmd(0x7052);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_SORT_TYPE => {
            send_defview_cmd(0x7053);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_SORT_DATE => {
            send_defview_cmd(0x7054);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_OPEN_TERMINAL => {
            let dir = user_desktop_dir();
            open_terminal_in_dir(&dir);
            DesktopMenuOutcome::HandledLocally
        }
        CMD_OPEN_FOLDER => {
            let dir = user_desktop_dir();
            shell_open_target(&dir.to_string_lossy());
            DesktopMenuOutcome::HandledLocally
        }
        CMD_NEXT_WALLPAPER => DesktopMenuOutcome::NextWallpaper,
        CMD_PREV_WALLPAPER => DesktopMenuOutcome::PrevWallpaper,
        CMD_EXCLUDE_WALLPAPER => DesktopMenuOutcome::ExcludeCurrentWallpaper,
        CMD_TOGGLE_EDIT_WIDGETS => DesktopMenuOutcome::ToggleWidgetEdit,
        CMD_PREVIEW_SCREENSAVER => DesktopMenuOutcome::PreviewScreensaver,
        CMD_DISPLAY_SETTINGS => {
            shell_open_target("ms-settings:display");
            DesktopMenuOutcome::HandledLocally
        }
        CMD_PERSONALIZE => {
            shell_open_target("ms-settings:personalization");
            DesktopMenuOutcome::HandledLocally
        }
        CMD_MINIGLASS_SETTINGS => DesktopMenuOutcome::OpenSettings,
        CMD_TOOL_COLOR_PICKER => DesktopMenuOutcome::OpenColorPicker,
        CMD_TOOL_FOCUS_MODE => DesktopMenuOutcome::ToggleFocusMode,
        CMD_CLASSIC_WINDOWS_MENU => {
            replay_native_right_click(anchor_px);
            DesktopMenuOutcome::HandledLocally
        }
        c if c >= CMD_ADD_WIDGET_BASE
            && (c - CMD_ADD_WIDGET_BASE) < DESKTOP_WIDGET_KINDS.len() as u32 =>
        {
            DesktopMenuOutcome::AddWidget(DESKTOP_WIDGET_KINDS[(c - CMD_ADD_WIDGET_BASE) as usize])
        }
        c if c >= CMD_THEME_BASE && (c - CMD_THEME_BASE) < ThemeId::all().len() as u32 => {
            DesktopMenuOutcome::SetTheme(ThemeId::all()[(c - CMD_THEME_BASE) as usize])
        }
        _ => DesktopMenuOutcome::None,
    }
}

pub fn cleanup_separators(items: Vec<MenuItem>) -> Vec<MenuItem> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if matches!(item, MenuItem::Separator)
            && (out.is_empty() || matches!(out.last(), Some(MenuItem::Separator)))
        {
            continue;
        }
        out.push(item);
    }
    while matches!(out.last(), Some(MenuItem::Separator)) {
        out.pop();
    }
    out
}

pub fn show_context_menu_for_trigger(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    cfg: &MiniGlassConfig,
    trigger: ContextMenuTrigger,
) -> DesktopMenuOutcome {
    match resolve_context_target(trigger) {
        ContextTarget::DesktopEmpty => {
            show_desktop_empty_menu(device, theme, cfg, trigger.anchor_px)
        }
        ContextTarget::DesktopItem { path, root_hwnd } => {
            show_file_items_menu(device, theme, cfg, trigger.anchor_px, &[path], root_hwnd)
        }
        ContextTarget::ExplorerItems { paths, root_hwnd } => {
            show_file_items_menu(device, theme, cfg, trigger.anchor_px, &paths, root_hwnd)
        }
        ContextTarget::ExplorerBackground { folder, root_hwnd } => {
            show_explorer_bg_menu(device, theme, cfg, trigger.anchor_px, &folder, root_hwnd)
        }
        ContextTarget::AppWindow { root_hwnd, title } => {
            show_app_window_menu(device, theme, cfg, trigger.anchor_px, root_hwnd, &title)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_desktop_entry_name_increments_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "miniglass_desktop_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp test dir");

        let p1 = unique_desktop_entry_name(&dir, "New Folder", None);
        assert_eq!(p1.file_name().unwrap().to_str().unwrap(), "New Folder");
        std::fs::create_dir(&p1).unwrap();

        let p2 = unique_desktop_entry_name(&dir, "New Folder", None);
        assert_eq!(p2.file_name().unwrap().to_str().unwrap(), "New Folder (2)");

        let f1 = unique_desktop_entry_name(&dir, "New Text Document", Some("txt"));
        assert_eq!(
            f1.file_name().unwrap().to_str().unwrap(),
            "New Text Document.txt"
        );
        std::fs::write(&f1, "").unwrap();

        let f2 = unique_desktop_entry_name(&dir, "New Text Document", Some("txt"));
        assert_eq!(
            f2.file_name().unwrap().to_str().unwrap(),
            "New Text Document (2).txt"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn point_in_any_icon_rect_detects_icon_vs_empty_space() {
        let rects = vec![
            RECT {
                left: 12,
                top: 16,
                right: 96,
                bottom: 108,
            },
            RECT {
                left: 12,
                top: 120,
                right: 96,
                bottom: 210,
            },
        ];
        assert!(point_in_any_icon_rect(&rects, POINT { x: 40, y: 50 }));
        assert!(point_in_any_icon_rect(&rects, POINT { x: 50, y: 150 }));
        assert!(!point_in_any_icon_rect(&rects, POINT { x: 400, y: 300 }));
        assert!(!point_in_any_icon_rect(&rects, POINT { x: 40, y: 114 }));
    }

    #[test]
    fn hdrop_buffer_encodes_dropfiles_header_and_double_null_wide_paths() {
        let paths = vec![PathBuf::from(r"C:\Temp\a.txt"), PathBuf::from(r"C:\Temp\b.zip")];
        let bytes = build_hdrop_bytes(&paths);
        let hdr = std::mem::size_of::<DROPFILES>();
        assert!(bytes.len() > hdr + 10);
        let p_files = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
        assert_eq!(p_files, hdr);
        assert_eq!(&bytes[bytes.len() - 4..], &[0, 0, 0, 0]);
    }

    #[test]
    fn archive_and_scope_classification_rules_work() {
        assert!(!should_intercept_for_scope(ContextMenuScope::SystemWide, false, false, true, false));
        assert!(!should_intercept_for_scope(ContextMenuScope::SystemWide, false, false, false, true));
        assert!(should_intercept_for_scope(ContextMenuScope::SystemWide, false, false, false, false));
        assert!(!should_intercept_for_scope(ContextMenuScope::DesktopOnly, false, true, false, false));
        assert!(should_intercept_for_scope(ContextMenuScope::DesktopAndExplorer, false, true, false, false));
        assert!(!should_intercept_for_scope(ContextMenuScope::DesktopAndExplorer, false, false, false, false));

        assert!(is_run_as_admin_supported(Path::new(r"C:\Tools\app.exe")));
        assert!(!is_run_as_admin_supported(Path::new(r"C:\Docs\notes.txt")));
        assert!(!is_archive_path(Path::new(r"C:\NonExistent\pack.zip")));
    }

    #[test]
    fn context_menu_category_filters_and_cleanup_separators_work() {
        let mut cfg = MiniGlassConfig::default();
        cfg.context_menu.show_clipboard_section = false;
        cfg.context_menu.show_tools_section = false;
        cfg.context_menu.show_classic_fallback = false;
        let built = build_app_window_menu_items(&cfg, "Notepad", false, false);
        assert!(built.iter().any(|m| matches!(m, MenuItem::Submenu { label, .. } if label == "Window")));
        assert!(built.iter().any(|m| matches!(m, MenuItem::Submenu { label, .. } if label == "MiniGlass")));
        assert!(!built.iter().any(|m| matches!(m, MenuItem::Submenu { label, .. } if label == "Edit & Clipboard")));
        assert!(!built.iter().any(|m| matches!(m, MenuItem::Submenu { label, .. } if label == "Quick Tools")));
        assert!(!built.iter().any(|m| matches!(m, MenuItem::Action { id, .. } if *id == CMD_CLASSIC_WINDOWS_MENU)));
        assert!(!matches!(built.last(), Some(MenuItem::Separator)));

        let cleaned = cleanup_separators(vec![
            MenuItem::separator(),
            MenuItem::header("Head"),
            MenuItem::separator(),
            MenuItem::separator(),
            MenuItem::action(1, "One"),
            MenuItem::separator(),
        ]);
        assert_eq!(cleaned.len(), 3);
        assert!(matches!(cleaned[0], MenuItem::Header(_)));
        assert!(matches!(cleaned[1], MenuItem::Separator));
        assert!(matches!(cleaned[2], MenuItem::Action { .. }));
    }

    #[test]
    fn app_window_menu_localizes_action_labels_across_languages() {
        let es_cfg = MiniGlassConfig {
            language: Language::Es,
            ..Default::default()
        };
        let es_items = build_app_window_menu_items(&es_cfg, "Editor", false, false);
        assert!(es_items.iter().any(|m| matches!(
            m,
            MenuItem::Action { id, label, .. }
            if *id == CMD_CLASSIC_WINDOWS_MENU && label == tr(Language::Es, "context_menu.classic_menu")
        )));
        let has_es_close = es_items.iter().any(|m| match m {
            MenuItem::Submenu { items, .. } => items.iter().any(|c| matches!(
                c,
                MenuItem::Action { id, label, .. }
                if *id == CMD_WIN_CLOSE && label == tr(Language::Es, "dock.close_window")
            )),
            _ => false,
        });
        assert!(has_es_close);
    }

    #[test]
    fn desktop_and_app_menus_include_color_picker_and_focus_mode() {
        let cfg = MiniGlassConfig {
            language: Language::Es,
            ..Default::default()
        };
        let desktop_items = build_desktop_empty_menu_items(&cfg, true, false);
        assert!(desktop_items.iter().any(|m| matches!(
            m,
            MenuItem::Action { id, label, .. }
            if *id == CMD_TOOL_COLOR_PICKER && label == tr(Language::Es, "context_menu.color_picker")
        )));
        assert!(desktop_items.iter().any(|m| matches!(
            m,
            MenuItem::Action { id, label, .. }
            if *id == CMD_TOOL_FOCUS_MODE && label == tr(Language::Es, "context_menu.focus_mode")
        )));

        let app_items = build_app_window_menu_items(&cfg, "Browser", false, false);
        let has_tools_picker = app_items.iter().any(|m| match m {
            MenuItem::Submenu { items, .. } => items.iter().any(|c| matches!(
                c,
                MenuItem::Action { id, .. } if *id == CMD_TOOL_COLOR_PICKER
            )),
            _ => false,
        });
        let has_tools_focus = app_items.iter().any(|m| match m {
            MenuItem::Submenu { items, .. } => items.iter().any(|c| matches!(
                c,
                MenuItem::Action { id, .. } if *id == CMD_TOOL_FOCUS_MODE
            )),
            _ => false,
        });
        assert!(has_tools_picker);
        assert!(has_tools_focus);
    }
}
