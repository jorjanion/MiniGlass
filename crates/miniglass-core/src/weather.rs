use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use crate::config::MiniGlassConfig;

const WEATHER_TTL_SECS: u64 = 15 * 60;
const ERROR_RETRY_SECS: u64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WeatherCondition {
    #[default]
    Clear,
    PartlyCloudy,
    Cloudy,
    Fog,
    Drizzle,
    Rain,
    Snow,
    Thunderstorm,
}

impl WeatherCondition {
    pub fn from_wmo_code(code: i32) -> Self {
        match code {
            0 => Self::Clear,
            1 | 2 => Self::PartlyCloudy,
            3 => Self::Cloudy,
            45 | 48 => Self::Fog,
            51 | 53 | 55 | 56 | 57 => Self::Drizzle,
            61 | 63 | 65 | 66 | 67 | 80 | 81 | 82 => Self::Rain,
            71 | 73 | 75 | 77 | 85 | 86 => Self::Snow,
            95 | 96 | 99 => Self::Thunderstorm,
            _ => Self::PartlyCloudy,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Clear => "Clear",
            Self::PartlyCloudy => "Partly Cloudy",
            Self::Cloudy => "Cloudy",
            Self::Fog => "Fog",
            Self::Drizzle => "Drizzle",
            Self::Rain => "Rain",
            Self::Snow => "Snow",
            Self::Thunderstorm => "Storm",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeatherSnapshot {
    pub available: bool,
    pub temperature: f32,
    pub apparent_temperature: f32,
    pub humidity: u8,
    pub wind_kmh: f32,
    pub condition: WeatherCondition,
    pub is_day: bool,
    pub fahrenheit: bool,
    pub location: String,
    pub query_city: String,
    pub fetched_epoch_secs: u64,
}

impl Default for WeatherSnapshot {
    fn default() -> Self {
        Self {
            available: false,
            temperature: 0.0,
            apparent_temperature: 0.0,
            humidity: 0,
            wind_kmh: 0.0,
            condition: WeatherCondition::Clear,
            is_day: true,
            fahrenheit: false,
            location: String::new(),
            query_city: String::new(),
            fetched_epoch_secs: 0,
        }
    }
}

impl WeatherSnapshot {
    pub fn temp_label(&self) -> String {
        if !self.available {
            return "--°".into();
        }
        let unit = if self.fahrenheit { "F" } else { "C" };
        format!("{}°{}", self.temperature.round() as i32, unit)
    }

    pub fn compact_temp_label(&self) -> String {
        if !self.available {
            return "--°".into();
        }
        format!("{}°", self.temperature.round() as i32)
    }
}

struct WeatherJob {
    city: String,
    fahrenheit: bool,
}

#[derive(Default)]
struct WeatherStore {
    snapshot: Option<WeatherSnapshot>,
    in_flight: bool,
    last_attempt_epoch: u64,
    disk_loaded: bool,
}

#[derive(Clone)]
pub struct WeatherService {
    store: Arc<Mutex<WeatherStore>>,
    tx: mpsc::Sender<WeatherJob>,
}

impl Default for WeatherService {
    fn default() -> Self {
        Self::new()
    }
}

impl WeatherService {
    pub fn new() -> Self {
        let store = Arc::new(Mutex::new(WeatherStore::default()));
        let (tx, rx) = mpsc::channel::<WeatherJob>();
        let worker_store = store.clone();
        let _ = std::thread::Builder::new()
            .name("miniglass-weather".into())
            .spawn(move || {
                while let Ok(mut job) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        job = newer;
                    }
                    let fetched = fetch_weather(&job.city, job.fahrenheit);
                    let mut guard = worker_store.lock();
                    guard.in_flight = false;
                    guard.last_attempt_epoch = now_epoch_secs();
                    if let Some(snap) = fetched {
                        save_disk_cache(&snap);
                        guard.snapshot = Some(snap);
                    }
                }
            });

        Self { store, tx }
    }

    /// Non-blocking poll of current weather. Triggers an async Open-Meteo fetch if stale/missing.
    pub fn poll(&self, city: &str, fahrenheit: bool) -> WeatherSnapshot {
        let clean_city = city.trim().to_string();
        let now = now_epoch_secs();
        let mut guard = self.store.lock();

        if !guard.disk_loaded {
            guard.disk_loaded = true;
            if let Some(disk) = load_disk_cache() {
                if disk.query_city.eq_ignore_ascii_case(&clean_city)
                    && disk.fahrenheit == fahrenheit
                {
                    guard.snapshot = Some(disk);
                }
            }
        }

        let needs_refresh = match &guard.snapshot {
            None => true,
            Some(snap) => {
                !snap.query_city.eq_ignore_ascii_case(&clean_city)
                    || snap.fahrenheit != fahrenheit
                    || now.saturating_sub(snap.fetched_epoch_secs) >= WEATHER_TTL_SECS
            }
        };

        if needs_refresh
            && !guard.in_flight
            && now.saturating_sub(guard.last_attempt_epoch) >= ERROR_RETRY_SECS
        {
            guard.in_flight = true;
            guard.last_attempt_epoch = now;
            let _ = self.tx.send(WeatherJob {
                city: clean_city,
                fahrenheit,
            });
        }

        guard.snapshot.clone().unwrap_or_default()
    }

    pub fn force_refresh(&self, city: &str, fahrenheit: bool) {
        let mut guard = self.store.lock();
        if !guard.in_flight {
            guard.in_flight = true;
            guard.last_attempt_epoch = now_epoch_secs();
            let _ = self.tx.send(WeatherJob {
                city: city.trim().to_string(),
                fahrenheit,
            });
        }
    }
}

#[derive(Debug, Deserialize)]
struct GeocodeResponse {
    results: Option<Vec<GeocodeResult>>,
}

#[derive(Debug, Deserialize)]
struct GeocodeResult {
    name: String,
    latitude: f64,
    longitude: f64,
}

#[derive(Debug, Deserialize)]
struct IpGeoResponse {
    city: Option<String>,
    latitude: Option<f64>,
    longitude: Option<f64>,
    lat: Option<f64>,
    lon: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoResponse {
    current: Option<OpenMeteoCurrent>,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoCurrent {
    temperature_2m: f32,
    apparent_temperature: Option<f32>,
    relative_humidity_2m: Option<f32>,
    weather_code: i32,
    is_day: Option<i32>,
    wind_speed_10m: Option<f32>,
}

fn cache_path() -> PathBuf {
    MiniGlassConfig::config_dir()
        .join("cache")
        .join("weather.json")
}

fn load_disk_cache() -> Option<WeatherSnapshot> {
    let raw = fs::read_to_string(cache_path()).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_disk_cache(snap: &WeatherSnapshot) {
    let path = cache_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(snap) {
        let _ = fs::write(path, json);
    }
}

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn url_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn resolve_coords(agent: &ureq::Agent, city: &str) -> Option<(f64, f64, String)> {
    if !city.trim().is_empty() {
        let url = format!(
            "https://geocoding-api.open-meteo.com/v1/search?name={}&count=1&language=en&format=json",
            url_encode_component(city.trim())
        );
        if let Ok(resp) = agent.get(&url).call() {
            if let Ok(geo) = resp.into_json::<GeocodeResponse>() {
                if let Some(first) = geo.results.and_then(|v| v.into_iter().next()) {
                    return Some((first.latitude, first.longitude, first.name));
                }
            }
        }
        return None;
    }

    for ip_url in [
        "https://ipapi.co/json/",
        "http://ip-api.com/json/?fields=city,lat,lon",
    ] {
        if let Ok(resp) = agent.get(ip_url).call() {
            if let Ok(ip) = resp.into_json::<IpGeoResponse>() {
                let lat = ip.latitude.or(ip.lat);
                let lon = ip.longitude.or(ip.lon);
                if let (Some(la), Some(lo)) = (lat, lon) {
                    return Some((la, lo, ip.city.unwrap_or_else(|| "Local".into())));
                }
            }
        }
    }
    None
}

fn parse_open_meteo_current(
    json: &str,
    location: String,
    query_city: String,
    fahrenheit: bool,
) -> Option<WeatherSnapshot> {
    let parsed: OpenMeteoResponse = serde_json::from_str(json).ok()?;
    let cur = parsed.current?;
    Some(WeatherSnapshot {
        available: true,
        temperature: cur.temperature_2m,
        apparent_temperature: cur.apparent_temperature.unwrap_or(cur.temperature_2m),
        humidity: cur.relative_humidity_2m.unwrap_or(0.0).clamp(0.0, 100.0) as u8,
        wind_kmh: cur.wind_speed_10m.unwrap_or(0.0),
        condition: WeatherCondition::from_wmo_code(cur.weather_code),
        is_day: cur.is_day.unwrap_or(1) != 0,
        fahrenheit,
        location,
        query_city,
        fetched_epoch_secs: now_epoch_secs(),
    })
}

fn fetch_weather(city: &str, fahrenheit: bool) -> Option<WeatherSnapshot> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(4))
        .user_agent("MiniGlass/0.1.0")
        .build();

    let (lat, lon, loc_name) = resolve_coords(&agent, city)?;
    let unit = if fahrenheit { "fahrenheit" } else { "celsius" };
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.4}&longitude={lon:.4}&current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,is_day,wind_speed_10m&temperature_unit={unit}&timezone=auto"
    );
    let resp = agent.get(&url).call().ok()?;
    let body = resp.into_string().ok()?;
    parse_open_meteo_current(&body, loc_name, city.trim().to_string(), fahrenheit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wmo_codes_map_to_expected_conditions() {
        assert_eq!(WeatherCondition::from_wmo_code(0), WeatherCondition::Clear);
        assert_eq!(
            WeatherCondition::from_wmo_code(2),
            WeatherCondition::PartlyCloudy
        );
        assert_eq!(WeatherCondition::from_wmo_code(63), WeatherCondition::Rain);
        assert_eq!(WeatherCondition::from_wmo_code(75), WeatherCondition::Snow);
        assert_eq!(
            WeatherCondition::from_wmo_code(95),
            WeatherCondition::Thunderstorm
        );
    }

    #[test]
    fn parse_open_meteo_current_extracts_fields() {
        let sample = r#"{
            "current": {
                "temperature_2m": 21.4,
                "apparent_temperature": 20.8,
                "relative_humidity_2m": 54,
                "weather_code": 2,
                "is_day": 1,
                "wind_speed_10m": 12.5
            }
        }"#;
        let snap = parse_open_meteo_current(sample, "Madrid".into(), "Madrid".into(), false)
            .expect("should parse open-meteo payload");
        assert!(snap.available);
        assert_eq!(snap.location, "Madrid");
        assert_eq!(snap.condition, WeatherCondition::PartlyCloudy);
        assert_eq!(snap.compact_temp_label(), "21°");
        assert_eq!(snap.temp_label(), "21°C");
    }
}
