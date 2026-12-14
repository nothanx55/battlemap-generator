//! The room browser: every room of every scheme file it can find (Floorplan Generator's .doer
//! files and our .bmscheme files), shown like the terrain and icon pickers: pick a scheme on the
//! left, a room in the middle, see it on the right, then add it to the open scheme or put it on
//! the map. "My rooms" holds rooms kept on their own (one .bmroom file each), such as rooms made
//! from an area of a map.

use bm_core::scheme::{MarkerKind, Rarity, Room};
use eframe::egui::{self, vec2, Align2, Color32, Rect, RichText, Stroke};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct Entry {
    pub path: PathBuf,
    pub room: Room,
}

/// A scheme file found in one of the scheme folders; its rooms are read when first needed.
struct SchemeFile {
    path: PathBuf,
    name: String,
    rooms: Option<Result<(Vec<Room>, BTreeMap<u32, String>), String>>,
}

impl SchemeFile {
    fn load(&mut self) {
        if self.rooms.is_none() {
            self.rooms = Some(read_scheme_full(&self.path));
        }
    }

    fn rooms(&self) -> &[Room] {
        match &self.rooms {
            Some(Ok((r, _))) => r,
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Source {
    /// Every scheme found, and My rooms.
    All,
    Mine,
    Scheme(usize),
}

/// A room in the list: from My rooms (index into `entries`) or a scheme (scheme, room).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pick {
    Mine(usize),
    Scheme(usize, usize),
}

pub struct RoomLibrary {
    pub open: bool,
    pub dir: PathBuf,
    entries: Vec<Entry>,
    loaded: bool,
    schemes: Vec<SchemeFile>,
    /// The folders last searched for schemes (searched again when they change).
    scanned: Option<Vec<PathBuf>>,
    source: Source,
    selected: Option<Pick>,
    filter: String,
    note: Option<String>,
    /// The preview shows another room than last frame.
    shown: Option<Pick>,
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
    /// Look for schemes in this folder too.
    AddFolder(PathBuf),
    /// Open this scheme file (to generate from it or edit it).
    OpenScheme(PathBuf),
}

impl RoomLibrary {
    pub fn entries_mut(&mut self) -> &mut Vec<Entry> {
        &mut self.entries
    }

    pub fn new(dir: PathBuf) -> Self {
        Self {
            open: false,
            dir,
            entries: Vec::new(),
            loaded: false,
            schemes: Vec::new(),
            scanned: None,
            source: Source::All,
            selected: None,
            filter: String::new(),
            note: None,
            shown: None,
        }
    }

    /// Reads the room files and scheme folders again (after a change on disk).
    pub fn reload(&mut self) {
        self.loaded = false;
        self.scanned = None;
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
        if matches!(self.selected, Some(Pick::Mine(i)) if i >= self.entries.len()) {
            self.selected = None;
        }
    }

    /// Finds the scheme files in `folders` (and the folders just inside them).
    fn scan(&mut self, folders: &[PathBuf]) {
        let mut found: Vec<PathBuf> = Vec::new();
        let look = |dir: &Path, found: &mut Vec<PathBuf>| {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                let p = e.path();
                let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                if (ext == "doer" || ext == "bmscheme") && p.is_file() {
                    found.push(p);
                }
            }
        };
        for f in folders {
            look(f, &mut found);
            if let Ok(rd) = std::fs::read_dir(f) {
                for e in rd.flatten() {
                    // Floorplan Generator keeps discarded schemes in its "trash" folder.
                    let trash = e.file_name().to_string_lossy().eq_ignore_ascii_case("trash");
                    if e.file_type().is_ok_and(|t| t.is_dir()) && !trash {
                        look(&e.path(), &mut found);
                    }
                }
            }
        }
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let mut seen = std::collections::HashSet::new();
        found.retain(|p| seen.insert(canon(p)));
        let old = std::mem::take(&mut self.schemes);
        let selected_path = match self.source {
            Source::Scheme(i) => old.get(i).map(|s| s.path.clone()),
            _ => None,
        };
        self.schemes = found
            .into_iter()
            .map(|path| {
                let name = path.file_stem().map_or(String::new(), |s| s.to_string_lossy().replace('_', " "));
                // Keep rooms already read.
                let rooms = old.iter().find(|s| s.path == path).and_then(|s| s.rooms.clone());
                SchemeFile { path, name, rooms }
            })
            .collect();
        self.schemes.sort_by(|a, b| natural_key(&a.name).cmp(&natural_key(&b.name)));
        // Same name twice (copies in two folders, or a .doer and a .bmscheme): tell them apart.
        let names: Vec<String> = self.schemes.iter().map(|s| s.name.to_lowercase()).collect();
        for (i, s) in self.schemes.iter_mut().enumerate() {
            if names.iter().filter(|n| **n == names[i]).count() > 1 {
                let ext = s.path.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
                let folder = s.path.parent().and_then(|p| p.file_name()).map_or(String::new(), |f| f.to_string_lossy().into_owned());
                s.name = format!("{} · {folder} .{ext}", s.name);
            }
        }
        if let Source::Scheme(_) = self.source {
            self.source = selected_path.and_then(|p| self.schemes.iter().position(|s| s.path == p)).map_or(Source::All, Source::Scheme);
            self.selected = None;
        }
        self.scanned = Some(folders.to_vec());
    }

    /// Saves a room into My rooms as a new file. Returns its path.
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

    fn room(&self, p: Pick) -> Option<&Room> {
        match p {
            Pick::Mine(i) => self.entries.get(i).map(|e| &e.room),
            Pick::Scheme(s, r) => self.schemes.get(s).and_then(|s| s.rooms().get(r)),
        }
    }

    /// The rooms listed for the chosen source and filter.
    fn listing(&self) -> Vec<Pick> {
        let filter = self.filter.trim().to_lowercase();
        let keep = |r: &Room| filter.is_empty() || r.name.to_lowercase().contains(&filter);
        let mut out = Vec::new();
        let mine = |out: &mut Vec<Pick>| out.extend(self.entries.iter().enumerate().filter(|(_, e)| keep(&e.room)).map(|(i, _)| Pick::Mine(i)));
        let scheme = |out: &mut Vec<Pick>, s: usize| out.extend(self.schemes[s].rooms().iter().enumerate().filter(|(_, r)| keep(r)).map(|(i, _)| Pick::Scheme(s, i)));
        match self.source {
            Source::Mine => mine(&mut out),
            Source::Scheme(s) if s < self.schemes.len() => scheme(&mut out, s),
            Source::Scheme(_) => {}
            Source::All => {
                mine(&mut out);
                for s in 0..self.schemes.len() {
                    scheme(&mut out, s);
                }
            }
        }
        out
    }

    /// The browser window. `folders` are searched for scheme files; `preview` draws a room into
    /// a rectangle (its last argument is true when the room shown changed).
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ctx: &egui::Context,
        frame: egui::Frame,
        scheme_open: bool,
        editing: Option<&Path>,
        folders: &[PathBuf],
        preview: &mut dyn FnMut(&egui::Painter, Rect, &Room, bool),
    ) -> Option<RoomAction> {
        if !self.open {
            return None;
        }
        if !self.loaded {
            self.load();
        }
        if self.scanned.as_deref() != Some(folders) {
            self.scan(folders);
        }
        // Read the rooms of what is shown.
        match self.source {
            Source::All => self.schemes.iter_mut().for_each(SchemeFile::load),
            Source::Scheme(i) => {
                if let Some(s) = self.schemes.get_mut(i) {
                    s.load();
                }
            }
            Source::Mine => {}
        }
        let mut action = None;
        let mut open = true;
        egui::Window::new("Rooms")
            .frame(frame)
            .collapsible(true)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(900.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Every room of every scheme found, to add to the open scheme or put on the map.").small());
                });
                ui.horizontal_top(|ui| {
                    self.sources_ui(ui, &mut action, folders);
                    ui.separator();
                    self.list_ui(ui, editing, &mut action);
                    ui.separator();
                    self.details_ui(ui, scheme_open, editing, preview, &mut action);
                });
                if let Some(n) = &self.note {
                    ui.label(RichText::new(n).color(Color32::from_rgb(150, 210, 140)));
                }
            });
        if !open {
            self.open = false;
        }
        action
    }

    fn sources_ui(&mut self, ui: &mut egui::Ui, action: &mut Option<RoomAction>, folders: &[PathBuf]) {
        ui.vertical(|ui| {
            ui.set_width(200.0);
            ui.label(RichText::new("Schemes").color(crate::picker::BAR_TEXT));
            egui::ScrollArea::vertical().id_salt("room_sources").max_height(380.0).auto_shrink([false, false]).show(ui, |ui| {
                let total: usize = self.entries.len() + self.schemes.iter().map(|s| s.rooms().len()).sum::<usize>();
                if ui.selectable_label(self.source == Source::All, format!("All rooms ({total})")).clicked() {
                    self.source = Source::All;
                    self.selected = None;
                }
                if ui
                    .selectable_label(self.source == Source::Mine, format!("My rooms ({})", self.entries.len()))
                    .on_hover_text("Rooms kept on their own, e.g. made from an area of a map")
                    .clicked()
                {
                    self.source = Source::Mine;
                    self.selected = None;
                }
                ui.separator();
                if self.schemes.is_empty() {
                    ui.label(RichText::new("No scheme files found yet. Add the folder that holds them (Floorplan Generator keeps its .doer files in its data folder).").small().weak());
                }
                for (i, s) in self.schemes.iter().enumerate() {
                    let n = match &s.rooms {
                        Some(Ok((r, _))) => format!("  ({})", r.len()),
                        Some(Err(_)) => "  (unreadable)".into(),
                        None => String::new(),
                    };
                    let resp = ui.selectable_label(self.source == Source::Scheme(i), format!("{}{n}", s.name)).on_hover_text(s.path.display().to_string());
                    if resp.clicked() {
                        self.source = Source::Scheme(i);
                        self.selected = None;
                    }
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Add a folder…").on_hover_text("A folder with scheme files (.doer or .bmscheme) to look in").clicked() {
                    if let Some(p) = rfd::FileDialog::new().set_title("Folder with scheme files").pick_folder() {
                        *action = Some(RoomAction::AddFolder(p));
                    }
                }
                if ui.button("Look again").on_hover_text(format!("Searched folders:\n{}", folders.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join("\n"))).clicked() {
                    self.reload();
                    self.schemes.iter_mut().for_each(|s| s.rooms = None);
                }
            });
        });
    }

    fn list_ui(&mut self, ui: &mut egui::Ui, editing: Option<&Path>, action: &mut Option<RoomAction>) {
        ui.vertical(|ui| {
            ui.set_width(300.0);
            ui.horizontal(|ui| {
                ui.label("Find");
                ui.add(egui::TextEdit::singleline(&mut self.filter).desired_width(230.0).hint_text("room name"));
            });
            if let Source::Scheme(i) = self.source {
                if let Some(Some(Err(e))) = self.schemes.get(i).map(|s| &s.rooms) {
                    ui.label(RichText::new(format!("Could not read this scheme: {e}")).color(Color32::from_rgb(240, 130, 110)));
                }
            }
            let list = self.listing();
            let all = self.source == Source::All;
            egui::ScrollArea::vertical().id_salt("room_list").max_height(360.0).auto_shrink([false, false]).show(ui, |ui| {
                if list.is_empty() {
                    ui.label(RichText::new(if self.filter.trim().is_empty() { "No rooms here." } else { "No room by that name here." }).weak());
                }
                let mut last_group = None;
                for p in list {
                    // In "All rooms", a heading for each scheme.
                    if all {
                        let group = match p {
                            Pick::Mine(_) => usize::MAX,
                            Pick::Scheme(s, _) => s,
                        };
                        if last_group != Some(group) {
                            last_group = Some(group);
                            let title = if group == usize::MAX { "My rooms".to_string() } else { self.schemes[group].name.clone() };
                            ui.add_space(4.0);
                            ui.label(RichText::new(title).small().strong().color(crate::picker::BAR_TEXT));
                        }
                    }
                    let Some(r) = self.room(p) else { continue };
                    let plane = &r.map.planes[0];
                    let mut text = format!("{}   {} × {} · {}", r.name, plane.width, plane.height, r.rarity.name());
                    if let Pick::Mine(i) = p {
                        if editing == Some(self.entries[i].path.as_path()) {
                            text += "   (editing)";
                        }
                    }
                    let resp = ui.selectable_label(self.selected == Some(p), text);
                    if resp.clicked() {
                        self.selected = Some(p);
                    }
                    if resp.double_clicked() {
                        if let Pick::Mine(i) = p {
                            *action = Some(RoomAction::Edit(self.entries[i].path.clone()));
                        }
                    }
                }
            });
            if ui.button("New room").on_hover_text("A new empty room in My rooms, opened on the map").clicked() {
                *action = Some(RoomAction::New);
            }
        });
    }

    fn details_ui(&mut self, ui: &mut egui::Ui, scheme_open: bool, editing: Option<&Path>, preview: &mut dyn FnMut(&egui::Painter, Rect, &Room, bool), action: &mut Option<RoomAction>) {
        ui.vertical(|ui| {
            ui.set_width(360.0);
            let Some(p) = self.selected.filter(|&p| self.room(p).is_some()) else {
                ui.add_space(40.0);
                ui.label(RichText::new("Choose a room to see it here.").weak());
                return;
            };
            let changed = self.shown != Some(p);
            self.shown = Some(p);
            let (rect, _) = ui.allocate_exact_size(vec2(360.0, 250.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 4.0, Color32::from_gray(18));
            if let Some(r) = self.room(p) {
                preview(&ui.painter().with_clip_rect(rect), rect.shrink(4.0), r, changed);
            }
            ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.0, Color32::from_gray(70)), egui::StrokeKind::Inside);

            let key_names = match p {
                Pick::Scheme(s, _) => match &self.schemes[s].rooms {
                    Some(Ok((_, n))) => n.clone(),
                    _ => BTreeMap::new(),
                },
                Pick::Mine(_) => BTreeMap::new(),
            };
            let from = match p {
                Pick::Mine(_) => "My rooms".to_string(),
                Pick::Scheme(s, _) => self.schemes[s].name.clone(),
            };
            if let Some(r) = self.room(p) {
                ui.label(RichText::new(&r.name).heading());
                let plane = &r.map.planes[0];
                let mut info = format!("{} × {} squares · {} · from {from}", plane.width, plane.height, r.rarity.name());
                if r.unique && r.rarity != Rarity::Foundation {
                    info += " · unique";
                }
                ui.label(RichText::new(info).small());
                let mut keys: Vec<u32> = r.markers.iter().filter(|m| m.kind != MarkerKind::Blocked).map(|m| m.number).collect();
                keys.sort_unstable();
                keys.dedup();
                if !keys.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Keys").small());
                        for k in keys {
                            crate::keys::swatch(ui, k, false);
                            if let Some(n) = key_names.get(&k).filter(|n| !n.trim().is_empty()) {
                                ui.label(RichText::new(n).small());
                            }
                        }
                    });
                }
            }
            if let (Pick::Mine(i), Some(e)) = (p, match p { Pick::Mine(i) => self.entries.get_mut(i), _ => None }) {
                let _ = i;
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
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let room = self.room(p).cloned();
                let add = ui.add_enabled(scheme_open, egui::Button::new("Add to the open scheme"));
                let add = if scheme_open { add } else { add.on_disabled_hover_text("Open a scheme first (Menu > Generate from a scheme)") };
                if add.clicked() {
                    if let Some(r) = room.clone() {
                        self.note = Some(format!("Added \"{}\" to the scheme.", r.name));
                        *action = Some(RoomAction::AddToScheme(r));
                    }
                }
                if ui.button("Put on the map…").on_hover_text("The room follows the mouse; X turns it, M mirrors it, a click puts it down").clicked() {
                    *action = room.clone().map(RoomAction::Place);
                }
                match p {
                    Pick::Scheme(s, _) => {
                        if ui.button("Open this scheme").on_hover_text("To generate maps from it or edit its rooms").clicked() {
                            *action = Some(RoomAction::OpenScheme(self.schemes[s].path.clone()));
                        }
                        if ui.button("Copy to My rooms").on_hover_text("Keep a copy of your own, to change without touching the scheme").clicked() {
                            if let Some(r) = room {
                                match self.add(&r) {
                                    Ok(_) => self.note = Some(format!("Copied \"{}\" to My rooms.", r.name)),
                                    Err(e) => self.note = Some(format!("Could not copy: {e}")),
                                }
                            }
                        }
                    }
                    Pick::Mine(i) => {
                        let path = self.entries[i].path.clone();
                        let editing_this = editing == Some(path.as_path());
                        if editing_this {
                            if ui.button("Done").on_hover_text("Save the room and close it").clicked() {
                                *action = Some(RoomAction::Done);
                            }
                        } else if ui.button("Edit on the map").clicked() {
                            *action = Some(RoomAction::Edit(path.clone()));
                        }
                        if ui.add_enabled(!editing_this, egui::Button::new("Delete")).clicked() {
                            let e = self.entries.remove(i);
                            let _ = std::fs::remove_file(&e.path);
                            self.note = Some(format!("Deleted \"{}\".", e.room.name));
                            self.selected = None;
                        }
                    }
                }
            });
        });
    }
}

/// A scheme file's rooms and key names.
fn read_scheme_full(p: &Path) -> Result<(Vec<Room>, BTreeMap<u32, String>), String> {
    let b = std::fs::read(p).map_err(|e| e.to_string())?;
    let is_doer = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("doer"));
    let s = if is_doer { bm_core::scheme::import_doer(&b)? } else { bm_core::scheme::Scheme::from_json(&String::from_utf8_lossy(&b))? };
    Ok((s.rooms, s.key_names))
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
