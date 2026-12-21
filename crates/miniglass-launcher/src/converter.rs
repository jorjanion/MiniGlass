use miniglass_core::MiniGlassConfig;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::frecency::now_unix_secs;

const FX_REFRESH_INTERVAL_SECS: u64 = 12 * 3600;
const FX_RETRY_BACKOFF: Duration = Duration::from_secs(5 * 60);
const FX_API_URL: &str = "https://open.er-api.com/v6/latest/USD";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionOutcome {
    pub formatted: String,
    pub raw_value: String,
    pub subtitle: String,
    pub is_currency: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FxRates {
    #[serde(default)]
    pub updated_unix: u64,
    #[serde(default)]
    pub rates: HashMap<String, f64>,
    #[serde(skip)]
    pub is_live: bool,
}

impl Default for FxRates {
    fn default() -> Self {
        Self::offline_default()
    }
}

impl FxRates {
    pub fn offline_default() -> Self {
        let mut rates = HashMap::new();
        for (code, rate) in OFFLINE_USD_RATES {
            rates.insert((*code).to_string(), *rate);
        }
        Self {
            updated_unix: 0,
            rates,
            is_live: false,
        }
    }

    pub fn default_cache_path() -> PathBuf {
        MiniGlassConfig::config_dir().join("fx_rates.json")
    }

    pub fn load_default() -> Self {
        Self::load_from_path(&Self::default_cache_path())
    }

    pub fn load_from_path(path: &Path) -> Self {
        let mut base = Self::offline_default();
        let Ok(raw) = fs::read_to_string(path) else {
            return base;
        };
        if let Ok(cached) = serde_json::from_str::<FxRates>(&raw) {
            for (k, v) in cached.rates {
                if v.is_finite() && v > 0.0 {
                    base.rates.insert(k.to_ascii_uppercase(), v);
                }
            }
            base.updated_unix = cached.updated_unix;
            base.is_live = cached.updated_unix > 0;
        }
        base
    }

    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(path, body)
    }

    pub fn parse_api_json(body: &str, now_unix: u64) -> Option<Self> {
        #[derive(Deserialize)]
        struct ApiPayload {
            rates: HashMap<String, f64>,
        }
        let parsed: ApiPayload = serde_json::from_str(body).ok()?;
        let mut base = Self::offline_default();
        let mut matched_any = false;
        for (code, _) in OFFLINE_USD_RATES {
            if let Some(&rate) = parsed.rates.get(*code) {
                if rate.is_finite() && rate > 0.0 {
                    base.rates.insert((*code).to_string(), rate);
                    matched_any = true;
                }
            }
        }
        if !matched_any {
            return None;
        }
        base.updated_unix = now_unix;
        base.is_live = true;
        Some(base)
    }

    pub fn is_stale(&self, now_unix: u64) -> bool {
        self.updated_unix == 0
            || now_unix.saturating_sub(self.updated_unix) >= FX_REFRESH_INTERVAL_SECS
    }

    pub fn convert(&self, amount: f64, from: &str, to: &str) -> Option<f64> {
        let from_rate = *self.rates.get(from)?;
        let to_rate = *self.rates.get(to)?;
        if from_rate <= 0.0 || to_rate <= 0.0 || !amount.is_finite() {
            return None;
        }
        Some((amount / from_rate) * to_rate)
    }
}

pub struct FxRatesService {
    rates: FxRates,
    rx: Option<mpsc::Receiver<FxRates>>,
    last_attempt_at: Option<Instant>,
}

impl Default for FxRatesService {
    fn default() -> Self {
        Self::new()
    }
}

impl FxRatesService {
    pub fn new() -> Self {
        Self {
            rates: FxRates::load_default(),
            rx: None,
            last_attempt_at: None,
        }
    }

    pub fn rates(&self) -> &FxRates {
        &self.rates
    }

    fn can_attempt_refresh(&self, now_unix: u64, now_instant: Instant) -> bool {
        if self.rx.is_some() || !self.rates.is_stale(now_unix) {
            return false;
        }
        match self.last_attempt_at {
            Some(last) => now_instant.saturating_duration_since(last) >= FX_RETRY_BACKOFF,
            None => true,
        }
    }

    pub fn trigger_refresh_if_stale(&mut self) {
        let now_unix = now_unix_secs();
        let now_instant = Instant::now();
        if !self.can_attempt_refresh(now_unix, now_instant) {
            return;
        }
        self.last_attempt_at = Some(now_instant);
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let cache_path = FxRates::default_cache_path();
        let _ = std::thread::Builder::new()
            .name("miniglass-fx-rates".to_string())
            .spawn(move || {
                if let Some(fresh) = fetch_fx_rates_remote() {
                    let _ = fresh.save_to_path(&cache_path);
                    let _ = tx.send(fresh);
                }
            });
    }

    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else {
            return false;
        };
        match rx.try_recv() {
            Ok(fresh) => {
                self.rates = fresh;
                self.rx = None;
                self.last_attempt_at = None;
                true
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.rx = None;
                false
            }
            Err(mpsc::TryRecvError::Empty) => false,
        }
    }
}

fn fetch_fx_rates_remote() -> Option<FxRates> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(5))
        .user_agent(concat!("MiniGlass/", env!("CARGO_PKG_VERSION")))
        .build();
    let resp = agent.get(FX_API_URL).call().ok()?;
    let body = resp.into_string().ok()?;
    FxRates::parse_api_json(&body, now_unix_secs())
}

const OFFLINE_USD_RATES: &[(&str, f64)] = &[
    ("USD", 1.0),
    ("EUR", 0.92),
    ("GBP", 0.79),
    ("JPY", 154.0),
    ("CNY", 7.24),
    ("BRL", 5.75),
    ("MXN", 19.80),
    ("CAD", 1.39),
    ("AUD", 1.53),
    ("CHF", 0.88),
    ("KRW", 1380.0),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LengthUnit {
    Mm,
    Cm,
    M,
    Km,
    In,
    Ft,
    Yd,
    Mi,
}

impl LengthUnit {
    fn meters(self) -> f64 {
        match self {
            Self::Mm => 0.001,
            Self::Cm => 0.01,
            Self::M => 1.0,
            Self::Km => 1_000.0,
            Self::In => 0.0254,
            Self::Ft => 0.3048,
            Self::Yd => 0.9144,
            Self::Mi => 1_609.344,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Cm => "cm",
            Self::M => "m",
            Self::Km => "km",
            Self::In => "in",
            Self::Ft => "ft",
            Self::Yd => "yd",
            Self::Mi => "mi",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MassUnit {
    Mg,
    G,
    Kg,
    Oz,
    Lb,
}

impl MassUnit {
    fn grams(self) -> f64 {
        match self {
            Self::Mg => 0.001,
            Self::G => 1.0,
            Self::Kg => 1_000.0,
            Self::Oz => 28.349_523_125,
            Self::Lb => 453.592_37,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Mg => "mg",
            Self::G => "g",
            Self::Kg => "kg",
            Self::Oz => "oz",
            Self::Lb => "lb",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TempUnit {
    C,
    F,
    K,
}

impl TempUnit {
    fn label(self) -> &'static str {
        match self {
            Self::C => "°C",
            Self::F => "°F",
            Self::K => "K",
        }
    }

    fn to_celsius(self, v: f64) -> f64 {
        match self {
            Self::C => v,
            Self::F => (v - 32.0) * 5.0 / 9.0,
            Self::K => v - 273.15,
        }
    }

    fn convert_from_celsius(self, c: f64) -> f64 {
        match self {
            Self::C => c,
            Self::F => c * 9.0 / 5.0 + 32.0,
            Self::K => c + 273.15,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DataUnit {
    B,
    Kb,
    Mb,
    Gb,
    Tb,
    Kib,
    Mib,
    Gib,
    Tib,
}

impl DataUnit {
    fn bytes(self) -> f64 {
        match self {
            Self::B => 1.0,
            Self::Kb => 1_000.0,
            Self::Mb => 1_000_000.0,
            Self::Gb => 1_000_000_000.0,
            Self::Tb => 1_000_000_000_000.0,
            Self::Kib => 1_024.0,
            Self::Mib => 1_048_576.0,
            Self::Gib => 1_073_741_824.0,
            Self::Tib => 1_099_511_627_776.0,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::B => "B",
            Self::Kb => "KB",
            Self::Mb => "MB",
            Self::Gb => "GB",
            Self::Tb => "TB",
            Self::Kib => "KiB",
            Self::Mib => "MiB",
            Self::Gib => "GiB",
            Self::Tib => "TiB",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimeUnit {
    Ms,
    S,
    Min,
    H,
    D,
}

impl TimeUnit {
    fn seconds(self) -> f64 {
        match self {
            Self::Ms => 0.001,
            Self::S => 1.0,
            Self::Min => 60.0,
            Self::H => 3_600.0,
            Self::D => 86_400.0,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Ms => "ms",
            Self::S => "s",
            Self::Min => "min",
            Self::H => "h",
            Self::D => "d",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpeedUnit {
    Kmh,
    Mph,
    Ms,
}

impl SpeedUnit {
    fn meters_per_sec(self) -> f64 {
        match self {
            Self::Ms => 1.0,
            Self::Kmh => 1_000.0 / 3_600.0,
            Self::Mph => 1_609.344 / 3_600.0,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Kmh => "km/h",
            Self::Mph => "mph",
            Self::Ms => "m/s",
        }
    }
}

fn parse_length(tok: &str) -> Option<LengthUnit> {
    match tok {
        "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => Some(LengthUnit::Mm),
        "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" => Some(LengthUnit::Cm),
        "m" | "meter" | "meters" | "metre" | "metres" | "metro" | "metros" => Some(LengthUnit::M),
        "km" | "kilometer" | "kilometers" | "kilometre" | "kilometres" | "kilometro"
        | "kilometros" => Some(LengthUnit::Km),
        "in" | "inch" | "inches" | "pulgada" | "pulgadas" => Some(LengthUnit::In),
        "ft" | "foot" | "feet" | "pie" | "pies" => Some(LengthUnit::Ft),
        "yd" | "yard" | "yards" | "yarda" | "yardas" => Some(LengthUnit::Yd),
        "mi" | "mile" | "miles" | "milla" | "millas" => Some(LengthUnit::Mi),
        _ => None,
    }
}

fn parse_mass(tok: &str) -> Option<MassUnit> {
    match tok {
        "mg" | "milligram" | "milligrams" => Some(MassUnit::Mg),
        "g" | "gram" | "grams" | "gramo" | "gramos" => Some(MassUnit::G),
        "kg" | "kilogram" | "kilograms" | "kilo" | "kilos" => Some(MassUnit::Kg),
        "oz" | "ounce" | "ounces" | "onza" | "onzas" => Some(MassUnit::Oz),
        "lb" | "lbs" | "pound" | "pounds" | "libra" | "libras" => Some(MassUnit::Lb),
        _ => None,
    }
}

fn parse_temp(tok: &str) -> Option<TempUnit> {
    let clean = tok.trim_start_matches('°');
    match clean {
        "c" | "celsius" | "centigrade" => Some(TempUnit::C),
        "f" | "fahrenheit" => Some(TempUnit::F),
        "k" | "kelvin" => Some(TempUnit::K),
        _ => None,
    }
}

fn parse_data(tok: &str) -> Option<DataUnit> {
    match tok {
        "b" | "byte" | "bytes" => Some(DataUnit::B),
        "kb" => Some(DataUnit::Kb),
        "mb" => Some(DataUnit::Mb),
        "gb" => Some(DataUnit::Gb),
        "tb" => Some(DataUnit::Tb),
        "kib" => Some(DataUnit::Kib),
        "mib" => Some(DataUnit::Mib),
        "gib" => Some(DataUnit::Gib),
        "tib" => Some(DataUnit::Tib),
        _ => None,
    }
}

fn parse_time(tok: &str) -> Option<TimeUnit> {
    match tok {
        "ms" | "msec" | "millisecond" | "milliseconds" => Some(TimeUnit::Ms),
        "s" | "sec" | "secs" | "second" | "seconds" | "seg" | "segundo" | "segundos" => {
            Some(TimeUnit::S)
        }
        "min" | "mins" | "minute" | "minutes" | "minuto" | "minutos" => Some(TimeUnit::Min),
        "h" | "hr" | "hrs" | "hour" | "hours" | "hora" | "horas" => Some(TimeUnit::H),
        "d" | "day" | "days" | "dia" | "dias" | "día" | "días" => Some(TimeUnit::D),
        _ => None,
    }
}

fn parse_speed(tok: &str) -> Option<SpeedUnit> {
    match tok {
        "kmh" | "km/h" | "kph" => Some(SpeedUnit::Kmh),
        "mph" => Some(SpeedUnit::Mph),
        "ms" | "m/s" | "mps" => Some(SpeedUnit::Ms),
        _ => None,
    }
}

fn parse_currency(tok: &str) -> Option<&'static str> {
    match tok {
        "usd" | "$" | "us$" | "dollar" | "dollars" | "dolar" | "dolares" | "dólar" | "dólares" => {
            Some("USD")
        }
        "eur" | "€" | "euro" | "euros" => Some("EUR"),
        "gbp" | "£" | "sterling" => Some("GBP"),
        "jpy" | "¥" | "yen" => Some("JPY"),
        "cny" | "rmb" | "yuan" => Some("CNY"),
        "brl" | "r$" | "real" | "reais" => Some("BRL"),
        "mxn" | "peso" | "pesos" => Some("MXN"),
        "cad" | "c$" => Some("CAD"),
        "aud" | "a$" => Some("AUD"),
        "chf" => Some("CHF"),
        "krw" | "₩" | "won" => Some("KRW"),
        _ => None,
    }
}

fn split_arrow_connector(raw: &str) -> Option<(&str, &str)> {
    for op in ["->", "=>", "="] {
        if let Some(pos) = raw.find(op) {
            let lhs = raw[..pos].trim();
            let rhs = raw[pos + op.len()..].trim();
            if !lhs.is_empty() && !rhs.is_empty() {
                return Some((lhs, rhs));
            }
        }
    }
    None
}

fn parse_conversion_parts(raw: &str) -> Option<(f64, String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let (lhs_str, rhs_str) = if let Some((l, r)) = split_arrow_connector(trimmed) {
        (l.to_string(), r.to_string())
    } else {
        let words: Vec<&str> = trimmed.split_whitespace().collect();
        if words.len() < 3 {
            return None;
        }
        let connectors = ["to", "in", "en", "a", "into", "as"];
        let mut split_at = None;
        for (idx, word) in words.iter().enumerate().take(words.len() - 1).skip(1) {
            let w = word.to_ascii_lowercase();
            if connectors.contains(&w.as_str()) {
                split_at = Some(idx);
                break;
            }
        }
        let idx = split_at?;
        (words[..idx].join(" "), words[idx + 1..].join(" "))
    };

    let target = rhs_str.trim().to_lowercase();
    if target.is_empty() || target.contains(char::is_whitespace) {
        return None;
    }

    let (amount, source) = parse_amount_and_unit(&lhs_str)?;
    Some((amount, source, target))
}

fn parse_amount_and_unit(lhs: &str) -> Option<(f64, String)> {
    let s = lhs.trim();
    if s.is_empty() {
        return None;
    }

    // Handle leading currency symbol like "$50" or "€100.50" or "£20" or "¥5000" or "₩10000"
    let first_ch = s.chars().next()?;
    if matches!(first_ch, '$' | '€' | '£' | '¥' | '₩') {
        let rest = s[first_ch.len_utf8()..].trim();
        let amount = parse_number(rest)?;
        return Some((amount, first_ch.to_string()));
    }

    // Separate leading number from unit suffix (either space-separated or attached like "72f", "512mb")
    let bytes = s.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let mut saw_digit = false;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.' || bytes[i] == b',') {
        if bytes[i].is_ascii_digit() {
            saw_digit = true;
        }
        i += 1;
    }
    if !saw_digit {
        return None;
    }

    let num_part = s[..i].trim();
    let unit_part = s[i..].trim().to_lowercase();
    if unit_part.is_empty() || unit_part.contains(char::is_whitespace) {
        return None;
    }
    let amount = parse_number(num_part)?;
    Some((amount, unit_part))
}

fn parse_number(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = if trimmed.contains(',') && !trimmed.contains('.') {
        // Distinguish decimal comma (e.g. "12,5") from thousands separator ("1,000")
        let parts: Vec<&str> = trimmed.split(',').collect();
        if parts.len() == 2 && parts[1].len() != 3 {
            trimmed.replace(',', ".")
        } else {
            trimmed.replace(',', "")
        }
    } else {
        trimmed.replace(',', "")
    };
    let val: f64 = normalized.parse().ok()?;
    val.is_finite().then_some(val)
}

fn format_unit_number(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e14 {
        let rounded = v.round() as i64;
        return rounded.to_string();
    }
    let abs = v.abs();
    let raw = if abs > 0.0 && abs < 0.0001 {
        format!("{v:.8}")
    } else {
        format!("{v:.4}")
    };
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

fn format_currency_number(v: f64) -> String {
    let val = if v.abs() < 0.005 { 0.0 } else { v };
    format!("{val:.2}")
}

pub fn convert_query(
    query: &str,
    allow_units: bool,
    allow_currency: bool,
    fx: Option<&FxRates>,
) -> Option<ConversionOutcome> {
    let (amount, src, dst) = parse_conversion_parts(query)?;

    if allow_units {
        // Check speed before time so `ms` paired with `kmh`/`mph` resolves as m/s.
        if let (Some(u_from), Some(u_to)) = (parse_speed(&src), parse_speed(&dst)) {
            let val = amount * u_from.meters_per_sec() / u_to.meters_per_sec();
            return Some(make_unit_outcome(amount, u_from.label(), val, u_to.label()));
        }
        if let (Some(u_from), Some(u_to)) = (parse_length(&src), parse_length(&dst)) {
            let val = amount * u_from.meters() / u_to.meters();
            return Some(make_unit_outcome(amount, u_from.label(), val, u_to.label()));
        }
        if let (Some(u_from), Some(u_to)) = (parse_mass(&src), parse_mass(&dst)) {
            let val = amount * u_from.grams() / u_to.grams();
            return Some(make_unit_outcome(amount, u_from.label(), val, u_to.label()));
        }
        if let (Some(u_from), Some(u_to)) = (parse_temp(&src), parse_temp(&dst)) {
            let val = u_to.convert_from_celsius(u_from.to_celsius(amount));
            return Some(make_unit_outcome(amount, u_from.label(), val, u_to.label()));
        }
        if let (Some(u_from), Some(u_to)) = (parse_data(&src), parse_data(&dst)) {
            let val = amount * u_from.bytes() / u_to.bytes();
            return Some(make_unit_outcome(amount, u_from.label(), val, u_to.label()));
        }
        if let (Some(u_from), Some(u_to)) = (parse_time(&src), parse_time(&dst)) {
            let val = amount * u_from.seconds() / u_to.seconds();
            return Some(make_unit_outcome(amount, u_from.label(), val, u_to.label()));
        }
    }

    if allow_currency {
        if let (Some(c_from), Some(c_to)) = (parse_currency(&src), parse_currency(&dst)) {
            let fallback;
            let table = match fx {
                Some(r) => r,
                None => {
                    fallback = FxRates::offline_default();
                    &fallback
                }
            };
            let val = table.convert(amount, c_from, c_to)?;
            let raw_value = format_currency_number(val);
            let src_fmt = format_unit_number(amount);
            let source_note = if table.is_live {
                "Cached FX rate"
            } else {
                "Offline FX rate"
            };
            return Some(ConversionOutcome {
                formatted: format!("{raw_value} {c_to}"),
                raw_value,
                subtitle: format!("{src_fmt} {c_from} -> {c_to} · {source_note}"),
                is_currency: true,
            });
        }
    }

    None
}

fn make_unit_outcome(
    amount: f64,
    from_label: &str,
    result: f64,
    to_label: &str,
) -> ConversionOutcome {
    let raw_value = format_unit_number(result);
    let src_fmt = format_unit_number(amount);
    ConversionOutcome {
        formatted: format!("{raw_value} {to_label}"),
        raw_value,
        subtitle: format!("{src_fmt} {from_label} -> {to_label} · Copy value"),
        is_currency: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_length_mass_temp_data_time_and_speed() {
        let km = convert_query("10 km to mi", true, true, None).expect("km to mi");
        assert_eq!(km.raw_value, "6.2137");
        assert_eq!(km.formatted, "6.2137 mi");
        assert!(!km.is_currency);

        let temp = convert_query("72f en c", true, true, None).expect("72f en c");
        assert_eq!(temp.raw_value, "22.2222");
        assert_eq!(temp.formatted, "22.2222 °C");

        let freezing = convert_query("0 c -> k", true, true, None).expect("0 c to k");
        assert_eq!(freezing.raw_value, "273.15");

        let data = convert_query("512 mb -> gb", true, true, None).expect("512 mb -> gb");
        assert_eq!(data.raw_value, "0.512");
        assert_eq!(data.formatted, "0.512 GB");

        let bin = convert_query("1024 mib to gib", true, true, None).expect("mib to gib");
        assert_eq!(bin.raw_value, "1");
        assert_eq!(bin.formatted, "1 GiB");

        let mass = convert_query("1 kg to lb", true, true, None).expect("kg to lb");
        assert_eq!(mass.raw_value, "2.2046");

        let time = convert_query("2 h in min", true, true, None).expect("h to min");
        assert_eq!(time.raw_value, "120");

        let speed = convert_query("10 ms to kmh", true, true, None).expect("ms to kmh");
        assert_eq!(speed.raw_value, "36");
        assert_eq!(speed.formatted, "36 km/h");

        let speed2 = convert_query("100 km/h -> mph", true, true, None).expect("kmh to mph");
        assert_eq!(speed2.raw_value, "62.1371");
    }

    #[test]
    fn converts_currencies_offline_and_with_custom_fx_json() {
        let conv = convert_query("100 usd to eur", true, true, None).expect("usd to eur");
        assert!(conv.is_currency);
        assert_eq!(conv.raw_value, "92.00");
        assert_eq!(conv.formatted, "92.00 EUR");

        let sym = convert_query("$50 -> mxn", true, true, None).expect("$ to mxn");
        assert!(sym.is_currency);
        assert_eq!(sym.formatted, "990.00 MXN");

        let json = r#"{"result":"success","rates":{"USD":1.0,"EUR":0.85,"JPY":150.0}}"#;
        let parsed = FxRates::parse_api_json(json, 1_700_000_000).expect("parse fx json");
        assert!(parsed.is_live);
        let live_conv =
            convert_query("100 usd in eur", true, true, Some(&parsed)).expect("live eur");
        assert_eq!(live_conv.raw_value, "85.00");
        assert!(live_conv.subtitle.contains("Cached FX rate"));

        // Respects feature flags
        assert!(convert_query("10 km to mi", false, true, None).is_none());
        assert!(convert_query("100 usd to eur", true, false, None).is_none());
    }

    #[test]
    fn ignores_non_conversion_queries() {
        assert!(convert_query("25*4", true, true, None).is_none());
        assert!(convert_query("chrome", true, true, None).is_none());
        assert!(convert_query("10 km to kg", true, true, None).is_none());
    }

    #[test]
    fn fx_rates_cache_roundtrip() {
        let dir = std::env::temp_dir().join(format!("miniglass_fx_test_{}", std::process::id()));
        let path = dir.join("fx_rates.json");
        let _ = fs::remove_dir_all(&dir);

        let mut fx = FxRates::offline_default();
        fx.updated_unix = 1_700_123_456;
        fx.rates.insert("EUR".into(), 0.91);
        fx.save_to_path(&path).expect("save fx");

        let loaded = FxRates::load_from_path(&path);
        assert!(loaded.is_live);
        assert_eq!(loaded.updated_unix, 1_700_123_456);
        assert!((loaded.rates["EUR"] - 0.91).abs() < 1e-9);
        assert!(loaded.rates.contains_key("KRW"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn fx_rates_service_retries_after_backoff_following_failure() {
        let now_unix = 1_700_000_000;
        let t0 = Instant::now();
        let mut svc = FxRatesService {
            rates: FxRates::offline_default(),
            rx: None,
            last_attempt_at: None,
        };

        // Initial stale state allows a fetch attempt.
        assert!(svc.can_attempt_refresh(now_unix, t0));

        // Simulate a failed fetch: disconnected channel clears rx, keeps last_attempt_at.
        let (tx, rx) = mpsc::channel();
        svc.rx = Some(rx);
        svc.last_attempt_at = Some(t0);
        drop(tx);
        assert!(!svc.poll());
        assert!(svc.rx.is_none());

        // Immediately after failure (and before 5 min backoff), retry is suppressed.
        assert!(!svc.can_attempt_refresh(now_unix, t0));
        assert!(!svc.can_attempt_refresh(now_unix, t0 + FX_RETRY_BACKOFF - Duration::from_secs(1)));

        // Once the retry backoff elapses, a new attempt is permitted.
        assert!(svc.can_attempt_refresh(now_unix, t0 + FX_RETRY_BACKOFF));
    }
}
