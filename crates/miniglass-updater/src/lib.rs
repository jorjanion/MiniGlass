pub mod semver;
pub mod verify;

use anyhow::{Context, Result};
use serde::Deserialize;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::semver::SemVer;
use crate::verify::{parse_sha256_sums, validate_zip_archive_safe, verify_file_hash};

const MAX_PACKAGE_BYTES: u64 = 250 * 1024 * 1024;
const MAX_CHECKSUMS_BYTES: u64 = 1024 * 1024;
const MAX_REDIRECTS: usize = 5;
const ALLOWED_GITHUB_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "api.github.com",
];

#[derive(Debug, Clone, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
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

/// Returns the private per-user staging directory for downloaded update artifacts.
pub fn update_stage_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        PathBuf::from(local)
            .join("MiniGlass")
            .join("update_stage")
    } else {
        std::env::temp_dir().join("MiniGlassUpdate")
    }
}

/// Validates a GitHub `owner/repo` string strictly against `[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+`.
pub fn validate_repo(repo: &str) -> Result<()> {
    let Some((owner, name)) = repo.split_once('/') else {
        anyhow::bail!("invalid GitHub repository format: {repo}");
    };
    if name.contains('/') {
        anyhow::bail!("invalid GitHub repository format: {repo}");
    }
    for seg in [owner, name] {
        if seg.is_empty()
            || seg == "."
            || seg == ".."
            || !seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        {
            anyhow::bail!("invalid GitHub repository format: {repo}");
        }
    }
    Ok(())
}

/// Validates that a release asset name is a single safe filename matching `[A-Za-z0-9._-]+`.
pub fn validate_asset_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name == "."
        || name.contains("..")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        anyhow::bail!("invalid release asset name: {name}");
    }
    Ok(())
}

/// Validates that a URL uses `https://` and targets an allowlisted GitHub host.
pub fn validate_github_https_url(url: &str) -> Result<()> {
    if url.is_empty()
        || url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        anyhow::bail!("invalid download URL");
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        anyhow::bail!("download URL must use https://");
    };
    if !scheme.eq_ignore_ascii_case("https") {
        anyhow::bail!("download URL must use https://");
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') {
        anyhow::bail!("invalid download URL authority");
    }
    let host = match authority.split_once(':') {
        Some((h, port)) => {
            if port != "443" {
                anyhow::bail!("download URL uses disallowed port: {port}");
            }
            h
        }
        None => authority,
    };
    let host_lower = host.to_ascii_lowercase();
    if !ALLOWED_GITHUB_HOSTS.contains(&host_lower.as_str()) {
        anyhow::bail!("download URL host not in GitHub allowlist: {host}");
    }
    Ok(())
}

fn resolve_redirect_url(base: &str, location: &str) -> Result<String> {
    let loc = location.trim();
    if loc.contains("://") {
        validate_github_https_url(loc)?;
        return Ok(loc.to_string());
    }
    if loc.starts_with('/') && !loc.starts_with("//") {
        let (_, rest) = base
            .split_once("://")
            .context("invalid base URL for redirect")?;
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let origin = format!("https://{}", &rest[..authority_end]);
        let resolved = format!("{origin}{loc}");
        validate_github_https_url(&resolved)?;
        return Ok(resolved);
    }
    anyhow::bail!("disallowed redirect location");
}

fn updater_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(60))
        .build()
}

fn get_github_https(url: &str, accept: Option<&str>) -> Result<ureq::Response> {
    let agent = updater_agent();
    let mut current_url = url.to_string();

    for hop in 0..=MAX_REDIRECTS {
        validate_github_https_url(&current_url)?;
        let mut req = agent
            .get(&current_url)
            .set("User-Agent", "MiniGlass-Updater/1.0");
        if let Some(a) = accept {
            req = req.set("Accept", a);
        }
        let resp = req.call()?;
        let status = resp.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_REDIRECTS {
                anyhow::bail!("too many redirects while downloading update");
            }
            let location = resp
                .header("Location")
                .context("redirect response missing Location header")?;
            current_url = resolve_redirect_url(&current_url, location)?;
            continue;
        }
        if !(200..300).contains(&status) {
            anyhow::bail!("unexpected HTTP status {status} for {current_url}");
        }
        return Ok(resp);
    }
    anyhow::bail!("too many redirects while downloading update")
}

fn validate_script_path(path: &Path, label: &str) -> Result<()> {
    let s = path.to_string_lossy();
    if s.is_empty() || s.chars().any(|c| c == '"' || c.is_control()) {
        anyhow::bail!("unsafe characters in {label} path");
    }
    Ok(())
}

fn read_checksums_bounded(path: &Path) -> Result<String> {
    let meta = fs::metadata(path).with_context(|| format!("stat {}", path.display()))?;
    if meta.len() > MAX_CHECKSUMS_BYTES {
        anyhow::bail!("SHA256SUMS.txt exceeds maximum allowed size");
    }
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_CHECKSUMS_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_CHECKSUMS_BYTES {
        anyhow::bail!("SHA256SUMS.txt exceeds maximum allowed size");
    }
    String::from_utf8(buf).context("SHA256SUMS.txt is not valid UTF-8")
}

fn verify_package_against_checksums(pkg_path: &Path, sums_path: &Path, asset_name: &str) -> Result<()> {
    let sums_raw = read_checksums_bounded(sums_path)?;
    let sums = parse_sha256_sums(&sums_raw);
    let expected = sums
        .get(asset_name)
        .context("asset missing from SHA256SUMS.txt")?;
    if !verify_file_hash(pkg_path, expected)? {
        anyhow::bail!("SHA-256 verification failed for {asset_name}");
    }
    if asset_name.to_ascii_lowercase().ends_with(".zip") {
        validate_zip_archive_safe(pkg_path)?;
    }
    Ok(())
}

pub fn check_latest_release(repo: &str, current_version: &str) -> Result<Option<ReleaseUpdateInfo>> {
    validate_repo(repo)?;
    let current = SemVer::parse(current_version).context("invalid current version")?;
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let resp = get_github_https(&url, Some("application/vnd.github+json"))?;

    let rel: GitHubRelease = resp.into_json()?;
    if rel.draft || rel.prerelease {
        return Ok(None);
    }
    let remote = match SemVer::parse(&rel.tag_name) {
        Some(v) => v,
        None => return Ok(None),
    };
    if remote.is_prerelease() || remote <= current {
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
    validate_asset_name(&asset.name)?;
    validate_github_https_url(&asset.browser_download_url)?;

    let checksums_url = match rel.assets.iter().find(|a| a.name == "SHA256SUMS.txt") {
        Some(a) => {
            validate_github_https_url(&a.browser_download_url)?;
            Some(a.browser_download_url.clone())
        }
        None => None,
    };

    Ok(Some(ReleaseUpdateInfo {
        version: rel.tag_name,
        asset_name: asset.name.clone(),
        download_url: asset.browser_download_url.clone(),
        checksums_url,
    }))
}

pub fn download_and_verify(info: &ReleaseUpdateInfo) -> Result<PathBuf> {
    validate_asset_name(&info.asset_name)?;
    let stage_dir = update_stage_dir();
    fs::create_dir_all(&stage_dir)?;
    let target_file = stage_dir.join(&info.asset_name);

    let Some(sums_url) = info.checksums_url.as_deref() else {
        let _ = fs::remove_file(&target_file);
        anyhow::bail!("release missing mandatory SHA256SUMS.txt");
    };

    if let Err(err) = validate_github_https_url(&info.download_url)
        .and_then(|()| validate_github_https_url(sums_url))
    {
        let _ = fs::remove_file(&target_file);
        return Err(err);
    }

    if let Err(err) = download_to_file(&info.download_url, &target_file, MAX_PACKAGE_BYTES) {
        let _ = fs::remove_file(&target_file);
        return Err(err);
    }

    let sums_path = stage_dir.join("SHA256SUMS.txt");
    let verify_result = (|| -> Result<()> {
        download_to_file(sums_url, &sums_path, MAX_CHECKSUMS_BYTES)?;
        verify_package_against_checksums(&target_file, &sums_path, &info.asset_name)
    })();

    if let Err(err) = verify_result {
        let _ = fs::remove_file(&target_file);
        let _ = fs::remove_file(&sums_path);
        return Err(err);
    }

    Ok(target_file)
}

fn download_to_file(url: &str, dest: &Path, max_bytes: u64) -> Result<()> {
    let resp = get_github_https(url, None)?;
    if let Some(cl) = resp
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
    {
        if cl > max_bytes {
            anyhow::bail!("download size {cl} exceeds maximum allowed size {max_bytes}");
        }
    }

    let mut reader = resp.into_reader().take(max_bytes.saturating_add(1));
    let mut out = File::create(dest)?;
    let copied = match std::io::copy(&mut reader, &mut out) {
        Ok(n) => n,
        Err(err) => {
            drop(out);
            let _ = fs::remove_file(dest);
            return Err(err.into());
        }
    };
    if copied > max_bytes {
        drop(out);
        let _ = fs::remove_file(dest);
        anyhow::bail!("download exceeded maximum allowed size {max_bytes}");
    }
    out.flush()?;
    out.sync_all()?;
    Ok(())
}

fn build_apply_update_script(pid: u32, downloaded_pkg: &Path, current_exe: &Path) -> Result<String> {
    validate_script_path(downloaded_pkg, "update package")?;
    validate_script_path(current_exe, "current executable")?;
    let msiexec_path = miniglass_core::system32_exe("msiexec.exe");
    validate_script_path(&msiexec_path, "msiexec.exe")?;

    let ps_esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let pkg = ps_esc(downloaded_pkg);
    let exe = ps_esc(current_exe);
    let msiexec = ps_esc(&msiexec_path);
    let stage_dir = downloaded_pkg.parent().unwrap_or_else(|| Path::new("."));
    let sums = ps_esc(&stage_dir.join("SHA256SUMS.txt"));
    let remove_stage_dir = if stage_dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| {
            n.eq_ignore_ascii_case("update_stage") || n.eq_ignore_ascii_case("MiniGlassUpdate")
        })
    {
        let stage = ps_esc(stage_dir);
        format!(
            "if ((Get-ChildItem -Path '{stage}' -Force -ErrorAction SilentlyContinue | Measure-Object).Count -eq 0) {{ Remove-Item -Path '{stage}' -Force -ErrorAction SilentlyContinue }}\n"
        )
    } else {
        String::new()
    };

    let cleanup = format!(
        "Remove-Item -Path '{pkg}' -Force -ErrorAction SilentlyContinue\n\
         Remove-Item -Path '{sums}' -Force -ErrorAction SilentlyContinue\n\
         if ($PSCommandPath) {{ Remove-Item -Path $PSCommandPath -Force -ErrorAction SilentlyContinue }}\n\
         {remove_stage_dir}"
    );

    let script = if downloaded_pkg
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("msi"))
    {
        format!(
            "Wait-Process -Id {pid} -ErrorAction SilentlyContinue\n\
             $msi = Start-Process -FilePath '{msiexec}' -ArgumentList '/i','\"{pkg}\"','/qn','/norestart' -Wait -PassThru\n\
             $installedExe = Join-Path $env:LOCALAPPDATA 'MiniGlass\\miniglass.exe'\n\
             if ($msi -and ($msi.ExitCode -eq 0 -or $msi.ExitCode -eq 3010) -and (Test-Path $installedExe)) {{\n\
                 Start-Process -FilePath $installedExe\n\
             }} else {{\n\
                 Start-Process -FilePath '{exe}'\n\
             }}\n\
             {cleanup}",
        )
    } else {
        let install_dir = ps_esc(current_exe.parent().unwrap_or_else(|| Path::new(".")));
        format!(
            "Wait-Process -Id {pid} -ErrorAction SilentlyContinue\n\
             for ($attempt = 1; $attempt -le 5; $attempt++) {{\n\
                 try {{\n\
                     Expand-Archive -Path '{pkg}' -DestinationPath '{install_dir}' -Force -ErrorAction Stop\n\
                     break\n\
                 }} catch {{\n\
                     if ($attempt -lt 5) {{\n\
                         Start-Sleep -Milliseconds 400\n\
                     }}\n\
                 }}\n\
             }}\n\
             Start-Process -FilePath '{exe}'\n\
             {cleanup}",
        )
    };
    Ok(script)
}

/// Checks fullscreen state, re-verifies the staged package hash to close the TOCTOU window,
/// and either defers or spawns a silent external helper to apply the update after this
/// process exits, then relaunches MiniGlass.
pub fn apply_update_if_safe(
    downloaded_pkg: &Path,
    version: &str,
    defer_in_fullscreen: bool,
) -> Result<UpdateOutcome> {
    if defer_in_fullscreen && miniglass_core::is_fullscreen_or_busy().is_fullscreen() {
        return Ok(UpdateOutcome::DeferredFullscreen(version.to_string()));
    }

    let asset_name = downloaded_pkg
        .file_name()
        .and_then(|n| n.to_str())
        .context("update package missing valid filename")?;
    validate_asset_name(asset_name)?;

    let stage_dir = downloaded_pkg
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let sums_path = stage_dir.join("SHA256SUMS.txt");
    verify_package_against_checksums(downloaded_pkg, &sums_path, asset_name)?;

    let current_exe = std::env::current_exe()?;
    let pid = std::process::id();
    let script_path = stage_dir.join("apply_update.ps1");
    let script = build_apply_update_script(pid, downloaded_pkg, &current_exe)?;

    fs::write(&script_path, script)?;

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let ps_exe = miniglass_core::system32_exe(r"WindowsPowerShell\v1.0\powershell.exe");
        Command::new(ps_exe)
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
        let script = build_apply_update_script(1234, msi, exe).unwrap();
        let msiexec = miniglass_core::system32_exe("msiexec.exe");
        assert!(script.contains(&format!(
            "Start-Process -FilePath '{}'",
            msiexec.to_string_lossy().replace('\'', "''")
        )));
        assert!(script.contains("$installedExe = Join-Path $env:LOCALAPPDATA 'MiniGlass\\miniglass.exe'"));
        assert!(script.contains("Start-Process -FilePath $installedExe"));
        assert!(script.contains(
            "Start-Process -FilePath 'C:\\Users\\O''Connor\\AppData\\Local\\MiniGlass\\miniglass.exe'"
        ));
        assert!(!script.contains("-FilePath '\""));
        assert!(script.contains(
            "Remove-Item -Path 'C:\\Temp\\MiniGlass-v0.2.0-x64.msi' -Force -ErrorAction SilentlyContinue"
        ));
        assert!(script.contains("Remove-Item -Path $PSCommandPath -Force -ErrorAction SilentlyContinue"));
    }

    #[test]
    fn portable_update_script_has_retry_loop_and_cleanup() {
        let zip = Path::new(r"C:\Temp\MiniGlassUpdate\MiniGlass-v0.2.0-x64-portable.zip");
        let exe = Path::new(r"C:\Portable\MiniGlass\miniglass.exe");
        let script = build_apply_update_script(4321, zip, exe).unwrap();
        assert!(script.contains("for ($attempt = 1; $attempt -le 5; $attempt++)"));
        assert!(script.contains(
            "Expand-Archive -Path 'C:\\Temp\\MiniGlassUpdate\\MiniGlass-v0.2.0-x64-portable.zip' -DestinationPath 'C:\\Portable\\MiniGlass' -Force -ErrorAction Stop"
        ));
        assert!(script.contains("Start-Sleep -Milliseconds 400"));
        assert!(script.contains("Start-Process -FilePath 'C:\\Portable\\MiniGlass\\miniglass.exe'"));
        assert!(script.contains(
            "Remove-Item -Path 'C:\\Temp\\MiniGlassUpdate\\MiniGlass-v0.2.0-x64-portable.zip' -Force -ErrorAction SilentlyContinue"
        ));
        assert!(script.contains(
            "Remove-Item -Path 'C:\\Temp\\MiniGlassUpdate\\SHA256SUMS.txt' -Force -ErrorAction SilentlyContinue"
        ));
        assert!(script.contains(
            "Remove-Item -Path 'C:\\Temp\\MiniGlassUpdate' -Force -ErrorAction SilentlyContinue"
        ));
    }

    #[test]
    fn update_script_rejects_quotes_and_control_chars() {
        let good_exe = Path::new(r"C:\Portable\MiniGlass\miniglass.exe");
        assert!(build_apply_update_script(1, Path::new("C:\\Temp\\bad\"pkg.msi"), good_exe).is_err());
        assert!(build_apply_update_script(1, Path::new("C:\\Temp\\bad\npkg.msi"), good_exe).is_err());
    }

    #[test]
    fn download_and_verify_fails_closed_without_checksums() {
        let stage_dir = update_stage_dir();
        fs::create_dir_all(&stage_dir).unwrap();
        let asset_name = format!("MiniGlass-missing-sums-test-{}.msi", std::process::id());
        let partial_file = stage_dir.join(&asset_name);
        fs::write(&partial_file, b"partial-bytes").unwrap();
        assert!(partial_file.exists());

        let info = ReleaseUpdateInfo {
            version: "v9.9.9".to_string(),
            asset_name,
            download_url: "https://github.com/jorjanion/MiniGlass/releases/download/v9.9.9/a.msi"
                .to_string(),
            checksums_url: None,
        };

        let err = download_and_verify(&info).unwrap_err();
        assert!(
            err.to_string()
                .contains("release missing mandatory SHA256SUMS.txt"),
            "unexpected error: {err}"
        );
        assert!(!partial_file.exists());
    }

    #[test]
    fn asset_name_validation_rejects_traversal_and_bad_chars() {
        assert!(validate_asset_name("MiniGlass-v1.0.5-x64.msi").is_ok());
        assert!(validate_asset_name("MiniGlass-v1.0.5-x64-portable.zip").is_ok());
        assert!(validate_asset_name("SHA256SUMS.txt").is_ok());
        assert!(validate_asset_name(r"..\evil.msi").is_err());
        assert!(validate_asset_name("sub/evil.msi").is_err());
        assert!(validate_asset_name("bad\"name.msi").is_err());
        assert!(validate_asset_name("bad name.msi").is_err());
        assert!(validate_asset_name("..").is_err());
        assert!(validate_asset_name("").is_err());
    }

    #[test]
    fn url_validation_enforces_https_and_github_allowlist() {
        assert!(validate_github_https_url(
            "https://github.com/jorjanion/MiniGlass/releases/download/v1.0.5/app.msi"
        )
        .is_ok());
        assert!(validate_github_https_url(
            "https://objects.githubusercontent.com/github-production-release-asset/123"
        )
        .is_ok());
        assert!(validate_github_https_url(
            "https://release-assets.githubusercontent.com/asset"
        )
        .is_ok());
        assert!(validate_github_https_url(
            "https://api.github.com/repos/jorjanion/MiniGlass/releases/latest"
        )
        .is_ok());

        assert!(validate_github_https_url("http://github.com/a/b").is_err());
        assert!(validate_github_https_url("https://evil.com/a.msi").is_err());
        assert!(validate_github_https_url("https://github.com.evil.com/a.msi").is_err());
        assert!(validate_github_https_url("https://github.com@evil.com/a.msi").is_err());
        assert!(validate_github_https_url("https://github.com:8443/a.msi").is_err());
        assert!(validate_github_https_url("file:///C:/evil.msi").is_err());
    }

    #[test]
    fn repo_validation_rejects_injection() {
        assert!(validate_repo("jorjanion/MiniGlass").is_ok());
        assert!(validate_repo("org_1/repo-2.rs").is_ok());
        assert!(validate_repo("foo/bar?x=1").is_err());
        assert!(validate_repo("../evil").is_err());
        assert!(validate_repo("foo/../bar").is_err());
        assert!(validate_repo("foo/bar/baz").is_err());
        assert!(validate_repo("onlyowner").is_err());
        assert!(validate_repo("").is_err());
    }
}
