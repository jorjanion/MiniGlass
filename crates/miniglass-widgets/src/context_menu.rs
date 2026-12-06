use std::sync::Arc;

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

pub fn show_widget_context_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    inst: &WidgetInstanceConfig,
    edit_mode: bool,
) -> Option<WidgetContextChoice> {
    let header = format!(
        "MiniGlass v{} · {}",
        env!("CARGO_PKG_VERSION"),
        inst.kind.display_name()
    );

    let mut theme_items = vec![
        MenuItem::action(CMD_THEME_GLOBAL, "Use Global Theme")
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
            MenuItem::action(CMD_ADD_BASE + idx as u32, kind.display_name())
                .with_icon(MenuIcon::Widgets)
        })
        .collect();

    let items = vec![
        MenuItem::header(header),
        MenuItem::separator(),
        MenuItem::action(CMD_CONFIGURE, "Configure / Edit...").with_icon(MenuIcon::Settings),
        MenuItem::action(CMD_TOGGLE_EDIT, "Edit Mode")
            .with_icon(MenuIcon::Edit)
            .checked(edit_mode),
        MenuItem::submenu("Theme Override", theme_items).with_icon(MenuIcon::Palette),
        MenuItem::action(CMD_REMOVE, "Remove Widget")
            .with_icon(MenuIcon::Trash)
            .danger(true),
        MenuItem::separator(),
        MenuItem::submenu("Add Widget...", add_items).with_icon(MenuIcon::Plus),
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
