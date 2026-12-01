use serde::{Deserialize, Serialize};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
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
}

impl MediaSnapshot {
    pub fn progress(&self) -> f32 {
        if self.duration_sec > 0.5 {
            (self.position_sec / self.duration_sec).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

pub fn query_smtc_snapshot(include_thumbnail: bool) -> MediaSnapshot {
    let mut snap = MediaSnapshot::default();
    let Ok(mgr_op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() else {
        return snap;
    };
    let Ok(mgr) = mgr_op.get() else {
        return snap;
    };
    let Ok(session) = mgr.GetCurrentSession() else {
        return snap;
    };

    snap.active = true;
    if let Ok(pb) = session.GetPlaybackInfo() {
        if let Ok(status) = pb.PlaybackStatus() {
            snap.is_playing =
                status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
        }
    }
    if let Ok(tl) = session.GetTimelineProperties() {
        if let Ok(pos) = tl.Position() {
            snap.position_sec = pos.Duration as f64 / 10_000_000.0;
        }
        if let Ok(end) = tl.EndTime() {
            snap.duration_sec = end.Duration as f64 / 10_000_000.0;
        }
    }
    if let Ok(op) = session.TryGetMediaPropertiesAsync() {
        if let Ok(props) = op.get() {
            snap.title = props.Title().map(|s| s.to_string_lossy()).unwrap_or_default();
            snap.artist = props.Artist().map(|s| s.to_string_lossy()).unwrap_or_default();
            snap.album = props
                .AlbumTitle()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default();
            if include_thumbnail {
                if let Ok(thumb_ref) = props.Thumbnail() {
                    snap.thumbnail_bytes = read_stream_ref_bytes(&thumb_ref);
                }
            }
        }
    }
    snap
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    PlayPause,
    Next,
    Previous,
}

pub fn send_media_action(action: MediaAction) -> bool {
    let Ok(mgr_op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() else {
        return false;
    };
    let Ok(mgr) = mgr_op.get() else {
        return false;
    };
    let Ok(session) = mgr.GetCurrentSession() else {
        return false;
    };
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
}
