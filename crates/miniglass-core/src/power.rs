use std::process::Command;
use windows::core::{GUID, PCWSTR};
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, PowerGetActiveScheme, PowerSetActiveScheme, SetSuspendState,
    SYSTEM_POWER_STATUS,
};
use windows::Win32::System::RemoteDesktop::{
    WTSDisconnectSession, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
};
use windows::Win32::System::Shutdown::{
    ExitWindowsEx, LockWorkStation, EWX_LOGOFF, SHTDN_REASON_MAJOR_OTHER,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

// Windows Modern Standby / Power Mode overlay scheme GUIDs
const OVERLAY_BEST_POWER_EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const OVERLAY_BALANCED: GUID = GUID::zeroed();
const OVERLAY_BEST_PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);

// Classic Windows power plan scheme GUIDs
const SCHEME_POWER_SAVER: GUID = GUID::from_u128(0xa1841308_3541_4fab_bc81_f71556f20b4a);
const SCHEME_BALANCED: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
const SCHEME_HIGH_PERFORMANCE: GUID = GUID::from_u128(0x8c5e7fda_e8bf_4a96_9a85_a6e23a8c635c);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PowerPerformanceMode {
    BestPowerEfficiency,
    #[default]
    Balanced,
    BestPerformance,
}

impl PowerPerformanceMode {
    pub fn all() -> [Self; 3] {
        [
            Self::BestPowerEfficiency,
            Self::Balanced,
            Self::BestPerformance,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::BestPowerEfficiency => "Best Power Efficiency",
            Self::Balanced => "Balanced",
            Self::BestPerformance => "Best Performance",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::BestPowerEfficiency => "Extend battery life & reduce background draw",
            Self::Balanced => "Automatic performance and energy balance",
            Self::BestPerformance => "Maximum responsiveness & boost clocks",
        }
    }

    fn overlay_guid(self) -> GUID {
        match self {
            Self::BestPowerEfficiency => OVERLAY_BEST_POWER_EFFICIENCY,
            Self::Balanced => OVERLAY_BALANCED,
            Self::BestPerformance => OVERLAY_BEST_PERFORMANCE,
        }
    }

    fn classic_scheme_guid(self) -> GUID {
        match self {
            Self::BestPowerEfficiency => SCHEME_POWER_SAVER,
            Self::Balanced => SCHEME_BALANCED,
            Self::BestPerformance => SCHEME_HIGH_PERFORMANCE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SystemBatteryStatus {
    pub has_battery: bool,
    pub percent: u8,
    pub ac_online: bool,
    pub is_charging: bool,
    pub battery_saver: bool,
    pub remaining_secs: Option<u32>,
    pub power_mode: PowerPerformanceMode,
}

fn parse_system_power_status(
    raw: &SYSTEM_POWER_STATUS,
    power_mode: PowerPerformanceMode,
) -> SystemBatteryStatus {
    let has_battery =
        (raw.BatteryFlag & 128) == 0 && raw.BatteryFlag != 255 && raw.BatteryLifePercent <= 100;
    if !has_battery {
        return SystemBatteryStatus {
            has_battery: false,
            power_mode,
            ..Default::default()
        };
    }
    let ac_online = raw.ACLineStatus == 1;
    let is_charging = (raw.BatteryFlag & 8) != 0;
    let battery_saver = raw.SystemStatusFlag != 0;
    let remaining_secs = if raw.BatteryLifeTime != u32::MAX
        && raw.BatteryLifeTime > 0
        && raw.BatteryLifeTime <= 72 * 3600
        && !ac_online
    {
        Some(raw.BatteryLifeTime)
    } else {
        None
    };
    SystemBatteryStatus {
        has_battery: true,
        percent: raw.BatteryLifePercent.min(100),
        ac_online,
        is_charging,
        battery_saver,
        remaining_secs,
        power_mode,
    }
}

fn query_classic_power_mode() -> Option<PowerPerformanceMode> {
    unsafe {
        let mut active_ptr: *mut GUID = std::ptr::null_mut();
        if PowerGetActiveScheme(None, &mut active_ptr).0 != 0 || active_ptr.is_null() {
            return None;
        }
        let guid = *active_ptr;
        let _ = LocalFree(HLOCAL(active_ptr as *mut _));
        if guid == SCHEME_POWER_SAVER {
            Some(PowerPerformanceMode::BestPowerEfficiency)
        } else if guid == SCHEME_HIGH_PERFORMANCE {
            Some(PowerPerformanceMode::BestPerformance)
        } else {
            Some(PowerPerformanceMode::Balanced)
        }
    }
}

pub fn query_power_performance_mode() -> PowerPerformanceMode {
    unsafe {
        if let Ok(lib) = libloading::Library::new("powrprof.dll") {
            type GetOverlayFn = unsafe extern "system" fn(*mut GUID) -> u32;
            if let Ok(func) = lib.get::<GetOverlayFn>(b"PowerGetEffectiveOverlayScheme\0") {
                let mut guid = GUID::zeroed();
                if func(&mut guid) == 0 {
                    if guid == OVERLAY_BEST_POWER_EFFICIENCY {
                        return PowerPerformanceMode::BestPowerEfficiency;
                    }
                    if guid == OVERLAY_BEST_PERFORMANCE {
                        return PowerPerformanceMode::BestPerformance;
                    }
                    if guid == SCHEME_POWER_SAVER {
                        return PowerPerformanceMode::BestPowerEfficiency;
                    }
                    if guid == SCHEME_HIGH_PERFORMANCE {
                        return PowerPerformanceMode::BestPerformance;
                    }
                }
            }
        }
    }
    query_classic_power_mode().unwrap_or(PowerPerformanceMode::Balanced)
}

pub fn set_power_performance_mode(mode: PowerPerformanceMode) -> bool {
    unsafe {
        if let Ok(lib) = libloading::Library::new("powrprof.dll") {
            type SetOverlayFn = unsafe extern "system" fn(GUID) -> u32;
            if let Ok(func) = lib.get::<SetOverlayFn>(b"PowerSetActiveOverlayScheme\0") {
                if func(mode.overlay_guid()) == 0 {
                    return true;
                }
            }
        }
        let scheme = mode.classic_scheme_guid();
        PowerSetActiveScheme(None, Some(&scheme)).0 == 0
    }
}

pub fn query_system_battery_status() -> SystemBatteryStatus {
    let mut raw = SYSTEM_POWER_STATUS::default();
    let ok = unsafe { GetSystemPowerStatus(&mut raw) }.is_ok();
    let mode = query_power_performance_mode();
    if !ok {
        return SystemBatteryStatus {
            has_battery: false,
            power_mode: mode,
            ..Default::default()
        };
    }
    parse_system_power_status(&raw, mode)
}

pub fn open_windows_power_settings() {
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = "ms-settings:powersleep\0".encode_utf16().collect();
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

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

    #[test]
    fn system_power_status_parses_battery_vs_desktop() {
        let desktop_raw = SYSTEM_POWER_STATUS {
            ACLineStatus: 1,
            BatteryFlag: 128,
            BatteryLifePercent: 255,
            SystemStatusFlag: 0,
            BatteryLifeTime: u32::MAX,
            BatteryFullLifeTime: u32::MAX,
        };
        let desktop = parse_system_power_status(&desktop_raw, PowerPerformanceMode::Balanced);
        assert!(!desktop.has_battery);
        assert_eq!(desktop.percent, 0);

        let laptop_raw = SYSTEM_POWER_STATUS {
            ACLineStatus: 0,
            BatteryFlag: 1,
            BatteryLifePercent: 74,
            SystemStatusFlag: 1,
            BatteryLifeTime: 5400,
            BatteryFullLifeTime: 10800,
        };
        let laptop =
            parse_system_power_status(&laptop_raw, PowerPerformanceMode::BestPowerEfficiency);
        assert!(laptop.has_battery);
        assert_eq!(laptop.percent, 74);
        assert!(!laptop.ac_online);
        assert!(!laptop.is_charging);
        assert!(laptop.battery_saver);
        assert_eq!(laptop.remaining_secs, Some(5400));
        assert_eq!(laptop.power_mode, PowerPerformanceMode::BestPowerEfficiency);

        let charging_raw = SYSTEM_POWER_STATUS {
            ACLineStatus: 1,
            BatteryFlag: 8,
            BatteryLifePercent: 92,
            SystemStatusFlag: 0,
            BatteryLifeTime: 1200,
            BatteryFullLifeTime: u32::MAX,
        };
        let charging = parse_system_power_status(&charging_raw, PowerPerformanceMode::BestPerformance);
        assert!(charging.has_battery);
        assert!(charging.ac_online);
        assert!(charging.is_charging);
        assert_eq!(charging.remaining_secs, None);

        assert_eq!(PowerPerformanceMode::all().len(), 3);
        for mode in PowerPerformanceMode::all() {
            assert!(!mode.label().is_empty());
            assert!(!mode.subtitle().is_empty());
        }
    }
}
