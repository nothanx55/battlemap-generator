//! The room library: rooms kept on their own (one .bmroom file each), outside any scheme, so
//! they can be copied between schemes, edited, and collected from other schemes.

use bm_core::scheme::{MarkerKind, Rarity, Room};
use eframe::egui::{self, vec2, Align2, Color32, RichText};
use std::path::{Path, PathBuf};

pub struct Entry {
    pub path: PathBuf,
    pub room: Room,
}

/// Rooms of another scheme file, offered for copying into the library.
struct ImportList {
    name: String,
    rooms: Vec<Room>,
    checked: Vec<bool>,
}

pub struct RoomLibrary {
    pub open: bool,
    pub dir: PathBuf,
    entries: Vec<Entry>,
    loaded: bool,
    selected: Option<usize>,
    filter: String,
    importing: Option<ImportList>,
    note: Option<String>,
}

pub enum RoomAction {
    /// Put a copy of this room into the open scheme.
    AddToScheme(Room),
    /// Open this room file on the map for editing.
    Edit(PathBuf),
    /// Make a new room file and edit it.
    New,
    /// Save the room being edited and close it.
    Done,
    /// Put a copy of this room straight onto the open map.
    Place(Room),
}

impl RoomLibrary {
    pub fn entries_mut(&mut self) -> &mut Vec<Entry> {
        &mut self.entries
    }

    pub fn new(dir: PathBuf) -> Self {
        Self { open: false, dir, entries: Vec::new(), loaded: false, selected: None, filter: String::new(), importing: None, note: None }
    }

    /// Reads the room files again (after a change on disk).
    pub fn reload(&mut self) {
        self.loaded = false;
    }

    fn load(&mut self) {
        self.loaded = true;
        self.entries.clear();
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "bmroom") {
                    if let Ok(room) = read_room(&p) {
                        self.entries.push(Entry { path: p, room });
                    }
                }
            }
        }
        self.entries.sort_by(|a, b| natural_key(&a.room.name).cmp(&natural_key(&b.room.name)));
    }

    /// Saves a room into the library as a new file. Returns its path.
    pub fn add(&mut self, room: &Room) -> Result<PathBuf, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let base: String = room.name.chars().map(|c| if c.is_alphanumeric() || " -_()#".contains(c) { c } else { '_' }).collect();
        let base = if base.trim().is_empty() { "Room".to_string() } else { base.trim().to_string() };
        let mut path = self.dir.join(format!("{base}.bmroom"));
        let mut n = 2;
        while path.exists() {
            path = self.dir.join(format!("{base} ({n}).bmroom"));
            n += 1;
        }
        write_room(&path, room)?;
        self.loaded = false;
        Ok(path)
    }

    pub fn ui(&mut self, ctx: &egui::Context, frame: egui::Frame, scheme_open: bool, editing: Option<&Path>) -> Option<RoomAction> {
        if !self.open {
            return None;
        }
        if !self.loaded {
            self.load();
        }
        let mut action = None;
        let mut open = true;
        egui::Window::new("Room library")
            .frame(frame)
            .collapsible(true)
            .resizable(false)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -40.0))
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(420.0);
                if let Some(list) = &mut self.importing {
                    import_ui(ui, list, &mut self.note, &mut self.loaded, &self.dir);
                    if ui.button("Back to the library").clicked() {
                        self.importing = None;
                    }
                    return;
                }
                ui.label(RichText::new("Rooms kept outside any scheme. Copy them into any scheme, or collect them from other schemes.").small());
                ui.horizontal(|ui| {
                    ui.label("Find");
                    ui.text_edit_singleline(&mut self.filter);
                });
                let filter = self.filter.to_lowercase();
                let mut delete = None;
                egui::ScrollArea::vertical().max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
                    if self.entries.is_empty() {
                        ui.label(RichText::new("No rooms yet. Use \"Take rooms from a scheme file…\" or \"Copy to room library\" in a scheme.").weak());
                    }
                    for (i, e) in self.entries.iter().enumerate() {
                        if !filter.is_empty() && !e.room.name.to_lowercase().contains(&filter) {
                            continue;
                        }
                        let editing_this = editing == Some(e.path.as_path());
                        let text = format!("{}{}", summary(&e.room), if editing_this { "   (editing)" } else { "" });
                        let resp = ui.selectable_label(self.selected == Some(i), text);
                        if resp.clicked() {
                            self.selected = Some(i);
                        }
                        if resp.double_clicked() {
                            action = Some(RoomAction::Edit(e.path.clone()));
                        }
                    }
                });
                let sel = self.selected.filter(|&i| i < self.entries.len());
                if let Some(e) = sel.and_then(|i| self.entries.get_mut(i)) {
                    let r = &mut e.room;
                    let before = (r.name.clone(), r.rarity, r.unique, r.rotate);
                    egui::Grid::new("lib_room_props").num_columns(2).show(ui, |ui| {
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
                            ui.checkbox(&mut r.unique, "Unique");
                            ui.checkbox(&mut r.rotate, "May be turned");
                        });
                    }
                    if before != (r.name.clone(), r.rarity, r.unique, r.rotate) {
                        if let Err(err) = write_room(&e.path, r) {
                            self.note = Some(format!("Could not save: {err}"));
                        }
                    }
                }
                if let Some(p) = editing {
                    ui.horizontal(|ui| {
                        let name = self.entries.iter().find(|e| e.path == p).map_or("", |e| e.room.name.as_str());
                        ui.label(RichText::new(format!("Editing \"{name}\" on the map.")).small());
                        if ui.button("Done").on_hover_text("Save the room and close it").clicked() {
                            action = Some(RoomAction::Done);
                        }
                    });
                }
                ui.horizontal(|ui| {
                    let add = ui.add_enabled(sel.is_some() && scheme_open, egui::Button::new("Add to the open scheme"));
                    let add = if scheme_open { add } else { add.on_disabled_hover_text("Open a scheme first (Menu > Generate from a scheme)") };
                    if add.clicked() {
                        if let Some(i) = sel {
                            action = Some(RoomAction::AddToScheme(self.entries[i].room.clone()));
                            self.note = Some(format!("Added \"{}\" to the scheme.", self.entries[i].room.name));
                        }
                    }
                    if ui.add_enabled(sel.is_some(), egui::Button::new("Edit on the map")).clicked() {
                        action = sel.map(|i| RoomAction::Edit(self.entries[i].path.clone()));
                    }
                    if ui.add_enabled(sel.is_some(), egui::Button::new("Put on the map…")).on_hover_text("The room follows the mouse; X turns it, M mirrors it, a click puts it down").clicked() {
                        action = sel.map(|i| RoomAction::Place(self.entries[i].room.clone()));
                    }
                    let can_delete = sel.is_some_and(|i| editing != Some(self.entries[i].path.as_path()));
                    if ui.add_enabled(can_delete, egui::Button::new("Delete")).clicked() {
                        delete = sel;
                    }
                });
                ui.horizontal(|ui| {
                    if ui.button("New room").clicked() {
                        action = Some(RoomAction::New);
                    }
                    if ui.button("Take rooms from a scheme file…").clicked() {
                        if let Some(p) = rfd::FileDialog::new().add_filter("Scheme", &["bmscheme", "doer"]).set_title("Take rooms from a scheme").pick_file() {
                            match read_scheme(&p) {
                                Ok(rooms) => {
                                    let name = p.file_stem().map_or(String::new(), |s| s.to_string_lossy().replace('_', " "));
                                    let checked = vec![false; rooms.len()];
                                    self.importing = Some(ImportList { name, rooms, checked });
                                }
                                Err(e) => self.note = Some(format!("Could not read {}: {e}", p.display())),
                            }
                        }
                    }
                });
                if let Some(i) = delete {
                    let e = self.entries.remove(i);
                    let _ = std::fs::remove_file(&e.path);
                    self.note = Some(format!("Deleted \"{}\".", e.room.name));
                    self.selected = None;
                }
                if let Some(n) = &self.note {
                    ui.label(RichText::new(n).color(Color32::from_rgb(150, 210, 140)));
                }
                ui.label(RichText::new(format!("Folder: {}", self.dir.display())).small().weak());
            });
        if !open {
            self.open = false;
            self.importing = None;
        }
        action
    }
}

fn import_ui(ui: &mut egui::Ui, list: &mut ImportList, note: &mut Option<String>, loaded: &mut bool, dir: &Path) {
    ui.label(RichText::new(format!("Rooms in {}: tick the ones to copy into the library.", list.name)).color(crate::picker::BAR_TEXT));
    ui.horizontal(|ui| {
        if ui.button("All").clicked() {
            list.checked.iter_mut().for_each(|c| *c = true);
        }
        if ui.button("None").clicked() {
            list.checked.iter_mut().for_each(|c| *c = false);
        }
    });
    egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
        for (r, c) in list.rooms.iter().zip(list.checked.iter_mut()) {
            ui.checkbox(c, summary(r));
        }
    });
    let n = list.checked.iter().filter(|&&c| c).count();
    if ui.add_enabled(n > 0, egui::Button::new(format!("Copy {n} room{} into the library", if n == 1 { "" } else { "s" }))).clicked() {
        let mut lib = RoomLibrary::new(dir.to_path_buf());
        let mut done = 0;
        let mut err = None;
        for (r, _) in list.rooms.iter().zip(&list.checked).filter(|(_, c)| **c) {
            match lib.add(r) {
                Ok(_) => done += 1,
                Err(e) => err = Some(e),
            }
        }
        *note = Some(match err {
            Some(e) => format!("Copied {done}; a problem: {e}"),
            None => format!("Copied {done} room{} into the library.", if done == 1 { "" } else { "s" }),
        });
        *loaded = false;
        list.checked.iter_mut().for_each(|c| *c = false);
    }
    if let Some(n) = note {
        ui.label(RichText::new(n.as_str()).color(Color32::from_rgb(150, 210, 140)));
    }
}

/// One line describing a room: name, size, kind, keys.
pub fn summary(r: &Room) -> String {
    let p = &r.map.planes[0];
    let mut keys: Vec<u32> = r.markers.iter().filter(|m| m.kind != MarkerKind::Blocked).map(|m| m.number).collect();
    keys.sort_unstable();
    keys.dedup();
    let mut s = format!("{}   {} × {} · {}", r.name, p.width, p.height, r.rarity.name());
    if r.unique && r.rarity != Rarity::Foundation {
        s += " · unique";
    }
    if !keys.is_empty() {
        s += &format!(" · keys {}", keys.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(","));
    }
    s
}

pub fn read_scheme(p: &Path) -> Result<Vec<Room>, String> {
    let b = std::fs::read(p).map_err(|e| e.to_string())?;
    let is_doer = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("doer"));
    let s = if is_doer { bm_core::scheme::import_doer(&b)? } else { bm_core::scheme::Scheme::from_json(&String::from_utf8_lossy(&b))? };
    Ok(s.rooms)
}

pub fn read_room(p: &Path) -> Result<Room, String> {
    let t = std::fs::read_to_string(p).map_err(|e| e.to_string())?;
    let mut r: Room = serde_json::from_str(&t).map_err(|e| e.to_string())?;
    let notes = r.map.repair();
    if !notes.is_empty() {
        crate::log(&format!("Repaired room {}: {notes:?}", p.display()));
    }
    Ok(r)
}

pub fn write_room(p: &Path, r: &Room) -> Result<(), String> {
    let t = serde_json::to_string(r).map_err(|e| e.to_string())?;
    bm_core::safety::write_verified(p, t.as_bytes(), |b| serde_json::from_slice::<Room>(b).map(|_| ()).map_err(|e| e.to_string()))
}

/// Sort key that puts "Room 2" before "Room 10".
fn natural_key(s: &str) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut num = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
        } else {
            if !num.is_empty() {
                out.push((std::mem::take(&mut text), num.parse().unwrap_or(0)));
                num.clear();
            }
            text.extend(c.to_lowercase());
        }
    }
    out.push((text, num.parse().unwrap_or(0)));
    out
}
