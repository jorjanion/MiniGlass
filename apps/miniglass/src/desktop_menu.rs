use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use miniglass_core::{MiniGlassConfig, ThemeId, WidgetKind};
use miniglass_render::{
    show_glass_context_menu, GlassMenuTheme, MenuIcon, MenuItem, RenderDevice,
};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, TreeScope_Children,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEINPUT, VK_LWIN, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_PublicDesktop, SHChangeNotify, SHGetKnownFolderPath, ShellExecuteW,
    KF_FLAG_DEFAULT, SHCNE_CREATE, SHCNE_MKDIR, SHCNF_PATHW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, EnumWindows, FindWindowExW, FindWindowW, GetClassNameW, GetParent,
    IsWindowVisible, PostMessageW, SetCursorPos, SetWindowsHookExW, UnhookWindowsHookEx,
    WindowFromPoint, HHOOK, MSLLHOOKSTRUCT, SW_SHOWNORMAL, WH_MOUSE_LL, WM_COMMAND,
    WM_LBUTTONUP, WM_NULL, WM_RBUTTONDOWN, WM_RBUTTONUP,
};

const LLMHF_INJECTED: u32 = 0x0000_0001;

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
}

static HOOK_ENABLED: AtomicBool = AtomicBool::new(false);
static CAPTURED_DOWN: AtomicBool = AtomicBool::new(false);
static CAPTURED_AT_MS: AtomicU64 = AtomicU64::new(0);
static HOOK_HANDLE: AtomicIsize = AtomicIsize::new(0);
static HOST_HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static CACHE_WAKE_HANDLE: AtomicIsize = AtomicIsize::new(0);
static TRIGGER_TX: LazyLock<Mutex<Option<mpsc::Sender<[i32; 2]>>>> =
    LazyLock::new(|| Mutex::new(None));
static DESKTOP_ICON_RECTS: LazyLock<Mutex<Vec<RECT>>> = LazyLock::new(|| Mutex::new(Vec::new()));
static BOOT_INSTANT: LazyLock<Instant> = LazyLock::new(Instant::now);

pub struct DesktopContextHookGuard {
    worker_stop: std::sync::Arc<AtomicBool>,
    worker_thread: Option<std::thread::JoinHandle<()>>,
}

impl DesktopContextHookGuard {
    pub fn install(
        enabled: bool,
        host_hwnd: HWND,
        tx: mpsc::Sender<[i32; 2]>,
    ) -> anyhow::Result<Self> {
        let _ = *BOOT_INSTANT;
        if let Ok(mut guard) = TRIGGER_TX.lock() {
            *guard = Some(tx);
        }
        HOST_HWND_RAW.store(host_hwnd.0 as isize, Ordering::Release);
        HOOK_ENABLED.store(enabled, Ordering::Release);
        CAPTURED_DOWN.store(false, Ordering::Release);

        let wake_event = unsafe { CreateEventW(None, false, false, None)? };
        CACHE_WAKE_HANDLE.store(wake_event.0 as isize, Ordering::Release);

        let worker_stop = std::sync::Arc::new(AtomicBool::new(false));
        let stop_flag = worker_stop.clone();
        let wake_raw = wake_event.0 as isize;
        let worker_thread = std::thread::Builder::new()
            .name("miniglass-desktop-icons".into())
            .spawn(move || desktop_icon_cache_worker(stop_flag, wake_raw))
            .ok();

        unsafe {
            let h = SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), None, 0)?;
            HOOK_HANDLE.store(h.0 as isize, Ordering::Release);
        }

        if let Some(wake) = current_wake_event() {
            unsafe {
                let _ = SetEvent(wake);
            }
        }

        Ok(Self {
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
}

impl Drop for DesktopContextHookGuard {
    fn drop(&mut self) {
        HOOK_ENABLED.store(false, Ordering::SeqCst);
        CAPTURED_DOWN.store(false, Ordering::SeqCst);
        let raw_hook = HOOK_HANDLE.swap(0, Ordering::AcqRel);
        if raw_hook != 0 {
            unsafe {
                let _ = UnhookWindowsHookEx(HHOOK(raw_hook as *mut _));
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
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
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

pub fn point_in_any_icon_rect(rects: &[RECT], pt: POINT) -> bool {
    rects
        .iter()
        .any(|r| pt.x >= r.left && pt.x <= r.right && pt.y >= r.top && pt.y <= r.bottom)
}

fn is_point_on_empty_desktop(pt: POINT) -> bool {
    let hwnd = unsafe { WindowFromPoint(pt) };
    let (is_desktop, check_icons) = is_desktop_window(hwnd);
    if !is_desktop {
        return false;
    }
    if check_icons {
        let Ok(rects) = DESKTOP_ICON_RECTS.try_lock() else {
            return false;
        };
        if point_in_any_icon_rect(&rects, pt) {
            return false;
        }
    }
    true
}

fn modifier_blocks_interception() -> bool {
    unsafe {
        (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0
            || (GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0
    }
}

unsafe extern "system" fn ll_mouse_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && HOOK_ENABLED.load(Ordering::Relaxed) {
        let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        if (ms.flags & LLMHF_INJECTED) == 0 {
            let msg = wparam.0 as u32;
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
                    if !modifier_blocks_interception() && is_point_on_empty_desktop(ms.pt) {
                        CAPTURED_DOWN.store(true, Ordering::Release);
                        CAPTURED_AT_MS.store(now_ms(), Ordering::Release);
                        return LRESULT(1);
                    }
                    CAPTURED_DOWN.store(false, Ordering::Release);
                }
                WM_RBUTTONUP if CAPTURED_DOWN.swap(false, Ordering::AcqRel) => {
                    let age_ms = now_ms().saturating_sub(CAPTURED_AT_MS.load(Ordering::Acquire));
                    if age_ms <= 3000 {
                        if let Ok(guard) = TRIGGER_TX.try_lock() {
                            if let Some(tx) = guard.as_ref() {
                                let _ = tx.send([ms.pt.x, ms.pt.y]);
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
    if Command::new("wt.exe")
        .arg("-d")
        .arg(dir)
        .spawn()
        .is_ok()
    {
        return;
    }
    let dir_esc = dir.to_string_lossy().replace('\'', "''");
    let _ = Command::new("powershell.exe")
        .args(["-NoExit", "-Command", &format!("Set-Location '{dir_esc}'")])
        .spawn();
}

fn replay_native_desktop_right_click(anchor_px: [i32; 2]) {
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

const DESKTOP_WIDGET_KINDS: [WidgetKind; 7] = [
    WidgetKind::MediaPlayer,
    WidgetKind::ClockCalendar,
    WidgetKind::TodoNotes,
    WidgetKind::Calculator,
    WidgetKind::AlarmStopwatch,
    WidgetKind::SystemMonitor,
    WidgetKind::Battery,
];

pub fn show_desktop_context_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    cfg: &MiniGlassConfig,
    anchor_px: [i32; 2],
) -> DesktopMenuOutcome {
    let (_, listview_opt) = find_desktop_defview_and_listview();
    let icons_visible = listview_opt
        .is_some_and(|lv| unsafe { IsWindowVisible(lv).as_bool() });

    let new_items = vec![
        MenuItem::action(CMD_NEW_FOLDER, "New Folder").with_icon(MenuIcon::Folder),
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
            MenuItem::action(CMD_ADD_WIDGET_BASE + i as u32, k.display_name())
                .with_icon(MenuIcon::Widgets)
        })
        .collect();

    let customize_items = vec![
        MenuItem::action(CMD_NEXT_WALLPAPER, "Next Wallpaper").with_icon(MenuIcon::Wallpaper),
        MenuItem::action(CMD_PREV_WALLPAPER, "Previous Wallpaper").with_icon(MenuIcon::Wallpaper),
        MenuItem::action(CMD_EXCLUDE_WALLPAPER, "Exclude Current Wallpaper from Rotation")
            .with_icon(MenuIcon::Eye)
            .enabled(cfg.wallpaper.enabled),
        MenuItem::separator(),
        MenuItem::action(CMD_TOGGLE_EDIT_WIDGETS, "Edit Desktop Widgets")
            .with_icon(MenuIcon::Edit)
            .checked(cfg.widgets.edit_mode),
        MenuItem::submenu("Add Widget", add_widget_items).with_icon(MenuIcon::Plus),
        MenuItem::separator(),
        MenuItem::action(CMD_PREVIEW_SCREENSAVER, "Preview OLED Screensaver")
            .with_icon(MenuIcon::Sparkles),
    ];

    let theme_items: Vec<MenuItem> = ThemeId::all()
        .iter()
        .enumerate()
        .map(|(i, t)| {
            MenuItem::action(CMD_THEME_BASE + i as u32, t.display_name())
                .checked(cfg.theme == *t)
        })
        .collect();

    let items = vec![
        MenuItem::header("Desktop · MiniGlass"),
        MenuItem::separator(),
        MenuItem::submenu("New", new_items).with_icon(MenuIcon::Plus),
        MenuItem::action(CMD_REFRESH_DESKTOP, "Refresh Desktop").with_icon(MenuIcon::Refresh),
        MenuItem::submenu("View", view_items).with_icon(MenuIcon::Eye),
        MenuItem::submenu("Sort By", sort_items).with_icon(MenuIcon::Sort),
        MenuItem::separator(),
        MenuItem::action(CMD_OPEN_TERMINAL, "Open in Terminal").with_icon(MenuIcon::Terminal),
        MenuItem::action(CMD_OPEN_FOLDER, "Open Desktop Folder").with_icon(MenuIcon::Folder),
        MenuItem::separator(),
        MenuItem::submenu("Wallpaper & Widgets", customize_items).with_icon(MenuIcon::Widgets),
        MenuItem::submenu("Theme", theme_items).with_icon(MenuIcon::Palette),
        MenuItem::separator(),
        MenuItem::action(CMD_DISPLAY_SETTINGS, "Display Settings").with_icon(MenuIcon::Monitor),
        MenuItem::action(CMD_PERSONALIZE, "Personalize").with_icon(MenuIcon::Palette),
        MenuItem::action(CMD_MINIGLASS_SETTINGS, "MiniGlass Settings...")
            .with_icon(MenuIcon::Settings),
        MenuItem::separator(),
        MenuItem::action(CMD_CLASSIC_WINDOWS_MENU, "Classic Windows Menu")
            .with_icon(MenuIcon::More)
            .with_shortcut("Shift+RClick"),
    ];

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
            if let Some(wake) = current_wake_event() {
                unsafe {
                    let _ = SetEvent(wake);
                }
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_VIEW_MEDIUM => {
            send_defview_cmd(0x704E);
            if let Some(wake) = current_wake_event() {
                unsafe {
                    let _ = SetEvent(wake);
                }
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_VIEW_SMALL => {
            send_defview_cmd(0x704F);
            if let Some(wake) = current_wake_event() {
                unsafe {
                    let _ = SetEvent(wake);
                }
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_VIEW_AUTO_ARRANGE => {
            send_defview_cmd(0x7071);
            if let Some(wake) = current_wake_event() {
                unsafe {
                    let _ = SetEvent(wake);
                }
            }
            DesktopMenuOutcome::HandledLocally
        }
        CMD_VIEW_ALIGN_GRID => {
            send_defview_cmd(0x7074);
            if let Some(wake) = current_wake_event() {
                unsafe {
                    let _ = SetEvent(wake);
                }
            }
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
        CMD_CLASSIC_WINDOWS_MENU => {
            replay_native_desktop_right_click(anchor_px);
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
}
