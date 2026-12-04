use super::audio_headsets::AudioHeadsetCollector;
use super::bluetooth::BluetoothBatteryCollector;
use super::dualsense::DualSenseCollector;
use super::generic_hid::GenericHidCollector;
use super::history::BatteryHistoryStore;
use super::intelligence::BatteryIntelligence;
use super::logitech_hidpp::LogitechHidppCollector;
use super::nintendo::NintendoCollector;
use super::notifications::NotificationManager;
use super::razer::RazerCollector;
use super::razer_pa::RazerPaCollector;
use super::vxe_atk::{AtkSplitCollector, VxeAtkCollector};
use super::xinput::XInputCollector;
use super::{BatteryCollector, BatteryConfig, BatterySnapshot, DeviceBattery};
use crossbeam_channel::Sender;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

struct EnginePollState<'a> {
    collectors: &'a [Box<dyn BatteryCollector>],
    notification_mgr: &'a mut NotificationManager,
    intelligence: &'a mut BatteryIntelligence,
    history_store: &'a mut BatteryHistoryStore,
    device_cache: &'a mut HashMap<String, (DeviceBattery, u8)>,
    raw_devices: &'a mut Vec<DeviceBattery>,
}

enum EngineCmd {
    Refresh,
    UpdateConfig(BatteryConfig),
    SetFullscreen(bool),
    Shutdown,
}

pub struct BatteryEngine {
    cmd_sender: Sender<EngineCmd>,
    snapshot: Arc<Mutex<BatterySnapshot>>,
    revision: Arc<AtomicU64>,
    is_running: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl BatteryEngine {
    pub fn start(initial_cfg: BatteryConfig) -> Self {
        let (cmd_sender, cmd_receiver) = crossbeam_channel::bounded::<EngineCmd>(16);
        let snapshot = Arc::new(Mutex::new(BatterySnapshot {
            engine_running: true,
            ..Default::default()
        }));
        let snapshot_clone = snapshot.clone();
        let revision = Arc::new(AtomicU64::new(1));
        let revision_clone = revision.clone();
        let is_running = Arc::new(AtomicBool::new(true));
        let running_clone = is_running.clone();

        let worker = thread::Builder::new()
            .name("miniglass-battery-engine".to_string())
            .spawn(move || {
                let collectors: Vec<Box<dyn BatteryCollector>> = vec![
                    Box::new(LogitechHidppCollector::new()),
                    Box::new(RazerCollector::new()),
                    Box::new(RazerPaCollector::new()),
                    Box::new(VxeAtkCollector::new()),
                    Box::new(AtkSplitCollector::new()),
                    Box::new(GenericHidCollector::new()),
                    Box::new(AudioHeadsetCollector::new()),
                    Box::new(XInputCollector::new()),
                    Box::new(DualSenseCollector::new()),
                    Box::new(NintendoCollector::new()),
                    Box::new(BluetoothBatteryCollector::new()),
                ];
                let mut notification_mgr = NotificationManager::new();
                let mut intelligence = BatteryIntelligence::new();
                let mut history_store = BatteryHistoryStore::load();
                let mut cfg = initial_cfg;
                let mut is_fullscreen = false;
                let mut device_cache: HashMap<String, (DeviceBattery, u8)> = HashMap::new();
                let mut raw_devices: Vec<DeviceBattery> = Vec::new();

                let publish = |devices: Vec<DeviceBattery>, history: &BatteryHistoryStore| {
                    if let Ok(mut guard) = snapshot_clone.lock() {
                        let hist_map: BTreeMap<String, _> = history.devices.clone();
                        if guard.devices != devices || guard.history != hist_map {
                            let next_rev = revision_clone.fetch_add(1, Ordering::AcqRel) + 1;
                            guard.devices = devices;
                            guard.history = hist_map;
                            guard.revision = next_rev;
                            guard.engine_running = true;
                        }
                    }
                };

                let mut state = EnginePollState {
                    collectors: &collectors,
                    notification_mgr: &mut notification_mgr,
                    intelligence: &mut intelligence,
                    history_store: &mut history_store,
                    device_cache: &mut device_cache,
                    raw_devices: &mut raw_devices,
                };

                Self::run_poll_step(&mut state, &cfg, is_fullscreen, &publish);

                while running_clone.load(Ordering::Acquire) {
                    let wait_dur = Duration::from_secs(cfg.poll_interval_secs.max(1));
                    crossbeam_channel::select! {
                        recv(cmd_receiver) -> msg => {
                            match msg {
                                Ok(EngineCmd::Refresh) => {
                                    Self::run_poll_step(&mut state, &cfg, is_fullscreen, &publish);
                                }
                                Ok(EngineCmd::UpdateConfig(next_cfg)) => {
                                    cfg = next_cfg;
                                    let mut updated = state.raw_devices.clone();
                                    state.intelligence.apply_custom_names(&mut updated, &cfg);
                                    state.notification_mgr.check_and_notify(&updated, &cfg, is_fullscreen);
                                    publish(updated, state.history_store);
                                }
                                Ok(EngineCmd::SetFullscreen(fs)) => {
                                    let exited_fullscreen = is_fullscreen && !fs;
                                    is_fullscreen = fs;
                                    if exited_fullscreen {
                                        if let Ok(guard) = snapshot_clone.lock() {
                                            state.notification_mgr.check_and_notify(&guard.devices, &cfg, false);
                                        }
                                    }
                                }
                                Ok(EngineCmd::Shutdown) | Err(_) => {
                                    break;
                                }
                            }
                        }
                        default(wait_dur) => {
                            Self::run_poll_step(&mut state, &cfg, is_fullscreen, &publish);
                        }
                    }
                }
            })
            .ok();

        Self {
            cmd_sender,
            snapshot,
            revision,
            is_running,
            worker,
        }
    }

    fn run_poll_step(
        state: &mut EnginePollState<'_>,
        cfg_cur: &BatteryConfig,
        fs_cur: bool,
        publish: &impl Fn(Vec<DeviceBattery>, &BatteryHistoryStore),
    ) {
        let mut devices = Self::collect_all(state.collectors);
        Self::apply_disconnect_debounce(&mut devices, state.device_cache);
        *state.raw_devices = devices.clone();
        state.intelligence.process(&mut devices, cfg_cur);

        let now_secs = BatteryHistoryStore::now_unix_secs();
        if state.history_store.record_snapshot(&devices, now_secs) {
            state.history_store.save();
        }

        state
            .notification_mgr
            .check_and_notify(&devices, cfg_cur, fs_cur);
        publish(devices, state.history_store);
    }

    pub fn stop(&mut self) {
        self.is_running.store(false, Ordering::Release);
        let _ = self.cmd_sender.try_send(EngineCmd::Shutdown);
        if let Ok(mut guard) = self.snapshot.lock() {
            guard.engine_running = false;
        }
        // Detach without blocking UI if an underlying HID/BT call is mid-timeout;
        // the loop will exit as soon as the current poll step completes.
        let _ = self.worker.take();
    }

    pub fn update_config(&self, cfg: BatteryConfig) {
        let _ = self.cmd_sender.try_send(EngineCmd::UpdateConfig(cfg));
    }

    pub fn set_fullscreen(&self, is_fullscreen: bool) {
        let _ = self
            .cmd_sender
            .try_send(EngineCmd::SetFullscreen(is_fullscreen));
    }

    pub fn trigger_refresh(&self) {
        let _ = self.cmd_sender.try_send(EngineCmd::Refresh);
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> BatterySnapshot {
        self.snapshot
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Keeps a recently-seen device visible for up to 3 consecutive missed polls
    /// so transient HID++/Bluetooth read timeouts do not cause UI flickering.
    fn apply_disconnect_debounce(
        devices: &mut Vec<DeviceBattery>,
        cache: &mut HashMap<String, (DeviceBattery, u8)>,
    ) {
        const MAX_CONSECUTIVE_MISSES: u8 = 3;
        let present_ids: HashSet<String> = devices.iter().map(|d| d.id.clone()).collect();

        for dev in devices.iter() {
            cache.insert(dev.id.clone(), (dev.clone(), 0));
        }

        let mut expired = Vec::new();
        for (id, (cached_dev, misses)) in cache.iter_mut() {
            if !present_ids.contains(id) {
                *misses = misses.saturating_add(1);
                if *misses <= MAX_CONSECUTIVE_MISSES {
                    devices.push(cached_dev.clone());
                } else {
                    expired.push(id.clone());
                }
            }
        }
        for id in expired {
            cache.remove(&id);
        }
    }

    fn collect_all(collectors: &[Box<dyn BatteryCollector>]) -> Vec<DeviceBattery> {
        let mut all_devices: Vec<DeviceBattery> = Vec::new();
        let mut seen_ids = HashSet::new();

        for collector in collectors {
            let devices = collector.poll_devices();
            for dev in devices {
                if !seen_ids.contains(&dev.id) {
                    seen_ids.insert(dev.id.clone());
                    all_devices.push(dev);
                }
            }
        }
        all_devices
    }
}

impl Drop for BatteryEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BatterySource, DeviceType};

    #[test]
    fn test_battery_engine_polls_devices() {
        let collectors: Vec<Box<dyn BatteryCollector>> = vec![
            Box::new(LogitechHidppCollector::new()),
            Box::new(XInputCollector::new()),
            Box::new(DualSenseCollector::new()),
            Box::new(BluetoothBatteryCollector::new()),
        ];
        let devices = BatteryEngine::collect_all(&collectors);
        for d in &devices {
            assert!(!d.id.is_empty());
        }
    }

    #[test]
    fn test_disconnect_debounce_prevents_transient_flicker() {
        let mut cache = HashMap::new();
        let dev = DeviceBattery::new(
            "logi_g733",
            "Logitech G733",
            DeviceType::Headset,
            80,
            false,
            true,
            BatterySource::LogitechHidpp,
        );

        let mut poll1 = vec![dev];
        BatteryEngine::apply_disconnect_debounce(&mut poll1, &mut cache);
        assert_eq!(poll1.len(), 1);

        for _ in 0..3 {
            let mut missed = Vec::new();
            BatteryEngine::apply_disconnect_debounce(&mut missed, &mut cache);
            assert_eq!(missed.len(), 1);
        }

        let mut expired = Vec::new();
        BatteryEngine::apply_disconnect_debounce(&mut expired, &mut cache);
        assert!(expired.is_empty());
    }
}
