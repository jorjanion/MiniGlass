use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use crate::config::MiniGlassConfig;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricLine {
    pub time_sec: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LyricsStatus {
    #[default]
    Idle,
    Loading,
    Available,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LyricsState {
    pub status: LyricsStatus,
    pub prev_line: Option<String>,
    pub active_line: Option<String>,
    pub next_line: Option<String>,
    pub is_synced: bool,
    pub lines: Vec<LyricLine>,
    pub plain_lines: Vec<String>,
    pub active_index: Option<usize>,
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

const MAX_LYRICS_RESPONSE_BYTES: u64 = 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 128;

#[derive(Default)]
struct LyricsStore {
    cache: HashMap<String, CachedLyrics>,
    in_flight: HashSet<String>,
}

impl LyricsStore {
    fn insert_cache(&mut self, key: String, entry: CachedLyrics) {
        if self.cache.len() >= MAX_CACHE_ENTRIES && !self.cache.contains_key(&key) {
            if let Some(evict_key) = self
                .cache
                .iter()
                .min_by_key(|(_, v)| v.fetched_epoch_secs)
                .map(|(k, _)| k.clone())
            {
                self.cache.remove(&evict_key);
            }
        }
        self.cache.insert(key, entry);
    }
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
                    guard.insert_cache(job.key, cached);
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
        let idx = active_lrc_index(&entry.synced, position_sec);
        let prev = idx
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| entry.synced.get(i))
            .map(|l| l.text.clone());
        let (active, next) = active_lrc_line(&entry.synced, position_sec);
        return LyricsState {
            status: LyricsStatus::Available,
            prev_line: prev,
            active_line: active.map(str::to_string),
            next_line: next.map(str::to_string),
            is_synced: true,
            lines: entry.synced.clone(),
            plain_lines: Vec::new(),
            active_index: idx,
        };
    }
    if !entry.plain.is_empty() {
        return LyricsState {
            status: LyricsStatus::Available,
            prev_line: None,
            active_line: entry.plain.first().cloned(),
            next_line: entry.plain.get(1).cloned(),
            is_synced: false,
            lines: Vec::new(),
            plain_lines: entry.plain.clone(),
            active_index: Some(0),
        };
    }
    LyricsState {
        status: LyricsStatus::NotFound,
        ..Default::default()
    }
}

const LYRIC_ANTICIPATION_SEC: f64 = 0.40;

pub fn active_lrc_index(lines: &[LyricLine], position_sec: f64) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    let pos = position_sec.max(0.0) + LYRIC_ANTICIPATION_SEC;
    let idx = lines.partition_point(|l| l.time_sec <= pos);
    idx.checked_sub(1)
}

pub fn active_lrc_line(lines: &[LyricLine], position_sec: f64) -> (Option<&str>, Option<&str>) {
    if lines.is_empty() {
        return (None, None);
    }
    let Some(cur_idx) = active_lrc_index(lines, position_sec) else {
        return (None, lines.first().map(|l| l.text.as_str()));
    };
    let cur = &lines[cur_idx];
    let next = lines.get(cur_idx + 1).map(|l| l.text.as_str());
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
        .user_agent(concat!(
            "MiniGlass/",
            env!("CARGO_PKG_VERSION"),
            " (https://github.com/jorjanion/MiniGlass)"
        ))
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
        let reader = resp.into_reader().take(MAX_LYRICS_RESPONSE_BYTES);
        if let Ok(parsed) = serde_json::from_reader::<_, LrcLibResponse>(reader) {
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
        let reader = resp.into_reader().take(MAX_LYRICS_RESPONSE_BYTES);
        if let Ok(list) = serde_json::from_reader::<_, Vec<LrcLibResponse>>(reader) {
            if let Some(first) = list
                .into_iter()
                .find(|r| r.synced_lyrics.is_some() || r.plain_lyrics.is_some())
            {
                return response_to_cached(first);
            }
        }
    }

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

    #[test]
    fn active_lrc_index_and_context_apply_anticipation_lead() {
        let cached = CachedLyrics {
            found: true,
            synced: vec![
                LyricLine {
                    time_sec: 10.0,
                    text: "Line A".into(),
                },
                LyricLine {
                    time_sec: 20.0,
                    text: "Line B".into(),
                },
                LyricLine {
                    time_sec: 30.0,
                    text: "Line C".into(),
                },
            ],
            plain: Vec::new(),
            fetched_epoch_secs: 0,
        };
        assert_eq!(active_lrc_index(&cached.synced, 19.65), Some(1));
        let st = resolve_state_from_cached(&cached, 19.65);
        assert_eq!(st.active_index, Some(1));
        assert_eq!(st.prev_line.as_deref(), Some("Line A"));
        assert_eq!(st.active_line.as_deref(), Some("Line B"));
        assert_eq!(st.next_line.as_deref(), Some("Line C"));
    }
}
