use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, Ordering};
use std::sync::mpsc::{self, Sender};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_LCONTROL, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PeekMessageW, PostMessageW, PostThreadMessageW,
    SetWindowsHookExW, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG, PM_NOREMOVE,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_NULL, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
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

        if self.lwin_down && !os_lwin && vk != VK_LWIN.0 {
            self.lwin_down = false;
        }
        if self.rwin_down && !os_rwin && vk != VK_RWIN.0 {
            self.rwin_down = false;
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
                    if other_win_down {
                        // Pressing LWin+RWin together is a combo, not a solo Win tap.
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
static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static WAKE_HWND: AtomicIsize = AtomicIsize::new(0);
static TRIGGER_TX: Lazy<Mutex<Option<Sender<()>>>> = Lazy::new(|| Mutex::new(None));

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
        *HOOK_STATE.lock() = WinKeyStateMachine::default();
        HOOK_ENABLED.store(true, Ordering::SeqCst);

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
                *TRIGGER_TX.lock() = None;
                WAKE_HWND.store(0, Ordering::Release);
                HOOK_INSTALLED.store(false, Ordering::SeqCst);
                return Err(err.into());
            }
        };

        match ready_rx.recv() {
            Ok(Ok(tid)) => Ok(Self {
                tid,
                hook_thread: Some(hook_thread),
            }),
            Ok(Err(err)) => {
                HOOK_ENABLED.store(false, Ordering::SeqCst);
                *TRIGGER_TX.lock() = None;
                WAKE_HWND.store(0, Ordering::Release);
                let _ = hook_thread.join();
                HOOK_INSTALLED.store(false, Ordering::SeqCst);
                Err(err)
            }
            Err(err) => {
                HOOK_ENABLED.store(false, Ordering::SeqCst);
                *TRIGGER_TX.lock() = None;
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
}

impl Drop for WinHotkeyGuard {
    fn drop(&mut self) {
        HOOK_ENABLED.store(false, Ordering::SeqCst);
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
        *TRIGGER_TX.lock() = None;
        HOOK_INSTALLED.store(false, Ordering::SeqCst);
    }
}

unsafe extern "system" fn ll_keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && HOOK_ENABLED.load(Ordering::Relaxed) {
        let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if is_down || is_up {
            let injected = (kb.flags.0 & LLKHF_INJECTED.0) != 0;
            let mode = mode_from_u8(HOOK_MODE.load(Ordering::Relaxed));
            let vk = kb.vkCode as u16;
            let action = {
                let mut state = HOOK_STATE.lock();
                if is_down && !injected {
                    let os_lwin = is_vk_physically_down(VK_LWIN);
                    let os_rwin = is_vk_physically_down(VK_RWIN);
                    let os_alt = is_vk_physically_down(VK_MENU)
                        || is_vk_physically_down(VK_LMENU)
                        || is_vk_physically_down(VK_RMENU);
                    let os_ctrl = is_vk_physically_down(VK_CONTROL)
                        || is_vk_physically_down(VK_LCONTROL)
                        || is_vk_physically_down(VK_RCONTROL);
                    let os_shift = is_vk_physically_down(VK_SHIFT)
                        || is_vk_physically_down(VK_LSHIFT)
                        || is_vk_physically_down(VK_RSHIFT);
                    state.resync_modifiers_on_key_down(
                        vk, os_lwin, os_rwin, os_alt, os_ctrl, os_shift,
                    );
                }
                state.on_key_event(vk, is_down, injected, mode)
            };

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
}
