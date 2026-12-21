use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use windows::core::{s, w, GUID, PCWSTR};
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplaySettingsW, CDS_UPDATEREGISTRY, DEVMODEW,
    DISP_CHANGE_SUCCESSFUL, DM_DISPLAYFREQUENCY, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_MODE,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex,
    PowerSetActiveScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex, SetSuspendState,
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

// Display brightness power setting GUIDs (SUB_VIDEO / VIDEONORMALLEVEL)
const GUID_VIDEO_SUBGROUP: GUID = GUID::from_u128(0x7516b95f_f776_4464_8c53_06167f40cc99);
const GUID_VIDEO_BRIGHTNESS: GUID = GUID::from_u128(0xaded5e82_b909_4619_9949_f5d71dac0bcb);

static SAVED_REFRESH_HZ: Mutex<Option<u32>> = Mutex::new(None);
static SAVED_BRIGHTNESS: Mutex<Option<u8>> = Mutex::new(None);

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
            Self::BestPowerEfficiency => "Power overlay, 60 Hz & lower brightness",
            Self::Balanced => "Balanced power, default Hz & brightness",
            Self::BestPerformance => "Max boost clocks, peak Hz & high brightness",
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
    pub display_hz: Option<u32>,
    pub brightness_percent: Option<u8>,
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
        display_hz: None,
        brightness_percent: None,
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

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

type GetOverlayFn = unsafe extern "system" fn(*mut GUID) -> u32;
type SetOverlayFn = unsafe extern "system" fn(GUID) -> u32;

fn get_effective_overlay_fn() -> Option<GetOverlayFn> {
    static FN: OnceLock<Option<usize>> = OnceLock::new();
    let addr = (*FN.get_or_init(|| unsafe {
        let hmod = GetModuleHandleW(w!("powrprof.dll")).ok()?;
        GetProcAddress(hmod, s!("PowerGetEffectiveOverlayScheme")).map(|p| p as usize)
    }))?;
    Some(unsafe { std::mem::transmute::<usize, GetOverlayFn>(addr) })
}

fn set_active_overlay_fn() -> Option<SetOverlayFn> {
    static FN: OnceLock<Option<usize>> = OnceLock::new();
    let addr = (*FN.get_or_init(|| unsafe {
        let hmod = GetModuleHandleW(w!("powrprof.dll")).ok()?;
        GetProcAddress(hmod, s!("PowerSetActiveOverlayScheme")).map(|p| p as usize)
    }))?;
    Some(unsafe { std::mem::transmute::<usize, SetOverlayFn>(addr) })
}

pub fn query_power_performance_mode() -> PowerPerformanceMode {
    if let Some(func) = get_effective_overlay_fn() {
        let mut guid = GUID::zeroed();
        if unsafe { func(&mut guid) } == 0 {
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
    query_classic_power_mode().unwrap_or(PowerPerformanceMode::Balanced)
}

pub fn query_primary_display_refresh_hz() -> Option<u32> {
    let mut dm = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let ok = unsafe { EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut dm) }.as_bool();
    if ok && dm.dmDisplayFrequency > 1 {
        Some(dm.dmDisplayFrequency)
    } else {
        None
    }
}

pub fn query_primary_display_supported_hz() -> Vec<u32> {
    let mut cur = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    if !unsafe { EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut cur) }.as_bool() {
        return Vec::new();
    }
    let mut freqs = Vec::new();
    let mut mode_num = 0u32;
    loop {
        let mut dm = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if !unsafe {
            EnumDisplaySettingsW(None, ENUM_DISPLAY_SETTINGS_MODE(mode_num), &mut dm)
        }
        .as_bool()
        {
            break;
        }
        if dm.dmPelsWidth == cur.dmPelsWidth
            && dm.dmPelsHeight == cur.dmPelsHeight
            && dm.dmBitsPerPel == cur.dmBitsPerPel
            && dm.dmDisplayFrequency >= 40
        {
            freqs.push(dm.dmDisplayFrequency);
        }
        mode_num += 1;
    }
    freqs.sort_unstable();
    freqs.dedup();
    freqs
}

pub fn set_primary_display_refresh_hz(target_hz: u32) -> bool {
    let mut dm = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    if !unsafe { EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut dm) }.as_bool() {
        return false;
    }
    if dm.dmDisplayFrequency == target_hz {
        return true;
    }
    dm.dmDisplayFrequency = target_hz;
    dm.dmFields = DM_DISPLAYFREQUENCY;
    let res = unsafe { ChangeDisplaySettingsExW(None, Some(&dm), None, CDS_UPDATEREGISTRY, None) };
    res == DISP_CHANGE_SUCCESSFUL
}

fn choose_target_refresh_hz(
    mode: PowerPerformanceMode,
    current_hz: u32,
    supported: &[u32],
    saved_hz: Option<u32>,
) -> Option<u32> {
    if supported.len() < 2 {
        return None;
    }
    match mode {
        PowerPerformanceMode::BestPowerEfficiency => {
            let target = supported
                .iter()
                .copied()
                .find(|&hz| hz >= 60)
                .unwrap_or(supported[0]);
            (target < current_hz).then_some(target)
        }
        PowerPerformanceMode::Balanced => {
            let target = saved_hz
                .filter(|h| supported.contains(h))
                .or_else(|| supported.last().copied())?;
            (target != current_hz).then_some(target)
        }
        PowerPerformanceMode::BestPerformance => {
            let target = supported.last().copied()?;
            (target != current_hz).then_some(target)
        }
    }
}

fn is_ac_online_now() -> bool {
    let mut raw = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut raw) }.is_ok() && raw.ACLineStatus == 1
}

pub fn query_display_brightness() -> Option<u8> {
    unsafe {
        let mut active_ptr: *mut GUID = std::ptr::null_mut();
        if PowerGetActiveScheme(None, &mut active_ptr).0 != 0 || active_ptr.is_null() {
            return None;
        }
        let scheme = *active_ptr;
        let _ = LocalFree(HLOCAL(active_ptr as *mut _));

        let mut val = 0u32;
        let rc = if is_ac_online_now() {
            PowerReadACValueIndex(
                None,
                Some(&scheme),
                Some(&GUID_VIDEO_SUBGROUP),
                Some(&GUID_VIDEO_BRIGHTNESS),
                &mut val,
            )
            .0
        } else {
            PowerReadDCValueIndex(
                None,
                Some(&scheme),
                Some(&GUID_VIDEO_SUBGROUP),
                Some(&GUID_VIDEO_BRIGHTNESS),
                &mut val,
            )
        };
        if rc == 0 {
            Some(val.min(100) as u8)
        } else {
            None
        }
    }
}

pub fn set_display_brightness(percent: u8) -> bool {
    let clamped = u32::from(percent.min(100));
    unsafe {
        let mut active_ptr: *mut GUID = std::ptr::null_mut();
        if PowerGetActiveScheme(None, &mut active_ptr).0 != 0 || active_ptr.is_null() {
            return false;
        }
        let scheme = *active_ptr;
        let _ = LocalFree(HLOCAL(active_ptr as *mut _));

        let rc = if is_ac_online_now() {
            PowerWriteACValueIndex(
                None,
                &scheme,
                Some(&GUID_VIDEO_SUBGROUP),
                Some(&GUID_VIDEO_BRIGHTNESS),
                clamped,
            )
            .0
        } else {
            PowerWriteDCValueIndex(
                None,
                &scheme,
                Some(&GUID_VIDEO_SUBGROUP),
                Some(&GUID_VIDEO_BRIGHTNESS),
                clamped,
            )
        };
        if rc != 0 {
            return false;
        }
        PowerSetActiveScheme(None, Some(&scheme)).0 == 0
    }
}

fn choose_target_brightness(
    mode: PowerPerformanceMode,
    current: u8,
    saved: Option<u8>,
) -> Option<u8> {
    match mode {
        PowerPerformanceMode::BestPowerEfficiency => (current > 45).then_some(40),
        PowerPerformanceMode::Balanced => {
            if let Some(s) = saved {
                (s != current).then_some(s)
            } else if current <= 45 {
                Some(70)
            } else {
                None
            }
        }
        PowerPerformanceMode::BestPerformance => {
            let target = saved.unwrap_or(current).max(85);
            (target > current).then_some(target)
        }
    }
}

pub fn set_power_performance_mode(mode: PowerPerformanceMode) -> bool {
    let overlay_ok = {
        let mut ok = false;
        if let Some(func) = set_active_overlay_fn() {
            ok = unsafe { func(mode.overlay_guid()) } == 0;
        }
        if !ok {
            let scheme = mode.classic_scheme_guid();
            ok = unsafe { PowerSetActiveScheme(None, Some(&scheme)) }.0 == 0;
        }
        ok
    };

    let mut hz_ok = false;
    if let Some(current_hz) = query_primary_display_refresh_hz() {
        let supported = query_primary_display_supported_hz();
        let saved = *SAVED_REFRESH_HZ.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(target_hz) = choose_target_refresh_hz(mode, current_hz, &supported, saved) {
            if mode == PowerPerformanceMode::BestPowerEfficiency && saved.is_none() {
                *SAVED_REFRESH_HZ.lock().unwrap_or_else(|e| e.into_inner()) = Some(current_hz);
            }
            hz_ok = set_primary_display_refresh_hz(target_hz);
            if mode != PowerPerformanceMode::BestPowerEfficiency && hz_ok {
                *SAVED_REFRESH_HZ.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        } else if mode != PowerPerformanceMode::BestPowerEfficiency {
            *SAVED_REFRESH_HZ.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }

    let mut brightness_ok = false;
    let mut raw = SYSTEM_POWER_STATUS::default();
    let has_battery = unsafe { GetSystemPowerStatus(&mut raw) }.is_ok()
        && (raw.BatteryFlag & 128) == 0
        && raw.BatteryFlag != 255;
    if has_battery {
        if let Some(current_bright) = query_display_brightness() {
            let saved = *SAVED_BRIGHTNESS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(target_bright) = choose_target_brightness(mode, current_bright, saved) {
                if mode == PowerPerformanceMode::BestPowerEfficiency && saved.is_none() {
                    *SAVED_BRIGHTNESS.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some(current_bright);
                }
                brightness_ok = set_display_brightness(target_bright);
                if mode != PowerPerformanceMode::BestPowerEfficiency && brightness_ok {
                    *SAVED_BRIGHTNESS.lock().unwrap_or_else(|e| e.into_inner()) = None;
                }
            } else if mode != PowerPerformanceMode::BestPowerEfficiency {
                *SAVED_BRIGHTNESS.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
    }

    overlay_ok || hz_ok || brightness_ok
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
    let mut status = parse_system_power_status(&raw, mode);
    if status.has_battery {
        status.display_hz = query_primary_display_refresh_hz();
        status.brightness_percent = query_display_brightness();
    }
    status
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
                let _ = Command::new(crate::win32_safe::system32_exe("rundll32.exe"))
                    .args(["user32.dll,LockWorkStation"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn();
            }
        }
        PowerAction::SwitchUser => {
            let ok = unsafe {
                WTSDisconnectSession(WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, false)
            }
            .is_ok();
            if !ok {
                let ts_ok = Command::new(crate::win32_safe::system32_exe("tsdiscon.exe"))
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
                    .is_ok();
                if !ts_ok {
                    let _ = unsafe { LockWorkStation() };
                }
            }
        }
        PowerAction::SignOut => {
            crate::taskbar::restore_native_taskbar();
            if unsafe { ExitWindowsEx(EWX_LOGOFF, SHTDN_REASON_MAJOR_OTHER) }.is_err() {
                let _ = Command::new(crate::win32_safe::system32_exe("shutdown.exe"))
                    .args(["/l"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn();
            }
        }
        PowerAction::Sleep => {
            let ok = unsafe { SetSuspendState(false, false, false) }.as_bool();
            if !ok {
                tracing::warn!("SetSuspendState(hibernate=false) returned FALSE");
            }
        }
        PowerAction::Restart => {
            crate::taskbar::restore_native_taskbar();
            let _ = Command::new(crate::win32_safe::system32_exe("shutdown.exe"))
                .args(["/r", "/t", "0"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
        PowerAction::ShutDown => {
            crate::taskbar::restore_native_taskbar();
            let _ = Command::new(crate::win32_safe::system32_exe("shutdown.exe"))
                .args(["/s", "/t", "0"])
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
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

    #[test]
    fn choose_target_refresh_hz_steps_down_and_restores() {
        let supported = [60, 144];
        assert_eq!(
            choose_target_refresh_hz(PowerPerformanceMode::BestPowerEfficiency, 144, &supported, None),
            Some(60)
        );
        assert_eq!(
            choose_target_refresh_hz(PowerPerformanceMode::BestPowerEfficiency, 60, &supported, None),
            None
        );
        assert_eq!(
            choose_target_refresh_hz(PowerPerformanceMode::Balanced, 60, &supported, Some(144)),
            Some(144)
        );
        assert_eq!(
            choose_target_refresh_hz(PowerPerformanceMode::BestPerformance, 60, &supported, None),
            Some(144)
        );
        assert_eq!(
            choose_target_refresh_hz(PowerPerformanceMode::BestPowerEfficiency, 60, &[60], None),
            None
        );
    }

    #[test]
    fn choose_target_brightness_adjusts_and_restores() {
        assert_eq!(
            choose_target_brightness(PowerPerformanceMode::BestPowerEfficiency, 75, None),
            Some(40)
        );
        assert_eq!(
            choose_target_brightness(PowerPerformanceMode::BestPowerEfficiency, 35, None),
            None
        );
        assert_eq!(
            choose_target_brightness(PowerPerformanceMode::Balanced, 40, Some(75)),
            Some(75)
        );
        assert_eq!(
            choose_target_brightness(PowerPerformanceMode::Balanced, 40, None),
            Some(70)
        );
        assert_eq!(
            choose_target_brightness(PowerPerformanceMode::BestPerformance, 40, Some(75)),
            Some(85)
        );
        assert_eq!(
            choose_target_brightness(PowerPerformanceMode::BestPerformance, 95, None),
            None
        );
    }
}
