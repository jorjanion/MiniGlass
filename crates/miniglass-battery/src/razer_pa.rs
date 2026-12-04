//! Razer BlackShark V2 Pro family over the "PA" vendor protocol.
//!
//! These headsets do **not** speak the standard 90-byte Razer report protocol that
//! [`super::razer`] implements. Their USB receiver exposes a vendor-defined HID collection
//! (Usage Page 0xFF00, Report ID 0x02) that only supports 64-byte interrupt in/out reports —
//! it advertises **no feature reports at all**, so `send_feature_report` always fails and the
//! device is skipped by the Razer collector before it is ever named.
//!
//! Frame layout (64 bytes):
//! ```text
//! request: [0]=0x02 [1]=0x80 [2]=8+len [5]='P' [6]='A' [7]=0x08 [9]=type [10]=cmd [11]=flag
//! remote:  [0]=0x02 [1]=0x80 [2]=0x07 [5]='P' [6]='A' [7]=0x0E [9]=0x02 [10]=0xE1 [11]=on/off
//! reply:   [0]=0x02 ... [12]=cmd echo [13]=0x01 (ACK) [14]=len [15..]=payload
//! ```
//!
//! The radio link dozes after roughly 0.3 s of idle, so the first frame after a pause only
//! wakes the link up. We therefore send a sacrificial remote-on before every query, and a
//! remote-off afterwards so the receiver is left in its normal (non-remote) mode.
//!
//! Protocol details follow the OpenRazer `razerblackshark` driver work; the framing was
//! verified against a live BlackShark V2 Pro receiver (1532:0555).

use super::{BatteryCollector, BatterySource, DeviceBattery, DeviceType};
use hidapi::HidDevice;
use std::time::{Duration, Instant};

pub const RAZER_VID: u16 = 0x1532;

/// Receivers known to answer the PA protocol. All three are BlackShark V2 Pro family.
pub const PA_PIDS: [u16; 3] = [0x0555, 0x0556, 0x0583];

/// Usage pages these receivers publish their vendor collection under.
const PA_USAGE_PAGES: [u16; 2] = [0xFF00, 0xFF14];

const REPORT_ID: u8 = 0x02;
const REPORT_LEN: usize = 64;

const TYPE_REMOTE: u8 = 0x02;
const TYPE_QUERY: u8 = 0x03;

const CMD_REMOTE: u8 = 0xE1;
const CMD_BATTERY: u8 = 0x21;
const CMD_CHARGING: u8 = 0x2A;

/// Offset of the echoed command byte in a reply frame.
const REPLY_CMD_OFF: usize = 12;
/// Offset of the `PI` header that every reply and heartbeat carries.
const REPLY_MAGIC_OFF: usize = 2;
const REPLY_MAGIC: [u8; 2] = [0x50, 0x49];
const ATTEMPTS: u8 = 3;
const REPLY_TIMEOUT_MS: u64 = 150;
/// Pause after a remote frame; the link needs a moment before it will accept a query.
const REMOTE_SETTLE_MS: u64 = 35;

#[derive(Default)]
pub struct RazerPaCollector;

impl RazerPaCollector {
    pub fn new() -> Self {
        Self
    }
}

/// Builds a 64-byte PA query frame for `cmd_id`.
pub fn frame_query(cmd_id: u8) -> [u8; REPORT_LEN] {
    let mut b = [0u8; REPORT_LEN];
    b[0] = REPORT_ID;
    b[1] = 0x80;
    b[2] = 8;
    b[5] = b'P';
    b[6] = b'A';
    b[7] = 0x08;
    b[9] = TYPE_QUERY;
    b[10] = cmd_id;
    b
}

/// Builds the 64-byte frame that puts the receiver into (`on`) or out of remote mode.
pub fn frame_remote(on: bool) -> [u8; REPORT_LEN] {
    let mut b = [0u8; REPORT_LEN];
    b[0] = REPORT_ID;
    b[1] = 0x80;
    b[2] = 0x07;
    b[5] = b'P';
    b[6] = b'A';
    b[7] = 0x0E;
    b[9] = TYPE_REMOTE;
    b[10] = CMD_REMOTE;
    b[11] = u8::from(on);
    b
}

/// Extracts the payload of an ACK for `cmd_id`, if this report is one.
///
/// `hidapi` keeps the report ID as the first byte of an input report; a variant without it is
/// accepted as well, since some backends strip it.
///
/// Every reply the receiver sends — ACKs as well as the unsolicited heartbeats it emits while
/// the headset is powered off — carries the `PI` (0x50 0x49) header at index 2. Requiring it
/// keeps ordinary input reports (volume wheel, mute button) from ever being read as an ACK.
pub fn parse_pa_reply(data: &[u8], cmd_id: u8) -> Option<Vec<u8>> {
    if data.is_empty() {
        return None;
    }

    for off in [0i32, -1] {
        // off == 0: reply includes the report ID, so the command sits at index 12.
        // off == -1: report ID stripped, so everything shifts down by one.
        if off == 0 && data[0] != REPORT_ID {
            continue;
        }
        // Only fall back to the shifted window when the buffer clearly is not a report-ID
        // frame. Testing both offsets on the same buffer would place the command window over
        // ordinary payload bytes and could match by accident.
        if off == -1 && data[0] == REPORT_ID {
            continue;
        }

        let magic_idx = (REPLY_MAGIC_OFF as i32 + off) as usize;
        if data.len() <= magic_idx + 1 || data[magic_idx..magic_idx + 2] != REPLY_MAGIC {
            continue;
        }

        let cmd_idx = REPLY_CMD_OFF as i32 + off;
        if cmd_idx < 0 {
            continue;
        }
        let cmd_idx = cmd_idx as usize;
        if data.len() <= cmd_idx + 2 {
            continue;
        }
        if data[cmd_idx] != cmd_id || data[cmd_idx + 1] != 0x01 {
            continue;
        }
        let len = (data[cmd_idx + 2] as usize).max(1);
        let start = cmd_idx + 3;
        let end = (start + len).min(data.len());
        if start >= data.len() {
            continue;
        }
        return Some(data[start..end].to_vec());
    }

    None
}

/// Resolves a friendly name, preferring the product string the receiver reports.
pub fn resolve_pa_name(pid: u16, product_string: Option<&str>) -> String {
    if let Some(s) = product_string {
        let trimmed = s.trim();
        if !trimmed.is_empty() && trimmed != "Razer" && trimmed != "Razer Device" {
            return trimmed
                .replace(" Dongle", "")
                .replace(" Transceiver", "")
                .replace(" 2.4", "")
                .trim()
                .to_string();
        }
    }

    match pid {
        // All known PA receivers belong to the BlackShark V2 Pro family; without a product
        // string we do not guess which revision it is.
        0x0555 | 0x0556 | 0x0583 => "Razer BlackShark V2 Pro".to_string(),
        _ => format!("Razer Headset ({:04x})", pid),
    }
}

fn drain(device: &HidDevice) {
    let mut buf = [0u8; REPORT_LEN];
    for _ in 0..32 {
        match device.read_timeout(&mut buf, 5) {
            Ok(n) if n > 0 => continue,
            // Ok(0) is a timeout, Err is a dead handle: both mean "nothing left to drain".
            _ => break,
        }
    }
}

/// Puts the receiver into (`on`) or out of remote mode. Returns `false` when the interface
/// refused the write, and only then skips the settle delay.
fn remote(device: &HidDevice, on: bool) -> bool {
    if device.write(&frame_remote(on)).is_err() {
        return false;
    }
    std::thread::sleep(Duration::from_millis(REMOTE_SETTLE_MS));
    true
}

/// Sends `cmd_id` and returns its payload. Caller owns the remote-mode session.
fn query(device: &HidDevice, cmd_id: u8) -> Option<Vec<u8>> {
    drain(device);

    let mut result = None;
    for _ in 0..ATTEMPTS {
        if !remote(device, true) {
            // This interface does not accept output reports; do not burn the shared
            // `hid-worker` thread on further attempts.
            break;
        }
        if device.write(&frame_query(cmd_id)).is_err() {
            break;
        }

        let deadline = Instant::now() + Duration::from_millis(REPLY_TIMEOUT_MS);
        let mut buf = [0u8; REPORT_LEN];
        while Instant::now() < deadline {
            let Ok(n) = device.read_timeout(&mut buf, 50) else {
                break;
            };
            if n == 0 {
                continue;
            }
            if let Some(payload) = parse_pa_reply(&buf[..n], cmd_id) {
                result = Some(payload);
                break;
            }
        }

        if result.is_some() {
            break;
        }
    }

    result
}

/// Reads the charge level and charging state from an already-open PA receiver.
///
/// Enters remote mode once for both queries and always releases it again, so a poll toggles
/// remote mode once instead of once per command.
pub fn read_pa_battery(device: &HidDevice) -> Option<(u8, bool)> {
    drain(device);

    // Sacrificial frame: after ~0.3 s of idle the link is asleep and swallows the next write.
    if !remote(device, true) {
        return None;
    }

    let result = (|| {
        let payload = query(device, CMD_BATTERY)?;
        let level = *payload.first()?;
        if level > 100 {
            return None;
        }

        let charging = query(device, CMD_CHARGING)
            .and_then(|p| p.first().copied())
            .map(|v| v != 0)
            .unwrap_or(false);

        Some((level, charging))
    })();

    // Always release remote mode, even when the query failed, so the headset keeps working
    // normally (audio, mic, buttons) after we are done.
    remote(device, false);

    result
}

impl BatteryCollector for RazerPaCollector {
    fn poll_devices(&self) -> Vec<DeviceBattery> {
        super::with_hid_api(move |api| {
            let mut devices = Vec::new();
            let mut seen_ids = std::collections::HashSet::new();

            for dev_info in api.device_list() {
                if dev_info.vendor_id() != RAZER_VID {
                    continue;
                }

                let pid = dev_info.product_id();
                if !PA_PIDS.contains(&pid) {
                    continue;
                }

                // Only the vendor-defined collection carries the PA protocol.
                if !PA_USAGE_PAGES.contains(&dev_info.usage_page()) {
                    continue;
                }

                let serial = dev_info
                    .serial_number()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| dev_info.path().to_string_lossy().to_string());

                let id = format!("razer_pa_{:04x}_{}", pid, serial);
                // Only mark the receiver as seen once it actually produced a reading: several
                // collections can share this VID/PID and serial, and a non-PA collection must
                // not shadow the one that answers.
                if seen_ids.contains(&id) {
                    continue;
                }

                let Ok(device) = dev_info.open_device(api) else {
                    continue;
                };

                let Some((percentage, is_charging)) = read_pa_battery(&device) else {
                    continue;
                };

                seen_ids.insert(id.clone());

                let name = resolve_pa_name(pid, dev_info.product_string());

                devices.push(DeviceBattery::new(
                    id,
                    name,
                    // This collector only ever handles headsets, so the type is known.
                    DeviceType::Headset,
                    percentage,
                    is_charging,
                    true,
                    BatterySource::RazerPaHid,
                ));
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
    fn test_frame_query_layout() {
        let f = frame_query(CMD_BATTERY);
        assert_eq!(f[0], REPORT_ID);
        assert_eq!(f[1], 0x80);
        assert_eq!(f[2], 8);
        assert_eq!(&f[5..7], b"PA");
        assert_eq!(f[7], 0x08);
        assert_eq!(f[9], TYPE_QUERY);
        assert_eq!(f[10], CMD_BATTERY);
        assert_eq!(f.len(), REPORT_LEN);
    }

    #[test]
    fn test_frame_remote_flag() {
        assert_eq!(frame_remote(true)[11], 1);
        assert_eq!(frame_remote(false)[11], 0);
        assert_eq!(frame_remote(true)[10], CMD_REMOTE);
        assert_eq!(frame_remote(true)[9], TYPE_REMOTE);
        assert_eq!(frame_remote(true)[2], 0x07);
        assert_eq!(frame_remote(true)[7], 0x0E);
    }

    #[test]
    fn test_parse_reply_with_report_id() {
        let mut reply = [0u8; REPORT_LEN];
        reply[0] = REPORT_ID;
        reply[REPLY_MAGIC_OFF] = REPLY_MAGIC[0];
        reply[REPLY_MAGIC_OFF + 1] = REPLY_MAGIC[1];
        reply[12] = CMD_BATTERY;
        reply[13] = 0x01;
        reply[14] = 1;
        reply[15] = 73;
        assert_eq!(parse_pa_reply(&reply, CMD_BATTERY), Some(vec![73]));
    }

    #[test]
    fn test_parse_reply_without_report_id() {
        // Backend stripped the report ID, so everything shifts down by one.
        let mut reply = [0u8; REPORT_LEN];
        reply[REPLY_MAGIC_OFF - 1] = REPLY_MAGIC[0];
        reply[REPLY_MAGIC_OFF] = REPLY_MAGIC[1];
        reply[11] = CMD_BATTERY;
        reply[12] = 0x01;
        reply[13] = 1;
        reply[14] = 42;
        assert_eq!(parse_pa_reply(&reply, CMD_BATTERY), Some(vec![42]));
    }

    #[test]
    fn test_parse_rejects_frame_without_pi_header() {
        // Shape-valid ACK but no `PI` header: not a PA reply.
        let mut reply = [0u8; REPORT_LEN];
        reply[0] = REPORT_ID;
        reply[12] = CMD_BATTERY;
        reply[13] = 0x01;
        reply[14] = 1;
        reply[15] = 55;
        assert_eq!(parse_pa_reply(&reply, CMD_BATTERY), None);
    }

    #[test]
    fn test_parse_rejects_offline_heartbeat() {
        // Captured with the headset powered off: the receiver still emits heartbeats with the
        // `PI` header and even the echo byte at index 12, but no ACK flag and no payload. This
        // must never be read as 0 %.
        let heartbeat = [
            0x02, 0x0D, 0x50, 0x49, 0x01, 0xC0, 0x15, 0xFD, 0x95, 0x02, 0x03, 0x00, 0x0E, 0x80,
            0x00, 0x50, 0x49, 0x01, 0xC0, 0x15, 0x4E, 0x95, 0x02, 0x03,
        ];
        assert_eq!(parse_pa_reply(&heartbeat, CMD_BATTERY), None);
        assert_eq!(parse_pa_reply(&heartbeat, CMD_CHARGING), None);
    }

    #[test]
    fn test_parse_reply_rejects_foreign_or_naked_frames() {
        let mut reply = [0u8; REPORT_LEN];
        reply[0] = REPORT_ID;
        reply[REPLY_MAGIC_OFF] = REPLY_MAGIC[0];
        reply[REPLY_MAGIC_OFF + 1] = REPLY_MAGIC[1];
        reply[12] = CMD_CHARGING;
        reply[13] = 0x01;
        reply[14] = 1;
        reply[15] = 1;
        // Right shape, but an ACK for a different command.
        assert_eq!(parse_pa_reply(&reply, CMD_BATTERY), None);

        reply[12] = CMD_BATTERY;
        reply[13] = 0x00; // not an ACK
        assert_eq!(parse_pa_reply(&reply, CMD_BATTERY), None);

        assert_eq!(parse_pa_reply(&[], CMD_BATTERY), None);

        // A report-ID frame must not also be retried at the shifted offset: doing so would
        // place the command window over ordinary payload bytes and can match by accident.
        let mut unrelated = [0u8; REPORT_LEN];
        unrelated[0] = REPORT_ID;
        unrelated[11] = CMD_BATTERY;
        unrelated[12] = 0x01;
        unrelated[13] = 1;
        unrelated[14] = 0x55;
        assert_eq!(parse_pa_reply(&unrelated, CMD_BATTERY), None);
        assert_eq!(parse_pa_reply(&[0u8; 8], CMD_BATTERY), None);
    }

    #[test]
    fn test_resolve_name_prefers_product_string_and_cleans_dongle_suffix() {
        assert_eq!(
            resolve_pa_name(0x0555, Some("Razer BlackShark V2 Pro 2.4")),
            "Razer BlackShark V2 Pro"
        );
        assert_eq!(
            resolve_pa_name(0x0555, Some("Razer BlackShark V2 Pro Dongle")),
            "Razer BlackShark V2 Pro"
        );
        // No usable product string: fall back to the family name.
        assert_eq!(resolve_pa_name(0x0555, None), "Razer BlackShark V2 Pro");
        assert_eq!(
            resolve_pa_name(0x0555, Some("  ")),
            "Razer BlackShark V2 Pro"
        );
        assert_eq!(resolve_pa_name(0x9999, None), "Razer Headset (9999)");
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    /// Talks to the real receiver. Run with:
    /// `cargo test live_reads_real_receiver -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_reads_real_receiver() {
        let devices = RazerPaCollector::new().poll_devices();
        println!("detected {} PA device(s)", devices.len());
        for d in &devices {
            println!(
                "  {} -> {}% charging={} type={:?} source={}",
                d.name,
                d.percentage,
                d.is_charging,
                d.device_type,
                d.source.display_name()
            );
        }
        assert!(!devices.is_empty(), "PA collector found nothing");
    }
}
