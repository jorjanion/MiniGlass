pub use batterydock_core::{
    with_hid_api, BatteryCollector, BatteryHistoryStore, BatteryIntelligence,
};
pub use miniglass_core::{
    BatteryConfig, BatteryDeviceConfig, BatteryPoint, BatterySnapshot, BatterySource,
    DeviceBattery, DeviceType,
};

pub mod engine;
pub mod notifications;

pub use engine::BatteryEngine;
pub use notifications::NotificationManager;

pub fn build_hardware_diagnostics_report(detected_devices: &[DeviceBattery]) -> String {
    batterydock_core::build_hardware_diagnostics_report_with_meta(
        detected_devices,
        "MiniGlass",
        env!("CARGO_PKG_VERSION"),
    )
}
