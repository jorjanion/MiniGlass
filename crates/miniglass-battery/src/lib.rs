pub use miniglass_core::{
    BatteryConfig, BatteryDeviceConfig, BatteryPoint, BatterySnapshot, BatterySource,
    DeviceBattery, DeviceType,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollectorPollOutput {
    pub devices: Vec<DeviceBattery>,
    /// Device IDs explicitly confirmed as disconnected/powered off by the collector
    /// (e.g., G HUB `/devices/list` reported `state = NOT_CONNECTED`).
    /// These bypass transient-miss debounce in `BatteryEngine`.
    pub disconnected_ids: Vec<String>,
}

pub trait BatteryCollector: Send + Sync {
    fn poll_devices(&self) -> Vec<DeviceBattery>;

    fn poll_with_status(&self) -> CollectorPollOutput {
        CollectorPollOutput {
            devices: self.poll_devices(),
            disconnected_ids: Vec::new(),
        }
    }
}

type HidJob = Box<dyn FnOnce(&hidapi::HidApi) + Send>;

static HID_WORKER_TX: std::sync::OnceLock<crossbeam_channel::Sender<HidJob>> =
    std::sync::OnceLock::new();

/// Runs `f` on a single dedicated HID worker thread with a long-lived `HidApi` instance.
pub fn with_hid_api<R: Send + 'static>(
    f: impl FnOnce(&hidapi::HidApi) -> R + Send + 'static,
) -> Option<R> {
    let tx = HID_WORKER_TX.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<HidJob>();
        std::thread::Builder::new()
            .name("miniglass-hid-worker".to_string())
            .spawn(move || {
                let mut api_opt = hidapi::HidApi::new().ok();
                while let Ok(job) = rx.recv() {
                    if let Some(ref mut api) = api_opt {
                        let _ = api.refresh_devices();
                        job(api);
                    }
                }
            })
            .expect("Failed to spawn HID worker thread");
        tx
    });

    let (res_tx, res_rx) = crossbeam_channel::bounded(1);
    let job: HidJob = Box::new(move |api| {
        let _ = res_tx.send(f(api));
    });
    tx.send(job).ok()?;
    res_rx.recv().ok()
}

pub mod audio_headsets;
pub mod bluetooth;
pub mod diagnostics;
pub mod dualsense;
pub mod engine;
pub mod generic_hid;
pub mod history;
pub mod intelligence;
pub mod logitech_hidpp;
pub mod nintendo;
pub mod notifications;
pub mod razer;
pub mod razer_pa;
pub mod vxe_atk;
pub mod xinput;

pub use diagnostics::build_hardware_diagnostics_report;
pub use engine::BatteryEngine;
pub use history::BatteryHistoryStore;
pub use intelligence::BatteryIntelligence;
pub use notifications::NotificationManager;
