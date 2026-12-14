use miniglass_core::audio::AudioOutputDevice;
use miniglass_core::i18n::{tr, Language};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};

const MAX_TIMER_SECS: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickCommand {
    StartTimer { secs: u64, label: String },
    AddTodo(String),
    SwitchAudioDevice(String),
    KillProcess { pid: u32, name: String },
    OpenColorPicker,
    ToggleFocusMode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProcess {
    pub pid: u32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickActionMatch {
    pub title: String,
    pub subtitle: String,
    pub badge: &'static str,
    pub command: QuickCommand,
    pub score: i32,
}

const PROTECTED_SYSTEM_PROCESSES: &[&str] = &[
    "system",
    "registry",
    "memory compression",
    "secure system",
    "ntoskrnl.exe",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "svchost.exe",
    "winlogon.exe",
    "fontdrvhost.exe",
    "dwm.exe",
    "explorer.exe",
    "sihost.exe",
    "ctfmon.exe",
    "audiodg.exe",
    "runtimebroker.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "searchhost.exe",
    "textinputhost.exe",
    "miniglass.exe",
    "miniglass-desktop.exe",
];

pub fn is_protected_system_process(name: &str, pid: u32) -> bool {
    if pid <= 4 || pid == std::process::id() {
        return true;
    }
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    PROTECTED_SYSTEM_PROCESSES.contains(&lower.as_str())
}

pub fn list_killable_processes() -> Vec<RunningProcess> {
    let mut processes = Vec::new();
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return processes;
        };

        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };

        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let nul_pos = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..nul_pos]);
                let pid = entry.th32ProcessID;
                if !is_protected_system_process(&name, pid) {
                    processes.push(RunningProcess { pid, name });
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }

        let _ = CloseHandle(snapshot);
    }

    processes.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.pid.cmp(&b.pid))
    });
    processes
}

pub fn parse_audio_query(query: &str) -> Option<&str> {
    let trimmed = query.trim();
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["audio:", "sound:", "output:"] {
        if lower.starts_with(prefix) {
            return Some(trimmed[prefix.len()..].trim());
        }
    }
    None
}

pub fn parse_kill_query(query: &str) -> Option<&str> {
    let trimmed = query.trim();
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["kill:", "pkill:", "end:"] {
        if lower.starts_with(prefix) {
            return Some(trimmed[prefix.len()..].trim());
        }
    }
    None
}

pub fn parse_duration_secs(token: &str) -> Option<u64> {
    let raw = token.trim().to_ascii_lowercase();
    if raw.is_empty() {
        return None;
    }

    // Support mm:ss or hh:mm:ss format
    if raw.contains(':') {
        let parts: Vec<&str> = raw.split(':').collect();
        let total = match parts.as_slice() {
            [m, s] => {
                let mins = m.parse::<u64>().ok()?;
                let secs = s.parse::<u64>().ok()?;
                if secs >= 60 {
                    return None;
                }
                mins.checked_mul(60)?.checked_add(secs)?
            }
            [h, m, s] => {
                let hours = h.parse::<u64>().ok()?;
                let mins = m.parse::<u64>().ok()?;
                let secs = s.parse::<u64>().ok()?;
                if mins >= 60 || secs >= 60 {
                    return None;
                }
                hours
                    .checked_mul(3600)?
                    .checked_add(mins.checked_mul(60)?)?
                    .checked_add(secs)?
            }
            _ => return None,
        };
        return (total > 0 && total <= MAX_TIMER_SECS).then_some(total);
    }

    // Bare integer defaults to minutes (e.g., `timer 5` -> 5 minutes)
    if raw.chars().all(|c| c.is_ascii_digit()) {
        let mins = raw.parse::<u64>().ok()?;
        let total = mins.checked_mul(60)?;
        return (total > 0 && total <= MAX_TIMER_SECS).then_some(total);
    }

    // Compound unit format: `1h30m`, `2m30s`, `45s`, `15min`, `2hr`
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut total: u64 = 0;
    let mut parsed_any = false;

    while i < bytes.len() {
        let num_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == num_start {
            return None;
        }
        let value = raw[num_start..i].parse::<u64>().ok()?;

        let unit_start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        if i == unit_start {
            return None;
        }
        let unit = &raw[unit_start..i];
        let mult = match unit {
            "s" | "sec" | "secs" | "seg" | "segs" => 1,
            "m" | "min" | "mins" => 60,
            "h" | "hr" | "hrs" => 3600,
            _ => return None,
        };
        let segment = value.checked_mul(mult)?;
        total = total.checked_add(segment)?;
        parsed_any = true;
    }

    if parsed_any && total > 0 && total <= MAX_TIMER_SECS {
        Some(total)
    } else {
        None
    }
}

pub fn format_duration(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    let mut parts = Vec::new();
    if h > 0 {
        parts.push(format!("{h}h"));
    }
    if m > 0 {
        parts.push(format!("{m}m"));
    }
    if s > 0 || parts.is_empty() {
        parts.push(format!("{s}s"));
    }
    parts.join(" ")
}

fn match_score(needle: &str, candidate: &str) -> Option<i32> {
    if candidate == needle {
        Some(250)
    } else if candidate.starts_with(needle) {
        Some(190)
    } else if candidate.contains(needle) {
        Some(130)
    } else {
        None
    }
}

pub fn search_audio_devices(
    filter: &str,
    devices: &[AudioOutputDevice],
    limit: usize,
) -> Vec<QuickActionMatch> {
    search_audio_devices_localized(filter, devices, limit, Language::En)
}

pub fn search_audio_devices_localized(
    filter: &str,
    devices: &[AudioOutputDevice],
    limit: usize,
    lang: Language,
) -> Vec<QuickActionMatch> {
    if limit == 0 {
        return Vec::new();
    }
    let needle = filter.trim().to_lowercase();
    let mut scored: Vec<(i32, usize, &AudioOutputDevice)> = devices
        .iter()
        .enumerate()
        .filter_map(|(idx, dev)| {
            let score = if needle.is_empty() {
                if dev.is_default {
                    240
                } else {
                    200 - idx as i32
                }
            } else {
                let name_low = dev.name.to_lowercase();
                let base = match_score(&needle, &name_low)?;
                base + if dev.is_default { 10 } else { 0 }
            };
            Some((score, idx, dev))
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(limit)
        .enumerate()
        .map(|(rank, (_, _, dev))| QuickActionMatch {
            title: dev.name.clone(),
            subtitle: if dev.is_default {
                tr(lang, "launcher.active_audio_output").to_string()
            } else {
                tr(lang, "launcher.quick_switch_audio").to_string()
            },
            badge: "AUDIO",
            command: QuickCommand::SwitchAudioDevice(dev.id.clone()),
            score: 940 - rank as i32,
        })
        .collect()
}

pub fn search_killable_processes(
    filter: &str,
    processes: &[RunningProcess],
    limit: usize,
) -> Vec<QuickActionMatch> {
    search_killable_processes_localized(filter, processes, limit, Language::En)
}

pub fn search_killable_processes_localized(
    filter: &str,
    processes: &[RunningProcess],
    limit: usize,
    lang: Language,
) -> Vec<QuickActionMatch> {
    if limit == 0 {
        return Vec::new();
    }
    let needle = filter.trim().to_lowercase();
    let mut scored: Vec<(i32, usize, &RunningProcess)> = processes
        .iter()
        .enumerate()
        .filter_map(|(idx, proc_item)| {
            if is_protected_system_process(&proc_item.name, proc_item.pid) {
                return None;
            }
            let score = if needle.is_empty() {
                200 - idx.min(180) as i32
            } else {
                let name_low = proc_item.name.to_lowercase();
                let stem_low = name_low.strip_suffix(".exe").unwrap_or(&name_low);
                let pid_str = proc_item.pid.to_string();
                match_score(&needle, stem_low)
                    .into_iter()
                    .chain(match_score(&needle, &name_low))
                    .chain(match_score(&needle, &pid_str))
                    .max()?
            };
            Some((score, idx, proc_item))
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(limit)
        .enumerate()
        .map(|(rank, (_, _, proc_item))| QuickActionMatch {
            title: proc_item.name.clone(),
            subtitle: format!(
                "{} (PID {})",
                tr(lang, "launcher.quick_end_process"),
                proc_item.pid
            ),
            badge: "KILL",
            command: QuickCommand::KillProcess {
                pid: proc_item.pid,
                name: proc_item.name.clone(),
            },
            score: 930 - rank as i32,
        })
        .collect()
}

fn parse_timer_action(query: &str, lang: Language) -> Option<QuickActionMatch> {
    let trimmed = query.trim();
    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("timer ") {
        &trimmed[trimmed.len() - r.len()..]
    } else {
        let r = lower.strip_prefix("temporizador ")?;
        &trimmed[trimmed.len() - r.len()..]
    };

    let rest = rest.trim();
    if rest.is_empty() {
        return None;
    }

    let mut parts = rest.splitn(2, char::is_whitespace);
    let dur_token = parts.next()?.trim();
    let secs = parse_duration_secs(dur_token)?;
    let label = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Timer")
        .to_string();

    let pretty = format_duration(secs);
    let start_lbl = tr(lang, "launcher.start_timer");
    let title = if label == "Timer" {
        format!("{start_lbl} ({pretty})")
    } else {
        format!("{start_lbl} ({pretty}): {label}")
    };

    Some(QuickActionMatch {
        title,
        subtitle: tr(lang, "launcher.start_countdown").to_string(),
        badge: "TIMER",
        command: QuickCommand::StartTimer { secs, label },
        score: 960,
    })
}

fn parse_todo_action(query: &str, lang: Language) -> Option<QuickActionMatch> {
    let trimmed = query.trim();
    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("todo ") {
        &trimmed[trimmed.len() - r.len()..]
    } else {
        let r = lower.strip_prefix("tarea ")?;
        &trimmed[trimmed.len() - r.len()..]
    };

    let text = rest.trim();
    if text.is_empty() {
        return None;
    }

    Some(QuickActionMatch {
        title: format!("{}: {text}", tr(lang, "launcher.add_task")),
        subtitle: tr(lang, "launcher.add_todo_hint").to_string(),
        badge: "TODO",
        command: QuickCommand::AddTodo(text.to_string()),
        score: 960,
    })
}

#[cfg(test)]
pub fn parse_quick_action_results(
    query: &str,
    audio_devices: &[AudioOutputDevice],
    processes: &[RunningProcess],
) -> Vec<QuickActionMatch> {
    parse_quick_action_results_localized(query, audio_devices, processes, Language::En)
}

pub fn parse_quick_action_results_localized(
    query: &str,
    audio_devices: &[AudioOutputDevice],
    processes: &[RunningProcess],
    lang: Language,
) -> Vec<QuickActionMatch> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }

    if let Some(filter) = parse_audio_query(q) {
        return search_audio_devices_localized(filter, audio_devices, 7, lang);
    }

    if let Some(filter) = parse_kill_query(q) {
        return search_killable_processes_localized(filter, processes, 7, lang);
    }

    let mut matches = Vec::new();

    if let Some(timer_match) = parse_timer_action(q, lang) {
        matches.push(timer_match);
    }

    if let Some(todo_match) = parse_todo_action(q, lang) {
        matches.push(todo_match);
    }

    let ql = q.to_lowercase();

    let color_aliases = ["color", "picker", "color picker", "eyedropper", "cuentagotas"];
    if let Some(best) = color_aliases
        .iter()
        .filter_map(|alias| match_score(&ql, alias))
        .max()
    {
        matches.push(QuickActionMatch {
            title: tr(lang, "color_picker.title").to_string(),
            subtitle: tr(lang, "launcher.color_picker_hint").to_string(),
            badge: "TOOL",
            command: QuickCommand::OpenColorPicker,
            score: 540 + best,
        });
    }

    let focus_aliases = [
        "focus",
        "pomodoro",
        "focus mode",
        "enfoque",
        "modo enfoque",
    ];
    if let Some(best) = focus_aliases
        .iter()
        .filter_map(|alias| match_score(&ql, alias))
        .max()
    {
        matches.push(QuickActionMatch {
            title: format!("{} (Pomodoro)", tr(lang, "focus.title")),
            subtitle: tr(lang, "launcher.focus_mode_hint").to_string(),
            badge: "TOOL",
            command: QuickCommand::ToggleFocusMode,
            score: 540 + best,
        });
    }

    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_duration_secs_handles_units_compounds_and_bounds() {
        assert_eq!(parse_duration_secs("45s"), Some(45));
        assert_eq!(parse_duration_secs("1m"), Some(60));
        assert_eq!(parse_duration_secs("5"), Some(300));
        assert_eq!(parse_duration_secs("1h30m"), Some(5400));
        assert_eq!(parse_duration_secs("2m30s"), Some(150));
        assert_eq!(parse_duration_secs("2:30"), Some(150));
        assert_eq!(parse_duration_secs("1:05:10"), Some(3910));
        assert_eq!(parse_duration_secs("0s"), None);
        assert_eq!(parse_duration_secs("0"), None);
        assert_eq!(parse_duration_secs("abc"), None);
        assert_eq!(parse_duration_secs("25h"), None);
        assert_eq!(format_duration(5400), "1h 30m");
        assert_eq!(format_duration(45), "45s");
    }

    #[test]
    fn timer_and_todo_quick_commands_parse_cleanly() {
        let timer = parse_quick_action_results("timer 15m tea break", &[], &[]);
        assert_eq!(timer.len(), 1);
        assert_eq!(timer[0].badge, "TIMER");
        assert_eq!(
            timer[0].command,
            QuickCommand::StartTimer {
                secs: 900,
                label: "tea break".to_string(),
            }
        );

        let timer_es = parse_quick_action_results("temporizador 90s", &[], &[]);
        assert_eq!(
            timer_es[0].command,
            QuickCommand::StartTimer {
                secs: 90,
                label: "Timer".to_string(),
            }
        );

        let todo = parse_quick_action_results("todo buy coffee beans", &[], &[]);
        assert_eq!(todo.len(), 1);
        assert_eq!(todo[0].badge, "TODO");
        assert_eq!(
            todo[0].command,
            QuickCommand::AddTodo("buy coffee beans".to_string())
        );

        assert!(parse_quick_action_results("todo   ", &[], &[]).is_empty());
    }

    #[test]
    fn color_picker_and_focus_mode_match_tool_badge() {
        for q in ["color", "picker", "cuentagotas"] {
            let res = parse_quick_action_results(q, &[], &[]);
            assert!(
                res.iter()
                    .any(|m| m.badge == "TOOL" && m.command == QuickCommand::OpenColorPicker),
                "expected OpenColorPicker for `{q}`"
            );
        }

        for q in ["focus", "pomodoro", "enfoque"] {
            let res = parse_quick_action_results(q, &[], &[]);
            assert!(
                res.iter()
                    .any(|m| m.badge == "TOOL" && m.command == QuickCommand::ToggleFocusMode),
                "expected ToggleFocusMode for `{q}`"
            );
        }
    }

    #[test]
    fn audio_and_kill_filters_work_and_protect_system_processes() {
        let devices = vec![
            AudioOutputDevice {
                id: "dev-speakers".to_string(),
                name: "Desktop Speakers".to_string(),
                is_default: true,
            },
            AudioOutputDevice {
                id: "dev-headphones".to_string(),
                name: "Studio Headphones".to_string(),
                is_default: false,
            },
        ];

        let audio = parse_quick_action_results("audio: head", &devices, &[]);
        assert_eq!(audio.len(), 1);
        assert_eq!(audio[0].badge, "AUDIO");
        assert_eq!(
            audio[0].command,
            QuickCommand::SwitchAudioDevice("dev-headphones".to_string())
        );

        assert!(is_protected_system_process("csrss.exe", 512));
        assert!(is_protected_system_process("lsass.exe", 800));
        assert!(is_protected_system_process("explorer.exe", 2048));
        assert!(is_protected_system_process("System", 4));
        assert!(is_protected_system_process("notepad.exe", std::process::id()));
        assert!(!is_protected_system_process("notepad.exe", 999_999));

        let processes = vec![
            RunningProcess {
                pid: 600,
                name: "csrss.exe".to_string(),
            },
            RunningProcess {
                pid: 4200,
                name: "notepad.exe".to_string(),
            },
            RunningProcess {
                pid: 4300,
                name: "code.exe".to_string(),
            },
        ];

        let kill = parse_quick_action_results("kill: note", &[], &processes);
        assert_eq!(kill.len(), 1);
        assert_eq!(kill[0].badge, "KILL");
        assert_eq!(
            kill[0].command,
            QuickCommand::KillProcess {
                pid: 4200,
                name: "notepad.exe".to_string(),
            }
        );

        // Protected processes never show up even with empty filter
        let all_kill = parse_quick_action_results("kill:", &[], &processes);
        assert_eq!(all_kill.len(), 2);
        assert!(all_kill.iter().all(|m| match &m.command {
            QuickCommand::KillProcess { name, .. } => name != "csrss.exe",
            _ => false,
        }));
    }

    #[test]
    fn list_killable_processes_excludes_protected_and_self() {
        let procs = list_killable_processes();
        let my_pid = std::process::id();
        assert!(procs.iter().all(|p| p.pid != my_pid && p.pid > 4));
        assert!(procs
            .iter()
            .all(|p| !is_protected_system_process(&p.name, p.pid)));
    }
}
