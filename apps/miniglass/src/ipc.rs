use anyhow::Result;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM};
use windows::Win32::System::StationsAndDesktops::{
    GetThreadDesktop, GetUserObjectInformationW, UOI_NAME,
};
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, MessageBoxW, PostMessageW, MB_ICONERROR, MB_OK,
};

use miniglass_core::{remove_all_reserved_appbars, restore_native_taskbar, MiniGlassConfig};

use crate::tray::WM_OPEN_SETTINGS;

pub(crate) const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

pub(crate) struct InstanceMutexGuard(HANDLE);

impl Drop for InstanceMutexGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(crate) fn current_desktop_name() -> String {
    unsafe {
        if let Ok(hdesk) = GetThreadDesktop(GetCurrentThreadId()) {
            let mut buf = [0u16; 128];
            let mut needed = 0u32;
            if GetUserObjectInformationW(
                HANDLE(hdesk.0),
                UOI_NAME,
                Some(buf.as_mut_ptr() as *mut _),
                (buf.len() * 2) as u32,
                Some(&mut needed),
            )
            .is_ok()
            {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let raw = String::from_utf16_lossy(&buf[..end]);
                let clean: String = raw
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect();
                if !clean.is_empty() {
                    return clean;
                }
            }
        }
    }
    "Default".to_string()
}

/// Handles one-shot CLI flags (`--restore-taskbar`, autostart toggle, `--version`).
/// Returns `Ok(true)` if the process should exit immediately.
pub(crate) fn handle_cli_flags(args: &[String]) -> Result<bool> {
    if args.iter().any(|a| a == "--restore-taskbar") {
        restore_native_taskbar();
        return Ok(true);
    }
    if args.iter().any(|a| a == "--disable-autostart") {
        let exe = std::env::current_exe()?;
        miniglass_core::autostart::set_autostart(false, &exe.to_string_lossy())?;
        return Ok(true);
    }
    if args.iter().any(|a| a == "--enable-autostart") {
        let exe = std::env::current_exe()?;
        miniglass_core::autostart::set_autostart(true, &exe.to_string_lossy())?;
        return Ok(true);
    }
    if args.iter().any(|a| a == "--version") {
        println!("MiniGlass {}", env!("CARGO_PKG_VERSION"));
        return Ok(true);
    }
    Ok(false)
}

/// Acquires the desktop-scoped single-instance mutex.
/// Returns `Ok(None)` if another instance is already running (after signaling it to open Settings).
pub(crate) fn acquire_single_instance_mutex(
    acquired_mutex: &mut bool,
) -> Result<Option<InstanceMutexGuard>> {
    let mutex_name = format!("Local\\MiniGlassSingleInstanceMutex_{}", current_desktop_name());
    let mutex_w: Vec<u16> = mutex_name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let m = CreateMutexW(None, true, PCWSTR(mutex_w.as_ptr()))?;
        let guard = InstanceMutexGuard(m);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(existing) = FindWindowW(w!("MiniGlassHostWindow"), None) {
                if !existing.0.is_null() {
                    let _ = PostMessageW(existing, WM_OPEN_SETTINGS, WPARAM(0), LPARAM(0));
                }
            }
            return Ok(None);
        }
        *acquired_mutex = true;
        Ok(Some(guard))
    }
}

/// Installs the panic hook that writes a crash log entry and restores the native taskbar.
pub(crate) fn install_panic_hook() {
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let crash_path = MiniGlassConfig::config_dir().join("miniglass-crash.log");
        write_panic_crash_log(&crash_path, info);
        remove_all_reserved_appbars();
        restore_native_taskbar();
        prev_hook(info);
    }));
}

pub(crate) fn init_logging(log_dir: &Path) {
    let _ = std::fs::create_dir_all(log_dir);
    rotate_log_file(log_dir);
    if let Some(log_writer) = SizeCappedLogWriter::new(log_dir.to_path_buf(), MAX_LOG_BYTES) {
        let _ = tracing_subscriber::fmt()
            .with_env_filter("info")
            .with_ansi(false)
            .with_writer(log_writer)
            .try_init();
    } else {
        let _ = tracing_subscriber::fmt().with_env_filter("info").try_init();
    }
}

pub(crate) fn show_fatal_error(msg: &str) {
    let text: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            w!("MiniGlass Startup Error"),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub(crate) fn rotate_log_file(log_dir: &Path) {
    let current = log_dir.join("miniglass.log");
    let prev = log_dir.join("miniglass.prev.log");
    if current.exists() {
        let _ = std::fs::remove_file(&prev);
        let _ = std::fs::rename(&current, &prev);
    }
}

struct LogWriterInner {
    log_dir: PathBuf,
    file: Option<std::fs::File>,
    bytes_written: u64,
    max_bytes: u64,
}

#[derive(Clone)]
pub(crate) struct SizeCappedLogWriter {
    inner: Arc<Mutex<LogWriterInner>>,
}

impl SizeCappedLogWriter {
    pub(crate) fn new(log_dir: PathBuf, max_bytes: u64) -> Option<Self> {
        let file = std::fs::File::create(log_dir.join("miniglass.log")).ok()?;
        Some(Self {
            inner: Arc::new(Mutex::new(LogWriterInner {
                log_dir,
                file: Some(file),
                bytes_written: 0,
                max_bytes,
            })),
        })
    }
}

pub(crate) struct SizeCappedLogGuard<'a> {
    inner: &'a Arc<Mutex<LogWriterInner>>,
}

impl Write for SizeCappedLogGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let Ok(mut st) = self.inner.lock() else {
            return Ok(buf.len());
        };
        if st.max_bytes > 0 && st.bytes_written.saturating_add(buf.len() as u64) > st.max_bytes {
            if let Some(mut f) = st.file.take() {
                let _ = f.flush();
            }
            let prev = st.log_dir.join("miniglass.prev.log");
            let cur = st.log_dir.join("miniglass.log");
            let _ = std::fs::remove_file(&prev);
            let _ = std::fs::rename(&cur, &prev);
            st.file = std::fs::File::create(&cur).ok();
            st.bytes_written = 0;
        }
        let Some(file) = st.file.as_mut() else {
            return Ok(buf.len());
        };
        let written = file.write(buf)?;
        st.bytes_written = st.bytes_written.saturating_add(written as u64);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let Ok(mut st) = self.inner.lock() else {
            return Ok(());
        };
        if let Some(file) = st.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SizeCappedLogWriter {
    type Writer = SizeCappedLogGuard<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        SizeCappedLogGuard { inner: &self.inner }
    }
}

pub(crate) fn append_crash_log_entry(crash_path: &Path, payload: &str, location: &str) {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let entry = format!(
        "[{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}] PANIC at {location}: {payload}\n",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, st.wMilliseconds
    );
    if let Some(parent) = crash_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crash_path)
    {
        let _ = std::io::Write::write_all(&mut file, entry.as_bytes());
        let _ = std::io::Write::flush(&mut file);
    }
}

pub(crate) fn write_panic_crash_log(crash_path: &Path, info: &std::panic::PanicHookInfo<'_>) {
    let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    };
    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
        .unwrap_or_else(|| "<unknown location>".to_string());
    append_crash_log_entry(crash_path, &payload, &location);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_rotation_moves_current_to_prev_and_replaces_old_prev() {
        let dir = std::env::temp_dir().join("miniglass_log_rotation_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let cur = dir.join("miniglass.log");
        let prev = dir.join("miniglass.prev.log");
        std::fs::write(&cur, "session-1").unwrap();
        rotate_log_file(&dir);
        assert!(!cur.exists());
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "session-1");

        std::fs::write(&cur, "session-2").unwrap();
        rotate_log_file(&dir);
        assert!(!cur.exists());
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "session-2");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn size_capped_log_writer_rotates_when_limit_exceeded() {
        let dir = std::env::temp_dir().join("miniglass_size_capped_log_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let writer = SizeCappedLogWriter::new(dir.clone(), 10).unwrap();
        {
            use tracing_subscriber::fmt::MakeWriter;
            let mut w = writer.make_writer();
            w.write_all(b"12345678").unwrap();
            w.write_all(b"abcdef").unwrap();
            w.flush().unwrap();
        }
        drop(writer);

        assert_eq!(
            std::fs::read_to_string(dir.join("miniglass.prev.log")).unwrap(),
            "12345678"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("miniglass.log")).unwrap(),
            "abcdef"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_log_appends_timestamped_entries() {
        let dir = std::env::temp_dir().join("miniglass_crash_log_test");
        let _ = std::fs::remove_dir_all(&dir);
        let crash_path = dir.join("miniglass-crash.log");

        append_crash_log_entry(&crash_path, "boom-1", "src/main.rs:42:5");
        append_crash_log_entry(&crash_path, "boom-2", "src/dock.rs:99:1");
        let contents = std::fs::read_to_string(&crash_path).unwrap();
        assert!(contents.contains("PANIC at src/main.rs:42:5: boom-1"));
        assert!(contents.contains("PANIC at src/dock.rs:99:1: boom-2"));
        assert_eq!(contents.lines().count(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
