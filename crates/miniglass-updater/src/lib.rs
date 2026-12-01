pub mod semver;
pub mod verify;

use anyhow::{Context, Result};
use serde::Deserialize;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::semver::SemVer;
use crate::verify::{parse_sha256_sums, verify_file_hash};

#[derive(Debug, Clone, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Clone)]
pub struct ReleaseUpdateInfo {
    pub version: String,
    pub asset_name: String,
    pub download_url: String,
    pub checksums_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    UpToDate,
    Available(String),
    DeferredFullscreen(String),
    InstallingAndRestarting(String),
}

pub fn is_portable_mode() -> bool {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("portable.flag").exists();
        }
    }
    false
}

pub fn check_latest_release(repo: &str, current_version: &str) -> Result<Option<ReleaseUpdateInfo>> {
    let current = SemVer::parse(current_version).context("invalid current version")?;
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = ureq::get(&url)
        .set("User-Agent", "MiniGlass-Updater/1.0")
        .set("Accept", "application/vnd.github+json")
        .call()?;

    let rel: GitHubRelease = resp.into_json()?;
    let remote = match SemVer::parse(&rel.tag_name) {
        Some(v) => v,
        None => return Ok(None),
    };
    if remote <= current {
        return Ok(None);
    }

    let portable = is_portable_mode();
    let suffix = if portable {
        "-x64-portable.zip"
    } else {
        "-x64.msi"
    };
    let asset = rel
        .assets
        .iter()
        .find(|a| a.name.ends_with(suffix))
        .context("matching release asset not found")?;
    let checksums_url = rel
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .map(|a| a.browser_download_url.clone());

    Ok(Some(ReleaseUpdateInfo {
        version: rel.tag_name,
        asset_name: asset.name.clone(),
        download_url: asset.browser_download_url.clone(),
        checksums_url,
    }))
}

pub fn download_and_verify(info: &ReleaseUpdateInfo) -> Result<PathBuf> {
    let stage_dir = std::env::temp_dir().join("MiniGlassUpdate");
    fs::create_dir_all(&stage_dir)?;
    let target_file = stage_dir.join(&info.asset_name);

    download_to_file(&info.download_url, &target_file)?;

    if let Some(sums_url) = &info.checksums_url {
        let sums_path = stage_dir.join("SHA256SUMS.txt");
        download_to_file(sums_url, &sums_path)?;
        let sums_raw = fs::read_to_string(&sums_path)?;
        let sums = parse_sha256_sums(&sums_raw);
        let expected = sums
            .get(&info.asset_name)
            .context("asset missing from SHA256SUMS.txt")?;
        if !verify_file_hash(&target_file, expected)? {
            let _ = fs::remove_file(&target_file);
            anyhow::bail!("SHA-256 verification failed for {}", info.asset_name);
        }
    }

    Ok(target_file)
}

fn download_to_file(url: &str, dest: &Path) -> Result<()> {
    let resp = ureq::get(url)
        .set("User-Agent", "MiniGlass-Updater/1.0")
        .call()?;
    let mut reader = resp.into_reader();
    let mut out = File::create(dest)?;
    std::io::copy(&mut reader, &mut out)?;
    out.flush()?;
    Ok(())
}

fn build_apply_update_script(pid: u32, downloaded_pkg: &Path, current_exe: &Path) -> String {
    let ps_esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let pkg = ps_esc(downloaded_pkg);
    let exe = ps_esc(current_exe);

    if downloaded_pkg
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("msi"))
    {
        format!(
            "Wait-Process -Id {pid} -ErrorAction SilentlyContinue\n\
             Start-Process msiexec.exe -ArgumentList '/i','\"{pkg}\"','/qn','/norestart' -Wait\n\
             Start-Process -FilePath '{exe}'\n",
        )
    } else {
        let install_dir = ps_esc(current_exe.parent().unwrap_or_else(|| Path::new(".")));
        format!(
            "Wait-Process -Id {pid} -ErrorAction SilentlyContinue\n\
             Expand-Archive -Path '{pkg}' -DestinationPath '{install_dir}' -Force\n\
             Start-Process -FilePath '{exe}'\n",
        )
    }
}

/// Checks fullscreen state and either defers or spawns a silent external helper
/// to apply the update after this process exits, then relaunches MiniGlass.
pub fn apply_update_if_safe(
    downloaded_pkg: &Path,
    version: &str,
    defer_in_fullscreen: bool,
) -> Result<UpdateOutcome> {
    if defer_in_fullscreen && miniglass_core::is_fullscreen_or_busy().is_fullscreen() {
        return Ok(UpdateOutcome::DeferredFullscreen(version.to_string()));
    }

    let current_exe = std::env::current_exe()?;
    let pid = std::process::id();
    let stage_dir = downloaded_pkg
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let script_path = stage_dir.join("apply_update.ps1");
    let script = build_apply_update_script(pid, downloaded_pkg, &current_exe);

    fs::write(&script_path, script)?;

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                &script_path.to_string_lossy(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
    }

    Ok(UpdateOutcome::InstallingAndRestarting(version.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_script_quotes_paths_cleanly() {
        let msi = Path::new(r"C:\Temp\MiniGlass-v0.2.0-x64.msi");
        let exe = Path::new(r"C:\Users\O'Connor\AppData\Local\MiniGlass\miniglass.exe");
        let script = build_apply_update_script(1234, msi, exe);
        assert!(script.contains("Start-Process -FilePath 'C:\\Users\\O''Connor\\AppData\\Local\\MiniGlass\\miniglass.exe'"));
        assert!(!script.contains("-FilePath '\""));
    }
}
