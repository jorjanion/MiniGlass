use windows::core::{GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    eCommunications, eConsole, eMultimedia, eRender, ERole, IMMDeviceEnumerator, MMDeviceEnumerator,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    STGM_READ,
};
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
    _enumerator: IMMDeviceEnumerator,
    volume: IAudioEndpointVolume,
    meter: Option<IAudioMeterInformation>,
}

thread_local! {
    static CACHED_AUDIO_ENDPOINT: RefCell<Option<CachedEndpointAudio>> = const { RefCell::new(None) };
}

fn acquire_endpoint_volume() -> Option<CachedEndpointAudio> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
        let meter: Option<IAudioMeterInformation> = device.Activate(CLSCTX_ALL, None).ok();
        Some(CachedEndpointAudio {
            _enumerator: enumerator,
            volume,
            meter,
        })
    }
}

/// Returns `true` when any audio stream is actively outputting a non-silent signal
/// on the default Windows render endpoint.
pub fn is_system_audio_playing() -> bool {
    CACHED_AUDIO_ENDPOINT.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = acquire_endpoint_volume();
        }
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
        if slot.borrow().is_none() {
            *slot.borrow_mut() = acquire_endpoint_volume();
        }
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
        let muted = vol.GetMute()?.as_bool();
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
        let muted = vol.GetMute()?.as_bool();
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
    let mut out = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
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

    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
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

        let wide: Vec<u16> = device_id.encode_utf16().chain(std::iter::once(0)).collect();
        let vtable = *(raw_ptr as *const *const usize);
        let set_default_fn: unsafe extern "system" fn(
            *mut std::ffi::c_void,
            PCWSTR,
            ERole,
        ) -> HRESULT = std::mem::transmute(*vtable.add(13));
        let release_fn: unsafe extern "system" fn(*mut std::ffi::c_void) -> u32 =
            std::mem::transmute(*vtable.add(2));

        let mut ok = true;
        for role in [eConsole, eMultimedia, eCommunications] {
            if set_default_fn(raw_ptr, PCWSTR(wide.as_ptr()), role).is_err() {
                ok = false;
            }
        }
        let _ = release_fn(raw_ptr);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_audio_output_devices_returns_valid_names() {
        let devs = list_audio_output_devices();
        for d in &devs {
            assert!(!d.id.is_empty());
            assert!(!d.name.is_empty());
        }
    }
}
