use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use windows::core::GUID;
#[cfg(windows)]
use windows::Win32::System::Com::CoTaskMemFree;
#[cfg(windows)]
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_LocalAppData,
    FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile, FOLDERID_RoamingAppData,
    FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
};

pub const DEFAULT_MAX_DEPTH: usize = 4;
pub const DEFAULT_BUDGET_MS: u64 = 200;
pub const DEFAULT_MAX_RESULTS: usize = 12;
const EVERYTHING_CLI_TIMEOUT: Duration = Duration::from_secs(3);
const EVERYTHING_CLI_MAX_STDOUT_BYTES: u64 = 256 * 1024;
const EVERYTHING_CLI_POLL_INTERVAL: Duration = Duration::from_millis(20);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMatch {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

pub struct FileSearchService {
    req_tx: mpsc::Sender<(u64, String)>,
    res_rx: mpsc::Receiver<(u64, Vec<FileMatch>)>,
    latest_query_id: Arc<AtomicU64>,
    searching: Arc<AtomicBool>,
    current_query_id: u64,
    current_query: String,
    results: Vec<FileMatch>,
}

impl Default for FileSearchService {
    fn default() -> Self {
        Self::new()
    }
}

impl FileSearchService {
    pub fn new() -> Self {
        let (req_tx, req_rx) = mpsc::channel::<(u64, String)>();
        let (res_tx, res_rx) = mpsc::channel::<(u64, Vec<FileMatch>)>();
        let latest_query_id = Arc::new(AtomicU64::new(0));
        let searching = Arc::new(AtomicBool::new(false));

        let worker_latest = Arc::clone(&latest_query_id);
        let worker_searching = Arc::clone(&searching);
        let _ = std::thread::Builder::new()
            .name("miniglass-file-search".to_string())
            .spawn(move || {
                while let Ok(mut pending) = req_rx.recv() {
                    // Drain queued queries so rapid typing only runs the newest request.
                    while let Ok(newer) = req_rx.try_recv() {
                        pending = newer;
                    }
                    let (qid, query) = pending;
                    if worker_latest.load(Ordering::Acquire) != qid {
                        continue;
                    }
                    worker_searching.store(true, Ordering::Release);
                    let matches = search_files_sync(&query, || {
                        worker_latest.load(Ordering::Acquire) != qid
                    });
                    if worker_latest.load(Ordering::Acquire) == qid {
                        let _ = res_tx.send((qid, matches));
                    }
                    worker_searching.store(false, Ordering::Release);
                }
            });

        Self {
            req_tx,
            res_rx,
            latest_query_id,
            searching,
            current_query_id: 0,
            current_query: String::new(),
            results: Vec::new(),
        }
    }

    pub fn request_search(&mut self, query: &str) -> u64 {
        let trimmed = query.trim();
        if trimmed == self.current_query && self.current_query_id != 0 {
            return self.current_query_id;
        }
        self.current_query = trimmed.to_string();
        self.current_query_id = self.current_query_id.saturating_add(1);
        self.latest_query_id
            .store(self.current_query_id, Ordering::Release);

        if trimmed.is_empty() {
            self.results.clear();
            return self.current_query_id;
        }

        let _ = self.req_tx.send((self.current_query_id, trimmed.to_string()));
        self.current_query_id
    }

    pub fn cancel(&mut self) {
        if !self.current_query.is_empty() || !self.results.is_empty() {
            self.current_query.clear();
            self.results.clear();
            self.current_query_id = self.current_query_id.saturating_add(1);
            self.latest_query_id
                .store(self.current_query_id, Ordering::Release);
        }
    }

    pub fn poll(&mut self) -> bool {
        let mut updated = false;
        while let Ok((qid, matches)) = self.res_rx.try_recv() {
            if qid == self.current_query_id {
                self.results = matches;
                updated = true;
            }
        }
        updated
    }

    pub fn results(&self) -> &[FileMatch] {
        &self.results
    }

    pub fn is_searching(&self) -> bool {
        self.searching.load(Ordering::Acquire)
    }

    pub fn current_query(&self) -> &str {
        &self.current_query
    }

    pub fn current_query_id(&self) -> u64 {
        self.current_query_id
    }
}

pub fn find_everything_cli() -> Option<PathBuf> {
    static CACHE: OnceLock<Option<PathBuf>> = OnceLock::new();
    CACHE.get_or_init(find_everything_cli_uncached).clone()
}

fn find_everything_cli_uncached() -> Option<PathBuf> {
    let pf = std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    let pf86 = std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
    let default_paths = [
        pf.join("Everything").join("es.exe"),
        pf86.join("Everything").join("es.exe"),
    ];
    for candidate in &default_paths {
        if candidate.is_file() {
            return Some(candidate.clone());
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("es.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Validates a query before passing it to Everything's `es.exe` CLI.
/// Returns `None` if the query is empty, contains control characters, or has
/// any whitespace-separated token starting with `-` or `/` that `es.exe` could
/// interpret as a CLI option (such as `-export-txt` or `/save-settings`).
pub(crate) fn sanitize_everything_query(query: &str) -> Option<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let mut safe_tokens = Vec::new();
    for token in trimmed.split_whitespace() {
        let stripped = token.trim_start_matches(['"', '\'']);
        if stripped.is_empty() || stripped.starts_with('-') || stripped.starts_with('/') {
            return None;
        }
        safe_tokens.push(token);
    }
    if safe_tokens.is_empty() {
        return None;
    }
    Some(safe_tokens.join(" "))
}

#[derive(Debug, Clone)]
pub struct KnownFolderEntry {
    pub display_name: &'static str,
    pub aliases: &'static [&'static str],
    pub path: PathBuf,
}

fn normalize_for_match(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            _ => c,
        })
        .collect()
}

#[cfg(windows)]
fn resolve_known_folder(rfid: &GUID) -> Option<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(rfid, KF_FLAG_DEFAULT, None).ok()?;
        let path_str = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        path_str.map(PathBuf::from).filter(|p| p.is_dir())
    }
}

fn build_known_folders() -> Vec<KnownFolderEntry> {
    let profile_fallback = std::env::var_os("USERPROFILE").map(PathBuf::from);
    let fallback_sub = |sub: &str| -> Option<PathBuf> {
        profile_fallback
            .as_ref()
            .map(|p| p.join(sub))
            .filter(|p| p.is_dir())
    };

    #[cfg(windows)]
    let resolve = |rfid: &GUID, sub: Option<&str>| -> Option<PathBuf> {
        resolve_known_folder(rfid).or_else(|| sub.and_then(fallback_sub))
    };

    #[cfg(not(windows))]
    let resolve = |sub: Option<&str>| -> Option<PathBuf> { sub.and_then(fallback_sub) };

    let mut entries = Vec::new();
    let mut push_if_some =
        |display_name: &'static str, aliases: &'static [&'static str], path: Option<PathBuf>| {
            if let Some(p) = path.filter(|p| p.is_dir()) {
                entries.push(KnownFolderEntry {
                    display_name,
                    aliases,
                    path: p,
                });
            }
        };

    #[cfg(windows)]
    {
        push_if_some(
            "Downloads",
            &["downloads", "descargas", "telechargements"],
            resolve(&FOLDERID_Downloads, Some("Downloads")),
        );
        push_if_some(
            "Desktop",
            &["desktop", "escritorio", "bureau"],
            resolve(&FOLDERID_Desktop, Some("Desktop")),
        );
        push_if_some(
            "Documents",
            &["documents", "documentos", "mis documentos"],
            resolve(&FOLDERID_Documents, Some("Documents")),
        );
        push_if_some(
            "Pictures",
            &["pictures", "imagenes", "fotos", "photos"],
            resolve(&FOLDERID_Pictures, Some("Pictures")),
        );
        push_if_some(
            "Music",
            &["music", "musica"],
            resolve(&FOLDERID_Music, Some("Music")),
        );
        push_if_some(
            "Videos",
            &["videos"],
            resolve(&FOLDERID_Videos, Some("Videos")),
        );
        push_if_some(
            "Home",
            &["home", "usuario", "perfil", "user"],
            resolve(&FOLDERID_Profile, None).or_else(|| profile_fallback.clone()),
        );
        push_if_some(
            "AppData",
            &["appdata", "%appdata%"],
            resolve(&FOLDERID_RoamingAppData, None),
        );
        push_if_some(
            "LocalAppData",
            &["localappdata", "%localappdata%"],
            resolve(&FOLDERID_LocalAppData, None),
        );
    }

    #[cfg(not(windows))]
    {
        push_if_some(
            "Downloads",
            &["downloads", "descargas", "telechargements"],
            resolve(Some("Downloads")),
        );
        push_if_some(
            "Desktop",
            &["desktop", "escritorio", "bureau"],
            resolve(Some("Desktop")),
        );
        push_if_some(
            "Documents",
            &["documents", "documentos", "mis documentos"],
            resolve(Some("Documents")),
        );
        push_if_some(
            "Pictures",
            &["pictures", "imagenes", "fotos", "photos"],
            resolve(Some("Pictures")),
        );
        push_if_some("Music", &["music", "musica"], resolve(Some("Music")));
        push_if_some("Videos", &["videos"], resolve(Some("Videos")));
        push_if_some(
            "Home",
            &["home", "usuario", "perfil", "user"],
            profile_fallback,
        );
    }

    entries
}

pub fn known_folders() -> &'static [KnownFolderEntry] {
    static CACHE: OnceLock<Vec<KnownFolderEntry>> = OnceLock::new();
    CACHE.get_or_init(build_known_folders)
}

pub fn match_known_folders_in(entries: &[KnownFolderEntry], query: &str) -> Vec<(i32, FileMatch)> {
    let needle = normalize_for_match(query);
    if needle.is_empty() {
        return Vec::new();
    }

    let mut matched = Vec::new();
    for entry in entries {
        let base_name = entry
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .unwrap_or(entry.display_name);
        let base_norm = normalize_for_match(base_name);

        let mut best_score: Option<i32> = None;
        for candidate in entry
            .aliases
            .iter()
            .copied()
            .chain(std::iter::once(base_norm.as_str()))
        {
            let cand_norm = normalize_for_match(candidate);
            let score = if cand_norm == needle {
                Some(100)
            } else if cand_norm.starts_with(&needle) {
                Some(75)
            } else if needle.chars().count() >= 2 && cand_norm.contains(&needle) {
                Some(45)
            } else {
                None
            };
            if let Some(s) = score {
                best_score = Some(best_score.map_or(s, |prev| prev.max(s)));
            }
        }

        if let Some(score) = best_score {
            matched.push((
                score,
                FileMatch {
                    name: base_name.to_string(),
                    path: entry.path.to_string_lossy().into_owned(),
                    is_dir: true,
                },
            ));
        }
    }

    matched.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.name.len().cmp(&b.1.name.len()))
            .then_with(|| a.1.name.cmp(&b.1.name))
    });
    matched
}

pub fn match_known_folders(query: &str) -> Vec<FileMatch> {
    match_known_folders_in(known_folders(), query)
        .into_iter()
        .map(|(_, fm)| fm)
        .collect()
}

pub fn user_search_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    for entry in known_folders() {
        if matches!(entry.display_name, "AppData" | "LocalAppData") {
            continue;
        }
        let key = entry.path.to_string_lossy().to_lowercase();
        if seen.insert(key) {
            roots.push(entry.path.clone());
        }
    }
    if roots.is_empty() {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let base = PathBuf::from(profile);
            for folder in [
                "Desktop",
                "Documents",
                "Downloads",
                "Pictures",
                "Music",
                "Videos",
            ] {
                let p = base.join(folder);
                if p.is_dir() && seen.insert(p.to_string_lossy().to_lowercase()) {
                    roots.push(p);
                }
            }
        }
    }
    roots
}

pub fn search_files_sync(query: &str, is_cancelled: impl Fn() -> bool) -> Vec<FileMatch> {
    let trimmed = query.trim();
    if trimmed.is_empty() || is_cancelled() {
        return Vec::new();
    }

    if let Some(es_path) = find_everything_cli() {
        if let Some(matches) = run_everything_cli(&es_path, trimmed, DEFAULT_MAX_RESULTS) {
            return matches;
        }
    }

    let roots = user_search_roots();
    search_native_in_roots(
        &roots,
        trimmed,
        DEFAULT_MAX_DEPTH,
        Duration::from_millis(DEFAULT_BUDGET_MS),
        DEFAULT_MAX_RESULTS,
        is_cancelled,
    )
}

fn run_command_with_timeout(cmd: &mut Command, timeout: Duration) -> Option<Vec<u8>> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout
            .take(EVERYTHING_CLI_MAX_STDOUT_BYTES)
            .read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    tracing::warn!(timeout_ms = timeout.as_millis() as u64, "es.exe timed out");
                    return None;
                }
                std::thread::sleep(EVERYTHING_CLI_POLL_INTERVAL);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };

    if !status.success() {
        return None;
    }
    reader.join().ok()
}

fn run_everything_cli(es_path: &Path, query: &str, max_results: usize) -> Option<Vec<FileMatch>> {
    let safe_query = sanitize_everything_query(query)?;
    let mut cmd = Command::new(es_path);
    cmd.args(["-n", &max_results.to_string(), &safe_query]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let raw_stdout = run_command_with_timeout(&mut cmd, EVERYTHING_CLI_TIMEOUT)?;
    let stdout = String::from_utf8_lossy(&raw_stdout);
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let path = Path::new(trimmed);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(trimmed)
            .to_string();
        let is_dir = path.is_dir();
        out.push(FileMatch {
            name,
            path: trimmed.to_string(),
            is_dir,
        });
        if out.len() >= max_results {
            break;
        }
    }
    Some(out)
}

const SKIP_DIR_NAMES: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "appdata",
    "$recycle.bin",
    ".cache",
    "venv",
    ".venv",
    "__pycache__",
];

pub fn search_native_in_roots(
    roots: &[PathBuf],
    query: &str,
    max_depth: usize,
    budget: Duration,
    max_results: usize,
    is_cancelled: impl Fn() -> bool,
) -> Vec<FileMatch> {
    let needle = normalize_for_match(query);
    if needle.is_empty() || max_results == 0 {
        return Vec::new();
    }

    let deadline = Instant::now() + budget;
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    let mut matches = Vec::new();
    let mut seen_paths = HashSet::new();

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let root_key = root.to_string_lossy().to_lowercase();
        if !seen_paths.insert(root_key.clone()) {
            continue;
        }
        if let Some(name_str) = root.file_name().and_then(|n| n.to_str()) {
            if normalize_for_match(name_str).contains(&needle) {
                matches.push(FileMatch {
                    name: name_str.to_string(),
                    path: root.to_string_lossy().into_owned(),
                    is_dir: true,
                });
            }
        }
        queue.push_back((root.clone(), 0));
    }

    let mut visited_entries: usize = 0;

    while let Some((dir, depth)) = queue.pop_front() {
        if matches.len() >= max_results || is_cancelled() || Instant::now() >= deadline {
            break;
        }
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            visited_entries += 1;
            if visited_entries.is_multiple_of(32)
                && (is_cancelled() || Instant::now() >= deadline)
            {
                break;
            }
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let is_dir = ft.is_dir();
            if is_dir {
                let lower_name = name_str.to_lowercase();
                if SKIP_DIR_NAMES.contains(&lower_name.as_str()) {
                    continue;
                }
            }
            if normalize_for_match(name_str).contains(&needle) {
                let path_str = path.to_string_lossy().into_owned();
                if seen_paths.insert(path_str.to_lowercase()) {
                    matches.push(FileMatch {
                        name: name_str.to_string(),
                        path: path_str,
                        is_dir,
                    });
                    if matches.len() >= max_results {
                        break;
                    }
                }
            }
            if is_dir && !ft.is_symlink() && depth + 1 < max_depth {
                queue.push_back((path, depth + 1));
            }
        }
    }

    matches.sort_by(|a, b| {
        let a_pref = normalize_for_match(&a.name).starts_with(&needle);
        let b_pref = normalize_for_match(&b.name).starts_with(&needle);
        b_pref
            .cmp(&a_pref)
            .then_with(|| b.is_dir.cmp(&a.is_dir))
            .then_with(|| a.name.len().cmp(&b.name.len()))
            .then_with(|| a.name.cmp(&b.name))
    });
    matches.truncate(max_results);
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_walk_respects_max_depth_and_max_results() {
        let root = std::env::temp_dir().join(format!(
            "miniglass_file_search_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("level1/level2/level3/level4/level5")).expect("dirs");

        fs::write(root.join("report_root.txt"), "a").expect("write");
        fs::write(root.join("level1/report_d1.txt"), "b").expect("write");
        fs::write(root.join("level1/level2/report_d2.txt"), "c").expect("write");
        fs::write(root.join("level1/level2/level3/report_d3.txt"), "d").expect("write");
        // Depth 5 should be skipped when max_depth = 4
        fs::write(
            root.join("level1/level2/level3/level4/report_too_deep.txt"),
            "e",
        )
        .expect("write");
        fs::create_dir_all(root.join("report_folder")).expect("dir");

        let found = search_native_in_roots(
            std::slice::from_ref(&root),
            "report",
            4,
            Duration::from_millis(500),
            12,
            || false,
        );

        let names: Vec<&str> = found.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"report_root.txt"));
        assert!(names.contains(&"report_d1.txt"));
        assert!(names.contains(&"report_d2.txt"));
        assert!(names.contains(&"report_d3.txt"));
        assert!(names.contains(&"report_folder"));
        assert!(!names.contains(&"report_too_deep.txt"));
        assert!(found.iter().any(|m| m.name == "report_folder" && m.is_dir));

        let capped = search_native_in_roots(
            std::slice::from_ref(&root),
            "report",
            4,
            Duration::from_millis(500),
            2,
            || false,
        );
        assert_eq!(capped.len(), 2);

        let cancelled = search_native_in_roots(
            std::slice::from_ref(&root),
            "report",
            4,
            Duration::from_millis(500),
            12,
            || true,
        );
        assert!(cancelled.is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn service_ignores_stale_query_ids_on_cancel() {
        let mut svc = FileSearchService::new();
        let id1 = svc.request_search("definitely_nonexistent_miniglass_file_xyz");
        assert!(id1 > 0);
        svc.cancel();
        assert!(svc.current_query().is_empty());
        assert!(svc.results().is_empty());
        assert!(svc.current_query_id() > id1);
    }

    #[test]
    fn known_folder_matching_supports_spanish_aliases_and_diacritics() {
        let entries = vec![
            KnownFolderEntry {
                display_name: "Downloads",
                aliases: &["downloads", "descargas", "telechargements"],
                path: PathBuf::from(r"C:\Users\Test\Downloads"),
            },
            KnownFolderEntry {
                display_name: "Pictures",
                aliases: &["pictures", "imagenes", "fotos"],
                path: PathBuf::from(r"C:\Users\Test\Pictures"),
            },
        ];

        let res_es = match_known_folders_in(&entries, "descargas");
        assert_eq!(res_es.len(), 1);
        assert_eq!(res_es[0].0, 100);
        assert_eq!(res_es[0].1.name, "Downloads");

        let res_diacritic = match_known_folders_in(&entries, "imágenes");
        assert_eq!(res_diacritic.len(), 1);
        assert_eq!(res_diacritic[0].1.name, "Pictures");

        let res_prefix = match_known_folders_in(&entries, "down");
        assert_eq!(res_prefix.len(), 1);
        assert_eq!(res_prefix[0].0, 75);
    }

    #[test]
    fn native_walk_matches_root_name_and_skips_noisy_dirs() {
        let root = std::env::temp_dir().join(format!(
            "miniglass_root_skip_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let target_root = root.join("DescargasPrueba");
        fs::create_dir_all(target_root.join(".git")).expect("git dir");
        fs::create_dir_all(target_root.join("node_modules")).expect("nm dir");
        fs::write(target_root.join(".git/descargas_secret.txt"), "x").expect("write");
        fs::write(target_root.join("node_modules/descargas_pkg.json"), "y").expect("write");

        let found = search_native_in_roots(
            std::slice::from_ref(&target_root),
            "descargas",
            4,
            Duration::from_millis(500),
            12,
            || false,
        );
        let names: Vec<&str> = found.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"DescargasPrueba"));
        assert!(!names.contains(&"descargas_secret.txt"));
        assert!(!names.contains(&"descargas_pkg.json"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn everything_query_sanitization_rejects_flag_injection() {
        assert_eq!(sanitize_everything_query(""), None);
        assert_eq!(sanitize_everything_query("   "), None);
        assert_eq!(sanitize_everything_query("-export-txt foo.txt"), None);
        assert_eq!(sanitize_everything_query("report -export-txt foo.txt"), None);
        assert_eq!(sanitize_everything_query("/flag"), None);
        assert_eq!(sanitize_everything_query("notes /save-settings"), None);
        assert_eq!(sanitize_everything_query("\"-export-txt\" foo"), None);
        assert_eq!(sanitize_everything_query("report\0.txt"), None);
        assert_eq!(sanitize_everything_query("report\n-flag"), None);
        assert_eq!(
            sanitize_everything_query("  quarterly   report.pdf  "),
            Some("quarterly report.pdf".to_string())
        );
        assert_eq!(
            sanitize_everything_query("my-file_2026.txt"),
            Some("my-file_2026.txt".to_string())
        );
    }
}
