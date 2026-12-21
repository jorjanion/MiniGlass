use windows::core::{GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::Audio::{
    eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateActive,
    AudioSessionStateExpired, ERole, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioStatus {
    pub volume_percent: f32,
    pub muted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioOutputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

use std::cell::RefCell;

struct CachedEndpointAudio {
    enumerator: IMMDeviceEnumerator,
    device_id: String,
    volume: IAudioEndpointVolume,
    meter: Option<IAudioMeterInformation>,
}

thread_local! {
    static CACHED_AUDIO_ENDPOINT: RefCell<Option<CachedEndpointAudio>> = const { RefCell::new(None) };
}

fn endpoint_id_changed(cached_id: &str, current_id: &str) -> bool {
    !current_id.is_empty() && !current_id.eq_ignore_ascii_case(cached_id)
}

fn acquire_endpoint_volume() -> Option<CachedEndpointAudio> {
    let _com = crate::ComGuard::apartment();
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let device_id = device
            .GetId()
            .ok()
            .map(|p| pwstr_to_string_and_free(p))
            .unwrap_or_default();
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
        let meter: Option<IAudioMeterInformation> = device.Activate(CLSCTX_ALL, None).ok();
        Some(CachedEndpointAudio {
            enumerator,
            device_id,
            volume,
            meter,
        })
    }
}

fn refresh_if_default_endpoint_changed(slot: &RefCell<Option<CachedEndpointAudio>>) {
    let needs_acquire = {
        let mut borrow = slot.borrow_mut();
        if let Some(cached) = borrow.as_mut() {
            let current_dev = unsafe { cached.enumerator.GetDefaultAudioEndpoint(eRender, eConsole) };
            match current_dev {
                Ok(device) => {
                    let current_id = unsafe { device.GetId().ok() }
                        .map(|p| unsafe { pwstr_to_string_and_free(p) })
                        .unwrap_or_default();
                    if endpoint_id_changed(&cached.device_id, &current_id) {
                        if let Ok(volume) = unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) } {
                            let meter: Option<IAudioMeterInformation> =
                                unsafe { device.Activate(CLSCTX_ALL, None).ok() };
                            cached.device_id = current_id;
                            cached.volume = volume;
                            cached.meter = meter;
                            false
                        } else {
                            *borrow = None;
                            true
                        }
                    } else {
                        false
                    }
                }
                Err(_) => {
                    *borrow = None;
                    true
                }
            }
        } else {
            true
        }
    };
    if needs_acquire {
        *slot.borrow_mut() = acquire_endpoint_volume();
    }
}

/// Returns `true` when any audio stream is actively outputting a non-silent signal
/// on the default Windows render endpoint.
pub fn is_system_audio_playing() -> bool {
    CACHED_AUDIO_ENDPOINT.with(|slot| {
        refresh_if_default_endpoint_changed(slot);
        if let Some(cached) = slot.borrow().as_ref() {
            if let Some(meter) = &cached.meter {
                if let Ok(peak) = unsafe { meter.GetPeakValue() } {
                    return peak > 0.0005;
                }
            } else {
                return false;
            }
        }
        *slot.borrow_mut() = acquire_endpoint_volume();
        slot.borrow()
            .as_ref()
            .and_then(|cached| cached.meter.as_ref())
            .and_then(|meter| unsafe { meter.GetPeakValue().ok() })
            .is_some_and(|peak| peak > 0.0005)
    })
}

fn with_endpoint_volume<T, F: Fn(&IAudioEndpointVolume) -> anyhow::Result<T>>(
    f: F,
) -> Option<T> {
    CACHED_AUDIO_ENDPOINT.with(|slot| {
        refresh_if_default_endpoint_changed(slot);
        if let Some(cached) = slot.borrow().as_ref() {
            if let Ok(val) = f(&cached.volume) {
                return Some(val);
            }
        }
        // Retry once after dropping stale COM endpoint (e.g., default output device changed).
        *slot.borrow_mut() = acquire_endpoint_volume();
        slot.borrow()
            .as_ref()
            .and_then(|cached| f(&cached.volume).ok())
    })
}

pub fn get_master_volume() -> AudioStatus {
    with_endpoint_volume(|vol| unsafe {
        let scalar = vol.GetMasterVolumeLevelScalar()?;
        let muted = vol.GetMute()?.as_bool();
        Ok(AudioStatus {
            volume_percent: (scalar * 100.0).clamp(0.0, 100.0),
            muted,
        })
    })
    .unwrap_or_default()
}

pub fn adjust_master_volume(delta_percent: f32) -> AudioStatus {
    with_endpoint_volume(|vol| unsafe {
        let cur = vol.GetMasterVolumeLevelScalar()?;
        let next = (cur + delta_percent / 100.0).clamp(0.0, 1.0);
        vol.SetMasterVolumeLevelScalar(next, std::ptr::null())?;
        let mut muted = vol.GetMute()?.as_bool();
        if delta_percent > 0.0 && next > 0.0 && muted && vol.SetMute(false, std::ptr::null()).is_ok() {
            muted = false;
        }
        Ok(AudioStatus {
            volume_percent: next * 100.0,
            muted,
        })
    })
    .unwrap_or_default()
}

pub fn set_master_volume(percent: f32) -> AudioStatus {
    with_endpoint_volume(|vol| unsafe {
        let target = (percent / 100.0).clamp(0.0, 1.0);
        vol.SetMasterVolumeLevelScalar(target, std::ptr::null())?;
        let mut muted = vol.GetMute()?.as_bool();
        if target > 0.0 && muted && vol.SetMute(false, std::ptr::null()).is_ok() {
            muted = false;
        }
        Ok(AudioStatus {
            volume_percent: target * 100.0,
            muted,
        })
    })
    .unwrap_or_default()
}

pub fn toggle_master_mute() -> AudioStatus {
    with_endpoint_volume(|vol| unsafe {
        let cur = vol.GetMute()?.as_bool();
        vol.SetMute(!cur, std::ptr::null())?;
        let scalar = vol.GetMasterVolumeLevelScalar()?;
        Ok(AudioStatus {
            volume_percent: scalar * 100.0,
            muted: !cur,
        })
    })
    .unwrap_or_default()
}

unsafe fn pwstr_to_string_and_free(ptr: PWSTR) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let s = ptr.to_string().unwrap_or_default();
    CoTaskMemFree(Some(ptr.0 as *const std::ffi::c_void));
    s
}

pub fn list_audio_output_devices() -> Vec<AudioOutputDevice> {
    let _com = crate::ComGuard::apartment();
    let mut out = Vec::new();
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return out;
        };

        let default_id = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .and_then(|d| d.GetId().ok())
            .map(|p| pwstr_to_string_and_free(p))
            .unwrap_or_default();

        let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return out;
        };
        let count = collection.GetCount().unwrap_or(0);
        let pkey_friendly = PROPERTYKEY {
            fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
            pid: 14,
        };

        for idx in 0..count {
            let Ok(dev) = collection.Item(idx) else {
                continue;
            };
            let id = dev
                .GetId()
                .ok()
                .map(|p| pwstr_to_string_and_free(p))
                .unwrap_or_default();
            if id.is_empty() {
                continue;
            }
            let mut name = String::new();
            if let Ok(store) = dev.OpenPropertyStore(STGM_READ) {
                if let Ok(prop) = store.GetValue(&pkey_friendly) {
                    if let Ok(wstr) = PropVariantToStringAlloc(&prop) {
                        name = pwstr_to_string_and_free(wstr).trim().to_string();
                    }
                }
            }
            if name.is_empty() {
                name = id.clone();
            }
            let is_default = !default_id.is_empty() && id.eq_ignore_ascii_case(&default_id);
            out.push(AudioOutputDevice {
                id,
                name,
                is_default,
            });
        }
    }
    out
}

pub fn set_default_audio_output_device(device_id: &str) -> bool {
    if device_id.trim().is_empty() {
        return false;
    }
    const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    const IID_POLICY_CONFIG_VISTA: GUID = GUID::from_u128(0x568b9108_44bf_40b4_9006_86afe5b5a620);

    let _com = crate::ComGuard::apartment();
    unsafe {
        let Ok(unk): Result<IUnknown, _> =
            CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
        else {
            return false;
        };

        let mut raw_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        if unk.query(&IID_POLICY_CONFIG, &mut raw_ptr).is_err()
            && unk.query(&IID_POLICY_CONFIG_VISTA, &mut raw_ptr).is_err()
        {
            return false;
        }
        if raw_ptr.is_null() {
            return false;
        }

        struct RawComGuard(
            *mut std::ffi::c_void,
            unsafe extern "system" fn(*mut std::ffi::c_void) -> u32,
        );
        impl Drop for RawComGuard {
            fn drop(&mut self) {
                unsafe {
                    let _ = (self.1)(self.0);
                }
            }
        }

        let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
        let vtable = *(raw_ptr as *const *const usize);
        let set_default_fn: unsafe extern "system" fn(
            *mut std::ffi::c_void,
            PCWSTR,
            ERole,
        ) -> HRESULT = std::mem::transmute(*vtable.add(13));
        let release_fn: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
            std::mem::transmute(*vtable.add(2));
        let _raw_guard = RawComGuard(raw_ptr, release_fn);

        let mut ok = true;
        for role in [eConsole, eMultimedia, eCommunications] {
            if set_default_fn(raw_ptr, PCWSTR(wide.as_ptr()), role).is_err() {
                ok = false;
            }
        }
        drop(_raw_guard);
        if ok {
            clear_audio_endpoint_cache();
        }
        ok
    }
}

/// One audio session (usually one running app) on the default render endpoint.
///
/// `volume` is expressed as a percentage in `0.0..=100.0`, the same unit used by
/// [`AudioStatus::volume_percent`] and [`set_master_volume`].
#[derive(Debug, Clone, PartialEq)]
pub struct AudioAppSession {
    /// Stable identifier of the session (`IAudioSessionControl2::GetSessionInstanceIdentifier`).
    pub session_id: String,
    /// Owning process id, `0` for the Windows system sounds session.
    pub pid: u32,
    /// Friendly name shown in the mixer (session display name or executable name).
    pub name: String,
    pub volume: f32,
    pub muted: bool,
    /// `true` while the session is currently rendering audio.
    pub is_active: bool,
}

/// Returns `true` when `target` selects the session identified by `session_id` / `pid`.
///
/// `target` may be the exact session identifier or a decimal process id.
fn session_matches_target(target: &str, session_id: &str, pid: u32) -> bool {
    let target = target.trim();
    if target.is_empty() {
        return false;
    }
    if !session_id.is_empty() && session_id == target {
        return true;
    }
    target.parse::<u32>().is_ok_and(|p| p != 0 && p == pid)
}

fn process_display_name(pid: u32) -> String {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return String::new();
    }
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let res = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        if res.is_err() {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&path)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

struct RawAppSession {
    info: AudioAppSession,
    volume: ISimpleAudioVolume,
}

fn enumerate_app_sessions() -> Vec<RawAppSession> {
    let _com = crate::ComGuard::apartment();
    let mut out = Vec::new();
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return out;
        };
        let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
            return out;
        };
        let Ok(manager): Result<IAudioSessionManager2, _> = device.Activate(CLSCTX_ALL, None)
        else {
            return out;
        };
        let Ok(sessions) = manager.GetSessionEnumerator() else {
            return out;
        };
        let count = sessions.GetCount().unwrap_or(0);
        for idx in 0..count {
            let Ok(control) = sessions.GetSession(idx) else {
                continue;
            };
            let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(simple) = control.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            let state = control.GetState().unwrap_or(AudioSessionStateExpired);
            if state == AudioSessionStateExpired {
                continue;
            }
            let pid = control2.GetProcessId().unwrap_or(0);
            let is_system_sounds = control2.IsSystemSoundsSession() == S_OK;
            let session_id = control2
                .GetSessionInstanceIdentifier()
                .ok()
                .map(|p| pwstr_to_string_and_free(p))
                .unwrap_or_default();
            let mut name = control
                .GetDisplayName()
                .ok()
                .map(|p| pwstr_to_string_and_free(p).trim().to_string())
                .unwrap_or_default();
            // Display names can be resource references such as `@%SystemRoot%\...`.
            if name.is_empty() || name.starts_with('@') {
                name = if is_system_sounds {
                    "System Sounds".to_string()
                } else {
                    process_display_name(pid)
                };
            }
            if name.is_empty() {
                name = format!("PID {pid}");
            }
            let volume = simple.GetMasterVolume().unwrap_or(1.0);
            let muted = simple.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            out.push(RawAppSession {
                info: AudioAppSession {
                    session_id,
                    pid,
                    name,
                    volume: (volume * 100.0).clamp(0.0, 100.0),
                    muted,
                    is_active: state == AudioSessionStateActive,
                },
                volume: simple,
            });
        }
    }
    out
}

/// Lists the per-application audio sessions on the default render endpoint.
///
/// Expired sessions are skipped. Returns an empty list when the audio stack is unavailable.
pub fn list_audio_app_sessions() -> Vec<AudioAppSession> {
    enumerate_app_sessions().into_iter().map(|s| s.info).collect()
}

fn for_each_matching_session(target: &str, f: impl Fn(&ISimpleAudioVolume) -> bool) -> bool {
    let mut applied = false;
    for session in enumerate_app_sessions() {
        if session_matches_target(target, &session.info.session_id, session.info.pid)
            && f(&session.volume)
        {
            applied = true;
        }
    }
    applied
}

/// Sets the volume (percentage, `0.0..=100.0`) of every session matching `pid_or_id`.
///
/// `pid_or_id` is either the `session_id` of an [`AudioAppSession`] or its process id as text.
/// Returns `true` when at least one session was updated.
pub fn set_app_session_volume(pid_or_id: &str, volume_percent: f32) -> bool {
    let scalar = (volume_percent / 100.0).clamp(0.0, 1.0);
    for_each_matching_session(pid_or_id, |vol| unsafe {
        vol.SetMasterVolume(scalar, std::ptr::null()).is_ok()
    })
}

/// Clears the thread-local WASAPI endpoint COM cache so it is released before `ExitProcess`.
pub fn clear_audio_endpoint_cache() {
    CACHED_AUDIO_ENDPOINT.with(|slot| {
        *slot.borrow_mut() = None;
    });
}

/// Mutes or unmutes every session matching `pid_or_id` (see [`set_app_session_volume`]).
pub fn set_app_session_mute(pid_or_id: &str, muted: bool) -> bool {
    for_each_matching_session(pid_or_id, |vol| unsafe {
        vol.SetMute(muted, std::ptr::null()).is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_target_matches_id_or_pid() {
        assert!(session_matches_target("abc", "abc", 10));
        assert!(session_matches_target(" 42 ", "abc", 42));
        assert!(!session_matches_target("43", "abc", 42));
        assert!(!session_matches_target("", "", 0));
        assert!(!session_matches_target("0", "", 0));
    }

    #[test]
    fn list_audio_app_sessions_returns_named_sessions() {
        for s in list_audio_app_sessions() {
            assert!(!s.name.is_empty());
            assert!((0.0..=100.0).contains(&s.volume));
        }
    }
    #[test]
    fn list_audio_output_devices_returns_valid_names() {
        let devs = list_audio_output_devices();
        for d in &devs {
            assert!(!d.id.is_empty());
            assert!(!d.name.is_empty());
        }
    }

    #[test]
    fn clear_audio_endpoint_cache_resets_slot_cleanly() {
        clear_audio_endpoint_cache();
        CACHED_AUDIO_ENDPOINT.with(|slot| {
            assert!(slot.borrow().is_none());
        });
    }

    #[test]
    fn endpoint_id_changed_detects_device_switch_case_insensitively() {
        assert!(!endpoint_id_changed(
            "{0.0.0.00000000}.{abc-123}",
            "{0.0.0.00000000}.{ABC-123}"
        ));
        assert!(endpoint_id_changed(
            "{0.0.0.00000000}.{speakers}",
            "{0.0.0.00000000}.{bluetooth-jbl}"
        ));
        assert!(!endpoint_id_changed("{0.0.0.00000000}.{speakers}", ""));
    }
}
