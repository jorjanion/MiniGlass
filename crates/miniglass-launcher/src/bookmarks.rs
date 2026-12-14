use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookmarkEntry {
    pub title: String,
    pub url: String,
    pub folder: String,
    pub browser: String,
}

pub fn parse_bookmark_query(query: &str) -> Option<&str> {
    let trimmed = query.trim();
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["bookmarks:", "bookmark:", "bmk:", "bm:", "b:"] {
        if lower.starts_with(prefix) {
            return Some(trimmed[prefix.len()..].trim());
        }
    }
    None
}

pub fn default_browser_bookmark_paths() -> Vec<(&'static str, PathBuf)> {
    let Ok(local_app_data) = std::env::var("LOCALAPPDATA") else {
        return Vec::new();
    };
    let base = PathBuf::from(local_app_data);
    vec![
        (
            "Chrome",
            base.join("Google")
                .join("Chrome")
                .join("User Data")
                .join("Default")
                .join("Bookmarks"),
        ),
        (
            "Edge",
            base.join("Microsoft")
                .join("Edge")
                .join("User Data")
                .join("Default")
                .join("Bookmarks"),
        ),
    ]
}

fn is_safe_bookmark_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn collect_bookmark_nodes(
    node: &Value,
    browser: &str,
    folder_path: &str,
    out: &mut Vec<BookmarkEntry>,
) {
    let Some(obj) = node.as_object() else {
        return;
    };
    let node_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");

    if node_type == "url" {
        if let Some(url) = obj.get("url").and_then(Value::as_str).map(str::trim) {
            if is_safe_bookmark_url(url) {
                let title = if name.is_empty() { url } else { name };
                out.push(BookmarkEntry {
                    title: title.to_string(),
                    url: url.to_string(),
                    folder: folder_path.to_string(),
                    browser: browser.to_string(),
                });
            }
        }
        return;
    }

    if let Some(children) = obj.get("children").and_then(Value::as_array) {
        let next_folder = if name.is_empty() {
            folder_path.to_string()
        } else if folder_path.is_empty() {
            name.to_string()
        } else {
            format!("{folder_path} / {name}")
        };
        for child in children {
            collect_bookmark_nodes(child, browser, &next_folder, out);
        }
    }
}

pub fn parse_chromium_bookmarks_json(raw: &str, browser: &str) -> Vec<BookmarkEntry> {
    let Ok(root_val) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(roots) = root_val.get("roots").and_then(Value::as_object) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for key in ["bookmark_bar", "other", "synced"] {
        if let Some(branch) = roots.get(key) {
            collect_bookmark_nodes(branch, browser, "", &mut entries);
        }
    }
    for (key, branch) in roots {
        if matches!(key.as_str(), "bookmark_bar" | "other" | "synced") {
            continue;
        }
        collect_bookmark_nodes(branch, browser, "", &mut entries);
    }
    entries
}

pub fn load_bookmarks_from_file(path: &Path, browser: &str) -> Vec<BookmarkEntry> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_chromium_bookmarks_json(&raw, browser)
}

pub fn load_bookmarks_from_paths(paths: &[(&str, PathBuf)]) -> Vec<BookmarkEntry> {
    let mut entries = Vec::new();
    let mut seen_urls = HashSet::new();
    for (browser, path) in paths {
        for item in load_bookmarks_from_file(path, browser) {
            let key = item.url.to_ascii_lowercase();
            if seen_urls.insert(key) {
                entries.push(item);
            }
        }
    }
    entries
}

fn score_bookmark(needle: &str, entry: &BookmarkEntry) -> Option<i32> {
    let title_low = entry.title.to_lowercase();
    let url_low = entry.url.to_lowercase();
    let folder_low = entry.folder.to_lowercase();
    let browser_low = entry.browser.to_lowercase();

    let mut best: Option<i32> = None;

    if title_low == needle {
        best = Some(260);
    } else if title_low.starts_with(needle) {
        best = Some(210);
    } else if title_low.contains(needle) {
        best = Some(160);
    }

    if url_low.contains(needle) {
        best = Some(best.map_or(130, |cur| cur.max(130)));
    }
    if folder_low.contains(needle) {
        best = Some(best.map_or(100, |cur| cur.max(100)));
    }
    if browser_low == needle || browser_low.starts_with(needle) {
        best = Some(best.map_or(90, |cur| cur.max(90)));
    }

    best
}

pub fn search_bookmarks_slice(
    entries: &[BookmarkEntry],
    filter: &str,
    limit: usize,
) -> Vec<BookmarkEntry> {
    if limit == 0 {
        return Vec::new();
    }
    let needle = filter.trim().to_lowercase();
    if needle.is_empty() {
        return entries.iter().take(limit).cloned().collect();
    }

    let mut scored: Vec<(i32, usize, &BookmarkEntry)> = entries
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| score_bookmark(&needle, entry).map(|sc| (sc, idx, entry)))
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, e)| e.clone())
        .collect()
}

pub struct BookmarkCache {
    entries: Vec<BookmarkEntry>,
    loaded_at: Option<Instant>,
    ttl: Duration,
    custom_paths: Option<Vec<(&'static str, PathBuf)>>,
}

impl Default for BookmarkCache {
    fn default() -> Self {
        Self::new()
    }
}

impl BookmarkCache {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            loaded_at: None,
            ttl: DEFAULT_CACHE_TTL,
            custom_paths: None,
        }
    }

    pub fn with_paths(paths: Vec<(&'static str, PathBuf)>, ttl: Duration) -> Self {
        Self {
            entries: Vec::new(),
            loaded_at: None,
            ttl,
            custom_paths: Some(paths),
        }
    }

    pub fn refresh_if_stale(&mut self) {
        let is_stale = self
            .loaded_at
            .is_none_or(|ts| ts.elapsed() >= self.ttl);
        if !is_stale {
            return;
        }
        let paths = self
            .custom_paths
            .clone()
            .unwrap_or_else(default_browser_bookmark_paths);
        self.entries = load_bookmarks_from_paths(&paths);
        self.loaded_at = Some(Instant::now());
    }

    pub fn invalidate(&mut self) {
        self.loaded_at = None;
    }

    pub fn cached_entries(&self) -> &[BookmarkEntry] {
        &self.entries
    }

    pub fn search(&mut self, filter: &str, limit: usize) -> Vec<BookmarkEntry> {
        self.refresh_if_stale();
        search_bookmarks_slice(&self.entries, filter, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_CHROME_JSON: &str = r#"{
        "checksum": "abc",
        "roots": {
            "bookmark_bar": {
                "name": "Bookmarks Bar",
                "type": "folder",
                "children": [
                    {
                        "name": "GitHub",
                        "type": "url",
                        "url": "https://github.com/jorjanion/MiniGlass"
                    },
                    {
                        "name": "Unsafe JS",
                        "type": "url",
                        "url": "javascript:alert(1)"
                    },
                    {
                        "name": "Dev",
                        "type": "folder",
                        "children": [
                            {
                                "name": "Rust Docs",
                                "type": "url",
                                "url": "https://doc.rust-lang.org/"
                            }
                        ]
                    }
                ]
            },
            "other": {
                "name": "Other Bookmarks",
                "type": "folder",
                "children": [
                    {
                        "name": "Crates.io",
                        "type": "url",
                        "url": "https://crates.io/"
                    }
                ]
            }
        },
        "version": 1
    }"#;

    const SAMPLE_EDGE_JSON: &str = r#"{
        "roots": {
            "bookmark_bar": {
                "name": "Favorites Bar",
                "type": "folder",
                "children": [
                    {
                        "name": "GitHub Duplicate",
                        "type": "url",
                        "url": "https://github.com/jorjanion/MiniGlass"
                    },
                    {
                        "name": "Microsoft Learn",
                        "type": "url",
                        "url": "https://learn.microsoft.com/"
                    }
                ]
            }
        }
    }"#;

    #[test]
    fn parse_bookmark_query_recognizes_prefixes() {
        assert_eq!(parse_bookmark_query("b: github"), Some("github"));
        assert_eq!(parse_bookmark_query("B:   rust "), Some("rust"));
        assert_eq!(parse_bookmark_query("bm: docs"), Some("docs"));
        assert_eq!(parse_bookmark_query("bmk: crates"), Some("crates"));
        assert_eq!(parse_bookmark_query("bookmark: test"), Some("test"));
        assert_eq!(parse_bookmark_query("b:"), Some(""));
        assert_eq!(parse_bookmark_query("browser"), None);
    }

    #[test]
    fn parse_chromium_json_handles_nested_folders_and_filters_unsafe_urls() {
        let entries = parse_chromium_bookmarks_json(SAMPLE_CHROME_JSON, "Chrome");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].title, "GitHub");
        assert_eq!(entries[0].folder, "Bookmarks Bar");
        assert_eq!(entries[1].title, "Rust Docs");
        assert_eq!(entries[1].folder, "Bookmarks Bar / Dev");
        assert_eq!(entries[2].title, "Crates.io");
        assert_eq!(entries[2].folder, "Other Bookmarks");

        // Malformed JSON returns empty without panicking
        assert!(parse_chromium_bookmarks_json("{not valid json", "Chrome").is_empty());
    }

    #[test]
    fn bookmark_cache_loads_deduplicates_and_ranks_search() {
        let dir = std::env::temp_dir().join(format!(
            "miniglass_bookmarks_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");

        let chrome_path = dir.join("chrome_bookmarks");
        let edge_path = dir.join("edge_bookmarks");
        fs::write(&chrome_path, SAMPLE_CHROME_JSON).expect("write chrome sample");
        fs::write(&edge_path, SAMPLE_EDGE_JSON).expect("write edge sample");

        let mut cache = BookmarkCache::with_paths(
            vec![("Chrome", chrome_path), ("Edge", edge_path)],
            Duration::from_secs(60),
        );

        let all = cache.search("", 10);
        // 3 from Chrome + 1 non-duplicate from Edge
        assert_eq!(all.len(), 4);

        let gh = cache.search("github", 5);
        assert_eq!(gh.len(), 1);
        assert_eq!(gh[0].title, "GitHub");
        assert_eq!(gh[0].browser, "Chrome");

        let ms = cache.search("learn.microsoft", 5);
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].title, "Microsoft Learn");
        assert_eq!(ms[0].browser, "Edge");

        let dev = cache.search("dev", 5);
        assert_eq!(dev.len(), 1);
        assert_eq!(dev[0].title, "Rust Docs");

        let _ = fs::remove_dir_all(&dir);
    }
}
