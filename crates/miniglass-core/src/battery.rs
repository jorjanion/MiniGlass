pub use batterydock_core::{BatteryPoint, BatterySource, DeviceBattery, DeviceType};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BatterySnapshot {
    pub devices: Vec<DeviceBattery>,
    pub history: BTreeMap<String, Vec<BatteryPoint>>,
    pub revision: u64,
    pub engine_running: bool,
}

pub fn format_estimated_time(minutes: u32) -> String {
    let h = minutes / 60;
    let m = minutes % 60;
    if h > 0 {
        format!("~{h}h {m}m")
    } else {
        format!("~{m}m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_type_guess_matches_common_peripherals() {
        assert_eq!(
            DeviceType::guess_from_name("Logitech G733 Gaming Headset"),
            DeviceType::Headset
        );
        assert_eq!(
            DeviceType::guess_from_name("Xbox Wireless Controller"),
            DeviceType::Gamepad
        );
        assert_eq!(
            DeviceType::guess_from_name("Logitech G PRO X Superlight"),
            DeviceType::Mouse
        );
        assert_eq!(
            DeviceType::guess_from_name("Logitech G915 TKL Wireless Mechanical Keyboard"),
            DeviceType::Keyboard
        );
        assert_eq!(
            DeviceType::guess_from_name("Sony WH-1000XM5"),
            DeviceType::Headset
        );
        assert_eq!(
            DeviceType::guess_from_name("Meta Quest 3"),
            DeviceType::VRHeadset
        );
        assert_eq!(DeviceType::Unknown.display_name(), "Peripheral");
    }

    #[test]
    fn format_estimated_time_formats_hours_and_minutes() {
        assert_eq!(format_estimated_time(45), "~45m");
        assert_eq!(format_estimated_time(90), "~1h 30m");
        assert_eq!(format_estimated_time(0), "~0m");
    }
}
