use std::process::Command;
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::RemoteDesktop::{
    WTSDisconnectSession, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
};
use windows::Win32::System::Shutdown::{
    ExitWindowsEx, LockWorkStation, EWX_LOGOFF, SHTDN_REASON_MAJOR_OTHER,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PowerAction {
    Lock,
    SwitchUser,
    SignOut,
    Sleep,
    Restart,
    ShutDown,
}

impl PowerAction {
    pub fn all() -> [Self; 6] {
        [
            Self::Lock,
            Self::SwitchUser,
            Self::SignOut,
            Self::Sleep,
            Self::Restart,
            Self::ShutDown,
        ]
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Lock => "lock",
            Self::SwitchUser => "switch_user",
            Self::SignOut => "sign_out",
            Self::Sleep => "sleep",
            Self::Restart => "restart",
            Self::ShutDown => "shutdown",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "lock" => Some(Self::Lock),
            "switch_user" => Some(Self::SwitchUser),
            "sign_out" => Some(Self::SignOut),
            "sleep" => Some(Self::Sleep),
            "restart" => Some(Self::Restart),
            "shutdown" => Some(Self::ShutDown),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Lock => "Lock",
            Self::SwitchUser => "Switch User",
            Self::SignOut => "Sign Out",
            Self::Sleep => "Sleep",
            Self::Restart => "Restart",
            Self::ShutDown => "Shut Down",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Lock => "Lock this PC",
            Self::SwitchUser => "Keep session & switch account",
            Self::SignOut => "Close apps & sign out",
            Self::Sleep => "Suspend to low power",
            Self::Restart => "Close apps & reboot",
            Self::ShutDown => "Close apps & power off",
        }
    }

    pub fn needs_confirmation(self) -> bool {
        matches!(self, Self::SignOut | Self::Restart | Self::ShutDown)
    }

    pub fn is_destructive(self) -> bool {
        matches!(self, Self::Restart | Self::ShutDown)
    }
}

pub fn current_windows_username() -> String {
    std::env::var("USERNAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "User".to_string())
}

pub fn execute_power_action(action: PowerAction) {
    match action {
        PowerAction::Lock => {
            if unsafe { LockWorkStation() }.is_err() {
                let _ = Command::new("rundll32.exe")
                    .args(["user32.dll,LockWorkStation"])
                    .spawn();
            }
        }
        PowerAction::SwitchUser => {
            let ok = unsafe {
                WTSDisconnectSession(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, false)
            }
            .is_ok();
            if !ok {
                let ts_ok = Command::new("tsdiscon.exe").spawn().is_ok();
                if !ts_ok {
                    let _ = unsafe { LockWorkStation() };
                }
            }
        }
        PowerAction::SignOut => {
            crate::taskbar::restore_native_taskbar();
            if unsafe { ExitWindowsEx(EWX_LOGOFF, SHTDN_REASON_MAJOR_OTHER) }.is_err() {
                let _ = Command::new("shutdown.exe").args(["/l"]).spawn();
            }
        }
        PowerAction::Sleep => {
            let ok = unsafe { SetSuspendState(false, false, false) }.as_bool();
            if !ok {
                let _ = Command::new("rundll32.exe")
                    .args(["powrprof.dll,SetSuspendState", "0,1,0"])
                    .spawn();
            }
        }
        PowerAction::Restart => {
            crate::taskbar::restore_native_taskbar();
            let _ = Command::new("shutdown.exe").args(["/r", "/t", "0"]).spawn();
        }
        PowerAction::ShutDown => {
            crate::taskbar::restore_native_taskbar();
            let _ = Command::new("shutdown.exe").args(["/s", "/t", "0"]).spawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_action_ids_roundtrip_and_confirm_flags_match() {
        let all = PowerAction::all();
        assert_eq!(all.len(), 6);
        for act in all {
            assert_eq!(PowerAction::from_id(act.id()), Some(act));
        }
        assert_eq!(PowerAction::from_id("unknown"), None);

        assert!(!PowerAction::Lock.needs_confirmation());
        assert!(!PowerAction::SwitchUser.needs_confirmation());
        assert!(!PowerAction::Sleep.needs_confirmation());
        assert!(PowerAction::SignOut.needs_confirmation());
        assert!(PowerAction::Restart.needs_confirmation());
        assert!(PowerAction::ShutDown.needs_confirmation());
    }
}
