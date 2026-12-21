use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    Auto,
    En,
    Es,
    Fr,
    Pt,
    De,
    It,
    Zh,
    Ja,
    Ko,
    Ru,
}

impl Language {
    pub fn all() -> [Self; 11] {
        [
            Self::Auto,
            Self::En,
            Self::Es,
            Self::Fr,
            Self::Pt,
            Self::De,
            Self::It,
            Self::Zh,
            Self::Ja,
            Self::Ko,
            Self::Ru,
        ]
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::En => "English",
            Self::Es => "Español",
            Self::Fr => "Français",
            Self::Pt => "Português",
            Self::De => "Deutsch",
            Self::It => "Italiano",
            Self::Zh => "中文",
            Self::Ja => "日本語",
            Self::Ko => "한국어",
            Self::Ru => "Русский",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::En => "en",
            Self::Es => "es",
            Self::Fr => "fr",
            Self::Pt => "pt",
            Self::De => "de",
            Self::It => "it",
            Self::Zh => "zh",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Ru => "ru",
        }
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

pub fn language_from_primary_lang_id(primary_lang_id: u16) -> Language {
    match primary_lang_id & 0x03FF {
        0x0A => Language::Es,
        0x0C => Language::Fr,
        0x16 => Language::Pt,
        0x07 => Language::De,
        0x10 => Language::It,
        0x04 => Language::Zh,
        0x11 => Language::Ja,
        0x12 => Language::Ko,
        0x19 => Language::Ru,
        _ => Language::En,
    }
}

pub fn resolve_language(lang: Language) -> Language {
    if lang != Language::Auto {
        return lang;
    }
    #[cfg(windows)]
    {
        static SYSTEM_LANG_ID: OnceLock<u16> = OnceLock::new();
        let lang_id = *SYSTEM_LANG_ID.get_or_init(|| unsafe { GetUserDefaultUILanguage() });
        language_from_primary_lang_id(lang_id & 0x03FF)
    }
    #[cfg(not(windows))]
    {
        Language::En
    }
}

fn parse_table(raw: &'static str) -> HashMap<String, String> {
    serde_json::from_str(raw).expect("embedded i18n JSON must be a valid string map")
}

fn table_for(lang: Language) -> &'static HashMap<String, String> {
    static EN: OnceLock<HashMap<String, String>> = OnceLock::new();
    static ES: OnceLock<HashMap<String, String>> = OnceLock::new();
    static FR: OnceLock<HashMap<String, String>> = OnceLock::new();
    static PT: OnceLock<HashMap<String, String>> = OnceLock::new();
    static DE: OnceLock<HashMap<String, String>> = OnceLock::new();
    static IT: OnceLock<HashMap<String, String>> = OnceLock::new();
    static ZH: OnceLock<HashMap<String, String>> = OnceLock::new();
    static JA: OnceLock<HashMap<String, String>> = OnceLock::new();
    static KO: OnceLock<HashMap<String, String>> = OnceLock::new();
    static RU: OnceLock<HashMap<String, String>> = OnceLock::new();

    match lang {
        Language::Auto | Language::En => {
            EN.get_or_init(|| parse_table(include_str!("../../../assets/i18n/en.json")))
        }
        Language::Es => {
            ES.get_or_init(|| parse_table(include_str!("../../../assets/i18n/es.json")))
        }
        Language::Fr => {
            FR.get_or_init(|| parse_table(include_str!("../../../assets/i18n/fr.json")))
        }
        Language::Pt => {
            PT.get_or_init(|| parse_table(include_str!("../../../assets/i18n/pt.json")))
        }
        Language::De => {
            DE.get_or_init(|| parse_table(include_str!("../../../assets/i18n/de.json")))
        }
        Language::It => {
            IT.get_or_init(|| parse_table(include_str!("../../../assets/i18n/it.json")))
        }
        Language::Zh => {
            ZH.get_or_init(|| parse_table(include_str!("../../../assets/i18n/zh.json")))
        }
        Language::Ja => {
            JA.get_or_init(|| parse_table(include_str!("../../../assets/i18n/ja.json")))
        }
        Language::Ko => {
            KO.get_or_init(|| parse_table(include_str!("../../../assets/i18n/ko.json")))
        }
        Language::Ru => {
            RU.get_or_init(|| parse_table(include_str!("../../../assets/i18n/ru.json")))
        }
    }
}

fn intern_missing_key(key: &str) -> &'static str {
    static FALLBACK_CACHE: OnceLock<RwLock<HashMap<String, &'static str>>> = OnceLock::new();
    let cache = FALLBACK_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some(&existing) = cache.read().get(key) {
        return existing;
    }
    let mut guard = cache.write();
    if let Some(&existing) = guard.get(key) {
        return existing;
    }
    if guard.len() >= 1024 {
        return "";
    }
    let leaked: &'static str = Box::leak(key.to_string().into_boxed_str());
    guard.insert(key.to_string(), leaked);
    leaked
}

/// Looks up a localized string for `lang` and `key`, falling back to English and then `key`.
pub fn tr(lang: Language, key: &str) -> &'static str {
    let resolved = resolve_language(lang);
    if let Some(val) = table_for(resolved).get(key) {
        return val.as_str();
    }
    if resolved != Language::En {
        if let Some(val) = table_for(Language::En).get(key) {
            return val.as_str();
        }
    }
    intern_missing_key(key)
}

/// Returns the localized short month name for `month` in `1..=12`.
pub fn month_short_name(lang: Language, month: u16) -> &'static str {
    let key = match month {
        1 => "month_1",
        2 => "month_2",
        3 => "month_3",
        4 => "month_4",
        5 => "month_5",
        6 => "month_6",
        7 => "month_7",
        8 => "month_8",
        9 => "month_9",
        10 => "month_10",
        11 => "month_11",
        12 => "month_12",
        _ => return "",
    };
    tr(lang, key)
}

/// Returns the localized short weekday name for `dow` in `0..=6` (Sun..Sat).
pub fn weekday_short_name(lang: Language, dow: u16) -> &'static str {
    let key = match dow {
        0 => "dow_0",
        1 => "dow_1",
        2 => "dow_2",
        3 => "dow_3",
        4 => "dow_4",
        5 => "dow_5",
        6 => "dow_6",
        _ => return "",
    };
    tr(lang, key)
}

/// Truncates `s` safely on UTF-8 character boundaries to at most `max_chars` Unicode scalar values.
pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const CONCRETE_LANGUAGES: [Language; 10] = [
        Language::En,
        Language::Es,
        Language::Fr,
        Language::Pt,
        Language::De,
        Language::It,
        Language::Zh,
        Language::Ja,
        Language::Ko,
        Language::Ru,
    ];

    #[test]
    fn all_ten_languages_have_exact_key_parity_and_non_empty_values() {
        let en = table_for(Language::En);
        assert!(!en.is_empty());
        let en_keys: BTreeSet<&str> = en.keys().map(String::as_str).collect();

        for lang in CONCRETE_LANGUAGES {
            let tbl = table_for(lang);
            let keys: BTreeSet<&str> = tbl.keys().map(String::as_str).collect();
            let missing: Vec<&str> = en_keys.difference(&keys).copied().collect();
            let extra: Vec<&str> = keys.difference(&en_keys).copied().collect();
            assert!(
                missing.is_empty() && extra.is_empty(),
                "language {:?} key mismatch: missing={missing:?}, extra={extra:?}",
                lang
            );
            for (k, v) in tbl {
                assert!(
                    !v.trim().is_empty(),
                    "language {:?} has empty value for key '{k}'",
                    lang
                );
            }
        }
    }

    #[test]
    fn months_and_weekdays_are_localized_across_all_languages() {
        for lang in CONCRETE_LANGUAGES {
            for m in 1..=12 {
                let s = month_short_name(lang, m);
                assert!(!s.is_empty(), "missing month {m} for {lang:?}");
            }
            assert_eq!(month_short_name(lang, 0), "");
            assert_eq!(month_short_name(lang, 13), "");

            for d in 0..=6 {
                let s = weekday_short_name(lang, d);
                assert!(!s.is_empty(), "missing dow {d} for {lang:?}");
            }
            assert_eq!(weekday_short_name(lang, 7), "");
        }
    }

    #[test]
    fn language_enum_metadata_and_primary_lang_id_mapping() {
        assert_eq!(Language::all().len(), 11);
        assert_eq!(Language::Auto.display_name(), "Auto");
        assert_eq!(Language::En.display_name(), "English");
        assert_eq!(Language::Es.display_name(), "Español");
        assert_eq!(Language::Fr.display_name(), "Français");
        assert_eq!(Language::Pt.display_name(), "Português");
        assert_eq!(Language::De.display_name(), "Deutsch");
        assert_eq!(Language::It.display_name(), "Italiano");
        assert_eq!(Language::Zh.display_name(), "中文");
        assert_eq!(Language::Ja.display_name(), "日本語");
        assert_eq!(Language::Ko.display_name(), "한국어");
        assert_eq!(Language::Ru.display_name(), "Русский");

        assert_eq!(language_from_primary_lang_id(0x0A), Language::Es);
        assert_eq!(language_from_primary_lang_id(0x0C), Language::Fr);
        assert_eq!(language_from_primary_lang_id(0x16), Language::Pt);
        assert_eq!(language_from_primary_lang_id(0x07), Language::De);
        assert_eq!(language_from_primary_lang_id(0x10), Language::It);
        assert_eq!(language_from_primary_lang_id(0x04), Language::Zh);
        assert_eq!(language_from_primary_lang_id(0x11), Language::Ja);
        assert_eq!(language_from_primary_lang_id(0x12), Language::Ko);
        assert_eq!(language_from_primary_lang_id(0x19), Language::Ru);
        assert_eq!(language_from_primary_lang_id(0x09), Language::En);
        assert_eq!(language_from_primary_lang_id(0xFF), Language::En);
        // Sublanguage bits should be masked off cleanly (e.g. es-ES = 0x0C0A)
        assert_eq!(language_from_primary_lang_id(0x0C0A), Language::Es);
        assert_eq!(language_from_primary_lang_id(0x0804), Language::Zh);
        assert_eq!(resolve_language(Language::Ja), Language::Ja);
    }

    #[test]
    fn tr_fallback_and_utf8_truncation_safety() {
        assert_eq!(tr(Language::En, "settings.title"), "MiniGlass Settings");
        assert_eq!(tr(Language::Es, "settings.title"), "Ajustes de MiniGlass");
        assert_eq!(tr(Language::Zh, "settings.title"), "MiniGlass 设置");
        assert_eq!(tr(Language::Ja, "settings.title"), "MiniGlass 設定");
        assert_eq!(tr(Language::Ko, "settings.title"), "MiniGlass 설정");
        assert_eq!(tr(Language::Ru, "settings.title"), "Настройки MiniGlass");
        assert_eq!(tr(Language::En, "nonexistent.i18n.key"), "nonexistent.i18n.key");

        let samples = [
            ("液态玻璃桌面套件测试", 5),
            ("ミニグラス設定画面プレビュー", 6),
            ("미니글래스 데스크톱 설정", 6),
            ("Настройки интерфейса MiniGlass", 10),
        ];
        for (sample, limit) in samples {
            let truncated = truncate_chars(sample, limit);
            assert!(truncated.is_char_boundary(truncated.len()));
            assert_eq!(truncated.chars().count(), limit);
            assert!(truncated.ends_with('…'));
        }

        assert_eq!(truncate_chars("Привет", 10), "Привет");
        assert_eq!(truncate_chars("你好", 2), "你好");
        assert_eq!(truncate_chars("日本語", 1), "…");
        assert_eq!(truncate_chars("한국어", 0), "");
    }
}
