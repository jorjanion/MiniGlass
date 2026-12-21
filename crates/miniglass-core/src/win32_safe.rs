use std::fs::{self, OpenOptions};
use std::io::Write;
use std::marker::PhantomData;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use windows::core::{w, HRESULT, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, MAX_PATH};
use windows::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::System::SystemInformation::{GetSystemDirectoryW, GetWindowsDirectoryW};

const CF_UNICODETEXT: u32 = 13;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// RAII guard for COM initialization on the current thread.
/// Calls `CoUninitialize()` on drop only if `CoInitializeEx` returned `S_OK` or `S_FALSE`.
pub struct ComGuard {
    should_uninit: bool,
    hresult: HRESULT,
    _not_send_sync: PhantomData<*const ()>,
}

impl ComGuard {
    pub fn new(flags: COINIT) -> Self {
        let hr = unsafe { CoInitializeEx(None, flags) };
        Self {
            should_uninit: hr.is_ok(),
            hresult: hr,
            _not_send_sync: PhantomData,
        }
    }

    pub fn apartment() -> Self {
        Self::new(COINIT_APARTMENTTHREADED)
    }

    pub fn hresult(&self) -> HRESULT {
        self.hresult
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn system32_dir() -> PathBuf {
    let mut buf = vec![0u16; MAX_PATH as usize];
    let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if len == 0 {
        return PathBuf::from(r"C:\Windows\System32");
    }
    if len >= buf.len() {
        buf.resize(len + 1, 0);
        let len2 = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
        if len2 == 0 || len2 >= buf.len() {
            return PathBuf::from(r"C:\Windows\System32");
        }
        return PathBuf::from(String::from_utf16_lossy(&buf[..len2]));
    }
    PathBuf::from(String::from_utf16_lossy(&buf[..len]))
}

fn windows_dir() -> PathBuf {
    let mut buf = vec![0u16; MAX_PATH as usize];
    let len = unsafe { GetWindowsDirectoryW(Some(&mut buf)) } as usize;
    if len == 0 {
        return PathBuf::from(r"C:\Windows");
    }
    if len >= buf.len() {
        buf.resize(len + 1, 0);
        let len2 = unsafe { GetWindowsDirectoryW(Some(&mut buf)) } as usize;
        if len2 == 0 || len2 >= buf.len() {
            return PathBuf::from(r"C:\Windows");
        }
        return PathBuf::from(String::from_utf16_lossy(&buf[..len2]));
    }
    PathBuf::from(String::from_utf16_lossy(&buf[..len]))
}

/// Resolves `%SystemRoot%\System32\<exe_name>` via `GetSystemDirectoryW`.
pub fn system32_exe(exe_name: &str) -> PathBuf {
    system32_dir().join(exe_name)
}

/// Resolves `%SystemRoot%\<exe_name>` via `GetWindowsDirectoryW`.
pub fn windows_exe(exe_name: &str) -> PathBuf {
    windows_dir().join(exe_name)
}

/// Loads a DLL strictly from System32 using `LoadLibraryExW` with `LOAD_LIBRARY_SEARCH_SYSTEM32`
/// to prevent DLL hijacking from the current directory or untrusted `PATH` entries.
pub fn load_system32_library(dll_name: &str) -> Option<libloading::Library> {
    if dll_name.is_empty() || dll_name.contains(['\\', '/', ':', '\0']) {
        return None;
    }
    let wide: Vec<u16> = dll_name.encode_utf16().chain(std::iter::once(0)).collect();
    if let Ok(hmod) = unsafe {
        LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
    } {
        if !hmod.is_invalid() {
            let os_lib = unsafe { libloading::os::windows::Library::from_raw(hmod.0 as _) };
            return Some(os_lib.into());
        }
    }
    let full = system32_exe(dll_name);
    if full.is_file() {
        let full_w: Vec<u16> = full
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        if let Ok(hmod) = unsafe {
            LoadLibraryExW(PCWSTR(full_w.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
        } {
            if !hmod.is_invalid() {
                let os_lib = unsafe { libloading::os::windows::Library::from_raw(hmod.0 as _) };
                return Some(os_lib.into());
            }
        }
    }
    None
}

/// Writes `bytes` to a unique temporary file alongside `path` and atomically replaces `path`
/// via `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`.
pub fn atomic_write_file(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let pid = std::process::id();

    let (tmp_path, mut file) = {
        let mut last_err = None;
        let mut created = None;
        for _ in 0..16 {
            let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!("{base_name}.{pid}.{seq}.tmp"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(f) => {
                    created = Some((candidate, f));
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    last_err = Some(e);
                }
                Err(e) => return Err(e.into()),
            }
        }
        match created {
            Some(pair) => pair,
            None => {
                return Err(anyhow::anyhow!(
                    "failed to create unique temp file for {}: {:?}",
                    path.display(),
                    last_err
                ));
            }
        }
    };

    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    drop(file);

    let src: Vec<u16> = tmp_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    if let Err(err) = unsafe {
        MoveFileExW(
            PCWSTR(src.as_ptr()),
            PCWSTR(dst.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } {
        let _ = fs::remove_file(&tmp_path);
        return Err(anyhow::anyhow!(
            "atomic MoveFileExW from {} to {} failed: {err}",
            tmp_path.display(),
            path.display()
        ));
    }
    Ok(())
}

/// Copies UTF-8 text to the Windows clipboard as `CF_UNICODETEXT`.
/// Frees the allocated `HGLOBAL` if `GlobalLock` returns null or `SetClipboardData` fails.
pub fn copy_text_to_clipboard(text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let Some(byte_len) = wide.len().checked_mul(std::mem::size_of::<u16>()) else {
        return false;
    };

    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _guard = ClipboardGuard;

        if EmptyClipboard().is_err() {
            return false;
        }

        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            return false;
        };
        if hmem.0.is_null() {
            return false;
        }

        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = GlobalFree(hmem);
            return false;
        }

        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
        let _ = GlobalUnlock(hmem);

        if SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0)).is_err() {
            let _ = GlobalFree(hmem);
            return false;
        }
        true
    }
}

fn exclude_monitor_format() -> u32 {
    static FMT: OnceLock<u32> = OnceLock::new();
    *FMT.get_or_init(|| unsafe {
        RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"))
    })
}

fn can_include_history_format() -> u32 {
    static FMT: OnceLock<u32> = OnceLock::new();
    *FMT.get_or_init(|| unsafe { RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory")) })
}

/// Reads text from the Windows clipboard while honoring Windows privacy/sensitivity markers
/// (`ExcludeClipboardContentFromMonitorProcessing` and `CanIncludeInClipboardHistory == 0`)
/// and bounding the UTF-16 read by `GlobalSize(hmem) / 2`.
pub fn read_clipboard_text_safe() -> Option<String> {
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT).is_err() {
            return None;
        }
        if OpenClipboard(None).is_err() {
            return None;
        }
        let _guard = ClipboardGuard;

        let exclude_fmt = exclude_monitor_format();
        if exclude_fmt != 0 && IsClipboardFormatAvailable(exclude_fmt).is_ok() {
            return None;
        }

        let history_fmt = can_include_history_format();
        if history_fmt != 0 && IsClipboardFormatAvailable(history_fmt).is_ok() {
            if let Ok(handle) = GetClipboardData(history_fmt) {
                if !handle.is_invalid() {
                    let hmem = HGLOBAL(handle.0);
                    let size = GlobalSize(hmem);
                    if size >= std::mem::size_of::<u32>() {
                        let ptr = GlobalLock(hmem) as *const u8;
                        if !ptr.is_null() {
                            let flag = std::ptr::read_unaligned(ptr as *const u32);
                            let _ = GlobalUnlock(hmem);
                            if flag == 0 {
                                return None;
                            }
                        }
                    }
                }
            }
        }

        let handle = GetClipboardData(CF_UNICODETEXT).ok()?;
        if handle.is_invalid() {
            return None;
        }
        let hmem = HGLOBAL(handle.0);
        let max_u16 = GlobalSize(hmem) / std::mem::size_of::<u16>();
        if max_u16 == 0 {
            return None;
        }
        let ptr = GlobalLock(hmem) as *const u8;
        if ptr.is_null() {
            return None;
        }

        let text = if (ptr as usize).is_multiple_of(std::mem::align_of::<u16>()) {
            let slice = std::slice::from_raw_parts(ptr as *const u16, max_u16);
            let len = slice.iter().position(|&c| c == 0).unwrap_or(max_u16);
            String::from_utf16_lossy(&slice[..len])
        } else {
            let mut units = Vec::with_capacity(max_u16.min(256));
            for i in 0..max_u16 {
                let ch = std::ptr::read_unaligned((ptr as *const u16).add(i));
                if ch == 0 {
                    break;
                }
                units.push(ch);
            }
            String::from_utf16_lossy(&units)
        };
        let _ = GlobalUnlock(hmem);
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_file_roundtrips_and_cleans_up_temp_files() {
        let dir = std::env::temp_dir().join(format!(
            "miniglass_atomic_write_safe_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("sample.txt");

        atomic_write_file(&path, b"first payload").expect("initial atomic write");
        assert_eq!(fs::read(&path).expect("read first"), b"first payload");

        atomic_write_file(&path, b"updated payload").expect("overwrite atomic write");
        assert_eq!(fs::read(&path).expect("read updated"), b"updated payload");

        let leftover_tmps: Vec<_> = fs::read_dir(&dir)
            .expect("read dir")
            .flatten()
            .filter(|e| {
                e.path()
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext == "tmp")
            })
            .collect();
        assert!(leftover_tmps.is_empty(), "leftover tmp files: {leftover_tmps:?}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn system_paths_resolve_existing_windows_binaries() {
        let sys_exe = system32_exe("cmd.exe");
        assert!(sys_exe.exists(), "expected {}", sys_exe.display());
        let win_exe = windows_exe("explorer.exe");
        assert!(win_exe.exists(), "expected {}", win_exe.display());
    }

    #[test]
    fn load_system32_library_rejects_traversal_and_loads_kernel32() {
        assert!(load_system32_library("").is_none());
        assert!(load_system32_library(r"..\kernel32.dll").is_none());
        assert!(load_system32_library("C:/Windows/System32/kernel32.dll").is_none());
        assert!(load_system32_library("kernel32.dll").is_some());
    }
}
