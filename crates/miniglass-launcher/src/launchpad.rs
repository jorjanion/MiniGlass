use miniglass_core::config::{
    LauncherConfig, LaunchpadSection, LaunchpadSectionKind, LaunchpadTile,
};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, TrackPopupMenu, HMENU, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TPM_TOPALIGN,
};

use crate::apps_index::IndexedApp;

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
    pub header_rect: [f32; 4],
    pub add_btn_rect: Option<[f32; 4]>,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModalMode {
    EditTile {
        section_id: String,
        tile_id: String,
    },
    AddTile {
        section_id: String,
    },
    RenameSection {
        section_id: String,
    },
}

#[derive(Debug, Clone)]
pub struct LaunchpadModal {
    pub mode: ModalMode,
    pub active_field: usize,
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

    pub fn for_add_tile(section_id: String) -> Self {
        Self {
            mode: ModalMode::AddTile { section_id },
            active_field: 0,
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
            label: current_title.to_string(),
            action: String::new(),
            tile_kind: String::new(),
            icon_path: String::new(),
            accent_hex: String::new(),
        }
    }

    pub fn field_count(&self) -> usize {
        match self.mode {
            ModalMode::RenameSection { .. } => 1,
            ModalMode::EditTile { .. } | ModalMode::AddTile { .. } => 5,
        }
    }

    pub fn cycle_kind(&mut self) {
        const KINDS: [&str; 6] = ["app", "shortcut", "url", "command", "button", "widget"];
        let idx = KINDS
            .iter()
            .position(|k| *k == self.tile_kind)
            .map(|i| (i + 1) % KINDS.len())
            .unwrap_or(0);
        self.tile_kind = KINDS[idx].to_string();
    }

    pub fn push_char(&mut self, ch: char) {
        match self.mode {
            ModalMode::RenameSection { .. } => self.label.push(ch),
            ModalMode::EditTile { .. } | ModalMode::AddTile { .. } => match self.active_field {
                0 => self.label.push(ch),
                1 => self.action.push(ch),
                2 => self.cycle_kind(),
                3 => self.icon_path.push(ch),
                4 => self.accent_hex.push(ch),
                _ => {}
            },
        }
    }

    pub fn pop_char(&mut self) {
        match self.mode {
            ModalMode::RenameSection { .. } => {
                self.label.pop();
            }
            ModalMode::EditTile { .. } | ModalMode::AddTile { .. } => match self.active_field {
                0 => {
                    self.label.pop();
                }
                1 => {
                    self.action.pop();
                }
                3 => {
                    self.icon_path.pop();
                }
                4 => {
                    self.accent_hex.pop();
                }
                _ => {}
            },
        }
    }

    pub fn next_field(&mut self) {
        let n = self.field_count();
        self.active_field = (self.active_field + 1) % n;
    }

    pub fn prev_field(&mut self) {
        let n = self.field_count();
        self.active_field = if self.active_field == 0 {
            n - 1
        } else {
            self.active_field - 1
        };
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
    DeleteSection(String),
    ToggleEditMode,
    OpenLauncherSettings,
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
    let cols_cap = base_cols.clamp(3, 8);
    let grid_w = (cols_cap as f32 * 138.0).min(dip_w * 0.88).max(search_rect[2]);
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
    let mut cur_y = content_top - scroll_y;
    let mut out_sections = Vec::with_capacity(sections.len());

    for sec in sections {
        let header_h = 26.0;
        let header_rect = [grid_x, cur_y, grid_w, header_h];
        let add_btn_rect = if edit_mode {
            Some([grid_x + grid_w - 78.0, cur_y + 2.0, 78.0, 22.0])
        } else {
            None
        };
        cur_y += header_h + 8.0;

        let mut sec_tiles = Vec::new();
        let mut add_slot_rect = None;
        let sec_start_y = header_rect[1];

        if !sec.collapsed {
            match sec.kind {
                LaunchpadSectionKind::WidgetsStrip => {
                    let cols = sec.columns.clamp(1, 4);
                    let card_gap = 14.0;
                    let card_w = (grid_w - card_gap * (cols.saturating_sub(1) as f32)) / cols as f32;
                    let card_h = 98.0;
                    let row_gap = 14.0;
                    let count = sec.tiles.len();
                    for (idx, tile) in sec.tiles.iter().enumerate() {
                        let r = idx / cols;
                        let c = idx % cols;
                        let rect = [
                            grid_x + c as f32 * (card_w + card_gap),
                            cur_y + r as f32 * (card_h + row_gap),
                            card_w,
                            card_h,
                        ];
                        sec_tiles.push(TileLayoutItem {
                            section_id: sec.id.clone(),
                            tile_id: tile.id.clone(),
                            tile: tile.clone(),
                            rect,
                            index_in_section: idx,
                            section_kind: sec.kind,
                        });
                    }
                    let total_items = count + usize::from(edit_mode);
                    if edit_mode {
                        let r = count / cols;
                        let c = count % cols;
                        add_slot_rect = Some([
                            grid_x + c as f32 * (card_w + card_gap),
                            cur_y + r as f32 * (card_h + row_gap),
                            card_w,
                            card_h,
                        ]);
                    }
                    let rows = total_items.max(1).div_ceil(cols);
                    cur_y += rows as f32 * card_h + rows.saturating_sub(1) as f32 * row_gap;
                }
                LaunchpadSectionKind::TileGrid => {
                    let cols = sec.columns.clamp(3, 8);
                    let min_gap = 12.0;
                    let tile_w = ((grid_w - min_gap * (cols.saturating_sub(1) as f32))
                        / cols as f32)
                        .clamp(84.0, 128.0);
                    let tile_h = 112.0;
                    let tile_gap = if cols > 1 {
                        (grid_w - cols as f32 * tile_w) / (cols - 1) as f32
                    } else {
                        0.0
                    };
                    let row_gap = 14.0;
                    let count = sec.tiles.len();
                    for (idx, tile) in sec.tiles.iter().enumerate() {
                        let r = idx / cols;
                        let c = idx % cols;
                        let rect = [
                            grid_x + c as f32 * (tile_w + tile_gap),
                            cur_y + r as f32 * (tile_h + row_gap),
                            tile_w,
                            tile_h,
                        ];
                        sec_tiles.push(TileLayoutItem {
                            section_id: sec.id.clone(),
                            tile_id: tile.id.clone(),
                            tile: tile.clone(),
                            rect,
                            index_in_section: idx,
                            section_kind: sec.kind,
                        });
                    }
                    let total_items = count + usize::from(edit_mode);
                    if edit_mode {
                        let r = count / cols;
                        let c = count % cols;
                        add_slot_rect = Some([
                            grid_x + c as f32 * (tile_w + tile_gap),
                            cur_y + r as f32 * (tile_h + row_gap),
                            tile_w,
                            tile_h,
                        ]);
                    }
                    let rows = total_items.max(1).div_ceil(cols);
                    cur_y += rows as f32 * tile_h + rows.saturating_sub(1) as f32 * row_gap;
                }
                LaunchpadSectionKind::ShortcutsBar => {
                    let cols = sec.columns.clamp(2, 6);
                    let gap = 12.0;
                    let chip_w = (grid_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32;
                    let chip_h = 46.0;
                    let row_gap = 10.0;
                    let count = sec.tiles.len();
                    for (idx, tile) in sec.tiles.iter().enumerate() {
                        let r = idx / cols;
                        let c = idx % cols;
                        let rect = [
                            grid_x + c as f32 * (chip_w + gap),
                            cur_y + r as f32 * (chip_h + row_gap),
                            chip_w,
                            chip_h,
                        ];
                        sec_tiles.push(TileLayoutItem {
                            section_id: sec.id.clone(),
                            tile_id: tile.id.clone(),
                            tile: tile.clone(),
                            rect,
                            index_in_section: idx,
                            section_kind: sec.kind,
                        });
                    }
                    let total_items = count + usize::from(edit_mode);
                    if edit_mode {
                        let r = count / cols;
                        let c = count % cols;
                        add_slot_rect = Some([
                            grid_x + c as f32 * (chip_w + gap),
                            cur_y + r as f32 * (chip_h + row_gap),
                            chip_w,
                            chip_h,
                        ]);
                    }
                    let rows = total_items.max(1).div_ceil(cols);
                    cur_y += rows as f32 * chip_h + rows.saturating_sub(1) as f32 * row_gap;
                }
            }
            cur_y += 18.0;
        } else {
            cur_y += 8.0;
        }

        let bounds_rect = [
            grid_x - 6.0,
            sec_start_y - 4.0,
            grid_w + 12.0,
            (cur_y - sec_start_y).max(header_h + 8.0),
        ];

        out_sections.push(SectionLayoutItem {
            section_id: sec.id.clone(),
            title: sec.title.clone(),
            kind: sec.kind,
            columns: sec.columns,
            collapsed: sec.collapsed,
            header_rect,
            add_btn_rect,
            bounds_rect,
            tiles: sec_tiles,
            add_slot_rect,
        });
    }

    let unscrolled_bottom = cur_y + scroll_y;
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
        .find(|s| !s.collapsed && cy >= s.bounds_rect[1] && cy <= s.bounds_rect[1] + s.bounds_rect[3])
        .or_else(|| {
            plan.sections
                .iter()
                .filter(|s| !s.collapsed)
                .min_by(|a, b| {
                    let da = (cy - (a.bounds_rect[1] + a.bounds_rect[3] * 0.5)).abs();
                    let db = (cy - (b.bounds_rect[1] + b.bounds_rect[3] * 0.5)).abs();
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

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn append_str(menu: HMENU, flags: u32, id: usize, text: &str) {
    let w = wide_z(text);
    let _ = AppendMenuW(
        menu,
        windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS(flags),
        id,
        PCWSTR(w.as_ptr()),
    );
}

pub fn show_tile_context_menu(
    hwnd: HWND,
    sections: &[LaunchpadSection],
    section_id: &str,
    tile_index: usize,
    section_len: usize,
) -> ContextMenuOutcome {
    const CMD_OPEN: usize = 1001;
    const CMD_EDIT: usize = 1002;
    const CMD_LEFT: usize = 1003;
    const CMD_RIGHT: usize = 1004;
    const CMD_DUP: usize = 1005;
    const CMD_REMOVE: usize = 1006;
    const CMD_MOVE_SEC_BASE: usize = 2000;

    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return ContextMenuOutcome::None;
        };
        let move_menu = CreatePopupMenu().ok();

        append_str(menu, MF_STRING.0, CMD_OPEN, "Open / Launch");
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_str(menu, MF_STRING.0, CMD_EDIT, "Edit Name / Icon / Action...");

        let left_flags = if tile_index > 0 {
            MF_STRING.0
        } else {
            MF_STRING.0 | MF_GRAYED.0
        };
        let right_flags = if tile_index + 1 < section_len {
            MF_STRING.0
        } else {
            MF_STRING.0 | MF_GRAYED.0
        };
        append_str(menu, left_flags, CMD_LEFT, "Move Left");
        append_str(menu, right_flags, CMD_RIGHT, "Move Right");

        let mut sec_targets = Vec::new();
        if let Some(sub) = move_menu {
            for sec in sections {
                if sec.id != section_id {
                    let cmd = CMD_MOVE_SEC_BASE + sec_targets.len();
                    sec_targets.push(sec.id.clone());
                    append_str(sub, MF_STRING.0, cmd, &sec.title);
                }
            }
            if !sec_targets.is_empty() {
                append_str(
                    menu,
                    MF_STRING.0 | MF_POPUP.0,
                    sub.0 as usize,
                    "Move to Section",
                );
            } else {
                let _ = DestroyMenu(sub);
            }
        }

        append_str(menu, MF_STRING.0, CMD_DUP, "Duplicate Tile");
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_str(menu, MF_STRING.0, CMD_REMOVE, "Remove Tile");

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        )
        .0 as usize;

        let _ = DestroyMenu(menu);

        match cmd {
            CMD_OPEN => ContextMenuOutcome::LaunchTile,
            CMD_EDIT => ContextMenuOutcome::EditTile,
            CMD_LEFT => ContextMenuOutcome::MoveTileLeft,
            CMD_RIGHT => ContextMenuOutcome::MoveTileRight,
            CMD_DUP => ContextMenuOutcome::DuplicateTile,
            CMD_REMOVE => ContextMenuOutcome::RemoveTile,
            c if c >= CMD_MOVE_SEC_BASE && c < CMD_MOVE_SEC_BASE + sec_targets.len() => {
                ContextMenuOutcome::MoveTileToSection(sec_targets[c - CMD_MOVE_SEC_BASE].clone())
            }
            _ => ContextMenuOutcome::None,
        }
    }
}

pub fn show_section_context_menu(
    hwnd: HWND,
    sections: &[LaunchpadSection],
    section_id: &str,
    edit_mode: bool,
    apps: &[IndexedApp],
) -> ContextMenuOutcome {
    const CMD_ADD_CUSTOM: usize = 3001;
    const CMD_ADD_SECTION: usize = 3002;
    const CMD_RENAME_SECTION: usize = 3003;
    const CMD_DELETE_SECTION: usize = 3004;
    const CMD_TOGGLE_EDIT: usize = 3005;
    const CMD_MOVE_UP: usize = 3006;
    const CMD_MOVE_DOWN: usize = 3007;
    const CMD_OPEN_SETTINGS: usize = 3008;
    const CMD_KIND_GRID: usize = 3010;
    const CMD_KIND_STRIP: usize = 3011;
    const CMD_KIND_BAR: usize = 3012;
    const CMD_COLS_3: usize = 3020;
    const CMD_COLS_4: usize = 3021;
    const CMD_COLS_6: usize = 3022;
    const CMD_COLS_8: usize = 3023;
    const CMD_PRESET_BASE: usize = 3100;
    const CMD_APP_BASE: usize = 3200;

    let sec_idx = sections
        .iter()
        .position(|s| s.id == section_id)
        .unwrap_or(0);
    let sec_kind = sections
        .get(sec_idx)
        .map(|s| s.kind)
        .unwrap_or(LaunchpadSectionKind::TileGrid);
    let sec_cols = sections.get(sec_idx).map(|s| s.columns).unwrap_or(6);

    let presets: [(&str, &str, &str); 7] = [
        ("Clock Widget", "widget:clock_calendar", "widget"),
        ("Now Playing Widget", "widget:media_player", "widget"),
        ("System Stats Widget", "widget:system_monitor", "widget"),
        ("Weather Preview Widget", "widget:weather", "widget"),
        ("Timer & Alarm Widget", "widget:alarm_stopwatch", "widget"),
        ("MiniGlass Settings Button", "miniglass://settings", "command"),
        ("Next Wallpaper Button", "miniglass://next_wallpaper", "button"),
    ];

    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return ContextMenuOutcome::None;
        };
        let add_sub = CreatePopupMenu().ok();
        let apps_sub = CreatePopupMenu().ok();
        let style_sub = CreatePopupMenu().ok();

        if let Some(sub) = add_sub {
            append_str(sub, MF_STRING.0, CMD_ADD_CUSTOM, "Custom App / URL / Command...");
            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
            for (i, (label, _, _)) in presets.iter().enumerate() {
                append_str(sub, MF_STRING.0, CMD_PRESET_BASE + i, label);
            }
            if let Some(asub) = apps_sub {
                for (i, app) in apps.iter().take(18).enumerate() {
                    append_str(asub, MF_STRING.0, CMD_APP_BASE + i, &app.name);
                }
                let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                append_str(
                    sub,
                    MF_STRING.0 | MF_POPUP.0,
                    asub.0 as usize,
                    "Installed App",
                );
            }
            append_str(menu, MF_STRING.0 | MF_POPUP.0, sub.0 as usize, "Add Tile");
        }

        append_str(menu, MF_STRING.0, CMD_ADD_SECTION, "Add Section");
        append_str(menu, MF_STRING.0, CMD_RENAME_SECTION, "Rename Section...");

        if let Some(ssub) = style_sub {
            append_str(
                ssub,
                MF_STRING.0
                    | if sec_kind == LaunchpadSectionKind::TileGrid {
                        MF_CHECKED.0
                    } else {
                        0
                    },
                CMD_KIND_GRID,
                "Tile Grid",
            );
            append_str(
                ssub,
                MF_STRING.0
                    | if sec_kind == LaunchpadSectionKind::WidgetsStrip {
                        MF_CHECKED.0
                    } else {
                        0
                    },
                CMD_KIND_STRIP,
                "Widgets Strip",
            );
            append_str(
                ssub,
                MF_STRING.0
                    | if sec_kind == LaunchpadSectionKind::ShortcutsBar {
                        MF_CHECKED.0
                    } else {
                        0
                    },
                CMD_KIND_BAR,
                "Shortcuts Bar",
            );
            let _ = AppendMenuW(ssub, MF_SEPARATOR, 0, PCWSTR::null());
            for (cmd, cols, lbl) in [
                (CMD_COLS_3, 3usize, "3 Columns"),
                (CMD_COLS_4, 4, "4 Columns"),
                (CMD_COLS_6, 6, "6 Columns"),
                (CMD_COLS_8, 8, "8 Columns"),
            ] {
                append_str(
                    ssub,
                    MF_STRING.0 | if sec_cols == cols { MF_CHECKED.0 } else { 0 },
                    cmd,
                    lbl,
                );
            }
            append_str(
                menu,
                MF_STRING.0 | MF_POPUP.0,
                ssub.0 as usize,
                "Section Layout",
            );
        }

        append_str(
            menu,
            MF_STRING.0 | if sec_idx > 0 { 0 } else { MF_GRAYED.0 },
            CMD_MOVE_UP,
            "Move Section Up",
        );
        append_str(
            menu,
            MF_STRING.0
                | if sec_idx + 1 < sections.len() {
                    0
                } else {
                    MF_GRAYED.0
                },
            CMD_MOVE_DOWN,
            "Move Section Down",
        );
        append_str(
            menu,
            MF_STRING.0 | if sections.len() > 1 { 0 } else { MF_GRAYED.0 },
            CMD_DELETE_SECTION,
            "Delete Section",
        );

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_str(
            menu,
            MF_STRING.0 | if edit_mode { MF_CHECKED.0 } else { 0 },
            CMD_TOGGLE_EDIT,
            "Edit Layout Mode",
        );
        append_str(menu, MF_STRING.0, CMD_OPEN_SETTINGS, "Launcher Settings...");

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        )
        .0 as usize;

        let _ = DestroyMenu(menu);

        let sid = section_id.to_string();
        match cmd {
            CMD_ADD_CUSTOM => ContextMenuOutcome::AddCustomTile(sid),
            CMD_ADD_SECTION => ContextMenuOutcome::AddSection,
            CMD_RENAME_SECTION => ContextMenuOutcome::RenameSection(sid),
            CMD_DELETE_SECTION => ContextMenuOutcome::DeleteSection(sid),
            CMD_TOGGLE_EDIT => ContextMenuOutcome::ToggleEditMode,
            CMD_MOVE_UP => ContextMenuOutcome::MoveSection(sid, -1),
            CMD_MOVE_DOWN => ContextMenuOutcome::MoveSection(sid, 1),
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
            c if c >= CMD_PRESET_BASE && c < CMD_PRESET_BASE + presets.len() => {
                let (label, action, kind) = presets[c - CMD_PRESET_BASE];
                ContextMenuOutcome::AddPresetTile {
                    section_id: sid,
                    label: label.to_string(),
                    action: action.to_string(),
                    tile_kind: kind.to_string(),
                }
            }
            c if c >= CMD_APP_BASE && c < CMD_APP_BASE + apps.len().min(18) => {
                let app = &apps[c - CMD_APP_BASE];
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
}
