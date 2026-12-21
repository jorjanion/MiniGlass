use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MediaSnapshot {
    pub active: bool,
    pub is_playing: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub position_sec: f64,
    pub duration_sec: f64,
    #[serde(skip)]
    pub thumbnail_bytes: Option<Vec<u8>>,
    #[serde(skip)]
    pub captured_at: Option<Instant>,
}

impl PartialEq for MediaSnapshot {
    fn eq(&self, other: &Self) -> bool {
        self.active == other.active
            && self.is_playing == other.is_playing
            && self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.position_sec == other.position_sec
            && self.duration_sec == other.duration_sec
            && self.thumbnail_bytes == other.thumbnail_bytes
    }
}

impl MediaSnapshot {
    pub fn live_position_sec(&self) -> f64 {
        let extra = if self.is_playing {
            self.captured_at
                .map(|t| t.elapsed().as_secs_f64())
                .unwrap_or(0.0)
        } else {
            0.0
        };
        let raw = (self.position_sec + extra).max(0.0);
        if self.duration_sec > 0.5 {
            raw.min(self.duration_sec)
        } else {
            raw
        }
    }

    pub fn progress(&self) -> f32 {
        if self.duration_sec > 0.5 {
            (self.live_position_sec() / self.duration_sec).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    PlayPause,
    Next,
    Previous,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionCandidate {
    is_playing: bool,
    is_paused: bool,
    is_current: bool,
    has_metadata: bool,
}

fn candidate_priority(c: &SessionCandidate) -> i32 {
    let mut score = if c.is_playing && c.has_metadata {
        1000
    } else if c.is_playing {
        800
    } else if c.is_current && (c.is_paused || c.has_metadata) {
        500
    } else if c.is_paused && c.has_metadata {
        400
    } else if c.has_metadata {
        250
    } else if c.is_current {
        150
    } else {
        50
    };
    if c.is_playing && c.is_current {
        score += 100;
    }
    score
}

fn select_best_session_index(candidates: &[SessionCandidate]) -> Option<usize> {
    candidates
        .iter()
        .enumerate()
        .max_by(|(idx_a, a), (idx_b, b)| {
            candidate_priority(a)
                .cmp(&candidate_priority(b))
                .then_with(|| idx_b.cmp(idx_a))
        })
        .map(|(idx, _)| idx)
}

fn thumbnail_cache_key(app_id: &str, title: &str, artist: &str, album: &str) -> String {
    if title.trim().is_empty() && artist.trim().is_empty() && album.trim().is_empty() {
        return String::new();
    }
    format!(
        "{}\x1f{}\x1f{}\x1f{}",
        app_id.trim(),
        title.trim(),
        artist.trim(),
        album.trim()
    )
}

enum SmtcCmd {
    Refresh,
    Action(MediaAction),
    Seek(f64),
}

static START_INSTANT: LazyLock<Instant> = LazyLock::new(Instant::now);
static SMTC_REVISION: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    START_INSTANT.elapsed().as_millis() as u64
}

struct SmtcWorker {
    latest: Arc<Mutex<MediaSnapshot>>,
    want_thumbnail: Arc<AtomicBool>,
    last_poll_req_ms: Arc<AtomicU64>,
    last_refresh_tx_ms: AtomicU64,
    cmd_tx: mpsc::SyncSender<SmtcCmd>,
}

static SMTC_WORKER: LazyLock<SmtcWorker> = LazyLock::new(SmtcWorker::spawn);

impl SmtcWorker {
    fn spawn() -> Self {
        let latest = Arc::new(Mutex::new(MediaSnapshot::default()));
        let want_thumbnail = Arc::new(AtomicBool::new(true));
        let last_poll_req_ms = Arc::new(AtomicU64::new(now_ms()));
        let last_refresh_tx_ms = AtomicU64::new(0);
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<SmtcCmd>(16);

        let latest_bg = Arc::clone(&latest);
        let want_thumb_bg = Arc::clone(&want_thumbnail);
        let last_req_bg = Arc::clone(&last_poll_req_ms);

        let _ = std::thread::Builder::new()
            .name("miniglass-smtc".to_string())
            .spawn(move || {
                smtc_worker_loop(cmd_rx, latest_bg, want_thumb_bg, last_req_bg);
            });

        Self {
            latest,
            want_thumbnail,
            last_poll_req_ms,
            last_refresh_tx_ms,
            cmd_tx,
        }
    }
}

struct ExtractedSession {
    session: GlobalSystemMediaTransportControlsSession,
    candidate: SessionCandidate,
    app_id: String,
    title: String,
    artist: String,
    album: String,
    position_sec: f64,
    duration_sec: f64,
    thumb_ref: Option<IRandomAccessStreamReference>,
}

struct ThumbCache {
    key: String,
    bytes: Option<Vec<u8>>,
}

fn smtc_worker_loop(
    cmd_rx: mpsc::Receiver<SmtcCmd>,
    latest: Arc<Mutex<MediaSnapshot>>,
    want_thumbnail: Arc<AtomicBool>,
    last_poll_req_ms: Arc<AtomicU64>,
) {
    // Initialize Windows Runtime on this dedicated thread in the Multi-Threaded Apartment (MTA)
    // so WinRT IAsyncOperation::get() never blocks or deadlocks the GUI STA message pump.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };

    let mut cached_mgr: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
    let mut thumb_cache = ThumbCache {
        key: String::new(),
        bytes: None,
    };

    // Initial poll immediately on worker startup.
    poll_once(&mut cached_mgr, &latest, &want_thumbnail, &mut thumb_cache);

    loop {
        let timeout_ms = if latest.lock().is_playing { 850 } else { 2_000 };
        match cmd_rx.recv_timeout(Duration::from_millis(timeout_ms)) {
            Ok(first_cmd) => {
                let mut do_refresh = false;
                let mut actions = Vec::new();
                let mut pending_seek: Option<f64> = None;
                match first_cmd {
                    SmtcCmd::Refresh => do_refresh = true,
                    SmtcCmd::Action(a) => actions.push(a),
                    SmtcCmd::Seek(pos) => pending_seek = Some(pos),
                }
                while let Ok(cmd) = cmd_rx.try_recv() {
                    match cmd {
                        SmtcCmd::Refresh => do_refresh = true,
                        SmtcCmd::Action(a) => actions.push(a),
                        SmtcCmd::Seek(pos) => pending_seek = Some(pos),
                    }
                }

                for action in actions {
                    execute_media_action(&mut cached_mgr, action);
                    do_refresh = true;
                }
                if let Some(seek_sec) = pending_seek {
                    execute_media_seek(&mut cached_mgr, seek_sec);
                    do_refresh = true;
                }
                if do_refresh {
                    poll_once(&mut cached_mgr, &latest, &want_thumbnail, &mut thumb_cache);
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                let elapsed_since_req = now_ms().saturating_sub(last_poll_req_ms.load(Ordering::Relaxed));
                if elapsed_since_req <= 5_000 {
                    poll_once(&mut cached_mgr, &latest, &want_thumbnail, &mut thumb_cache);
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn ensure_manager(
    cached_mgr: &mut Option<GlobalSystemMediaTransportControlsSessionManager>,
) -> Option<GlobalSystemMediaTransportControlsSessionManager> {
    if let Some(mgr) = cached_mgr {
        return Some(mgr.clone());
    }
    let op = GlobalSystemMediaTransportControlsSessionManager::RequestAsync().ok()?;
    let mgr = op.get().ok()?;
    *cached_mgr = Some(mgr.clone());
    Some(mgr)
}

fn collect_sessions(
    cached_mgr: &mut Option<GlobalSystemMediaTransportControlsSessionManager>,
) -> Vec<ExtractedSession> {
    let Some(mgr) = ensure_manager(cached_mgr) else {
        return Vec::new();
    };

    let current_session = mgr.GetCurrentSession().ok();
    let mut raw_sessions: Vec<GlobalSystemMediaTransportControlsSession> = Vec::new();

    match mgr.GetSessions() {
        Ok(list) => {
            if let Ok(count) = list.Size() {
                for i in 0..count {
                    if let Ok(s) = list.GetAt(i) {
                        raw_sessions.push(s);
                    }
                }
            }
        }
        Err(_) => {
            // Reset manager on failure so next tick re-acquires a fresh SMTC manager.
            *cached_mgr = None;
            if let Some(cur) = current_session.clone() {
                raw_sessions.push(cur);
            } else {
                return Vec::new();
            }
        }
    }

    if raw_sessions.is_empty() {
        if let Some(cur) = current_session.clone() {
            raw_sessions.push(cur);
        }
    }

    let mut extracted = Vec::with_capacity(raw_sessions.len());
    for session in raw_sessions {
        let is_current = current_session
            .as_ref()
            .is_some_and(|cur| *cur == session);

        let mut is_playing = false;
        let mut is_paused = false;
        if let Ok(pb) = session.GetPlaybackInfo() {
            if let Ok(status) = pb.PlaybackStatus() {
                is_playing =
                    status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
                is_paused =
                    status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused;
            }
        }

        let mut position_sec = 0.0;
        let mut duration_sec = 0.0;
        if let Ok(tl) = session.GetTimelineProperties() {
            if let Ok(pos) = tl.Position() {
                position_sec = (pos.Duration as f64 / 10_000_000.0).max(0.0);
            }
            if let Ok(end) = tl.EndTime() {
                duration_sec = (end.Duration as f64 / 10_000_000.0).max(0.0);
            }
            if is_playing {
                if let Ok(last_updated) = tl.LastUpdatedTime() {
                    if last_updated.UniversalTime > 0 {
                        let ft: FILETIME = unsafe { GetSystemTimeAsFileTime() };
                        let now_100ns =
                            (((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)) as i64;
                        let delta =
                            (now_100ns - last_updated.UniversalTime) as f64 / 10_000_000.0;
                        if (0.0..=300.0).contains(&delta) {
                            position_sec += delta;
                            if duration_sec > 0.5 {
                                position_sec = position_sec.min(duration_sec);
                            }
                        }
                    }
                }
            }
        }

        let app_id = session
            .SourceAppUserModelId()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();

        let mut title = String::new();
        let mut artist = String::new();
        let mut album = String::new();
        let mut thumb_ref = None;
        if let Ok(op) = session.TryGetMediaPropertiesAsync() {
            if let Ok(props) = op.get() {
                title = props.Title().map(|s| s.to_string_lossy()).unwrap_or_default();
                artist = props.Artist().map(|s| s.to_string_lossy()).unwrap_or_default();
                album = props
                    .AlbumTitle()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default();
                thumb_ref = props.Thumbnail().ok();
            }
        }

        let has_metadata =
            !title.trim().is_empty() || !artist.trim().is_empty() || !album.trim().is_empty();

        extracted.push(ExtractedSession {
            session,
            candidate: SessionCandidate {
                is_playing,
                is_paused,
                is_current,
                has_metadata,
            },
            app_id,
            title,
            artist,
            album,
            position_sec,
            duration_sec,
            thumb_ref,
        });
    }

    extracted
}

fn snapshot_visually_changed(a: &MediaSnapshot, b: &MediaSnapshot) -> bool {
    if !a.active && !b.active {
        return false;
    }
    if a.active != b.active
        || a.is_playing != b.is_playing
        || a.title != b.title
        || a.artist != b.artist
        || a.album != b.album
        || (a.duration_sec - b.duration_sec).abs() >= 0.5
        || a.thumbnail_bytes != b.thumbnail_bytes
    {
        return true;
    }
    if b.is_playing {
        (a.position_sec.floor() as i64) != (b.position_sec.floor() as i64)
            || (a.position_sec - b.position_sec).abs() >= 1.5
    } else {
        (a.position_sec - b.position_sec).abs() >= 0.5
    }
}

fn publish_snapshot(latest: &Arc<Mutex<MediaSnapshot>>, next: MediaSnapshot) {
    let mut guard = latest.lock();
    if !guard.active && !next.active {
        return;
    }
    let visual_changed = snapshot_visually_changed(&guard, &next);
    *guard = next;
    if visual_changed {
        SMTC_REVISION.fetch_add(1, Ordering::Relaxed);
    }
}

fn poll_once(
    cached_mgr: &mut Option<GlobalSystemMediaTransportControlsSessionManager>,
    latest: &Arc<Mutex<MediaSnapshot>>,
    want_thumbnail: &Arc<AtomicBool>,
    thumb_cache: &mut ThumbCache,
) {
    let mut sessions = collect_sessions(cached_mgr);
    let candidates: Vec<SessionCandidate> = sessions.iter().map(|s| s.candidate.clone()).collect();
    let Some(best_idx) = select_best_session_index(&candidates) else {
        thumb_cache.key.clear();
        thumb_cache.bytes = None;
        publish_snapshot(latest, MediaSnapshot::default());
        return;
    };

    let chosen = sessions.swap_remove(best_idx);
    let include_thumb = want_thumbnail.load(Ordering::Relaxed);
    let key = thumbnail_cache_key(&chosen.app_id, &chosen.title, &chosen.artist, &chosen.album);

    let cached_or_none = if !include_thumb || key.is_empty() {
        if key.is_empty() {
            thumb_cache.key.clear();
            thumb_cache.bytes = None;
        }
        None
    } else if key == thumb_cache.key {
        thumb_cache.bytes.clone()
    } else {
        None
    };

    let mut snap = MediaSnapshot {
        active: true,
        is_playing: chosen.candidate.is_playing,
        title: chosen.title,
        artist: chosen.artist,
        album: chosen.album,
        position_sec: chosen.position_sec,
        duration_sec: chosen.duration_sec,
        thumbnail_bytes: cached_or_none,
        captured_at: Some(Instant::now()),
    };

    // Publish metadata immediately before potentially slow thumbnail stream IO.
    publish_snapshot(latest, snap.clone());

    if include_thumb && !key.is_empty() && key != thumb_cache.key {
        let fetched = chosen.thumb_ref.as_ref().and_then(read_stream_ref_bytes);
        thumb_cache.key = key;
        thumb_cache.bytes = fetched.clone();
        if fetched.is_some() {
            snap.thumbnail_bytes = fetched;
            publish_snapshot(latest, snap);
        }
    }
}

fn execute_media_action(
    cached_mgr: &mut Option<GlobalSystemMediaTransportControlsSessionManager>,
    action: MediaAction,
) {
    let sessions = collect_sessions(cached_mgr);
    let candidates: Vec<SessionCandidate> = sessions.iter().map(|s| s.candidate.clone()).collect();
    let handled = if let Some(idx) = select_best_session_index(&candidates) {
        let session = &sessions[idx].session;
        match action {
            MediaAction::PlayPause => session
                .TryTogglePlayPauseAsync()
                .and_then(|op| op.get())
                .unwrap_or(false),
            MediaAction::Next => session
                .TrySkipNextAsync()
                .and_then(|op| op.get())
                .unwrap_or(false),
            MediaAction::Previous => session
                .TrySkipPreviousAsync()
                .and_then(|op| op.get())
                .unwrap_or(false),
        }
    } else {
        false
    };

    if !handled {
        send_media_virtual_key(action);
    }

    // Give the media player a short beat to update SMTC playback state before immediate re-poll.
    std::thread::sleep(Duration::from_millis(120));
}

pub fn position_sec_to_ticks(position_sec: f64) -> i64 {
    if !position_sec.is_finite() {
        return 0;
    }
    (position_sec.max(0.0) * 10_000_000.0).round() as i64
}

pub fn clamp_seek_position(position_sec: f64, duration_sec: f64) -> Option<f64> {
    if !position_sec.is_finite() {
        return None;
    }
    let pos = position_sec.max(0.0);
    if duration_sec.is_finite() && duration_sec > 0.0 {
        Some(pos.min(duration_sec))
    } else {
        Some(pos)
    }
}

fn execute_media_seek(
    cached_mgr: &mut Option<GlobalSystemMediaTransportControlsSessionManager>,
    position_sec: f64,
) {
    let sessions = collect_sessions(cached_mgr);
    let candidates: Vec<SessionCandidate> = sessions.iter().map(|s| s.candidate.clone()).collect();
    if let Some(idx) = select_best_session_index(&candidates) {
        let session = &sessions[idx].session;
        let ticks = position_sec_to_ticks(position_sec);
        let _ = session
            .TryChangePlaybackPositionAsync(ticks)
            .and_then(|op| op.get());
        std::thread::sleep(Duration::from_millis(90));
    }
}

fn send_media_virtual_key(action: MediaAction) {
    let vk: VIRTUAL_KEY = match action {
        MediaAction::PlayPause => VK_MEDIA_PLAY_PAUSE,
        MediaAction::Next => VK_MEDIA_NEXT_TRACK,
        MediaAction::Previous => VK_MEDIA_PREV_TRACK,
    };

    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: KEYBD_EVENT_FLAGS(0),
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
    ];
    unsafe {
        let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn read_stream_ref_bytes(stream_ref: &IRandomAccessStreamReference) -> Option<Vec<u8>> {
    let stream = stream_ref.OpenReadAsync().ok()?.get().ok()?;
    let size = stream.Size().ok()? as u32;
    if size == 0 || size > 4 * 1024 * 1024 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    let loaded = reader.LoadAsync(size).ok()?.get().ok()?;
    let mut buf = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut buf).ok()?;
    Some(buf)
}

pub fn smtc_snapshot_revision() -> u64 {
    SMTC_WORKER
        .last_poll_req_ms
        .store(now_ms(), Ordering::Relaxed);
    SMTC_REVISION.load(Ordering::Relaxed)
}

pub fn query_smtc_snapshot(include_thumbnail: bool) -> MediaSnapshot {
    let worker = &*SMTC_WORKER;
    worker.want_thumbnail.store(include_thumbnail, Ordering::Relaxed);
    let t = now_ms();
    worker.last_poll_req_ms.store(t, Ordering::Relaxed);
    let last_tx = worker.last_refresh_tx_ms.load(Ordering::Relaxed);
    if t.saturating_sub(last_tx) >= 700 {
        worker.last_refresh_tx_ms.store(t, Ordering::Relaxed);
        let _ = worker.cmd_tx.try_send(SmtcCmd::Refresh);
    }
    worker.latest.lock().clone()
}

pub fn send_media_action(action: MediaAction) -> bool {
    let worker = &*SMTC_WORKER;
    if worker.cmd_tx.try_send(SmtcCmd::Action(action)).is_ok() {
        return true;
    }
    let _ = std::thread::Builder::new()
        .name("miniglass-smtc-key".to_string())
        .spawn(move || {
            send_media_virtual_key(action);
        });
    true
}

pub fn seek_media_position(position_sec: f64) -> bool {
    let worker = &*SMTC_WORKER;
    let clamped = {
        let mut snap = worker.latest.lock();
        if !snap.active {
            return false;
        }
        let Some(pos) = clamp_seek_position(position_sec, snap.duration_sec) else {
            return false;
        };
        snap.position_sec = pos;
        snap.captured_at = Some(Instant::now());
        pos
    };
    SMTC_REVISION.fetch_add(1, Ordering::Relaxed);
    worker.cmd_tx.try_send(SmtcCmd::Seek(clamped)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_best_session_prefers_playing_spotify_over_idle_current_browser() {
        let candidates = vec![
            SessionCandidate {
                is_playing: false,
                is_paused: true,
                is_current: true,
                has_metadata: true,
            },
            SessionCandidate {
                is_playing: true,
                is_paused: false,
                is_current: false,
                has_metadata: true,
            },
        ];
        assert_eq!(select_best_session_index(&candidates), Some(1));
    }

    #[test]
    fn select_best_session_prefers_current_when_both_playing() {
        let candidates = vec![
            SessionCandidate {
                is_playing: true,
                is_paused: false,
                is_current: false,
                has_metadata: true,
            },
            SessionCandidate {
                is_playing: true,
                is_paused: false,
                is_current: true,
                has_metadata: true,
            },
        ];
        assert_eq!(select_best_session_index(&candidates), Some(1));
    }

    #[test]
    fn select_best_session_falls_back_to_paused_with_metadata() {
        let candidates = vec![
            SessionCandidate {
                is_playing: false,
                is_paused: false,
                is_current: false,
                has_metadata: false,
            },
            SessionCandidate {
                is_playing: false,
                is_paused: true,
                is_current: false,
                has_metadata: true,
            },
        ];
        assert_eq!(select_best_session_index(&candidates), Some(1));
    }

    #[test]
    fn select_best_session_handles_empty_list() {
        assert_eq!(select_best_session_index(&[]), None);
    }

    #[test]
    fn thumbnail_cache_key_changes_when_track_changes() {
        let k1 = thumbnail_cache_key("Spotify.exe", "Track One", "Artist", "Album");
        let k2 = thumbnail_cache_key("Spotify.exe", "Track Two", "Artist", "Album");
        let empty = thumbnail_cache_key("Spotify.exe", " ", "", "");
        assert_ne!(k1, k2);
        assert!(!k1.is_empty());
        assert!(empty.is_empty());
    }

    #[test]
    fn live_position_extrapolates_when_playing_and_clamps_to_duration() {
        let paused = MediaSnapshot {
            active: true,
            is_playing: false,
            position_sec: 30.0,
            duration_sec: 120.0,
            captured_at: Some(Instant::now() - Duration::from_secs(5)),
            ..Default::default()
        };
        assert!((paused.live_position_sec() - 30.0).abs() < 1e-6);

        let playing = MediaSnapshot {
            active: true,
            is_playing: true,
            position_sec: 118.0,
            duration_sec: 120.0,
            captured_at: Some(Instant::now() - Duration::from_secs(5)),
            ..Default::default()
        };
        assert!((playing.live_position_sec() - 120.0).abs() < 1e-6);
        assert!((playing.progress() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn position_sec_to_ticks_and_clamping_work() {
        assert_eq!(position_sec_to_ticks(0.0), 0);
        assert_eq!(position_sec_to_ticks(-3.2), 0);
        assert_eq!(position_sec_to_ticks(1.5), 15_000_000);
        assert_eq!(position_sec_to_ticks(f64::NAN), 0);
        assert_eq!(clamp_seek_position(f64::NAN, 100.0), None);
        assert_eq!(clamp_seek_position(-5.0, 100.0), Some(0.0));
        assert_eq!(clamp_seek_position(145.0, 100.0), Some(100.0));
        assert_eq!(clamp_seek_position(42.5, 100.0), Some(42.5));
    }
}
