use std::sync::Arc;

use miniglass_core::config::{
    LauncherConfig, LaunchpadSection, LaunchpadSectionKind, LaunchpadTile,
};
use miniglass_render::{
    show_glass_context_menu, GlassMenuTheme, MenuIcon, MenuItem, RenderDevice,
};

use crate::apps_index::IndexedApp;

pub const BLOCK_PAD_X: f32 = 16.0;
pub const BLOCK_PAD_TOP: f32 = 12.0;
pub const BLOCK_PAD_BOTTOM: f32 = 14.0;
pub const BLOCK_HEADER_H: f32 = 28.0;
pub const BLOCK_GAP: f32 = 16.0;
pub const MIN_BLOCK_W: f32 = 240.0;
pub const MIN_BLOCK_H: f32 = 148.0;
pub const SECTION_SNAP_GRID: f32 = 16.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionDragKind {
    Move,
    ResizeE,
    ResizeS,
    ResizeSE,
}

#[derive(Debug, Clone)]
pub struct SectionDragState {
    pub section_id: String,
    pub kind: SectionDragKind,
    pub start_dip: [f32; 2],
    pub curr_dip: [f32; 2],
    pub orig_rel_rect: [f32; 4],
    pub active: bool,
}

#[derive(Debug, Clone)]
pub struct TileLayoutItem {
    pub section_id: String,
    pub tile_id: String,
    pub tile: LaunchpadTile,
    pub rect: [f32; 4],
    pub index_in_section: usize,
    pub section_kind: LaunchpadSectionKind,
}

#[derive(Debug, Clone)]
pub struct SectionLayoutItem {
    pub section_id: String,
    pub title: String,
    pub kind: LaunchpadSectionKind,
    pub columns: usize,
    pub collapsed: bool,
    pub rel_rect: [f32; 4],
    pub header_rect: [f32; 4],
    pub add_btn_rect: Option<[f32; 4]>,
    pub resize_handle_rect: Option<[f32; 4]>,
    pub bounds_rect: [f32; 4],
    pub tiles: Vec<TileLayoutItem>,
    pub add_slot_rect: Option<[f32; 4]>,
}

#[derive(Debug, Clone)]
pub struct LaunchpadLayoutPlan {
    pub grid_x: f32,
    pub grid_w: f32,
    pub toolbar_y: f32,
    pub edit_btn_rect: [f32; 4],
    pub add_section_btn_rect: Option<[f32; 4]>,
    pub sections: Vec<SectionLayoutItem>,
    pub content_top: f32,
    pub content_bottom: f32,
    pub max_scroll_y: f32,
}

#[derive(Debug, Clone)]
pub struct DropTarget {
    pub section_id: String,
    pub insert_index: usize,
    pub indicator_rect: [f32; 4],
}

#[derive(Debug, Clone)]
pub struct DragTileState {
    pub source_section_id: String,
    pub source_tile_id: String,
    pub label: String,
    pub start_dip: [f32; 2],
    pub curr_dip: [f32; 2],
    pub active: bool,
    pub drop_target: Option<DropTarget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileWizardKind {
    App,
    Widget,
    Shortcut,
    Action,
}

impl TileWizardKind {
    pub const ALL: [Self; 4] = [Self::App, Self::Widget, Self::Shortcut, Self::Action];

    pub fn title(self) -> &'static str {
        match self {
            Self::App => "Application",
            Self::Widget => "Live Widget",
            Self::Shortcut => "Folder or Website",
            Self::Action => "System Action",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::App => "Pick from installed Windows apps or browse an .exe",
            Self::Widget => "Pin Clock, Now Playing, System Stats, Battery & more",
            Self::Shortcut => "Open a local folder, website URL, or custom command",
            Self::Action => "Wallpaper, themes, screensaver & Windows power controls",
        }
    }

    pub fn badge_tag(self) -> &'static str {
        match self {
            Self::App => "APP",
            Self::Widget => "WIDGET",
            Self::Shortcut => "LINK",
            Self::Action => "CMD",
        }
    }

    pub fn step2_title(self) -> &'static str {
        match self {
            Self::App => "Choose an Application",
            Self::Widget => "Choose a Live Widget",
            Self::Shortcut => "Folder, Website or Custom Path",
            Self::Action => "Choose a System Action",
        }
    }

    pub fn from_tile_kind(kind: &str, action: &str) -> Self {
        if kind == "widget" || action.starts_with("widget:") {
            Self::Widget
        } else if action.starts_with("miniglass://") || kind == "command" || kind == "button" {
            Self::Action
        } else if kind == "url" || kind == "shortcut" || action.starts_with("http") {
            Self::Shortcut
        } else {
            Self::App
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddTileStep {
    ChooseKind,
    Pick(TileWizardKind),
}

#[derive(Debug, Clone, Copy)]
pub struct WidgetPreset {
    pub label: &'static str,
    pub description: &'static str,
    pub action: &'static str,
}

pub const WIDGET_PRESETS: [WidgetPreset; 7] = [
    WidgetPreset {
        label: "Clock & Calendar",
        description: "Live local time and date tile or desktop widget",
        action: "widget:clock_calendar",
    },
    WidgetPreset {
        label: "Now Playing",
        description: "Shows active track, artist & playback controls",
        action: "widget:media_player",
    },
    WidgetPreset {
        label: "System Monitor",
        description: "Live CPU, GPU and memory telemetry",
        action: "widget:system_monitor",
    },
    WidgetPreset {
        label: "Peripheral Batteries",
        description: "Battery levels for wireless headsets & mice",
        action: "widget:battery",
    },
    WidgetPreset {
        label: "To-Dos & Notes",
        description: "Quick tasks and sticky desktop notes",
        action: "widget:todo_notes",
    },
    WidgetPreset {
        label: "Calculator",
        description: "Compact floating glass calculator",
        action: "widget:calculator",
    },
    WidgetPreset {
        label: "Alarms & Stopwatch",
        description: "Timers, stopwatch and desktop alarms",
        action: "widget:alarm_stopwatch",
    },
];

#[derive(Debug, Clone, Copy)]
pub struct SystemActionPreset {
    pub label: &'static str,
    pub description: &'static str,
    pub action: &'static str,
    pub tile_kind: &'static str,
}

pub const SYSTEM_ACTION_PRESETS: [SystemActionPreset; 14] = [
    SystemActionPreset {
        label: "MiniGlass Settings",
        description: "Open Control Center & configuration",
        action: "miniglass://settings",
        tile_kind: "command",
    },
    SystemActionPreset {
        label: "Next Wallpaper",
        description: "Switch to the next curated wallpaper",
        action: "miniglass://next_wallpaper",
        tile_kind: "button",
    },
    SystemActionPreset {
        label: "Previous Wallpaper",
        description: "Go back to the previous wallpaper",
        action: "miniglass://prev_wallpaper",
        tile_kind: "button",
    },
    SystemActionPreset {
        label: "Toggle Edit Widgets",
        description: "Enable or exit desktop widget layout mode",
        action: "miniglass://edit_widgets",
        tile_kind: "button",
    },
    SystemActionPreset {
        label: "Preview Screensaver",
        description: "Launch OLED animated screensaver right away",
        action: "miniglass://screensaver",
        tile_kind: "button",
    },
    SystemActionPreset {
        label: "Liquid Glass Theme",
        description: "Switch MiniGlass look to Liquid Glass",
        action: "miniglass://theme_liquid",
        tile_kind: "button",
    },
    SystemActionPreset {
        label: "Frosted Matte Theme",
        description: "Switch MiniGlass look to Frosted Matte",
        action: "miniglass://theme_matte",
        tile_kind: "button",
    },
    SystemActionPreset {
        label: "OLED Pure Theme",
        description: "Switch to true black OLED Pure theme",
        action: "miniglass://theme_oled",
        tile_kind: "button",
    },
    SystemActionPreset {
        label: "Crystal Light Theme",
        description: "Switch to bright Crystal Light theme",
        action: "miniglass://theme_light",
        tile_kind: "button",
    },
    SystemActionPreset {
        label: "Restore Taskbar",
        description: "Bring back the native Windows taskbar",
        action: "miniglass://restore_taskbar",
        tile_kind: "command",
    },
    SystemActionPreset {
        label: "Lock PC",
        description: "Lock the current Windows session",
        action: "miniglass://lock",
        tile_kind: "command",
    },
    SystemActionPreset {
        label: "Sleep",
        description: "Put the computer to sleep",
        action: "miniglass://sleep",
        tile_kind: "command",
    },
    SystemActionPreset {
        label: "Restart PC",
        description: "Reboot Windows",
        action: "miniglass://restart",
        tile_kind: "command",
    },
    SystemActionPreset {
        label: "Shut Down PC",
        description: "Power off Windows",
        action: "miniglass://shutdown",
        tile_kind: "command",
    },
];

pub const ACCENT_SWATCHES: [(&str, &str); 7] = [
    ("Auto", ""),
    ("Sky", "#38BDF8"),
    ("Violet", "#A855F7"),
    ("Rose", "#EC4899"),
    ("Emerald", "#22C55E"),
    ("Amber", "#F59E0B"),
    ("Red", "#EF4444"),
];

pub fn quick_shortcut_presets() -> Vec<(String, String, String)> {
    let profile = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\Users\\Public".to_string());
    let join = |sub: &str| {
        std::path::Path::new(&profile)
            .join(sub)
            .to_string_lossy()
            .into_owned()
    };
    vec![
        ("Downloads".into(), join("Downloads"), "shortcut".into()),
        ("Documents".into(), join("Documents"), "shortcut".into()),
        ("Desktop".into(), join("Desktop"), "shortcut".into()),
        ("Pictures".into(), join("Pictures"), "shortcut".into()),
        ("User Home".into(), profile, "shortcut".into()),
        ("Google".into(), "https://www.google.com".into(), "url".into()),
        ("YouTube".into(), "https://www.youtube.com".into(), "url".into()),
        ("GitHub".into(), "https://github.com".into(), "url".into()),
        ("ChatGPT".into(), "https://chatgpt.com".into(), "url".into()),
    ]
}

pub fn infer_shortcut_kind(target: &str) -> &'static str {
    let t = target.trim().to_ascii_lowercase();
    if t.starts_with("http://") || t.starts_with("https://") {
        "url"
    } else if t.ends_with(".exe") {
        "app"
    } else {
        "shortcut"
    }
}

pub fn infer_label_from_target(target: &str) -> String {
    let trimmed = target.trim().trim_matches('"');
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        let without_scheme = trimmed
            .split_once("://")
            .map(|(_, rest)| rest)
            .unwrap_or(trimmed);
        let host = without_scheme
            .split('/')
            .next()
            .unwrap_or(without_scheme)
            .trim_start_matches("www.");
        if !host.is_empty() {
            return host.to_string();
        }
    }
    if let Some(stem) = std::path::Path::new(trimmed)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return stem.to_string();
    }
    if let Some(name) = std::path::Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return name.to_string();
    }
    trimmed.to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModalMode {
    EditTile {
        section_id: String,
        tile_id: String,
    },
    AddTile {
        section_id: String,
        section_title: String,
        step: AddTileStep,
        replace_tile_id: Option<String>,
    },
    RenameSection {
        section_id: String,
    },
}

#[derive(Debug, Clone)]
pub struct LaunchpadModal {
    pub mode: ModalMode,
    pub active_field: usize,
    pub search_query: String,
    pub scroll_y: f32,
    pub max_scroll_y: f32,
    pub label: String,
    pub action: String,
    pub tile_kind: String,
    pub icon_path: String,
    pub accent_hex: String,
}

impl LaunchpadModal {
    pub fn for_edit_tile(section_id: String, tile: &LaunchpadTile) -> Self {
        Self {
            mode: ModalMode::EditTile {
                section_id,
                tile_id: tile.id.clone(),
            },
            active_field: 0,
            search_query: String::new(),
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            label: tile.label.clone(),
            action: tile.action.clone(),
            tile_kind: if tile.tile_kind.is_empty() {
                "app".into()
            } else {
                tile.tile_kind.clone()
            },
            icon_path: tile.icon_path.clone().unwrap_or_default(),
            accent_hex: tile.accent_hex.clone().unwrap_or_default(),
        }
    }

    pub fn for_add_tile(section_id: String, section_title: String) -> Self {
        Self {
            mode: ModalMode::AddTile {
                section_id,
                section_title,
                step: AddTileStep::ChooseKind,
                replace_tile_id: None,
            },
            active_field: 0,
            search_query: String::new(),
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            label: String::new(),
            action: String::new(),
            tile_kind: "app".into(),
            icon_path: String::new(),
            accent_hex: String::new(),
        }
    }

    pub fn for_rename_section(section_id: String, current_title: &str) -> Self {
        Self {
            mode: ModalMode::RenameSection { section_id },
            active_field: 0,
            search_query: String::new(),
            scroll_y: 0.0,
            max_scroll_y: 0.0,
            label: current_title.to_string(),
            action: String::new(),
            tile_kind: String::new(),
            icon_path: String::new(),
            accent_hex: String::new(),
        }
    }

    pub fn select_wizard_kind(&mut self, kind: TileWizardKind) {
        if let ModalMode::AddTile { step, .. } = &mut self.mode {
            *step = AddTileStep::Pick(kind);
            self.active_field = 0;
            self.search_query.clear();
            self.scroll_y = 0.0;
            self.max_scroll_y = 0.0;
            self.label.clear();
            self.action.clear();
            self.tile_kind = match kind {
                TileWizardKind::App => "app",
                TileWizardKind::Widget => "widget",
                TileWizardKind::Shortcut => "shortcut",
                TileWizardKind::Action => "command",
            }
            .to_string();
        }
    }

    pub fn back_to_kind_picker(&mut self) {
        if let ModalMode::AddTile { step, .. } = &mut self.mode {
            *step = AddTileStep::ChooseKind;
            self.scroll_y = 0.0;
            self.max_scroll_y = 0.0;
        }
    }

    pub fn field_count(&self) -> usize {
        match &self.mode {
            ModalMode::RenameSection { .. } => 1,
            ModalMode::EditTile { .. } => 2,
            ModalMode::AddTile { step, .. } => match step {
                AddTileStep::ChooseKind => 0,
                AddTileStep::Pick(TileWizardKind::App) => 1,
                AddTileStep::Pick(TileWizardKind::Shortcut) => 2,
                AddTileStep::Pick(TileWizardKind::Widget | TileWizardKind::Action) => 0,
            },
        }
    }

    pub fn accepts_text_input(&self) -> bool {
        self.field_count() > 0
    }

    pub fn can_submit(&self) -> bool {
        match &self.mode {
            ModalMode::RenameSection { .. } => !self.label.trim().is_empty(),
            ModalMode::EditTile { .. } => !self.action.trim().is_empty(),
            ModalMode::AddTile { step, .. } => match step {
                AddTileStep::Pick(TileWizardKind::Shortcut) => !self.action.trim().is_empty(),
                _ => false,
            },
        }
    }

    pub fn push_char(&mut self, ch: char) {
        match &self.mode {
            ModalMode::RenameSection { .. } => self.label.push(ch),
            ModalMode::EditTile { .. } => match self.active_field {
                0 => self.label.push(ch),
                1 => self.action.push(ch),
                _ => {}
            },
            ModalMode::AddTile { step, .. } => match step {
                AddTileStep::Pick(TileWizardKind::App) => {
                    self.search_query.push(ch);
                    self.scroll_y = 0.0;
                }
                AddTileStep::Pick(TileWizardKind::Shortcut) => match self.active_field {
                    0 => self.label.push(ch),
                    1 => self.action.push(ch),
                    _ => {}
                },
                _ => {}
            },
        }
    }

    pub fn push_str(&mut self, text: &str) {
        for ch in text.chars().filter(|c| !c.is_control()) {
            self.push_char(ch);
        }
    }

    pub fn pop_char(&mut self) {
        match &self.mode {
            ModalMode::RenameSection { .. } => {
                self.label.pop();
            }
            ModalMode::EditTile { .. } => match self.active_field {
                0 => {
                    self.label.pop();
                }
                1 => {
                    self.action.pop();
                }
                _ => {}
            },
            ModalMode::AddTile { step, .. } => match step {
                AddTileStep::Pick(TileWizardKind::App) => {
                    self.search_query.pop();
                    self.scroll_y = 0.0;
                }
                AddTileStep::Pick(TileWizardKind::Shortcut) => match self.active_field {
                    0 => {
                        self.label.pop();
                    }
                    1 => {
                        self.action.pop();
                    }
                    _ => {}
                },
                _ => {}
            },
        }
    }

    pub fn next_field(&mut self) {
        let n = self.field_count();
        if n > 0 {
            self.active_field = (self.active_field + 1) % n;
        }
    }

    pub fn prev_field(&mut self) {
        let n = self.field_count();
        if n > 0 {
            self.active_field = if self.active_field == 0 {
                n - 1
            } else {
                self.active_field - 1
            };
        }
    }
}

pub enum ContextMenuOutcome {
    None,
    LaunchTile,
    EditTile,
    MoveTileLeft,
    MoveTileRight,
    MoveTileToSection(String),
    DuplicateTile,
    RemoveTile,
    AddCustomTile(String),
    AddPresetTile {
        section_id: String,
        label: String,
        action: String,
        tile_kind: String,
    },
    AddSection,
    RenameSection(String),
    SetSectionKind(String, LaunchpadSectionKind),
    SetSectionCols(String, usize),
    MoveSection(String, isize),
    ResetSectionGeometry(String),
    DeleteSection(String),
    ToggleEditMode,
    OpenLauncherSettings,
}

pub fn hit_test_section_resize(
    sec: &SectionLayoutItem,
    dx: f32,
    dy: f32,
) -> Option<SectionDragKind> {
    if sec.collapsed {
        return None;
    }
    let [bx, by, bw, bh] = sec.bounds_rect;
    if dx < bx || dx > bx + bw + 6.0 || dy < by || dy > by + bh + 6.0 {
        return None;
    }
    if dx >= bx + bw - 22.0 && dy >= by + bh - 22.0 {
        return Some(SectionDragKind::ResizeSE);
    }
    if dx >= bx + bw - 10.0 && dy >= by + 12.0 && dy <= by + bh {
        return Some(SectionDragKind::ResizeE);
    }
    if dy >= by + bh - 10.0 && dx >= bx + 12.0 && dx <= bx + bw {
        return Some(SectionDragKind::ResizeS);
    }
    None
}

pub fn is_widget_tile(tile: &LaunchpadTile) -> bool {
    tile.tile_kind == "widget" || tile.action.starts_with("widget:")
}

pub fn parse_accent_hex(hex: &str) -> Option<[f32; 4]> {
    let s = hex.trim().trim_start_matches('#');
    if s.len() != 6 && s.len() != 8 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()? as f32 / 255.0;
    let g = u8::from_str_radix(&s[2..4], 16).ok()? as f32 / 255.0;
    let b = u8::from_str_radix(&s[4..6], 16).ok()? as f32 / 255.0;
    let a = if s.len() == 8 {
        u8::from_str_radix(&s[6..8], 16).ok()? as f32 / 255.0
    } else {
        1.0
    };
    Some([r, g, b, a])
}

pub fn compute_launchpad_plan(
    dip_w: f32,
    dip_h: f32,
    search_rect: [f32; 4],
    base_cols: usize,
    sections: &[LaunchpadSection],
    edit_mode: bool,
    scroll_y: f32,
) -> LaunchpadLayoutPlan {
    let _ = base_cols;
    let canvas_margin_x = (dip_w * 0.03).clamp(24.0, 48.0);
    let grid_w = (dip_w - canvas_margin_x * 2.0)
        .max(search_rect[2].min((dip_w - 32.0).max(280.0)));
    let grid_x = (dip_w - grid_w) * 0.5;
    let toolbar_y = search_rect[1] + search_rect[3] + 16.0;

    let edit_w = if edit_mode { 112.0 } else { 104.0 };
    let edit_btn_rect = [grid_x + grid_w - edit_w, toolbar_y, edit_w, 26.0];
    let add_section_btn_rect = if edit_mode {
        Some([edit_btn_rect[0] - 118.0, toolbar_y, 110.0, 26.0])
    } else {
        None
    };

    let content_top = toolbar_y + 34.0;
    let mut out_sections = Vec::with_capacity(sections.len());
    let mut auto_x = 0.0f32;
    let mut auto_y = 0.0f32;
    let mut auto_row_h = 0.0f32;
    let mut max_bottom_rel = 0.0f32;
    let any_manual_pos = sections.iter().any(|s| s.x.is_some() && s.y.is_some());

    for sec in sections {
        let min_w = MIN_BLOCK_W.min(grid_w);
        let bw = if let Some(w) = sec.width {
            w.clamp(min_w, grid_w)
        } else if sections.len() > 1 && grid_w >= 880.0 {
            ((grid_w - BLOCK_GAP) * 0.5).floor()
        } else {
            grid_w
        };
        let inner_w = (bw - BLOCK_PAD_X * 2.0).max(160.0);

        // Compute inner tiles relative to (0.0, 0.0) of the inner content region
        let mut local_tiles: Vec<(usize, &LaunchpadTile, [f32; 4])> =
            Vec::with_capacity(sec.tiles.len());
        let mut local_add_slot: Option<[f32; 4]> = None;
        let mut content_h = 0.0f32;

        if !sec.collapsed {
            match sec.kind {
                LaunchpadSectionKind::WidgetsStrip => {
                    let cols = ((inner_w + 12.0) / 228.0).floor().clamp(1.0, 6.0) as usize;
                    let card_gap = 12.0;
                    let card_w =
                        (inner_w - card_gap * (cols.saturating_sub(1) as f32)) / cols as f32;
                    let card_h = 98.0;
                    let row_gap = 12.0;
                    let count = sec.tiles.len();
                    for (idx, tile) in sec.tiles.iter().enumerate() {
                        let r = idx / cols;
                        let c = idx % cols;
                        local_tiles.push((
                            idx,
                            tile,
                            [
                                c as f32 * (card_w + card_gap),
                                r as f32 * (card_h + row_gap),
                                card_w,
                                card_h,
                            ],
                        ));
                    }
                    let total_items = count + usize::from(edit_mode);
                    if edit_mode {
                        let r = count / cols;
                        let c = count % cols;
                        local_add_slot = Some([
                            c as f32 * (card_w + card_gap),
                            r as f32 * (card_h + row_gap),
                            card_w,
                            card_h,
                        ]);
                    }
                    let rows = total_items.max(1).div_ceil(cols);
                    content_h = rows as f32 * card_h + rows.saturating_sub(1) as f32 * row_gap;
                }
                LaunchpadSectionKind::TileGrid => {
                    let cols = ((inner_w + 10.0) / 112.0).floor().clamp(2.0, 12.0) as usize;
                    let min_gap = 10.0;
                    let tile_w = ((inner_w - min_gap * (cols.saturating_sub(1) as f32))
                        / cols as f32)
                        .clamp(76.0, 126.0);
                    let tile_h = 112.0;
                    let tile_gap = if cols > 1 {
                        (inner_w - cols as f32 * tile_w) / (cols - 1) as f32
                    } else {
                        0.0
                    };
                    let row_gap = 12.0;
                    let mut cur_col = 0usize;
                    let mut cur_row = 0usize;
                    for (idx, tile) in sec.tiles.iter().enumerate() {
                        let span = if is_widget_tile(tile) {
                            2.min(cols)
                        } else {
                            1
                        };
                        if cur_col + span > cols {
                            cur_col = 0;
                            cur_row += 1;
                        }
                        let w = tile_w * span as f32 + tile_gap * (span.saturating_sub(1) as f32);
                        local_tiles.push((
                            idx,
                            tile,
                            [
                                cur_col as f32 * (tile_w + tile_gap),
                                cur_row as f32 * (tile_h + row_gap),
                                w,
                                tile_h,
                            ],
                        ));
                        cur_col += span;
                        if cur_col >= cols {
                            cur_col = 0;
                            cur_row += 1;
                        }
                    }
                    if edit_mode {
                        if cur_col >= cols {
                            cur_col = 0;
                            cur_row += 1;
                        }
                        local_add_slot = Some([
                            cur_col as f32 * (tile_w + tile_gap),
                            cur_row as f32 * (tile_h + row_gap),
                            tile_w,
                            tile_h,
                        ]);
                        cur_col += 1;
                    }
                    let rows = (cur_row + usize::from(cur_col > 0)).max(1);
                    content_h = rows as f32 * tile_h + rows.saturating_sub(1) as f32 * row_gap;
                }
                LaunchpadSectionKind::ShortcutsBar => {
                    let cols = ((inner_w + 10.0) / 156.0).floor().clamp(1.0, 8.0) as usize;
                    let gap = 10.0;
                    let chip_w = (inner_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32;
                    let chip_h = 46.0;
                    let row_gap = 10.0;
                    let count = sec.tiles.len();
                    for (idx, tile) in sec.tiles.iter().enumerate() {
                        let r = idx / cols;
                        let c = idx % cols;
                        local_tiles.push((
                            idx,
                            tile,
                            [
                                c as f32 * (chip_w + gap),
                                r as f32 * (chip_h + row_gap),
                                chip_w,
                                chip_h,
                            ],
                        ));
                    }
                    let total_items = count + usize::from(edit_mode);
                    if edit_mode {
                        let r = count / cols;
                        let c = count % cols;
                        local_add_slot = Some([
                            c as f32 * (chip_w + gap),
                            r as f32 * (chip_h + row_gap),
                            chip_w,
                            chip_h,
                        ]);
                    }
                    let rows = total_items.max(1).div_ceil(cols);
                    content_h = rows as f32 * chip_h + rows.saturating_sub(1) as f32 * row_gap;
                }
            }
        }

        let natural_h = if sec.collapsed {
            BLOCK_PAD_TOP + BLOCK_HEADER_H + BLOCK_PAD_BOTTOM
        } else {
            BLOCK_PAD_TOP + BLOCK_HEADER_H + 8.0 + content_h + BLOCK_PAD_BOTTOM
        };
        let bh = if sec.collapsed {
            natural_h
        } else if let Some(h) = sec.height {
            h.max(MIN_BLOCK_H)
        } else {
            natural_h
        };

        let (rel_x, rel_y) = match (sec.x, sec.y) {
            (Some(sx), Some(sy)) => (sx.clamp(0.0, (grid_w - bw).max(0.0)), sy.max(0.0)),
            _ => {
                if any_manual_pos && auto_x == 0.0 && auto_y == 0.0 && max_bottom_rel > 0.0 {
                    auto_y = max_bottom_rel + BLOCK_GAP;
                }
                if auto_x > 0.0 && auto_x + bw > grid_w + 0.5 {
                    auto_x = 0.0;
                    auto_y += auto_row_h + BLOCK_GAP;
                    auto_row_h = 0.0;
                }
                let rx = auto_x;
                let ry = auto_y;
                auto_x += bw + BLOCK_GAP;
                auto_row_h = auto_row_h.max(bh);
                (rx, ry)
            }
        };

        max_bottom_rel = max_bottom_rel.max(rel_y + bh);

        let bx = grid_x + rel_x;
        let by = content_top + rel_y - scroll_y;
        let bounds_rect = [bx, by, bw, bh];
        let header_rect = [
            bx + BLOCK_PAD_X,
            by + BLOCK_PAD_TOP,
            (bw - BLOCK_PAD_X * 2.0).max(120.0),
            BLOCK_HEADER_H,
        ];
        let add_btn_rect = if edit_mode {
            Some([
                header_rect[0] + header_rect[2] - 78.0,
                header_rect[1] + 3.0,
                78.0,
                22.0,
            ])
        } else {
            None
        };
        let resize_handle_rect = if edit_mode && !sec.collapsed {
            Some([bx + bw - 20.0, by + bh - 20.0, 16.0, 16.0])
        } else {
            None
        };

        let tiles_ox = bx + BLOCK_PAD_X;
        let tiles_oy = by + BLOCK_PAD_TOP + BLOCK_HEADER_H + 8.0;
        let sec_tiles = local_tiles
            .into_iter()
            .map(|(idx, tile, r)| TileLayoutItem {
                section_id: sec.id.clone(),
                tile_id: tile.id.clone(),
                tile: tile.clone(),
                rect: [tiles_ox + r[0], tiles_oy + r[1], r[2], r[3]],
                index_in_section: idx,
                section_kind: sec.kind,
            })
            .collect();
        let add_slot_rect = local_add_slot.map(|r| [tiles_ox + r[0], tiles_oy + r[1], r[2], r[3]]);

        out_sections.push(SectionLayoutItem {
            section_id: sec.id.clone(),
            title: sec.title.clone(),
            kind: sec.kind,
            columns: sec.columns,
            collapsed: sec.collapsed,
            rel_rect: [rel_x, rel_y, bw, bh],
            header_rect,
            add_btn_rect,
            resize_handle_rect,
            bounds_rect,
            tiles: sec_tiles,
            add_slot_rect,
        });
    }

    let unscrolled_bottom = content_top + max_bottom_rel + 16.0;
    let viewport_bottom = (dip_h - 38.0).max(content_top + 120.0);
    let max_scroll_y = (unscrolled_bottom - viewport_bottom).max(0.0);

    LaunchpadLayoutPlan {
        grid_x,
        grid_w,
        toolbar_y,
        edit_btn_rect,
        add_section_btn_rect,
        sections: out_sections,
        content_top,
        content_bottom: unscrolled_bottom,
        max_scroll_y,
    }
}

pub fn compute_drop_target(plan: &LaunchpadLayoutPlan, cursor_dip: [f32; 2]) -> Option<DropTarget> {
    let [cx, cy] = cursor_dip;
    let sec = plan
        .sections
        .iter()
        .find(|s| {
            !s.collapsed
                && cx >= s.bounds_rect[0]
                && cx <= s.bounds_rect[0] + s.bounds_rect[2]
                && cy >= s.bounds_rect[1]
                && cy <= s.bounds_rect[1] + s.bounds_rect[3]
        })
        .or_else(|| {
            plan.sections
                .iter()
                .filter(|s| !s.collapsed)
                .min_by(|a, b| {
                    let da = (cx - (a.bounds_rect[0] + a.bounds_rect[2] * 0.5))
                        .hypot(cy - (a.bounds_rect[1] + a.bounds_rect[3] * 0.5));
                    let db = (cx - (b.bounds_rect[0] + b.bounds_rect[2] * 0.5))
                        .hypot(cy - (b.bounds_rect[1] + b.bounds_rect[3] * 0.5));
                    da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                })
        })?;

    if sec.tiles.is_empty() {
        let r = sec.add_slot_rect.unwrap_or([
            sec.header_rect[0],
            sec.header_rect[1] + 34.0,
            100.0,
            64.0,
        ]);
        return Some(DropTarget {
            section_id: sec.section_id.clone(),
            insert_index: 0,
            indicator_rect: [r[0] - 4.0, r[1] + 4.0, 4.0, (r[3] - 8.0).max(24.0)],
        });
    }

    let mut best_idx = 0usize;
    let mut best_dist = f32::MAX;
    let mut best_rect = sec.tiles[0].rect;
    let mut after = false;

    for t in &sec.tiles {
        let tx = t.rect[0] + t.rect[2] * 0.5;
        let ty = t.rect[1] + t.rect[3] * 0.5;
        let d = (cx - tx).hypot(cy - ty);
        if d < best_dist {
            best_dist = d;
            best_idx = t.index_in_section;
            best_rect = t.rect;
            after = cx > tx;
        }
    }

    let insert_index = if after { best_idx + 1 } else { best_idx };
    let ind_x = if after {
        best_rect[0] + best_rect[2] + 3.0
    } else {
        best_rect[0] - 6.0
    };
    Some(DropTarget {
        section_id: sec.section_id.clone(),
        insert_index,
        indicator_rect: [ind_x, best_rect[1] + 6.0, 4.0, (best_rect[3] - 12.0).max(20.0)],
    })
}

fn normalize_orders(cfg: &mut LauncherConfig) {
    for (si, sec) in cfg.sections.iter_mut().enumerate() {
        sec.order = si;
        for (ti, tile) in sec.tiles.iter_mut().enumerate() {
            tile.order = ti;
        }
    }
    cfg.tiles = cfg
        .sections
        .iter()
        .flat_map(|s| s.tiles.iter().cloned())
        .collect();
}

pub fn generate_unique_id(prefix: &str, existing: &[String]) -> String {
    for n in 1..10_000 {
        let candidate = format!("{prefix}-{n}");
        if !existing.iter().any(|e| e == &candidate) {
            return candidate;
        }
    }
    format!("{prefix}-x")
}

pub fn move_tile_in_section(
    cfg: &mut LauncherConfig,
    section_id: &str,
    tile_id: &str,
    delta: isize,
) -> bool {
    cfg.ensure_sections_initialized();
    let Some(sec) = cfg.sections.iter_mut().find(|s| s.id == section_id) else {
        return false;
    };
    let Some(idx) = sec.tiles.iter().position(|t| t.id == tile_id) else {
        return false;
    };
    let new_idx = (idx as isize + delta).clamp(0, sec.tiles.len().saturating_sub(1) as isize) as usize;
    if new_idx == idx {
        return false;
    }
    let item = sec.tiles.remove(idx);
    sec.tiles.insert(new_idx, item);
    normalize_orders(cfg);
    true
}

pub fn move_tile_to_section(
    cfg: &mut LauncherConfig,
    src_section_id: &str,
    tile_id: &str,
    dst_section_id: &str,
    insert_idx: Option<usize>,
) -> bool {
    cfg.ensure_sections_initialized();
    let Some(src_idx) = cfg.sections.iter().position(|s| s.id == src_section_id) else {
        return false;
    };
    let Some(dst_idx) = cfg.sections.iter().position(|s| s.id == dst_section_id) else {
        return false;
    };
    let Some(tile_pos) = cfg.sections[src_idx]
        .tiles
        .iter()
        .position(|t| t.id == tile_id)
    else {
        return false;
    };
    let tile = cfg.sections[src_idx].tiles.remove(tile_pos);
    let mut target_pos = insert_idx.unwrap_or(cfg.sections[dst_idx].tiles.len());
    if src_idx == dst_idx && tile_pos < target_pos {
        target_pos = target_pos.saturating_sub(1);
    }
    let bounded = target_pos.min(cfg.sections[dst_idx].tiles.len());
    cfg.sections[dst_idx].tiles.insert(bounded, tile);
    normalize_orders(cfg);
    true
}

pub fn duplicate_tile(cfg: &mut LauncherConfig, section_id: &str, tile_id: &str) -> bool {
    cfg.ensure_sections_initialized();
    let all_ids: Vec<String> = cfg
        .sections
        .iter()
        .flat_map(|s| s.tiles.iter().map(|t| t.id.clone()))
        .collect();
    let Some(sec) = cfg.sections.iter_mut().find(|s| s.id == section_id) else {
        return false;
    };
    let Some(pos) = sec.tiles.iter().position(|t| t.id == tile_id) else {
        return false;
    };
    let mut copy = sec.tiles[pos].clone();
    copy.id = generate_unique_id("tile", &all_ids);
    copy.label = format!("{} Copy", copy.label);
    sec.tiles.insert(pos + 1, copy);
    normalize_orders(cfg);
    true
}

pub fn remove_tile(cfg: &mut LauncherConfig, section_id: &str, tile_id: &str) -> bool {
    cfg.ensure_sections_initialized();
    let Some(sec) = cfg.sections.iter_mut().find(|s| s.id == section_id) else {
        return false;
    };
    let before = sec.tiles.len();
    sec.tiles.retain(|t| t.id != tile_id);
    if sec.tiles.len() == before {
        return false;
    }
    normalize_orders(cfg);
    true
}

pub fn upsert_tile(
    cfg: &mut LauncherConfig,
    section_id: &str,
    existing_tile_id: Option<&str>,
    mut tile: LaunchpadTile,
) -> bool {
    cfg.ensure_sections_initialized();
    let all_ids: Vec<String> = cfg
        .sections
        .iter()
        .flat_map(|s| s.tiles.iter().map(|t| t.id.clone()))
        .collect();
    let Some(sec) = cfg.sections.iter_mut().find(|s| s.id == section_id) else {
        return false;
    };
    if let Some(id) = existing_tile_id {
        if let Some(existing) = sec.tiles.iter_mut().find(|t| t.id == id) {
            tile.id = existing.id.clone();
            *existing = tile;
            normalize_orders(cfg);
            return true;
        }
    }
    if tile.id.is_empty() || all_ids.iter().any(|x| x == &tile.id) {
        tile.id = generate_unique_id("tile", &all_ids);
    }
    sec.tiles.push(tile);
    normalize_orders(cfg);
    true
}

pub fn add_section(
    cfg: &mut LauncherConfig,
    title: &str,
    kind: LaunchpadSectionKind,
) -> String {
    cfg.ensure_sections_initialized();
    let ids: Vec<String> = cfg.sections.iter().map(|s| s.id.clone()).collect();
    let id = generate_unique_id("sec", &ids);
    let columns = match kind {
        LaunchpadSectionKind::WidgetsStrip => 3,
        LaunchpadSectionKind::TileGrid | LaunchpadSectionKind::ShortcutsBar => cfg.columns.clamp(3, 8),
    };
    cfg.sections.push(LaunchpadSection {
        id: id.clone(),
        title: title.to_string(),
        kind,
        columns,
        collapsed: false,
        order: cfg.sections.len(),
        x: None,
        y: None,
        width: None,
        height: None,
        tiles: Vec::new(),
    });
    normalize_orders(cfg);
    id
}

pub fn rename_section(cfg: &mut LauncherConfig, section_id: &str, new_title: &str) -> bool {
    cfg.ensure_sections_initialized();
    let trimmed = new_title.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Some(sec) = cfg.sections.iter_mut().find(|s| s.id == section_id) else {
        return false;
    };
    sec.title = trimmed.to_string();
    true
}

pub fn set_section_kind_and_cols(
    cfg: &mut LauncherConfig,
    section_id: &str,
    kind: Option<LaunchpadSectionKind>,
    cols: Option<usize>,
) -> bool {
    cfg.ensure_sections_initialized();
    let Some(sec) = cfg.sections.iter_mut().find(|s| s.id == section_id) else {
        return false;
    };
    if let Some(k) = kind {
        sec.kind = k;
        if k == LaunchpadSectionKind::WidgetsStrip && sec.columns > 4 {
            sec.columns = 3;
        } else if k != LaunchpadSectionKind::WidgetsStrip && sec.columns < 3 {
            sec.columns = 6;
        }
    }
    if let Some(c) = cols {
        sec.columns = c.clamp(1, 8);
    }
    true
}

pub fn move_section(cfg: &mut LauncherConfig, section_id: &str, delta: isize) -> bool {
    cfg.ensure_sections_initialized();
    let Some(idx) = cfg.sections.iter().position(|s| s.id == section_id) else {
        return false;
    };
    let new_idx =
        (idx as isize + delta).clamp(0, cfg.sections.len().saturating_sub(1) as isize) as usize;
    if new_idx == idx {
        return false;
    }
    let sec = cfg.sections.remove(idx);
    cfg.sections.insert(new_idx, sec);
    normalize_orders(cfg);
    true
}

pub fn set_section_geometry(
    cfg: &mut LauncherConfig,
    section_id: &str,
    x: f32,
    y: f32,
    width: f32,
    height: Option<f32>,
) -> bool {
    cfg.ensure_sections_initialized();
    let Some(sec) = cfg.sections.iter_mut().find(|s| s.id == section_id) else {
        return false;
    };
    sec.x = Some(x);
    sec.y = Some(y);
    sec.width = Some(width);
    sec.height = height;
    true
}

pub fn reset_section_geometry(cfg: &mut LauncherConfig, section_id: &str) -> bool {
    cfg.ensure_sections_initialized();
    let Some(sec) = cfg.sections.iter_mut().find(|s| s.id == section_id) else {
        return false;
    };
    let changed =
        sec.x.is_some() || sec.y.is_some() || sec.width.is_some() || sec.height.is_some();
    sec.x = None;
    sec.y = None;
    sec.width = None;
    sec.height = None;
    changed
}

pub fn delete_section(cfg: &mut LauncherConfig, section_id: &str) -> bool {
    cfg.ensure_sections_initialized();
    if cfg.sections.len() <= 1 {
        return false;
    }
    let before = cfg.sections.len();
    cfg.sections.retain(|s| s.id != section_id);
    if cfg.sections.len() == before {
        return false;
    }
    normalize_orders(cfg);
    true
}

pub fn toggle_section_collapsed(cfg: &mut LauncherConfig, section_id: &str) -> bool {
    cfg.ensure_sections_initialized();
    let Some(sec) = cfg.sections.iter_mut().find(|s| s.id == section_id) else {
        return false;
    };
    sec.collapsed = !sec.collapsed;
    true
}

pub fn show_tile_context_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    sections: &[LaunchpadSection],
    section_id: &str,
    tile_index: usize,
    section_len: usize,
) -> ContextMenuOutcome {
    const CMD_OPEN: u32 = 1001;
    const CMD_EDIT: u32 = 1002;
    const CMD_LEFT: u32 = 1003;
    const CMD_RIGHT: u32 = 1004;
    const CMD_DUP: u32 = 1005;
    const CMD_REMOVE: u32 = 1006;
    const CMD_MOVE_SEC_BASE: u32 = 2000;

    let tile_label = sections
        .iter()
        .find(|s| s.id == section_id)
        .and_then(|s| s.tiles.get(tile_index))
        .map(|t| t.label.clone())
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| "Tile".to_string());

    let mut items = vec![
        MenuItem::header(tile_label),
        MenuItem::separator(),
        MenuItem::action(CMD_OPEN, "Open / Launch").with_icon(MenuIcon::External),
        MenuItem::separator(),
        MenuItem::action(CMD_EDIT, "Edit Name / Icon / Action...").with_icon(MenuIcon::Edit),
        MenuItem::action(CMD_LEFT, "Move Left")
            .with_icon(MenuIcon::ArrowLeft)
            .enabled(tile_index > 0),
        MenuItem::action(CMD_RIGHT, "Move Right")
            .with_icon(MenuIcon::ArrowRight)
            .enabled(tile_index + 1 < section_len),
    ];

    let mut sec_targets = Vec::new();
    let mut move_items = Vec::new();
    for sec in sections {
        if sec.id != section_id {
            let cmd = CMD_MOVE_SEC_BASE + sec_targets.len() as u32;
            sec_targets.push(sec.id.clone());
            move_items.push(MenuItem::action(cmd, sec.title.clone()));
        }
    }
    if !move_items.is_empty() {
        items.push(MenuItem::submenu("Move to Section", move_items).with_icon(MenuIcon::Folder));
    }

    items.push(MenuItem::action(CMD_DUP, "Duplicate Tile").with_icon(MenuIcon::Copy));
    items.push(MenuItem::separator());
    items.push(
        MenuItem::action(CMD_REMOVE, "Remove Tile")
            .with_icon(MenuIcon::Trash)
            .danger(true),
    );

    let Some(cmd) = show_glass_context_menu(device, theme, &items, None) else {
        return ContextMenuOutcome::None;
    };

    match cmd {
        CMD_OPEN => ContextMenuOutcome::LaunchTile,
        CMD_EDIT => ContextMenuOutcome::EditTile,
        CMD_LEFT => ContextMenuOutcome::MoveTileLeft,
        CMD_RIGHT => ContextMenuOutcome::MoveTileRight,
        CMD_DUP => ContextMenuOutcome::DuplicateTile,
        CMD_REMOVE => ContextMenuOutcome::RemoveTile,
        c if c >= CMD_MOVE_SEC_BASE && (c - CMD_MOVE_SEC_BASE) < sec_targets.len() as u32 => {
            ContextMenuOutcome::MoveTileToSection(
                sec_targets[(c - CMD_MOVE_SEC_BASE) as usize].clone(),
            )
        }
        _ => ContextMenuOutcome::None,
    }
}

pub fn show_section_context_menu(
    device: &Arc<RenderDevice>,
    theme: &GlassMenuTheme,
    sections: &[LaunchpadSection],
    section_id: &str,
    edit_mode: bool,
    apps: &[IndexedApp],
) -> ContextMenuOutcome {
    const CMD_ADD_CUSTOM: u32 = 3001;
    const CMD_ADD_SECTION: u32 = 3002;
    const CMD_RENAME_SECTION: u32 = 3003;
    const CMD_DELETE_SECTION: u32 = 3004;
    const CMD_TOGGLE_EDIT: u32 = 3005;
    const CMD_MOVE_UP: u32 = 3006;
    const CMD_MOVE_DOWN: u32 = 3007;
    const CMD_OPEN_SETTINGS: u32 = 3008;
    const CMD_RESET_GEOMETRY: u32 = 3009;
    const CMD_KIND_GRID: u32 = 3010;
    const CMD_KIND_STRIP: u32 = 3011;
    const CMD_KIND_BAR: u32 = 3012;
    const CMD_COLS_3: u32 = 3020;
    const CMD_COLS_4: u32 = 3021;
    const CMD_COLS_6: u32 = 3022;
    const CMD_COLS_8: u32 = 3023;
    const CMD_PRESET_BASE: u32 = 3100;
    const CMD_APP_BASE: u32 = 3200;

    let sec_idx = sections
        .iter()
        .position(|s| s.id == section_id)
        .unwrap_or(0);
    let sec_title = sections
        .get(sec_idx)
        .map(|s| s.title.clone())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| "Section".to_string());
    let sec_kind = sections
        .get(sec_idx)
        .map(|s| s.kind)
        .unwrap_or(LaunchpadSectionKind::TileGrid);
    let sec_cols = sections.get(sec_idx).map(|s| s.columns).unwrap_or(6);
    let has_custom_geom = sections
        .get(sec_idx)
        .is_some_and(|s| s.x.is_some() || s.y.is_some() || s.width.is_some() || s.height.is_some());

    let presets: [(&str, &str, &str); 7] = [
        ("Clock Widget", "widget:clock_calendar", "widget"),
        ("Now Playing Widget", "widget:media_player", "widget"),
        ("System Stats Widget", "widget:system_monitor", "widget"),
        ("Peripheral Batteries Widget", "widget:battery", "widget"),
        ("Timer & Alarm Widget", "widget:alarm_stopwatch", "widget"),
        ("MiniGlass Settings Button", "miniglass://settings", "command"),
        ("Next Wallpaper Button", "miniglass://next_wallpaper", "button"),
    ];

    let mut add_items = vec![
        MenuItem::action(CMD_ADD_CUSTOM, "Add Tile Wizard...")
            .with_icon(MenuIcon::Plus),
        MenuItem::separator(),
    ];
    for (i, (label, _, kind)) in presets.iter().enumerate() {
        let icon = if *kind == "widget" {
            MenuIcon::Widgets
        } else {
            MenuIcon::Sparkles
        };
        add_items.push(MenuItem::action(CMD_PRESET_BASE + i as u32, *label).with_icon(icon));
    }
    if !apps.is_empty() {
        let app_items: Vec<MenuItem> = apps
            .iter()
            .take(18)
            .enumerate()
            .map(|(i, app)| {
                MenuItem::action(CMD_APP_BASE + i as u32, app.name.clone())
                    .with_icon(MenuIcon::Launcher)
            })
            .collect();
        add_items.push(MenuItem::separator());
        add_items.push(MenuItem::submenu("Installed App", app_items).with_icon(MenuIcon::Launcher));
    }

    let layout_items = vec![
        MenuItem::action(CMD_KIND_GRID, "Tile Grid")
            .checked(sec_kind == LaunchpadSectionKind::TileGrid),
        MenuItem::action(CMD_KIND_STRIP, "Widgets Strip")
            .checked(sec_kind == LaunchpadSectionKind::WidgetsStrip),
        MenuItem::action(CMD_KIND_BAR, "Shortcuts Bar")
            .checked(sec_kind == LaunchpadSectionKind::ShortcutsBar),
        MenuItem::separator(),
        MenuItem::action(CMD_COLS_3, "3 Columns").checked(sec_cols == 3),
        MenuItem::action(CMD_COLS_4, "4 Columns").checked(sec_cols == 4),
        MenuItem::action(CMD_COLS_6, "6 Columns").checked(sec_cols == 6),
        MenuItem::action(CMD_COLS_8, "8 Columns").checked(sec_cols == 8),
    ];

    let items = vec![
        MenuItem::header(sec_title),
        MenuItem::separator(),
        MenuItem::submenu("Add Tile", add_items).with_icon(MenuIcon::Plus),
        MenuItem::action(CMD_ADD_SECTION, "Add Section").with_icon(MenuIcon::Folder),
        MenuItem::action(CMD_RENAME_SECTION, "Rename Section...").with_icon(MenuIcon::Edit),
        MenuItem::submenu("Section Layout", layout_items).with_icon(MenuIcon::Layout),
        MenuItem::action(CMD_MOVE_UP, "Move Section Up")
            .with_icon(MenuIcon::ArrowUp)
            .enabled(sec_idx > 0),
        MenuItem::action(CMD_MOVE_DOWN, "Move Section Down")
            .with_icon(MenuIcon::ArrowDown)
            .enabled(sec_idx + 1 < sections.len()),
        MenuItem::action(CMD_RESET_GEOMETRY, "Reset Block Size & Position")
            .with_icon(MenuIcon::Refresh)
            .enabled(has_custom_geom),
        MenuItem::action(CMD_DELETE_SECTION, "Delete Section")
            .with_icon(MenuIcon::Trash)
            .enabled(sections.len() > 1)
            .danger(true),
        MenuItem::separator(),
        MenuItem::action(CMD_TOGGLE_EDIT, "Edit Layout Mode")
            .with_icon(MenuIcon::Widgets)
            .checked(edit_mode),
        MenuItem::action(CMD_OPEN_SETTINGS, "Launcher Settings...")
            .with_icon(MenuIcon::Settings),
    ];

    let Some(cmd) = show_glass_context_menu(device, theme, &items, None) else {
        return ContextMenuOutcome::None;
    };

    let sid = section_id.to_string();
    match cmd {
        CMD_ADD_CUSTOM => ContextMenuOutcome::AddCustomTile(sid),
        CMD_ADD_SECTION => ContextMenuOutcome::AddSection,
        CMD_RENAME_SECTION => ContextMenuOutcome::RenameSection(sid),
        CMD_DELETE_SECTION => ContextMenuOutcome::DeleteSection(sid),
        CMD_TOGGLE_EDIT => ContextMenuOutcome::ToggleEditMode,
        CMD_MOVE_UP => ContextMenuOutcome::MoveSection(sid, -1),
        CMD_MOVE_DOWN => ContextMenuOutcome::MoveSection(sid, 1),
        CMD_RESET_GEOMETRY => ContextMenuOutcome::ResetSectionGeometry(sid),
        CMD_OPEN_SETTINGS => ContextMenuOutcome::OpenLauncherSettings,
        CMD_KIND_GRID => ContextMenuOutcome::SetSectionKind(sid, LaunchpadSectionKind::TileGrid),
        CMD_KIND_STRIP => {
            ContextMenuOutcome::SetSectionKind(sid, LaunchpadSectionKind::WidgetsStrip)
        }
        CMD_KIND_BAR => {
            ContextMenuOutcome::SetSectionKind(sid, LaunchpadSectionKind::ShortcutsBar)
        }
        CMD_COLS_3 => ContextMenuOutcome::SetSectionCols(sid, 3),
        CMD_COLS_4 => ContextMenuOutcome::SetSectionCols(sid, 4),
        CMD_COLS_6 => ContextMenuOutcome::SetSectionCols(sid, 6),
        CMD_COLS_8 => ContextMenuOutcome::SetSectionCols(sid, 8),
        c if c >= CMD_PRESET_BASE && (c - CMD_PRESET_BASE) < presets.len() as u32 => {
            let (label, action, kind) = presets[(c - CMD_PRESET_BASE) as usize];
            ContextMenuOutcome::AddPresetTile {
                section_id: sid,
                label: label.to_string(),
                action: action.to_string(),
                tile_kind: kind.to_string(),
            }
        }
        c if c >= CMD_APP_BASE && (c - CMD_APP_BASE) < apps.len().min(18) as u32 => {
            let app = &apps[(c - CMD_APP_BASE) as usize];
            ContextMenuOutcome::AddPresetTile {
                section_id: sid,
                label: app.name.clone(),
                action: app.exec_path.clone(),
                tile_kind: "app".to_string(),
            }
        }
        _ => ContextMenuOutcome::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_accent_hex_formats() {
        let c6 = parse_accent_hex("#38BDF8").unwrap();
        assert!((c6[0] - 0x38 as f32 / 255.0).abs() < 0.01);
        assert_eq!(c6[3], 1.0);
        let c8 = parse_accent_hex("FF0080CC").unwrap();
        assert!((c8[3] - 0xCC as f32 / 255.0).abs() < 0.01);
        assert!(parse_accent_hex("bad").is_none());
    }

    #[test]
    fn backward_compatible_launcher_config_migrates_legacy_tiles() {
        let legacy_toml = r#"
enabled = true
columns = 5
[[tiles]]
id = "t1"
label = "Clock"
action = "widget:clock_calendar"
tile_kind = "widget"
[[tiles]]
id = "t2"
label = "Notes"
action = "notepad.exe"
tile_kind = "app"
"#;
        let mut cfg: LauncherConfig = toml::from_str(legacy_toml).expect("parse legacy");
        assert!(cfg.sections.is_empty());
        let secs = cfg.resolved_sections();
        assert_eq!(secs.len(), 2);
        assert_eq!(secs[0].title, "Quick Widgets");
        assert_eq!(secs[1].title, "Pinned & Apps");
        assert_eq!(secs[1].columns, 5);
        cfg.ensure_sections_initialized();
        assert_eq!(cfg.sections.len(), 2);
    }

    #[test]
    fn tile_and_section_mutations_preserve_order_and_consistency() {
        let mut cfg = LauncherConfig::default();
        assert!(move_tile_in_section(&mut cfg, "sec-pinned", "tile-explorer", 1));
        let pinned = cfg.sections.iter().find(|s| s.id == "sec-pinned").unwrap();
        assert_eq!(pinned.tiles[0].id, "tile-terminal");
        assert_eq!(pinned.tiles[1].id, "tile-explorer");

        assert!(duplicate_tile(&mut cfg, "sec-pinned", "tile-explorer"));
        let pinned = cfg.sections.iter().find(|s| s.id == "sec-pinned").unwrap();
        assert_eq!(pinned.tiles.len(), 5);

        assert!(move_tile_to_section(
            &mut cfg,
            "sec-pinned",
            "tile-notepad",
            "sec-actions",
            Some(0)
        ));
        let actions = cfg.sections.iter().find(|s| s.id == "sec-actions").unwrap();
        assert_eq!(actions.tiles[0].id, "tile-notepad");

        let new_sec = add_section(&mut cfg, "My Tools", LaunchpadSectionKind::TileGrid);
        assert!(rename_section(&mut cfg, &new_sec, "Dev Tools"));
        assert!(cfg.sections.iter().any(|s| s.id == new_sec && s.title == "Dev Tools"));
        assert!(delete_section(&mut cfg, &new_sec));
        assert!(!cfg.sections.iter().any(|s| s.id == new_sec));
    }

    #[test]
    fn guided_add_tile_wizard_transitions_and_input_routing() {
        let mut modal = LaunchpadModal::for_add_tile("sec-pinned".into(), "Pinned & Apps".into());
        assert!(matches!(
            modal.mode,
            ModalMode::AddTile {
                step: AddTileStep::ChooseKind,
                ..
            }
        ));
        assert!(!modal.accepts_text_input());
        assert!(!modal.can_submit());

        // App kind uses search_query and resets scroll_y
        modal.select_wizard_kind(TileWizardKind::App);
        assert!(matches!(
            modal.mode,
            ModalMode::AddTile {
                step: AddTileStep::Pick(TileWizardKind::App),
                ..
            }
        ));
        assert!(modal.accepts_text_input());
        modal.scroll_y = 120.0;
        modal.push_str("dis");
        assert_eq!(modal.search_query, "dis");
        assert_eq!(modal.scroll_y, 0.0);
        modal.pop_char();
        assert_eq!(modal.search_query, "di");

        // Back returns to ChooseKind
        modal.back_to_kind_picker();
        assert!(matches!(
            modal.mode,
            ModalMode::AddTile {
                step: AddTileStep::ChooseKind,
                ..
            }
        ));

        // Shortcut kind edits label (field 0) and action (field 1)
        modal.select_wizard_kind(TileWizardKind::Shortcut);
        assert_eq!(modal.field_count(), 2);
        modal.push_str("Docs");
        assert_eq!(modal.label, "Docs");
        modal.next_field();
        modal.push_str("https://docs.rs");
        assert_eq!(modal.action, "https://docs.rs");
        assert!(modal.can_submit());
    }

    #[test]
    fn edit_tile_input_and_target_inference() {
        let tile = LaunchpadTile {
            id: "tile-1".into(),
            label: "Old".into(),
            action: "notepad.exe".into(),
            tile_kind: "app".into(),
            ..Default::default()
        };
        let mut edit = LaunchpadModal::for_edit_tile("sec-pinned".into(), &tile);
        assert_eq!(edit.field_count(), 2);
        edit.pop_char();
        edit.push_char('k');
        assert_eq!(edit.label, "Olk");
        edit.next_field();
        edit.push_str(" --fast");
        assert_eq!(edit.action, "notepad.exe --fast");
        assert!(edit.can_submit());

        assert_eq!(infer_shortcut_kind("https://www.github.com/rust"), "url");
        assert_eq!(infer_shortcut_kind("C:\\Tools\\app.exe"), "app");
        assert_eq!(infer_shortcut_kind("C:\\Users\\jorge\\Desktop"), "shortcut");
        assert_eq!(
            infer_label_from_target("https://www.youtube.com/watch?v=1"),
            "youtube.com"
        );
        assert_eq!(infer_label_from_target("C:\\Program Files\\App\\MyApp.exe"), "MyApp");
        assert_eq!(infer_label_from_target("C:\\Users\\jorge\\Downloads"), "Downloads");
    }

    #[test]
    fn wizard_preset_catalogs_are_valid() {
        assert_eq!(WIDGET_PRESETS.len(), 7);
        for w in &WIDGET_PRESETS {
            assert!(!w.label.is_empty());
            assert!(w.action.starts_with("widget:"));
        }
        assert!(!SYSTEM_ACTION_PRESETS.is_empty());
        for a in &SYSTEM_ACTION_PRESETS {
            assert!(!a.label.is_empty());
            assert!(a.action.starts_with("miniglass://"));
            assert!(matches!(a.tile_kind, "command" | "button"));
        }
        let quick = quick_shortcut_presets();
        assert!(quick.iter().any(|(_, act, kind)| act.starts_with("https://") && kind == "url"));
        assert!(quick.iter().any(|(lbl, _, kind)| lbl == "Downloads" && kind == "shortcut"));
    }

    #[test]
    fn tile_grid_packs_widget_tiles_with_two_column_span_without_overlap() {
        let sec = LaunchpadSection {
            id: "sec-1".into(),
            title: "Mixed".into(),
            kind: LaunchpadSectionKind::TileGrid,
            columns: 3,
            collapsed: false,
            order: 0,
            x: None,
            y: None,
            width: Some(380.0),
            height: None,
            tiles: vec![
                LaunchpadTile {
                    id: "t1".into(),
                    label: "System Monitor".into(),
                    action: "widget:system_monitor".into(),
                    tile_kind: "widget".into(),
                    ..Default::default()
                },
                LaunchpadTile {
                    id: "t2".into(),
                    label: "Calculator".into(),
                    action: "widget:calculator".into(),
                    tile_kind: "widget".into(),
                    ..Default::default()
                },
                LaunchpadTile {
                    id: "t3".into(),
                    label: "Brave".into(),
                    action: "brave.exe".into(),
                    tile_kind: "app".into(),
                    ..Default::default()
                },
            ],
        };
        let plan = compute_launchpad_plan(
            1440.0,
            900.0,
            [360.0, 120.0, 720.0, 52.0],
            6,
            &[sec],
            false,
            0.0,
        );
        let tiles = &plan.sections[0].tiles;
        assert_eq!(tiles.len(), 3);
        // t1 spans cols 0..2 on row 0
        assert!(tiles[0].rect[2] > tiles[2].rect[2] * 1.5);
        // t2 (span 2) wouldn't fit in col 2 of 3-col grid, so it wraps to row 1
        assert!(tiles[1].rect[1] > tiles[0].rect[1] + tiles[0].rect[3]);
        assert!((tiles[1].rect[0] - tiles[0].rect[0]).abs() < 0.01);
        // t3 (span 1) fits in col 2 on row 1 next to t2
        assert!((tiles[2].rect[1] - tiles[1].rect[1]).abs() < 0.01);
        assert!(tiles[2].rect[0] >= tiles[1].rect[0] + tiles[1].rect[2]);
    }

    #[test]
    fn full_screen_section_blocks_pack_resize_and_route_drops() {
        let s1 = LaunchpadSection {
            id: "s1".into(),
            title: "Left".into(),
            kind: LaunchpadSectionKind::TileGrid,
            columns: 4,
            collapsed: false,
            order: 0,
            x: None,
            y: None,
            width: None,
            height: None,
            tiles: (0..4)
                .map(|i| LaunchpadTile {
                    id: format!("a{i}"),
                    label: format!("App {i}"),
                    action: "notepad.exe".into(),
                    tile_kind: "app".into(),
                    ..Default::default()
                })
                .collect(),
        };
        let s2 = LaunchpadSection {
            id: "s2".into(),
            title: "Right".into(),
            kind: LaunchpadSectionKind::TileGrid,
            columns: 4,
            collapsed: false,
            order: 1,
            x: None,
            y: None,
            width: None,
            height: None,
            tiles: vec![LaunchpadTile {
                id: "b0".into(),
                label: "Calc".into(),
                action: "calc.exe".into(),
                tile_kind: "app".into(),
                ..Default::default()
            }],
        };

        // On 1920x1080, two auto-placed sections sit side-by-side across full screen
        let plan = compute_launchpad_plan(
            1920.0,
            1080.0,
            [600.0, 80.0, 720.0, 52.0],
            6,
            &[s1.clone(), s2.clone()],
            true,
            0.0,
        );
        assert!(plan.grid_w > 1700.0);
        let b1 = plan.sections[0].bounds_rect;
        let b2 = plan.sections[1].bounds_rect;
        assert!((b1[1] - b2[1]).abs() < 0.5);
        assert!(b2[0] > b1[0] + b1[2]);

        // Drop target distinguishes side-by-side blocks
        let drop_right = compute_drop_target(&plan, [b2[0] + 40.0, b2[1] + 60.0]).unwrap();
        assert_eq!(drop_right.section_id, "s2");
        let drop_left = compute_drop_target(&plan, [b1[0] + 40.0, b1[1] + 60.0]).unwrap();
        assert_eq!(drop_left.section_id, "s1");

        // Resize hit-testing detects SE corner, E edge, and S edge
        assert_eq!(
            hit_test_section_resize(&plan.sections[0], b1[0] + b1[2] - 4.0, b1[1] + b1[3] - 4.0),
            Some(SectionDragKind::ResizeSE)
        );
        assert_eq!(
            hit_test_section_resize(&plan.sections[0], b1[0] + b1[2] - 3.0, b1[1] + 40.0),
            Some(SectionDragKind::ResizeE)
        );
        assert_eq!(
            hit_test_section_resize(&plan.sections[0], b1[0] + 40.0, b1[1] + b1[3] - 3.0),
            Some(SectionDragKind::ResizeS)
        );

        // Custom geometry positions & resizes block and reflows tiles dynamically
        let mut custom = s1;
        custom.x = Some(128.0);
        custom.y = Some(64.0);
        custom.width = Some(300.0);
        custom.height = Some(340.0);
        let plan_custom = compute_launchpad_plan(
            1920.0,
            1080.0,
            [600.0, 80.0, 720.0, 52.0],
            6,
            &[custom],
            true,
            0.0,
        );
        let cb = plan_custom.sections[0].bounds_rect;
        assert!((cb[0] - (plan_custom.grid_x + 128.0)).abs() < 0.5);
        assert!((cb[1] - (plan_custom.content_top + 64.0)).abs() < 0.5);
        assert!((cb[2] - 300.0).abs() < 0.5);
        assert!((cb[3] - 340.0).abs() < 0.5);
        // Narrow 300px block (inner 268px -> 2 cols) wraps 4 tiles onto 2 rows
        assert!(plan_custom.sections[0].tiles[2].rect[1] > plan_custom.sections[0].tiles[0].rect[1]);
    }
}
