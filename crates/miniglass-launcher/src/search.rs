use std::collections::HashSet;
use std::path::Path;

use miniglass_core::audio::AudioOutputDevice;
use miniglass_core::config::LauncherConfig;
use miniglass_core::i18n::{tr, Language};

use crate::apps_index::IndexedApp;
use crate::bookmarks::{parse_bookmark_query, search_bookmarks_slice, BookmarkEntry};
use crate::calculator::{evaluate_expression, format_calc_result};
use crate::clipboard::{format_relative_time, ClipboardHistory};
use crate::converter::{convert_query, FxRates};
use crate::emojis::{parse_emoji_query, search_emojis};
use crate::file_search::{
    known_folders, match_known_folders, match_known_folders_in, FileMatch,
};
use crate::frecency::{app_frecency_key, cmd_frecency_key, now_unix_secs, FrecencyStore};
use crate::quick_actions::{
    parse_audio_query, parse_kill_query, parse_quick_action_results_localized, QuickCommand,
    RunningProcess,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenWindowEntry {
    pub hwnd_raw: isize,
    pub title: String,
    pub exe_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchResultKind {
    Calculator { value: String },
    UnitConversion { formatted: String, raw_value: String },
    SystemCommand { command_id: String },
    OpenWindow { hwnd_raw: isize, exe_path: String },
    App { exec_path: String },
    FileEntry { path: String, is_dir: bool },
    ClipboardEntry { index: usize, text: String },
    Emoji { glyph: String, name: String },
    Bookmark { url: String, browser: String },
    QuickAction { command: QuickCommand },
    WebSearch { query: String },
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub title: String,
    pub subtitle: String,
    pub badge: String,
    pub kind: SearchResultKind,
    pub score: i32,
}

pub struct SpotlightSearchContext<'a> {
    pub apps: &'a [IndexedApp],
    pub open_windows: &'a [OpenWindowEntry],
    pub file_matches: &'a [FileMatch],
    pub bookmarks: &'a [BookmarkEntry],
    pub audio_devices: &'a [AudioOutputDevice],
    pub processes: &'a [RunningProcess],
    pub clipboard: Option<&'a ClipboardHistory>,
    pub frecency: Option<&'a FrecencyStore>,
    pub fx_rates: Option<&'a FxRates>,
    pub cfg: &'a LauncherConfig,
    pub lang: Language,
    pub now_unix: u64,
}

pub fn parse_clipboard_query(query: &str) -> Option<&str> {
    let trimmed = query.trim();
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["clip:", "cb:"] {
        if lower.starts_with(prefix) {
            return Some(trimmed[prefix.len()..].trim());
        }
    }
    None
}

pub fn parse_file_search_query(query: &str) -> Option<&str> {
    let trimmed = query.trim();
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["file:", "f:"] {
        if lower.starts_with(prefix) {
            return Some(trimmed[prefix.len()..].trim());
        }
    }
    None
}

pub fn build_spotlight_results(query: &str, apps: &[IndexedApp]) -> Vec<SearchResult> {
    let default_cfg = LauncherConfig::default();
    let ctx = SpotlightSearchContext {
        apps,
        open_windows: &[],
        file_matches: &[],
        bookmarks: &[],
        audio_devices: &[],
        processes: &[],
        clipboard: None,
        frecency: None,
        fx_rates: None,
        cfg: &default_cfg,
        lang: Language::En,
        now_unix: now_unix_secs(),
    };
    build_spotlight_results_ext(query, &ctx)
}

pub fn build_spotlight_results_ext(
    query: &str,
    ctx: &SpotlightSearchContext<'_>,
) -> Vec<SearchResult> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }

    // Dedicated emoji search mode via `e:` or `emoji:`
    if let Some(emoji_q) = parse_emoji_query(q) {
        return search_emojis(emoji_q, 7)
            .into_iter()
            .enumerate()
            .map(|(rank, entry)| SearchResult {
                title: format!("{}  {}", entry.glyph, entry.name),
                subtitle: format!("{} · {}", entry.category, tr(ctx.lang, "launcher.copy_emoji")),
                badge: "EMOJI".into(),
                kind: SearchResultKind::Emoji {
                    glyph: entry.glyph.to_string(),
                    name: entry.name.to_string(),
                },
                score: 940 - rank as i32,
            })
            .collect();
    }

    // Dedicated browser bookmark search mode via `b:` / `bm:` / `bmk:` / `bookmark:`
    if let Some(bmk_q) = parse_bookmark_query(q) {
        return search_bookmarks_slice(ctx.bookmarks, bmk_q, 7)
            .into_iter()
            .enumerate()
            .map(|(rank, entry)| {
                let subtitle = if entry.folder.is_empty() {
                    format!("{} · {}", entry.browser, entry.url)
                } else {
                    format!("{} · {} · {}", entry.browser, entry.folder, entry.url)
                };
                SearchResult {
                    title: entry.title,
                    subtitle,
                    badge: "BMK".into(),
                    kind: SearchResultKind::Bookmark {
                        url: entry.url,
                        browser: entry.browser,
                    },
                    score: 930 - rank as i32,
                }
            })
            .collect();
    }

    // Dedicated audio output switcher (`audio:`) and process terminator (`kill:`)
    if parse_audio_query(q).is_some() || parse_kill_query(q).is_some() {
        return parse_quick_action_results_localized(q, ctx.audio_devices, ctx.processes, ctx.lang)
            .into_iter()
            .take(7)
            .map(|m| SearchResult {
                title: m.title,
                subtitle: m.subtitle,
                badge: m.badge.into(),
                kind: SearchResultKind::QuickAction { command: m.command },
                score: m.score,
            })
            .collect();
    }

    // Dedicated clipboard history mode via `cb:` or `clip:`
    if ctx.cfg.enable_clipboard_history {
        if let Some(clip_q) = parse_clipboard_query(q) {
            let mut results = Vec::new();
            if let Some(history) = ctx.clipboard {
                for (rank, (index, item)) in history.search(clip_q).into_iter().take(7).enumerate()
                {
                    let age = format_relative_time(item.copied_unix, ctx.now_unix);
                    results.push(SearchResult {
                        title: item.preview.clone(),
                        subtitle: format!(
                            "{} ({age})",
                            tr(ctx.lang, "launcher.copied_to_clipboard")
                        ),
                        badge: "CLIP".into(),
                        kind: SearchResultKind::ClipboardEntry {
                            index,
                            text: item.text.clone(),
                        },
                        score: 920 - rank as i32,
                    });
                }
            }
            return results;
        }
    }

    // Dedicated async file search mode via `f:` or `file:`
    if ctx.cfg.enable_file_search {
        if let Some(file_q) = parse_file_search_query(q) {
            if file_q.is_empty() {
                return Vec::new();
            }
            let mut results = Vec::new();
            let mut seen_paths = HashSet::new();
            for entry in match_known_folders(file_q) {
                if results.len() >= 7 {
                    break;
                }
                if seen_paths.insert(entry.path.to_lowercase()) {
                    let rank = results.len() as i32;
                    results.push(file_match_to_result(&entry, 910 - rank));
                }
            }
            for entry in ctx.file_matches {
                if results.len() >= 7 {
                    break;
                }
                if seen_paths.insert(entry.path.to_lowercase()) {
                    let rank = results.len() as i32;
                    results.push(file_match_to_result(entry, 900 - rank));
                }
            }
            return results;
        }
    }

    let mut results = Vec::new();

    // 1. Inline Calculator
    if let Some(val) = evaluate_expression(q) {
        let formatted = format_calc_result(val);
        results.push(SearchResult {
            title: format!("= {formatted}"),
            subtitle: tr(ctx.lang, "launcher.copy_result").into(),
            badge: "CALC".into(),
            kind: SearchResultKind::Calculator { value: formatted },
            score: 1000,
        });
    }

    // 2. Unit & Currency Converter
    if ctx.cfg.enable_unit_converter || ctx.cfg.enable_currency_converter {
        if let Some(conv) = convert_query(
            q,
            ctx.cfg.enable_unit_converter,
            ctx.cfg.enable_currency_converter,
            ctx.fx_rates,
        ) {
            results.push(SearchResult {
                title: format!("= {}", conv.formatted),
                subtitle: conv.subtitle,
                badge: "CONV".into(),
                kind: SearchResultKind::UnitConversion {
                    formatted: conv.formatted,
                    raw_value: conv.raw_value,
                },
                score: 980,
            });
        }
    }

    // 3. Direct web query with `? `
    if let Some(web_q) = q.strip_prefix('?').map(str::trim).filter(|s| !s.is_empty()) {
        results.push(SearchResult {
            title: format!("{}: \"{web_q}\"", tr(ctx.lang, "launcher.web_search")),
            subtitle: tr(ctx.lang, "launcher.open_in_browser").into(),
            badge: "WEB".into(),
            kind: SearchResultKind::WebSearch {
                query: web_q.to_string(),
            },
            score: 950,
        });
    }

    // 3b. Inline Quick Actions (timer, todo, color picker, focus/pomodoro)
    for m in parse_quick_action_results_localized(q, ctx.audio_devices, ctx.processes, ctx.lang) {
        results.push(SearchResult {
            title: m.title,
            subtitle: m.subtitle,
            badge: m.badge.into(),
            kind: SearchResultKind::QuickAction { command: m.command },
            score: m.score,
        });
    }

    let ql = q.to_lowercase();

    // 4. Open Windows
    if ctx.cfg.enable_open_windows_search {
        for win in ctx.open_windows {
            if win.hwnd_raw == 0 || win.title.trim().is_empty() {
                continue;
            }
            let title_low = win.title.to_lowercase();
            let exe_stem = Path::new(&win.exe_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            let title_score = fuzzy_match_score(&ql, &title_low);
            let exe_score = if !exe_stem.is_empty() {
                fuzzy_match_score(&ql, &exe_stem).map(|s| s - 15)
            } else {
                None
            };
            if let Some(best) = title_score.into_iter().chain(exe_score).max() {
                let exe_label = Path::new(&win.exe_path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Open window");
                results.push(SearchResult {
                    title: win.title.clone(),
                    subtitle: format!("{} · {exe_label}", tr(ctx.lang, "launcher.switch_to_window")),
                    badge: "WIN".into(),
                    kind: SearchResultKind::OpenWindow {
                        hwnd_raw: win.hwnd_raw,
                        exe_path: win.exe_path.clone(),
                    },
                    score: 520 + best,
                });
            }
        }
    }

    // 5. System Commands (EN / ES / FR / PT / DE / IT / ZH / JA / KO / RU)
    let commands: &[(&str, &[&str], &str, &str)] = &[
        (
            "settings",
            &[
                "settings",
                "config",
                "ajustes",
                "configuracion",
                "configuración",
                "parametres",
                "paramètres",
                "reglages",
                "configuracoes",
                "configurações",
                "definicoes",
                "einstellungen",
                "impostazioni",
                "设置",
                "設定",
                "설정",
                "настройки",
            ],
            "MiniGlass Settings",
            "Open control center",
        ),
        (
            "restore_taskbar",
            &[
                "restore taskbar",
                "taskbar",
                "restaurar barra",
                "barre des taches",
                "restaurar barra de tarefas",
                "taskleiste",
                "barra delle applicazioni",
                "恢复任务栏",
                "タスクバー",
                "작업 표시줄",
                "панель задач",
            ],
            "Restore Windows Taskbar",
            "Show native Windows taskbar",
        ),
        (
            "edit_widgets",
            &[
                "edit widgets",
                "widgets",
                "editar widgets",
                "modifier widgets",
                "widgets bearbeiten",
                "modifica widget",
                "编辑小组件",
                "ウィジェット",
                "위젯 편집",
                "виджеты",
            ],
            "Toggle Widget Edit Mode",
            "Move, resize, and snap widgets",
        ),
        (
            "next_wallpaper",
            &[
                "next wallpaper",
                "wallpaper",
                "siguiente fondo",
                "fond d'ecran",
                "proximo papel de parede",
                "hintergrundbild",
                "sfondo",
                "下一个壁纸",
                "壁紙",
                "배경화면",
                "обои",
            ],
            "Next Wallpaper",
            "Advance wallpaper rotation",
        ),
        (
            "screensaver",
            &[
                "screensaver",
                "oled",
                "salvapantallas",
                "ecran de veille",
                "protetor de tela",
                "bildschirmschoner",
                "salvaschermo",
                "屏幕保护",
                "スクリーンセーバー",
                "화면 보호기",
                "заставка",
            ],
            "Start OLED Screensaver",
            "Smooth transition to OLED screensaver",
        ),
        (
            "theme_liquid",
            &[
                "liquid glass",
                "tema liquid",
                "theme liquid",
                "液态玻璃",
                "リキッドグラス",
                "리퀴드 글래스",
                "жидкое стекло",
            ],
            "Theme: Liquid Glass",
            "Switch to Liquid Glass",
        ),
        (
            "theme_matte",
            &[
                "frosted matte",
                "matte",
                "tema matte",
                "verre depoli",
                "fosco",
                "matt",
                "opaco",
                "磨砂主题",
                "マット",
                "매트",
                "матовая тема",
            ],
            "Theme: Frosted Matte",
            "Switch to Frosted Matte",
        ),
        (
            "theme_oled",
            &[
                "oled pure",
                "tema oled",
                "theme oled",
                "纯黑主题",
                "ピュアoled",
                "올레드",
                "oled тема",
            ],
            "Theme: OLED Pure",
            "Switch to OLED Pure",
        ),
        (
            "theme_light",
            &[
                "crystal light",
                "light",
                "tema light",
                "clair",
                "claro",
                "hell",
                "chiaro",
                "浅色主题",
                "ライト",
                "라이트",
                "светлая тема",
            ],
            "Theme: Crystal Light",
            "Switch to Crystal Light",
        ),
        (
            "lock",
            &[
                "lock",
                "bloquear",
                "verrouiller",
                "sperren",
                "blocca",
                "锁定",
                "ロック",
                "잠금",
                "заблокировать",
            ],
            "Lock PC",
            "Lock Windows workstation",
        ),
        (
            "switch_user",
            &[
                "switch user",
                "cambiar usuario",
                "cambiar user",
                "changer d'utilisateur",
                "trocar usuario",
                "benutzer wechseln",
                "cambia utente",
                "切换用户",
                "ユーザー切替",
                "사용자 전환",
                "сменить пользователя",
            ],
            "Switch User",
            "Switch Windows user account",
        ),
        (
            "sign_out",
            &[
                "sign out",
                "log off",
                "logout",
                "cerrar sesion",
                "cerrar sesión",
                "deconnexion",
                "déconnexion",
                "sair",
                "abmelden",
                "disconnetti",
                "注销",
                "サインアウト",
                "로그아웃",
                "выйти",
            ],
            "Sign Out",
            "Close apps and sign out of Windows",
        ),
        (
            "sleep",
            &[
                "sleep",
                "suspender",
                "veille",
                "mettre en veille",
                "energie sparen",
                "ruhezustand",
                "sospendi",
                "睡眠",
                "スリープ",
                "절전",
                "сон",
            ],
            "Sleep PC",
            "Suspend system",
        ),
        (
            "restart",
            &[
                "restart",
                "reboot",
                "reiniciar",
                "redemarrer",
                "redémarrer",
                "neu starten",
                "neustart",
                "riavvia",
                "重启",
                "再起動",
                "다시 시작",
                "перезагрузка",
            ],
            "Restart PC",
            "Reboot Windows",
        ),
        (
            "shutdown",
            &[
                "shutdown",
                "shut down",
                "power off",
                "apagar",
                "eteindre",
                "éteindre",
                "desligar",
                "herunterfahren",
                "spegni",
                "关机",
                "シャットダウン",
                "시스템 종료",
                "выключение",
            ],
            "Shut Down PC",
            "Power off Windows",
        ),
    ];

    for &(id, aliases, title, sub) in commands {
        if let Some(best) = aliases
            .iter()
            .filter_map(|a| fuzzy_match_score(&ql, a))
            .max()
        {
            let boost = if ctx.cfg.enable_frecency {
                ctx.frecency
                    .map(|f| f.score_boost(&cmd_frecency_key(id), ctx.now_unix))
                    .unwrap_or(0)
            } else {
                0
            };
            results.push(SearchResult {
                title: title.into(),
                subtitle: sub.into(),
                badge: "CMD".into(),
                kind: SearchResultKind::SystemCommand {
                    command_id: id.into(),
                },
                score: 500 + best + boost,
            });
        }
    }

    // 6. Installed Apps
    for app in ctx.apps {
        if let Some(sc) = fuzzy_match_score(&ql, &app.name.to_lowercase()) {
            let boost = if ctx.cfg.enable_frecency {
                ctx.frecency
                    .map(|f| f.score_boost(&app_frecency_key(&app.exec_path), ctx.now_unix))
                    .unwrap_or(0)
            } else {
                0
            };
            results.push(SearchResult {
                title: app.name.clone(),
                subtitle: app.category.clone(),
                badge: "APP".into(),
                kind: SearchResultKind::App {
                    exec_path: app.exec_path.clone(),
                },
                score: 300 + sc + boost,
            });
        }
    }

    // 7. Inline Known Folders & File Search
    if ctx.cfg.enable_file_search {
        let mut seen_paths = HashSet::new();
        for (match_score, entry) in match_known_folders_in(known_folders(), q) {
            if seen_paths.insert(entry.path.to_lowercase()) {
                results.push(file_match_to_result(&entry, 340 + match_score));
            }
        }
        let mut inline_file_count = 0usize;
        for entry in ctx.file_matches {
            if inline_file_count >= 4 {
                break;
            }
            if !seen_paths.insert(entry.path.to_lowercase()) {
                continue;
            }
            let match_score = fuzzy_match_score(&ql, &entry.name.to_lowercase()).unwrap_or(40);
            let dir_bonus = if entry.is_dir { 25 } else { 0 };
            results.push(file_match_to_result(entry, 220 + match_score + dir_bonus));
            inline_file_count += 1;
        }
    }

    results.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
    results.truncate(7);

    // Always offer Web Search at the end if not already explicit `?`
    if !q.starts_with('?') {
        results.push(SearchResult {
            title: format!("{}: \"{q}\"", tr(ctx.lang, "launcher.web_search")),
            subtitle: tr(ctx.lang, "launcher.open_in_browser").into(),
            badge: "WEB".into(),
            kind: SearchResultKind::WebSearch {
                query: q.to_string(),
            },
            score: 10,
        });
    }

    results
}

fn file_match_to_result(entry: &FileMatch, score: i32) -> SearchResult {
    let badge = if entry.is_dir { "DIR" } else { "FILE" };
    let subtitle = Path::new(&entry.path)
        .parent()
        .and_then(|p| p.to_str())
        .filter(|p| !p.is_empty())
        .unwrap_or(&entry.path)
        .to_string();
    SearchResult {
        title: entry.name.clone(),
        subtitle,
        badge: badge.into(),
        kind: SearchResultKind::FileEntry {
            path: entry.path.clone(),
            is_dir: entry.is_dir,
        },
        score,
    }
}

fn fuzzy_match_score(query: &str, candidate: &str) -> Option<i32> {
    if candidate == query {
        return Some(250);
    }
    if candidate.starts_with(query) {
        let q_len = query.chars().count() as i32;
        let c_len = candidate.chars().count() as i32;
        return Some(180 - (c_len - q_len).clamp(0, 60));
    }
    if let Some(pos) = candidate.find(query) {
        let char_pos = candidate[..pos].chars().count() as i32;
        return Some(110 - char_pos.min(80));
    }
    // Subsequence match
    let mut q_chars = query.chars().peekable();
    for c in candidate.chars() {
        if q_chars.peek() == Some(&c) {
            q_chars.next();
        }
    }
    if q_chars.peek().is_none() {
        Some(40)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotlight_prioritizes_calc_and_apps() {
        let apps = vec![
            IndexedApp {
                name: "Visual Studio Code".into(),
                exec_path: "code.exe".into(),
                category: "App".into(),
            },
            IndexedApp {
                name: "Calculator".into(),
                exec_path: "calc.exe".into(),
                category: "System".into(),
            },
        ];

        let calc_res = build_spotlight_results("25*4", &apps);
        assert!(matches!(
            calc_res[0].kind,
            SearchResultKind::Calculator { ref value } if value == "100"
        ));

        let app_res = build_spotlight_results("code", &apps);
        assert!(matches!(
            app_res[0].kind,
            SearchResultKind::App { ref exec_path } if exec_path == "code.exe"
        ));

        let sign_out_res = build_spotlight_results("cerrar sesion", &apps);
        assert!(matches!(
            sign_out_res[0].kind,
            SearchResultKind::SystemCommand { ref command_id } if command_id == "sign_out"
        ));

        let switch_res = build_spotlight_results("cambiar usuario", &apps);
        assert!(matches!(
            switch_res[0].kind,
            SearchResultKind::SystemCommand { ref command_id } if command_id == "switch_user"
        ));
    }

    #[test]
    fn spotlight_ranks_open_windows_frecency_clipboard_files_and_conversions() {
        let apps = vec![
            IndexedApp {
                name: "Alpha Notes".into(),
                exec_path: "alpha.exe".into(),
                category: "App".into(),
            },
            IndexedApp {
                name: "Alpha Studio".into(),
                exec_path: "studio.exe".into(),
                category: "App".into(),
            },
        ];
        let windows = vec![OpenWindowEntry {
            hwnd_raw: 4242,
            title: "Alpha Studio - main.rs".into(),
            exe_path: r"C:\Apps\studio.exe".into(),
        }];
        let files = vec![
            FileMatch {
                name: "quarterly_report.pdf".into(),
                path: r"C:\Users\Demo\Documents\quarterly_report.pdf".into(),
                is_dir: false,
            },
            FileMatch {
                name: "reports".into(),
                path: r"C:\Users\Demo\Documents\reports".into(),
                is_dir: true,
            },
        ];
        let mut frecency = FrecencyStore::default();
        let now = 1_700_000_000u64;
        for _ in 0..8 {
            frecency.record_use_at(&app_frecency_key("studio.exe"), now);
        }
        let mut clip = ClipboardHistory::new(30);
        clip.push_at("https://example.com/miniglass".into(), now - 30);
        clip.push_at("cargo test --workspace".into(), now - 5);

        let cfg = LauncherConfig::default();
        let ctx = SpotlightSearchContext {
            apps: &apps,
            open_windows: &windows,
            file_matches: &files,
            bookmarks: &[],
            audio_devices: &[],
            processes: &[],
            clipboard: Some(&clip),
            frecency: Some(&frecency),
            fx_rates: None,
            cfg: &cfg,
            lang: Language::En,
            now_unix: now,
        };

        // Open window ranks above installed apps when matching title
        let win_res = build_spotlight_results_ext("Alpha Studio", &ctx);
        assert!(matches!(
            win_res[0].kind,
            SearchResultKind::OpenWindow { hwnd_raw: 4242, .. }
        ));
        assert_eq!(win_res[0].badge, "WIN");

        // Frecency boosts frequently used app ("Alpha Studio") over alphabetically earlier "Alpha Notes"
        let mut cfg_no_win = cfg.clone();
        cfg_no_win.enable_open_windows_search = false;
        let ctx_no_win = SpotlightSearchContext {
            cfg: &cfg_no_win,
            ..ctx
        };
        let app_res = build_spotlight_results_ext("alpha", &ctx_no_win);
        assert!(matches!(
            app_res[0].kind,
            SearchResultKind::App { ref exec_path } if exec_path == "studio.exe"
        ));

        // Unit conversion result appears with CONV badge
        let conv_res = build_spotlight_results_ext("10 km to mi", &ctx);
        assert!(matches!(
            conv_res[0].kind,
            SearchResultKind::UnitConversion { ref raw_value, .. } if raw_value == "6.2137"
        ));
        assert_eq!(conv_res[0].badge, "CONV");

        // Clipboard prefix returns CLIP entries
        let clip_res = build_spotlight_results_ext("cb: cargo", &ctx);
        assert_eq!(clip_res.len(), 1);
        assert_eq!(clip_res[0].badge, "CLIP");
        assert!(matches!(
            clip_res[0].kind,
            SearchResultKind::ClipboardEntry { ref text, .. } if text == "cargo test --workspace"
        ));

        // File search prefix returns FILE / DIR entries
        let file_res = build_spotlight_results_ext("f: report", &ctx);
        assert_eq!(file_res.len(), 2);
        assert_eq!(file_res[0].badge, "FILE");
        assert_eq!(file_res[1].badge, "DIR");
    }

    #[test]
    fn spotlight_supports_emojis_bookmarks_and_quick_action_badges() {
        let bookmarks = vec![BookmarkEntry {
            title: "MiniGlass GitHub".into(),
            url: "https://github.com/jorjanion/MiniGlass".into(),
            folder: "Bookmarks Bar".into(),
            browser: "Chrome".into(),
        }];
        let audio_devices = vec![AudioOutputDevice {
            id: "usb-dac".into(),
            name: "USB DAC Headphones".into(),
            is_default: false,
        }];
        let processes = vec![RunningProcess {
            pid: 9876,
            name: "notepad.exe".into(),
        }];
        let cfg = LauncherConfig::default();
        let ctx = SpotlightSearchContext {
            apps: &[],
            open_windows: &[],
            file_matches: &[],
            bookmarks: &bookmarks,
            audio_devices: &audio_devices,
            processes: &processes,
            clipboard: None,
            frecency: None,
            fx_rates: None,
            cfg: &cfg,
            lang: Language::En,
            now_unix: 1_700_000_000,
        };

        let emoji_res = build_spotlight_results_ext("e: fuego", &ctx);
        assert_eq!(emoji_res[0].badge, "EMOJI");
        assert!(matches!(
            emoji_res[0].kind,
            SearchResultKind::Emoji { ref glyph, .. } if glyph == "🔥"
        ));

        let bmk_res = build_spotlight_results_ext("b: github", &ctx);
        assert_eq!(bmk_res.len(), 1);
        assert_eq!(bmk_res[0].badge, "BMK");
        assert!(matches!(
            bmk_res[0].kind,
            SearchResultKind::Bookmark { ref url, .. } if url.contains("github.com")
        ));

        let timer_res = build_spotlight_results_ext("timer 10m standup", &ctx);
        assert_eq!(timer_res[0].badge, "TIMER");
        assert!(matches!(
            timer_res[0].kind,
            SearchResultKind::QuickAction {
                command: QuickCommand::StartTimer { secs: 600, ref label }
            } if label == "standup"
        ));

        let todo_res = build_spotlight_results_ext("todo ship v2", &ctx);
        assert_eq!(todo_res[0].badge, "TODO");
        assert!(matches!(
            todo_res[0].kind,
            SearchResultKind::QuickAction {
                command: QuickCommand::AddTodo(ref text)
            } if text == "ship v2"
        ));

        let audio_res = build_spotlight_results_ext("audio: dac", &ctx);
        assert_eq!(audio_res.len(), 1);
        assert_eq!(audio_res[0].badge, "AUDIO");
        assert!(matches!(
            audio_res[0].kind,
            SearchResultKind::QuickAction {
                command: QuickCommand::SwitchAudioDevice(ref id)
            } if id == "usb-dac"
        ));

        let kill_res = build_spotlight_results_ext("kill: notepad", &ctx);
        assert_eq!(kill_res.len(), 1);
        assert_eq!(kill_res[0].badge, "KILL");
        assert!(matches!(
            kill_res[0].kind,
            SearchResultKind::QuickAction {
                command: QuickCommand::KillProcess { pid: 9876, ref name }
            } if name == "notepad.exe"
        ));

        let color_res = build_spotlight_results_ext("color", &ctx);
        assert_eq!(color_res[0].badge, "TOOL");
        assert!(matches!(
            color_res[0].kind,
            SearchResultKind::QuickAction {
                command: QuickCommand::OpenColorPicker
            }
        ));

        let focus_res = build_spotlight_results_ext("pomodoro", &ctx);
        assert_eq!(focus_res[0].badge, "TOOL");
        assert!(matches!(
            focus_res[0].kind,
            SearchResultKind::QuickAction {
                command: QuickCommand::ToggleFocusMode
            }
        ));
    }

    #[test]
    fn spotlight_matches_multilingual_system_commands() {
        let apps: Vec<IndexedApp> = Vec::new();
        for (query, expected_id) in [
            ("paramètres", "settings"),
            ("einstellungen", "settings"),
            ("设置", "settings"),
            ("настройки", "settings"),
            ("シャットダウン", "shutdown"),
            ("다시 시작", "restart"),
            ("verrouiller", "lock"),
            ("sospendi", "sleep"),
            ("desligar", "shutdown"),
        ] {
            let res = build_spotlight_results(query, &apps);
            assert!(
                matches!(
                    res.first().map(|r| &r.kind),
                    Some(SearchResultKind::SystemCommand { command_id }) if command_id == expected_id
                ),
                "query `{query}` did not resolve to `{expected_id}`, got {:?}",
                res.first().map(|r| &r.kind)
            );
        }
    }

    #[test]
    fn spotlight_includes_files_and_folders_inline_without_prefix() {
        let apps = vec![IndexedApp {
            name: "Discord".into(),
            exec_path: "discord.exe".into(),
            category: "App".into(),
        }];
        let file_matches = vec![
            FileMatch {
                name: "Projects".into(),
                path: r"C:\Users\Test\Documents\Projects".into(),
                is_dir: true,
            },
            FileMatch {
                name: "projects_notes.txt".into(),
                path: r"C:\Users\Test\Documents\projects_notes.txt".into(),
                is_dir: false,
            },
        ];
        let cfg = LauncherConfig {
            enable_file_search: true,
            ..Default::default()
        };
        let ctx = SpotlightSearchContext {
            apps: &apps,
            open_windows: &[],
            file_matches: &file_matches,
            bookmarks: &[],
            audio_devices: &[],
            processes: &[],
            clipboard: None,
            frecency: None,
            fx_rates: None,
            cfg: &cfg,
            lang: Language::Es,
            now_unix: 1000,
        };

        let res = build_spotlight_results_ext("projects", &ctx);
        assert!(res.iter().any(|r| matches!(
            &r.kind,
            SearchResultKind::FileEntry { path, is_dir: true }
                if path.ends_with("Projects")
        )));
        assert!(res.iter().any(|r| matches!(
            &r.kind,
            SearchResultKind::FileEntry { path, is_dir: false }
                if path.ends_with("projects_notes.txt")
        )));

        let app_res = build_spotlight_results_ext("discord", &ctx);
        assert!(matches!(
            app_res.first().map(|r| &r.kind),
            Some(SearchResultKind::App { exec_path }) if exec_path == "discord.exe"
        ));
    }
}
