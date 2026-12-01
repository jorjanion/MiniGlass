use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AudioStatus {
    pub volume_percent: f32,
    pub muted: bool,
}

fn with_endpoint_volume<T, F: FnOnce(&IAudioEndpointVolume) -> anyhow::Result<T>>(
    f: F,
) -> Option<T> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let vol: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
        f(&vol).ok()
    }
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
