use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering};
use std::sync::mpsc::{self, Sender, SyncSender};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_LCONTROL, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, EnumWindows, GetClassNameW, GetForegroundWindow, GetMessageW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, PeekMessageW, PostMessageW,
    PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, LLKHF_INJECTED,
    MSG, PM_NOREMOVE, SW_SHOWNORMAL, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_NULL, WM_QUIT,
    WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use miniglass_core::config::LauncherHotkeyMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookAction {
    PassThrough,
    TriggerLauncherAndMaskWinMenu(u16),
    TriggerLauncherAndEatKey,
    EatKey,
}

#[derive(Debug, Default)]
pub struct WinKeyStateMachine {
    pub lwin_down: bool,
    pub rwin_down: bool,
    pub combo_used: bool,
    pub lalt_down: bool,
    pub ralt_down: bool,
    pub lctrl_down: bool,
    pub rctrl_down: bool,
    pub lshift_down: bool,
    pub rshift_down: bool,
    pub eat_next_space_up: bool,
}

impl WinKeyStateMachine {
    pub fn win_down(&self) -> bool {
        self.lwin_down || self.rwin_down
    }

    pub fn alt_down(&self) -> bool {
        self.lalt_down || self.ralt_down
    }

    pub fn ctrl_down(&self) -> bool {
        self.lctrl_down || self.rctrl_down
    }

    pub fn shift_down(&self) -> bool {
        self.lshift_down || self.rshift_down
    }

    /// Reconciles tracked modifier flags with OS async key state on key-down so
    /// missed key-up events across UAC, Lock Screen, or RDP never leave modifiers stuck.
    #[allow(clippy::too_many_arguments)]
    pub fn resync_modifiers_on_key_down(
        &mut self,
        vk: u16,
        os_lwin: bool,
        os_rwin: bool,
        os_alt: bool,
        os_ctrl: bool,
        os_shift: bool,
    ) {
        let is_alt_vk = vk == VK_MENU.0 || vk == VK_LMENU.0 || vk == VK_RMENU.0;
        let is_ctrl_vk = vk == VK_CONTROL.0 || vk == VK_LCONTROL.0 || vk == VK_RCONTROL.0;
        let is_shift_vk = vk == VK_SHIFT.0 || vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0;

        if vk != VK_LWIN.0 {
            if self.lwin_down && !os_lwin {
                self.lwin_down = false;
            } else if !self.lwin_down && os_lwin {
                self.lwin_down = true;
                self.combo_used = true;
            }
        }
        if vk != VK_RWIN.0 {
            if self.rwin_down && !os_rwin {
                self.rwin_down = false;
            } else if !self.rwin_down && os_rwin {
                self.rwin_down = true;
                self.combo_used = true;
            }
        }
        if !self.win_down() {
            self.combo_used = false;
        }
        if self.alt_down() && !os_alt && !is_alt_vk {
            self.lalt_down = false;
            self.ralt_down = false;
        }
        if !is_ctrl_vk {
            if self.ctrl_down() && !os_ctrl {
                self.lctrl_down = false;
                self.rctrl_down = false;
            } else if !self.ctrl_down() && os_ctrl {
                self.lctrl_down = true;
            }
        }
        if !is_shift_vk {
            if self.shift_down() && !os_shift {
                self.lshift_down = false;
                self.rshift_down = false;
            } else if !self.shift_down() && os_shift {
                self.lshift_down = true;
            }
        }
    }

    pub fn on_key_event(
        &mut self,
        vk: u16,
        is_down: bool,
        is_injected: bool,
        mode: LauncherHotkeyMode,
    ) -> HookAction {
        if is_injected {
            return HookAction::PassThrough;
        }

        let is_win = vk == VK_LWIN.0 || vk == VK_RWIN.0;

        match vk {
            x if x == VK_LMENU.0 => self.lalt_down = is_down,
            x if x == VK_RMENU.0 => self.ralt_down = is_down,
            x if x == VK_MENU.0 => {
                self.lalt_down = is_down;
                if !is_down {
                    self.ralt_down = false;
                }
            }
            x if x == VK_LCONTROL.0 => self.lctrl_down = is_down,
            x if x == VK_RCONTROL.0 => self.rctrl_down = is_down,
            x if x == VK_CONTROL.0 => {
                self.lctrl_down = is_down;
                if !is_down {
                    self.rctrl_down = false;
                }
            }
            x if x == VK_LSHIFT.0 => self.lshift_down = is_down,
            x if x == VK_RSHIFT.0 => self.rshift_down = is_down,
            x if x == VK_SHIFT.0 => {
                self.lshift_down = is_down;
                if !is_down {
                    self.rshift_down = false;
                }
            }
            _ => {}
        }

        if vk == VK_SPACE.0 && !is_down && self.eat_next_space_up {
            self.eat_next_space_up = false;
            return HookAction::EatKey;
        }

        if matches!(mode, LauncherHotkeyMode::AltSpace | LauncherHotkeyMode::Both)
            && self.alt_down()
            && !self.ctrl_down()
            && !self.shift_down()
            && !self.win_down()
            && vk == VK_SPACE.0
            && is_down
        {
            if self.eat_next_space_up {
                return HookAction::EatKey;
            }
            self.eat_next_space_up = true;
            return HookAction::TriggerLauncherAndEatKey;
        }

        if !matches!(mode, LauncherHotkeyMode::WinKeySolo | LauncherHotkeyMode::Both) {
            return HookAction::PassThrough;
        }

        if is_win {
            let is_lwin = vk == VK_LWIN.0;
            if is_down {
                let was_this_down = if is_lwin {
                    self.lwin_down
                } else {
                    self.rwin_down
                };
                let other_win_down = if is_lwin {
                    self.rwin_down
                } else {
                    self.lwin_down
                };
                if !was_this_down {
                    if is_lwin {
                        self.lwin_down = true;
                    } else {
                        self.rwin_down = true;
                    }
                    if other_win_down
                        || self.alt_down()
                        || self.ctrl_down()
                        || self.shift_down()
                    {
                        // Pressing Win while another Win or modifier is already held is a combo.
                        self.combo_used = true;
                    } else {
                        self.combo_used = false;
                    }
                }
                HookAction::PassThrough
            } else {
                let was_this_down = if is_lwin {
                    self.lwin_down
                } else {
                    self.rwin_down
                };
                let other_win_down = if is_lwin {
                    self.rwin_down
                } else {
                    self.lwin_down
                };
                let should_trigger = was_this_down && !other_win_down && !self.combo_used;
                if is_lwin {
                    self.lwin_down = false;
                } else {
                    self.rwin_down = false;
                }
                if !other_win_down {
                    self.combo_used = false;
                }
                if should_trigger {
                    HookAction::TriggerLauncherAndMaskWinMenu(vk)
                } else {
                    HookAction::PassThrough
                }
            }
        } else {
            if self.win_down() {
                self.combo_used = true;
            }
            HookAction::PassThrough
        }
    }

    pub fn on_mouse_click(&mut self) {
        if self.win_down() {
            self.combo_used = true;
        }
    }
}

fn mode_to_u8(mode: LauncherHotkeyMode) -> u8 {
    match mode {
        LauncherHotkeyMode::WinKeySolo => 0,
        LauncherHotkeyMode::AltSpace => 1,
        LauncherHotkeyMode::Both => 2,
    }
}

fn mode_from_u8(val: u8) -> LauncherHotkeyMode {
    match val {
        1 => LauncherHotkeyMode::AltSpace,
        2 => LauncherHotkeyMode::Both,
        _ => LauncherHotkeyMode::WinKeySolo,
    }
}

fn is_vk_physically_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
}

static HOOK_STATE: Lazy<Mutex<WinKeyStateMachine>> =
    Lazy::new(|| Mutex::new(WinKeyStateMachine::default()));
static HOOK_MODE: AtomicU8 = AtomicU8::new(0);
static HOOK_ENABLED: AtomicBool = AtomicBool::new(false);
static SCREENCLIP_FALLBACK_ENABLED: AtomicBool = AtomicBool::new(false);
static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static WAKE_HWND: AtomicIsize = AtomicIsize::new(0);
static TRIGGER_TX: Lazy<Mutex<Option<Sender<()>>>> = Lazy::new(|| Mutex::new(None));
static SCREENCLIP_TX: Lazy<Mutex<Option<SyncSender<()>>>> = Lazy::new(|| Mutex::new(None));

/// Returns `true` for a physical `Win+Shift+S` key-down chord without `Ctrl` or `Alt`.
pub fn is_win_shift_s_chord(
    vk: u16,
    is_down: bool,
    is_injected: bool,
    win_down: bool,
    shift_down: bool,
    ctrl_down: bool,
    alt_down: bool,
) -> bool {
    !is_injected && is_down && vk == b'S' as u16 && win_down && shift_down && !ctrl_down && !alt_down
}

unsafe fn query_process_basename(hwnd: HWND) -> Option<String> {
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    if pid == 0 {
        return None;
    }
    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = [0u16; 512];
    let mut size = buf.len() as u32;
    let res = QueryFullProcessImageNameW(
        handle,
        PROCESS_NAME_WIN32,
        windows::core::PWSTR(buf.as_mut_ptr()),
        &mut size,
    );
    let _ = CloseHandle(handle);
    res.ok()?;
    let full = String::from_utf16_lossy(&buf[..size as usize]);
    let name = std::path::Path::new(&full)
        .file_name()
        .and_then(|s| s.to_str())?
        .to_ascii_lowercase();
    Some(name)
}

unsafe fn is_window_screenclip_overlay(hwnd: HWND, is_foreground: bool) -> bool {
    if hwnd.0.is_null() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
        return false;
    }
    let mut cloaked = 0u32;
    if DwmGetWindowAttribute(
        hwnd,
        DWMWA_CLOAKED,
        &mut cloaked as *mut u32 as *mut std::ffi::c_void,
        std::mem::size_of::<u32>() as u32,
    )
    .is_ok()
        && cloaked != 0
    {
        return false;
    }
    let Some(exe) = query_process_basename(hwnd) else {
        return false;
    };
    if matches!(
        exe.as_str(),
        "screenclippinghost.exe" | "snippingtool.exe" | "screensketch.exe"
    ) {
        return true;
    }
    if exe == "shellexperiencehost.exe" {
        let mut cls_buf = [0u16; 96];
        let clen = GetClassNameW(hwnd, &mut cls_buf).clamp(0, cls_buf.len() as i32) as usize;
        let cls = String::from_utf16_lossy(&cls_buf[..clen]);
        if cls == "Windows.UI.Core.CoreWindow" {
            if is_foreground {
                return true;
            }
            let mut wr = RECT::default();
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetWindowRect(hwnd, &mut wr).is_ok()
                && !hmon.is_invalid()
                && GetMonitorInfoW(hmon, &mut mi).as_bool()
            {
                let mr = mi.rcMonitor;
                return wr.left <= mr.left + 1
                    && wr.top <= mr.top + 1
                    && wr.right >= mr.right - 1
                    && wr.bottom >= mr.bottom - 1;
            }
        }
    }
    false
}

unsafe fn is_screenclip_overlay_active() -> bool {
    let fg = GetForegroundWindow();
    if is_window_screenclip_overlay(fg, true) {
        return true;
    }
    struct SearchState {
        fg: HWND,
        found: bool,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let st = &mut *(lparam.0 as *mut SearchState);
        if is_window_screenclip_overlay(hwnd, hwnd == st.fg) {
            st.found = true;
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut state = SearchState { fg, found: false };
    let _ = EnumWindows(Some(enum_proc), LPARAM(&mut state as *mut SearchState as isize));
    state.found
}

fn spawn_screenclip_fallback_thread(rx: mpsc::Receiver<()>) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("miniglass-screenclip-fallback".into())
        .spawn(move || {
            let mut last_fired: Option<Instant> = None;
            while rx.recv().is_ok() {
                if last_fired.is_some_and(|t| t.elapsed() < Duration::from_millis(800)) {
                    continue;
                }
                last_fired = Some(Instant::now());
                std::thread::sleep(Duration::from_millis(240));
                if !SCREENCLIP_FALLBACK_ENABLED.load(Ordering::Acquire) {
                    continue;
                }
                unsafe {
                    if !is_screenclip_overlay_active() {
                        let _ = ShellExecuteW(
                            None,
                            w!("open"),
                            w!("ms-screenclip:"),
                            PCWSTR::null(),
                            PCWSTR::null(),
                            SW_SHOWNORMAL,
                        );
                    }
                }
            }
        })
        .ok()
}

fn notify_trigger() {
    if let Some(tx) = &*TRIGGER_TX.lock() {
        let _ = tx.send(());
    }
    let hwnd_raw = WAKE_HWND.load(Ordering::Acquire);
    if hwnd_raw != 0 {
        unsafe {
            let _ = PostMessageW(
                HWND(hwnd_raw as *mut std::ffi::c_void),
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

/// Notifies the Win-key state machine that a physical mouse button was pressed,
/// cancelling any pending solo Win-key tap (e.g., Win+Click combos).
pub fn notify_mouse_click() {
    if HOOK_ENABLED.load(Ordering::Relaxed) {
        HOOK_STATE.lock().on_mouse_click();
    }
}

pub struct WinHotkeyGuard {
    tid: u32,
    hook_thread: Option<std::thread::JoinHandle<()>>,
    screenclip_thread: Option<std::thread::JoinHandle<()>>,
}

impl WinHotkeyGuard {
    pub fn install(mode: LauncherHotkeyMode, tx: Sender<()>) -> anyhow::Result<Self> {
        if HOOK_INSTALLED
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(anyhow::anyhow!("keyboard hook is already installed"));
        }

        HOOK_MODE.store(mode_to_u8(mode), Ordering::Release);
        *TRIGGER_TX.lock() = Some(tx);
        let (sc_tx, sc_rx) = mpsc::sync_channel::<()>(1);
        *SCREENCLIP_TX.lock() = Some(sc_tx);
        *HOOK_STATE.lock() = WinKeyStateMachine::default();
        HOOK_ENABLED.store(true, Ordering::SeqCst);

        let screenclip_thread = spawn_screenclip_fallback_thread(sc_rx);

        let (ready_tx, ready_rx) = mpsc::sync_channel::<anyhow::Result<u32>>(1);
        let hook_thread = match std::thread::Builder::new()
            .name("miniglass-kbd-hook".into())
            .spawn(move || unsafe {
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);

                let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), None, 0)
                {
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
                SCREENCLIP_FALLBACK_ENABLED.store(false, Ordering::SeqCst);
                *TRIGGER_TX.lock() = None;
                *SCREENCLIP_TX.lock() = None;
                if let Some(h) = screenclip_thread {
                    let _ = h.join();
                }
                WAKE_HWND.store(0, Ordering::Release);
                HOOK_INSTALLED.store(false, Ordering::SeqCst);
                return Err(err.into());
            }
        };

        match ready_rx.recv() {
            Ok(Ok(tid)) => Ok(Self {
                tid,
                hook_thread: Some(hook_thread),
                screenclip_thread,
            }),
            Ok(Err(err)) => {
                HOOK_ENABLED.store(false, Ordering::SeqCst);
                SCREENCLIP_FALLBACK_ENABLED.store(false, Ordering::SeqCst);
                *TRIGGER_TX.lock() = None;
                *SCREENCLIP_TX.lock() = None;
                if let Some(h) = screenclip_thread {
                    let _ = h.join();
                }
                WAKE_HWND.store(0, Ordering::Release);
                let _ = hook_thread.join();
                HOOK_INSTALLED.store(false, Ordering::SeqCst);
                Err(err)
            }
            Err(err) => {
                HOOK_ENABLED.store(false, Ordering::SeqCst);
                SCREENCLIP_FALLBACK_ENABLED.store(false, Ordering::SeqCst);
                *TRIGGER_TX.lock() = None;
                *SCREENCLIP_TX.lock() = None;
                if let Some(h) = screenclip_thread {
                    let _ = h.join();
                }
                WAKE_HWND.store(0, Ordering::Release);
                let _ = hook_thread.join();
                HOOK_INSTALLED.store(false, Ordering::SeqCst);
                Err(anyhow::anyhow!(
                    "keyboard hook thread exited before signaling readiness: {err}"
                ))
            }
        }
    }

    pub fn set_wake_hwnd(&self, hwnd_raw: isize) {
        WAKE_HWND.store(hwnd_raw, Ordering::Release);
    }

    pub fn set_enabled(&self, enabled: bool, mode: LauncherHotkeyMode) {
        HOOK_MODE.store(mode_to_u8(mode), Ordering::Release);
        HOOK_ENABLED.store(enabled, Ordering::SeqCst);
        if !enabled {
            *HOOK_STATE.lock() = WinKeyStateMachine::default();
        }
    }

    pub fn set_screenclip_fallback(&self, enabled: bool) {
        SCREENCLIP_FALLBACK_ENABLED.store(enabled, Ordering::SeqCst);
    }
}

impl Drop for WinHotkeyGuard {
    fn drop(&mut self) {
        HOOK_ENABLED.store(false, Ordering::SeqCst);
        SCREENCLIP_FALLBACK_ENABLED.store(false, Ordering::SeqCst);
        WAKE_HWND.store(0, Ordering::Release);
        *HOOK_STATE.lock() = WinKeyStateMachine::default();
        if self.tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.hook_thread.take() {
            if std::thread::current().id() != handle.thread().id() {
                let _ = handle.join();
            }
        }
        *SCREENCLIP_TX.lock() = None;
        if let Some(handle) = self.screenclip_thread.take() {
            if std::thread::current().id() != handle.thread().id() {
                let _ = handle.join();
            }
        }
        *TRIGGER_TX.lock() = None;
        HOOK_INSTALLED.store(false, Ordering::SeqCst);
    }
}

unsafe extern "system" fn ll_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let hook_enabled = HOOK_ENABLED.load(Ordering::Relaxed);
    let screenclip_enabled = SCREENCLIP_FALLBACK_ENABLED.load(Ordering::Relaxed);
    if code >= 0 && (hook_enabled || screenclip_enabled) {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if is_down || is_up {
            let injected = (kb.flags.0 & LLKHF_INJECTED.0) != 0;
            let mode = mode_from_u8(HOOK_MODE.load(Ordering::Relaxed));
            let vk = kb.vkCode as u16;
            let os_lwin = if is_down && !injected {
                is_vk_physically_down(VK_LWIN)
            } else {
                false
            };
            let os_rwin = if is_down && !injected {
                is_vk_physically_down(VK_RWIN)
            } else {
                false
            };
            let os_alt = if is_down && !injected {
                is_vk_physically_down(VK_MENU)
                    || is_vk_physically_down(VK_LMENU)
                    || is_vk_physically_down(VK_RMENU)
            } else {
                false
            };
            let os_ctrl = if is_down && !injected {
                is_vk_physically_down(VK_CONTROL)
                    || is_vk_physically_down(VK_LCONTROL)
                    || is_vk_physically_down(VK_RCONTROL)
            } else {
                false
            };
            let os_shift = if is_down && !injected {
                is_vk_physically_down(VK_SHIFT)
                    || is_vk_physically_down(VK_LSHIFT)
                    || is_vk_physically_down(VK_RSHIFT)
            } else {
                false
            };

            let (action, trigger_screenclip) = {
                let mut state = HOOK_STATE.lock();
                if is_down && !injected {
                    state.resync_modifiers_on_key_down(
                        vk, os_lwin, os_rwin, os_alt, os_ctrl, os_shift,
                    );
                }
                let action = if hook_enabled {
                    state.on_key_event(vk, is_down, injected, mode)
                } else {
                    HookAction::PassThrough
                };
                let trigger_screenclip = screenclip_enabled
                    && is_win_shift_s_chord(
                        vk,
                        is_down,
                        injected,
                        state.win_down() || os_lwin || os_rwin,
                        state.shift_down() || os_shift,
                        state.ctrl_down() || os_ctrl,
                        state.alt_down() || os_alt,
                    );
                (action, trigger_screenclip)
            };

            if trigger_screenclip {
                if let Some(guard) = SCREENCLIP_TX.try_lock() {
                    if let Some(tx) = guard.as_ref() {
                        let _ = tx.try_send(());
                    }
                }
            }

            match action {
                HookAction::TriggerLauncherAndMaskWinMenu(vk_win) => {
                    // Eat physical Win key-up and inject [0xE8 down, 0xE8 up, Win key-up]
                    // in exact OS input order so Windows sees Win+0xE8 (preventing Start Menu)
                    // and cleanly releases the Win modifier state.
                    let inputs = [
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VIRTUAL_KEY(0xE8),
                                    ..Default::default()
                                },
                            },
                        },
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VIRTUAL_KEY(0xE8),
                                    dwFlags: KEYEVENTF_KEYUP,
                                    ..Default::default()
                                },
                            },
                        },
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VIRTUAL_KEY(vk_win),
                                    dwFlags: KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY,
                                    ..Default::default()
                                },
                            },
                        },
                    ];
                    let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);

                    notify_trigger();
                    return LRESULT(1);
                }
                HookAction::TriggerLauncherAndEatKey => {
                    notify_trigger();
                    return LRESULT(1);
                }
                HookAction::EatKey => {
                    return LRESULT(1);
                }
                HookAction::PassThrough => {}
            }
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_win_tap_triggers_launcher_while_combos_pass_through() {
        let mut sm = WinKeyStateMachine::default();
        let mode = LauncherHotkeyMode::WinKeySolo;

        // 1. Solo Win tap
        assert_eq!(
            sm.on_key_event(VK_LWIN.0, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_LWIN.0, false, false, mode),
            HookAction::TriggerLauncherAndMaskWinMenu(VK_LWIN.0)
        );

        // 2. Win + E combo must NOT trigger launcher
        assert_eq!(
            sm.on_key_event(VK_LWIN.0, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(b'E' as u16, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(b'E' as u16, false, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_LWIN.0, false, false, mode),
            HookAction::PassThrough
        );

        // 3. Win + mouse click cancels solo trigger
        sm.on_key_event(VK_RWIN.0, true, false, mode);
        sm.on_mouse_click();
        assert_eq!(
            sm.on_key_event(VK_RWIN.0, false, false, mode),
            HookAction::PassThrough
        );
    }

    #[test]
    fn alt_space_ignores_ctrl_and_shift_modifiers_and_eats_matching_up() {
        let mut sm = WinKeyStateMachine::default();
        let mode = LauncherHotkeyMode::AltSpace;

        // Ctrl + Alt + Space must pass through
        assert_eq!(
            sm.on_key_event(VK_LCONTROL.0, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_LMENU.0, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_SPACE.0, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_SPACE.0, false, false, mode),
            HookAction::PassThrough
        );
        sm.on_key_event(VK_LCONTROL.0, false, false, mode);

        // Shift + Alt + Space must pass through
        sm.on_key_event(VK_LSHIFT.0, true, false, mode);
        assert_eq!(
            sm.on_key_event(VK_SPACE.0, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_SPACE.0, false, false, mode),
            HookAction::PassThrough
        );
        sm.on_key_event(VK_LSHIFT.0, false, false, mode);

        // Clean Alt + Space triggers on down and eats matching up
        assert_eq!(
            sm.on_key_event(VK_SPACE.0, true, false, mode),
            HookAction::TriggerLauncherAndEatKey
        );
        // Key repeat while held is eaten without re-triggering
        assert_eq!(
            sm.on_key_event(VK_SPACE.0, true, false, mode),
            HookAction::EatKey
        );
        assert_eq!(
            sm.on_key_event(VK_SPACE.0, false, false, mode),
            HookAction::EatKey
        );
        sm.on_key_event(VK_LMENU.0, false, false, mode);

        // Subsequent Space key-up passes through
        assert_eq!(
            sm.on_key_event(VK_SPACE.0, false, false, mode),
            HookAction::PassThrough
        );
    }

    #[test]
    fn overlapping_lwin_and_rwin_does_not_trigger_solo_win_tap() {
        let mut sm = WinKeyStateMachine::default();
        let mode = LauncherHotkeyMode::WinKeySolo;

        assert_eq!(
            sm.on_key_event(VK_LWIN.0, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_RWIN.0, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_RWIN.0, false, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_LWIN.0, false, false, mode),
            HookAction::PassThrough
        );

        // Next clean solo RWin tap still works properly.
        assert_eq!(
            sm.on_key_event(VK_RWIN.0, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_RWIN.0, false, false, mode),
            HookAction::TriggerLauncherAndMaskWinMenu(VK_RWIN.0)
        );
    }

    #[test]
    fn resync_clears_stuck_modifiers_after_missed_key_up() {
        let mut sm = WinKeyStateMachine::default();
        let mode = LauncherHotkeyMode::Both;

        sm.on_key_event(VK_LMENU.0, true, false, mode);
        sm.on_key_event(VK_LWIN.0, true, false, mode);
        assert!(sm.alt_down());
        assert!(sm.win_down());

        // OS reports all modifiers released (e.g. after UAC/Lock Screen/RDP)
        sm.resync_modifiers_on_key_down(VK_SPACE.0, false, false, false, false, false);
        assert!(!sm.alt_down());
        assert!(!sm.win_down());
        assert_eq!(
            sm.on_key_event(VK_SPACE.0, true, false, mode),
            HookAction::PassThrough
        );
    }

    #[test]
    fn notify_mouse_click_suppresses_pending_solo_win_tap() {
        let mode = LauncherHotkeyMode::WinKeySolo;

        *HOOK_STATE.lock() = WinKeyStateMachine::default();
        HOOK_ENABLED.store(true, Ordering::SeqCst);

        assert_eq!(
            HOOK_STATE.lock().on_key_event(VK_LWIN.0, true, false, mode),
            HookAction::PassThrough
        );
        notify_mouse_click();
        assert_eq!(
            HOOK_STATE.lock().on_key_event(VK_LWIN.0, false, false, mode),
            HookAction::PassThrough
        );

        // When disabled, notify_mouse_click is a no-op and does not mutate state.
        *HOOK_STATE.lock() = WinKeyStateMachine::default();
        HOOK_ENABLED.store(false, Ordering::SeqCst);
        assert_eq!(
            HOOK_STATE.lock().on_key_event(VK_LWIN.0, true, false, mode),
            HookAction::PassThrough
        );
        notify_mouse_click();
        assert_eq!(
            HOOK_STATE.lock().on_key_event(VK_LWIN.0, false, false, mode),
            HookAction::TriggerLauncherAndMaskWinMenu(VK_LWIN.0)
        );

        *HOOK_STATE.lock() = WinKeyStateMachine::default();
    }

    #[test]
    fn preheld_shift_win_s_passes_through_without_triggering_launcher() {
        let mut sm = WinKeyStateMachine::default();
        let mode = LauncherHotkeyMode::WinKeySolo;

        assert_eq!(
            sm.on_key_event(VK_LSHIFT.0, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_LWIN.0, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(b'S' as u16, true, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_LWIN.0, false, false, mode),
            HookAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(VK_LSHIFT.0, false, false, mode),
            HookAction::PassThrough
        );
    }

    #[test]
    fn is_win_shift_s_chord_matches_only_exact_physical_keydown() {
        assert!(is_win_shift_s_chord(
            b'S' as u16,
            true,
            false,
            true,
            true,
            false,
            false
        ));
        assert!(!is_win_shift_s_chord(
            b'S' as u16,
            false,
            false,
            true,
            true,
            false,
            false
        ));
        assert!(!is_win_shift_s_chord(
            b'S' as u16,
            true,
            true,
            true,
            true,
            false,
            false
        ));
        assert!(!is_win_shift_s_chord(
            b'S' as u16,
            true,
            false,
            true,
            true,
            true,
            false
        ));
        assert!(!is_win_shift_s_chord(
            b'S' as u16,
            true,
            false,
            true,
            true,
            false,
            true
        ));
        assert!(!is_win_shift_s_chord(
            b'E' as u16,
            true,
            false,
            true,
            true,
            false,
            false
        ));
    }

    #[test]
    fn resync_sets_win_down_and_combo_used_when_os_win_held() {
        let mut sm = WinKeyStateMachine::default();
        let mode = LauncherHotkeyMode::WinKeySolo;

        sm.resync_modifiers_on_key_down(b'S' as u16, true, false, false, false, true);
        assert!(sm.lwin_down);
        assert!(sm.win_down());
        assert!(sm.combo_used);
        assert_eq!(
            sm.on_key_event(VK_LWIN.0, false, false, mode),
            HookAction::PassThrough
        );
    }
}
