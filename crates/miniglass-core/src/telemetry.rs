use libloading::Library;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW,
};
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue, PdhOpenQueryW, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W,
    PDH_FMT_DOUBLE,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DiskVolumeInfo {
    pub mount: String,
    pub label: String,
    pub used_gb: f32,
    pub total_gb: f32,
    pub free_gb: f32,
    pub used_percent: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HardwareSnapshot {
    pub cpu_percent: f32,
    pub ram_percent: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub disk_percent: f32,
    pub net_kb_per_sec: f32,
    pub gpu_percent: Option<f32>,
    pub gpu_temp_c: Option<u32>,
    pub gpu_name: Option<String>,
    pub gpu_vram_used_gb: Option<f32>,
    pub gpu_vram_total_gb: Option<f32>,
    #[serde(default)]
    pub disks: Vec<DiskVolumeInfo>,
}

const DRIVE_FIXED_TYPE: u32 = 3;

pub fn enumerate_disk_volumes() -> Vec<DiskVolumeInfo> {
    let mut out = Vec::new();
    let mut buf = [0u16; 512];
    let len = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) } as usize;
    if len == 0 {
        return out;
    }

    let mut pos = 0usize;
    let limit = len.min(buf.len());
    while pos < limit {
        let slice = &buf[pos..limit];
        let Some(nul) = slice.iter().position(|&c| c == 0) else {
            break;
        };
        if nul == 0 {
            break;
        }
        let drive_w = &slice[..=nul];
        let dtype = unsafe { GetDriveTypeW(PCWSTR(drive_w.as_ptr())) };
        if dtype == DRIVE_FIXED_TYPE {
            let mut free_avail = 0u64;
            let mut total_bytes = 0u64;
            let mut total_free = 0u64;
            let ok_space = unsafe {
                GetDiskFreeSpaceExW(
                    PCWSTR(drive_w.as_ptr()),
                    Some(&mut free_avail),
                    Some(&mut total_bytes),
                    Some(&mut total_free),
                )
                .is_ok()
            };
            if ok_space && total_bytes > 0 {
                let mut vol_name = [0u16; 128];
                let ok_name = unsafe {
                    GetVolumeInformationW(
                        PCWSTR(drive_w.as_ptr()),
                        Some(&mut vol_name),
                        None,
                        None,
                        None,
                        None,
                    )
                    .is_ok()
                };
                let label = if ok_name {
                    let end = vol_name.iter().position(|&c| c == 0).unwrap_or(vol_name.len());
                    String::from_utf16_lossy(&vol_name[..end]).trim().to_string()
                } else {
                    String::new()
                };
                let mount = String::from_utf16_lossy(&slice[..nul])
                    .trim_end_matches('\\')
                    .to_string();
                let used_bytes = total_bytes.saturating_sub(total_free);
                let gib = 1024.0 * 1024.0 * 1024.0;
                let total_gb = (total_bytes as f64 / gib) as f32;
                let used_gb = (used_bytes as f64 / gib) as f32;
                let free_gb = (total_free as f64 / gib) as f32;
                let used_percent = ((used_bytes as f64 / total_bytes as f64) * 100.0)
                    .clamp(0.0, 100.0) as f32;
                out.push(DiskVolumeInfo {
                    mount,
                    label,
                    used_gb,
                    total_gb,
                    free_gb,
                    used_percent,
                });
            }
        }
        pos += nul + 1;
    }

    out
}

type NvmlReturn = i32;
const NVML_SUCCESS: NvmlReturn = 0;

#[repr(C)]
#[derive(Default)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
#[derive(Default)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

struct NvmlBridge {
    _lib: Library,
    device: *mut std::ffi::c_void,
    fn_shutdown: unsafe extern "C" fn() -> NvmlReturn,
    fn_get_util: unsafe extern "C" fn(*mut std::ffi::c_void, *mut NvmlUtilization) -> NvmlReturn,
    fn_get_temp: unsafe extern "C" fn(*mut std::ffi::c_void, u32, *mut u32) -> NvmlReturn,
    fn_get_mem: Option<unsafe extern "C" fn(*mut std::ffi::c_void, *mut NvmlMemory) -> NvmlReturn>,
    gpu_name: Option<String>,
}

unsafe impl Send for NvmlBridge {}

impl NvmlBridge {
    fn try_load() -> Option<Self> {
        unsafe {
            let lib = crate::win32_safe::load_system32_library("nvml.dll")?;

            let init: libloading::Symbol<unsafe extern "C" fn() -> NvmlReturn> =
                lib.get(b"nvmlInit_v2\0").ok()?;
            if init() != NVML_SUCCESS {
                return None;
            }

            let fn_shutdown: unsafe extern "C" fn() -> NvmlReturn =
                *lib.get(b"nvmlShutdown\0").ok()?;
            let fn_get_handle: libloading::Symbol<
                unsafe extern "C" fn(u32, *mut *mut std::ffi::c_void) -> NvmlReturn,
            > = lib.get(b"nvmlDeviceGetHandleByIndex_v2\0").ok()?;
            let fn_get_util: unsafe extern "C" fn(
                *mut std::ffi::c_void,
                *mut NvmlUtilization,
            ) -> NvmlReturn = *lib.get(b"nvmlDeviceGetUtilizationRates\0").ok()?;
            let fn_get_temp: unsafe extern "C" fn(
                *mut std::ffi::c_void,
                u32,
                *mut u32,
            ) -> NvmlReturn = *lib.get(b"nvmlDeviceGetTemperature\0").ok()?;
            let fn_get_mem = lib
                .get::<unsafe extern "C" fn(*mut std::ffi::c_void, *mut NvmlMemory) -> NvmlReturn>(
                    b"nvmlDeviceGetMemoryInfo\0",
                )
                .ok()
                .map(|s| *s);

            let mut device = std::ptr::null_mut();
            if fn_get_handle(0, &mut device) != NVML_SUCCESS || device.is_null() {
                let _ = fn_shutdown();
                return None;
            }

            let gpu_name = if let Ok(get_name) = lib.get::<unsafe extern "C" fn(
                *mut std::ffi::c_void,
                *mut i8,
                u32,
            ) -> NvmlReturn>(b"nvmlDeviceGetName\0")
            {
                let mut buf = [0i8; 96];
                if get_name(device, buf.as_mut_ptr(), buf.len() as u32) == NVML_SUCCESS {
                    let last = buf.len() - 1;
                    buf[last] = 0;
                    let cstr = std::ffi::CStr::from_ptr(buf.as_ptr());
                    Some(cstr.to_string_lossy().into_owned())
                } else {
                    None
                }
            } else {
                None
            };

            Some(Self {
                _lib: lib,
                device,
                fn_shutdown,
                fn_get_util,
                fn_get_temp,
                fn_get_mem,
                gpu_name,
            })
        }
    }

    fn sample(&self) -> (Option<f32>, Option<u32>, Option<f32>, Option<f32>) {
        unsafe {
            let mut util = NvmlUtilization::default();
            let gpu_pct = if (self.fn_get_util)(self.device, &mut util) == NVML_SUCCESS {
                Some(util.gpu as f32)
            } else {
                None
            };
            let mut temp = 0u32;
            let gpu_temp = if (self.fn_get_temp)(self.device, 0, &mut temp) == NVML_SUCCESS {
                Some(temp)
            } else {
                None
            };
            let (vram_used, vram_total) = if let Some(get_mem) = self.fn_get_mem {
                let mut mem = NvmlMemory::default();
                if get_mem(self.device, &mut mem) == NVML_SUCCESS && mem.total > 0 {
                    let gib = 1024.0 * 1024.0 * 1024.0;
                    (
                        Some((mem.used as f64 / gib) as f32),
                        Some((mem.total as f64 / gib) as f32),
                    )
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            };
            (gpu_pct, gpu_temp, vram_used, vram_total)
        }
    }
}

impl Drop for NvmlBridge {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.fn_shutdown)();
        }
    }
}

struct TelemetryInner {
    pdh_query: isize,
    cpu_counter: isize,
    disk_counter: isize,
    net_counter: isize,
    nvml: Option<NvmlBridge>,
    warmed_up: bool,
    cached_disks: Vec<DiskVolumeInfo>,
    last_disk_scan: Option<Instant>,
}

impl TelemetryInner {
    fn new(enable_nvml: bool, initial_disks: Vec<DiskVolumeInfo>) -> Self {
        let mut pdh_query = 0isize;
        let mut cpu_counter = 0isize;
        let mut disk_counter = 0isize;
        let mut net_counter = 0isize;

        unsafe {
            if PdhOpenQueryW(None, 0, &mut pdh_query) == 0 {
                let _ = PdhAddEnglishCounterW(
                    pdh_query,
                    w!(r"\Processor(_Total)\% Processor Time"),
                    0,
                    &mut cpu_counter,
                );
                let _ = PdhAddEnglishCounterW(
                    pdh_query,
                    w!(r"\PhysicalDisk(_Total)\% Disk Time"),
                    0,
                    &mut disk_counter,
                );
                let _ = PdhAddEnglishCounterW(
                    pdh_query,
                    w!(r"\Network Interface(*)\Bytes Total/sec"),
                    0,
                    &mut net_counter,
                );
                let _ = PdhCollectQueryData(pdh_query);
            }
        }

        let nvml = if enable_nvml {
            NvmlBridge::try_load()
        } else {
            None
        };

        Self {
            pdh_query,
            cpu_counter,
            disk_counter,
            net_counter,
            nvml,
            warmed_up: false,
            cached_disks: initial_disks,
            last_disk_scan: Some(Instant::now()),
        }
    }

    fn collect(&mut self) -> HardwareSnapshot {
        let mut snap = HardwareSnapshot::default();
        sample_memory(&mut snap);

        unsafe {
            if self.pdh_query != 0 && PdhCollectQueryData(self.pdh_query) == 0 {
                if self.warmed_up {
                    snap.cpu_percent = read_pdh_double(self.cpu_counter).clamp(0.0, 100.0) as f32;
                    snap.disk_percent = read_pdh_double(self.disk_counter).clamp(0.0, 100.0) as f32;
                    snap.net_kb_per_sec =
                        (read_pdh_double_sum(self.net_counter).max(0.0) / 1024.0) as f32;
                } else {
                    self.warmed_up = true;
                }
            }
        }

        if let Some(nvml) = &self.nvml {
            let (gpu_pct, gpu_temp, vram_used, vram_total) = nvml.sample();
            snap.gpu_percent = gpu_pct;
            snap.gpu_temp_c = gpu_temp;
            snap.gpu_name = nvml.gpu_name.clone();
            snap.gpu_vram_used_gb = vram_used;
            snap.gpu_vram_total_gb = vram_total;
        }

        if self
            .last_disk_scan
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(60))
        {
            self.cached_disks = enumerate_disk_volumes();
            self.last_disk_scan = Some(Instant::now());
        }
        snap.disks = self.cached_disks.clone();

        snap
    }
}

impl Drop for TelemetryInner {
    fn drop(&mut self) {
        if self.pdh_query != 0 {
            unsafe {
                let _ = PdhCloseQuery(self.pdh_query);
            }
        }
    }
}

fn sample_memory(snap: &mut HardwareSnapshot) {
    unsafe {
        let mut mem = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if GlobalMemoryStatusEx(&mut mem).is_ok() {
            let total = mem.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0);
            let avail = mem.ullAvailPhys as f64 / (1024.0 * 1024.0 * 1024.0);
            snap.ram_total_gb = total as f32;
            snap.ram_used_gb = (total - avail).max(0.0) as f32;
            snap.ram_percent = mem.dwMemoryLoad as f32;
        }
    }
}

fn telemetry_display_changed(a: &HardwareSnapshot, b: &HardwareSnapshot) -> bool {
    a.cpu_percent.round() != b.cpu_percent.round()
        || a.ram_percent.round() != b.ram_percent.round()
        || a.disk_percent.round() != b.disk_percent.round()
        || (a.net_kb_per_sec / 10.0).round() != (b.net_kb_per_sec / 10.0).round()
        || a.gpu_percent.map(f32::round) != b.gpu_percent.map(f32::round)
        || a.gpu_temp_c != b.gpu_temp_c
        || a.disks.len() != b.disks.len()
        || (a.gpu_vram_used_gb.unwrap_or(0.0) * 10.0).round()
            != (b.gpu_vram_used_gb.unwrap_or(0.0) * 10.0).round()
}

pub struct TelemetryCollector {
    latest: Arc<Mutex<HardwareSnapshot>>,
    revision: Arc<AtomicU64>,
    stop: Arc<(Mutex<bool>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl TelemetryCollector {
    pub fn new(enable_nvml: bool) -> Self {
        let mut initial = HardwareSnapshot::default();
        sample_memory(&mut initial);
        let initial_disks = enumerate_disk_volumes();
        initial.disks = initial_disks.clone();

        let latest = Arc::new(Mutex::new(initial));
        let revision = Arc::new(AtomicU64::new(1));
        let stop = Arc::new((Mutex::new(false), Condvar::new()));

        let latest_bg = Arc::clone(&latest);
        let revision_bg = Arc::clone(&revision);
        let stop_bg = Arc::clone(&stop);

        let worker = std::thread::Builder::new()
            .name("miniglass-telemetry".to_string())
            .spawn(move || {
                let mut inner = TelemetryInner::new(enable_nvml, initial_disks);
                loop {
                    let snap = inner.collect();
                    let changed = {
                        let mut guard = latest_bg.lock().unwrap_or_else(|e| e.into_inner());
                        let diff = telemetry_display_changed(&guard, &snap);
                        *guard = snap;
                        diff
                    };
                    if changed {
                        revision_bg.fetch_add(1, Ordering::Relaxed);
                    }

                    let (lock, cvar) = &*stop_bg;
                    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if *guard {
                        break;
                    }
                    let (guard, _) = cvar
                        .wait_timeout(guard, Duration::from_secs(2))
                        .unwrap_or_else(|e| e.into_inner());
                    if *guard {
                        break;
                    }
                }
            })
            .ok();

        Self {
            latest,
            revision,
            stop,
            worker,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Relaxed)
    }

    pub fn sample(&mut self) -> HardwareSnapshot {
        self.latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

unsafe fn read_pdh_double(counter: isize) -> f64 {
    if counter == 0 {
        return 0.0;
    }
    let mut val = PDH_FMT_COUNTERVALUE::default();
    if PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE, None, &mut val) == 0 {
        val.Anonymous.doubleValue
    } else {
        0.0
    }
}

unsafe fn read_pdh_double_sum(counter: isize) -> f64 {
    if counter == 0 {
        return 0.0;
    }
    const PDH_MORE_DATA: u32 = 0x8000_07D2;
    let mut buf_size = 0u32;
    let mut item_count = 0u32;
    let status = PdhGetFormattedCounterArrayW(
        counter,
        PDH_FMT_DOUBLE,
        &mut buf_size,
        &mut item_count,
        None,
    );
    if status != PDH_MORE_DATA || buf_size == 0 {
        return read_pdh_double(counter);
    }
    let u64_len = (buf_size as usize).div_ceil(std::mem::size_of::<u64>());
    let mut buf = vec![0u64; u64_len];
    let mut actual_size = (buf.len() * std::mem::size_of::<u64>()) as u32;
    let status = PdhGetFormattedCounterArrayW(
        counter,
        PDH_FMT_DOUBLE,
        &mut actual_size,
        &mut item_count,
        Some(buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W),
    );
    if status != 0 || item_count == 0 {
        return 0.0;
    }
    let items = std::slice::from_raw_parts(
        buf.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W,
        item_count as usize,
    );
    let mut sum = 0.0f64;
    for item in items {
        if item.FmtValue.CStatus <= 1 {
            let v = item.FmtValue.Anonymous.doubleValue;
            if v.is_finite() && v > 0.0 {
                sum += v;
            }
        }
    }
    sum
}

impl Drop for TelemetryCollector {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.stop;
        if let Ok(mut guard) = lock.lock() {
            *guard = true;
        }
        cvar.notify_all();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_samples_memory_cleanly() {
        let mut t = TelemetryCollector::new(false);
        let s1 = t.sample();
        std::thread::sleep(std::time::Duration::from_millis(40));
        let s2 = t.sample();
        assert!(s2.ram_total_gb > 0.1);
        assert!(s2.ram_percent >= 0.0 && s2.ram_percent <= 100.0);
        assert!(s1.ram_total_gb > 0.1);
        assert!(!s2.disks.is_empty());
        assert!(s2.disks[0].total_gb > 0.0);
    }
}
