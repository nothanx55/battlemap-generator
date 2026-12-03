//! The "Missing images" window: lists the terrains and icons a map uses that are not in the
//! library, and lets the user pick a replacement for each (or remove missing icons).

use bm_core::assets::AssetKind;
use bm_core::library::{asset_ref, AssetIndex};
use bm_core::map::Map;
use eframe::egui::{self, vec2, Align2, Color32, RichText};

pub struct MissingItem {
    pub kind: AssetKind,
    /// Index in the map's terrain or icon palette.
    pub slot: u16,
    pub name: String,
    pub folder: String,
    /// Squares and wall pieces (terrain) or placed icons using it.
    pub uses: usize,
}

#[derive(Default)]
pub struct Missing {
    pub open: bool,
    /// Look for missing images once the library has finished indexing.
    pending_check: bool,
    /// Waiting for the picker to choose a replacement for this palette entry.
    pub replacing: Option<(AssetKind, u16)>,
    /// Size multiplier for replacement icons (1 = same size number as before).
    size_factor: f32,
}

pub enum MissingAction {
    /// Kind, palette slot, name of the missing image.
    Replace(AssetKind, u16, String),
    RemoveIcons(u16),
    AddFolder,
}

impl Missing {
    pub fn check_after_open(&mut self) {
        self.pending_check = true;
        self.open = false;
        self.replacing = None;
    }

    /// Call every frame; opens the window when a freshly opened map has missing images.
    pub fn maybe_open(&mut self, map: Option<&Map>, index: &AssetIndex, library_ready: bool) {
        if !self.pending_check || !library_ready {
            return;
        }
        self.pending_check = false;
        if let Some(map) = map {
            self.open = !list(map, index).is_empty();
        }
    }

    pub fn size_factor(&self) -> f32 {
        if self.size_factor > 0.0 { self.size_factor } else { 1.0 }
    }

    pub fn ui(&mut self, ctx: &egui::Context, map: &Map, index: &AssetIndex, frame: egui::Frame) -> Option<MissingAction> {
        if !self.open || self.replacing.is_some() {
            return None;
        }
        let items = list(map, index);
        if items.is_empty() {
            self.open = false;
            return None;
        }
        if self.size_factor <= 0.0 {
            self.size_factor = 1.0;
        }
        let mut action = None;
        let mut open = true;
        egui::Window::new("Missing images")
            .frame(frame)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(640.0);
                ui.label(format!(
                    "This map uses {} image{} that {} not in your library. Choose a replacement for each, or leave them: \
                     they show as red outlines and the map keeps asking for them.",
                    items.len(),
                    if items.len() == 1 { "" } else { "s" },
                    if items.len() == 1 { "is" } else { "are" },
                ));
                if items.iter().any(|i| i.folder == bm_core::illf::BUILTIN_FOLDER) {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(
                            "Floorplan Generator's built-in floors are found automatically once its \"data\" folder is in your library.",
                        ).color(Color32::from_rgb(230, 200, 130)));
                        if ui.button("Add that folder…").clicked() {
                            action = Some(MissingAction::AddFolder);
                        }
                    });
                }
                if items.iter().any(|i| i.kind == AssetKind::Icon) {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Replacement icons keep each icon's size, times");
                        ui.add(egui::DragValue::new(&mut self.size_factor).range(0.05..=20.0).speed(0.01).max_decimals(2));
                    })
                    .response
                    .on_hover_text("1 = the same size number as before. Use another value if the new picture is bigger or smaller.");
                }
                ui.separator();
                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                    egui::Grid::new("missing_grid").num_columns(4).spacing(vec2(12.0, 6.0)).striped(true).show(ui, |ui| {
                        for it in &items {
                            ui.label(RichText::new(if it.kind == AssetKind::Terrain { "Terrain" } else { "Icon" }).color(crate::picker::BAR_TEXT));
                            ui.vertical(|ui| {
                                ui.set_max_width(330.0);
                                ui.add(egui::Label::new(&it.name).truncate());
                                if !it.folder.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(&it.folder).small().weak()).truncate());
                                }
                            });
                            let what = match it.kind {
                                AssetKind::Terrain => "places",
                                AssetKind::Icon => "placed",
                            };
                            ui.label(RichText::new(format!("{} {what}", it.uses)).small());
                            ui.horizontal(|ui| {
                                if ui.button("Replace…").clicked() {
                                    action = Some(MissingAction::Replace(it.kind, it.slot, it.name.clone()));
                                }
                                if it.kind == AssetKind::Icon && ui.button("Remove").on_hover_text("Delete these icons from the map").clicked() {
                                    action = Some(MissingAction::RemoveIcons(it.slot));
                                }
                            });
                            ui.end_row();
                        }
                    });
                });
                ui.separator();
                if ui.button("Leave them missing for now").clicked() {
                    self.open = false;
                }
                ui.label(RichText::new("You can reopen this list from the menu (Esc) or the status line.").small().weak());
            });
        if !open {
            self.open = false;
        }
        if let Some(MissingAction::Replace(k, s, _)) = &action {
            self.replacing = Some((*k, *s));
        }
        action
    }
}

/// Missing images that the map actually uses.
pub fn list(map: &Map, index: &AssetIndex) -> Vec<MissingItem> {
    let mut out = Vec::new();
    let split = |p: &str| -> (String, String) {
        let (folder, file) = p.rsplit_once('/').unwrap_or(("", p));
        let name = file.rsplit_once('.').map_or(file, |(s, _)| s);
        (name.to_string(), folder.to_string())
    };
    let mut terrain_uses = vec![0usize; map.terrain_palette.len()];
    let mut icon_uses = vec![0usize; map.icon_palette.len()];
    for p in &map.planes {
        for &t in p.floor.iter().chain(&p.walls_v).chain(&p.walls_h) {
            if let Some(n) = terrain_uses.get_mut(t as usize) {
                *n += 1;
            }
        }
        for ic in &p.icons {
            if let Some(n) = icon_uses.get_mut(ic.icon as usize) {
                *n += 1;
            }
        }
    }
    for (i, r) in map.terrain_palette.iter().enumerate() {
        if terrain_uses[i] > 0 && index.find(AssetKind::Terrain, r).is_none() {
            let (name, folder) = split(&r.path);
            out.push(MissingItem { kind: AssetKind::Terrain, slot: i as u16, name, folder, uses: terrain_uses[i] });
        }
    }
    for (i, r) in map.icon_palette.iter().enumerate() {
        if icon_uses[i] > 0 && index.find(AssetKind::Icon, r).is_none() {
            let (name, folder) = split(&r.path);
            out.push(MissingItem { kind: AssetKind::Icon, slot: i as u16, name, folder, uses: icon_uses[i] });
        }
    }
    out
}

/// Points a palette entry at another library image. Icons keep their size number, times `factor`.
pub fn replace(map: &mut Map, kind: AssetKind, slot: u16, asset: &bm_core::assets::Asset, factor: f32) {
    let r = asset_ref(asset);
    match kind {
        AssetKind::Terrain => {
            if let Some(e) = map.terrain_palette.get_mut(slot as usize) {
                *e = r;
            }
        }
        AssetKind::Icon => {
            if let Some(e) = map.icon_palette.get_mut(slot as usize) {
                *e = r;
            }
            for p in &mut map.planes {
                for ic in p.icons.iter_mut().filter(|ic| ic.icon == slot) {
                    ic.scale = (ic.scale * factor).clamp(0.01, 50.0);
                }
            }
        }
    }
}

pub fn remove_icons(map: &mut Map, slot: u16) {
    for p in &mut map.planes {
        p.icons.retain(|ic| ic.icon != slot);
    }
}

/// A good word to start searching for a replacement: the longest word of the name that is not a
/// number, code or size (e.g. "202624-VTDD Tapestry 4 3x1" -> "tapestry").
pub fn search_hint(name: &str) -> String {
    let base = name.split('[').next().unwrap_or(name);
    base.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().any(|c| c.is_alphabetic()) && !w.chars().any(|c| c.is_ascii_digit()))
        .filter(|w| !(w.len() <= 4 && w.chars().all(|c| c.is_uppercase())))
        .max_by_key(|w| w.len())
        .unwrap_or("")
        .to_lowercase()
}
