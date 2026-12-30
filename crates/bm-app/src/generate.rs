//! The scheme window: generate maps from a scheme, and edit the scheme's rooms.

use bm_core::map::Map;
use bm_core::scheme::{MarkerKind, Rarity, Room, Scheme};
use eframe::egui::{self, vec2, Align2, Color32, RichText};
use std::path::PathBuf;

pub struct GenerateDialog {
    pub scheme: Scheme,
    pub name: String,
    /// Where the scheme is saved (None for imported .doer files and new schemes).
    pub path: Option<PathBuf>,
    pub seed: u64,
    /// Room open on the map for editing.
    pub editing: Option<usize>,
    /// Changes not saved yet.
    pub dirty: bool,
    selected: usize,
    new_size: (u32, u32),
    confirm_close: bool,
}

pub enum SchemeAction {
    Generate(u64),
    Edit(usize),
    DoneEditing,
    /// Change the size of the room being edited.
    Resize,
    Save { save_as: bool },
    Close,
    CopyToLibrary(usize),
    /// Put this room straight onto the open map.
    Place(usize),
    OpenLibrary,
}

impl GenerateDialog {
    /// Adds a copy of a room (from the room library) at the end of the list.
    pub fn add_room(&mut self, room: Room) {
        self.scheme.rooms.push(room);
        self.selected = self.scheme.rooms.len() - 1;
        self.dirty = true;
    }

    pub fn new(scheme: Scheme, name: String, path: Option<PathBuf>) -> Self {
        Self { scheme, name, path, seed: random_seed(), editing: None, dirty: false, selected: 0, new_size: (12, 10), confirm_close: false }
    }

    pub fn ui(&mut self, ctx: &egui::Context, frame: egui::Frame) -> Option<SchemeAction> {
        let mut action = None;
        let mut open = true;
        let title = if self.dirty { format!("Scheme: {} *", self.name) } else { format!("Scheme: {}", self.name) };
        egui::Window::new(title)
            .id(egui::Id::unique("scheme_window"))
            .frame(frame)
            .collapsible(true)
            .resizable(false)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-12.0, -40.0))
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(360.0);
                if self.confirm_close {
                    ui.label(RichText::new("This scheme has changes that are not saved.").color(Color32::from_rgb(240, 180, 100)));
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked() {
                            action = Some(SchemeAction::Save { save_as: false });
                            self.confirm_close = false;
                        }
                        if ui.button("Close without saving").clicked() {
                            action = Some(SchemeAction::Close);
                        }
                        if ui.button("Cancel").clicked() {
                            self.confirm_close = false;
                        }
                    });
                    ui.separator();
                }
                self.generate_ui(ui, &mut action);
                ui.separator();
                self.rooms_ui(ui, &mut action);
            });
        if !open {
            if self.dirty {
                self.confirm_close = true;
            } else {
                action = Some(SchemeAction::Close);
            }
        }
        action
    }

    fn generate_ui(&mut self, ui: &mut egui::Ui, action: &mut Option<SchemeAction>) {
        let bases: Vec<String> = self
            .scheme
            .rooms
            .iter()
            .filter(|r| r.rarity == Rarity::Foundation)
            .map(|r| format!("{} ({} × {})", r.name, r.map.planes[0].width, r.map.planes[0].height))
            .collect();
        ui.label(format!("Foundation: {}", if bases.is_empty() { "none yet (needed to generate)".into() } else { bases.join(", ") }));
        ui.horizontal(|ui| {
            if ui.button("Generate a new map").on_hover_text("With a new random seed").clicked() {
                self.seed = random_seed();
                *action = Some(SchemeAction::Generate(self.seed));
            }
            ui.label("Seed");
            ui.add(egui::DragValue::new(&mut self.seed).speed(1.0)).on_hover_text("The same seed always makes the same map.");
            if ui.button("Again").on_hover_text("Generate with this seed").clicked() {
                *action = Some(SchemeAction::Generate(self.seed));
            }
        });
    }

    fn rooms_ui(&mut self, ui: &mut egui::Ui, action: &mut Option<SchemeAction>) {
        let n = self.scheme.rooms.len();
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Rooms ({n})")).color(crate::picker::BAR_TEXT)).on_hover_text(
                "A room's empty squares are not part of it. Mark its keys with the Room markers tool (K): \
                 the generator puts a room where one of its keys meets a Foundation key with the same number.",
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Save as…").clicked() {
                    *action = Some(SchemeAction::Save { save_as: true });
                }
                if ui.button("Save scheme").clicked() {
                    *action = Some(SchemeAction::Save { save_as: false });
                }
            });
        });
        egui::ScrollArea::vertical().max_height(130.0).auto_shrink([false, true]).show(ui, |ui| {
            for (i, r) in self.scheme.rooms.iter().enumerate() {
                let keys: Vec<String> = {
                    let mut k: Vec<u32> = r.markers.iter().filter(|m| m.kind != MarkerKind::Blocked).map(|m| m.number).collect();
                    k.sort_unstable();
                    k.dedup();
                    k.iter().map(|n| n.to_string()).collect()
                };
                let mut text = format!("{}   {}", r.name, r.rarity.name());
                if r.unique {
                    text += " · unique";
                }
                if !keys.is_empty() {
                    text += &format!(" · keys {}", keys.join(","));
                }
                if self.editing == Some(i) {
                    text += "   (editing)";
                }
                let resp = ui.selectable_label(self.selected == i, text);
                if resp.clicked() {
                    self.selected = i;
                }
                if resp.double_clicked() {
                    *action = Some(SchemeAction::Edit(i));
                }
            }
        });
        if let Some(i) = self.editing {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Editing \"{}\" on the map.", self.scheme.rooms.get(i).map_or("", |r| &r.name))).small());
                if ui.button("Done").on_hover_text("Keep the changes in the scheme and close the room").clicked() {
                    *action = Some(SchemeAction::DoneEditing);
                }
                if ui.button("Resize…").on_hover_text("Add or take away rows and columns of squares on any side of the room").clicked() {
                    *action = Some(SchemeAction::Resize);
                }
            });
        }
        self.selected = self.selected.min(n.saturating_sub(1));
        if let Some(r) = self.scheme.rooms.get_mut(self.selected) {
            let before = (r.name.clone(), r.rarity, r.unique, r.rotate);
            egui::Grid::new("room_props").num_columns(2).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut r.name);
                ui.end_row();
                ui.label("Kind");
                ui.horizontal(|ui| {
                    for k in Rarity::ALL {
                        ui.selectable_value(&mut r.rarity, k, k.name());
                    }
                });
                ui.end_row();
            });
            if r.rarity != Rarity::Foundation {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut r.unique, "Unique").on_hover_text("At most one on each map");
                    ui.checkbox(&mut r.rotate, "May be turned").on_hover_text("The generator may turn it by 90, 180 or 270 degrees");
                });
            }
            if before != (r.name.clone(), r.rarity, r.unique, r.rotate) {
                self.dirty = true;
            }
        }
        let sel = self.selected;
        ui.horizontal(|ui| {
            if ui.add_enabled(n > 0, egui::Button::new("Edit on the map")).clicked() {
                *action = Some(SchemeAction::Edit(sel));
            }
            if ui.add_enabled(n > 0, egui::Button::new("Duplicate")).clicked() {
                let mut r = self.scheme.rooms[sel].clone();
                r.name += " (copy)";
                self.scheme.rooms.insert(sel + 1, r);
                self.shift_editing(sel + 1, 1);
                self.selected = sel + 1;
                self.dirty = true;
            }
            if ui.add_enabled(n > 0 && self.editing != Some(sel), egui::Button::new("Delete")).clicked() {
                self.scheme.rooms.remove(sel);
                self.shift_editing(sel + 1, -1);
                self.dirty = true;
            }
            if ui.add_enabled(sel > 0, egui::Button::new("Up")).on_hover_text("Move this room up the list").clicked() {
                self.swap(sel, sel - 1);
            }
            if ui.add_enabled(sel + 1 < n, egui::Button::new("Down")).on_hover_text("Move this room down the list").clicked() {
                self.swap(sel, sel + 1);
            }
        });
        if ui
            .add_enabled(n > 0 && self.editing != Some(sel), egui::Button::new("Put on the map…"))
            .on_hover_text("The room follows the mouse; X turns it, M mirrors it, a click puts it down (icons by their chances)")
            .clicked()
        {
            *action = Some(SchemeAction::Place(sel));
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(n > 0, egui::Button::new("Copy to My rooms")).on_hover_text("Keep a copy of your own, outside this scheme").clicked() {
                *action = Some(SchemeAction::CopyToLibrary(sel));
            }
            if ui.button("Rooms from other schemes…").on_hover_text("Browse every room of every scheme, to add to this one").clicked() {
                *action = Some(SchemeAction::OpenLibrary);
            }
        });
        ui.horizontal(|ui| {
            if ui.button("New room").clicked() {
                let (w, h) = self.new_size;
                let mut map = Map::new(w, h, None);
                map.planes[0].name = "Room".into();
                let rarity = if self.scheme.rooms.iter().any(|r| r.rarity == Rarity::Foundation) { Rarity::Common } else { Rarity::Foundation };
                let name = format!("Room {}", n + 1);
                self.scheme.rooms.push(Room { name, rarity, unique: false, rotate: true, map, markers: Vec::new() });
                self.selected = n;
                self.dirty = true;
                *action = Some(SchemeAction::Edit(n));
            }
            ui.label("size");
            ui.add(egui::DragValue::new(&mut self.new_size.0).range(1..=500));
            ui.label("×");
            ui.add(egui::DragValue::new(&mut self.new_size.1).range(1..=500));
        });
    }

    fn swap(&mut self, a: usize, b: usize) {
        self.scheme.rooms.swap(a, b);
        self.editing = self.editing.map(|e| if e == a { b } else if e == b { a } else { e });
        self.selected = b;
        self.dirty = true;
    }

    /// Keeps `editing` pointing at the same room after rooms from `from` on moved by `by`.
    fn shift_editing(&mut self, from: usize, by: i64) {
        if let Some(e) = self.editing {
            if e >= from {
                self.editing = Some((e as i64 + by) as usize);
            }
        }
    }
}

fn random_seed() -> u64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
    (t ^ (t >> 29)) % 1_000_000
}
