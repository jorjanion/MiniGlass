use crate::apps_index::IndexedApp;
use crate::calculator::{evaluate_expression, format_calc_result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchResultKind {
    Calculator { value: String },
    SystemCommand { command_id: String },
    App { exec_path: String },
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

pub fn build_spotlight_results(query: &str, apps: &[IndexedApp]) -> Vec<SearchResult> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let mut results = Vec::new();

    // 1. Inline Calculator
    if let Some(val) = evaluate_expression(q) {
        let formatted = format_calc_result(val);
        results.push(SearchResult {
            title: format!("= {formatted}"),
            subtitle: "Copy result to clipboard".into(),
            badge: "CALC".into(),
            kind: SearchResultKind::Calculator { value: formatted },
            score: 1000,
        });
    }

    // 2. Direct web query with `? `
    if let Some(web_q) = q.strip_prefix('?').map(str::trim).filter(|s| !s.is_empty()) {
        results.push(SearchResult {
            title: format!("Search web for \"{web_q}\""),
            subtitle: "Search in default browser".into(),
            badge: "WEB".into(),
            kind: SearchResultKind::WebSearch {
                query: web_q.to_string(),
            },
            score: 950,
        });
    }

    // 3. System Commands (EN + ES)
    let ql = q.to_ascii_lowercase();
    let commands = [
        ("settings", &["settings", "ajustes", "config", "configuracion"][..], "MiniGlass Settings", "Open control center"),
        ("restore_taskbar", &["restore taskbar", "restaurar barra", "taskbar"][..], "Restore Windows Taskbar", "Show native Windows taskbar"),
        ("edit_widgets", &["edit widgets", "widgets", "editar widgets"][..], "Toggle Widget Edit Mode", "Move, resize, and snap widgets"),
        ("next_wallpaper", &["next wallpaper", "siguiente fondo", "wallpaper"][..], "Next Wallpaper", "Advance wallpaper rotation"),
        ("screensaver", &["screensaver", "salvapantallas", "oled"][..], "Start OLED Screensaver", "Smooth transition to OLED screensaver"),
        ("theme_liquid", &["liquid glass", "tema liquid"][..], "Theme: Liquid Glass", "Switch to Liquid Glass"),
        ("theme_matte", &["frosted matte", "matte", "tema matte"][..], "Theme: Frosted Matte", "Switch to Frosted Matte"),
        ("theme_oled", &["oled pure", "tema oled"][..], "Theme: OLED Pure", "Switch to OLED Pure"),
        ("theme_light", &["crystal light", "light", "tema light"][..], "Theme: Crystal Light", "Switch to Crystal Light"),
        ("lock", &["lock", "bloquear"][..], "Lock PC", "Lock Windows workstation"),
        ("switch_user", &["switch user", "cambiar usuario", "cambiar user"][..], "Switch User", "Switch Windows user account"),
        ("sign_out", &["sign out", "log off", "logout", "cerrar sesion", "cerrar sesión"][..], "Sign Out", "Close apps and sign out of Windows"),
        ("sleep", &["sleep", "suspender"][..], "Sleep PC", "Suspend system"),
        ("restart", &["restart", "reiniciar"][..], "Restart PC", "Reboot Windows"),
        ("shutdown", &["shutdown", "apagar"][..], "Shut Down PC", "Power off Windows"),
    ];

    for (id, aliases, title, sub) in commands {
        if let Some(best) = aliases
            .iter()
            .filter_map(|a| fuzzy_match_score(&ql, a))
            .max()
        {
            results.push(SearchResult {
                title: title.into(),
                subtitle: sub.into(),
                badge: "CMD".into(),
                kind: SearchResultKind::SystemCommand {
                    command_id: id.into(),
                },
                score: 500 + best,
            });
        }
    }

    // 4. Installed Apps
    for app in apps {
        if let Some(sc) = fuzzy_match_score(&ql, &app.name.to_ascii_lowercase()) {
            results.push(SearchResult {
                title: app.name.clone(),
                subtitle: app.category.clone(),
                badge: "APP".into(),
                kind: SearchResultKind::App {
                    exec_path: app.exec_path.clone(),
                },
                score: 300 + sc,
            });
        }
    }

    results.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
    results.truncate(7);

    // Always offer Web Search at the end if not already explicit `?`
    if !q.starts_with('?') {
        results.push(SearchResult {
            title: format!("Search web for \"{q}\""),
            subtitle: "Search in default browser".into(),
            badge: "WEB".into(),
            kind: SearchResultKind::WebSearch {
                query: q.to_string(),
            },
            score: 10,
        });
    }

    results
}

fn fuzzy_match_score(query: &str, candidate: &str) -> Option<i32> {
    if candidate == query {
        return Some(250);
    }
    if candidate.starts_with(query) {
        return Some(180 - (candidate.len() as i32 - query.len() as i32).min(60));
    }
    if let Some(pos) = candidate.find(query) {
        return Some(110 - pos as i32);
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
}
