//! The terrain picker (T) and icon picker (I): framed thumbnail grids that float over the map,
//! grouped by folder under collapsible bars. A click picks and closes; a right-click opens that
//! asset's settings.

use crate::textures::TextureCache;
use crate::thumbs::Thumbs;
use bm_core::assets::*;
use bm_core::library::{asset_path, LibraryRoot};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Id, Order, Rect, Sense, Stroke};
use std::collections::HashSet;

pub const BAR: Color32 = Color32::from_rgb(112, 96, 52);
pub const BAR_TEXT: Color32 = Color32::from_rgb(240, 232, 205);
pub const EDGE: Color32 = Color32::from_rgb(138, 120, 84);
const HEADER_H: f32 = 24.0;
const SUB_H: f32 = 20.0;

pub enum PickerEvent {
    Picked(u32),
    /// Ctrl+click: add the terrain to (or take it out of) the random mix, or the icon to the
    /// icons gathered for a preset.
    Mixed(u32),
    /// The settings of this asset were changed (save them).
    Changed(u32),
    /// The user reordered folders (save `Picker::order`).
    OrderChanged,
}

/// One folder in the tree, in display order (parents before their children).
struct Group {
    /// Full folder path, e.g. "(A) DESIGN SPACE/(A) Furniture - Low Class".
    name: String,
    /// Last part of the path, shown on the bar.
    label: String,
    /// Path of the parent folder ("" at the top).
    parent: String,
    depth: usize,
    items: Vec<u32>,
    walls: Vec<u32>,
    /// Items in this folder and all folders inside it.
    total: usize,
}

enum Move {
    Up,
    Down,
    Top,
    Bottom,
    Alphabetical,
}

enum Row {
    Header(usize),
    Walls(usize),
    Cells { group: usize, walls: bool, start: usize },
}

#[derive(Default)]
pub struct Picker {
    pub open: Option<AssetKind>,
    search: String,
    focus_search: bool,
    /// Terrain folders the user folded (terrains start unfolded).
    folded: HashSet<String>,
    /// Icon folders the user unfolded (icons start folded: there are many).
    unfolded: HashSet<String>,
    keys: Vec<String>,
    groups: Vec<Group>,
    groups_for: Option<(AssetKind, String, usize)>,
    /// Asset whose settings window is open.
    pub editing: Option<u32>,
    /// Shown instead of the usual hint, e.g. what is being replaced.
    note: Option<String>,
    /// The user's folder order: "T:" or "I:" + parent path -> child folder names in order.
    /// Folders not listed follow in natural (alphabetical) order.
    pub order: std::collections::BTreeMap<String, Vec<String>>,
    /// Scroll the list to this offset next frame.
    scroll_to: Option<f32>,
    /// Open this folder and scroll to it next frame.
    jump: Option<String>,
    /// Scroll offset and visible height of the list last frame.
    last_offset: f32,
    view_h: f32,
    /// What is chosen now (terrain, icon): shown highlighted, and the list opens at it.
    pub selected: [Option<u32>; 2],
    /// Scroll to this one (and open its folder) next frame.
    reveal: Option<u32>,
    /// Terrains in the random mix, icons gathered for a preset (marked with their number).
    pub mix: Vec<u32>,
    pub group: Vec<u32>,
}

/// Mouse wheel speed choices for the list.
const SPEEDS: [f32; 4] = [1.0, 2.0, 3.0, 5.0];

fn order_key(kind: AssetKind, parent: &str) -> String {
    format!("{}:{parent}", if kind == AssetKind::Terrain { "T" } else { "I" })
}

impl Picker {
    pub fn show(&mut self, kind: AssetKind) {
        self.open = Some(kind);
        self.focus_search = true;
        self.note = None;
        self.reveal = self.selected[(kind == AssetKind::Icon) as usize];
    }

    /// Opens the picker to choose a replacement, with the search prefilled.
    pub fn show_for_replacement(&mut self, kind: AssetKind, note: String, search: String) {
        self.show(kind);
        self.note = Some(note);
        self.search = search;
        self.groups_for = None;
    }

    pub fn close(&mut self) {
        self.open = None;
    }

    /// Call when the library changes.
    pub fn assets_changed(&mut self, assets: &[Asset]) {
        self.keys.truncate(assets.len());
        for a in &assets[self.keys.len()..] {
            let mut k = format!("{} {}", a.name, a.category).to_lowercase();
            if let Attrs::Icon(i) = &a.attrs {
                for t in &i.tags {
                    k.push(' ');
                    k.push_str(t);
                }
            }
            self.keys.push(k);
        }
        self.groups_for = None;
    }

    pub fn reset(&mut self) {
        self.keys.clear();
        self.groups.clear();
        self.groups_for = None;
        self.editing = None;
    }

    fn regroup(&mut self, kind: AssetKind, assets: &[Asset]) {
        let key = (kind, self.search.clone(), assets.len());
        if self.groups_for.as_ref() == Some(&key) {
            return;
        }
        self.groups_for = Some(key);
        let words: Vec<String> = self.search.to_lowercase().split_whitespace().map(String::from).collect();
        let mut ids: Vec<u32> = (0..assets.len() as u32)
            .filter(|&i| assets[i as usize].kind == kind)
            .filter(|&i| words.iter().all(|w| self.keys.get(i as usize).is_some_and(|k| k.contains(w.as_str()))))
            .collect();
        ids.sort_by(|&a, &b| natural_cmp(&assets[a as usize].name, &assets[b as usize].name));
        // Items per folder.
        let mut folders: std::collections::HashMap<String, (Vec<u32>, Vec<u32>)> = std::collections::HashMap::new();
        for id in ids {
            let a = &assets[id as usize];
            let name = if a.category.is_empty() { "(no folder)".to_string() } else { a.category.clone() };
            let e = folders.entry(name).or_default();
            match &a.attrs {
                _ => e.0.push(id),
            }
        }
        // Every folder and the folders above it.
        let mut children: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
        let mut known: HashSet<String> = HashSet::new();
        for path in folders.keys() {
            let mut p = path.clone();
            loop {
                if !known.insert(p.clone()) {
                    break;
                }
                let parent = p.rsplit_once('/').map_or(String::new(), |(a, _)| a.to_string());
                children.entry(parent.clone()).or_default().push(p.clone());
                if parent.is_empty() {
                    break;
                }
                p = parent;
            }
        }
        // Siblings: the user's order first, then natural order.
        for (parent, list) in children.iter_mut() {
            let custom = self.order.get(&order_key(kind, parent));
            let label = |p: &String| p.rsplit('/').next().unwrap_or(p).to_string();
            list.sort_by(|a, b| {
                let pos = |p: &String| custom.and_then(|c| c.iter().position(|n| *n == label(p))).unwrap_or(usize::MAX);
                pos(a).cmp(&pos(b)).then_with(|| natural_cmp(&label(a), &label(b)))
            });
        }
        self.groups.clear();
        fn walk(
            path: &str,
            depth: usize,
            children: &std::collections::HashMap<String, Vec<String>>,
            folders: &mut std::collections::HashMap<String, (Vec<u32>, Vec<u32>)>,
            out: &mut Vec<Group>,
        ) -> usize {
            let at = out.len();
            let (items, walls) = folders.remove(path).unwrap_or_default();
            let mut total = items.len() + walls.len();
            out.push(Group {
                name: path.to_string(),
                label: path.rsplit('/').next().unwrap_or(path).to_string(),
                parent: path.rsplit_once('/').map_or(String::new(), |(a, _)| a.to_string()),
                depth,
                items,
                walls,
                total: 0,
            });
            for c in children.get(path).map(|v| v.as_slice()).unwrap_or(&[]) {
                total += walk(c, depth + 1, children, folders, out);
            }
            out[at].total = total;
            total
        }
        for top in children.get("").cloned().unwrap_or_default() {
            walk(&top, 0, &children, &mut folders, &mut self.groups);
        }
    }

    /// Moves a folder among its siblings and remembers the new order.
    fn move_group(&mut self, kind: AssetKind, gi: usize, how: Move) {
        let parent = self.groups[gi].parent.clone();
        let depth = self.groups[gi].depth;
        let mut sib: Vec<String> =
            self.groups.iter().filter(|g| g.depth == depth && g.parent == parent).map(|g| g.label.clone()).collect();
        let Some(i) = sib.iter().position(|n| *n == self.groups[gi].label) else { return };
        let key = order_key(kind, &parent);
        match how {
            Move::Up if i > 0 => sib.swap(i, i - 1),
            Move::Down if i + 1 < sib.len() => sib.swap(i, i + 1),
            Move::Top => {
                let n = sib.remove(i);
                sib.insert(0, n);
            }
            Move::Bottom => {
                let n = sib.remove(i);
                sib.push(n);
            }
            Move::Alphabetical => {
                self.order.remove(&key);
                self.groups_for = None;
                return;
            }
            _ => return,
        }
        // Keep folders hidden by a search in their old places.
        if let Some(old) = self.order.get(&key) {
            for n in old {
                if !sib.contains(n) {
                    sib.push(n.clone());
                }
            }
        }
        self.order.insert(key, sib);
        self.groups_for = None;
    }

    fn is_open_group(&self, kind: AssetKind, name: &str) -> bool {
        if !self.search.trim().is_empty() {
            return true;
        }
        match kind {
            AssetKind::Terrain => !self.folded.contains(name),
            AssetKind::Icon => self.unfolded.contains(name),
        }
    }

    fn toggle_group(&mut self, kind: AssetKind, name: &str) {
        let set = match kind {
            AssetKind::Terrain => &mut self.folded,
            AssetKind::Icon => &mut self.unfolded,
        };
        if !set.remove(name) {
            set.insert(name.to_string());
        }
    }

    /// Opens `name` (and the folders it is in) and closes every other folder.
    fn open_only(&mut self, kind: AssetKind, name: &str) {
        let keep = |g: &str| g == name || name.starts_with(&format!("{g}/")) || g.starts_with(&format!("{name}/"));
        match kind {
            AssetKind::Icon => {
                self.unfolded = self.groups.iter().map(|g| g.name.clone()).filter(|g| g == name || name.starts_with(&format!("{g}/"))).collect();
            }
            AssetKind::Terrain => {
                self.folded = self.groups.iter().map(|g| g.name.clone()).filter(|g| !keep(g)).collect();
            }
        }
    }

    fn open_group(&mut self, kind: AssetKind, name: &str) {
        if !self.is_open_group(kind, name) {
            self.toggle_group(kind, name);
        }
        // The folders it is in must be open too.
        let parents: Vec<String> = self.groups.iter().map(|g| g.name.clone()).filter(|g| name.starts_with(&format!("{g}/"))).collect();
        for p in parents {
            if !self.is_open_group(kind, &p) {
                self.toggle_group(kind, &p);
            }
        }
    }

    fn close_all(&mut self, kind: AssetKind) {
        match kind {
            AssetKind::Icon => self.unfolded.clear(),
            AssetKind::Terrain => self.folded = self.groups.iter().map(|g| g.name.clone()).collect(),
        }
    }

    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        assets: &mut [Asset],
        roots: &[LibraryRoot],
        thumbs: &mut Thumbs,
        icon_tex: &mut TextureCache,
        terrain_tex: &mut TextureCache,
    ) -> Option<PickerEvent> {
        let mut event = self.settings_window(ctx, assets, roots);
        let kind = self.open?;
        self.regroup(kind, assets);

        let screen = ctx.content_rect();
        let dim = Color32::from_black_alpha(if kind == AssetKind::Icon { 120 } else { 70 });

        let (cell_w, thumb) = match kind {
            AssetKind::Terrain => (70.0, vec2(62.0, 46.0)),
            AssetKind::Icon => (74.0, vec2(62.0, 62.0)),
        };
        let cell_h = thumb.y + 18.0;
        let width = (screen.width() - 80.0).clamp(320.0, 1060.0);
        // A list of folders on the left, to jump to one (when there is room).
        let side_w = if width >= 760.0 { 190.0 } else { 0.0 };
        let speed_id = Id::unique("picker_scroll_speed");
        let mut speed: f32 = ctx.data_mut(|d| d.get_persisted(speed_id)).unwrap_or(3.0);
        let one_id = Id::unique("picker_one_open");
        let mut one_open: bool = ctx.data_mut(|d| d.get_persisted(one_id)).unwrap_or(false);
        // Page Up / Page Down, Ctrl+Home / Ctrl+End move through the list.
        let (pg_up, pg_down, home, end) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::PageUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::PageDown),
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::Home),
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::End),
            )
        });
        let page = (self.view_h - 60.0).max(100.0);
        if pg_up {
            self.scroll_to = Some((self.last_offset - page).max(0.0));
        }
        if pg_down {
            self.scroll_to = Some(self.last_offset + page);
        }
        if home {
            self.scroll_to = Some(0.0);
        }
        if end {
            self.scroll_to = Some(f32::MAX / 4.0);
        }
        let height = (screen.height() - 70.0).max(240.0);
        let title = if kind == AssetKind::Terrain { "Choose terrain" } else { "Choose icon" };
        let mut hovered: Option<u32> = None;
        let mut window_rect = Rect::NOTHING;

        egui::Area::new(Id::unique("picker"))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 8.0))
            .show(ctx, |ui| {
                // Dim the map behind.
                ui.painter().with_clip_rect(screen).rect_filled(screen, 0.0, dim);
                let frame = egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(14, 14, 16, 236))
                    .stroke(Stroke::new(2.0, EDGE))
                    .corner_radius(6)
                    .inner_margin(10);
                let resp = frame.show(ui, |ui| {
                    ui.set_width(width);
                    ui.set_height(height);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(title).size(16.0).color(BAR_TEXT));
                        ui.add_space(12.0);
                        let s = ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .hint_text("Type to search names and tags…")
                                .desired_width(width - 300.0),
                        );
                        if self.focus_search {
                            s.request_focus();
                            self.focus_search = false;
                        }
                        if s.changed() {
                            self.groups_for = None;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Close (Esc)").clicked() {
                                self.open = None;
                            }
                        });
                    });
                    ui.horizontal(|ui| {
                        match &self.note {
                            Some(n) => ui.label(egui::RichText::new(n).color(Color32::from_rgb(230, 200, 130))),
                            None => ui.label(
                                egui::RichText::new(if kind == AssetKind::Terrain {
                                    "Click: choose · Ctrl+click several: paint them mixed at random · Right-click: settings"
                                } else {
                                    "Click: choose · Ctrl+click several: gather them for a random preset · Right-click: settings"
                                })
                                    .small()
                                    .weak(),
                            ),
                        };
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            for &v in SPEEDS.iter().rev() {
                                if ui.selectable_label(speed == v, format!("{v}x")).on_hover_text("How far one turn of the mouse wheel scrolls").clicked() {
                                    speed = v;
                                    ctx.data_mut(|d| d.insert_persisted(speed_id, v));
                                }
                            }
                            ui.label(egui::RichText::new("Wheel speed").small());
                            ui.add_space(10.0);
                            if ui.checkbox(&mut one_open, "One folder open at a time").on_hover_text("Opening a folder closes the others").changed() {
                                ctx.data_mut(|d| d.insert_persisted(one_id, one_open));
                            }
                            if ui.small_button("Close all folders").clicked() {
                                self.close_all(kind);
                            }
                        });
                    });
                    ui.add_space(4.0);
                    self.regroup(kind, assets);
                    if let Some(name) = self.jump.clone() {
                        if one_open { self.open_only(kind, &name) } else { self.open_group(kind, &name) }
                    }
                    // Opening at what is chosen now: its folder must be open.
                    let reveal = self.reveal.take();
                    if let Some(id) = reveal {
                        if let Some(name) = self.groups.iter().find(|g| g.items.contains(&id) || g.walls.contains(&id)).map(|g| g.name.clone()) {
                            self.open_group(kind, &name);
                        }
                    }
                    let cols_at = |depth: usize, avail: f32| (((avail - depth as f32 * 18.0) / cell_w).floor() as usize).max(1);
                    let avail = ui.available_width() - if side_w > 0.0 { side_w + 8.0 } else { 0.0 } - 14.0;
                    // Rows to draw, with their heights.
                    let mut rows: Vec<(Row, f32)> = Vec::new();
                    // Folders inside a closed folder are hidden.
                    let mut closed_at: Option<usize> = None;
                    for (gi, g) in self.groups.iter().enumerate() {
                        if let Some(d) = closed_at {
                            if g.depth > d {
                                continue;
                            }
                            closed_at = None;
                        }
                        if g.total == 0 {
                            continue;
                        }
                        rows.push((Row::Header(gi), HEADER_H + 4.0));
                        if !self.is_open_group(kind, &g.name) {
                            closed_at = Some(g.depth);
                            continue;
                        }
                        let cols = cols_at(g.depth, avail);
                        for start in (0..g.items.len()).step_by(cols) {
                            rows.push((Row::Cells { group: gi, walls: false, start }, cell_h));
                        }
                        if !g.walls.is_empty() {
                            rows.push((Row::Walls(gi), SUB_H + 2.0));
                            for start in (0..g.walls.len()).step_by(cols) {
                                rows.push((Row::Cells { group: gi, walls: true, start }, cell_h));
                            }
                        }
                    }
                    if rows.is_empty() {
                        ui.label("Nothing found.");
                        return;
                    }
                    let total: f32 = rows.iter().map(|r| r.1).sum();
                    // Where each folder bar is in the list.
                    let mut header_y: std::collections::HashMap<usize, f32> = std::collections::HashMap::new();
                    let mut yy = 0.0;
                    for (row, h) in &rows {
                        if let Row::Header(gi) = row {
                            header_y.insert(*gi, yy);
                        }
                        yy += h;
                    }
                    if let Some(name) = self.jump.take() {
                        if let Some(y) = self.groups.iter().position(|g| g.name == name).and_then(|gi| header_y.get(&gi)) {
                            self.scroll_to = Some(*y);
                        }
                    } else if let Some(id) = reveal {
                        // Its row, in the middle of the view.
                        let mut yy = 0.0;
                        for (row, h) in &rows {
                            if let Row::Cells { group, walls, start } = row {
                                let g = &self.groups[*group];
                                let list = if *walls { &g.walls } else { &g.items };
                                if list.iter().skip(*start).take(cols_at(g.depth, avail)).any(|&i| i == id) {
                                    let view = if self.view_h > 0.0 { self.view_h } else { height * 0.7 };
                                    self.scroll_to = Some((yy - view / 2.0 + h / 2.0).max(0.0));
                                    break;
                                }
                            }
                            yy += h;
                        }
                    }
                    // The folder at the top of the view.
                    let current = header_y.iter().filter(|(_, y)| **y <= self.last_offset + 2.0).max_by(|a, b| a.1.total_cmp(b.1)).map(|(gi, _)| *gi);
                    let mut jump_to: Option<String> = None;
                    let mut toggle: Option<String> = None;
                    let mut moving: Option<(usize, Move)> = None;
                    ui.horizontal_top(|ui| {
                    if side_w > 0.0 {
                        ui.allocate_ui_with_layout(vec2(side_w, ui.available_height()), egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.set_width(side_w);
                            ui.label(egui::RichText::new("Folders").small().color(BAR_TEXT));
                            egui::ScrollArea::vertical().id_salt(("picker_side", kind == AssetKind::Icon)).auto_shrink([false, false]).show(ui, |ui| {
                                let cur_name = current.map(|gi| self.groups[gi].name.clone());
                                for g in self.groups.iter().filter(|g| g.depth <= 1 && g.total > 0) {
                                    let here = cur_name.as_deref().is_some_and(|c| c == g.name || c.starts_with(&format!("{}/", g.name)));
                                    let mut job = egui::text::LayoutJob::simple_singleline(
                                        format!("{}  ({})", g.label, g.total),
                                        FontId::proportional(if g.depth == 0 { 12.5 } else { 11.5 }),
                                        if here { Color32::WHITE } else if g.depth == 0 { BAR_TEXT } else { Color32::from_gray(185) },
                                    );
                                    job.wrap = egui::text::TextWrapping { max_width: side_w - 22.0 - g.depth as f32 * 12.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                                    ui.horizontal(|ui| {
                                        ui.add_space(g.depth as f32 * 12.0);
                                        let r = ui.add(egui::Button::selectable(here, job).frame_when_inactive(false));
                                        if r.on_hover_text(&g.name).clicked() {
                                            jump_to = Some(g.name.clone());
                                        }
                                    });
                                }
                            });
                        });
                    }
                    ui.vertical(|ui| {
                    let mut area = egui::ScrollArea::vertical()
                        .id_salt(("picker_scroll", kind == AssetKind::Icon))
                        .auto_shrink([false, false])
                        .wheel_scroll_multiplier(vec2(1.0, speed));
                    if let Some(y) = self.scroll_to.take() {
                        area = area.vertical_scroll_offset(y);
                    }
                    area.show_viewport(
                        ui,
                        |ui, viewport| {
                            self.last_offset = viewport.min.y;
                            self.view_h = viewport.height();
                            ui.set_height(total);
                            let origin = ui.max_rect().min;
                            let w = ui.available_width();
                            let mut y = 0.0;
                            for (row, h) in &rows {
                                let (top, bottom) = (y, y + h);
                                y = bottom;
                                if bottom < viewport.min.y || top > viewport.max.y {
                                    continue;
                                }
                                let r = Rect::from_min_size(origin + vec2(0.0, top), vec2(w, *h));
                                match row {
                                    Row::Header(gi) => {
                                        let g = &self.groups[*gi];
                                        let indent = g.depth as f32 * 18.0;
                                        let bar = Rect::from_min_size(r.min + vec2(indent, 2.0), vec2(w - indent, HEADER_H));
                                        let resp = ui.interact(bar, Id::unique(("grp", &g.name)), Sense::click());
                                        // Deeper folders get darker bars.
                                        let base = BAR.gamma_multiply(1.0 - 0.22 * (g.depth.min(3) as f32));
                                        let fill = if resp.hovered() { base.gamma_multiply(1.3) } else { base };
                                        ui.painter().rect_filled(bar, 2.0, fill);
                                        let open = self.is_open_group(kind, &g.name);
                                        let label = format!("{}  {}   ({})", if open { "−" } else { "+" }, g.label, g.total);
                                        let size = if g.depth == 0 { 14.0 } else { 13.0 };
                                        ui.painter().text(bar.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(size), BAR_TEXT);
                                        // Up / down arrows on hover to reorder; more in the right-click menu.
                                        let mut arrow_hit = false;
                                        let click_pos = ui.input(|i| i.pointer.interact_pos());
                                        for (k, up) in [(0, true), (1, false)] {
                                            let c = pos2(bar.right() - 16.0 - 24.0 * k as f32, bar.center().y);
                                            let hit = Rect::from_center_size(c, vec2(22.0, HEADER_H));
                                            let over = click_pos.is_some_and(|p| hit.contains(p));
                                            if resp.hovered() {
                                                let col = if over { Color32::WHITE } else { BAR_TEXT.gamma_multiply(0.8) };
                                                let (d, s) = (if up { -1.0 } else { 1.0 }, 5.0);
                                                let pts = vec![c + vec2(-s, -d * s * 0.6), c + vec2(s, -d * s * 0.6), c + vec2(0.0, d * s * 0.8)];
                                                ui.painter().add(egui::Shape::convex_polygon(pts, col, Stroke::NONE));
                                            }
                                            if resp.clicked() && over {
                                                moving = Some((*gi, if up { Move::Up } else { Move::Down }));
                                                arrow_hit = true;
                                            }
                                        }
                                        if resp.clicked() && !arrow_hit {
                                            toggle = Some(g.name.clone());
                                        }
                                        let resp = resp.on_hover_text_at_pointer("Click to open or close. Arrows or right-click: change the order.");
                                        resp.context_menu(|ui| {
                                            for (t, m) in [
                                                ("Move up", Move::Up),
                                                ("Move down", Move::Down),
                                                ("Move to the top", Move::Top),
                                                ("Move to the bottom", Move::Bottom),
                                                ("Sort these folders A-Z again", Move::Alphabetical),
                                            ] {
                                                if ui.button(t).clicked() {
                                                    moving = Some((*gi, m));
                                                    ui.close();
                                                }
                                            }
                                        });
                                    }
                                    Row::Walls(gi) => {
                                        let indent = self.groups[*gi].depth as f32 * 18.0 + 18.0;
                                        let bar = Rect::from_min_size(r.min + vec2(indent, 1.0), vec2(w - indent, SUB_H));
                                        ui.painter().rect_filled(bar, 2.0, Color32::from_rgba_unmultiplied(112, 96, 52, 70));
                                        ui.painter().text(bar.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, "Walls", FontId::proportional(13.0), BAR_TEXT);
                                    }
                                    Row::Cells { group, walls, start } => {
                                        let g = &self.groups[*group];
                                        let list = if *walls { &g.walls } else { &g.items };
                                        let indent = g.depth as f32 * 18.0;
                                        for (c, &id) in list.iter().skip(*start).take(cols_at(g.depth, avail)).enumerate() {
                                            let cell = Rect::from_min_size(r.min + vec2(indent + c as f32 * cell_w, 0.0), vec2(cell_w, cell_h));
                                            let resp = ui.interact(cell, Id::unique(("cell", id)), Sense::click());
                                            let a = &assets[id as usize];
                                            let img = Rect::from_min_size(cell.min + vec2((cell_w - thumb.x) / 2.0, 2.0), thumb);
                                            if kind == AssetKind::Icon {
                                                ui.painter().rect_filled(img, 3.0, Color32::from_gray(70));
                                            }
                                            match thumbs.get(id, a, roots) {
                                                Some(Some(tex)) => {
                                                    egui::Image::new((tex, thumb)).paint_at(ui, img);
                                                }
                                                Some(None) => {
                                                    ui.painter().text(img.center(), Align2::CENTER_CENTER, "?", FontId::proportional(16.0), Color32::from_rgb(220, 120, 120));
                                                }
                                                None => {
                                                    ui.painter().rect_filled(img, 2.0, Color32::from_gray(40));
                                                }
                                            }
                                            // What is chosen now, and the terrains in the mix.
                                            let gold = Color32::from_rgb(255, 205, 80);
                                            if self.selected[(kind == AssetKind::Icon) as usize] == Some(id) && (if kind == AssetKind::Terrain { &self.mix } else { &self.group }).is_empty() {
                                                ui.painter().rect_filled(cell.shrink(1.0), 4.0, Color32::from_rgba_unmultiplied(255, 205, 80, 40));
                                                ui.painter().rect_stroke(img.expand(2.0), 3.0, Stroke::new(3.0, gold), egui::StrokeKind::Outside);
                                            }
                                            let marked = if kind == AssetKind::Terrain { &self.mix } else { &self.group };
                                            if let Some(n) = marked.iter().position(|&m| m == id) {
                                                let green = Color32::from_rgb(110, 220, 120);
                                                ui.painter().rect_filled(cell.shrink(1.0), 4.0, Color32::from_rgba_unmultiplied(110, 220, 120, 40));
                                                ui.painter().rect_stroke(img.expand(2.0), 3.0, Stroke::new(3.0, green), egui::StrokeKind::Outside);
                                                let c = img.left_top() + vec2(10.0, 10.0);
                                                ui.painter().circle_filled(c, 9.0, green);
                                                ui.painter().text(c, Align2::CENTER_CENTER, format!("{}", n + 1), FontId::proportional(12.0), Color32::BLACK);
                                            }
                                            if resp.hovered() {
                                                hovered = Some(id);
                                                ui.painter().rect_filled(img, 2.0, Color32::from_rgba_unmultiplied(170, 60, 40, 70));
                                                ui.painter().rect_stroke(img, 2.0, Stroke::new(1.5, Color32::from_rgb(230, 190, 120)), egui::StrokeKind::Outside);
                                            }
                                            let mut job = egui::text::LayoutJob::simple_singleline(a.name.clone(), FontId::proportional(11.0), Color32::from_gray(200));
                                            job.wrap = egui::text::TextWrapping { max_width: cell_w - 6.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                                            let galley = ui.painter().layout_job(job);
                                            let at = pos2(cell.center().x - galley.size().x / 2.0, img.bottom() + 2.0);
                                            ui.painter().galley(at, galley, Color32::from_gray(200));
                                            if resp.clicked() {
                                                let ctrl = ui.input(|i| i.modifiers.command);
                                                event = Some(if ctrl { PickerEvent::Mixed(id) } else { PickerEvent::Picked(id) });
                                            }
                                            if resp.secondary_clicked() {
                                                self.editing = Some(id);
                                            }
                                        }
                                    }
                                }
                            }
                        },
                    );
                    });
                    });
                    if let Some(name) = jump_to {
                        self.jump = Some(name);
                    }
                    if let Some(name) = toggle {
                        if one_open && !self.is_open_group(kind, &name) {
                            self.open_only(kind, &name);
                        } else {
                            self.toggle_group(kind, &name);
                        }
                    }
                    if let Some((gi, how)) = moving {
                        self.move_group(kind, gi, how);
                        event = Some(PickerEvent::OrderChanged);
                    }
                });
                window_rect = resp.response.rect;
            });

        // Full name of the hovered asset, and a large preview on the left.
        if let Some(id) = hovered {
            let a = &assets[id as usize];
            egui::Area::new(Id::unique("picker_name"))
                .order(Order::Tooltip)
                .fixed_pos(pos2(window_rect.center().x, (window_rect.bottom() + 4.0).min(screen.bottom() - 34.0)))
                .pivot(Align2::CENTER_TOP)
                .show(ctx, |ui| {
                    egui::Frame::new().fill(Color32::from_rgba_unmultiplied(20, 20, 22, 240)).stroke(Stroke::new(1.5, EDGE)).corner_radius(5).inner_margin(6).show(ui, |ui| {
                        // On one line, however long the name is.
                        ui.add(egui::Label::new(egui::RichText::new(&a.name).color(BAR_TEXT)).extend());
                    });
                });
            if kind == AssetKind::Icon && window_rect.left() > 200.0 {
                let side = (window_rect.left() - 30.0).min(260.0);
                egui::Area::new(Id::unique("picker_preview"))
                    .order(Order::Foreground)
                    // Middle of the left side, below the info panel in the top-left corner.
                    .fixed_pos(pos2(window_rect.left() - side - 16.0, screen.center().y.max(330.0 + side / 2.0 + 30.0)))
                    .pivot(Align2::LEFT_CENTER)
                    .show(ctx, |ui| {
                        ui.set_width(side);
                        let full = icon_tex.get(id, || asset_path(roots, a)).map(|t| (t.tex.id(), t.original));
                        let (tex, size) = match full {
                            Some((t, o)) => (Some(t), Some(o)),
                            None => (thumbs.get(id, a, roots).flatten(), None),
                        };
                        if let Some(tex) = tex {
                            let aspect = size.map_or(1.0, |s| s[0] as f32 / s[1].max(1) as f32);
                            let sz = if aspect >= 1.0 { vec2(side, side / aspect) } else { vec2(side * aspect, side) };
                            ui.add(egui::Image::new((tex, sz)));
                        }
                        ui.add(egui::Label::new(egui::RichText::new(&a.name).color(BAR_TEXT)).wrap());
                        let squares = match (&a.attrs, size) {
                            (Attrs::Icon(IconAttrs { footprint: Some((w, h)), .. }), _) => Some((*w as f32, *h as f32)),
                            (_, Some(s)) => Some((s[0] as f32 / 64.0, s[1] as f32 / 64.0)),
                            _ => None,
                        };
                        if let Some((w, h)) = squares {
                            ui.label(format!("size: {} × {} squares", fmt_sq(w), fmt_sq(h)));
                        }
                    });
            }
            if kind == AssetKind::Terrain && window_rect.left() > 200.0 {
                let side = (window_rect.left() - 50.0).min(260.0);
                egui::Area::new(Id::unique("picker_preview"))
                    .order(Order::Foreground)
                    .fixed_pos(pos2(window_rect.left() - side - 32.0, screen.center().y.max(330.0 + side / 2.0 + 30.0)))
                    .pivot(Align2::LEFT_CENTER)
                    .show(ctx, |ui| {
                        let backing = egui::Frame::new().fill(Color32::from_rgba_unmultiplied(14, 14, 16, 230)).stroke(Stroke::new(1.5, EDGE)).corner_radius(5).inner_margin(8);
                        backing.show(ui, |ui| {
                            ui.set_width(side);
                            let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
                            // The picture repeated 2 × 2, as it tiles on the map.
                            let full = terrain_tex.get(id, || asset_path(roots, a)).map(|t| (t.tex.id(), t.original));
                            match full {
                                Some((tex, _)) => {
                                    let mut mesh = egui::Mesh::with_texture(tex);
                                    mesh.add_rect_with_uv(rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(2.0, 2.0)), Color32::WHITE);
                                    ui.painter().add(mesh);
                                }
                                None => {
                                    if let Some(Some(tex)) = thumbs.get(id, a, roots) {
                                        ui.painter().image(tex, rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                                    }
                                    ctx.request_repaint();
                                }
                            }
                            ui.add(egui::Label::new(egui::RichText::new(&a.name).color(BAR_TEXT)).wrap());
                            ui.label(egui::RichText::new("shown repeated 2 × 2, as it tiles").small().weak());
                            if let (Some([w, h]), Attrs::Terrain(t)) = (full.map(|f| f.1), &a.attrs) {
                                let per = t.px_per_square.max(1) as f32;
                                ui.label(format!("{w} × {h} px · one copy covers {} × {} squares", fmt_sq(w as f32 / per), fmt_sq(h as f32 / per)));
                            }
                        });
                    });
            }
        }
        if self.scroll_to.is_some() || self.jump.is_some() {
            ctx.request_repaint();
        }
        if event.is_some() && matches!(event, Some(PickerEvent::Picked(_))) {
            self.open = None;
        }
        event
    }

    /// The settings window for one asset (opened by right-clicking it in the picker).
    fn settings_window(&mut self, ctx: &egui::Context, assets: &mut [Asset], roots: &[LibraryRoot]) -> Option<PickerEvent> {
        let id = self.editing?;
        let asset = assets.get_mut(id as usize)?;
        let mut open = true;
        let mut changed = false;
        egui::Window::new("Settings")
            .id(Id::unique("asset_settings"))
            .order(Order::Tooltip)
            .collapsible(false)
            .resizable(false)
            .default_pos(ctx.pointer_latest_pos().unwrap_or_default() + vec2(12.0, 0.0))
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(260.0);
                changed = attributes_ui(ui, asset, roots);
            });
        if !open {
            self.editing = None;
        }
        changed.then_some(PickerEvent::Changed(id))
    }
}

fn fmt_sq(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{}", v.round())
    } else {
        format!("{v:.1}")
    }
}

/// "Pixels per square" of a terrain picture. Returns true if it changed.
pub fn px_per_square_ui(ui: &mut egui::Ui, v: &mut u16) -> bool {
    let tip = "How many pixels of the picture make one square. 64 is normal (as in Floorplan Generator). \
               For a picture enlarged 2× or 4× to look sharper, use 128 or 256 so it keeps its size on the map. \
               Lower numbers make the pattern bigger, higher numbers smaller (up to 4096, typed in).";
    let mut c = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        ui.add_sized(vec2(44.0, 18.0), egui::Label::new("Px/sq")).on_hover_text(tip);
        c |= ui.add(egui::DragValue::new(v).range(8..=4096).speed(1.0)).on_hover_text(tip).changed();
        for p in [64u16, 128, 256, 512, 1024, 2048] {
            c |= ui.selectable_value(v, p, p.to_string()).on_hover_text(tip).changed();
        }
    });
    c
}

/// Size of a fence's pictures on the map. Returns true if it changed.
pub fn fence_size_ui(ui: &mut egui::Ui, v: &mut f32, label_width: f32) -> bool {
    let tip = "How big the fence is drawn. Smaller makes it thinner, with everything in it (shingles, sticks, joints) shrunk alike, so nothing looks squashed. 100%: as made.";
    let mut c = false;
    ui.horizontal(|ui| {
        slider_label(ui, "Fence size", label_width).on_hover_text(tip);
        for p in [0.5f32, 0.75, 1.0] {
            c |= ui.selectable_label((*v - p).abs() < 0.005, format!("{:.0}%", p * 100.0)).on_hover_text(tip).clicked().then(|| *v = p).is_some();
        }
        ui.spacing_mut().slider_width = (ui.available_width() - 60.0).clamp(80.0, 160.0);
        c |= ui.add(egui::Slider::new(v, 0.25..=1.5).step_by(0.01).custom_formatter(|x, _| format!("{:.0}%", x * 100.0))).on_hover_text(tip).changed();
    });
    c
}

/// Settings of one asset. Returns true if anything changed.
pub fn attributes_ui(ui: &mut egui::Ui, asset: &mut Asset, roots: &[LibraryRoot]) -> bool {
    let mut changed = false;
    ui.label(egui::RichText::new(&asset.name).strong().color(BAR_TEXT));
    ui.label(egui::RichText::new(&asset.category).weak());
    if let Some(r) = roots.get(asset.root) {
        ui.label(egui::RichText::new(format!("{} KB · {}", asset.file_size / 1024, r.path.display())).weak().small());
    }
    ui.separator();
    let fence = bm_core::fence::is_strip_path(&asset.rel_path);
    match &mut asset.attrs {
        Attrs::Terrain(t) if fence => {
            changed |= fence_size_ui(ui, &mut t.fence_size, 70.0);
            changed |= ui.checkbox(&mut t.casts_no_shadow, "Casts no shadow").changed();
        }
        Attrs::Terrain(t) => {
            changed |= level_ui(ui, "Edges", "How rough its borders with other floors and heights are. Where two floors meet, the straighter one decides, so two straight floors always meet in a straight line", &mut t.straightness, EDGE_NAMES, 52.0);
            changed |= spacing_ui(ui, &mut t.spacing, 52.0);
            changed |= level_ui(ui, "Blend", "How softly it fades into neighbouring floors. Where two floors meet, the softer one decides, unless either is Crisp (then the line stays almost sharp). A blend never reaches past the neighbouring square", &mut t.fuzziness, BLEND_NAMES, 52.0);
            changed |= px_per_square_ui(ui, &mut t.px_per_square);
            changed |= ui.checkbox(&mut t.black_border, "Black border").changed();
            changed |= ui.checkbox(&mut t.never_shaded, "Never shaded").changed();
            changed |= ui.checkbox(&mut t.casts_no_shadow, "Casts no shadow").changed();
            changed |= ui.checkbox(&mut t.reduced_wall_shade, "Reduced wall shade").changed();
            changed |= ui
                .checkbox(&mut t.turn_on_vertical_walls, "Turn on vertical walls")
                .on_hover_text("As a wall, vertical walls show the picture turned a quarter, so planks or rows of stones run along every wall")
                .changed();
        }
        Attrs::Icon(i) => {
            ui.horizontal(|ui| {
                ui.label("Shadow");
                for (v, l) in [(IconShadow::Normal, "Normal"), (IconShadow::Low, "Low"), (IconShadow::Long, "Long")] {
                    changed |= ui.radio_value(&mut i.shadow, v, l).changed();
                }
            });
            changed |= ui.checkbox(&mut i.door, "Door").on_hover_text("Drawn on top of walls").changed();
            changed |= ui.checkbox(&mut i.carpet, "Carpet").on_hover_text("Drawn below everything else").changed();
            if let Some((w, h)) = i.footprint {
                ui.label(format!("Footprint: {w} × {h} squares"));
            }
            if !i.tags.is_empty() {
                ui.label(format!("Tags: {}", i.tags.join(", ")));
            }
        }
    }
    changed
}

/// Compares names so that "Bed 2" sorts before "Bed 10".
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let na = a.iter().take_while(|c| c.is_ascii_digit()).count();
                let nb = b.iter().take_while(|c| c.is_ascii_digit()).count();
                let (da, db) = (&a[..na], &b[..nb]);
                let ta = da.iter().skip_while(|&&c| c == b'0').count();
                let tb = db.iter().skip_while(|&&c| c == b'0').count();
                let ord = ta.cmp(&tb).then_with(|| da[na - ta..].cmp(&db[nb - tb..]));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
                a = &a[na..];
                b = &b[nb..];
            }
            (Some(x), Some(y)) => {
                let ord = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
                a = &a[1..];
                b = &b[1..];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn natural_order() {
        let mut v = vec!["Bed 10", "Bed 2", "bed 1", "Apple"];
        v.sort_by(|a, b| super::natural_cmp(a, b));
        assert_eq!(v, ["Apple", "bed 1", "Bed 2", "Bed 10"]);
    }
}

pub const EDGE_NAMES: [&str; 4] = ["Ragged", "Rough", "Slight", "Straight"];
pub const BLEND_NAMES: [&str; 4] = ["Crisp", "Soft", "Softer", "Softest"];

/// A border setting from 1 to 4: four named presets, and a slider for any value between them.
pub fn level_ui(ui: &mut egui::Ui, label: &str, tip: &str, v: &mut f32, names: [&str; 4], label_width: f32) -> bool {
    let tip = format!("{tip}. Drag for any value in between; it settles on {} near the marks. Right click for the presets.", names.join(" / "));
    let mut changed = false;
    ui.horizontal(|ui| {
        slider_label(ui, label, label_width).on_hover_text(&tip);
        let presets: Vec<(f32, String)> = names.iter().enumerate().map(|(k, n)| ((k + 1) as f32, n.to_string())).collect();
        changed |= preset_buttons(ui, v, &presets);
        ui.spacing_mut().slider_width = (ui.available_width() - 60.0).clamp(90.0, 160.0);
        let r = ui.add(
            egui::Slider::new(v, 1.0..=4.0)
                .step_by(0.05)
                .custom_formatter(move |x, _| {
                    let k = x.round();
                    if (x - k).abs() < 0.01 && (1.0..=4.0).contains(&k) {
                        names[k as usize - 1].to_string()
                    } else {
                        format!("{x:.2}")
                    }
                })
                .custom_parser(move |t| {
                    names.iter().position(|n| n.eq_ignore_ascii_case(t.trim())).map(|k| (k + 1) as f64).or_else(|| t.trim().parse().ok())
                }),
        );
        if r.dragged() || r.changed() {
            // A slight pull towards the four presets so they are easy to land on.
            let k = v.round();
            if (*v - k).abs() < 0.08 && *v != k {
                *v = k;
            }
        }
        changed |= r.changed();
        r.on_hover_text(&tip).context_menu(|ui| {
            for (k, n) in names.into_iter().enumerate() {
                let at = (k + 1) as f32;
                if ui.selectable_label((*v - at).abs() < 0.01, n).clicked() {
                    *v = at;
                    changed = true;
                    ui.close();
                }
            }
        });
    });
    changed
}

/// A slider's name, flush with the left edge, in a narrow column so the slider gets the room.
fn slider_label(ui: &mut egui::Ui, text: &str, label_width: f32) -> egui::Response {
    let w = label_width.min(46.0);
    ui.allocate_ui_with_layout(vec2(w, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(w);
        ui.label(text)
    })
    .inner
}

/// Tiny numbered buttons that set a slider to one of its presets (the name shows on hover).
fn preset_buttons(ui: &mut egui::Ui, v: &mut f32, presets: &[(f32, String)]) -> bool {
    let mut changed = false;
    let (gap, pad) = (ui.spacing().item_spacing.x, ui.spacing().button_padding);
    ui.spacing_mut().item_spacing.x = 1.0;
    ui.spacing_mut().button_padding = vec2(2.0, 0.0);
    for (k, (at, name)) in presets.iter().enumerate() {
        let on = (*v - at).abs() < 0.01;
        let b = egui::Button::new(egui::RichText::new(format!("{}", k + 1)).small()).selected(on).min_size(vec2(11.0, 15.0));
        if ui.add(b).on_hover_text(name).clicked() {
            *v = *at;
            changed = true;
        }
    }
    ui.spacing_mut().item_spacing.x = gap;
    ui.spacing_mut().button_padding = pad;
    changed
}

/// How far apart the bumps of a rough border are.
pub fn spacing_ui(ui: &mut egui::Ui, v: &mut f32, label_width: f32) -> bool {
    let tip = "How far apart the bumps of a ragged or rough border are: 1 is standard, higher values space the teeth further apart (fewer, wider bumps), lower values pack them closer.";
    let mut changed = false;
    ui.horizontal(|ui| {
        slider_label(ui, "Spacing", label_width).on_hover_text(tip);
        let presets: Vec<(f32, String)> = [0.5, 1.0, 1.5, 2.0].iter().map(|&x| (x, format!("{x:.1}"))).collect();
        changed |= preset_buttons(ui, v, &presets);
        ui.spacing_mut().slider_width = (ui.available_width() - 60.0).clamp(90.0, 160.0);
        changed |= ui.add(egui::Slider::new(v, 0.5..=3.0).step_by(0.05).fixed_decimals(2)).on_hover_text(tip).changed();
    });
    changed
}
