use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{GUID, HSTRING, PROPVARIANT};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11ShaderResourceView, ID3D11Texture2D, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_WRITE,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE_DISCARD, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DYNAMIC,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSample, IMFSourceReader, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromURL, MFMediaType_Video, MFShutdown, MFStartup, MFVideoFormat_RGB32,
    MFSTARTUP_NOSOCKET, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_STREAMTICK,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

use miniglass_render::RenderDevice;

const MAX_VIDEO_FPS: f64 = 30.0;
const MIN_FRAME_INTERVAL: Duration = Duration::from_millis(33);
const MAX_FRAME_INTERVAL: Duration = Duration::from_millis(125);
const MAX_VIDEO_DIM: u32 = 4096;

/// Returns `true` when `path` is a UNC or device namespace path (which must not be passed to
/// Media Foundation or probed on the filesystem to avoid leaking NTLM credentials).
fn is_unc_path(path: &Path) -> bool {
    if let Some(std::path::Component::Prefix(prefix)) = path.components().next() {
        match prefix.kind() {
            std::path::Prefix::UNC(..)
            | std::path::Prefix::VerbatimUNC(..)
            | std::path::Prefix::DeviceNS(..) => return true,
            std::path::Prefix::VerbatimDisk(_) => return false,
            _ => {}
        }
    }
    let raw = path.to_string_lossy();
    raw.starts_with(r"\\") || raw.starts_with("//")
}

/// Returns `true` when `path` points to an existing local file with a supported video extension.
pub fn is_supported_video_path(path: &Path) -> bool {
    if is_unc_path(path) || !path.is_file() {
        return false;
    }
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp4" | "webm" | "mkv" | "mov" | "wmv" | "m4v"
    )
}

/// Converts a Media Foundation RGB32 frame buffer (BGRX, possibly with row padding or negative
/// bottom-up stride) into tightly packed opaque BGRA pixels.
pub fn copy_rgb32_to_bgra(
    src: &[u8],
    width: u32,
    height: u32,
    stride: i32,
    dst: &mut Vec<u8>,
) -> bool {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return false;
    }
    let row_bytes = w.saturating_mul(4);
    let abs_stride = stride.unsigned_abs() as usize;
    if abs_stride < row_bytes {
        return false;
    }
    let min_src = abs_stride.saturating_mul(h.saturating_sub(1)).saturating_add(row_bytes);
    if src.len() < min_src {
        return false;
    }

    dst.resize(row_bytes.saturating_mul(h), 0);
    let bottom_up = stride < 0;

    for y in 0..h {
        let src_row_idx = if bottom_up { h - 1 - y } else { y };
        let src_start = src_row_idx * abs_stride;
        let dst_start = y * row_bytes;
        let src_row = &src[src_start..src_start + row_bytes];
        let dst_row = &mut dst[dst_start..dst_start + row_bytes];
        dst_row.copy_from_slice(src_row);
        // Media Foundation RGB32 frequently leaves the X/alpha channel as 0; force opaque alpha.
        for px in dst_row.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }
    true
}

/// Reusable dynamic D3D11 BGRA texture + SRV for zero-reallocation video frame uploads.
pub struct ReusableVideoTexture {
    texture: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    width: u32,
    height: u32,
}

impl ReusableVideoTexture {
    pub fn new(device: &RenderDevice, width: u32, height: u32) -> Result<Self> {
        let w = width.clamp(1, MAX_VIDEO_DIM);
        let h = height.clamp(1, MAX_VIDEO_DIM);
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            MiscFlags: 0,
        };
        unsafe {
            let mut tex = None;
            device
                .d3d_device
                .CreateTexture2D(&desc, None, Some(&mut tex))
                .context("CreateTexture2D for video wallpaper failed")?;
            let texture = tex.context("CreateTexture2D returned null texture")?;
            let mut srv = None;
            device
                .d3d_device
                .CreateShaderResourceView(&texture, None, Some(&mut srv))
                .context("CreateShaderResourceView for video wallpaper failed")?;
            Ok(Self {
                texture,
                srv: srv.context("CreateShaderResourceView returned null SRV")?,
                width: w,
                height: h,
            })
        }
    }

    pub fn update_bgra(
        &mut self,
        device: &RenderDevice,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) -> Result<()> {
        if width == 0 || height == 0 || width > MAX_VIDEO_DIM || height > MAX_VIDEO_DIM {
            return Err(anyhow!(
                "invalid video BGRA buffer dimensions {}x{} (max {})",
                width,
                height,
                MAX_VIDEO_DIM
            ));
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| anyhow!("video BGRA buffer size overflow"))?;
        if bgra.len() < expected {
            return Err(anyhow!(
                "undersized video BGRA buffer: got {} bytes, need {}",
                bgra.len(),
                expected
            ));
        }
        if self.width != width || self.height != height {
            *self = Self::new(device, width, height)?;
        }

        let row_bytes = (self.width as usize) * 4;
        let _guard = device.lock.lock();
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if let Err(err) = device.d3d_context.Map(
                &self.texture,
                0,
                D3D11_MAP_WRITE_DISCARD,
                0,
                Some(&mut mapped),
            ) {
                if miniglass_render::is_device_lost_hresult(err.code().0) {
                    device.note_device_lost();
                }
                return Err(err).context("Map dynamic video texture failed");
            }

            let dst_pitch = mapped.RowPitch as usize;
            let dst_base = mapped.pData as *mut u8;
            if dst_pitch >= row_bytes && !dst_base.is_null() {
                for y in 0..(self.height as usize) {
                    let src_ptr = bgra.as_ptr().add(y * row_bytes);
                    let dst_ptr = dst_base.add(y * dst_pitch);
                    std::ptr::copy_nonoverlapping(src_ptr, dst_ptr, row_bytes);
                }
            }
            device.d3d_context.Unmap(&self.texture, 0);
        }
        Ok(())
    }

    pub fn srv(&self) -> &ID3D11ShaderResourceView {
        &self.srv
    }

    pub fn aspect(&self) -> f32 {
        self.width as f32 / self.height.max(1) as f32
    }
}

struct DecodedVideoFrame {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

struct VideoSharedState {
    paused: bool,
    stop: bool,
    exited: bool,
    failed: bool,
    error_message: Option<String>,
    frame_seq: u64,
    latest_frame: Option<DecodedVideoFrame>,
    spare_buf: Vec<u8>,
}

struct VideoSync {
    state: Mutex<VideoSharedState>,
    cond: Condvar,
}

pub struct VideoWallpaperPlayer {
    path: PathBuf,
    sync: Arc<VideoSync>,
    worker: Option<JoinHandle<()>>,
    gpu_tex: Option<ReusableVideoTexture>,
    uploaded_seq: u64,
}

impl VideoWallpaperPlayer {
    /// Starts a looping Media Foundation background video decoder for `path`.
    /// Never fails fatally if the file or codec is unavailable; callers can inspect `is_failed()`.
    pub fn open(path: PathBuf) -> Self {
        let sync = Arc::new(VideoSync {
            state: Mutex::new(VideoSharedState {
                paused: false,
                stop: false,
                exited: false,
                failed: false,
                error_message: None,
                frame_seq: 0,
                latest_frame: None,
                spare_buf: Vec::new(),
            }),
            cond: Condvar::new(),
        });

        if !is_supported_video_path(&path) {
            let mut guard = sync.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.failed = true;
            guard.error_message = Some(format!(
                "unsupported or missing video wallpaper '{}'",
                path.display()
            ));
            drop(guard);
            return Self {
                path,
                sync,
                worker: None,
                gpu_tex: None,
                uploaded_seq: 0,
            };
        }

        let thread_sync = sync.clone();
        let thread_path = path.clone();
        let worker = std::thread::Builder::new()
            .name("miniglass-video-wallpaper".to_string())
            .spawn(move || {
                video_decoder_thread(thread_path, thread_sync);
            })
            .ok();

        if worker.is_none() {
            let mut guard = sync.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.failed = true;
            guard.error_message = Some("failed to spawn video decoder thread".into());
        }

        Self {
            path,
            sync,
            worker,
            gpu_tex: None,
            uploaded_seq: 0,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_failed(&self) -> bool {
        self.sync
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .failed
    }

    pub fn error_message(&self) -> Option<String> {
        self.sync
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .error_message
            .clone()
    }

    pub fn set_paused(&self, paused: bool) {
        let mut guard = self.sync.state.lock().unwrap_or_else(|e| e.into_inner());
        if guard.paused != paused {
            guard.paused = paused;
            self.sync.cond.notify_all();
        }
    }

    pub fn reset_gpu_resources(&mut self) {
        self.gpu_tex = None;
        self.uploaded_seq = 0;
    }

    /// Uploads the newest decoded BGRA frame into the reusable D3D11 texture when available.
    /// Returns `Ok(true)` if a fresh frame was uploaded to the GPU.
    pub fn poll_upload(&mut self, device: &RenderDevice) -> Result<bool> {
        let next_frame = {
            let mut guard = self.sync.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.frame_seq == self.uploaded_seq {
                None
            } else {
                let seq = guard.frame_seq;
                guard.latest_frame.take().map(|f| (seq, f))
            }
        };

        let Some((seq, frame)) = next_frame else {
            return Ok(false);
        };

        let upload_res = if let Some(tex) = &mut self.gpu_tex {
            tex.update_bgra(device, frame.width, frame.height, &frame.bgra)
        } else {
            ReusableVideoTexture::new(device, frame.width, frame.height).and_then(|mut tex| {
                tex.update_bgra(device, frame.width, frame.height, &frame.bgra)?;
                self.gpu_tex = Some(tex);
                Ok(())
            })
        };

        // Return the backing buffer to the decoder thread for zero-allocation double buffering.
        {
            let mut guard = self.sync.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.spare_buf.capacity() < frame.bgra.capacity() {
                guard.spare_buf = frame.bgra;
            }
        }

        upload_res?;
        self.uploaded_seq = seq;
        Ok(true)
    }

    pub fn current_srv(&self) -> Option<(ID3D11ShaderResourceView, f32)> {
        self.gpu_tex
            .as_ref()
            .map(|t| (t.srv().clone(), t.aspect()))
    }
}

impl Drop for VideoWallpaperPlayer {
    fn drop(&mut self) {
        let Some(handle) = self.worker.take() else {
            return;
        };

        const DROP_JOIN_TIMEOUT: Duration = Duration::from_millis(250);
        let exited = {
            let mut guard = self.sync.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.stop = true;
            guard.paused = false;
            self.sync.cond.notify_all();
            let deadline = Instant::now() + DROP_JOIN_TIMEOUT;
            while !guard.exited {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                let (next_guard, wait_res) = self
                    .sync
                    .cond
                    .wait_timeout(guard, remaining)
                    .unwrap_or_else(|e| e.into_inner());
                guard = next_guard;
                if wait_res.timed_out() {
                    break;
                }
            }
            guard.exited
        };

        if exited {
            let _ = handle.join();
        } else {
            tracing::warn!(
                "video wallpaper decoder thread for '{}' did not exit within {:?}; detaching",
                self.path.display(),
                DROP_JOIN_TIMEOUT
            );
        }
    }
}

struct MfSessionGuard {
    com_inited: bool,
    mf_started: bool,
}

impl MfSessionGuard {
    fn start() -> Result<Self> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            let com_inited = hr.is_ok();
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).context("MFStartup failed")?;
            Ok(Self {
                com_inited,
                mf_started: true,
            })
        }
    }
}

impl Drop for MfSessionGuard {
    fn drop(&mut self) {
        unsafe {
            if self.mf_started {
                let _ = MFShutdown();
            }
            if self.com_inited {
                CoUninitialize();
            }
        }
    }
}

struct VideoStreamFormat {
    width: u32,
    height: u32,
    stride: i32,
    frame_interval: Duration,
}

fn read_video_format(reader: &IMFSourceReader) -> Result<VideoStreamFormat> {
    unsafe {
        let mt = reader
            .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
            .context("GetCurrentMediaType failed")?;
        let packed_size = mt
            .GetUINT64(&MF_MT_FRAME_SIZE)
            .context("MF_MT_FRAME_SIZE missing")?;
        let width = ((packed_size >> 32) & 0xFFFF_FFFF) as u32;
        let height = (packed_size & 0xFFFF_FFFF) as u32;
        if width == 0 || height == 0 || width > MAX_VIDEO_DIM || height > MAX_VIDEO_DIM {
            return Err(anyhow!(
                "unsupported video dimensions {}x{}",
                width,
                height
            ));
        }

        let stride = mt
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map(|v| v as i32)
            .unwrap_or_else(|_| (width * 4) as i32);

        let frame_interval = mt
            .GetUINT64(&MF_MT_FRAME_RATE)
            .ok()
            .and_then(|packed_fps| {
                let num = ((packed_fps >> 32) & 0xFFFF_FFFF) as f64;
                let den = (packed_fps & 0xFFFF_FFFF) as f64;
                if num > 0.0 && den > 0.0 {
                    let fps = (num / den).clamp(5.0, MAX_VIDEO_FPS);
                    Some(Duration::from_secs_f64(1.0 / fps))
                } else {
                    None
                }
            })
            .unwrap_or(MIN_FRAME_INTERVAL)
            .clamp(MIN_FRAME_INTERVAL, MAX_FRAME_INTERVAL);

        Ok(VideoStreamFormat {
            width,
            height,
            stride,
            frame_interval,
        })
    }
}

fn create_video_source_reader(path: &Path) -> Result<(IMFSourceReader, VideoStreamFormat)> {
    if is_unc_path(path) {
        return Err(anyhow!(
            "refusing to open UNC or device video path '{}'",
            path.display()
        ));
    }
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1).context("MFCreateAttributes failed")?;
        let attrs = attrs.context("MFCreateAttributes returned null")?;
        attrs
            .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
            .context("enable MF video processing failed")?;

        let url = HSTRING::from(path.as_os_str());
        let reader = MFCreateSourceReaderFromURL(&url, &attrs)
            .with_context(|| format!("MFCreateSourceReaderFromURL failed for '{}'", path.display()))?;

        // Configure Media Foundation to output 32-bit RGB32 (BGRA layout) frames.
        let out_type: IMFMediaType = MFCreateMediaType().context("MFCreateMediaType failed")?;
        out_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .context("SetGUID MF_MT_MAJOR_TYPE failed")?;
        out_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .context("SetGUID MF_MT_SUBTYPE failed")?;

        reader
            .SetCurrentMediaType(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                None,
                &out_type,
            )
            .context("SetCurrentMediaType RGB32 failed (missing codec?)")?;

        let fmt = read_video_format(&reader)?;
        Ok((reader, fmt))
    }
}

fn extract_sample_bgra(
    sample: &IMFSample,
    fmt: &VideoStreamFormat,
    scratch: &mut Vec<u8>,
) -> Result<bool> {
    unsafe {
        let buffer = sample
            .ConvertToContiguousBuffer()
            .context("ConvertToContiguousBuffer failed")?;
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut cur_len: u32 = 0;
        buffer
            .Lock(&mut ptr, None, Some(&mut cur_len))
            .context("IMFMediaBuffer::Lock failed")?;

        let ok = if !ptr.is_null() && cur_len > 0 {
            let slice = std::slice::from_raw_parts(ptr, cur_len as usize);
            copy_rgb32_to_bgra(slice, fmt.width, fmt.height, fmt.stride, scratch)
        } else {
            false
        };
        let _ = buffer.Unlock();
        Ok(ok)
    }
}

struct ThreadExitGuard(Arc<VideoSync>);

impl Drop for ThreadExitGuard {
    fn drop(&mut self) {
        let mut guard = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.exited = true;
        self.0.cond.notify_all();
    }
}

fn video_decoder_thread(path: PathBuf, sync: Arc<VideoSync>) {
    let _exit_guard = ThreadExitGuard(sync.clone());
    let _mf = match MfSessionGuard::start() {
        Ok(g) => g,
        Err(err) => {
            tracing::warn!("video wallpaper Media Foundation init failed: {err:?}");
            mark_failed(&sync, format!("Media Foundation init failed: {err}"));
            return;
        }
    };

    let (reader, mut fmt) = match create_video_source_reader(&path) {
        Ok(pair) => pair,
        Err(err) => {
            tracing::warn!(
                "video wallpaper fallback (cannot open '{}'): {err:?}",
                path.display()
            );
            mark_failed(&sync, format!("{err}"));
            return;
        }
    };

    let mut scratch = Vec::new();
    let mut consecutive_errors = 0u32;
    let mut consecutive_empty_eofs = 0u32;

    loop {
        // Park completely (0% CPU) while paused or exit immediately when stopped.
        {
            let mut guard = sync.state.lock().unwrap_or_else(|e| e.into_inner());
            while guard.paused && !guard.stop {
                guard = sync.cond.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
            if guard.stop {
                break;
            }
        }

        let frame_start = Instant::now();
        let mut stream_flags: u32 = 0;
        let mut sample_opt: Option<IMFSample> = None;
        let read_res = unsafe {
            reader.ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                None,
                Some(&mut stream_flags),
                None,
                Some(&mut sample_opt),
            )
        };

        if let Err(err) = read_res {
            consecutive_errors += 1;
            if consecutive_errors >= 5 {
                tracing::warn!(
                    "video wallpaper decode error in '{}': {err:?}",
                    path.display()
                );
                mark_failed(&sync, format!("video decode failed: {err}"));
                break;
            }
            continue;
        }
        consecutive_errors = 0;

        if (stream_flags & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32)) != 0 {
            if let Ok(new_fmt) = read_video_format(&reader) {
                fmt = new_fmt;
            }
        }

        if (stream_flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32)) != 0 {
            consecutive_empty_eofs += 1;
            if consecutive_empty_eofs >= 2 {
                tracing::warn!(
                    "video wallpaper '{}' hit EOF {} times without decoding a frame; stopping",
                    path.display(),
                    consecutive_empty_eofs
                );
                mark_failed(
                    &sync,
                    format!(
                        "video stream ended repeatedly without decoded frames: '{}'",
                        path.display()
                    ),
                );
                break;
            }
            let zero_pos = PROPVARIANT::from(0i64);
            let seek_res = unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &zero_pos) };
            if let Err(err) = seek_res {
                tracing::warn!("video wallpaper loop seek failed: {err:?}");
                mark_failed(&sync, format!("video loop seek failed: {err}"));
                break;
            }
            continue;
        }

        if (stream_flags & (MF_SOURCE_READERF_STREAMTICK.0 as u32)) != 0 {
            continue;
        }

        if let Some(sample) = sample_opt {
            match extract_sample_bgra(&sample, &fmt, &mut scratch) {
                Ok(true) => {
                    consecutive_empty_eofs = 0;
                    let mut guard = sync.state.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.stop {
                        break;
                    }
                    // Swap buffers with the unconsumed frame or spare buffer to avoid per-frame allocations.
                    let mut recycled = match guard.latest_frame.take() {
                        Some(prev) => prev.bgra,
                        None => std::mem::take(&mut guard.spare_buf),
                    };
                    std::mem::swap(&mut scratch, &mut recycled);
                    guard.frame_seq = guard.frame_seq.wrapping_add(1);
                    guard.latest_frame = Some(DecodedVideoFrame {
                        width: fmt.width,
                        height: fmt.height,
                        bgra: recycled,
                    });
                }
                Ok(false) => {}
                Err(err) => {
                    tracing::debug!("skipping malformed video sample: {err:?}");
                }
            }
        }

        let elapsed = frame_start.elapsed();
        if elapsed < fmt.frame_interval {
            let wait_for = fmt.frame_interval - elapsed;
            let guard = sync.state.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.stop && !guard.paused {
                let _ = sync.cond.wait_timeout(guard, wait_for);
            }
        }
    }
}

fn mark_failed(sync: &VideoSync, message: String) {
    let mut guard = sync.state.lock().unwrap_or_else(|e| e.into_inner());
    guard.failed = true;
    guard.error_message = Some(message);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_video_path_checks_extension_and_existence() {
        let dir = std::env::temp_dir().join("miniglass_video_path_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mp4 = dir.join("loop.mp4");
        let webm = dir.join("clip.WEBM");
        let jpg = dir.join("still.jpg");
        let missing = dir.join("missing.mp4");
        std::fs::write(&mp4, b"dummy").unwrap();
        std::fs::write(&webm, b"dummy").unwrap();
        std::fs::write(&jpg, b"dummy").unwrap();

        assert!(is_supported_video_path(&mp4));
        assert!(is_supported_video_path(&webm));
        assert!(!is_supported_video_path(&jpg));
        assert!(!is_supported_video_path(&missing));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_rgb32_to_bgra_handles_positive_and_negative_stride() {
        // 2x2 image, stride = 12 bytes (4 bytes padding per row)
        let src = vec![
            10, 20, 30, 0, 40, 50, 60, 0, 99, 99, 99, 99, // row 0
            70, 80, 90, 0, 100, 110, 120, 0, 88, 88, 88, 88, // row 1
        ];
        let mut dst = Vec::new();
        assert!(copy_rgb32_to_bgra(&src, 2, 2, 12, &mut dst));
        assert_eq!(
            dst,
            vec![10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255]
        );

        // Negative stride flips vertically
        assert!(copy_rgb32_to_bgra(&src, 2, 2, -12, &mut dst));
        assert_eq!(
            dst,
            vec![70, 80, 90, 255, 100, 110, 120, 255, 10, 20, 30, 255, 40, 50, 60, 255]
        );
    }

    #[test]
    fn missing_or_corrupt_video_fails_non_fatally() {
        let player = VideoWallpaperPlayer::open(PathBuf::from("C:/nonexistent/miniglass_missing.mp4"));
        assert!(player.is_failed());
        assert!(player.error_message().is_some());

        let dir = std::env::temp_dir().join("miniglass_corrupt_video_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("corrupt.mp4");
        std::fs::write(&bad, b"not a real mp4 file").unwrap();

        let player2 = VideoWallpaperPlayer::open(bad);
        let start = Instant::now();
        while !player2.is_failed() && start.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(player2.is_failed());
        drop(player2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reusable_video_texture_uploads_and_resizes_on_d3d11() {
        let dev = RenderDevice::new().expect("render device");
        let mut tex = ReusableVideoTexture::new(&dev, 4, 4).expect("create video texture");
        let frame_a = vec![128u8; 4 * 4 * 4];
        tex.update_bgra(&dev, 4, 4, &frame_a)
            .expect("upload 4x4 frame");
        assert!((tex.aspect() - 1.0).abs() < 1e-4);

        let frame_b = vec![200u8; 8 * 4 * 4];
        tex.update_bgra(&dev, 8, 4, &frame_b)
            .expect("resize and upload 8x4 frame");
        assert!((tex.aspect() - 2.0).abs() < 1e-4);
    }

    #[test]
    fn reusable_video_texture_rejects_oversized_and_undersized_buffers() {
        let dev = RenderDevice::new().expect("render device");
        let mut tex = ReusableVideoTexture::new(&dev, 4, 4).expect("create video texture");
        let small = vec![0u8; 16];

        assert!(tex.update_bgra(&dev, 0, 4, &small).is_err());
        assert!(tex.update_bgra(&dev, 4, 0, &small).is_err());
        assert!(tex
            .update_bgra(&dev, MAX_VIDEO_DIM + 1, 4, &small)
            .is_err());
        assert!(tex
            .update_bgra(&dev, 4, MAX_VIDEO_DIM + 1, &small)
            .is_err());
        assert!(tex.update_bgra(&dev, 4, 4, &small).is_err());
    }

    #[test]
    fn supported_video_path_rejects_unc_paths() {
        assert!(!is_supported_video_path(Path::new(
            r"\\server\share\video.mp4"
        )));
        assert!(!is_supported_video_path(Path::new(
            r"\\?\UNC\server\share\video.mp4"
        )));
        assert!(!is_supported_video_path(Path::new(
            r"//server/share/video.mp4"
        )));
    }
}
