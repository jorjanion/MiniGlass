use once_cell::sync::Lazy;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_LWIN, VK_MENU, VK_RWIN, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG, PM_NOREMOVE, WH_KEYBOARD_LL,
    WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use miniglass_core::config::LauncherHotkeyMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookAction {
    PassThrough,
    TriggerLauncherAndMaskWinMenu(u16),
    TriggerLauncherAndEatKey,
}

#[derive(Debug, Default)]
pub struct WinKeyStateMachine {
    pub win_down: bool,
    pub combo_used: bool,
    pub alt_down: bool,
}

impl WinKeyStateMachine {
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
        let is_alt = vk == VK_MENU.0 || vk == 0xA4 || vk == 0xA5;

        if is_alt {
            self.alt_down = is_down;
        }

        if matches!(mode, LauncherHotkeyMode::AltSpace | LauncherHotkeyMode::Both)
            && self.alt_down
            && vk == VK_SPACE.0
            && is_down
        {
            return HookAction::TriggerLauncherAndEatKey;
        }

        if !matches!(mode, LauncherHotkeyMode::WinKeySolo | LauncherHotkeyMode::Both) {
            return HookAction::PassThrough;
        }

        if is_win {
            if is_down {
                if !self.win_down {
                    self.win_down = true;
                    self.combo_used = false;
                }
                HookAction::PassThrough
            } else {
                let should_trigger = self.win_down && !self.combo_used;
                self.win_down = false;
                self.combo_used = false;
                if should_trigger {
                    HookAction::TriggerLauncherAndMaskWinMenu(vk)
                } else {
                    HookAction::PassThrough
                }
            }
        } else {
            if self.win_down {
                self.combo_used = true;
            }
            HookAction::PassThrough
        }
    }

    pub fn on_mouse_click(&mut self) {
        if self.win_down {
            self.combo_used = true;
        }
    }
}

static HOOK_STATE: Lazy<Mutex<WinKeyStateMachine>> =
    Lazy::new(|| Mutex::new(WinKeyStateMachine::default()));
static HOOK_MODE: Lazy<Mutex<LauncherHotkeyMode>> =
    Lazy::new(|| Mutex::new(LauncherHotkeyMode::WinKeySolo));
static HOOK_ENABLED: AtomicBool = AtomicBool::new(false);
static TRIGGER_TX: Lazy<Mutex<Option<Sender<()>>>> = Lazy::new(|| Mutex::new(None));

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
        *HOOK_MODE.lock() = mode;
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
                let _ = hook_thread.join();
                Err(err)
            }
            Err(err) => {
                HOOK_ENABLED.store(false, Ordering::SeqCst);
                *TRIGGER_TX.lock() = None;
                let _ = hook_thread.join();
                Err(anyhow::anyhow!(
                    "keyboard hook thread exited before signaling readiness: {err}"
                ))
            }
        }
    }

    pub fn set_enabled(&self, enabled: bool, mode: LauncherHotkeyMode) {
        HOOK_ENABLED.store(enabled, Ordering::SeqCst);
        *HOOK_MODE.lock() = mode;
        if !enabled {
            *HOOK_STATE.lock() = WinKeyStateMachine::default();
        }
    }
}

impl Drop for WinHotkeyGuard {
    fn drop(&mut self) {
        HOOK_ENABLED.store(false, Ordering::SeqCst);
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
            let mode = *HOOK_MODE.lock();
            let action = HOOK_STATE
                .lock()
                .on_key_event(kb.vkCode as u16, is_down, injected, mode);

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

                    if let Some(tx) = &*TRIGGER_TX.lock() {
                        let _ = tx.send(());
                    }
                    return LRESULT(1);
                }
                HookAction::TriggerLauncherAndEatKey => {
                    if let Some(tx) = &*TRIGGER_TX.lock() {
                        let _ = tx.send(());
                    }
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
