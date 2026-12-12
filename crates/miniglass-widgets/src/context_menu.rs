use std::sync::Arc;

use miniglass_core::i18n::{tr, Language};
use miniglass_core::{ThemeId, WidgetInstanceConfig, WidgetKind};
use miniglass_render::{
    show_glass_context_menu, GlassMenuTheme, MenuIcon, MenuItem, RenderDevice,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetContextChoice {
    Configure,
    ToggleEditMode,
    SetThemeOverride(Option<ThemeId>),
    RemoveWidget,
    AddWidget(WidgetKind),
}

const CMD_CONFIGURE: u32 = 3001;
const CMD_TOGGLE_EDIT: u32 = 3002;
const CMD_REMOVE: u32 = 3003;
const CMD_THEME_GLOBAL: u32 = 3010;
const CMD_THEME_BASE: u32 = 3011;
const CMD_ADD_BASE: u32 = 3030;

const ALL_WIDGET_KINDS: [WidgetKind; 7] = [
    WidgetKind::MediaPlayer,
    WidgetKind::ClockCalendar,
    WidgetKind::TodoNotes,
    WidgetKind::Calculator,
    WidgetKind::AlarmStopwatch,
    WidgetKind::SystemMonitor,
    WidgetKind::Battery,
];

fn localized_widget_kind_name(kind: WidgetKind, lang: Language) -> &'static str {
    match kind {
        WidgetKind::MediaPlayer => tr(lang, "widgets.media_player"),
        WidgetKind::ClockCalendar => tr(lang, "widgets.clock_calendar"),
        WidgetKind::TodoNotes => tr(lang, "widgets.todo_notes"),
        WidgetKind::Calculator => tr(lang, "widgets.calculator"),
        WidgetKind::AlarmStopwatch => tr(lang, "widgets.alarm_stopwatch"),
        WidgetKind::SystemMonitor => tr(lang, "widgets.system_monitor"),
        WidgetKind::Battery => tr(lang, "widgets.battery"),
    }
}

pub fn show_widget_context_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    inst: &WidgetInstanceConfig,
    edit_mode: bool,
    lang: Language,
) -> Option<WidgetContextChoice> {
    let header = format!(
        "MiniGlass v{} · {}",
        env!("CARGO_PKG_VERSION"),
        localized_widget_kind_name(inst.kind, lang)
    );

    let mut theme_items = vec![
        MenuItem::action(CMD_THEME_GLOBAL, tr(lang, "common.default"))
            .with_icon(MenuIcon::Palette)
            .checked(inst.theme_override.is_none()),
        MenuItem::separator(),
    ];
    for (idx, theme_id) in ThemeId::all().iter().enumerate() {
        theme_items.push(
            MenuItem::action(CMD_THEME_BASE + idx as u32, theme_id.display_name())
                .checked(inst.theme_override == Some(*theme_id)),
        );
    }

    let add_items: Vec<MenuItem> = ALL_WIDGET_KINDS
        .iter()
        .enumerate()
        .map(|(idx, kind)| {
            MenuItem::action(
                CMD_ADD_BASE + idx as u32,
                localized_widget_kind_name(*kind, lang),
            )
            .with_icon(MenuIcon::Widgets)
        })
        .collect();

    let items = vec![
        MenuItem::header(header),
        MenuItem::separator(),
        MenuItem::action(CMD_CONFIGURE, tr(lang, "common.edit")).with_icon(MenuIcon::Settings),
        MenuItem::action(CMD_TOGGLE_EDIT, tr(lang, "widgets.edit_mode"))
            .with_icon(MenuIcon::Edit)
            .checked(edit_mode),
        MenuItem::submenu(tr(lang, "themes.preset"), theme_items).with_icon(MenuIcon::Palette),
        MenuItem::action(CMD_REMOVE, tr(lang, "widgets.remove_widget"))
            .with_icon(MenuIcon::Trash)
            .danger(true),
        MenuItem::separator(),
        MenuItem::submenu(tr(lang, "widgets.add_widget"), add_items).with_icon(MenuIcon::Plus),
    ];

    let cmd = show_glass_context_menu(device, theme, &items, None)?;
    match cmd {
        CMD_CONFIGURE => Some(WidgetContextChoice::Configure),
        CMD_TOGGLE_EDIT => Some(WidgetContextChoice::ToggleEditMode),
        CMD_REMOVE => Some(WidgetContextChoice::RemoveWidget),
        CMD_THEME_GLOBAL => Some(WidgetContextChoice::SetThemeOverride(None)),
        c if c >= CMD_THEME_BASE && c < CMD_THEME_BASE + ThemeId::all().len() as u32 => {
            let idx = (c - CMD_THEME_BASE) as usize;
            ThemeId::all()
                .get(idx)
                .copied()
                .map(|t| WidgetContextChoice::SetThemeOverride(Some(t)))
        }
        c if c >= CMD_ADD_BASE && c < CMD_ADD_BASE + ALL_WIDGET_KINDS.len() as u32 => {
            let idx = (c - CMD_ADD_BASE) as usize;
            ALL_WIDGET_KINDS
                .get(idx)
                .copied()
                .map(WidgetContextChoice::AddWidget)
        }
        _ => None,
    }
}
