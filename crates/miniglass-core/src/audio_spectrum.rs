//! WASAPI loopback spectrum analyzer feeding the audio visualizers (dock, media widget, screensaver).
//!
//! [`AudioSpectrumService`] owns one background thread that costs nothing while the visualizer
//! is disabled (it blocks on a condition variable) and only wakes a few times per second while
//! the system is silent (a peak meter poll). The loopback capture stream is opened only while
//! sound is actually playing, and released again after a few seconds of silence.

use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use windows::core::GUID;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};

const KSDATAFORMAT_SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID =
    GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

/// Number of frequency bands exposed to the UI.
pub const SPECTRUM_BANDS: usize = 16;
/// Samples per analysis window (power of two).
const FFT_SIZE: usize = 1024;
const MIN_FREQ_HZ: f32 = 50.0;
const MAX_FREQ_HZ: f32 = 14_000.0;
/// Interval between peak meter polls while the visualizer is enabled but the system is silent.
const IDLE_POLL: Duration = Duration::from_millis(400);
/// Interval between capture buffer reads while sound is playing (about 60 Hz).
const CAPTURE_POLL: Duration = Duration::from_millis(16);
/// Time without audible samples after which the capture stream is released.
const SILENCE_RELEASE: Duration = Duration::from_secs(3);
const SILENCE_PEAK: f32 = 0.0005;
const ATTACK: f32 = 0.65;
const RELEASE: f32 = 0.18;

pub type SpectrumBands = [f32; SPECTRUM_BANDS];

struct Control {
    enabled: bool,
    stop: bool,
}

struct Shared {
    control: Mutex<Control>,
    wake: Condvar,
    bands: Mutex<SpectrumBands>,
    capturing: std::sync::atomic::AtomicBool,
}

pub struct AudioSpectrumService {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl AudioSpectrumService {
    /// Starts the (initially disabled) background thread.
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            control: Mutex::new(Control {
                enabled: false,
                stop: false,
            }),
            wake: Condvar::new(),
            bands: Mutex::new([0.0; SPECTRUM_BANDS]),
            capturing: std::sync::atomic::AtomicBool::new(false),
        });
        let worker = shared.clone();
        let thread = std::thread::Builder::new()
            .name("miniglass-audio-spectrum".into())
            .spawn(move || worker_loop(worker))
            .ok();
        Self { shared, thread }
    }

    /// Enables or disables the analyzer. Disabled means the thread is fully asleep.
    pub fn set_enabled(&self, enabled: bool) {
        let mut ctl = self.shared.control.lock();
        if ctl.enabled != enabled {
            ctl.enabled = enabled;
            self.shared.wake.notify_all();
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.shared.control.lock().enabled
    }

    /// Latest smoothed bands, each in `0.0..=1.0`.
    pub fn bands(&self) -> SpectrumBands {
        *self.shared.bands.lock()
    }

    /// `true` while a loopback capture stream is open (sound is playing).
    pub fn is_active(&self) -> bool {
        self.shared
            .capturing
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// `true` when the bands are all (almost) zero so the UI can stop animating them.
    pub fn is_silent(&self) -> bool {
        self.bands().iter().all(|b| *b < 0.002)
    }
}

impl Default for AudioSpectrumService {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AudioSpectrumService {
    fn drop(&mut self) {
        {
            let mut ctl = self.shared.control.lock();
            ctl.stop = true;
            self.shared.wake.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Signal processing (pure, unit tested)
// ---------------------------------------------------------------------------

/// In-place iterative radix-2 FFT. `re.len()` must equal `im.len()` and be a power of two.
fn fft_in_place(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        let (wlen_im, wlen_re) = ang.sin_cos();
        for start in (0..n).step_by(len) {
            let (mut w_re, mut w_im) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let a = start + k;
                let b = a + len / 2;
                let t_re = re[b] * w_re - im[b] * w_im;
                let t_im = re[b] * w_im + im[b] * w_re;
                re[b] = re[a] - t_re;
                im[b] = im[a] - t_im;
                re[a] += t_re;
                im[a] += t_im;
                let next_re = w_re * wlen_re - w_im * wlen_im;
                w_im = w_re * wlen_im + w_im * wlen_re;
                w_re = next_re;
            }
        }
        len <<= 1;
    }
}

/// Converts `FFT_SIZE` mono samples into 16 normalized band levels (`0.0..=1.0`).
pub fn compute_bands(samples: &[f32], sample_rate: u32) -> SpectrumBands {
    let mut bands = [0.0f32; SPECTRUM_BANDS];
    if samples.len() < FFT_SIZE || sample_rate == 0 {
        return bands;
    }
    let window = &samples[samples.len() - FFT_SIZE..];
    let mut re = vec![0.0f32; FFT_SIZE];
    let mut im = vec![0.0f32; FFT_SIZE];
    for (i, s) in window.iter().enumerate() {
        let hann = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (FFT_SIZE as f32 - 1.0)).cos();
        re[i] = s * hann;
    }
    fft_in_place(&mut re, &mut im);

    let bin_hz = sample_rate as f32 / FFT_SIZE as f32;
    let nyquist = sample_rate as f32 / 2.0;
    let max_freq = MAX_FREQ_HZ.min(nyquist * 0.95);
    let ratio = (max_freq / MIN_FREQ_HZ).powf(1.0 / SPECTRUM_BANDS as f32);
    for (band, level) in bands.iter_mut().enumerate() {
        let lo = MIN_FREQ_HZ * ratio.powi(band as i32);
        let hi = lo * ratio;
        let first = ((lo / bin_hz).floor() as usize).clamp(1, FFT_SIZE / 2 - 1);
        let last = ((hi / bin_hz).ceil() as usize).clamp(first + 1, FFT_SIZE / 2);
        let mut peak = 0.0f32;
        for k in first..last {
            let mag = (re[k] * re[k] + im[k] * im[k]).sqrt();
            peak = peak.max(mag);
        }
        // Amplitude of a full scale sine after a Hann window is about FFT_SIZE / 4.
        let amp = peak / (FFT_SIZE as f32 / 4.0);
        let db = 20.0 * amp.max(1e-6).log10();
        *level = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    }
    bands
}

/// Exponential smoothing with a fast attack and slower release.
pub fn smooth_bands(prev: &SpectrumBands, next: &SpectrumBands) -> SpectrumBands {
    let mut out = [0.0f32; SPECTRUM_BANDS];
    for i in 0..SPECTRUM_BANDS {
        let factor = if next[i] > prev[i] { ATTACK } else { RELEASE };
        let mut v = prev[i] + (next[i] - prev[i]) * factor;
        if v < 0.001 {
            v = 0.0;
        }
        out[i] = v.clamp(0.0, 1.0);
    }
    out
}

// ---------------------------------------------------------------------------
// Worker thread
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SampleFormat {
    Float32,
    Int32,
    Int16,
    Unsupported,
}

fn classify_sample_format(tag: u16, bits: u16, subformat: Option<GUID>) -> SampleFormat {
    match tag {
        WAVE_FORMAT_IEEE_FLOAT if bits == 32 => SampleFormat::Float32,
        WAVE_FORMAT_PCM if bits == 32 => SampleFormat::Int32,
        WAVE_FORMAT_PCM if bits == 16 => SampleFormat::Int16,
        WAVE_FORMAT_EXTENSIBLE => match subformat {
            Some(g) if g == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && bits == 32 => SampleFormat::Float32,
            Some(g) if g == KSDATAFORMAT_SUBTYPE_PCM && bits == 32 => SampleFormat::Int32,
            Some(g) if g == KSDATAFORMAT_SUBTYPE_PCM && bits == 16 => SampleFormat::Int16,
            _ => SampleFormat::Unsupported,
        },
        _ => SampleFormat::Unsupported,
    }
}

struct LoopbackCapture {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: usize,
    sample_rate: u32,
    format: SampleFormat,
}

impl LoopbackCapture {
    fn open() -> Option<Self> {
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
            let fmt_ptr = client.GetMixFormat().ok()?;
            if fmt_ptr.is_null() {
                return None;
            }
            let fmt: WAVEFORMATEX = std::ptr::read_unaligned(fmt_ptr);
            let tag = fmt.wFormatTag;
            let bits = fmt.wBitsPerSample;
            let subformat = if tag == WAVE_FORMAT_EXTENSIBLE && fmt.cbSize >= 22 {
                // In WAVEFORMATEXTENSIBLE, SubFormat (GUID, 16 bytes) follows the 18-byte
                // WAVEFORMATEX header, wValidBitsPerSample (2 bytes), and dwChannelMask (4 bytes).
                const _: () = assert!(std::mem::size_of::<WAVEFORMATEX>() == 18);
                let guid_ptr = (fmt_ptr as *const u8).add(24) as *const GUID;
                Some(std::ptr::read_unaligned(guid_ptr))
            } else {
                None
            };
            let format = classify_sample_format(tag, bits, subformat);
            let channels = fmt.nChannels.max(1) as usize;
            let sample_rate = fmt.nSamplesPerSec;
            let init = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                2_000_000,
                0,
                fmt_ptr,
                None,
            );
            CoTaskMemFree(Some(fmt_ptr as *const std::ffi::c_void));
            if format == SampleFormat::Unsupported {
                return None;
            }
            init.ok()?;
            let capture: IAudioCaptureClient = client.GetService().ok()?;
            client.Start().ok()?;
            Some(Self {
                client,
                capture,
                channels,
                sample_rate,
                format,
            })
        }
    }

    /// Drains pending packets, appending mono samples. Returns the peak seen, or `None` on a
    /// stream error (device removed or format changed).
    fn drain(&self, mono: &mut Vec<f32>) -> Option<f32> {
        let mut peak = 0.0f32;
        unsafe {
            loop {
                let pending = self.capture.GetNextPacketSize().ok()?;
                if pending == 0 {
                    break;
                }
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut frames = 0u32;
                let mut flags = 0u32;
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                    .ok()?;
                let frames_n = frames as usize;
                let silent = flags & 0x2 != 0 || data.is_null();
                for f in 0..frames_n {
                    let mut acc = 0.0f32;
                    if !silent {
                        for c in 0..self.channels {
                            let idx = f * self.channels + c;
                            let sample = match self.format {
                                SampleFormat::Float32 => {
                                    std::ptr::read_unaligned((data as *const f32).add(idx))
                                }
                                SampleFormat::Int32 => {
                                    std::ptr::read_unaligned((data as *const i32).add(idx)) as f32
                                        / 2_147_483_648.0
                                }
                                SampleFormat::Int16 => {
                                    std::ptr::read_unaligned((data as *const i16).add(idx)) as f32
                                        / 32_768.0
                                }
                                SampleFormat::Unsupported => 0.0,
                            };
                            if sample.is_finite() {
                                acc += sample;
                            }
                        }
                        acc /= self.channels as f32;
                        if !acc.is_finite() {
                            acc = 0.0;
                        }
                    }
                    peak = peak.max(acc.abs());
                    mono.push(acc);
                }
                self.capture.ReleaseBuffer(frames).ok()?;
            }
        }
        Some(peak)
    }
}

impl Drop for LoopbackCapture {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

fn system_audio_audible() -> bool {
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return false;
        };
        let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eConsole) else {
            return false;
        };
        let Ok(meter): Result<IAudioMeterInformation, _> = device.Activate(CLSCTX_ALL, None)
        else {
            return false;
        };
        meter.GetPeakValue().is_ok_and(|p| p > SILENCE_PEAK)
    }
}

fn publish(shared: &Shared, bands: SpectrumBands) {
    *shared.bands.lock() = bands;
}

/// Blocks until `timeout` elapses or the control state changes. Returns `false` to stop.
fn wait_control(shared: &Shared, observed_enabled: bool, timeout: Option<Duration>) -> bool {
    let mut ctl = shared.control.lock();
    if ctl.stop {
        return false;
    }
    // The flag changed since the caller looked at it: do not sleep through that wakeup.
    if ctl.enabled != observed_enabled {
        return true;
    }
    match timeout {
        Some(t) => {
            let _ = shared.wake.wait_for(&mut ctl, t);
        }
        None => shared.wake.wait(&mut ctl),
    }
    !ctl.stop
}

fn control_state(shared: &Shared) -> (bool, bool) {
    let ctl = shared.control.lock();
    (ctl.enabled, ctl.stop)
}

fn worker_loop(shared: Arc<Shared>) {
    let _com = crate::ComGuard::new(COINIT_MULTITHREADED);
    let mut current = [0.0f32; SPECTRUM_BANDS];
    let mut history: Vec<f32> = Vec::with_capacity(FFT_SIZE * 4);

    'outer: loop {
        let (enabled, stop) = control_state(&shared);
        if stop {
            break;
        }
        if !enabled {
            // Fully asleep until the visualizer is turned on.
            if current.iter().any(|b| *b > 0.0) {
                current = [0.0; SPECTRUM_BANDS];
                publish(&shared, current);
            }
            if !wait_control(&shared, false, None) {
                break;
            }
            continue;
        }
        if !system_audio_audible() {
            if current.iter().any(|b| *b > 0.0) {
                current = smooth_bands(&current, &[0.0; SPECTRUM_BANDS]);
                publish(&shared, current);
                if !wait_control(&shared, true, Some(CAPTURE_POLL)) {
                    break;
                }
                continue;
            }
            if !wait_control(&shared, true, Some(IDLE_POLL)) {
                break;
            }
            continue;
        }

        let Some(capture) = LoopbackCapture::open() else {
            if !wait_control(&shared, true, Some(IDLE_POLL)) {
                break;
            }
            continue;
        };
        shared
            .capturing
            .store(true, std::sync::atomic::Ordering::Relaxed);
        history.clear();
        let mut last_audible = Instant::now();
        loop {
            let (enabled, stop) = control_state(&shared);
            if stop {
                shared
                    .capturing
                    .store(false, std::sync::atomic::Ordering::Relaxed);
                break 'outer;
            }
            if !enabled {
                break;
            }
            let Some(peak) = capture.drain(&mut history) else {
                break;
            };
            if peak > SILENCE_PEAK {
                last_audible = Instant::now();
            } else if last_audible.elapsed() > SILENCE_RELEASE {
                break;
            }
            if history.len() > FFT_SIZE * 2 {
                let excess = history.len() - FFT_SIZE;
                history.drain(..excess);
            }
            let target = compute_bands(&history, capture.sample_rate);
            current = smooth_bands(&current, &target);
            publish(&shared, current);
            if !wait_control(&shared, true, Some(CAPTURE_POLL)) {
                shared
                    .capturing
                    .store(false, std::sync::atomic::Ordering::Relaxed);
                break 'outer;
            }
        }
        drop(capture);
        shared
            .capturing
            .store(false, std::sync::atomic::Ordering::Relaxed);
    }
    publish(&shared, [0.0; SPECTRUM_BANDS]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f32, rate: u32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin() * 0.8)
            .collect()
    }

    #[test]
    fn silence_yields_zero_bands() {
        let bands = compute_bands(&vec![0.0; FFT_SIZE], 48_000);
        assert!(bands.iter().all(|b| *b == 0.0));
    }

    #[test]
    fn short_input_yields_zero_bands() {
        assert_eq!(compute_bands(&[0.5; 10], 48_000), [0.0; SPECTRUM_BANDS]);
    }

    #[test]
    fn sine_lights_up_the_matching_band() {
        let rate = 48_000;
        let bands = compute_bands(&sine(1_000.0, rate, FFT_SIZE), rate);
        let ratio = (MAX_FREQ_HZ / MIN_FREQ_HZ).powf(1.0 / SPECTRUM_BANDS as f32);
        let expected = ((1_000.0f32 / MIN_FREQ_HZ).ln() / ratio.ln()).floor() as usize;
        let (loudest, level) = bands
            .iter()
            .copied()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        assert!(loudest.abs_diff(expected) <= 1, "loudest {loudest} expected {expected}");
        assert!(level > 0.7, "level {level}");
        assert!(bands.iter().all(|b| (0.0..=1.0).contains(b)));
    }

    #[test]
    fn smoothing_attacks_fast_and_releases_slowly() {
        let zero = [0.0; SPECTRUM_BANDS];
        let one = [1.0; SPECTRUM_BANDS];
        let up = smooth_bands(&zero, &one);
        assert!(up[0] > 0.5 && up[0] < 1.0);
        let down = smooth_bands(&one, &zero);
        assert!(down[0] > 0.7 && down[0] < 1.0);
        let mut v = one;
        for _ in 0..60 {
            v = smooth_bands(&v, &zero);
        }
        assert_eq!(v, zero);
    }

    #[test]
    fn classify_sample_format_distinguishes_float_and_int_pcm() {
        assert_eq!(
            classify_sample_format(WAVE_FORMAT_EXTENSIBLE, 32, Some(KSDATAFORMAT_SUBTYPE_IEEE_FLOAT)),
            SampleFormat::Float32
        );
        assert_eq!(
            classify_sample_format(WAVE_FORMAT_EXTENSIBLE, 32, Some(KSDATAFORMAT_SUBTYPE_PCM)),
            SampleFormat::Int32
        );
        assert_eq!(
            classify_sample_format(WAVE_FORMAT_EXTENSIBLE, 16, Some(KSDATAFORMAT_SUBTYPE_PCM)),
            SampleFormat::Int16
        );
        assert_eq!(
            classify_sample_format(WAVE_FORMAT_EXTENSIBLE, 32, None),
            SampleFormat::Unsupported
        );
        assert_eq!(
            classify_sample_format(WAVE_FORMAT_PCM, 32, None),
            SampleFormat::Int32
        );
    }

    #[test]
    fn service_starts_disabled_and_stops_cleanly() {
        let svc = AudioSpectrumService::new();
        assert!(!svc.is_enabled());
        assert!(!svc.is_active());
        assert!(svc.is_silent());
        svc.set_enabled(true);
        assert!(svc.is_enabled());
        svc.set_enabled(false);
        drop(svc);
    }
}
