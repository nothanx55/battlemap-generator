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
    /// The settings of this asset were changed (save them).
    Changed(u32),
}

struct Group {
    name: String,
    items: Vec<u32>,
    walls: Vec<u32>,
}

enum Row {
    Header(usize),
    Walls,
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
}

impl Picker {
    pub fn show(&mut self, kind: AssetKind) {
        self.open = Some(kind);
        self.focus_search = true;
        self.note = None;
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
        ids.sort_by(|&a, &b| {
            let (a, b) = (&assets[a as usize], &assets[b as usize]);
            natural_cmp(&a.category, &b.category).then_with(|| natural_cmp(&a.name, &b.name))
        });
        self.groups.clear();
        for id in ids {
            let a = &assets[id as usize];
            let name = if a.category.is_empty() { "(no folder)".to_string() } else { a.category.clone() };
            if self.groups.last().is_none_or(|g| g.name != name) {
                self.groups.push(Group { name, items: Vec::new(), walls: Vec::new() });
            }
            let g = self.groups.last_mut().expect("just pushed");
            match &a.attrs {
                Attrs::Terrain(t) if t.wall => g.walls.push(id),
                _ => g.items.push(id),
            }
        }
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

    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        assets: &mut [Asset],
        roots: &[LibraryRoot],
        thumbs: &mut Thumbs,
        icon_tex: &mut TextureCache,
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
        let width = (screen.width() - 80.0).clamp(320.0, 860.0);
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
                    match &self.note {
                        Some(n) => ui.label(egui::RichText::new(n).color(Color32::from_rgb(230, 200, 130))),
                        None => ui.label(
                            egui::RichText::new("Click to choose. Right-click for its settings (borders, wall, shadow…).")
                                .small()
                                .weak(),
                        ),
                    };
                    ui.add_space(4.0);
                    self.regroup(kind, assets);
                    let cols = ((ui.available_width() / cell_w).floor() as usize).max(1);
                    // Rows to draw, with their heights.
                    let mut rows: Vec<(Row, f32)> = Vec::new();
                    for (gi, g) in self.groups.iter().enumerate() {
                        rows.push((Row::Header(gi), HEADER_H + 4.0));
                        if !self.is_open_group(kind, &g.name) {
                            continue;
                        }
                        for start in (0..g.items.len()).step_by(cols) {
                            rows.push((Row::Cells { group: gi, walls: false, start }, cell_h));
                        }
                        if !g.walls.is_empty() {
                            rows.push((Row::Walls, SUB_H + 2.0));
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
                    let mut toggle: Option<String> = None;
                    egui::ScrollArea::vertical().id_salt(("picker_scroll", kind == AssetKind::Icon)).auto_shrink([false, false]).show_viewport(
                        ui,
                        |ui, viewport| {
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
                                        let bar = Rect::from_min_size(r.min + vec2(0.0, 2.0), vec2(w, HEADER_H));
                                        let resp = ui.interact(bar, Id::unique(("grp", &g.name)), Sense::click());
                                        let fill = if resp.hovered() { BAR.gamma_multiply(1.25) } else { BAR };
                                        ui.painter().rect_filled(bar, 2.0, fill);
                                        let open = self.is_open_group(kind, &g.name);
                                        let n = g.items.len() + g.walls.len();
                                        let label = format!("{}  {}   ({n})", if open { "−" } else { "+" }, g.name);
                                        ui.painter().text(bar.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, label, FontId::proportional(14.0), BAR_TEXT);
                                        if resp.clicked() {
                                            toggle = Some(g.name.clone());
                                        }
                                    }
                                    Row::Walls => {
                                        let bar = Rect::from_min_size(r.min + vec2(0.0, 1.0), vec2(w, SUB_H));
                                        ui.painter().rect_filled(bar, 2.0, Color32::from_rgba_unmultiplied(112, 96, 52, 70));
                                        ui.painter().text(bar.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, "Walls", FontId::proportional(13.0), BAR_TEXT);
                                    }
                                    Row::Cells { group, walls, start } => {
                                        let g = &self.groups[*group];
                                        let list = if *walls { &g.walls } else { &g.items };
                                        for (c, &id) in list.iter().skip(*start).take(cols).enumerate() {
                                            let cell = Rect::from_min_size(r.min + vec2(c as f32 * cell_w, 0.0), vec2(cell_w, cell_h));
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
                                                event = Some(PickerEvent::Picked(id));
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
                    if let Some(name) = toggle {
                        self.toggle_group(kind, &name);
                    }
                });
                window_rect = resp.response.rect;
            });

        // Full name of the hovered asset, and a large preview for icons.
        if let Some(id) = hovered {
            let a = &assets[id as usize];
            egui::Area::new(Id::unique("picker_name"))
                .order(Order::Tooltip)
                .fixed_pos(pos2(screen.center().x, window_rect.bottom() + 4.0))
                .pivot(Align2::CENTER_TOP)
                .show(ctx, |ui| {
                    egui::Frame::new().fill(Color32::from_rgba_unmultiplied(20, 20, 22, 240)).stroke(Stroke::new(1.5, EDGE)).corner_radius(5).inner_margin(6).show(ui, |ui| {
                        ui.label(egui::RichText::new(&a.name).color(BAR_TEXT));
                    });
                });
            if kind == AssetKind::Icon && window_rect.left() > 200.0 {
                let side = (window_rect.left() - 30.0).min(260.0);
                egui::Area::new(Id::unique("picker_preview"))
                    .order(Order::Foreground)
                    .fixed_pos(pos2(window_rect.left() - side - 16.0, window_rect.top() + 20.0))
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
                        ui.label(egui::RichText::new(&a.name).color(BAR_TEXT));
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

/// Settings of one asset. Returns true if anything changed.
pub fn attributes_ui(ui: &mut egui::Ui, asset: &mut Asset, roots: &[LibraryRoot]) -> bool {
    let mut changed = false;
    ui.label(egui::RichText::new(&asset.name).strong().color(BAR_TEXT));
    ui.label(egui::RichText::new(&asset.category).weak());
    if let Some(r) = roots.get(asset.root) {
        ui.label(egui::RichText::new(format!("{} KB · {}", asset.file_size / 1024, r.path.display())).weak().small());
    }
    ui.separator();
    match &mut asset.attrs {
        Attrs::Terrain(t) => {
            changed |= ui.checkbox(&mut t.wall, "Wall").on_hover_text("Listed under Walls; squares of it count as high ground and cast shadows").changed();
            changed |= ui
                .add(egui::Slider::new(&mut t.straightness, 1..=4).text("Straightness"))
                .on_hover_text("How rough its borders with other floors are (4 = perfectly straight)")
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut t.fuzziness, 1..=4).text("Fuzziness"))
                .on_hover_text("How soft the blend into other floors is (1 = crisp, 4 = very soft)")
                .changed();
            changed |= ui.checkbox(&mut t.black_border, "Black border").changed();
            changed |= ui.checkbox(&mut t.never_shaded, "Never shaded").changed();
            changed |= ui.checkbox(&mut t.casts_no_shadow, "Casts no shadow").changed();
            changed |= ui.checkbox(&mut t.reduced_wall_shade, "Reduced wall shade").changed();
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
