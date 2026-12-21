use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{
    GetTokenInformation, LookupAccountSidW, TokenUser, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const RUN_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE_NAME: PCWSTR = w!("MiniGlass");
const TASK_NAME: &str = "MiniGlassAutostart";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
static TASK_XML_COUNTER: AtomicU64 = AtomicU64::new(0);

fn sanitize_exe_path(exe_path: &str) -> anyhow::Result<String> {
    let mut s = exe_path.trim();
    while s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s = &s[1..s.len() - 1];
    }
    if s.is_empty() {
        anyhow::bail!("exe_path must not be empty");
    }
    if s.contains(['"', '\0', '\r', '\n']) {
        anyhow::bail!("exe_path contains invalid characters");
    }
    Ok(s.to_string())
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn current_user_id_from_token() -> Option<String> {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return None;
        }
        let result = (|| -> Option<String> {
            let mut needed = 0u32;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
            if needed == 0 {
                return None;
            }
            let mut buf = vec![0u64; (needed as usize).div_ceil(std::mem::size_of::<u64>())];
            let buf_bytes = (buf.len() * std::mem::size_of::<u64>()) as u32;
            GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr() as *mut _),
                buf_bytes,
                &mut needed,
            )
            .ok()?;
            if (needed as usize) < std::mem::size_of::<TOKEN_USER>() {
                return None;
            }
            let token_user = std::ptr::read_unaligned(buf.as_ptr() as *const TOKEN_USER);
            let sid = token_user.User.Sid;

            let mut name_len = 0u32;
            let mut domain_len = 0u32;
            let mut sid_use = SID_NAME_USE::default();
            let _ = LookupAccountSidW(
                PCWSTR::null(),
                sid,
                PWSTR::null(),
                &mut name_len,
                PWSTR::null(),
                &mut domain_len,
                &mut sid_use,
            );
            if name_len == 0 {
                return None;
            }
            let mut name_buf = vec![0u16; name_len as usize];
            let mut domain_buf = vec![0u16; domain_len.max(1) as usize];
            LookupAccountSidW(
                PCWSTR::null(),
                sid,
                PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                PWSTR(domain_buf.as_mut_ptr()),
                &mut domain_len,
                &mut sid_use,
            )
            .ok()?;

            let user = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let domain = String::from_utf16_lossy(&domain_buf[..domain_len as usize]);
            if user.is_empty() {
                None
            } else if domain.is_empty() {
                Some(user)
            } else {
                Some(format!("{domain}\\{user}"))
            }
        })();
        let _ = CloseHandle(token);
        result
    }
}

pub fn current_user_id() -> Option<String> {
    if let Some(id) = current_user_id_from_token() {
        return Some(id);
    }
    let user = std::env::var("USERNAME").ok().filter(|s| !s.is_empty())?;
    if let Ok(domain) = std::env::var("USERDOMAIN") {
        if !domain.is_empty() {
            return Some(format!("{domain}\\{user}"));
        }
    }
    Some(user)
}

pub fn build_task_xml_for_user(exe_path: &str, user_id: &str) -> String {
    let mut clean_exe = exe_path.trim();
    while clean_exe.len() >= 2 && clean_exe.starts_with('"') && clean_exe.ends_with('"') {
        clean_exe = &clean_exe[1..clean_exe.len() - 1];
    }
    let command_str = if clean_exe.contains(' ') {
        format!("\"{clean_exe}\"")
    } else {
        clean_exe.to_string()
    };
    let escaped_exe = xml_escape(&command_str);
    let escaped_user = xml_escape(user_id);
    let working_dir = Path::new(clean_exe)
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ".".to_string());
    let escaped_dir = xml_escape(&working_dir);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{escaped_user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{escaped_user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>false</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{escaped_exe}</Command>
      <WorkingDirectory>{escaped_dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>"#
    )
}

pub fn build_task_xml(exe_path: &str) -> String {
    let user_id = current_user_id().unwrap_or_default();
    build_task_xml_for_user(exe_path, &user_id)
}

fn encode_utf16le_with_bom(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(2 + text.len() * 2);
    bytes.extend_from_slice(&[0xFF, 0xFE]);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

fn is_task_autostart_enabled() -> bool {
    Command::new(crate::win32_safe::system32_exe("schtasks.exe"))
        .args(["/Query", "/TN", TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn is_registry_autostart_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_QUERY_VALUE, &mut hkey).is_ok() {
            let exists = RegQueryValueExW(hkey, VALUE_NAME, None, None, None, None).is_ok();
            let _ = RegCloseKey(hkey);
            return exists;
        }
    }
    false
}

fn set_registry_autostart(enabled: bool, exe_path: &str) -> anyhow::Result<()> {
    unsafe {
        let mut hkey = HKEY::default();
        if enabled {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY,
                0,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
            .ok()?;
            let clean_exe = sanitize_exe_path(exe_path)?;
            let quoted = format!("\"{clean_exe}\"");
            let mut wide: Vec<u16> = quoted.encode_utf16().collect();
            wide.push(0);
            let byte_slice =
                std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            let res = RegSetValueExW(hkey, VALUE_NAME, 0, REG_SZ, Some(byte_slice)).ok();
            let _ = RegCloseKey(hkey);
            res?;
        } else if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, 0, KEY_SET_VALUE, &mut hkey).is_ok() {
            let err = RegDeleteValueW(hkey, VALUE_NAME);
            let _ = RegCloseKey(hkey);
            // ERROR_FILE_NOT_FOUND (2) is expected if autostart was already disabled
            if err.is_err() && err != windows::Win32::Foundation::ERROR_FILE_NOT_FOUND {
                err.ok()?;
            }
        }
    }
    Ok(())
}

fn write_unique_task_xml(bytes: &[u8]) -> anyhow::Result<std::path::PathBuf> {
    let dir = crate::config::MiniGlassConfig::config_dir();
    fs::create_dir_all(&dir)?;
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for _ in 0..16 {
        let seq = TASK_XML_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!("miniglass_task_{pid}_{nanos:x}_{seq}.xml"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut f) => {
                if let Err(err) = f.write_all(bytes).and_then(|()| f.sync_all()) {
                    drop(f);
                    let _ = fs::remove_file(&candidate);
                    return Err(err.into());
                }
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::bail!("could not create unique temporary task XML file")
}

fn create_scheduled_autostart_task(exe_path: &str) -> anyhow::Result<()> {
    let clean_exe = sanitize_exe_path(exe_path)?;
    let user_id = current_user_id()
        .ok_or_else(|| anyhow::anyhow!("Could not determine current Windows user ID"))?;
    let xml = build_task_xml_for_user(&clean_exe, &user_id);
    let tmp_xml = write_unique_task_xml(&encode_utf16le_with_bom(&xml))?;
    let output = Command::new(crate::win32_safe::system32_exe("schtasks.exe"))
        .args(["/Create", "/F", "/TN", TASK_NAME, "/XML"])
        .arg(&tmp_xml)
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let _ = fs::remove_file(&tmp_xml);
    match output {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let detail = if !stderr.is_empty() { stderr } else { stdout };
            if detail.is_empty() {
                anyhow::bail!("schtasks /Create exited with {}", out.status);
            } else {
                anyhow::bail!("schtasks /Create exited with {}: {detail}", out.status);
            }
        }
        Err(e) => Err(e.into()),
    }
}

fn delete_scheduled_autostart_task() {
    let _ = Command::new(crate::win32_safe::system32_exe("schtasks.exe"))
        .args(["/Delete", "/F", "/TN", TASK_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn is_autostart_enabled() -> bool {
    is_task_autostart_enabled() || is_registry_autostart_enabled()
}

pub fn set_autostart(enabled: bool, exe_path: &str) -> anyhow::Result<()> {
    if enabled {
        match create_scheduled_autostart_task(exe_path) {
            Ok(()) => {
                // Remove legacy HKCU Run entry so Windows Explorer does not launch a delayed duplicate.
                let _ = set_registry_autostart(false, exe_path);
                Ok(())
            }
            Err(err) => {
                tracing::warn!("Scheduled task autostart failed, falling back to HKCU Run: {err:?}");
                set_registry_autostart(true, exe_path)
            }
        }
    } else {
        delete_scheduled_autostart_task();
        set_registry_autostart(false, exe_path)
    }
}

/// Migrates existing HKCU\...\Run autostart users to the zero-delay Task Scheduler logon task,
/// and removes any duplicate Run entry recreated by an installer upgrade.
pub fn migrate_legacy_autostart_if_needed(exe_path: &str) {
    if is_registry_autostart_enabled() {
        let _ = set_autostart(true, exe_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_xml_escapes_paths_and_sets_immediate_logon_priority() {
        let xml = build_task_xml_for_user(
            r"C:\Program Files\Mini & Glass\miniglass.exe",
            r"PC\Alice & Bob",
        );
        assert!(xml.contains("<LogonTrigger>"));
        assert!(xml.contains("<UserId>PC\\Alice &amp; Bob</UserId>"));
        assert_eq!(xml.matches("<UserId>PC\\Alice &amp; Bob</UserId>").count(), 2);
        assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(xml.contains("<Priority>4</Priority>"));
        assert!(!xml.contains("<Delay>"));
        assert!(xml.contains(r#"<Command>&quot;C:\Program Files\Mini &amp; Glass\miniglass.exe&quot;</Command>"#));
        assert!(xml.contains(r"<WorkingDirectory>C:\Program Files\Mini &amp; Glass</WorkingDirectory>"));
        let encoded = encode_utf16le_with_bom(&xml);
        assert_eq!(&encoded[..2], &[0xFF, 0xFE]);
    }

    #[test]
    fn current_user_id_resolves_non_empty() {
        let user_id = current_user_id();
        assert!(user_id.as_deref().is_some_and(|s| !s.is_empty()));
    }

    #[test]
    fn sanitize_exe_path_strips_outer_quotes_and_rejects_bad_chars() {
        assert_eq!(
            sanitize_exe_path(r#"  "C:\Program Files\MiniGlass\miniglass.exe"  "#).unwrap(),
            r"C:\Program Files\MiniGlass\miniglass.exe"
        );
        assert!(sanitize_exe_path("").is_err());
        assert!(sanitize_exe_path(r#"C:\bad"path\app.exe"#).is_err());
        assert!(sanitize_exe_path("C:\\bad\0path\\app.exe").is_err());
        assert!(sanitize_exe_path("C:\\bad\r\npath\\app.exe").is_err());
    }
}
