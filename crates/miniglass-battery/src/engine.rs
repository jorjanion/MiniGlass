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
use super::{BatteryCollector, BatteryConfig, BatterySnapshot, BatterySource, DeviceBattery, DeviceType};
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
        let (mut devices, explicitly_disconnected) = Self::collect_all(state.collectors);
        Self::apply_disconnect_debounce(&mut devices, &explicitly_disconnected, state.device_cache);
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

    /// Keeps a recently-seen device visible for up to 2 consecutive missed polls
    /// so transient HID++/Bluetooth read timeouts do not cause UI flickering,
    /// while immediately evicting explicitly disconnected devices or duplicates
    /// superseded by another ID for the same hardware.
    fn apply_disconnect_debounce(
        devices: &mut Vec<DeviceBattery>,
        explicitly_disconnected: &HashSet<String>,
        cache: &mut HashMap<String, (DeviceBattery, u8)>,
    ) {
        const MAX_CONSECUTIVE_MISSES: u8 = 2;
        let present_ids: HashSet<String> = devices.iter().map(|d| d.id.clone()).collect();
        let present_devices: Vec<DeviceBattery> = devices.clone();

        for dev in &present_devices {
            cache.insert(dev.id.clone(), (dev.clone(), 0));
        }

        let mut expired = Vec::new();
        for (id, (cached_dev, misses)) in cache.iter_mut() {
            if !present_ids.contains(id) {
                if explicitly_disconnected.contains(id)
                    || Self::is_superseded_by_present(cached_dev, &present_devices)
                {
                    expired.push(id.clone());
                    continue;
                }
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

    fn extract_model_tokens(name: &str) -> HashSet<String> {
        name.to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|tok| tok.len() >= 3 && tok.bytes().any(|b| b.is_ascii_digit()))
            .map(str::to_string)
            .collect()
    }

    fn is_superseded_by_present(cached: &DeviceBattery, present: &[DeviceBattery]) -> bool {
        let cached_tokens = Self::extract_model_tokens(&cached.name);
        for cur in present {
            if cur.id == cached.id || cur.source != cached.source {
                continue;
            }
            let cur_tokens = Self::extract_model_tokens(&cur.name);
            let shares_token =
                !cached_tokens.is_empty() && cached_tokens.iter().any(|t| cur_tokens.contains(t));
            let is_logi_handoff = cached.source == BatterySource::LogitechHidpp
                && ((cached.id.starts_with("logi_hid_") && cur.id.starts_with("ghub_"))
                    || (cached.id.starts_with("ghub_") && cur.id.starts_with("logi_hid_")));

            if shares_token && (cur.device_type == cached.device_type || is_logi_handoff) {
                return true;
            }

            if is_logi_handoff
                && (cached_tokens.is_empty() || cur_tokens.is_empty())
                && (cur.device_type == cached.device_type
                    || cur.device_type == DeviceType::Unknown
                    || cached.device_type == DeviceType::Unknown)
            {
                return true;
            }
        }
        false
    }

    fn collect_all(collectors: &[Box<dyn BatteryCollector>]) -> (Vec<DeviceBattery>, HashSet<String>) {
        let mut all_devices: Vec<DeviceBattery> = Vec::new();
        let mut seen_ids = HashSet::new();
        let mut explicitly_disconnected = HashSet::new();

        for collector in collectors {
            let output = collector.poll_with_status();
            for dev in output.devices {
                if !seen_ids.contains(&dev.id) {
                    seen_ids.insert(dev.id.clone());
                    all_devices.push(dev);
                }
            }
            for dis_id in output.disconnected_ids {
                explicitly_disconnected.insert(dis_id);
            }
        }
        (all_devices, explicitly_disconnected)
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

    #[test]
    fn test_battery_engine_polls_devices() {
        let collectors: Vec<Box<dyn BatteryCollector>> = vec![
            Box::new(LogitechHidppCollector::new()),
            Box::new(XInputCollector::new()),
            Box::new(DualSenseCollector::new()),
            Box::new(BluetoothBatteryCollector::new()),
        ];
        let (devices, _disconnected) = BatteryEngine::collect_all(&collectors);
        for d in &devices {
            assert!(!d.id.is_empty());
        }
    }

    #[test]
    fn test_disconnect_debounce_prevents_transient_flicker() {
        let mut cache = HashMap::new();
        let no_explicit_disconnects = HashSet::new();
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
        BatteryEngine::apply_disconnect_debounce(
            &mut poll1,
            &no_explicit_disconnects,
            &mut cache,
        );
        assert_eq!(poll1.len(), 1);

        for _ in 0..2 {
            let mut missed = Vec::new();
            BatteryEngine::apply_disconnect_debounce(
                &mut missed,
                &no_explicit_disconnects,
                &mut cache,
            );
            assert_eq!(missed.len(), 1);
        }

        let mut expired = Vec::new();
        BatteryEngine::apply_disconnect_debounce(
            &mut expired,
            &no_explicit_disconnects,
            &mut cache,
        );
        assert!(expired.is_empty());
    }

    #[test]
    fn test_explicit_disconnect_evicts_immediately() {
        let mut cache = HashMap::new();
        let dev = DeviceBattery::new(
            "ghub_dev00000000",
            "Logitech G733",
            DeviceType::Headset,
            45,
            false,
            true,
            BatterySource::LogitechHidpp,
        );

        let mut poll1 = vec![dev];
        BatteryEngine::apply_disconnect_debounce(&mut poll1, &HashSet::new(), &mut cache);
        assert_eq!(poll1.len(), 1);

        let mut poll2 = Vec::new();
        let explicit = HashSet::from(["ghub_dev00000000".to_string()]);
        BatteryEngine::apply_disconnect_debounce(&mut poll2, &explicit, &mut cache);
        assert!(poll2.is_empty());
        assert!(cache.is_empty());
    }

    #[test]
    fn test_logitech_hid_to_ghub_handoff_evicts_duplicate_immediately() {
        let mut cache = HashMap::new();
        let hid_dev = DeviceBattery::new(
            "logi_hid_0ab5_255",
            "G733 Gaming Headset",
            DeviceType::Headset,
            28,
            false,
            true,
            BatterySource::LogitechHidpp,
        );
        let ghub_dev = DeviceBattery::new(
            "ghub_dev00000000",
            "Logitech G733",
            DeviceType::Headset,
            15,
            false,
            true,
            BatterySource::LogitechHidpp,
        );

        let mut poll1 = vec![hid_dev];
        BatteryEngine::apply_disconnect_debounce(&mut poll1, &HashSet::new(), &mut cache);
        assert_eq!(poll1.len(), 1);

        let mut poll2 = vec![ghub_dev];
        BatteryEngine::apply_disconnect_debounce(&mut poll2, &HashSet::new(), &mut cache);
        assert_eq!(poll2.len(), 1);
        assert_eq!(poll2[0].id, "ghub_dev00000000");
        assert!(!cache.contains_key("logi_hid_0ab5_255"));
    }

    #[test]
    fn test_distinct_logitech_devices_not_falsely_evicted() {
        let mut cache = HashMap::new();
        let mouse_g502 = DeviceBattery::new(
            "logi_hid_c539_1",
            "G502 Lightspeed",
            DeviceType::Mouse,
            70,
            false,
            true,
            BatterySource::LogitechHidpp,
        );
        let headset_g733 = DeviceBattery::new(
            "ghub_dev00000000",
            "Logitech G733",
            DeviceType::Headset,
            15,
            false,
            true,
            BatterySource::LogitechHidpp,
        );
        let mouse_g703 = DeviceBattery::new(
            "ghub_dev00000002",
            "Logitech G703",
            DeviceType::Mouse,
            88,
            false,
            true,
            BatterySource::LogitechHidpp,
        );

        let mut poll1 = vec![mouse_g502];
        BatteryEngine::apply_disconnect_debounce(&mut poll1, &HashSet::new(), &mut cache);
        assert_eq!(poll1.len(), 1);

        let mut poll2 = vec![headset_g733, mouse_g703];
        BatteryEngine::apply_disconnect_debounce(&mut poll2, &HashSet::new(), &mut cache);
        assert_eq!(poll2.len(), 3);
        assert!(cache.contains_key("logi_hid_c539_1"));
    }
}
