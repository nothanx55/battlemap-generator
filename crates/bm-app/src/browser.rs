//! The asset library browser (left panel) and the attributes panel (right panel).

use crate::thumbs::Thumbs;
use bm_core::assets::*;
use bm_core::library::LibraryRoot;
use eframe::egui;
use std::collections::BTreeMap;

const CELL: f32 = 104.0;

pub struct Browser {
    pub tab: AssetKind,
    pub search: String,
    /// Selected category path; empty = all.
    pub category: String,
    pub selected: Option<u32>,
    filtered: Vec<u32>,
    dirty: bool,
    /// Lower-case text searched for each asset (name, category, tags).
    keys: Vec<String>,
    categories: BTreeMap<String, usize>,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            tab: AssetKind::Terrain,
            search: String::new(),
            category: String::new(),
            selected: None,
            filtered: Vec::new(),
            dirty: true,
            keys: Vec::new(),
            categories: BTreeMap::new(),
        }
    }
}

impl Browser {
    /// Call when the asset list changes.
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
        self.dirty = true;
    }

    pub fn reset(&mut self) {
        self.keys.clear();
        self.filtered.clear();
        self.categories.clear();
        self.selected = None;
        self.dirty = true;
    }

    fn refilter(&mut self, assets: &[Asset]) {
        self.dirty = false;
        let words: Vec<String> = self.search.to_lowercase().split_whitespace().map(String::from).collect();
        self.categories.clear();
        self.filtered.clear();
        for (i, a) in assets.iter().enumerate() {
            if a.kind != self.tab {
                continue;
            }
            // Count every ancestor folder so parents show totals.
            let mut path = String::new();
            for part in a.category.split('/').filter(|p| !p.is_empty()) {
                if !path.is_empty() {
                    path.push('/');
                }
                path.push_str(part);
                *self.categories.entry(path.clone()).or_default() += 1;
            }
            let in_cat = self.category.is_empty()
                || a.category == self.category
                || a.category.starts_with(&format!("{}/", self.category));
            if in_cat && words.iter().all(|w| self.keys[i].contains(w.as_str())) {
                self.filtered.push(i as u32);
            }
        }
        self.filtered.sort_by(|&a, &b| {
            let (a, b) = (&assets[a as usize], &assets[b as usize]);
            a.category.cmp(&b.category).then_with(|| natural_cmp(&a.name, &b.name))
        });
        let tab_selected = self.selected.is_some_and(|s| assets.get(s as usize).is_some_and(|a| a.kind == self.tab));
        if !tab_selected {
            self.selected = None;
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, assets: &[Asset], roots: &[LibraryRoot], thumbs: &mut Thumbs) {
        if self.dirty {
            self.refilter(assets);
        }
        ui.horizontal(|ui| {
            for (kind, label) in [(AssetKind::Terrain, "Terrain"), (AssetKind::Icon, "Icons")] {
                if ui.selectable_label(self.tab == kind, label).clicked() && self.tab != kind {
                    self.tab = kind;
                    self.category.clear();
                    self.dirty = true;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label("Search");
            if ui.text_edit_singleline(&mut self.search).changed() {
                self.dirty = true;
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().id_salt("categories").max_height(ui.available_height() * 0.3).show(ui, |ui| {
            if ui.selectable_label(self.category.is_empty(), "All").clicked() {
                self.category.clear();
                self.dirty = true;
            }
            let mut clicked = None;
            for (cat, n) in &self.categories {
                let depth = cat.matches('/').count();
                let leaf = cat.rsplit('/').next().unwrap_or(cat);
                ui.horizontal(|ui| {
                    ui.add_space(depth as f32 * 12.0);
                    if ui.selectable_label(self.category == *cat, format!("{leaf} ({n})")).clicked() {
                        clicked = Some(cat.clone());
                    }
                });
            }
            if let Some(c) = clicked {
                self.category = c;
                self.dirty = true;
            }
        });
        ui.separator();
        ui.label(format!("{} shown", self.filtered.len()));
        let cols = ((ui.available_width() / CELL).floor() as usize).max(1);
        let rows = self.filtered.len().div_ceil(cols);
        egui::ScrollArea::vertical().id_salt("assets").auto_shrink([false, false]).show_rows(
            ui,
            CELL,
            rows,
            |ui, range| {
                for row in range {
                    ui.horizontal(|ui| {
                        for col in 0..cols {
                            let Some(&id) = self.filtered.get(row * cols + col) else { break };
                            let a = &assets[id as usize];
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(CELL - 4.0, CELL - 4.0), egui::Sense::click());
                            let selected = self.selected == Some(id);
                            // Mid-grey backdrop so both dark and light icons are visible.
                            let bg = if selected { ui.visuals().selection.bg_fill } else { egui::Color32::from_gray(92) };
                            ui.painter().rect_filled(rect, 3.0, bg);
                            match thumbs.get(id, a, roots) {
                                Some(Some(tex)) => {
                                    let img = egui::Image::new((tex, egui::vec2(96.0, 96.0))).fit_to_exact_size(rect.shrink(4.0).size());
                                    img.paint_at(ui, rect.shrink(4.0));
                                }
                                Some(None) => {
                                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "unreadable", egui::FontId::proportional(11.0), ui.visuals().warn_fg_color);
                                }
                                None => {
                                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "…", egui::FontId::proportional(18.0), ui.visuals().weak_text_color());
                                }
                            }
                            let resp = resp.on_hover_text(&a.name);
                            if resp.clicked() {
                                self.selected = Some(id);
                            }
                        }
                    });
                }
            },
        );
    }
}

/// Attribute editor for the selected asset. Returns true if anything changed.
pub fn attributes_ui(ui: &mut egui::Ui, asset: &mut Asset, roots: &[LibraryRoot]) -> bool {
    let mut changed = false;
    ui.heading(&asset.name);
    ui.label(egui::RichText::new(&asset.category).weak());
    ui.label(egui::RichText::new(format!("{} KB", asset.file_size / 1024)).weak());
    if let Some(r) = roots.get(asset.root) {
        ui.label(egui::RichText::new(format!("Library: {}", r.path.display())).weak().small());
    }
    ui.separator();
    match &mut asset.attrs {
        Attrs::Terrain(t) => {
            changed |= ui.checkbox(&mut t.wall, "Wall").on_hover_text("Draws as a wall and casts shadows").changed();
            changed |= ui
                .add(egui::Slider::new(&mut t.straightness, 1..=4).text("Straightness"))
                .on_hover_text("How far borders with other floors may wander (4 = perfectly straight)")
                .changed();
            changed |= ui
                .add(egui::Slider::new(&mut t.fuzziness, 1..=4).text("Fuzziness"))
                .on_hover_text("How soft the transition to other floors is (1 = crisp, 4 = very soft)")
                .changed();
            ui.separator();
            changed |= ui.checkbox(&mut t.black_border, "Black border").changed();
            changed |= ui.checkbox(&mut t.never_shaded, "Never shaded").changed();
            changed |= ui.checkbox(&mut t.casts_no_shadow, "Casts no shadow").changed();
            changed |= ui.checkbox(&mut t.reduced_wall_shade, "Reduced wall shade").changed();
        }
        Attrs::Icon(i) => {
            ui.label("Shadow");
            ui.horizontal(|ui| {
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
fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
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
