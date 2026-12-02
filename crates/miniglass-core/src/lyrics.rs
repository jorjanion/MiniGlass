use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use crate::config::MiniGlassConfig;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricLine {
    pub time_sec: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LyricsStatus {
    Idle,
    Loading,
    Available,
    NotFound,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LyricsState {
    pub status: LyricsStatus,
    pub active_line: Option<String>,
    pub next_line: Option<String>,
    pub is_synced: bool,
}

impl Default for LyricsState {
    fn default() -> Self {
        Self {
            status: LyricsStatus::Idle,
            active_line: None,
            next_line: None,
            is_synced: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedLyrics {
    found: bool,
    synced: Vec<LyricLine>,
    plain: Vec<String>,
    fetched_epoch_secs: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibResponse {
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
    instrumental: Option<bool>,
}

struct FetchJob {
    key: String,
    title: String,
    artist: String,
    album: String,
    duration_sec: f64,
}

#[derive(Default)]
struct LyricsStore {
    cache: HashMap<String, CachedLyrics>,
    in_flight: HashSet<String>,
}

#[derive(Clone)]
pub struct LyricsService {
    store: Arc<Mutex<LyricsStore>>,
    tx: mpsc::Sender<FetchJob>,
}

impl Default for LyricsService {
    fn default() -> Self {
        Self::new()
    }
}

impl LyricsService {
    pub fn new() -> Self {
        let store = Arc::new(Mutex::new(LyricsStore::default()));
        let (tx, rx) = mpsc::channel::<FetchJob>();
        let worker_store = store.clone();
        let _ = std::thread::Builder::new()
            .name("miniglass-lyrics".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    let cached = load_disk_cache(&job.key)
                        .filter(|c| c.found || !is_negative_cache_expired(c.fetched_epoch_secs))
                        .unwrap_or_else(|| {
                            let fetched = fetch_from_lrclib(
                                &job.title,
                                &job.artist,
                                &job.album,
                                job.duration_sec,
                            );
                            save_disk_cache(&job.key, &fetched);
                            fetched
                        });
                    let mut guard = worker_store.lock();
                    guard.in_flight.remove(&job.key);
                    guard.cache.insert(job.key, cached);
                }
            });

        Self { store, tx }
    }

    /// Non-blocking lyrics lookup. Returns current cached line or queues an async fetch.
    pub fn request_or_get(
        &self,
        title: &str,
        artist: &str,
        album: &str,
        duration_sec: f64,
        position_sec: f64,
    ) -> LyricsState {
        let clean_title = clean_track_query(title);
        let clean_artist = artist.trim();
        if clean_title.is_empty() {
            return LyricsState::default();
        }

        let key = track_cache_key(&clean_title, clean_artist);
        let mut guard = self.store.lock();
        if let Some(entry) = guard.cache.get(&key) {
            if !entry.found && is_negative_cache_expired(entry.fetched_epoch_secs) {
                guard.cache.remove(&key);
            } else {
                return resolve_state_from_cached(entry, position_sec);
            }
        }

        if let Some(disk) = load_disk_cache(&key) {
            if disk.found || !is_negative_cache_expired(disk.fetched_epoch_secs) {
                let state = resolve_state_from_cached(&disk, position_sec);
                guard.cache.insert(key, disk);
                return state;
            }
        }

        if guard.in_flight.insert(key.clone()) {
            let _ = self.tx.send(FetchJob {
                key,
                title: clean_title,
                artist: clean_artist.to_string(),
                album: album.trim().to_string(),
                duration_sec,
            });
        }

        LyricsState {
            status: LyricsStatus::Loading,
            ..Default::default()
        }
    }
}

fn resolve_state_from_cached(entry: &CachedLyrics, position_sec: f64) -> LyricsState {
    if !entry.found {
        return LyricsState {
            status: LyricsStatus::NotFound,
            ..Default::default()
        };
    }
    if !entry.synced.is_empty() {
        let (active, next) = active_lrc_line(&entry.synced, position_sec);
        return LyricsState {
            status: LyricsStatus::Available,
            active_line: active.map(str::to_string),
            next_line: next.map(str::to_string),
            is_synced: true,
        };
    }
    if !entry.plain.is_empty() {
        return LyricsState {
            status: LyricsStatus::Available,
            active_line: entry.plain.first().cloned(),
            next_line: entry.plain.get(1).cloned(),
            is_synced: false,
        };
    }
    LyricsState {
        status: LyricsStatus::NotFound,
        ..Default::default()
    }
}

pub fn active_lrc_line(lines: &[LyricLine], position_sec: f64) -> (Option<&str>, Option<&str>) {
    if lines.is_empty() {
        return (None, None);
    }
    let pos = position_sec.max(0.0) + 0.15;
    let idx = lines.partition_point(|l| l.time_sec <= pos);
    if idx == 0 {
        return (None, lines.first().map(|l| l.text.as_str()));
    }
    let cur = &lines[idx - 1];
    let next = lines.get(idx).map(|l| l.text.as_str());
    let cur_text = if cur.text.trim().is_empty() {
        None
    } else {
        Some(cur.text.as_str())
    };
    (cur_text, next)
}

pub fn parse_lrc(raw: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut rest = line.trim();
        if rest.is_empty() {
            continue;
        }
        let mut timestamps = Vec::new();
        while rest.starts_with('[') {
            if let Some(close_idx) = rest.find(']') {
                let tag = &rest[1..close_idx];
                if let Some(sec) = parse_lrc_timestamp(tag) {
                    timestamps.push(sec);
                    rest = rest[close_idx + 1..].trim_start();
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        if timestamps.is_empty() {
            continue;
        }
        let text = rest.trim().to_string();
        if text.is_empty() {
            continue;
        }
        for ts in timestamps {
            out.push(LyricLine {
                time_sec: ts,
                text: text.clone(),
            });
        }
    }
    out.sort_by(|a, b| {
        a.time_sec
            .partial_cmp(&b.time_sec)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

fn parse_lrc_timestamp(tag: &str) -> Option<f64> {
    let (mins_s, sec_s) = tag.split_once(':')?;
    if mins_s.is_empty() || !mins_s.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mins: f64 = mins_s.parse().ok()?;
    let secs: f64 = sec_s.parse().ok()?;
    if secs < 0.0 || secs >= 60.0 {
        return None;
    }
    Some(mins * 60.0 + secs)
}

fn clean_track_query(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    for marker in ["(Official", "[Official", "(Lyrics", "[Lyrics", "(Audio", "[Audio"] {
        if let Some(idx) = s.find(marker) {
            s.truncate(idx);
        }
    }
    s.trim().to_string()
}

fn track_cache_key(title: &str, artist: &str) -> String {
    let raw = format!(
        "{}::{}",
        artist.trim().to_ascii_lowercase(),
        title.trim().to_ascii_lowercase()
    );
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in raw.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn cache_file_path(key: &str) -> PathBuf {
    MiniGlassConfig::config_dir()
        .join("cache")
        .join("lyrics")
        .join(format!("{key}.json"))
}

fn load_disk_cache(key: &str) -> Option<CachedLyrics> {
    let path = cache_file_path(key);
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_disk_cache(key: &str, data: &CachedLyrics) {
    let path = cache_file_path(key);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(data) {
        let _ = fs::write(path, json);
    }
}

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn is_negative_cache_expired(epoch: u64) -> bool {
    now_epoch_secs().saturating_sub(epoch) > 3600
}

fn url_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn fetch_from_lrclib(title: &str, artist: &str, album: &str, duration_sec: f64) -> CachedLyrics {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(4))
        .user_agent("MiniGlass/0.1.0 (https://github.com/jorjanion/MiniGlass)")
        .build();

    let mut url = format!(
        "https://lrclib.net/api/get?track_name={}",
        url_encode_component(title)
    );
    if !artist.is_empty() {
        url.push_str("&artist_name=");
        url.push_str(&url_encode_component(artist));
    }
    if !album.is_empty() {
        url.push_str("&album_name=");
        url.push_str(&url_encode_component(album));
    }
    if duration_sec > 1.0 {
        url.push_str(&format!("&duration={}", duration_sec.round() as u64));
    }

    if let Ok(resp) = agent.get(&url).call() {
        if let Ok(parsed) = resp.into_json::<LrcLibResponse>() {
            return response_to_cached(parsed);
        }
    }

    let mut search_url = format!(
        "https://lrclib.net/api/search?track_name={}",
        url_encode_component(title)
    );
    if !artist.is_empty() {
        search_url.push_str("&artist_name=");
        search_url.push_str(&url_encode_component(artist));
    }
    if let Ok(resp) = agent.get(&search_url).call() {
        if let Ok(list) = resp.into_json::<Vec<LrcLibResponse>>() {
            if let Some(first) = list
                .into_iter()
                .find(|r| r.synced_lyrics.is_some() || r.plain_lyrics.is_some())
            {
                return response_to_cached(first);
            }
        }
    }

    let _ = Instant::now();
    CachedLyrics {
        found: false,
        synced: Vec::new(),
        plain: Vec::new(),
        fetched_epoch_secs: now_epoch_secs(),
    }
}

fn response_to_cached(resp: LrcLibResponse) -> CachedLyrics {
    if resp.instrumental.unwrap_or(false) {
        return CachedLyrics {
            found: true,
            synced: vec![LyricLine {
                time_sec: 0.0,
                text: "Instrumental".into(),
            }],
            plain: vec!["Instrumental".into()],
            fetched_epoch_secs: now_epoch_secs(),
        };
    }
    let synced = resp
        .synced_lyrics
        .as_deref()
        .map(parse_lrc)
        .unwrap_or_default();
    let plain: Vec<String> = resp
        .plain_lyrics
        .as_deref()
        .map(|s| {
            s.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let found = !synced.is_empty() || !plain.is_empty();
    CachedLyrics {
        found,
        synced,
        plain,
        fetched_epoch_secs: now_epoch_secs(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_lrc_parses_single_and_repeated_timestamps() {
        let raw = "\
[ar:Artist]
[00:12.50] First line
[00:25.00][01:10.25] Chorus line
[00:40.00]
";
        let lines = parse_lrc(raw);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text, "First line");
        assert!((lines[0].time_sec - 12.5).abs() < 1e-4);
        assert_eq!(lines[1].text, "Chorus line");
        assert!((lines[1].time_sec - 25.0).abs() < 1e-4);
        assert_eq!(lines[2].text, "Chorus line");
        assert!((lines[2].time_sec - 70.25).abs() < 1e-4);

        let (cur, next) = active_lrc_line(&lines, 25.0);
        assert_eq!(cur, Some("Chorus line"));
        assert_eq!(next, Some("Chorus line"));
    }

    #[test]
    fn clean_track_query_strips_youtube_suffixes() {
        assert_eq!(
            clean_track_query("Midnight City (Official Video)"),
            "Midnight City"
        );
        assert_eq!(clean_track_query("Starlight [Lyrics]"), "Starlight");
    }
}
