use crate::bluetooth::{is_bluetooth_pnp_instance_id, make_hstring_iterable, DEVPKEY_BLUETOOTH_BATTERY};
use crate::{with_hid_api, DeviceBattery};
use std::collections::BTreeSet;
use std::fmt::Write as _;

/// Generates an anonymized Markdown hardware diagnostic report (detected devices,
/// USB-HID VID/PID/UsagePage table, and Bluetooth PnP battery nodes).
pub fn build_hardware_diagnostics_report(detected_devices: &[DeviceBattery]) -> String {
    let mut out = String::with_capacity(2048);

    let _ = writeln!(out, "### MiniGlass Peripheral Battery Diagnostics");
    let _ = writeln!(out, "- **App Version:** v{}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "- **OS:** {}", std::env::consts::OS);
    let _ = writeln!(out);

    let _ = writeln!(
        out,
        "#### 1. Detected Battery Devices ({})",
        detected_devices.len()
    );
    if detected_devices.is_empty() {
        let _ = writeln!(out, "- *(none)*");
    } else {
        for dev in detected_devices {
            let _ = writeln!(
                out,
                "- `{}` | type={:?} | source={} | battery={}% | charging={} | asleep={}",
                dev.name,
                dev.device_type,
                dev.source.display_name(),
                dev.percentage,
                dev.is_charging,
                dev.is_asleep
            );
        }
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "#### 2. USB-HID Interfaces (Anonymized)");
    if let Some(hid_section) = with_hid_api(move |api| {
        let mut sec = String::new();
        let mut entries: BTreeSet<(u16, u16, u16, u16, String, String)> = BTreeSet::new();
        for info in api.device_list() {
            let mfg = info
                .manufacturer_string()
                .unwrap_or("")
                .trim()
                .to_string();
            let prod = info.product_string().unwrap_or("").trim().to_string();
            entries.insert((
                info.vendor_id(),
                info.product_id(),
                info.usage_page(),
                info.usage(),
                mfg,
                prod,
            ));
        }
        if entries.is_empty() {
            let _ = writeln!(sec, "- *(no HID devices found)*");
        } else {
            let _ = writeln!(sec, "```text");
            for (vid, pid, up, u, mfg, prod) in entries {
                let label = match (mfg.is_empty(), prod.is_empty()) {
                    (false, false) => format!("{mfg} - {prod}"),
                    (false, true) => mfg,
                    (true, false) => prod,
                    (true, true) => "(unnamed)".to_string(),
                };
                let _ = writeln!(
                    sec,
                    "VID_{vid:04X} PID_{pid:04X} | UsagePage=0x{up:04X} Usage=0x{u:04X} | {label}"
                );
            }
            let _ = writeln!(sec, "```");
        }
        sec
    }) {
        out.push_str(&hid_section);
    } else {
        let _ = writeln!(out, "- *(HID enumeration unavailable)*");
    }

    let _ = writeln!(out);
    let _ = writeln!(out, "#### 3. Bluetooth & PnP Battery Nodes");
    let bt_lines = collect_bluetooth_diagnostic_lines();
    if bt_lines.is_empty() {
        let _ = writeln!(out, "- *(no Bluetooth battery nodes reported)*");
    } else {
        let _ = writeln!(out, "```text");
        for line in bt_lines {
            let _ = writeln!(out, "{line}");
        }
        let _ = writeln!(out, "```");
    }

    out
}

fn collect_bluetooth_diagnostic_lines() -> Vec<String> {
    use windows::core::{Interface, HSTRING};
    use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind};
    use windows::Foundation::IPropertyValue;

    let mut lines = Vec::new();
    let aqs = HSTRING::from("System.Devices.Present:=System.StructuredQueryType.Boolean#True");
    let props_req = make_hstring_iterable(&[
        DEVPKEY_BLUETOOTH_BATTERY,
        "System.Devices.BatteryLife",
        "System.Devices.DeviceInstanceId",
    ]);
    let Ok(op) = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
        &aqs,
        &props_req,
        DeviceInformationKind::Device,
    ) else {
        return lines;
    };
    let Ok(results) = op.get() else {
        return lines;
    };

    for dev in results {
        let name = dev.Name().map(|h| h.to_string()).unwrap_or_default();
        let id = dev.Id().map(|h| h.to_string()).unwrap_or_default();
        if !is_bluetooth_pnp_instance_id(&id) {
            continue;
        }
        let Ok(props) = dev.Properties() else {
            continue;
        };
        let read_batt = |key: &str| {
            props
                .Lookup(&HSTRING::from(key))
                .ok()
                .and_then(|v| v.cast::<IPropertyValue>().ok())
                .and_then(|pv| {
                    pv.GetUInt8()
                        .ok()
                        .map(|n| n as i32)
                        .or_else(|| pv.GetInt32().ok())
                        .or_else(|| pv.GetUInt32().ok().map(|n| n as i32))
                })
        };
        let bt_pct = read_batt(DEVPKEY_BLUETOOTH_BATTERY);
        let life_pct = read_batt("System.Devices.BatteryLife");
        if bt_pct.is_some() || life_pct.is_some() || !name.is_empty() {
            lines.push(format!(
                "{name} | bt_batt={bt_pct:?} | pnp_life={life_pct:?}"
            ));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BatterySource, DeviceType};

    #[test]
    fn test_diagnostics_report_formats_devices_cleanly() {
        let devices = vec![DeviceBattery::new(
            "dev_1",
            "Test Wireless Mouse",
            DeviceType::Mouse,
            88,
            false,
            true,
            BatterySource::LogitechHidpp,
        )];
        let report = build_hardware_diagnostics_report(&devices);
        assert!(report.contains("### MiniGlass Peripheral Battery Diagnostics"));
        assert!(report.contains("Detected Battery Devices (1)"));
        assert!(report.contains("Test Wireless Mouse"));
        assert!(report.contains("battery=88%"));
        assert!(report.contains("USB-HID Interfaces (Anonymized)"));
        assert!(report.contains("Bluetooth & PnP Battery Nodes"));
    }
}
