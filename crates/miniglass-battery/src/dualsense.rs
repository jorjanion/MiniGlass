use super::{with_hid_api, BatteryCollector, BatterySource, DeviceBattery, DeviceType};

#[derive(Default)]
pub struct DualSenseCollector;

impl DualSenseCollector {
    pub fn new() -> Self {
        Self
    }
}

/// Parses DualSense (USB `0x01` / BT `0x31`) or DualShock 4 (USB `0x01` / BT `0x11`) HID input reports.
pub fn parse_sony_battery_report(buf: &[u8], is_dualsense: bool) -> Option<(u8, bool)> {
    if buf.is_empty() {
        return None;
    }

    if is_dualsense {
        if buf[0] == 0x01 && buf.len() >= 54 {
            // USB DualSense report
            let bat_byte = buf[53];
            let pct = (bat_byte & 0x0F).min(10) * 10;
            let charge_state = (bat_byte >> 4) & 0x0F;
            let charging = charge_state == 0x01 || charge_state == 0x02;
            Some((pct, charging))
        } else if buf[0] == 0x31 && buf.len() >= 55 {
            // Bluetooth DualSense report
            let bat_byte = buf[54];
            let pct = (bat_byte & 0x0F).min(10) * 10;
            let charge_state = (bat_byte >> 4) & 0x0F;
            let charging = charge_state == 0x01 || charge_state == 0x02;
            Some((pct, charging))
        } else {
            None
        }
    } else if buf[0] == 0x01 && buf.len() >= 31 {
        // USB DualShock 4 report
        let bat_byte = buf[30];
        let pct = (bat_byte & 0x0F).min(10) * 10;
        let charging = (bat_byte & 0x10) != 0;
        Some((pct, charging))
    } else if buf[0] == 0x11 && buf.len() >= 33 {
        // Bluetooth DualShock 4 report (2-byte BT header precedes payload)
        let bat_byte = buf[32];
        let pct = (bat_byte & 0x0F).min(10) * 10;
        let charging = (bat_byte & 0x10) != 0;
        Some((pct, charging))
    } else {
        None
    }
}

impl BatteryCollector for DualSenseCollector {
    fn poll_devices(&self) -> Vec<DeviceBattery> {
        with_hid_api(move |api| {
            let mut devices = Vec::new();
            let mut seen_ids = std::collections::HashSet::new();
            for dev_info in api.device_list() {
            // Sony Vendor ID is 0x054C
            if dev_info.vendor_id() == 0x054C {
                let pid = dev_info.product_id();
                let is_dualsense = pid == 0x0CE6 || pid == 0x0DF2;
                let is_dualshock4 = pid == 0x05C4 || pid == 0x09CC || pid == 0x0BA0;

                if !is_dualsense && !is_dualshock4 {
                    continue;
                }

                let serial = dev_info
                    .serial_number()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| dev_info.path().to_string_lossy().to_string());
                let id = format!("sony_{:04x}_{}", pid, serial);
                if seen_ids.contains(&id) {
                    continue;
                }

                if let Ok(device) = dev_info.open_device(api) {
                    let mut buf = [0u8; 78];
                    // Non-blocking or quick read
                    if let Ok(bytes_read) = device.read_timeout(&mut buf, 50) {
                        if let Some((percentage, is_charging)) =
                            parse_sony_battery_report(&buf[..bytes_read], is_dualsense)
                        {
                            let name = match pid {
                                0x0DF2 => "PlayStation DualSense Edge Wireless Controller".to_string(),
                                0x0CE6 => "PlayStation DualSense Wireless Controller".to_string(),
                                0x0BA0 => "PlayStation DualShock 4 Wireless Adapter".to_string(),
                                _ => "PlayStation DualShock 4 Controller".to_string(),
                            };

                            seen_ids.insert(id.clone());
                            devices.push(DeviceBattery::new(
                                id,
                                name,
                                DeviceType::Gamepad,
                                percentage,
                                is_charging,
                                true,
                                BatterySource::DualSenseHid,
                            ));
                        }
                    }
                }
            }
        }
            devices
        })
        .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_sony_battery_report_usb_and_bluetooth() {
        // DualSense USB charging at 60%
        let mut ds_usb = [0u8; 64];
        ds_usb[0] = 0x01;
        ds_usb[53] = 0x16; // charge_state=1, level=6 -> 60%, charging
        assert_eq!(parse_sony_battery_report(&ds_usb, true), Some((60, true)));

        // DualSense BT discharging at 80%
        let mut ds_bt = [0u8; 78];
        ds_bt[0] = 0x31;
        ds_bt[54] = 0x08;
        assert_eq!(parse_sony_battery_report(&ds_bt, true), Some((80, false)));

        // DualShock 4 BT charging at 90%
        let mut ds4_bt = [0u8; 78];
        ds4_bt[0] = 0x11;
        ds4_bt[32] = 0x19;
        assert_eq!(parse_sony_battery_report(&ds4_bt, false), Some((90, true)));

        // Unknown / short report must return None (never a fake 70%)
        let unknown = [0x99u8; 40];
        assert_eq!(parse_sony_battery_report(&unknown, true), None);
    }

    #[test]
    fn test_dualsense_collector_creation() {
        let collector = DualSenseCollector::new();
        let _ = collector.poll_devices();
    }
}
