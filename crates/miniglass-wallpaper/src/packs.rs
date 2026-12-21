use anyhow::{Context, Result};
use miniglass_core::config::WallpaperPackMode;
use miniglass_core::{atomic_write_file, MiniGlassConfig, ThemeId};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

#[derive(Debug, Clone, Copy)]
pub struct BundledWallpaper {
    pub filename: &'static str,
    pub bytes: &'static [u8],
}

#[derive(Debug, Clone, Copy)]
pub struct OnlineWallpaperSource {
    pub filename: &'static str,
    pub url: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeSyncState {
    Idle,
    Syncing(ThemeId),
    Completed {
        theme: ThemeId,
        downloaded: usize,
        total_in_pack: usize,
    },
    OfflineFallback {
        theme: ThemeId,
        reason: String,
    },
}

const LIQUID_GLASS_PACK: &[BundledWallpaper] = &[
    BundledWallpaper {
        filename: "01_cobalt_caustics.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "02_ocean_refraction.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "03_midnight_currents.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "04_azure_prism.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "05_sapphire_wave.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "06_aurora_refraction.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "07_deep_prism_drift.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "08_teal_caustic_silk.jpg",
        bytes: include_bytes!("../../../assets/wallpapers/liquid_glass/08_teal_caustic_silk.jpg"),
    },
    BundledWallpaper {
        filename: "09_cyan_refraction.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "10_deep_caustic_lens.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "11_cobalt_glass_folds.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "12_indigo_prism_mist.jpg",
        bytes: &[],
    },
];

const FROSTED_MATTE_PACK: &[BundledWallpaper] = &[
    BundledWallpaper {
        filename: "01_slate_monolith.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "02_indigo_horizon.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "03_architectural_folds.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "04_smoky_zenith.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "05_graphite_dunes.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "06_nordic_fog.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "07_basalt_planes.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "08_dusk_concrete.jpg",
        bytes: include_bytes!("../../../assets/wallpapers/frosted_matte/08_dusk_concrete.jpg"),
    },
    BundledWallpaper {
        filename: "09_charcoal_monolith.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "10_frosted_ridge.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "11_slate_horizon.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "12_mist_geometry.jpg",
        bytes: &[],
    },
];

const OLED_PURE_PACK: &[BundledWallpaper] = &[
    BundledWallpaper {
        filename: "01_obsidian_ribbon.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "02_eclipse_arc.jpg",
        bytes: include_bytes!("../../../assets/wallpapers/oled_pure/02_eclipse_arc.jpg"),
    },
    BundledWallpaper {
        filename: "03_nebula_vein.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "04_void_caustic.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "05_crimson_filament.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "06_cyber_horizon.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "07_midnight_halo.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "08_abyss_silk.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "09_pure_void_filament.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "10_obsidian_pulse.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "11_dark_eclipse_ribbon.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "12_midnight_ember_arc.jpg",
        bytes: &[],
    },
];

const CRYSTAL_LIGHT_PACK: &[BundledWallpaper] = &[
    BundledWallpaper {
        filename: "01_porcelain_prism.jpg",
        bytes: include_bytes!("../../../assets/wallpapers/crystal_light/01_porcelain_prism.jpg"),
    },
    BundledWallpaper {
        filename: "02_sky_refraction.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "03_pearl_geometry.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "04_glacier_veil.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "05_alabaster_wave.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "06_morning_prism.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "07_opal_silk.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "08_frost_horizon.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "09_ice_prism_veil.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "10_alabaster_caustics.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "11_pearl_refraction.jpg",
        bytes: &[],
    },
    BundledWallpaper {
        filename: "12_frost_silk_wave.jpg",
        bytes: &[],
    },
];

const PACK_VERSION: &str = "4";
const MAX_PACK_REDIRECTS: usize = 5;
const MAX_PACK_IMAGE_DIM: u32 = 16_384;
const ALLOWED_PACK_HOSTS: &[&str] = &["images.unsplash.com"];

const ONLINE_LIQUID_GLASS: &[OnlineWallpaperSource] = &[
    OnlineWallpaperSource {
        filename: "online_01_deep_cobalt_wave.jpg",
        url: "https://images.unsplash.com/photo-1614850523011-8f49ffc73908?auto=format&fit=crop&w=2560&q=85",
    },
    OnlineWallpaperSource {
        filename: "online_02_azure_fluid.jpg",
        url: "https://images.unsplash.com/photo-1756275539646-cd6ed909a973?auto=format&fit=crop&w=2560&q=85",
    },
];

const ONLINE_FROSTED_MATTE: &[OnlineWallpaperSource] = &[
    OnlineWallpaperSource {
        filename: "online_01_slate_gradient.jpg",
        url: "https://images.unsplash.com/photo-1533757704860-384affeed946?auto=format&fit=crop&w=2560&q=85",
    },
    OnlineWallpaperSource {
        filename: "online_02_charcoal_mist.jpg",
        url: "https://images.unsplash.com/photo-1541681799731-44dfb98b5a80?auto=format&fit=crop&w=2560&q=85",
    },
];

const ONLINE_OLED_PURE: &[OnlineWallpaperSource] = &[
    OnlineWallpaperSource {
        filename: "online_01_dark_void_light.jpg",
        url: "https://images.unsplash.com/photo-1534796636912-3b95b3ab5986?auto=format&fit=crop&w=2560&q=85",
    },
    OnlineWallpaperSource {
        filename: "online_02_obsidian_streak.jpg",
        url: "https://images.unsplash.com/photo-1475274047050-1d0c0975c63e?auto=format&fit=crop&w=2560&q=85",
    },
];

const ONLINE_CRYSTAL_LIGHT: &[OnlineWallpaperSource] = &[
    OnlineWallpaperSource {
        filename: "online_01_pearl_sky.jpg",
        url: "https://images.unsplash.com/photo-1558591710-4b4a1ae0f04d?auto=format&fit=crop&w=2560&q=85",
    },
    OnlineWallpaperSource {
        filename: "online_02_frosted_frost.jpg",
        url: "https://images.unsplash.com/photo-1516541196182-6bdb0516ed27?auto=format&fit=crop&w=2560&q=85",
    },
];

pub fn theme_slug(theme: ThemeId) -> &'static str {
    match theme {
        ThemeId::LiquidGlass => "liquid_glass",
        ThemeId::FrostedMatte => "frosted_matte",
        ThemeId::OledPure => "oled_pure",
        ThemeId::CrystalLight => "crystal_light",
    }
}

pub fn bundled_pack_for_theme(theme: ThemeId) -> &'static [BundledWallpaper] {
    match theme {
        ThemeId::LiquidGlass => LIQUID_GLASS_PACK,
        ThemeId::FrostedMatte => FROSTED_MATTE_PACK,
        ThemeId::OledPure => OLED_PURE_PACK,
        ThemeId::CrystalLight => CRYSTAL_LIGHT_PACK,
    }
}

fn online_sources_for_theme(theme: ThemeId) -> &'static [OnlineWallpaperSource] {
    match theme {
        ThemeId::LiquidGlass => ONLINE_LIQUID_GLASS,
        ThemeId::FrostedMatte => ONLINE_FROSTED_MATTE,
        ThemeId::OledPure => ONLINE_OLED_PURE,
        ThemeId::CrystalLight => ONLINE_CRYSTAL_LIGHT,
    }
}

pub fn packs_root_dir() -> PathBuf {
    MiniGlassConfig::config_dir()
        .join("wallpapers")
        .join("packs")
}

pub fn theme_pack_dir(theme: ThemeId) -> PathBuf {
    packs_root_dir().join(theme_slug(theme))
}

/// Ensures bundled starter wallpapers for `theme` are present inside `root/<theme>/`.
/// Existing files with matching size are left untouched, and user-added files are preserved.
pub fn ensure_theme_pack_installed_at(root: &Path, theme: ThemeId) -> Result<PathBuf> {
    let dir = root.join(theme_slug(theme));
    fs::create_dir_all(&dir)?;

    let version_path = dir.join(".pack_version");
    let current_ver = fs::read_to_string(&version_path).unwrap_or_default();
    if current_ver.trim() != PACK_VERSION {
        // Purge previously auto-downloaded online pack files once on pack version upgrade
        // so stale colorful assets are refreshed, while leaving user-added files intact.
        for src in online_sources_for_theme(theme) {
            let p = dir.join(src.filename);
            if p.is_file() {
                let _ = fs::remove_file(&p);
            }
        }
        let _ = fs::write(&version_path, PACK_VERSION);
    }

    let exe_pack = exe_relative_pack_dir(theme);
    for item in bundled_pack_for_theme(theme) {
        let dst = dir.join(item.filename);
        let source_bytes: Option<Vec<u8>> = exe_pack
            .as_ref()
            .map(|p| p.join(item.filename))
            .filter(|p| p.is_file())
            .and_then(|p| fs::read(p).ok());

        let payload: &[u8] = if let Some(ref disk_bytes) = source_bytes {
            disk_bytes.as_slice()
        } else if !item.bytes.is_empty() {
            item.bytes
        } else {
            // External pack folder is unavailable and this entry has no embedded fallback.
            continue;
        };

        let needs_write = match fs::metadata(&dst) {
            Ok(meta) => meta.len() != payload.len() as u64,
            Err(_) => true,
        };
        if needs_write {
            atomic_write_file(&dst, payload)?;
        }
    }
    Ok(dir)
}

fn exe_relative_pack_dir(theme: ThemeId) -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            let candidate = exe_dir
                .join("assets")
                .join("wallpapers")
                .join(theme_slug(theme));
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
    }

    #[cfg(any(debug_assertions, test))]
    {
        let workspace_candidate = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("assets")
            .join("wallpapers")
            .join(theme_slug(theme));
        if workspace_candidate.is_dir() {
            return Some(workspace_candidate);
        }
    }

    None
}

/// Installs all 4 curated theme starter packs into `%APPDATA%\MiniGlass\wallpapers\packs\`
/// once per process (fast idempotent check).
pub fn ensure_starter_packs_installed() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let root = packs_root_dir();
        let marker_path = root.join(format!(".packs_installed_v{PACK_VERSION}"));
        let marker_ok = marker_path.is_file()
            && ThemeId::all()
                .iter()
                .all(|t| root.join(theme_slug(*t)).is_dir());
        if marker_ok {
            return;
        }
        let mut all_ok = true;
        for theme in ThemeId::all() {
            if let Err(err) = ensure_theme_pack_installed_at(&root, theme) {
                tracing::warn!("failed to install starter pack {:?}: {err:?}", theme);
                all_ok = false;
            }
        }
        if all_ok {
            let _ = fs::write(&marker_path, PACK_VERSION);
        }
    });
}

/// Resolves the active folder path for `cfg.wallpaper.pack_mode`.
pub fn resolve_pack_folder(cfg: &MiniGlassConfig) -> PathBuf {
    ensure_starter_packs_installed();
    match cfg.wallpaper.pack_mode {
        WallpaperPackMode::AutoMatchTheme => theme_pack_dir(cfg.theme),
        WallpaperPackMode::ThemePack(theme) => theme_pack_dir(theme),
        WallpaperPackMode::CustomFolder => {
            let trimmed = cfg.wallpaper.folder_path.trim();
            if !trimmed.is_empty() && Path::new(trimmed).is_dir() {
                PathBuf::from(trimmed)
            } else {
                theme_pack_dir(cfg.theme)
            }
        }
    }
}

/// Spawns a non-blocking background thread to download curated free minimalist
/// wallpapers for `theme` into `%APPDATA%\MiniGlass\wallpapers\packs\<theme>\`.
/// Falls back cleanly to the bundled starter pack if offline or any transfer fails.
pub fn spawn_online_theme_pack_sync(
    theme: ThemeId,
    state: Arc<Mutex<ThemeSyncState>>,
    refresh_flag: Arc<std::sync::atomic::AtomicBool>,
) {
    let dest_root = packs_root_dir();
    spawn_online_theme_pack_sync_to(theme, dest_root, state, refresh_flag);
}

pub(crate) fn spawn_online_theme_pack_sync_to(
    theme: ThemeId,
    dest_root: PathBuf,
    state: Arc<Mutex<ThemeSyncState>>,
    refresh_flag: Arc<std::sync::atomic::AtomicBool>,
) {
    {
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*guard, ThemeSyncState::Syncing(_)) {
            return;
        }
        *guard = ThemeSyncState::Syncing(theme);
    }

    std::thread::spawn(move || {
        let result = sync_theme_pack_blocking(theme, &dest_root);
        let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
        match result {
            Ok((downloaded, total)) => {
                *guard = ThemeSyncState::Completed {
                    theme,
                    downloaded,
                    total_in_pack: total,
                };
                if downloaded > 0 {
                    refresh_flag.store(true, std::sync::atomic::Ordering::Release);
                }
            }
            Err(err) => {
                tracing::info!(
                    "Online wallpaper pack sync fell back to bundled starter pack for {:?}: {err}",
                    theme
                );
                *guard = ThemeSyncState::OfflineFallback {
                    theme,
                    reason: err.to_string(),
                };
            }
        }
    });
}

fn sync_theme_pack_blocking(theme: ThemeId, dest_root: &Path) -> Result<(usize, usize)> {
    let dir = ensure_theme_pack_installed_at(dest_root, theme)?;
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(5))
        .timeout_read(Duration::from_secs(8))
        .build();

    let mut downloaded = 0usize;
    let mut last_err: Option<anyhow::Error> = None;
    let sources = online_sources_for_theme(theme);

    for src in sources {
        let dst = dir.join(src.filename);
        if dst.is_file() && fs::metadata(&dst).map(|m| m.len() > 8192).unwrap_or(false) {
            continue;
        }
        match download_and_validate_image(&agent, src.url) {
            Ok(bytes) => {
                atomic_write_file(&dst, &bytes)?;
                downloaded += 1;
            }
            Err(err) => {
                last_err = Some(err);
            }
        }
    }

    let total_in_pack = fs::read_dir(&dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    e.path()
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| {
                            matches!(
                                ext.to_ascii_lowercase().as_str(),
                                "png" | "jpg" | "jpeg" | "bmp" | "webp"
                            )
                        })
                })
                .count()
        })
        .unwrap_or(bundled_pack_for_theme(theme).len());

    if downloaded == 0 {
        if let Some(err) = last_err {
            return Err(err);
        }
    }
    Ok((downloaded, total_in_pack))
}

fn validate_pack_https_url(url: &str) -> Result<()> {
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        anyhow::bail!("wallpaper URL contains disallowed characters");
    }
    let Some(rest) = url.strip_prefix("https://") else {
        anyhow::bail!("wallpaper URL must use HTTPS");
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        anyhow::bail!("invalid wallpaper URL authority");
    }
    let host = match authority.split_once(':') {
        Some((h, port)) => {
            if port != "443" {
                anyhow::bail!("disallowed wallpaper URL port: {port}");
            }
            h
        }
        None => authority,
    };
    let host_lower = host.to_ascii_lowercase();
    if !ALLOWED_PACK_HOSTS.contains(&host_lower.as_str()) {
        anyhow::bail!("wallpaper URL host not in allowlist: {host}");
    }
    Ok(())
}

fn resolve_pack_redirect_url(base: &str, location: &str) -> Result<String> {
    let loc = location.trim();
    if loc.contains("://") {
        validate_pack_https_url(loc)?;
        return Ok(loc.to_string());
    }
    if loc.starts_with('/') && !loc.starts_with("//") {
        let (_, rest) = base
            .split_once("://")
            .context("invalid base URL for redirect")?;
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let resolved = format!("https://{}{}", &rest[..authority_end], loc);
        validate_pack_https_url(&resolved)?;
        return Ok(resolved);
    }
    anyhow::bail!("disallowed wallpaper redirect location");
}

fn download_and_validate_image(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>> {
    const MAX_BYTES: usize = 10 * 1024 * 1024;
    let mut current_url = url.to_string();
    let mut final_resp = None;

    for hop in 0..=MAX_PACK_REDIRECTS {
        validate_pack_https_url(&current_url)?;
        let resp = agent
            .get(&current_url)
            .set("User-Agent", "MiniGlass-WallpaperSync/0.1")
            .call()?;
        let status = resp.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_PACK_REDIRECTS {
                anyhow::bail!("too many redirects while downloading wallpaper");
            }
            let location = resp
                .header("Location")
                .context("redirect response missing Location header")?;
            current_url = resolve_pack_redirect_url(&current_url, location)?;
            continue;
        }
        if !(200..300).contains(&status) {
            anyhow::bail!("unexpected HTTP status {status} for wallpaper download");
        }
        final_resp = Some(resp);
        break;
    }

    let resp = final_resp.context("wallpaper download did not complete")?;

    let mut bytes = Vec::with_capacity(256 * 1024);
    resp.into_reader()
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        anyhow::bail!("downloaded wallpaper exceeds 10MB limit");
    }
    if bytes.len() < 1024 {
        anyhow::bail!("downloaded payload too small");
    }

    // Validate actual image format and header dimensions before saving to disk.
    let mut reader = image::ImageReader::new(Cursor::new(&bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_PACK_IMAGE_DIM);
    limits.max_image_height = Some(MAX_PACK_IMAGE_DIM);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let (w, h) = reader.into_dimensions()?;
    if w == 0 || h == 0 || w > MAX_PACK_IMAGE_DIM || h > MAX_PACK_IMAGE_DIM {
        anyhow::bail!("downloaded wallpaper has invalid dimensions {}x{}", w, h);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn all_theme_packs_have_twelve_entries_one_embedded_fallback_and_valid_assets() {
        let mut total_wallpapers = 0usize;
        let mut total_embedded = 0usize;
        for theme in ThemeId::all() {
            let pack = bundled_pack_for_theme(theme);
            assert_eq!(
                pack.len(),
                12,
                "expected 12 wallpaper entries for {:?}",
                theme
            );
            total_wallpapers += pack.len();

            let unique_names: HashSet<&str> = pack.iter().map(|w| w.filename).collect();
            assert_eq!(
                unique_names.len(),
                pack.len(),
                "duplicate filenames in {:?} pack",
                theme
            );

            // Exactly one lightweight starter fallback must be embedded per theme.
            let embedded: Vec<&BundledWallpaper> =
                pack.iter().filter(|w| !w.bytes.is_empty()).collect();
            assert_eq!(
                embedded.len(),
                1,
                "expected exactly 1 embedded fallback wallpaper for {:?}",
                theme
            );
            total_embedded += embedded.len();
            image::load_from_memory(embedded[0].bytes).unwrap_or_else(|err| {
                panic!(
                    "failed to decode embedded fallback {:?}/{}: {err}",
                    theme, embedded[0].filename
                )
            });

            // When external assets are available (dev/test workspace), validate all 12 files on disk
            // and verify entries 09..=12 decode to exact 2560x1440 dimensions.
            if let Some(pack_dir) = exe_relative_pack_dir(theme) {
                for (idx, item) in pack.iter().enumerate() {
                    let path = pack_dir.join(item.filename);
                    assert!(
                        path.is_file(),
                        "missing external wallpaper asset {:?}",
                        path
                    );
                    if idx >= 8 {
                        let img = image::open(&path).unwrap_or_else(|err| {
                            panic!(
                                "failed to decode external wallpaper {:?}/{}: {err}",
                                theme, item.filename
                            )
                        });
                        assert_eq!(
                            (img.width(), img.height()),
                            (2560, 1440),
                            "unexpected dimensions for {:?}/{}",
                            theme,
                            item.filename
                        );

                        if theme == ThemeId::OledPure {
                            let rgb = img.to_rgb8();
                            let dark_pixels = rgb
                                .pixels()
                                .filter(|p| p[0] <= 4 && p[1] <= 4 && p[2] <= 4)
                                .count();
                            let total = (rgb.width() * rgb.height()) as usize;
                            assert!(
                                dark_pixels * 100 / total >= 70,
                                "OLED Pure wallpaper {} must remain majority true-black",
                                item.filename
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(
            total_wallpapers, 48,
            "expected 48 total wallpaper entries across all 4 themes"
        );
        assert_eq!(
            total_embedded, 4,
            "expected exactly 4 embedded fallback wallpapers (1 per theme)"
        );
    }

    #[test]
    fn ensure_theme_pack_installed_writes_non_empty_files() {
        let temp_root = std::env::temp_dir().join(format!(
            "miniglass_packs_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&temp_root);

        for theme in ThemeId::all() {
            let dir = ensure_theme_pack_installed_at(&temp_root, theme)
                .expect("install theme pack into temp dir");
            let mut count = 0usize;
            for entry in fs::read_dir(&dir).expect("read installed pack dir").flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("jpg"))
                {
                    let len = fs::metadata(&path).expect("stat wallpaper").len();
                    assert!(len > 0, "installed wallpaper {:?} must not be empty", path);
                    count += 1;
                }
            }
            let expected = if exe_relative_pack_dir(theme).is_some() {
                12
            } else {
                1
            };
            assert_eq!(count, expected, "unexpected installed count for {:?}", theme);
        }

        let _ = fs::remove_dir_all(&temp_root);
    }
}
