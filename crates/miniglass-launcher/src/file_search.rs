use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub const DEFAULT_MAX_DEPTH: usize = 4;
pub const DEFAULT_BUDGET_MS: u64 = 200;
pub const DEFAULT_MAX_RESULTS: usize = 12;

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
    let default_paths = [
        PathBuf::from(r"C:\Program Files\Everything\es.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Everything\es.exe"),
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

pub fn user_search_roots() -> Vec<PathBuf> {
    let Some(profile) = std::env::var_os("USERPROFILE") else {
        return Vec::new();
    };
    let base = PathBuf::from(profile);
    [
        "Desktop",
        "Documents",
        "Downloads",
        "Pictures",
        "Music",
        "Videos",
    ]
    .into_iter()
    .map(|folder| base.join(folder))
    .filter(|p| p.is_dir())
    .collect()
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

fn run_everything_cli(es_path: &Path, query: &str, max_results: usize) -> Option<Vec<FileMatch>> {
    let mut cmd = Command::new(es_path);
    cmd.args(["-n", &max_results.to_string(), query]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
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

pub fn search_native_in_roots(
    roots: &[PathBuf],
    query: &str,
    max_depth: usize,
    budget: Duration,
    max_results: usize,
    is_cancelled: impl Fn() -> bool,
) -> Vec<FileMatch> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() || max_results == 0 {
        return Vec::new();
    }

    let deadline = Instant::now() + budget;
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    for root in roots {
        if root.is_dir() {
            queue.push_back((root.clone(), 0));
        }
    }

    let mut matches = Vec::new();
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
            if name_str.to_lowercase().contains(&needle) {
                matches.push(FileMatch {
                    name: name_str.to_string(),
                    path: path.to_string_lossy().into_owned(),
                    is_dir,
                });
                if matches.len() >= max_results {
                    break;
                }
            }
            if is_dir && !ft.is_symlink() && depth + 1 < max_depth {
                queue.push_back((path, depth + 1));
            }
        }
    }

    matches.sort_by(|a, b| {
        let a_pref = a.name.to_lowercase().starts_with(&needle);
        let b_pref = b.name.to_lowercase().starts_with(&needle);
        b_pref
            .cmp(&a_pref)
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
}
