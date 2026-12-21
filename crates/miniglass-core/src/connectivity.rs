use parking_lot::Mutex;
use std::collections::HashMap;
use std::ffi::c_void;
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows::core::{implement, ComObject, Interface, HSTRING, PCWSTR, PWSTR};
use windows::Devices::Bluetooth::{BluetoothAdapter, BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::{DeviceInformation, DeviceInformationKind};
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Foundation::Collections::{IIterable, IIterable_Impl, IIterator, IIterator_Impl};
use windows::Foundation::IPropertyValue;
use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS, E_BOUNDS, HANDLE};
use windows::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_PREFIX, IP_ADAPTER_ADDRESSES_LH,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::NetworkManagement::WiFi::{
    dot11_BSS_type_infrastructure, dot11_radio_state_on, wlan_connection_mode_profile,
    wlan_intf_opcode_current_connection, wlan_intf_opcode_radio_state, WlanCloseHandle,
    WlanConnect, WlanDisconnect, WlanEnumInterfaces, WlanFreeMemory, WlanGetAvailableNetworkList,
    WlanOpenHandle, WlanQueryInterface, WlanScan, WLAN_AVAILABLE_NETWORK,
    WLAN_AVAILABLE_NETWORK_CONNECTED, WLAN_AVAILABLE_NETWORK_LIST, WLAN_CONNECTION_ATTRIBUTES,
    WLAN_CONNECTION_PARAMETERS, WLAN_INTERFACE_INFO_LIST, WLAN_RADIO_STATE,
};
use windows::Win32::Networking::WinSock::{AF_INET, AF_UNSPEC, SOCKADDR_IN};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const IF_TYPE_ETHERNET_CSMACD: u32 = 6;
const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
const IF_TYPE_IEEE80211: u32 = 71;
const IF_TYPE_TUNNEL: u32 = 131;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkKind {
    Ethernet,
    Wifi,
    #[default]
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EthernetInfo {
    pub interface_name: String,
    pub description: String,
    pub connected: bool,
    pub ipv4: Option<String>,
    pub link_speed_mbps: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WifiNetworkInfo {
    pub ssid: String,
    pub signal_percent: u8,
    pub secured: bool,
    pub connected: bool,
    pub has_profile: bool,
    pub profile_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WifiState {
    pub adapter_present: bool,
    pub enabled: bool,
    pub adapter_name: String,
    pub connected_ssid: Option<String>,
    pub signal_percent: u8,
    pub ipv4: Option<String>,
    pub available_networks: Vec<WifiNetworkInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BluetoothDeviceInfo {
    pub id: String,
    pub name: String,
    pub connected: bool,
    pub is_ble: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BluetoothState {
    pub adapter_present: bool,
    pub enabled: bool,
    pub adapter_name: String,
    pub devices: Vec<BluetoothDeviceInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConnectivitySnapshot {
    pub revision: u64,
    pub primary_network: NetworkKind,
    pub ethernet: Option<EthernetInfo>,
    pub wifi: WifiState,
    pub bluetooth: BluetoothState,
    pub public_ipv4: Option<String>,
    pub public_ip_loading: bool,
    pub scanning_wifi: bool,
    pub status_message: Option<String>,
}

impl ConnectivitySnapshot {
    fn same_content(&self, other: &Self) -> bool {
        self.primary_network == other.primary_network
            && self.ethernet == other.ethernet
            && self.wifi == other.wifi
            && self.bluetooth == other.bluetooth
            && self.public_ipv4 == other.public_ipv4
            && self.public_ip_loading == other.public_ip_loading
            && self.scanning_wifi == other.scanning_wifi
            && self.status_message == other.status_message
    }
}

enum ConnectivityCommand {
    SetFastPolling(bool),
    Refresh,
    ScanWifi,
    SetWifiEnabled(bool),
    ConnectWifi { ssid: String, profile_name: String },
    DisconnectWifi,
    SetBluetoothEnabled(bool),
    Shutdown,
}

pub struct ConnectivityService {
    snapshot: Arc<Mutex<ConnectivitySnapshot>>,
    revision: Arc<AtomicU64>,
    tx: mpsc::Sender<ConnectivityCommand>,
}

impl Drop for ConnectivityService {
    fn drop(&mut self) {
        let _ = self.tx.send(ConnectivityCommand::Shutdown);
    }
}

impl ConnectivityService {
    pub fn start() -> Self {
        let snapshot = Arc::new(Mutex::new(ConnectivitySnapshot::default()));
        let revision = Arc::new(AtomicU64::new(0));
        let (tx, rx) = mpsc::channel();

        let snap_bg = Arc::clone(&snapshot);
        let rev_bg = Arc::clone(&revision);
        let _ = std::thread::Builder::new()
            .name("miniglass-connectivity".into())
            .spawn(move || worker_loop(rx, snap_bg, rev_bg));

        Self {
            snapshot,
            revision,
            tx,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> ConnectivitySnapshot {
        self.snapshot.lock().clone()
    }

    pub fn set_fast_polling(&self, fast: bool) {
        let _ = self.tx.send(ConnectivityCommand::SetFastPolling(fast));
    }

    pub fn trigger_refresh(&self) {
        let _ = self.tx.send(ConnectivityCommand::Refresh);
    }

    pub fn scan_wifi(&self) {
        let _ = self.tx.send(ConnectivityCommand::ScanWifi);
    }

    pub fn set_wifi_enabled(&self, enabled: bool) {
        let _ = self.tx.send(ConnectivityCommand::SetWifiEnabled(enabled));
    }

    pub fn connect_wifi(&self, ssid: String, profile_name: String) {
        let _ = self
            .tx
            .send(ConnectivityCommand::ConnectWifi { ssid, profile_name });
    }

    pub fn disconnect_wifi(&self) {
        let _ = self.tx.send(ConnectivityCommand::DisconnectWifi);
    }

    pub fn set_bluetooth_enabled(&self, enabled: bool) {
        let _ = self
            .tx
            .send(ConnectivityCommand::SetBluetoothEnabled(enabled));
    }
}

pub fn open_windows_network_settings() {
    open_shell_uri("ms-settings:network-status");
}

pub fn open_windows_available_networks() {
    open_shell_uri("ms-availablenetworks:");
}

pub fn open_windows_bluetooth_settings() {
    open_shell_uri("ms-settings:bluetooth");
}

fn open_shell_uri(uri: &str) {
    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = uri.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

const PUBLIC_IP_TTL: Duration = Duration::from_secs(300);
const PUBLIC_IP_RETRY_COOLDOWN: Duration = Duration::from_secs(30);

#[derive(Default)]
struct PublicIpState {
    ip: Option<String>,
    last_fetched: Option<Instant>,
    last_attempt: Option<Instant>,
    last_local_key: Option<(NetworkKind, Option<String>)>,
    in_flight: bool,
}

fn active_private_ip(snap: &ConnectivitySnapshot) -> Option<String> {
    if snap.ethernet.as_ref().is_some_and(|e| e.connected) {
        snap.ethernet.as_ref().and_then(|e| e.ipv4.clone())
    } else {
        snap.wifi.ipv4.clone()
    }
}

pub fn parse_public_ip_response(body: &str) -> Option<String> {
    let trimmed = body.trim();
    let ip: std::net::Ipv4Addr = trimmed.parse().ok()?;
    if ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() {
        return None;
    }
    Some(ip.to_string())
}

fn fetch_public_ipv4() -> Option<String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(4))
        .user_agent(concat!("MiniGlass/", env!("CARGO_PKG_VERSION")))
        .build();
    for url in [
        "https://api.ipify.org",
        "https://ipv4.icanhazip.com",
        "https://ifconfig.me/ip",
    ] {
        if let Ok(resp) = agent.get(url).call() {
            let mut body = String::new();
            if resp.into_reader().take(256).read_to_string(&mut body).is_ok() {
                if let Some(ip) = parse_public_ip_response(&body) {
                    return Some(ip);
                }
            }
        }
    }
    None
}

fn worker_loop(
    rx: mpsc::Receiver<ConnectivityCommand>,
    snapshot: Arc<Mutex<ConnectivitySnapshot>>,
    revision: Arc<AtomicU64>,
) {
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut fast_polling = false;
    let mut scanning_until: Option<Instant> = None;
    let mut status_message: Option<(String, Instant)> = None;
    let public_ip_state = Arc::new(Mutex::new(PublicIpState::default()));

    let publish = |next: ConnectivitySnapshot| {
        let mut guard = snapshot.lock();
        if !guard.same_content(&next) {
            let rev = revision.fetch_add(1, Ordering::AcqRel) + 1;
            let mut updated = next;
            updated.revision = rev;
            *guard = updated;
        }
    };

    let maybe_spawn_public_ip = |snap: &mut ConnectivitySnapshot, force: bool, fast_mode: bool| {
        let local_key = (snap.primary_network, active_private_ip(snap));
        if snap.primary_network == NetworkKind::Disconnected {
            let mut ps = public_ip_state.lock();
            ps.ip = None;
            ps.last_fetched = None;
            ps.last_attempt = None;
            ps.last_local_key = Some(local_key);
            ps.in_flight = false;
            snap.public_ipv4 = None;
            snap.public_ip_loading = false;
            return;
        }

        let (cached_ip, in_flight_now, should_fetch) = {
            let mut ps = public_ip_state.lock();
            let key_changed = ps.last_local_key.as_ref() != Some(&local_key);
            if key_changed {
                ps.last_local_key = Some(local_key.clone());
            }
            let cooldown_ok = ps
                .last_attempt
                .is_none_or(|t| t.elapsed() >= PUBLIC_IP_RETRY_COOLDOWN);
            let ttl_expired = ps
                .last_fetched
                .is_none_or(|t| t.elapsed() >= PUBLIC_IP_TTL);
            let need = force
                || key_changed
                || (ps.ip.is_none() && cooldown_ok)
                || (fast_mode && ttl_expired);
            let spawn = need && !ps.in_flight;
            if spawn {
                ps.in_flight = true;
                ps.last_attempt = Some(Instant::now());
            }
            (ps.ip.clone(), ps.in_flight, spawn)
        };

        snap.public_ipv4 = cached_ip;
        snap.public_ip_loading = in_flight_now;

        if should_fetch {
            let state_bg = Arc::clone(&public_ip_state);
            let snap_bg = Arc::clone(&snapshot);
            let rev_bg = Arc::clone(&revision);
            let _ = std::thread::Builder::new()
                .name("miniglass-public-ip".into())
                .spawn(move || {
                    let fetched = fetch_public_ipv4();
                    let next_ip = {
                        let mut ps = state_bg.lock();
                        ps.in_flight = false;
                        if let Some(ip) = fetched {
                            ps.ip = Some(ip);
                            ps.last_fetched = Some(Instant::now());
                        }
                        if ps.last_local_key.as_ref().is_some_and(|(k, _)| *k == NetworkKind::Disconnected) {
                            ps.ip = None;
                            None
                        } else {
                            ps.ip.clone()
                        }
                    };
                    let mut guard = snap_bg.lock();
                    if guard.public_ipv4 != next_ip || guard.public_ip_loading {
                        guard.public_ipv4 = next_ip;
                        guard.public_ip_loading = false;
                        let rev = rev_bg.fetch_add(1, Ordering::AcqRel) + 1;
                        guard.revision = rev;
                    }
                });
        }
    };

    let refresh_now = |scanning_until: &mut Option<Instant>,
                       status_message: &mut Option<(String, Instant)>,
                       force_public_ip: bool,
                       fast_mode: bool| {
        if scanning_until.is_some_and(|t| Instant::now() >= t) {
            *scanning_until = None;
        }
        if status_message.as_ref().is_some_and(|(_, exp)| Instant::now() >= *exp) {
            *status_message = None;
        }
        let mut next = collect_connectivity_snapshot();
        next.scanning_wifi = scanning_until.is_some();
        next.status_message = status_message.as_ref().map(|(msg, _)| msg.clone());
        maybe_spawn_public_ip(&mut next, force_public_ip, fast_mode);
        publish(next);
    };

    refresh_now(&mut scanning_until, &mut status_message, true, fast_polling);

    loop {
        let interval = if scanning_until.is_some() {
            Duration::from_millis(1800)
        } else if fast_polling {
            Duration::from_secs(3)
        } else {
            Duration::from_secs(8)
        };

        match rx.recv_timeout(interval) {
            Ok(ConnectivityCommand::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(ConnectivityCommand::SetFastPolling(fast)) => {
                if fast_polling != fast {
                    fast_polling = fast;
                    if fast {
                        refresh_now(&mut scanning_until, &mut status_message, false, fast_polling);
                    }
                }
            }
            Ok(ConnectivityCommand::Refresh) => {
                refresh_now(&mut scanning_until, &mut status_message, true, fast_polling);
            }
            Ok(ConnectivityCommand::ScanWifi) => {
                if let Err(err) = trigger_wlan_scan() {
                    status_message = Some((err, Instant::now() + Duration::from_secs(6)));
                } else {
                    scanning_until = Some(Instant::now() + Duration::from_millis(1800));
                }
                refresh_now(&mut scanning_until, &mut status_message, false, fast_polling);
            }
            Ok(ConnectivityCommand::SetWifiEnabled(enabled)) => {
                if let Err(err) = set_radio_state(RadioKind::WiFi, enabled) {
                    status_message = Some((err, Instant::now() + Duration::from_secs(6)));
                    open_shell_uri("ms-settings:network-wifi");
                }
                std::thread::sleep(Duration::from_millis(250));
                refresh_now(&mut scanning_until, &mut status_message, true, fast_polling);
            }
            Ok(ConnectivityCommand::ConnectWifi { ssid, profile_name }) => {
                if profile_name.trim().is_empty() {
                    status_message = Some((
                        format!("Use Windows Wi-Fi prompt to enter password for {ssid}"),
                        Instant::now() + Duration::from_secs(8),
                    ));
                    open_windows_available_networks();
                } else if let Err(err) = connect_wlan_profile(&profile_name) {
                    status_message = Some((err, Instant::now() + Duration::from_secs(6)));
                } else {
                    std::thread::sleep(Duration::from_millis(350));
                }
                refresh_now(&mut scanning_until, &mut status_message, true, fast_polling);
            }
            Ok(ConnectivityCommand::DisconnectWifi) => {
                if let Err(err) = disconnect_wlan() {
                    status_message = Some((err, Instant::now() + Duration::from_secs(6)));
                }
                std::thread::sleep(Duration::from_millis(250));
                refresh_now(&mut scanning_until, &mut status_message, true, fast_polling);
            }
            Ok(ConnectivityCommand::SetBluetoothEnabled(enabled)) => {
                if let Err(err) = set_radio_state(RadioKind::Bluetooth, enabled) {
                    status_message = Some((err, Instant::now() + Duration::from_secs(6)));
                    open_windows_bluetooth_settings();
                }
                std::thread::sleep(Duration::from_millis(250));
                refresh_now(&mut scanning_until, &mut status_message, false, fast_polling);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                refresh_now(&mut scanning_until, &mut status_message, false, fast_polling);
            }
        }
    }

    if com_hr.is_ok() {
        unsafe {
            CoUninitialize();
        }
    }
}

pub fn resolve_primary_network(
    ethernet: Option<&EthernetInfo>,
    wifi: &WifiState,
) -> NetworkKind {
    if ethernet.is_some_and(|e| e.connected) {
        NetworkKind::Ethernet
    } else if wifi.connected_ssid.is_some() {
        NetworkKind::Wifi
    } else {
        NetworkKind::Disconnected
    }
}

pub fn dedup_and_sort_wifi_networks(networks: Vec<WifiNetworkInfo>) -> Vec<WifiNetworkInfo> {
    let mut map: HashMap<String, WifiNetworkInfo> = HashMap::new();
    for item in networks {
        let ssid = item.ssid.trim().to_string();
        if ssid.is_empty() {
            continue;
        }
        map.entry(ssid.clone())
            .and_modify(|cur| {
                cur.connected |= item.connected;
                cur.secured |= item.secured;
                if item.signal_percent > cur.signal_percent {
                    cur.signal_percent = item.signal_percent;
                }
                if cur.profile_name.is_empty() && !item.profile_name.is_empty() {
                    cur.profile_name = item.profile_name.clone();
                    cur.has_profile = true;
                } else {
                    cur.has_profile |= item.has_profile;
                }
            })
            .or_insert_with(|| WifiNetworkInfo {
                ssid,
                signal_percent: item.signal_percent.min(100),
                secured: item.secured,
                connected: item.connected,
                has_profile: item.has_profile || !item.profile_name.is_empty(),
                profile_name: item.profile_name,
            });
    }
    let mut out: Vec<WifiNetworkInfo> = map.into_values().collect();
    out.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.has_profile.cmp(&a.has_profile))
            .then_with(|| b.signal_percent.cmp(&a.signal_percent))
            .then_with(|| a.ssid.to_ascii_lowercase().cmp(&b.ssid.to_ascii_lowercase()))
    });
    out
}

pub fn dedup_and_sort_bt_devices(
    entries: Vec<(String, BluetoothDeviceInfo)>,
) -> Vec<BluetoothDeviceInfo> {
    let mut map: HashMap<String, BluetoothDeviceInfo> = HashMap::new();
    for (dedup_key, dev) in entries {
        if dev.name.trim().is_empty() {
            continue;
        }
        map.entry(dedup_key)
            .and_modify(|cur| {
                cur.connected |= dev.connected;
                if cur.is_ble && !dev.is_ble {
                    cur.is_ble = false;
                }
            })
            .or_insert(dev);
    }
    let mut out: Vec<BluetoothDeviceInfo> = map.into_values().collect();
    out.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    out
}

fn collect_connectivity_snapshot() -> ConnectivitySnapshot {
    let (ethernet, wifi_ipv4) = collect_adapters_info();
    let radios = query_radios_summary();

    let mut wifi = collect_wifi_state();
    if let Some(ip) = wifi_ipv4 {
        wifi.ipv4 = Some(ip);
    }
    if let Some((present, enabled, ref name)) = radios.wifi {
        wifi.adapter_present |= present;
        if wifi.adapter_name.is_empty() {
            wifi.adapter_name = name.clone();
        }
        if !enabled {
            wifi.enabled = false;
        } else if (!wifi.enabled && wifi.connected_ssid.is_some()) || radios.wifi_seen_enabled {
            wifi.enabled = true;
        }
    }

    let mut bluetooth = collect_bluetooth_state(&radios);
    if !bluetooth.adapter_present {
        if let Ok(op) = BluetoothAdapter::GetDefaultAsync() {
            if let Ok(adapter) = op.get() {
                let _ = adapter;
                bluetooth.adapter_present = true;
            }
        }
    }

    let primary_network = resolve_primary_network(ethernet.as_ref(), &wifi);
    ConnectivitySnapshot {
        revision: 0,
        primary_network,
        ethernet,
        wifi,
        bluetooth,
        public_ipv4: None,
        public_ip_loading: false,
        scanning_wifi: false,
        status_message: None,
    }
}

fn is_virtual_ethernet_desc(desc: &str) -> bool {
    let low = desc.to_ascii_lowercase();
    low.contains("hyper-v")
        || low.contains("vethernet")
        || low.contains("vmware")
        || low.contains("virtualbox")
        || low.contains("wintun")
        || low.contains("tap-")
        || low.contains("tailscale")
        || low.contains("zerotier")
        || low.contains("npcap")
        || low.contains("bluetooth device")
}

unsafe fn pwstr_to_string(ptr: PWSTR) -> String {
    if ptr.0.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.0.add(len) != 0 && len < 512 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr.0, len))
}

unsafe fn first_valid_ipv4(adapter: &IP_ADAPTER_ADDRESSES_LH) -> Option<String> {
    let mut uni = adapter.FirstUnicastAddress;
    while !uni.is_null() {
        let u = &*uni;
        let sa = u.Address.lpSockaddr;
        if !sa.is_null()
            && u.Address.iSockaddrLength as usize >= std::mem::size_of::<SOCKADDR_IN>()
            && (*sa).sa_family == AF_INET
        {
            let sin = &*(sa as *const SOCKADDR_IN);
            let b = sin.sin_addr.S_un.S_un_b;
            let ip = format!("{}.{}.{}.{}", b.s_b1, b.s_b2, b.s_b3, b.s_b4);
            if b.s_b1 != 127 && !(b.s_b1 == 169 && b.s_b2 == 254) {
                return Some(ip);
            }
        }
        uni = u.Next;
    }
    None
}

fn collect_adapters_info() -> (Option<EthernetInfo>, Option<String>) {
    let mut buf_len: u32 = 16 * 1024;
    let initial_words = (buf_len as usize).div_ceil(std::mem::size_of::<u64>());
    let mut buf = vec![0u64; initial_words];
    let mut succeeded = false;
    for _ in 0..4 {
        let ret = unsafe {
            GetAdaptersAddresses(
                AF_UNSPEC.0 as u32,
                GAA_FLAG_INCLUDE_PREFIX,
                None,
                Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH),
                &mut buf_len,
            )
        };
        if ret == ERROR_SUCCESS.0 {
            succeeded = true;
            break;
        }
        if ret == ERROR_BUFFER_OVERFLOW.0 {
            let words = (buf_len as usize).div_ceil(std::mem::size_of::<u64>());
            buf.resize(words, 0);
            continue;
        }
        return (None, None);
    }
    if !succeeded {
        return (None, None);
    }

    let mut best_eth: Option<(i32, EthernetInfo)> = None;
    let mut wifi_ipv4: Option<String> = None;

    unsafe {
        let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            let ad = &*cur;
            if ad.IfType != IF_TYPE_SOFTWARE_LOOPBACK && ad.IfType != IF_TYPE_TUNNEL {
                let desc = pwstr_to_string(ad.Description);
                let friendly = pwstr_to_string(ad.FriendlyName);
                let up = ad.OperStatus == IfOperStatusUp;
                let ip = if up { first_valid_ipv4(ad) } else { None };

                if ad.IfType == IF_TYPE_IEEE80211 && up && wifi_ipv4.is_none() {
                    wifi_ipv4 = ip;
                } else if ad.IfType == IF_TYPE_ETHERNET_CSMACD {
                    let is_virt = is_virtual_ethernet_desc(&desc) || is_virtual_ethernet_desc(&friendly);
                    let speed_mbps = if up && ad.TransmitLinkSpeed > 0 && ad.TransmitLinkSpeed != u64::MAX {
                        Some((ad.TransmitLinkSpeed / 1_000_000).max(1))
                    } else {
                        None
                    };
                    let score = if up { 100 } else { 0 }
                        + if ip.is_some() { 20 } else { 0 }
                        - if is_virt { 50 } else { 0 };
                    let info = EthernetInfo {
                        interface_name: if friendly.is_empty() {
                            desc.clone()
                        } else {
                            friendly
                        },
                        description: desc,
                        connected: up,
                        ipv4: ip,
                        link_speed_mbps: speed_mbps,
                    };
                    if best_eth.as_ref().is_none_or(|(best_s, _)| score > *best_s) {
                        best_eth = Some((score, info));
                    }
                }
            }
            cur = ad.Next;
        }
    }

    (best_eth.map(|(_, info)| info), wifi_ipv4)
}

struct WlanHandle(HANDLE);

impl WlanHandle {
    fn open() -> Option<Self> {
        let mut negotiated = 0u32;
        let mut handle = HANDLE::default();
        let rc = unsafe { WlanOpenHandle(2, None, &mut negotiated, &mut handle) };
        if rc == ERROR_SUCCESS.0 && !handle.is_invalid() {
            Some(Self(handle))
        } else {
            None
        }
    }
}

impl Drop for WlanHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = WlanCloseHandle(self.0, None);
        }
    }
}

fn wide_buf_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn ssid_bytes_to_string(len: u32, raw: &[u8; 32]) -> String {
    let n = (len as usize).min(raw.len());
    String::from_utf8_lossy(&raw[..n]).to_string()
}

fn collect_wifi_state() -> WifiState {
    let Some(wlan) = WlanHandle::open() else {
        return WifiState::default();
    };

    let mut if_list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    let rc = unsafe { WlanEnumInterfaces(wlan.0, None, &mut if_list_ptr) };
    if rc != ERROR_SUCCESS.0 || if_list_ptr.is_null() {
        return WifiState::default();
    }

    let iface_info = unsafe {
        let count = (*if_list_ptr).dwNumberOfItems as usize;
        let first = if count > 0 {
            let slice = std::slice::from_raw_parts((*if_list_ptr).InterfaceInfo.as_ptr(), count);
            Some(slice[0])
        } else {
            None
        };
        WlanFreeMemory(if_list_ptr as *const c_void);
        first
    };

    let Some(iface) = iface_info else {
        return WifiState::default();
    };

    let mut state = WifiState {
        adapter_present: true,
        enabled: true,
        adapter_name: wide_buf_to_string(&iface.strInterfaceDescription),
        ..Default::default()
    };

    // Radio state
    unsafe {
        let mut data_sz = 0u32;
        let mut data_ptr: *mut c_void = std::ptr::null_mut();
        if WlanQueryInterface(
            wlan.0,
            &iface.InterfaceGuid,
            wlan_intf_opcode_radio_state,
            None,
            &mut data_sz,
            &mut data_ptr,
            None,
        ) == ERROR_SUCCESS.0
            && !data_ptr.is_null()
        {
            if data_sz as usize >= std::mem::size_of::<WLAN_RADIO_STATE>() {
                let rs = &*(data_ptr as *const WLAN_RADIO_STATE);
                let phys = (rs.dwNumberOfPhys as usize).min(rs.PhyRadioState.len());
                if phys > 0 {
                    state.enabled = rs.PhyRadioState[..phys].iter().any(|p| {
                        p.dot11SoftwareRadioState == dot11_radio_state_on
                            && p.dot11HardwareRadioState == dot11_radio_state_on
                    });
                }
            }
            WlanFreeMemory(data_ptr);
        }
    }

    // Current connection
    unsafe {
        let mut data_sz = 0u32;
        let mut data_ptr: *mut c_void = std::ptr::null_mut();
        if WlanQueryInterface(
            wlan.0,
            &iface.InterfaceGuid,
            wlan_intf_opcode_current_connection,
            None,
            &mut data_sz,
            &mut data_ptr,
            None,
        ) == ERROR_SUCCESS.0
            && !data_ptr.is_null()
        {
            if data_sz as usize >= std::mem::size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
                let conn = &*(data_ptr as *const WLAN_CONNECTION_ATTRIBUTES);
                let ssid = ssid_bytes_to_string(
                    conn.wlanAssociationAttributes.dot11Ssid.uSSIDLength,
                    &conn.wlanAssociationAttributes.dot11Ssid.ucSSID,
                );
                if !ssid.trim().is_empty() {
                    state.connected_ssid = Some(ssid);
                    state.signal_percent =
                        conn.wlanAssociationAttributes.wlanSignalQuality.min(100) as u8;
                }
            }
            WlanFreeMemory(data_ptr);
        }
    }

    // Available networks
    if state.enabled {
        unsafe {
            let mut list_ptr: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
            if WlanGetAvailableNetworkList(
                wlan.0,
                &iface.InterfaceGuid,
                0,
                None,
                &mut list_ptr,
            ) == ERROR_SUCCESS.0
                && !list_ptr.is_null()
            {
                let count = (*list_ptr).dwNumberOfItems as usize;
                let items: &[WLAN_AVAILABLE_NETWORK] = if count > 0 {
                    std::slice::from_raw_parts((*list_ptr).Network.as_ptr(), count)
                } else {
                    &[]
                };
                let mut raw_nets = Vec::with_capacity(items.len());
                for n in items {
                    let ssid =
                        ssid_bytes_to_string(n.dot11Ssid.uSSIDLength, &n.dot11Ssid.ucSSID);
                    if ssid.trim().is_empty() {
                        continue;
                    }
                    let profile = wide_buf_to_string(&n.strProfileName);
                    let connected = (n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED) != 0;
                    if connected && state.connected_ssid.is_none() {
                        state.connected_ssid = Some(ssid.clone());
                        state.signal_percent = n.wlanSignalQuality.min(100) as u8;
                    }
                    raw_nets.push(WifiNetworkInfo {
                        ssid,
                        signal_percent: n.wlanSignalQuality.min(100) as u8,
                        secured: n.bSecurityEnabled.as_bool(),
                        connected,
                        has_profile: !profile.is_empty(),
                        profile_name: profile,
                    });
                }
                WlanFreeMemory(list_ptr as *const c_void);
                state.available_networks = dedup_and_sort_wifi_networks(raw_nets);
            }
        }
    }

    state
}

fn first_wlan_interface_guid(wlan: &WlanHandle) -> Option<windows::core::GUID> {
    let mut if_list_ptr: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    let rc = unsafe { WlanEnumInterfaces(wlan.0, None, &mut if_list_ptr) };
    if rc != ERROR_SUCCESS.0 || if_list_ptr.is_null() {
        return None;
    }
    let guid = unsafe {
        let count = (*if_list_ptr).dwNumberOfItems as usize;
        let g = if count > 0 {
            let slice = std::slice::from_raw_parts((*if_list_ptr).InterfaceInfo.as_ptr(), count);
            Some(slice[0].InterfaceGuid)
        } else {
            None
        };
        WlanFreeMemory(if_list_ptr as *const c_void);
        g
    };
    guid
}

fn trigger_wlan_scan() -> Result<(), String> {
    let wlan = WlanHandle::open().ok_or_else(|| "WLAN service unavailable".to_string())?;
    let guid = first_wlan_interface_guid(&wlan)
        .ok_or_else(|| "No Wi-Fi adapter found".to_string())?;
    let rc = unsafe { WlanScan(wlan.0, &guid, None, None, None) };
    if rc == ERROR_SUCCESS.0 {
        Ok(())
    } else {
        Err(format!("Wi-Fi scan error ({rc})"))
    }
}

fn connect_wlan_profile(profile_name: &str) -> Result<(), String> {
    let wlan = WlanHandle::open().ok_or_else(|| "WLAN service unavailable".to_string())?;
    let guid = first_wlan_interface_guid(&wlan)
        .ok_or_else(|| "No Wi-Fi adapter found".to_string())?;
    let wide: Vec<u16> = profile_name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let params = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: PCWSTR(wide.as_ptr()),
        pDot11Ssid: std::ptr::null_mut(),
        pDesiredBssidList: std::ptr::null_mut(),
        dot11BssType: dot11_BSS_type_infrastructure,
        dwFlags: 0,
    };
    let rc = unsafe { WlanConnect(wlan.0, &guid, &params, None) };
    if rc == ERROR_SUCCESS.0 {
        Ok(())
    } else {
        Err(format!("Wi-Fi connect error ({rc})"))
    }
}

fn disconnect_wlan() -> Result<(), String> {
    let wlan = WlanHandle::open().ok_or_else(|| "WLAN service unavailable".to_string())?;
    let guid = first_wlan_interface_guid(&wlan)
        .ok_or_else(|| "No Wi-Fi adapter found".to_string())?;
    let rc = unsafe { WlanDisconnect(wlan.0, &guid, None) };
    if rc == ERROR_SUCCESS.0 {
        Ok(())
    } else {
        Err(format!("Wi-Fi disconnect error ({rc})"))
    }
}

#[derive(Default)]
struct RadiosSummary {
    wifi: Option<(bool, bool, String)>,
    wifi_seen_enabled: bool,
    bluetooth: Option<(bool, bool, String)>,
}

fn query_radios_summary() -> RadiosSummary {
    let mut summary = RadiosSummary::default();
    let Ok(op) = Radio::GetRadiosAsync() else {
        return summary;
    };
    let Ok(radios) = op.get() else {
        return summary;
    };
    for radio in radios {
        let Ok(kind) = radio.Kind() else {
            continue;
        };
        let state = radio.State().unwrap_or(RadioState::Unknown);
        let name = radio.Name().map(|h| h.to_string()).unwrap_or_default();
        let is_on = state == RadioState::On;
        if kind == RadioKind::WiFi {
            summary.wifi_seen_enabled |= is_on;
            let entry = summary.wifi.get_or_insert((true, false, name.clone()));
            entry.1 |= is_on;
            if entry.2.is_empty() && !name.is_empty() {
                entry.2 = name;
            }
        } else if kind == RadioKind::Bluetooth {
            let entry = summary.bluetooth.get_or_insert((true, false, name.clone()));
            entry.1 |= is_on;
            if entry.2.is_empty() && !name.is_empty() {
                entry.2 = name;
            }
        }
    }
    summary
}

fn set_radio_state(target_kind: RadioKind, enabled: bool) -> Result<(), String> {
    if let Ok(access_op) = Radio::RequestAccessAsync() {
        if let Ok(status) = access_op.get() {
            if status != RadioAccessStatus::Allowed && status != RadioAccessStatus::Unspecified {
                return Err("Radio permission denied by Windows".into());
            }
        }
    }
    let radios = Radio::GetRadiosAsync()
        .and_then(|op| op.get())
        .map_err(|_| "Could not enumerate system radios".to_string())?;
    let desired = if enabled {
        RadioState::On
    } else {
        RadioState::Off
    };
    let mut found = false;
    for radio in radios {
        if radio.Kind().ok() == Some(target_kind) {
            found = true;
            let res = radio
                .SetStateAsync(desired)
                .and_then(|op| op.get())
                .map_err(|_| "Windows rejected radio toggle".to_string())?;
            if res != RadioAccessStatus::Allowed && res != RadioAccessStatus::Unspecified {
                return Err("Radio toggle requires Windows Settings".into());
            }
        }
    }
    if found {
        Ok(())
    } else {
        Err("Radio adapter not found".into())
    }
}

#[implement(IIterable<HSTRING>)]
struct HstringIterable {
    values: Vec<HSTRING>,
}

impl IIterable_Impl<HSTRING> for HstringIterable_Impl {
    fn First(&self) -> windows::core::Result<IIterator<HSTRING>> {
        Ok(ComObject::new(HstringIterator {
            values: self.values.clone(),
            index: AtomicUsize::new(0),
        })
        .into_interface())
    }
}

use std::sync::atomic::AtomicUsize;

#[implement(IIterator<HSTRING>)]
struct HstringIterator {
    values: Vec<HSTRING>,
    index: AtomicUsize,
}

impl IIterator_Impl<HSTRING> for HstringIterator_Impl {
    fn Current(&self) -> windows::core::Result<HSTRING> {
        let idx = self.index.load(Ordering::Relaxed);
        self.values
            .get(idx)
            .cloned()
            .ok_or_else(|| windows::core::Error::from(E_BOUNDS))
    }

    fn HasCurrent(&self) -> windows::core::Result<bool> {
        Ok(self.index.load(Ordering::Relaxed) < self.values.len())
    }

    fn MoveNext(&self) -> windows::core::Result<bool> {
        let cur = self.index.load(Ordering::Relaxed);
        if cur < self.values.len() {
            self.index.store(cur + 1, Ordering::Relaxed);
        }
        Ok(cur + 1 < self.values.len())
    }

    fn GetMany(&self, items: &mut [HSTRING]) -> windows::core::Result<u32> {
        let cur = self.index.load(Ordering::Relaxed);
        let avail = self.values.len().saturating_sub(cur);
        let count = avail.min(items.len());
        for (dst, src) in items[..count]
            .iter_mut()
            .zip(&self.values[cur..cur + count])
        {
            *dst = src.clone();
        }
        self.index.store(cur + count, Ordering::Relaxed);
        Ok(count as u32)
    }
}

fn make_hstring_iterable(keys: &[&str]) -> IIterable<HSTRING> {
    ComObject::new(HstringIterable {
        values: keys.iter().map(|&k| HSTRING::from(k)).collect(),
    })
    .into_interface()
}

fn read_bool_prop(
    props: &windows::Foundation::Collections::IMapView<HSTRING, windows::core::IInspectable>,
    key: &str,
) -> Option<bool> {
    let val = props.Lookup(&HSTRING::from(key)).ok()?;
    let pv = val.cast::<IPropertyValue>().ok()?;
    if let Ok(b) = pv.GetBoolean() {
        Some(b)
    } else if let Ok(u) = pv.GetUInt8() {
        Some(u != 0)
    } else {
        None
    }
}

fn read_guid_prop(
    props: &windows::Foundation::Collections::IMapView<HSTRING, windows::core::IInspectable>,
    key: &str,
) -> Option<String> {
    let val = props.Lookup(&HSTRING::from(key)).ok()?;
    let pv = val.cast::<IPropertyValue>().ok()?;
    pv.GetGuid().ok().map(|g| format!("{g:?}"))
}

fn collect_bluetooth_aep(
    selector: &HSTRING,
    is_ble: bool,
    out: &mut Vec<(String, BluetoothDeviceInfo)>,
) {
    let props_req = make_hstring_iterable(&[
        "System.Devices.Aep.IsConnected",
        "System.Devices.Aep.ContainerId",
    ]);
    let Ok(op) = DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
        selector,
        &props_req,
        DeviceInformationKind::AssociationEndpoint,
    ) else {
        return;
    };
    let Ok(results) = op.get() else {
        return;
    };
    for dev in results {
        let Ok(id) = dev.Id().map(|h| h.to_string()) else {
            continue;
        };
        let name = dev.Name().map(|h| h.to_string()).unwrap_or_default();
        if name.trim().is_empty() {
            continue;
        }
        let (connected, dedup_key) = if let Ok(props) = dev.Properties() {
            let conn = read_bool_prop(&props, "System.Devices.Aep.IsConnected").unwrap_or(false);
            let key = read_guid_prop(&props, "System.Devices.Aep.ContainerId")
                .unwrap_or_else(|| name.to_ascii_lowercase());
            (conn, key)
        } else {
            (false, name.to_ascii_lowercase())
        };
        out.push((
            dedup_key,
            BluetoothDeviceInfo {
                id,
                name,
                connected,
                is_ble,
            },
        ));
    }
}

fn collect_bluetooth_state(radios: &RadiosSummary) -> BluetoothState {
    let (adapter_present, enabled, adapter_name) =
        radios.bluetooth.clone().unwrap_or((false, false, String::new()));

    let mut raw_entries = Vec::new();
    if adapter_present && enabled {
        if let Ok(sel) = BluetoothDevice::GetDeviceSelectorFromPairingState(true) {
            collect_bluetooth_aep(&sel, false, &mut raw_entries);
        }
        if let Ok(sel) = BluetoothLEDevice::GetDeviceSelectorFromPairingState(true) {
            collect_bluetooth_aep(&sel, true, &mut raw_entries);
        }
    }

    BluetoothState {
        adapter_present,
        enabled,
        adapter_name,
        devices: dedup_and_sort_bt_devices(raw_entries),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup_and_sort_wifi_networks_keeps_strongest_and_orders_correctly() {
        let input = vec![
            WifiNetworkInfo {
                ssid: "CafeGuest".into(),
                signal_percent: 45,
                secured: false,
                connected: false,
                has_profile: false,
                profile_name: String::new(),
            },
            WifiNetworkInfo {
                ssid: "OfficeNet".into(),
                signal_percent: 62,
                secured: true,
                connected: false,
                has_profile: true,
                profile_name: "OfficeNet".into(),
            },
            WifiNetworkInfo {
                ssid: "Home5G".into(),
                signal_percent: 40,
                secured: true,
                connected: false,
                has_profile: false,
                profile_name: String::new(),
            },
            WifiNetworkInfo {
                ssid: "Home5G".into(),
                signal_percent: 88,
                secured: true,
                connected: true,
                has_profile: true,
                profile_name: "Home5G".into(),
            },
            WifiNetworkInfo {
                ssid: "   ".into(),
                signal_percent: 99,
                secured: false,
                connected: false,
                has_profile: false,
                profile_name: String::new(),
            },
        ];

        let out = dedup_and_sort_wifi_networks(input);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].ssid, "Home5G");
        assert!(out[0].connected);
        assert_eq!(out[0].signal_percent, 88);
        assert_eq!(out[1].ssid, "OfficeNet");
        assert!(out[1].has_profile);
        assert_eq!(out[2].ssid, "CafeGuest");
    }

    #[test]
    fn dedup_and_sort_bt_devices_merges_container_and_sorts_connected_first() {
        let entries = vec![
            (
                "c1".into(),
                BluetoothDeviceInfo {
                    id: "ble_1".into(),
                    name: "MX Master 3S".into(),
                    connected: false,
                    is_ble: true,
                },
            ),
            (
                "c1".into(),
                BluetoothDeviceInfo {
                    id: "bt_1".into(),
                    name: "MX Master 3S".into(),
                    connected: true,
                    is_ble: false,
                },
            ),
            (
                "c2".into(),
                BluetoothDeviceInfo {
                    id: "bt_2".into(),
                    name: "Alpha Buds".into(),
                    connected: false,
                    is_ble: false,
                },
            ),
        ];

        let out = dedup_and_sort_bt_devices(entries);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].name, "MX Master 3S");
        assert!(out[0].connected);
        assert!(!out[0].is_ble);
        assert_eq!(out[1].name, "Alpha Buds");
        assert!(!out[1].connected);
    }

    #[test]
    fn resolve_primary_network_prefers_ethernet_then_wifi_then_disconnected() {
        let eth_up = EthernetInfo {
            interface_name: "Ethernet".into(),
            description: "Realtek PCIe".into(),
            connected: true,
            ipv4: Some("192.168.1.50".into()),
            link_speed_mbps: Some(1000),
        };
        let eth_down = EthernetInfo {
            connected: false,
            ..eth_up.clone()
        };
        let wifi_on = WifiState {
            adapter_present: true,
            enabled: true,
            connected_ssid: Some("Home5G".into()),
            ..Default::default()
        };
        let wifi_off = WifiState::default();

        assert_eq!(
            resolve_primary_network(Some(&eth_up), &wifi_on),
            NetworkKind::Ethernet
        );
        assert_eq!(
            resolve_primary_network(Some(&eth_down), &wifi_on),
            NetworkKind::Wifi
        );
        assert_eq!(
            resolve_primary_network(None, &wifi_on),
            NetworkKind::Wifi
        );
        assert_eq!(
            resolve_primary_network(Some(&eth_down), &wifi_off),
            NetworkKind::Disconnected
        );
    }

    #[test]
    fn parse_public_ip_response_validates_public_ipv4_only() {
        assert_eq!(
            parse_public_ip_response("  84.120.45.19\n"),
            Some("84.120.45.19".to_string())
        );
        assert_eq!(parse_public_ip_response("192.168.1.50"), None);
        assert_eq!(parse_public_ip_response("10.0.0.1"), None);
        assert_eq!(parse_public_ip_response("127.0.0.1"), None);
        assert_eq!(parse_public_ip_response("169.254.1.2"), None);
        assert_eq!(parse_public_ip_response("<html>error</html>"), None);
        assert_eq!(parse_public_ip_response(""), None);
    }
}
