use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use crate::config::MiniGlassConfig;

const WEATHER_TTL_SECS: u64 = 15 * 60;
const ERROR_RETRY_SECS: u64 = 60;
const MAX_WEATHER_RESPONSE_BYTES: u64 = 512 * 1024;
const IP_GEO_ENDPOINTS: &[&str] = &[
    "https://ipapi.co/json/",
    "https://get.geojs.io/v1/ip/geo.json",
];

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
pub struct HourlyForecast {
    pub hour_label: String,
    pub temperature: f32,
    pub condition: WeatherCondition,
    pub is_day: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyForecast {
    pub day_label: String,
    pub condition: WeatherCondition,
    pub temp_max: f32,
    pub temp_min: f32,
    pub precip_prob: u8,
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
    #[serde(default)]
    pub hourly: Vec<HourlyForecast>,
    #[serde(default)]
    pub daily: Vec<DailyForecast>,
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
            hourly: Vec::new(),
            daily: Vec::new(),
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
                // Load disk cache off the caller/UI thread before processing jobs.
                let disk = load_disk_cache();
                {
                    let mut guard = worker_store.lock();
                    guard.disk_loaded = true;
                    if guard.snapshot.is_none() {
                        guard.snapshot = disk;
                    }
                }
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
            return guard.snapshot.clone().unwrap_or_default();
        }

        let needs_refresh = match &guard.snapshot {
            None => true,
            Some(snap) => {
                !snap.query_city.eq_ignore_ascii_case(&clean_city)
                    || snap.fahrenheit != fahrenheit
                    || snap.daily.is_empty()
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

fn deserialize_opt_f64_or_str<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum NumOrStr {
        Num(f64),
        Str(String),
    }
    let opt = Option::<NumOrStr>::deserialize(deserializer)?;
    Ok(opt.and_then(|v| match v {
        NumOrStr::Num(n) => Some(n),
        NumOrStr::Str(s) => s.trim().parse::<f64>().ok(),
    }))
}

#[derive(Debug, Deserialize)]
struct IpGeoResponse {
    city: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_f64_or_str")]
    latitude: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_opt_f64_or_str")]
    longitude: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_opt_f64_or_str")]
    lat: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_opt_f64_or_str")]
    lon: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoResponse {
    current: Option<OpenMeteoCurrent>,
    hourly: Option<OpenMeteoHourly>,
    daily: Option<OpenMeteoDaily>,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoCurrent {
    time: Option<String>,
    temperature_2m: f32,
    apparent_temperature: Option<f32>,
    relative_humidity_2m: Option<f32>,
    weather_code: i32,
    is_day: Option<i32>,
    wind_speed_10m: Option<f32>,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoHourly {
    #[serde(default)]
    time: Vec<String>,
    #[serde(default)]
    temperature_2m: Vec<f32>,
    #[serde(default)]
    weather_code: Vec<i32>,
    #[serde(default)]
    is_day: Vec<i32>,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoDaily {
    #[serde(default)]
    time: Vec<String>,
    #[serde(default)]
    weather_code: Vec<i32>,
    #[serde(default)]
    temperature_2m_max: Vec<f32>,
    #[serde(default)]
    temperature_2m_min: Vec<f32>,
    #[serde(default)]
    precipitation_probability_max: Vec<Option<f32>>,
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

fn read_json_bounded<T: serde::de::DeserializeOwned>(
    resp: ureq::Response,
    max_bytes: u64,
) -> Option<T> {
    let reader = resp.into_reader().take(max_bytes);
    serde_json::from_reader(reader).ok()
}

fn resolve_coords(agent: &ureq::Agent, city: &str) -> Option<(f64, f64, String)> {
    if !city.trim().is_empty() {
        let url = format!(
            "https://geocoding-api.open-meteo.com/v1/search?name={}&count=1&language=en&format=json",
            url_encode_component(city.trim())
        );
        if let Ok(resp) = agent.get(&url).call() {
            if let Some(geo) = read_json_bounded::<GeocodeResponse>(resp, MAX_WEATHER_RESPONSE_BYTES)
            {
                if let Some(first) = geo.results.and_then(|v| v.into_iter().next()) {
                    return Some((first.latitude, first.longitude, first.name));
                }
            }
        }
        return None;
    }

    for ip_url in IP_GEO_ENDPOINTS {
        if let Ok(resp) = agent.get(ip_url).call() {
            if let Some(ip) = read_json_bounded::<IpGeoResponse>(resp, MAX_WEATHER_RESPONSE_BYTES) {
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

fn format_day_label(iso_date: &str, idx: usize) -> String {
    if idx == 0 {
        return "Today".into();
    }
    let parts: Vec<i32> = iso_date
        .split('-')
        .filter_map(|p| p.parse::<i32>().ok())
        .collect();
    if parts.len() == 3 {
        let (mut y, m, d) = (parts[0], parts[1], parts[2]);
        const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        if (1..=12).contains(&m) {
            if m < 3 {
                y -= 1;
            }
            let dow = (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d).rem_euclid(7);
            const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
            return NAMES[dow as usize].into();
        }
    }
    iso_date.to_string()
}

fn parse_open_meteo_current(
    json: &str,
    location: String,
    query_city: String,
    fahrenheit: bool,
) -> Option<WeatherSnapshot> {
    let parsed: OpenMeteoResponse = serde_json::from_str(json).ok()?;
    let cur = parsed.current?;

    let mut hourly = Vec::new();
    if let Some(h) = parsed.hourly {
        let cur_hour_prefix = cur
            .time
            .as_deref()
            .and_then(|t| t.get(..13))
            .unwrap_or("");
        let start_idx = if !cur_hour_prefix.is_empty() {
            h.time
                .iter()
                .position(|t| t.as_str() >= cur_hour_prefix)
                .unwrap_or(0)
        } else {
            0
        };
        let end_idx = (start_idx + 8).min(h.time.len());
        for i in start_idx..end_idx {
            let Some(&temp) = h.temperature_2m.get(i) else {
                break;
            };
            let code = h.weather_code.get(i).copied().unwrap_or(cur.weather_code);
            let day_flag = h.is_day.get(i).copied().unwrap_or(1) != 0;
            let hour_label = h.time[i]
                .split_once('T')
                .map(|(_, hh)| hh.to_string())
                .unwrap_or_else(|| h.time[i].clone());
            hourly.push(HourlyForecast {
                hour_label,
                temperature: temp,
                condition: WeatherCondition::from_wmo_code(code),
                is_day: day_flag,
            });
        }
    }

    let mut daily = Vec::new();
    if let Some(d) = parsed.daily {
        let count = d.time.len().min(5);
        for i in 0..count {
            let (Some(&tmax), Some(&tmin)) = (d.temperature_2m_max.get(i), d.temperature_2m_min.get(i))
            else {
                break;
            };
            let code = d.weather_code.get(i).copied().unwrap_or(cur.weather_code);
            let precip = d
                .precipitation_probability_max
                .get(i)
                .and_then(|v| *v)
                .unwrap_or(0.0)
                .clamp(0.0, 100.0) as u8;
            daily.push(DailyForecast {
                day_label: format_day_label(&d.time[i], i),
                condition: WeatherCondition::from_wmo_code(code),
                temp_max: tmax,
                temp_min: tmin,
                precip_prob: precip,
            });
        }
    }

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
        hourly,
        daily,
    })
}

fn fetch_weather(city: &str, fahrenheit: bool) -> Option<WeatherSnapshot> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(4))
        .user_agent(concat!("MiniGlass/", env!("CARGO_PKG_VERSION")))
        .build();

    let (lat, lon, loc_name) = resolve_coords(&agent, city)?;
    let unit = if fahrenheit { "fahrenheit" } else { "celsius" };
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat:.4}&longitude={lon:.4}&current=temperature_2m,apparent_temperature,relative_humidity_2m,weather_code,is_day,wind_speed_10m&hourly=temperature_2m,weather_code,is_day&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max&forecast_days=5&temperature_unit={unit}&timezone=auto"
    );
    let resp = agent.get(&url).call().ok()?;
    let mut body = String::new();
    resp.into_reader()
        .take(MAX_WEATHER_RESPONSE_BYTES)
        .read_to_string(&mut body)
        .ok()?;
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

    #[test]
    fn parse_open_meteo_extracts_night_hourly_and_daily_forecasts() {
        let sample = r#"{
            "current": {
                "time": "2026-12-02T21:15",
                "temperature_2m": 8.2,
                "apparent_temperature": 6.4,
                "relative_humidity_2m": 78,
                "weather_code": 3,
                "is_day": 0,
                "wind_speed_10m": 14.0
            },
            "hourly": {
                "time": ["2026-12-02T20:00", "2026-12-02T21:00", "2026-12-02T22:00", "2026-12-02T23:00"],
                "temperature_2m": [9.0, 8.2, 7.5, 6.8],
                "weather_code": [2, 3, 2, 0],
                "is_day": [0, 0, 0, 0]
            },
            "daily": {
                "time": ["2026-12-02", "2026-12-03", "2026-12-04"],
                "weather_code": [3, 61, 0],
                "temperature_2m_max": [11.0, 12.0, 14.5],
                "temperature_2m_min": [5.0, 6.0, 4.0],
                "precipitation_probability_max": [10, 75, 0]
            }
        }"#;
        let snap = parse_open_meteo_current(sample, "Madrid".into(), "Madrid".into(), false)
            .expect("should parse full open-meteo forecast");
        assert!(!snap.is_day);
        assert_eq!(snap.hourly.len(), 3);
        assert_eq!(snap.hourly[0].hour_label, "21:00");
        assert!(!snap.hourly[0].is_day);
        assert_eq!(snap.daily.len(), 3);
        assert_eq!(snap.daily[0].day_label, "Today");
        assert_eq!(snap.daily[1].day_label, "Thu");
        assert_eq!(snap.daily[1].precip_prob, 75);
    }

    #[test]
    fn geolocation_endpoints_use_https_only() {
        assert!(!IP_GEO_ENDPOINTS.is_empty());
        for url in IP_GEO_ENDPOINTS {
            assert!(
                url.starts_with("https://"),
                "expected HTTPS geolocation endpoint, got {url}"
            );
            assert!(
                !url.contains("http://"),
                "unexpected plaintext HTTP endpoint: {url}"
            );
        }
    }

    #[test]
    fn ip_geo_response_parses_numeric_and_string_coords() {
        let num_json = r#"{"city":"Madrid","latitude":40.4168,"longitude":-3.7038}"#;
        let parsed: IpGeoResponse = serde_json::from_str(num_json).unwrap();
        assert_eq!(parsed.latitude, Some(40.4168));
        assert_eq!(parsed.longitude, Some(-3.7038));

        let str_json = r#"{"city":"Seattle","latitude":"47.6062","longitude":"-122.3321"}"#;
        let parsed_str: IpGeoResponse = serde_json::from_str(str_json).unwrap();
        assert_eq!(parsed_str.latitude, Some(47.6062));
        assert_eq!(parsed_str.longitude, Some(-122.3321));
    }
}
