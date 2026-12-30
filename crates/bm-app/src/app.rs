//! Main window.

use crate::generate::SchemeAction;
use crate::canvas::{Canvas, Env, Tool, BRUSH_SIZES};
use crate::picker::{Picker, PickerEvent, BAR_TEXT, EDGE};
use crate::textures::TextureCache;
use crate::thumbs::Thumbs;
use bm_core::assets::{Asset, Attrs};
use bm_core::library::{asset_ref, scan, AssetIndex, LibraryRoot, RootKind, ScanEvent};
use bm_core::map::{History, Map, Plane, NONE};
use bm_core::thumbs::ThumbService;
use crossbeam_channel::Receiver;
use eframe::egui::{self, vec2, Align2, Color32, Id, Key, KeyboardShortcut, Modifiers, Order, Stroke};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// How sharp textures look while editing. Exports always use the full-size files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    /// Small textures: fastest, least memory. For very weak graphics.
    Low,
    #[default]
    Balanced,
    /// Full-size textures: sharpest when zoomed in, uses the most memory.
    High,
}

impl Quality {
    fn max_side(self) -> u32 {
        match self {
            Quality::Low => 256,
            Quality::Balanced => 2048,
            Quality::High => 16384,
        }
    }
}

/// Settings saved between runs.
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub roots: Vec<LibraryRoot>,
    /// Thumbnails kept on the graphics card at once (each about 36 KB).
    pub thumb_budget: usize,
    /// Attribute edits, keyed by library path + relative path.
    pub overrides: BTreeMap<String, Attrs>,
    pub quality: Quality,
    /// Graphics memory for map textures, in megabytes (split between terrain and icons).
    pub texture_budget_mb: usize,
    pub recent: Vec<PathBuf>,
    /// Last size each icon was placed at, keyed like `overrides`.
    pub icon_sizes: BTreeMap<String, f32>,
    /// The user's order of library folders (see `Picker::order`).
    pub folder_order: BTreeMap<String, Vec<String>>,
    /// Folders the room browser looks in for scheme files (besides those found on its own).
    pub scheme_folders: Vec<PathBuf>,
    pub show_grid: bool,
    pub grid: crate::canvas::GridStyle,
    /// Copy open work with unsaved changes into the backups folder every few minutes.
    pub autosave: bool,
    pub autosave_minutes: u32,
    /// How many copies of each kind to keep per map or scheme.
    pub backups_keep: usize,
    /// Saved random mixes of terrains: name -> the terrains (keyed like `overrides`).
    pub mixes: BTreeMap<String, Vec<String>>,
    /// Saved icon presets: each placement puts a random one of them in hand.
    pub icon_presets: BTreeMap<String, IconPreset>,
    /// Clicking picks icons only where their pictures are drawn.
    pub pick_by_pixels: bool,
    /// Parts of icons past the map's edge are not drawn.
    pub clip_icons: bool,
    /// What one square measures (amount, unit), for measuring icons.
    pub unit: (f32, String),
    /// Show icon measurements on the map.
    pub measure: bool,
}

/// Icons to pick from at random, and other presets (a master preset): each entry (an icon,
/// or a whole preset) is equally likely.
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(default)]
pub struct IconPreset {
    /// Keyed like `Settings::overrides`.
    pub icons: Vec<String>,
    pub presets: Vec<String>,
    /// Each icon taken from the preset is sized at random between these (percent of its usual
    /// size). 100 and 100: no change.
    #[serde(default = "hundred")]
    pub size_min: f32,
    #[serde(default = "hundred")]
    pub size_max: f32,
}

fn hundred() -> f32 {
    100.0
}

impl IconPreset {
    fn new(icons: Vec<String>, presets: Vec<String>) -> Self {
        Self { icons, presets, size_min: 100.0, size_max: 100.0 }
    }

    fn varies(&self) -> bool {
        (self.size_min - 100.0).abs() > 0.01 || (self.size_max - 100.0).abs() > 0.01
    }
}

impl Settings {
    fn file() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "", "BattlemapGenerator").map(|d| d.config_dir().join("settings.json"))
    }

    /// Loads the settings. A damaged settings file is set aside (never overwritten) and the
    /// defaults are used; the message says where the old file went.
    pub fn load() -> (Self, Option<String>) {
        let Some(f) = Self::file() else { return (Self::default(), None) };
        let Ok(text) = std::fs::read_to_string(&f) else { return (Self::default(), None) };
        match serde_json::from_str(&text) {
            Ok(s) => (s, None),
            Err(e) => {
                let aside = f.with_file_name(format!("settings (damaged {}).json", bm_core::safety::stamp(std::time::SystemTime::now())));
                let _ = std::fs::copy(&f, &aside);
                crate::log(&format!("Settings file unreadable ({e}); kept as {}", aside.display()));
                (
                    Self::default(),
                    Some(format!(
                        "The settings file could not be read, so the default settings are used.\n\nThe old file was kept as:\n{}",
                        aside.display()
                    )),
                )
            }
        }
    }

    /// Saves immediately, writing to a temporary file first so a crash never leaves a broken file.
    pub fn save(&self) {
        let Some(f) = Self::file() else { return };
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = bm_core::safety::write_verified(&f, text.as_bytes(), |b| {
                serde_json::from_slice::<Settings>(b).map(|_| ()).map_err(|e| e.to_string())
            });
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            thumb_budget: 1500,
            overrides: BTreeMap::new(),
            quality: Quality::Balanced,
            texture_budget_mb: 768,
            recent: Vec::new(),
            icon_sizes: BTreeMap::new(),
            folder_order: BTreeMap::new(),
            scheme_folders: Vec::new(),
            show_grid: true,
            pick_by_pixels: true,
            clip_icons: true,
            unit: (1.0, "m".to_string()),
            measure: false,
            grid: Default::default(),
            autosave: true,
            autosave_minutes: 3,
            backups_keep: 10,
            mixes: BTreeMap::new(),
            icon_presets: BTreeMap::new(),
        }
    }
}


/// The open map.
struct Doc {
    map: Map,
    path: Option<PathBuf>,
    dirty: bool,
    history: History,
    /// Name of the Floorplan Generator map this was imported from (for the first save).
    imported_from: Option<String>,
    /// Made by the generator and not changed since (a new one may replace it without asking).
    generated: bool,
    /// The scheme room shown for editing (index in the open scheme).
    room: Option<usize>,
    /// The room-library file shown for editing.
    library_room: Option<PathBuf>,
    /// Size changes that undo / redo can take back, with the room's keys before and after
    /// (the keys are not part of the map's own undo steps).
    resizes: Vec<Resized>,
    unresized: Vec<Resized>,
}

/// One change of the map's size: its size before and after, and the room's keys then.
struct Resized {
    before: ((u32, u32), Vec<bm_core::scheme::Marker>),
    after: ((u32, u32), Vec<bm_core::scheme::Marker>),
}

/// The "Resize" window: the new size, and which side stays put (0, 1, 2: left / middle /
/// right, top / middle / bottom).
struct ResizeDialog {
    width: u32,
    height: u32,
    anchor: (u8, u8),
    fill: bool,
}

/// Something waiting for "discard unsaved changes?".
#[derive(Clone)]
enum Pending {
    New,
    Open(Option<PathBuf>),
    Generate(u64),
    EditRoom(usize),
    Quit,
}

struct NewMapDialog {
    width: u32,
    height: u32,
}

pub struct BattlemapApp {
    settings: Settings,
    assets: Vec<Asset>,
    index: AssetIndex,
    scan_rx: Option<Receiver<ScanEvent>>,
    thumbs: Thumbs,
    picker: Picker,
    terrain_tex: TextureCache,
    icon_tex: TextureCache,
    canvas: Canvas,
    doc: Option<Doc>,
    active_terrain: Option<u32>,
    active_icon: Option<u32>,
    /// Terrains painted mixed at random (two or more; empty: none), and the name typed to
    /// save them as a preset.
    terrain_mix: Vec<u32>,
    mix_name: String,
    /// Icons gathered with Ctrl+click for a preset; the preset in use (a random icon of it in
    /// hand after every placement); presets ticked to combine into a master preset; the name
    /// typed for a new one.
    icon_group: Vec<u32>,
    icon_preset: Option<String>,
    preset_ticks: std::collections::BTreeSet<String>,
    preset_name: String,
    /// Library numbers by their settings key, for presets (made again when the library changes).
    key_index: Option<(usize, std::collections::HashMap<String, u32>)>,
    dice: u64,
    new_dialog: Option<NewMapDialog>,
    confirm: Option<Pending>,
    quit_confirmed: bool,
    message: Option<String>,
    hover: Option<(i32, i32, i8)>,
    title: String,
    menu_open: bool,
    help_open: bool,
    /// The reference maps and pictures window.
    refs_open: bool,
    hide_ui: bool,
    renaming_plane: Option<String>,
    missing: crate::missing::Missing,
    /// A map being packed with its pictures (on another thread): how it went.
    packing: Option<std::sync::mpsc::Receiver<Result<(usize, PathBuf), String>>>,
    export_opts: crate::export::ExportOptions,
    export_job: Option<crate::export::ExportJob>,
    /// Frames left in which the letter of the key that opened a picker is dropped.
    eat_key_text: u8,
    resize_dialog: Option<ResizeDialog>,
    generator: Option<crate::generate::GenerateDialog>,
    room_lib: crate::rooms::RoomLibrary,
    /// Autosave, backups and crash recovery.
    keep: crate::safekeeping::Safekeeping,
    backups_open: bool,
    /// Draws the room shown in the room browser.
    room_preview: crate::canvas::MapLayer,
    /// An informational message (not a problem).
    notice: Option<String>,
}

/// The see-through panel style used for everything that floats over the map.
fn glass() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(10, 10, 12, 175))
        .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(160, 140, 100, 60)))
        .corner_radius(6)
        .inner_margin(8)
}

/// Framed window style for menus and dialogs.
fn framed() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(14, 14, 16, 238))
        .stroke(Stroke::new(2.0, EDGE))
        .corner_radius(6)
        .inner_margin(12)
}

fn apply_style(ctx: &egui::Context) {
    // Always dark, whatever Windows' light/dark setting is.
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut v = egui::Visuals::dark();
    // Readable text on the see-through panels.
    v.override_text_color = None;
    v.weak_text_color = Some(Color32::from_gray(165));
    v.widgets.noninteractive.fg_stroke.color = Color32::from_gray(215);
    v.widgets.inactive.fg_stroke.color = Color32::from_gray(225);
    v.widgets.hovered.fg_stroke.color = Color32::WHITE;
    v.widgets.active.fg_stroke.color = Color32::WHITE;
    v.selection.stroke.color = Color32::WHITE;
    v.window_fill = Color32::from_rgba_unmultiplied(14, 14, 16, 238);
    v.window_stroke = Stroke::new(2.0, EDGE);
    v.panel_fill = Color32::from_rgb(14, 14, 16);
    v.selection.bg_fill = Color32::from_rgb(78, 72, 140);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgba_unmultiplied(44, 44, 48, 200);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgba_unmultiplied(70, 66, 60, 220);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(78, 72, 140);
    ctx.set_visuals(v);
    ctx.all_styles_mut(|st| {
        if let Some(f) = st.text_styles.get_mut(&egui::TextStyle::Small) {
            f.size = 11.5;
        }
    });
}

fn override_key(roots: &[LibraryRoot], a: &Asset) -> String {
    format!("{}|{}", roots[a.root].path.display(), a.rel_path)
}

impl BattlemapApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // Ctrl+Plus / Ctrl+Minus change elevation instead of zooming the interface.
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        apply_style(&cc.egui_ctx);
        let (mut settings, settings_problem) = Settings::load();
        let mut open = None;
        // Folders given on the command line are added to the library; a map file is opened.
        for arg in std::env::args_os().skip(1) {
            let path = PathBuf::from(arg);
            if path.is_dir() {
                if !settings.roots.iter().any(|r| r.path == path) {
                    settings.roots.push(LibraryRoot { path, kind: RootKind::Auto });
                }
            } else if path.is_file() {
                open = Some(path);
            }
        }
        let dirs = directories::ProjectDirs::from("", "", "BattlemapGenerator");
        let cache = dirs.map(|d| d.cache_dir().join("thumbs")).unwrap_or_else(|| std::env::temp_dir().join("BattlemapGenerator/thumbs"));
        let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
        let workers = cores.saturating_sub(1).clamp(1, 4);
        let thumbs = Thumbs::new(ThumbService::start(cache, workers), settings.thumb_budget);
        let budget = settings.texture_budget_mb * 1024 * 1024;
        let side = settings.quality.max_side();
        let mut terrain_tex = TextureCache::new("terrain", 2, budget / 2, side);
        terrain_tex.repeat = true;
        terrain_tex.levels = true;
        let mut icon_tex = TextureCache::new("icon", workers.min(3), budget / 2, side);
        icon_tex.shadow = true;
        settings.save();
        let mut app = Self {
            settings,
            assets: Vec::new(),
            index: AssetIndex::default(),
            scan_rx: None,
            thumbs,
            picker: Picker::default(),
            terrain_tex,
            icon_tex,
            canvas: Canvas::default(),
            doc: None,
            active_terrain: None,
            active_icon: None,
            terrain_mix: Vec::new(),
            mix_name: String::new(),
            icon_group: Vec::new(),
            icon_preset: None,
            preset_ticks: Default::default(),
            preset_name: String::new(),
            key_index: None,
            dice: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0x2545_f491, |d| d.as_nanos() as u64) | 1,
            new_dialog: None,
            confirm: None,
            quit_confirmed: false,
            message: None,
            hover: None,
            title: String::new(),
            menu_open: false,
            help_open: false,
            refs_open: false,
            hide_ui: false,
            renaming_plane: None,
            missing: Default::default(),
            packing: None,
            export_opts: Default::default(),
            export_job: None,
            eat_key_text: 0,
            resize_dialog: None,
            generator: None,
            room_lib: crate::rooms::RoomLibrary::new(
                directories::ProjectDirs::from("", "", "BattlemapGenerator")
                    .map(|d| d.data_dir().join("rooms"))
                    .unwrap_or_else(|| std::env::temp_dir().join("BattlemapGenerator/rooms")),
            ),
            keep: crate::safekeeping::Safekeeping::new(
                &directories::ProjectDirs::from("", "", "BattlemapGenerator")
                    .map(|d| d.data_dir().to_path_buf())
                    .unwrap_or_else(|| std::env::temp_dir().join("BattlemapGenerator")),
                10,
            ),
            backups_open: false,
            room_preview: Default::default(),
            notice: None,
        };
        app.keep.backups.keep = app.settings.backups_keep;
        app.message = settings_problem;
        app.picker.order = app.settings.folder_order.clone();
        app.canvas.show_grid = app.settings.show_grid;
        app.canvas.pick_by_pixels = app.settings.pick_by_pixels;
        app.canvas.layer.clip_icons = app.settings.clip_icons;
        app.canvas.unit = app.settings.unit.clone();
        app.canvas.measure = app.settings.measure;
        app.canvas.grid_style = app.settings.grid;
        app.rescan();
        if let Some(p) = open {
            app.open_map(p);
        }
        app
    }

    fn rescan(&mut self) {
        self.settings.save();
        self.assets.clear();
        self.index = AssetIndex::default();
        self.thumbs.clear();
        self.terrain_tex.clear();
        self.icon_tex.clear();
        self.picker.reset();
        self.active_terrain = None;
        self.active_icon = None;
        self.terrain_mix.clear();
        self.icon_group.clear();
        self.icon_preset = None;
        self.key_index = None;
        self.canvas.library_changed();
        self.scan_rx = (!self.settings.roots.is_empty()).then(|| scan(self.settings.roots.clone()));
    }

    fn poll_scan(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.scan_rx else { return };
        let mut done = 0;
        let mut added = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                ScanEvent::Found(mut batch) => {
                    for a in &mut batch {
                        if let Some(o) = self.settings.overrides.get(&override_key(&self.settings.roots, a)) {
                            a.attrs = o.clone();
                        }
                    }
                    self.assets.extend(batch);
                    added = true;
                }
                ScanEvent::RootDone(i, _) => done = done.max(i + 1),
            }
        }
        if added {
            self.picker.assets_changed(&self.assets);
        }
        if done == self.settings.roots.len() {
            self.scan_rx = None;
            self.index = AssetIndex::build(&self.assets);
            self.canvas.library_changed();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    // ------------------------------------------------------------------ files

    /// The open map has unsaved changes (rooms of a scheme count as part of the scheme).
    fn dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.dirty && d.room.is_none() && d.library_room.is_none())
    }

    /// Runs an action, first asking about unsaved changes if needed.
    fn request(&mut self, p: Pending) {
        if self.dirty() {
            self.confirm = Some(p);
        } else {
            self.run(p);
        }
    }

    fn run(&mut self, p: Pending) {
        match p {
            Pending::New => self.new_dialog = Some(NewMapDialog { width: 30, height: 20 }),
            Pending::Open(Some(path)) => self.open_map(path),
            Pending::Open(None) => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Maps and schemes", &["bmap", "illf", "zip", "doer", "bmscheme"])
                    .add_filter("Battlemap", &["bmap"])
                    .add_filter("Packed map (with its pictures)", &["zip"])
                    .add_filter("Floorplan Generator map", &["illf"])
                    .add_filter("Scheme (for generating maps)", &["bmscheme", "doer"])
                    .set_title("Open or import a map")
                    .pick_file() {
                    self.open_map(path);
                }
            }
            Pending::Generate(seed) => self.generate(seed),
            Pending::EditRoom(i) => self.edit_room(i),
            Pending::Quit => {
                self.quit_confirmed = true;
            }
        }
    }

    /// Copies the room being edited back into its scheme, or into its room-library file.
    fn store_room(&mut self) {
        if let Some(doc) = &mut self.doc {
            if let Some(path) = doc.library_room.clone() {
                if doc.dirty {
                    // Read the file again: its name and kind may have been changed in the library window.
                    match crate::rooms::read_room(&path) {
                        Ok(mut r) => {
                            r.map = doc.map.clone();
                            if let Some(m) = &self.canvas.markers {
                                r.markers = m.clone();
                            }
                            match crate::rooms::write_room(&path, &r) {
                                Ok(()) => doc.dirty = false,
                                Err(e) => self.message = Some(format!("Could not save the room: {e}")),
                            }
                        }
                        Err(e) => self.message = Some(format!("Could not save the room: {e}")),
                    }
                    self.room_lib.reload();
                }
                return;
            }
        }
        let (Some(doc), Some(g)) = (&mut self.doc, &mut self.generator) else { return };
        let Some(i) = doc.room else { return };
        if let Some(r) = g.scheme.rooms.get_mut(i) {
            r.map = doc.map.clone();
            if let Some(m) = &self.canvas.markers {
                r.markers = m.clone();
            }
            if doc.dirty {
                g.dirty = true;
                doc.dirty = false;
            }
        }
    }

    /// Stores the room being edited (if any) and closes it.
    fn leave_room(&mut self) {
        self.store_room();
        if self.doc.as_ref().is_some_and(|d| d.room.is_some() || d.library_room.is_some()) {
            self.doc = None;
            self.canvas.reset_view();
        }
        self.canvas.markers = None;
        if let Some(g) = &mut self.generator {
            g.editing = None;
        }
    }

    /// Opens a scheme room on the map for editing.
    fn edit_room(&mut self, i: usize) {
        self.leave_room();
        let Some(g) = &mut self.generator else { return };
        let Some(r) = g.scheme.rooms.get(i) else { return };
        let (map, markers, name) = (r.map.clone(), r.markers.clone(), r.name.clone());
        g.editing = Some(i);
        self.set_doc(map, None);
        if let Some(doc) = &mut self.doc {
            doc.room = Some(i);
            doc.imported_from = Some(name);
        }
        self.canvas.markers = Some(markers);
        self.canvas.keys.reset();
        self.canvas.tool = Tool::Markers;
        self.missing.check_after_open();
    }

    /// Opens a room-library file on the map for editing.
    fn edit_library_room(&mut self, path: PathBuf) {
        self.leave_room();
        match crate::rooms::read_room(&path) {
            Ok(r) => {
                self.set_doc(r.map, None);
                if let Some(doc) = &mut self.doc {
                    doc.library_room = Some(path);
                    doc.imported_from = Some(r.name);
                }
                self.canvas.markers = Some(r.markers);
                self.canvas.keys.reset();
                self.canvas.tool = Tool::Markers;
                self.missing.check_after_open();
            }
            Err(e) => self.message = Some(format!("Could not open the room {}:\n{e}", path.display())),
        }
    }

    /// Name of the open map, for its backups.
    fn doc_name(&self) -> String {
        let Some(d) = &self.doc else { return String::new() };
        if let Some(p) = &d.library_room {
            return format!("Room {}", p.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned()));
        }
        d.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .or_else(|| d.imported_from.clone())
            .unwrap_or_else(|| "Untitled map".into())
    }

    /// The open work with unsaved changes, ready to copy into the backups folder.
    fn unsaved_work(&self) -> Vec<crate::safekeeping::Item> {
        use crate::safekeeping::Item;
        let mut out = Vec::new();
        let doc = self.doc.as_ref().filter(|d| d.dirty);
        if let Some(d) = doc.filter(|d| d.room.is_none()) {
            out.push(Item { name: self.doc_name(), ext: "bmap", data: d.map.to_json() });
        }
        if let Some(g) = &self.generator {
            // A scheme room being edited counts as a change to its scheme.
            let editing = doc.and_then(|d| d.room.map(|i| (i, &d.map)));
            if g.dirty || editing.is_some() {
                let mut scheme = g.scheme.clone();
                if let Some((i, m)) = editing {
                    if let Some(r) = scheme.rooms.get_mut(i) {
                        r.map = m.clone();
                    }
                }
                out.push(Item { name: g.name.clone(), ext: "bmscheme", data: scheme.to_json() });
            }
        }
        out
    }

    /// After a problem: copies all unsaved work into the backups folder right away.
    fn rescue(&mut self) -> Vec<PathBuf> {
        let work = crate::guarded(|| self.unsaved_work()).unwrap_or_default();
        self.keep.store_now(work, bm_core::safety::BackupKind::Rescue)
    }

    /// Opens a backup as new, unsaved work (saving it asks for a place, never the backups folder).
    fn open_backup(&mut self, path: PathBuf, name: &str) {
        if self.dirty() || self.scheme_dirty() {
            self.message = Some("Save or close the open work first, then open the backup.".into());
            return;
        }
        let is_scheme = path.extension().is_some_and(|e| e == "bmscheme");
        let recent = self.settings.recent.clone();
        self.open_map(path);
        self.settings.recent = recent;
        self.settings.save();
        if is_scheme {
            if let Some(g) = &mut self.generator {
                g.path = None;
                g.dirty = true;
                g.name = name.to_string();
            }
        } else if let Some(d) = &mut self.doc {
            d.path = None;
            d.dirty = true;
            d.imported_from = Some(name.to_string());
        }
    }

    /// Autosave settings and the list of backups.
    fn backups_window(&mut self, ctx: &egui::Context) {
        if !self.backups_open {
            return;
        }
        let mut open = true;
        let mut changed = false;
        let mut open_backup = None;
        let mut save_now = false;
        egui::Window::new("Autosave and backups")
            .frame(framed())
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(460.0);
                let s = &mut self.settings;
                changed |= ui
                    .checkbox(&mut s.autosave, "Autosave")
                    .on_hover_text("Copies open work with unsaved changes into the backups folder. Your own files are only changed when you save.")
                    .changed();
                ui.add_enabled_ui(s.autosave, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Every");
                        changed |= ui.add(egui::Slider::new(&mut s.autosave_minutes, 1..=30).suffix(" min")).changed();
                    });
                });
                ui.horizontal(|ui| {
                    ui.label("Keep");
                    changed |= ui
                        .add(egui::Slider::new(&mut s.backups_keep, 1..=50))
                        .on_hover_text("Copies kept per map or scheme, for each kind (autosaves, versions before saving, rescues)")
                        .changed();
                    ui.label("copies of each");
                });
                ui.label(
                    egui::RichText::new(
                        "Saving over a file first keeps its previous version here too. If the app ever closes \
                         unexpectedly, the next start offers the last autosave back.",
                    )
                    .small()
                    .weak(),
                );
                ui.horizontal(|ui| {
                    save_now = ui.button("Back up now").on_hover_text("Copy the open work into the backups folder").clicked();
                    if ui.button("Show the backups folder").clicked() {
                        crate::safekeeping::show_folder(&self.keep.backups.dir);
                    }
                });
                if let Some(t) = &self.keep.status {
                    ui.colored_label(Color32::from_rgb(240, 140, 120), t);
                }
                ui.separator();
                let list = self.keep.list();
                if list.is_empty() {
                    ui.label(egui::RichText::new("No backups yet.").weak());
                }
                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    egui::Grid::new("backups").num_columns(4).striped(true).show(ui, |ui| {
                        for b in list.iter().take(60) {
                            ui.label(&b.name);
                            ui.label(egui::RichText::new(b.kind.describe()).small());
                            ui.label(egui::RichText::new(crate::safekeeping::ago(b.time)).small().weak());
                            let openable = b.path.extension().is_some_and(|e| e == "bmap" || e == "bmscheme");
                            if openable && ui.small_button("Open").on_hover_text("Open it as new, unsaved work").clicked() {
                                open_backup = Some((b.path.clone(), b.name.clone()));
                            }
                            ui.end_row();
                        }
                    });
                });
            });
        if changed {
            self.keep.backups.keep = self.settings.backups_keep;
            self.settings.save();
        }
        if save_now {
            let work = self.unsaved_work();
            let n = work.len();
            self.keep.store_now(work, bm_core::safety::BackupKind::Autosave);
            if n == 0 {
                self.notice = Some("Nothing to back up: there are no unsaved changes.".into());
            }
        }
        if let Some((p, name)) = open_backup {
            self.backups_open = false;
            self.open_backup(p, &name);
        }
        if !open {
            self.backups_open = false;
        }
    }

    /// After an unexpected close: offers the last autosaves back.
    fn recovery_window(&mut self, ctx: &egui::Context) {
        if self.keep.recover.is_empty() {
            return;
        }
        let mut chosen = None;
        let mut dismiss = false;
        egui::Window::new("Recover unsaved work")
            .frame(framed())
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label("The app did not close properly last time. These autosaved copies of unsaved work were kept:");
                ui.add_space(4.0);
                for (i, r) in self.keep.recover.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.button("Open").clicked() {
                            chosen = Some(i);
                        }
                        ui.label(egui::RichText::new(&r.name).strong());
                        ui.label(egui::RichText::new(crate::safekeeping::ago(r.when)).weak());
                    });
                }
                ui.add_space(4.0);
                ui.label(egui::RichText::new("They stay in the backups folder either way (Menu > Autosave and backups).").small().weak());
                ui.horizontal(|ui| {
                    if ui.button("Show the backups folder").clicked() {
                        crate::safekeeping::show_folder(&self.keep.backups.dir);
                    }
                    dismiss = ui.button("Not now").clicked();
                });
            });
        if let Some(i) = chosen {
            let r = self.keep.recover.remove(i);
            self.open_backup(r.path, &r.name);
        }
        if dismiss {
            self.keep.recover.clear();
        }
    }

    fn scheme_dirty(&self) -> bool {
        self.generator.as_ref().is_some_and(|g| g.dirty) || self.doc.as_ref().is_some_and(|d| d.room.is_some() && d.dirty)
    }

    /// Saves the open scheme (as .bmscheme). Returns false if cancelled or failed.
    fn save_scheme(&mut self, save_as: bool) -> bool {
        self.store_room();
        let Some(g) = &mut self.generator else { return true };
        let path = match (&g.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => {
                let Some(mut p) = rfd::FileDialog::new()
                    .add_filter("Scheme", &["bmscheme"])
                    .set_title("Save scheme")
                    .set_file_name(format!("{}.bmscheme", g.name))
                    .save_file()
                else {
                    return false;
                };
                if p.extension().is_none() {
                    p.set_extension("bmscheme");
                }
                p
            }
        };
        let old_name = g.name.clone();
        self.keep.keep_previous(&path.file_stem().map_or_else(|| old_name.clone(), |s| s.to_string_lossy().replace('_', " ")), &path);
        let notes = g.scheme.repair();
        if !notes.is_empty() {
            crate::log(&format!("Repaired scheme before saving: {notes:?}"));
        }
        let data = g.scheme.to_json();
        match bm_core::safety::write_verified(&path, data.as_bytes(), |b| bm_core::safety::check_scheme(b, &g.scheme)) {
            Ok(()) => {
                self.keep.forget(&old_name);
                g.path = Some(path.clone());
                g.dirty = false;
                if let Some(n) = path.file_stem() {
                    g.name = n.to_string_lossy().replace('_', " ");
                }
                self.remember(&path);
                true
            }
            Err(e) => {
                self.message = Some(format!("Could not save {}:\n{e}", path.display()));
                false
            }
        }
    }

    /// Makes a new map from the open scheme.
    fn generate(&mut self, seed: u64) {
        self.leave_room();
        let Some(g) = &self.generator else { return };
        match bm_core::scheme::generate(&g.scheme, seed) {
            Ok((map, _report)) => {
                let name = format!("{} {seed}", g.name);
                self.set_doc(map, None);
                if let Some(doc) = &mut self.doc {
                    doc.dirty = true;
                    doc.generated = true;
                    doc.imported_from = Some(name);
                }
                self.missing.check_after_open();
            }
            Err(e) => self.message = Some(e),
        }
    }

    fn set_doc(&mut self, map: Map, path: Option<PathBuf>) {
        self.doc = Some(Doc { map, path, dirty: false, history: History::new(200), imported_from: None, generated: false, room: None, library_room: None, resizes: Vec::new(), unresized: Vec::new() });
        self.canvas.reset_view();
    }

    fn open_map(&mut self, path: PathBuf) {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if ext == "doer" || ext == "bmscheme" {
            if self.scheme_dirty() {
                self.message = Some("The open scheme has changes that are not saved. Save it (or close its window) first.".into());
                return;
            }
            let result = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| {
                if ext == "doer" {
                    bm_core::scheme::import_doer(&b).map(|s| (s, Vec::new()))
                } else {
                    bm_core::scheme::Scheme::load(&String::from_utf8_lossy(&b))
                }
            });
            match result {
                Ok((scheme, notes)) => {
                    if !notes.is_empty() {
                        self.notice = Some(repaired_note(&path, &notes));
                    }
                    self.remember(&path);
                    let name = path.file_stem().map_or("Scheme".into(), |s| s.to_string_lossy().replace('_', " "));
                    let saved_at = (ext == "bmscheme").then(|| path.clone());
                    self.leave_room();
                    self.generator = Some(crate::generate::GenerateDialog::new(scheme, name, saved_at));
                }
                Err(e) => self.message = Some(format!("Could not open the scheme {}:\n{e}", path.display())),
            }
            return;
        }
        if ext == "zip" {
            self.open_pack(&path);
            return;
        }
        let is_illf = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("illf"));
        if is_illf {
            // Floorplan Generator map: converted into a new, unsaved map (the original is never changed).
            match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| bm_core::illf::import(&b)) {
                Ok((map, report)) => {
                    self.remember(&path);
                    self.set_doc(map, None);
                    if let Some(doc) = &mut self.doc {
                        doc.dirty = true;
                        doc.imported_from = path.file_stem().map(|s| s.to_string_lossy().into_owned());
                    }
                    let mut notes = Vec::new();
                    if report.diagonal_walls > 0 {
                        notes.push(format!("{} diagonal wall pieces were left out (diagonal walls are not supported yet).", report.diagonal_walls));
                    }
                    if !notes.is_empty() {
                        self.message = Some(format!("Imported from Floorplan Generator.\n\n{}", notes.join("\n")));
                    }
                    self.missing.check_after_open();
                }
                Err(e) => self.message = Some(format!("Could not import {}:\n{e}", path.display())),
            }
            return;
        }
        let result = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| Map::load(&String::from_utf8_lossy(&b)));
        match result {
            Ok((map, notes)) => {
                self.remember(&path);
                let repaired = !notes.is_empty();
                if repaired {
                    self.notice = Some(repaired_note(&path, &notes));
                }
                self.set_doc(map, Some(path));
                if let Some(doc) = &mut self.doc {
                    doc.dirty = repaired;
                }
                self.missing.check_after_open();
            }
            Err(e) => self.message = Some(format!("Could not open {}:\n{e}", path.display())),
        }
    }

    /// Packs the open map with every picture it uses (and their settings) into one zip.
    fn pack_map(&mut self) {
        use crate::pack::{dest_of, Item, PackInfo, PACK_KEY};
        use bm_core::assets::AssetKind;
        let Some(doc) = &self.doc else { return };
        if self.packing.is_some() {
            return;
        }
        let name = doc.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).or_else(|| doc.imported_from.clone()).unwrap_or_else(|| "Map".into());
        let Some(zip_path) = rfd::FileDialog::new().add_filter("Packed map", &["zip"]).set_file_name(format!("{name}.zip")).set_title("Pack the map with its pictures").save_file() else {
            return;
        };
        let roots = &self.settings.roots;
        let mut items: Vec<Item> = Vec::new();
        let mut info = PackInfo { format: 1, map: format!("{name}.bmap"), ..Default::default() };
        // Settings key of each packed picture -> its path in the pack.
        let mut moved: BTreeMap<String, String> = BTreeMap::new();
        let mut missing = 0;
        for (kind, refs) in [(AssetKind::Terrain, &doc.map.terrain_palette), (AssetKind::Icon, &doc.map.icon_palette)] {
            for r in refs {
                let Some(a) = self.index.find(kind, r).and_then(|id| self.assets.get(id as usize)) else {
                    missing += 1;
                    continue;
                };
                let terrain = kind == AssetKind::Terrain;
                let src = bm_core::library::asset_path(roots, a);
                let dest = dest_of(terrain, &a.rel_path);
                // A fence is a whole folder of pictures (strips and joint pieces).
                if bm_core::fence::is_strip_path(&a.rel_path) {
                    let (dir, dest_dir) = (src.parent().map(|d| d.to_path_buf()), dest.rsplit_once('/').map(|d| d.0.to_string()));
                    if let (Some(dir), Some(dest_dir)) = (dir, dest_dir) {
                        for f in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                            let p = f.path();
                            let img = p.extension().is_some_and(|e| ["png", "webp", "jpg", "jpeg", "tga"].iter().any(|x| e.eq_ignore_ascii_case(x)));
                            if img && p != src {
                                items.push(Item { dest: format!("{dest_dir}/{}", f.file_name().to_string_lossy()), src: p });
                            }
                        }
                    }
                }
                let key = override_key(roots, a);
                if let Some(attrs) = self.settings.overrides.get(&key) {
                    info.overrides.insert(dest.clone(), attrs.clone());
                }
                moved.insert(key, dest.clone());
                items.push(Item { src, dest });
            }
        }
        // Border rules name other pictures by their settings key: inside the pack, by their path in it.
        for attrs in info.overrides.values_mut() {
            if let Attrs::Terrain(t) = attrs {
                for r in &mut t.rules {
                    if let Some(d) = moved.get(&r.other) {
                        r.other = format!("{PACK_KEY}{d}");
                    }
                }
            }
        }
        let json = doc.map.to_json();
        let (tx, rx) = std::sync::mpsc::channel();
        let map_file = info.map.clone();
        std::thread::spawn(move || {
            let r = crate::pack::write(&zip_path, &map_file, &json, &items, &info).map(|n| (n, zip_path));
            let _ = tx.send(r);
        });
        self.packing = Some(rx);
        self.notice = Some(if missing > 0 {
            format!("Packing the map… ({missing} of its pictures are not in the library and cannot go in.)")
        } else {
            "Packing the map…".into()
        });
    }

    /// Opens a packed map: unpacks it beside the zip, adds its pictures to the library (with
    /// their settings, where the library has none for them yet) and opens the map.
    fn open_pack(&mut self, path: &std::path::Path) {
        use crate::pack::PACK_KEY;
        if !crate::pack::is_pack(path) {
            self.message = Some(format!("{} is not a packed map.", path.display()));
            return;
        }
        let folder = crate::pack::unpack_folder(path);
        match crate::pack::unpack(path, &folder) {
            Ok((info, map)) => {
                let root = folder.join("Library");
                if !self.settings.roots.iter().any(|r| r.path == root) {
                    self.settings.roots.push(LibraryRoot { path: root.clone(), kind: RootKind::Auto });
                }
                let prefix = format!("{}|", root.display());
                for (k, mut attrs) in info.overrides {
                    if let Attrs::Terrain(t) = &mut attrs {
                        for r in &mut t.rules {
                            if let Some(rest) = r.other.strip_prefix(PACK_KEY) {
                                r.other = format!("{prefix}{rest}");
                            }
                        }
                    }
                    self.settings.overrides.entry(format!("{prefix}{k}")).or_insert(attrs);
                }
                self.rescan();
                self.open_map(map);
                self.notice = Some(format!("Unpacked into {}; its pictures are now in the library.", folder.display()));
            }
            Err(e) => self.message = Some(e),
        }
    }

    /// Where the room browser looks for scheme files: the folders added for it, those of
    /// schemes opened before, and the library folders (Floorplan Generator keeps its schemes in
    /// its data folder, next to its terrain folder).
    fn scheme_folders(&self) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = self.settings.scheme_folders.clone();
        let is_scheme = |p: &std::path::Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("doer") || e.eq_ignore_ascii_case("bmscheme"));
        let opened = self.generator.as_ref().and_then(|g| g.path.clone());
        for p in self.settings.recent.iter().chain(opened.iter()).filter(|p| is_scheme(p)) {
            if let Some(d) = p.parent() {
                out.push(d.to_path_buf());
            }
        }
        for r in &self.settings.roots {
            out.push(r.path.clone());
            if let Some(d) = r.path.parent() {
                out.push(d.to_path_buf());
            }
        }
        let mut seen = std::collections::HashSet::new();
        out.retain(|p| seen.insert(p.clone()));
        out
    }

    fn remember(&mut self, path: &std::path::Path) {
        self.settings.recent.retain(|p| p != path);
        self.settings.recent.insert(0, path.to_path_buf());
        self.settings.recent.truncate(10);
        self.settings.save();
    }

    /// Saves the map; asks for a file name if it has none (or `save_as`).
    fn save(&mut self, save_as: bool) -> bool {
        if self.doc.as_ref().is_some_and(|d| d.room.is_some()) {
            return self.save_scheme(save_as);
        }
        if self.doc.as_ref().is_some_and(|d| d.library_room.is_some()) {
            self.store_room();
            return true;
        }
        let Some(doc) = &self.doc else { return false };
        let path = match (&doc.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => {
                let Some(mut p) = rfd::FileDialog::new()
                    .add_filter("Battlemap", &["bmap"])
                    .set_title("Save map")
                    .set_file_name(format!("{}.bmap", doc.imported_from.as_deref().unwrap_or("map")))
                    .save_file()
                else {
                    return false;
                };
                if p.extension().is_none() {
                    p.set_extension("bmap");
                }
                p
            }
        };
        let old_name = self.doc_name();
        let new_name = path.file_stem().map_or_else(|| old_name.clone(), |s| s.to_string_lossy().into_owned());
        self.keep.keep_previous(&new_name, &path);
        let Some(doc) = &mut self.doc else { return false };
        let notes = doc.map.repair();
        if !notes.is_empty() {
            crate::log(&format!("Repaired before saving: {notes:?}"));
        }
        let data = doc.map.to_json();
        match bm_core::safety::write_verified(&path, data.as_bytes(), |b| bm_core::safety::check_map(b, &doc.map)) {
            Ok(()) => {
                doc.path = Some(path.clone());
                doc.dirty = false;
                self.keep.forget(&old_name);
                self.keep.forget(&new_name);
                self.remember(&path);
                true
            }
            Err(e) => {
                self.message = Some(format!("Could not save {}:\n{e}", path.display()));
                false
            }
        }
    }

    fn undo(&mut self, redo: bool) {
        // While putting keys in a scheme room, undo works on the keys first.
        if self.canvas.tool == crate::canvas::Tool::Markers && self.canvas.keys.can_undo(redo) {
            if let (Some(ms), Some(doc)) = (&mut self.canvas.markers, &mut self.doc) {
                if self.canvas.keys.undo(ms, redo) {
                    doc.dirty = true;
                }
                return;
            }
        }
        if let Some(doc) = &mut self.doc {
            let size = |m: &Map| m.planes.first().map_or((0, 0), |p| (p.width, p.height));
            let was = size(&doc.map);
            let ok = if redo { doc.history.redo(&mut doc.map) } else { doc.history.undo(&mut doc.map) };
            // A size change taken back or done again: the room's keys go with it.
            let now = size(&doc.map);
            if ok && now != was {
                let (from, to) = if redo { (&mut doc.unresized, &mut doc.resizes) } else { (&mut doc.resizes, &mut doc.unresized) };
                if let Some(r) = from.pop() {
                    if let Some(ms) = &mut self.canvas.markers {
                        *ms = if redo { r.after.1.clone() } else { r.before.1.clone() };
                    }
                    to.push(r);
                }
            }
            if ok {
                doc.dirty = true;
                self.canvas.selected_icon = None;
                self.canvas.plane = self.canvas.plane.min(doc.map.planes.len().saturating_sub(1));
                // The step may have changed which images the map uses.
                self.canvas.palette_changed();
            }
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let cmd = Modifiers::COMMAND;
        let shift = Modifiers::COMMAND | Modifiers::SHIFT;
        let (redo2, undo, redo, save_as, save, new, open) = ctx.input_mut(|i| {
            (
                i.consume_shortcut(&KeyboardShortcut::new(shift, Key::Z)),
                i.consume_shortcut(&KeyboardShortcut::new(cmd, Key::Z)),
                i.consume_shortcut(&KeyboardShortcut::new(cmd, Key::Y)),
                i.consume_shortcut(&KeyboardShortcut::new(shift, Key::S)),
                i.consume_shortcut(&KeyboardShortcut::new(cmd, Key::S)),
                i.consume_shortcut(&KeyboardShortcut::new(cmd, Key::N)),
                i.consume_shortcut(&KeyboardShortcut::new(cmd, Key::O)),
            )
        });
        if undo {
            self.undo(false);
        }
        if redo || redo2 {
            self.undo(true);
        }
        if save_as {
            self.save(true);
        } else if save {
            self.save(false);
        }
        if new {
            self.request(Pending::New);
        }
        if open {
            self.request(Pending::Open(None));
        }
        if self.doc.is_some() && ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(cmd, Key::R))) {
            self.refs_open = !self.refs_open;
        }
    }

    // ------------------------------------------------------------------ menu (Esc)

    fn menu_window(&mut self, ctx: &egui::Context) {
        if !self.menu_open {
            return;
        }
        let mut open = true;
        keep_unfolded(ctx, Id::unique("main_menu"));
        let max_h = (ctx.content_rect().height() - 90.0).max(200.0);
        egui::Window::new("Menu")
            .id(Id::unique("main_menu"))
            .frame(framed())
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .open(&mut open)
            .show(ctx, |ui| {
              egui::ScrollArea::vertical().max_height(max_h).min_scrolled_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                ui.set_width(420.0);
                let has_doc = self.doc.is_some();
                section(ui, "Map");
                if ui.button("New map…   Ctrl+N").clicked() {
                    self.menu_open = false;
                    self.request(Pending::New);
                }
                if ui.button("Open or import map…   Ctrl+O").on_hover_text("Battlemap maps (.bmap) and Floorplan Generator maps (.illf)").clicked() {
                    self.menu_open = false;
                    self.request(Pending::Open(None));
                }
                if ui.button("Autosave and backups…").on_hover_text("How often work is autosaved, and earlier versions of your maps and schemes").clicked() {
                    self.menu_open = false;
                    self.backups_open = true;
                }
                if ui.button("Rooms…").on_hover_text("Every room of every scheme: add them to the open scheme or put them on the map").clicked() {
                    self.menu_open = false;
                    self.room_lib.open = true;
                }
                if ui.button("Generate from a scheme…").on_hover_text("Make new maps from a scheme (.bmscheme, or Floorplan Generator's .doer)").clicked() {
                    self.menu_open = false;
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Scheme", &["bmscheme", "doer"])
                        .set_title("Choose a scheme")
                        .pick_file()
                    {
                        self.open_map(path);
                    }
                }
                if ui.add_enabled(has_doc, egui::Button::new("Save   Ctrl+S")).clicked() {
                    self.menu_open = false;
                    self.save(false);
                }
                if ui.add_enabled(has_doc, egui::Button::new("Save as…   Ctrl+Shift+S")).clicked() {
                    self.menu_open = false;
                    self.save(true);
                }
                if ui
                    .add_enabled(has_doc && self.packing.is_none(), egui::Button::new("Pack map with its pictures…"))
                    .on_hover_text("One zip with the map, every terrain and icon picture it uses and their settings: to send it to someone, or keep it. Open the zip like a map to unpack it.")
                    .clicked()
                {
                    self.menu_open = false;
                    self.pack_map();
                }
                let recent = self.settings.recent.clone();
                if !recent.is_empty() {
                    ui.collapsing("Open recent", |ui| {
                        for p in recent {
                            let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
                            if ui.button(name).on_hover_text(p.display().to_string()).clicked() {
                                self.menu_open = false;
                                self.request(Pending::Open(Some(p)));
                            }
                        }
                    });
                }
                if ui
                    .add_enabled(has_doc, egui::Button::new("Reference maps and pictures…   Ctrl+R"))
                    .on_hover_text("Show other maps beside this one (to continue their edges) or a map or picture over it (to copy it)")
                    .clicked()
                {
                    self.menu_open = false;
                    self.refs_open = true;
                }
                if ui.add_enabled(has_doc, egui::Button::new("Missing images…")).on_hover_text("Replace images this map uses that are not in your library").clicked() {
                    self.menu_open = false;
                    self.missing.open = true;
                }
                if ui.add_enabled(has_doc, egui::Button::new("Resize map / room…")).on_hover_text("Add or take away rows and columns of squares on any side").clicked() {
                    self.menu_open = false;
                    self.open_resize();
                }
                if ui.add_enabled(has_doc, egui::Button::new("Export picture…")).on_hover_text("Save the map as one picture").clicked() {
                    self.menu_open = false;
                    self.export_opts.open = true;
                }
                section(ui, "Edit");
                let (can_undo, can_redo) = self.doc.as_ref().map_or((false, false), |d| (d.history.can_undo(), d.history.can_redo()));
                ui.horizontal(|ui| {
                    if ui.add_enabled(can_undo, egui::Button::new("Undo   Ctrl+Z")).clicked() {
                        self.undo(false);
                    }
                    if ui.add_enabled(can_redo, egui::Button::new("Redo   Ctrl+Y")).clicked() {
                        self.undo(true);
                    }
                });
                section(ui, "Library folders");
                self.library_settings(ui);
                section(ui, "Grid");
                self.grid_settings(ui);
                section(ui, "Graphics");
                ui.collapsing("Quality, memory and compatibility", |ui| self.graphics_settings(ui));
                section(ui, "Help");
                if ui.button("Keyboard shortcuts   F1").clicked() {
                    self.menu_open = false;
                    self.help_open = true;
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Back to the map   Esc").clicked() {
                        self.menu_open = false;
                    }
                    if ui.button("Quit").clicked() {
                        self.menu_open = false;
                        self.request(Pending::Quit);
                    }
                });
              });
            });
        if !open {
            self.menu_open = false;
        }
    }

    fn help_window(&mut self, ctx: &egui::Context) {
        if !self.help_open {
            return;
        }
        let mut open = true;
        keep_unfolded(ctx, Id::unique("Keyboard shortcuts"));
        egui::Window::new("Keyboard shortcuts")
            .frame(framed())
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .open(&mut open)
            .show(ctx, |ui| {
                let groups: [(&str, &[(&str, &str)]); 4] = [
                    ("Choosing", &[
                        ("Shift+T", "choose terrain (or T again in the Terrain tool)"),
                        ("Shift+I", "choose icon (or I again in the Icons tool)"),
                        ("Right click", "pick what is under the cursor: terrain tools pick terrain (also under icons), the Icons tool picks icons, Select also picks walls"),
                        ("Ctrl + right click", "cut a placed icon, ready to place it again"),
                        ("Shift + right click", "select a placed icon to edit or move it"),
                    ]),
                    ("Tools", &[
                        ("S", "select and move icons"),
                        ("T / F / B", "terrain brush / fill / box (rectangle)"),
                        ("W", "walls"),
                        ("R", "replace a texture"),
                        ("E", "elevation"),
                        ("I", "icons"),
                        ("K", "room markers (scheme rooms)"),
                        ("D", "delete the wall under the cursor"),
                        ("P", "pick the terrain patch under the cursor (own name and look); in Elevation: the height patch (own edges)"),
                        ("L", "slope on / off over a height edge (hold and move along it)"),
                        ("1-5,  [ ]", "brush size"),
                        ("+ / -", "raise / lower the ground under the cursor"),
                    ]),
                    ("Icons", &[
                        ("X,  Ctrl+wheel", "rotate (Shift+X changes the step)"),
                        ("Alt+wheel", "resize"),
                        ("%,  hold C + wheel", "chance to appear, in rooms (steps of 5 with the wheel)"),
                        ("M / Shift+M", "mirror / flip"),
                        ("< / >", "under / over walls"),
                        ("U / O", "under / over all other icons"),
                        ("Shift+S", "shadow on / off"),
                        ("G", "snap to half squares"),
                        ("Delete", "remove the icon under the cursor"),
                    ]),
                    ("View and files", &[
                        ("Wheel", "zoom"),
                        ("Middle drag", "move the map (or Space + drag)"),
                        ("Shift+G", "grid on / off"),
                        ("F11", "hide / show the interface"),
                        ("Esc", "menu, or close what is open"),
                        ("Ctrl+S / O / N", "save / open / new"),
                        ("Ctrl+Z / Ctrl+Y", "undo / redo"),
                        ("Ctrl+R", "reference maps and pictures"),
                        ("Alt+drag", "move the chosen reference map or picture"),
                    ]),
                ];
                let col_w = 390.0;
                let key_w = 130.0;
                ui.horizontal_top(|ui| {
                    for half in [&groups[..2], &groups[2..]] {
                        ui.allocate_ui_with_layout(vec2(col_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.set_width(col_w);
                            for (title, keys) in half {
                                section(ui, title);
                                for (k, d) in keys.iter() {
                                    ui.horizontal_top(|ui| {
                                        ui.allocate_ui_with_layout(vec2(key_w, 18.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
                                            ui.set_width(key_w);
                                            ui.label(egui::RichText::new(*k).color(BAR_TEXT));
                                        });
                                        ui.add(egui::Label::new(egui::RichText::new(*d).color(Color32::from_gray(215))).wrap());
                                    });
                                }
                                ui.add_space(6.0);
                            }
                        });
                        ui.add_space(14.0);
                    }
                });
            });
        if !open {
            self.help_open = false;
        }
    }

    fn graphics_settings(&mut self, ui: &mut egui::Ui) {
        ui.label("Texture quality while editing");
        ui.label(egui::RichText::new("Exports always use full quality.").weak());
        let mut q = self.settings.quality;
        ui.radio_value(&mut q, Quality::Low, "Low - fastest, for weak graphics");
        ui.radio_value(&mut q, Quality::Balanced, "Balanced");
        ui.radio_value(&mut q, Quality::High, "High - full size, uses the most memory");
        if q != self.settings.quality {
            self.settings.quality = q;
            self.terrain_tex.max_side = q.max_side();
            self.icon_tex.max_side = q.max_side();
            self.terrain_tex.clear();
            self.icon_tex.clear();
            self.settings.save();
        }
        ui.separator();
        ui.label("Graphics memory for map textures (MB)");
        let mut mb = self.settings.texture_budget_mb;
        if ui.add(egui::Slider::new(&mut mb, 128..=4096).logarithmic(true)).changed() {
            self.settings.texture_budget_mb = mb;
            self.terrain_tex.budget_bytes = mb * 1024 * 1024 / 2;
            self.icon_tex.budget_bytes = mb * 1024 * 1024 / 2;
            self.settings.save();
        }
        ui.separator();
        let mut gl = crate::opengl_preferred();
        if ui
            .checkbox(&mut gl, "Compatibility graphics (OpenGL)")
            .on_hover_text("For older or basic graphics chips. Turned on automatically if the app fails to start. Takes effect after restarting the app.")
            .changed()
        {
            crate::set_opengl_preferred(gl);
        }
        if crate::opengl_active() {
            ui.label(egui::RichText::new("Currently running in compatibility mode.").weak());
        }
    }

    fn grid_settings(&mut self, ui: &mut egui::Ui) {
        let before = (self.canvas.show_grid, self.canvas.grid_style);
        ui.checkbox(&mut self.canvas.show_grid, "Show the grid   Shift+G");
        let g = &mut self.canvas.grid_style;
        ui.horizontal(|ui| {
            ui.radio_value(&mut g.beveled, true, "Beveled (Floorplan Generator style)");
            ui.radio_value(&mut g.beveled, false, "Simple line");
        });
        if g.beveled {
            ui.horizontal(|ui| {
                ui.label("Thickness");
                ui.add(egui::Slider::new(&mut g.bevel, 0.5..=4.0).step_by(0.25).custom_formatter(|v, _| format!("{v:.2}×")))
                    .on_hover_text("1×: as thick as in Floorplan Generator (the lines grow as you zoom in)");
            });
        } else {
            ui.horizontal(|ui| {
                ui.label("Colour");
                let mut c = Color32::from_rgba_unmultiplied(g.color[0], g.color[1], g.color[2], g.color[3]);
                if egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::OnlyBlend).changed() {
                    g.color = c.to_srgba_unmultiplied();
                }
                ui.add_space(12.0);
                ui.label("Width");
                ui.add(egui::Slider::new(&mut g.width, 0.5..=4.0).step_by(0.25).suffix(" px"));
            });
        }
        if (self.canvas.show_grid, self.canvas.grid_style) != before {
            self.settings.show_grid = self.canvas.show_grid;
            self.settings.grid = self.canvas.grid_style;
            self.settings.save();
        }
    }

    fn library_settings(&mut self, ui: &mut egui::Ui) {
        if ui.button("Add library folder…").clicked() {
            if let Some(path) = rfd::FileDialog::new().set_title("Choose a library folder").pick_folder() {
                if !self.settings.roots.iter().any(|r| r.path == path) {
                    self.settings.roots.push(LibraryRoot { path, kind: RootKind::Auto });
                    self.rescan();
                }
            }
        }
        let mut remove = None;
        let mut kind_changed = false;
        // How many terrains and icons each folder gave.
        let mut counts = vec![(0usize, 0usize); self.settings.roots.len()];
        for a in self.assets.iter() {
            if let Some(c) = counts.get_mut(a.root) {
                if a.kind == bm_core::assets::AssetKind::Terrain { c.0 += 1 } else { c.1 += 1 }
            }
        }
        let scanning = self.scan_rx.is_some();
        for (i, r) in self.settings.roots.iter_mut().enumerate() {
            ui.separator();
            ui.label(r.path.display().to_string());
            let (t, ic) = counts[i];
            if t + ic > 0 || scanning {
                let more = if scanning { " so far" } else { "" };
                ui.label(egui::RichText::new(format!("{t} terrains, {ic} icons{more}")).small().weak());
            } else {
                ui.label(
                    egui::RichText::new(
                        "No images found here. On Auto, terrain must be in a folder named Terrain (or Terrains, \
                         Textures, Tiles) and icons in one named Icons (or Objects, Props). Otherwise choose \
                         All terrain or All icons for this folder.",
                    )
                    .small()
                    .color(Color32::from_rgb(240, 150, 110)),
                );
            }
            ui.horizontal(|ui| {
                for (k, l) in [(RootKind::Auto, "Auto"), (RootKind::Terrain, "All terrain"), (RootKind::Icons, "All icons")] {
                    kind_changed |= ui
                        .radio_value(&mut r.kind, k, l)
                        .on_hover_text(match k {
                            RootKind::Auto => "Files in folders named 'terrain' are terrain, in 'icons' are icons",
                            RootKind::Terrain => "Every image in this folder is a terrain",
                            RootKind::Icons => "Every image in this folder is an icon",
                        })
                        .changed();
                }
                if ui.button("Remove").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.settings.roots.remove(i);
            kind_changed = true;
        }
        if kind_changed {
            self.rescan();
        }
    }

    // ------------------------------------------------------------------ overlays

    /// Adds a terrain to the random mix, or takes it out (Ctrl+click in the picker). The first
    /// Ctrl+click starts a mix with the terrain chosen before.
    fn toggle_in_mix(&mut self, id: u32) {
        if self.terrain_mix.is_empty() {
            if let Some(a) = self.active_terrain.filter(|&a| a != id) {
                self.terrain_mix.push(a);
            }
        }
        if let Some(i) = self.terrain_mix.iter().position(|&m| m == id) {
            self.terrain_mix.remove(i);
        } else {
            self.terrain_mix.push(id);
        }
        self.active_terrain = self.terrain_mix.first().copied().or(Some(id));
        if self.terrain_mix.len() < 2 {
            self.terrain_mix.clear();
        }
        if matches!(self.canvas.tool, Tool::Icon | Tool::Select | Tool::Elevation) {
            self.canvas.tool = Tool::Floor;
        }
    }

    /// A number from 0 to n - 1, at random.
    fn roll(&mut self, n: usize) -> usize {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 7;
        self.dice ^= self.dice << 17;
        (self.dice % n.max(1) as u64) as usize
    }

    /// The library number of the asset with settings key `key`.
    fn asset_by_key(&mut self, key: &str) -> Option<u32> {
        if self.key_index.as_ref().is_none_or(|k| k.0 != self.assets.len()) {
            let map = self.assets.iter().enumerate().map(|(i, a)| (override_key(&self.settings.roots, a), i as u32)).collect();
            self.key_index = Some((self.assets.len(), map));
        }
        self.key_index.as_ref().and_then(|k| k.1.get(key).copied())
    }

    /// A random icon of preset `name`: each of its icons and presets is equally likely (a
    /// preset in it picks one of its own in turn). Icons no longer in the library are skipped.
    /// A random icon of preset `name` and the size range (percent) it is to be sized in: that
    /// of the innermost preset that sets one.
    fn pick_from_preset(&mut self, name: &str, depth: usize) -> Option<(u32, (f32, f32))> {
        let p = self.settings.icon_presets.get(name)?.clone();
        let range = (p.size_min.min(p.size_max), p.size_min.max(p.size_max));
        if depth > 8 {
            return None;
        }
        let mut entries: Vec<Result<u32, String>> = Vec::new();
        for k in &p.icons {
            if let Some(id) = self.asset_by_key(k) {
                entries.push(Ok(id));
            }
        }
        entries.extend(p.presets.iter().filter(|n| self.settings.icon_presets.contains_key(*n)).map(|n| Err(n.clone())));
        // Try entries in random order until one gives an icon (an empty preset gives none).
        while !entries.is_empty() {
            let k = self.roll(entries.len());
            match entries.swap_remove(k) {
                Ok(id) => return Some((id, range)),
                Err(sub) => {
                    if let Some((id, r)) = self.pick_from_preset(&sub, depth + 1) {
                        let sub_varies = self.settings.icon_presets.get(&sub).is_some_and(|q| q.varies());
                        return Some((id, if sub_varies { r } else { range }));
                    }
                }
            }
        }
        None
    }

    /// Sizes the icon in hand at random within `range` (percent of its usual size).
    fn vary_size(&mut self, range: (f32, f32)) {
        let (lo, hi) = (range.0.max(0.0), range.1.max(0.0));
        let t = self.roll(10_001) as f32 / 10_000.0;
        self.canvas.ghost_vary = (lo + (hi - lo) * t) / 100.0;
    }

    /// Adds an icon to those gathered for a preset, or takes it out (Ctrl+click in the picker).
    fn toggle_in_group(&mut self, id: u32) {
        self.icon_preset = None;
        if let Some(i) = self.icon_group.iter().position(|&m| m == id) {
            self.icon_group.remove(i);
        } else {
            self.icon_group.push(id);
        }
        if let Some(&last) = self.icon_group.last() {
            self.hold_icon(last);
        }
    }

    /// Icons gathered for a preset, saving them, and the saved presets (use, combine, delete).
    fn icon_preset_ui(&mut self, ui: &mut egui::Ui) {
        if !self.icon_group.is_empty() {
            ui.label(egui::RichText::new("Gathered (placed at random):").small());
            let mut remove = None;
            ui.horizontal_wrapped(|ui| {
                for (k, &id) in self.icon_group.iter().enumerate() {
                    let a = &self.assets[id as usize];
                    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), egui::Sense::click());
                    ui.painter().rect_filled(rect, 2.0, Color32::from_gray(60));
                    if let Some(Some(tex)) = self.thumbs.get(id, a, &self.settings.roots) {
                        egui::Image::new((tex, vec2(32.0, 32.0))).paint_at(ui, rect.shrink(1.0));
                    }
                    ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0, Color32::from_rgb(110, 220, 120)), egui::StrokeKind::Inside);
                    if resp.on_hover_text(format!("{} (click to take it out)", a.name)).clicked() {
                        remove = Some(k);
                    }
                }
            });
            if let Some(k) = remove {
                self.icon_group.remove(k);
            }
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.preset_name).hint_text("Name").desired_width(120.0));
                let can = !self.preset_name.trim().is_empty() && !self.icon_group.is_empty();
                if ui.add_enabled(can, egui::Button::new("Save preset")).clicked() {
                    let name = self.preset_name.trim().to_string();
                    let icons = self.icon_group.iter().map(|&id| override_key(&self.settings.roots, &self.assets[id as usize])).collect();
                    self.settings.icon_presets.insert(name.clone(), IconPreset::new(icons, Vec::new()));
                    self.settings.save();
                    self.preset_name.clear();
                    self.icon_group.clear();
                    self.icon_preset = Some(name);
                }
                if ui.small_button("Clear").clicked() {
                    self.icon_group.clear();
                }
            });
        } else if self.settings.icon_presets.is_empty() {
            ui.label(egui::RichText::new("Ctrl+click several icons in the picker to save them as a preset: each placement then puts a random one in hand.").small().weak());
        }
        if self.settings.icon_presets.is_empty() {
            return;
        }
        let mut use_it = None;
        let mut delete = None;
        let mut size_edit = None;
        egui::CollapsingHeader::new(egui::RichText::new(format!("Icon presets ({})", self.settings.icon_presets.len())).small())
            .id_salt("icon_presets")
            .default_open(true)
            .show(ui, |ui| {
                for (name, p) in &self.settings.icon_presets {
                    ui.horizontal(|ui| {
                        let mut ticked = self.preset_ticks.contains(name);
                        if ui.checkbox(&mut ticked, "").on_hover_text("Tick several to combine them into a master preset").changed() {
                            if ticked {
                                self.preset_ticks.insert(name.clone());
                            } else {
                                self.preset_ticks.remove(name);
                            }
                        }
                        let label = if p.presets.is_empty() { name.clone() } else { format!("{name} (master)") };
                        let what = match (p.icons.len(), p.presets.len()) {
                            (i, 0) => format!("{i} icons"),
                            (0, k) => format!("{k} presets: {}", p.presets.join(", ")),
                            (i, k) => format!("{i} icons and {k} presets"),
                        };
                        if ui.selectable_label(self.icon_preset.as_deref() == Some(name.as_str()), label).on_hover_text(format!("{what}. Click to use: a random one in hand after every placement")).clicked() {
                            use_it = Some(name.clone());
                        }
                        if ui.small_button("Delete").clicked() {
                            delete = Some(name.clone());
                        }
                    });
                    if self.icon_preset.as_deref() == Some(name.as_str()) {
                        let (mut lo, mut hi) = (p.size_min, p.size_max);
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            ui.label("Size").on_hover_text("Each icon from this preset comes at a random size between these (percent of its usual size). 100 to 100: always the usual size.");
                            let a = ui.add(egui::DragValue::new(&mut lo).range(1.0..=1000.0).speed(1.0).suffix("%"));
                            ui.label("to");
                            let b = ui.add(egui::DragValue::new(&mut hi).range(1.0..=1000.0).speed(1.0).suffix("%"));
                            if a.changed() || b.changed() {
                                size_edit = Some((name.clone(), lo, hi));
                            }
                        });
                    }
                }
            });
        if let Some((name, lo, hi)) = size_edit {
            if let Some(p) = self.settings.icon_presets.get_mut(&name) {
                (p.size_min, p.size_max) = (lo, hi);
                self.settings.save();
            }
        }
        if self.preset_ticks.len() >= 2 {
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.preset_name).hint_text("Name").desired_width(120.0));
                if ui.add_enabled(!self.preset_name.trim().is_empty(), egui::Button::new("Save as master preset")).on_hover_text("Each placement picks one of the ticked presets at random, then a random icon of it").clicked() {
                    let name = self.preset_name.trim().to_string();
                    let presets: Vec<String> = self.preset_ticks.iter().filter(|n| **n != name).cloned().collect();
                    self.settings.icon_presets.insert(name.clone(), IconPreset::new(Vec::new(), presets));
                    self.settings.save();
                    self.preset_name.clear();
                    self.preset_ticks.clear();
                    use_it = Some(name);
                }
            });
        }
        if let Some(name) = use_it {
            match self.pick_from_preset(&name, 0) {
                Some((id, range)) => {
                    self.icon_group.clear();
                    self.icon_preset = Some(name);
                    self.hold_icon(id);
                    self.vary_size(range);
                }
                None => self.notice = Some(format!("None of the icons in \"{name}\" are in the library now.")),
            }
        }
        if let Some(name) = delete {
            self.settings.icon_presets.remove(&name);
            self.preset_ticks.remove(&name);
            if self.icon_preset.as_deref() == Some(name.as_str()) {
                self.icon_preset = None;
            }
            self.settings.save();
        }
    }

    /// The random mix: its terrains, saving it as a preset, and the saved presets.
    fn mix_ui(&mut self, ui: &mut egui::Ui) {
        let mut remove = None;
        if self.terrain_mix.len() > 1 {
            ui.label(egui::RichText::new("Each square gets one of these at random:").small());
            ui.horizontal_wrapped(|ui| {
                for (k, &id) in self.terrain_mix.iter().enumerate() {
                    let a = &self.assets[id as usize];
                    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), egui::Sense::click());
                    if let Some(Some(tex)) = self.thumbs.get(id, a, &self.settings.roots) {
                        egui::Image::new((tex, vec2(32.0, 32.0))).paint_at(ui, rect.shrink(1.0));
                    }
                    ui.painter().rect_stroke(rect, 2.0, Stroke::new(1.0, Color32::from_rgb(110, 220, 120)), egui::StrokeKind::Inside);
                    if resp.on_hover_text(format!("{} (click to take it out)", a.name)).clicked() {
                        remove = Some(k);
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.mix_name).hint_text("Name").desired_width(120.0));
                let can = !self.mix_name.trim().is_empty();
                if ui.add_enabled(can, egui::Button::new("Save preset")).on_hover_text("Keep this mix to use again").clicked() {
                    let keys = self.terrain_mix.iter().map(|&id| override_key(&self.settings.roots, &self.assets[id as usize])).collect();
                    self.settings.mixes.insert(self.mix_name.trim().to_string(), keys);
                    self.settings.save();
                    self.mix_name.clear();
                }
                if ui.small_button("Clear").on_hover_text("Paint one terrain again").clicked() {
                    self.terrain_mix.clear();
                }
            });
        } else {
            ui.label(egui::RichText::new("Ctrl+click several terrains in the picker to paint them mixed at random.").small().weak());
        }
        if let Some(k) = remove {
            self.terrain_mix.remove(k);
            if self.terrain_mix.len() < 2 {
                self.active_terrain = self.terrain_mix.first().copied().or(self.active_terrain);
                self.terrain_mix.clear();
            } else {
                self.active_terrain = self.terrain_mix.first().copied();
            }
        }
        if !self.settings.mixes.is_empty() {
            let mut load = None;
            let mut delete = None;
            egui::CollapsingHeader::new(egui::RichText::new(format!("Mix presets ({})", self.settings.mixes.len())).small()).id_salt("mix_presets").show(ui, |ui| {
                for name in self.settings.mixes.keys() {
                    ui.horizontal(|ui| {
                        if ui.button(name).on_hover_text("Paint with this mix").clicked() {
                            load = Some(name.clone());
                        }
                        if ui.small_button("Delete").on_hover_text("Delete this preset").clicked() {
                            delete = Some(name.clone());
                        }
                    });
                }
            });
            if let Some(name) = load {
                let keys = &self.settings.mixes[&name];
                let ids: Vec<u32> = keys
                    .iter()
                    .filter_map(|k| self.assets.iter().position(|a| a.kind == bm_core::assets::AssetKind::Terrain && &override_key(&self.settings.roots, a) == k).map(|i| i as u32))
                    .collect();
                if ids.is_empty() {
                    self.notice = Some(format!("None of the terrains in the mix \"{name}\" are in the library now."));
                } else {
                    self.active_terrain = ids.first().copied();
                    self.terrain_mix = if ids.len() > 1 { ids } else { Vec::new() };
                }
            }
            if let Some(name) = delete {
                self.settings.mixes.remove(&name);
                self.settings.save();
            }
        }
    }

    fn asset_name(&self, id: Option<u32>) -> String {
        id.and_then(|i| self.assets.get(i as usize)).map_or_else(|| "none".to_string(), |a| a.name.clone())
    }

    /// Top-left panel: current tool, what it uses, options and hints.
    fn info_panel(&mut self, ctx: &egui::Context) {
        egui::Area::new(Id::unique("info_panel")).order(Order::Middle).fixed_pos(egui::pos2(8.0, 8.0)).show(ctx, |ui| {
            glass().show(ui, |ui| {
                ui.set_width(270.0);
                if self.canvas.placing.is_some() {
                    self.canvas.tool_options(ui);
                    return;
                }
                let tool = self.canvas.tool;
                ui.label(egui::RichText::new(tool.name()).strong().color(BAR_TEXT));
                let (kind, id) = if matches!(tool, Tool::Icon) { (bm_core::assets::AssetKind::Icon, self.active_icon) } else { (bm_core::assets::AssetKind::Terrain, self.active_terrain) };
                if tool != Tool::Select && tool != Tool::Elevation {
                    ui.horizontal(|ui| {
                        let (rect, resp) = ui.allocate_exact_size(vec2(46.0, 46.0), egui::Sense::click());
                        ui.painter().rect_filled(rect, 3.0, Color32::from_gray(50));
                        if let Some(a) = id.and_then(|i| self.assets.get(i as usize)) {
                            if let Some(Some(tex)) = self.thumbs.get(id.unwrap_or(0), a, &self.settings.roots) {
                                egui::Image::new((tex, vec2(44.0, 44.0))).paint_at(ui, rect.shrink(1.0));
                            }
                        }
                        ui.painter().rect_stroke(rect, 3.0, Stroke::new(1.0, EDGE), egui::StrokeKind::Inside);
                        let key = if kind == bm_core::assets::AssetKind::Icon { "Shift+I" } else { "Shift+T" };
                        if resp.on_hover_text(format!("Choose ({key})")).clicked() {
                            self.picker.show(kind);
                        }
                        ui.vertical(|ui| {
                            let name = if kind == bm_core::assets::AssetKind::Terrain && self.terrain_mix.len() > 1 {
                                format!("Random mix of {}", self.terrain_mix.len())
                            } else if let (bm_core::assets::AssetKind::Icon, Some(p)) = (kind, &self.icon_preset) {
                                format!("{p} (random): {}", self.asset_name(id))
                            } else {
                                self.asset_name(id)
                            };
                            ui.label(egui::RichText::new(name).small());
                            ui.label(egui::RichText::new(format!("{key}: choose another")).small().weak());
                        });
                    });
                    if kind == bm_core::assets::AssetKind::Terrain && matches!(tool, Tool::Floor | Tool::Fill | Tool::Rect | Tool::Replace) {
                        self.mix_ui(ui);
                    }
                    if tool == Tool::Icon {
                        self.icon_preset_ui(ui);
                    }
                }
                self.canvas.tool_options(ui);
                // With a patch picked, its own panel below is the one that changes the look, so
                // a change only reaches that patch unless asked for everywhere.
                if matches!(tool, Tool::Floor | Tool::Fill | Tool::Rect | Tool::Wall) && self.canvas.selected_patch.is_none() {
                    self.terrain_look_ui(ui);
                }
                if let (Some(doc), true) = (&mut self.doc, self.canvas.selected_icon.is_some()) {
                    ui.separator();
                    if self.canvas.selection_ui(ui, &mut doc.map, &mut doc.history) {
                        doc.dirty = true;
                    }
                }
                if let (Some(doc), Some((ap, ax, ay, aw, ah)), Tool::Select) = (&self.doc, self.canvas.area, tool) {
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.heading("Area");
                        if ui.small_button("Let go").on_hover_text("Or click an empty spot").clicked() {
                            self.canvas.area = None;
                        }
                    });
                    ui.label(egui::RichText::new(format!("{aw} × {ah} squares")).small());
                    ui.horizontal(|ui| {
                        ui.label("Name");
                        ui.add(egui::TextEdit::singleline(&mut self.canvas.area_name).desired_width(140.0));
                    });
                    let make = ui
                        .button("Make a room from it")
                        .on_hover_text("Copies the floors, heights, walls, windows, patches and icons in the area into a new room of the room library, where you can edit it and add it to schemes or place it on maps.")
                        .clicked();
                    if make {
                        if let Some(plane) = doc.map.planes.get(ap) {
                            let mut map = doc.map.clone();
                            map.planes = vec![plane.crop(ax, ay, aw, ah)];
                            map.references.clear();
                            let name = self.canvas.area_name.trim();
                            let room = bm_core::scheme::Room {
                                name: if name.is_empty() { "New room".into() } else { name.to_string() },
                                rarity: bm_core::scheme::Rarity::Common,
                                unique: false,
                                rotate: true,
                                map,
                                markers: Vec::new(),
                            };
                            match self.room_lib.add(&room) {
                                Ok(_) => {
                                    self.room_lib.open = true;
                                    self.canvas.area = None;
                                }
                                Err(e) => self.message = Some(format!("Could not make the room: {e}")),
                            }
                        }
                    }
                }
                if let (Some(doc), true) = (&mut self.doc, self.canvas.selected_height.is_some() && tool == Tool::Elevation) {
                    ui.separator();
                    if self.canvas.height_patch_ui(ui, &mut doc.map, &mut doc.history) {
                        doc.dirty = true;
                    }
                }
                if let (Some(doc), true) = (&mut self.doc, self.canvas.selected_patch.is_some()) {
                    ui.separator();
                    let assets = &self.assets;
                    let ids: Vec<Option<u32>> = (0..doc.map.terrain_palette.len() as u16).map(|t| self.canvas.terrain_asset(t)).collect();
                    let info = |t: u16| {
                        let a = ids.get(t as usize).copied().flatten().and_then(|id| assets.get(id as usize));
                        let name = a.map_or_else(|| "terrain".to_string(), |a| a.name.clone());
                        let look = match a.map(|a| &a.attrs) {
                            Some(Attrs::Terrain(l)) => (l.straightness, l.fuzziness, l.spacing, l.black_border, l.casts_no_shadow),
                            _ => (1.0, 2.0, 1.0, false, false),
                        };
                        (name, look)
                    };
                    let turn = self.canvas.terrain_turn;
                    let replace_with = self
                        .active_terrain
                        .and_then(|id| assets.get(id as usize))
                        .map(|a| (bm_core::map::AssetRef { turn, ..bm_core::library::asset_ref(a) }, a.name.clone()));
                    let (changed, global) = self.canvas.patch_ui(ui, &mut doc.map, &mut doc.history, &info, replace_with);
                    if changed {
                        doc.dirty = true;
                    }
                    // A new whole-map look for a terrain: saved in the settings, as in "Terrain look".
                    if let Some((id, (st, fz, sp, bb, ns))) = global.and_then(|(t, v)| ids.get(t as usize).copied().flatten().map(|id| (id, v))) {
                        if let Some(Attrs::Terrain(a)) = self.assets.get_mut(id as usize).map(|a| &mut a.attrs) {
                            (a.straightness, a.fuzziness, a.spacing, a.black_border, a.casts_no_shadow) = (st, fz, sp, bb, ns);
                        }
                        let key = override_key(&self.settings.roots, &self.assets[id as usize]);
                        self.settings.overrides.insert(key, self.assets[id as usize].attrs.clone());
                        self.settings.save();
                    }
                }
                ui.add_space(4.0);
                let hint = |t: &str| egui::RichText::new(t).size(11.5).color(Color32::from_gray(195));
                for h in tool.hints() {
                    ui.label(hint(h));
                }
                ui.label(hint("F1: all shortcuts · Esc: menu · F11: hide"));
            });
        });
    }

    /// How the chosen terrain's borders look. Saved in the app's settings (the image files and
    /// their names are never changed).
    fn terrain_look_ui(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.active_terrain else { return };
        let Some(asset) = self.assets.get_mut(id as usize) else { return };
        let fence = bm_core::fence::is_strip_path(&asset.rel_path);
        let Attrs::Terrain(t) = &mut asset.attrs else { return };
        let mut changed = false;
        if fence {
            egui::CollapsingHeader::new(egui::RichText::new("Fence look").color(BAR_TEXT))
                .id_salt("fence_look")
                .default_open(true)
                .show_unindented(ui, |ui| {
                    changed |= crate::picker::fence_size_ui(ui, &mut t.fence_size, 70.0);
                });
        } else {
        egui::CollapsingHeader::new(egui::RichText::new("Terrain look").color(BAR_TEXT))
            .id_salt("terrain_look")
            .default_open(true)
            .show_unindented(ui, |ui| {
                use crate::picker::{level_ui, spacing_ui, BLEND_NAMES, EDGE_NAMES};
                changed |= level_ui(ui, "Edges", "How rough its borders with other floors and heights are. Where two floors meet, the straighter one decides, so two straight floors always meet in a straight line", &mut t.straightness, EDGE_NAMES, 78.0);
                changed |= spacing_ui(ui, &mut t.spacing, 78.0);
                changed |= level_ui(ui, "Blend", "How softly it fades into neighbouring floors. Where two floors meet, the softer one decides, unless either is Crisp (then the line stays almost sharp). A blend never reaches past the neighbouring square", &mut t.fuzziness, BLEND_NAMES, 78.0);
                changed |= crate::picker::px_per_square_ui(ui, &mut t.px_per_square);
                ui.horizontal_wrapped(|ui| {
                    changed |= ui.checkbox(&mut t.black_border, "Black border").changed();
                    changed |= ui.checkbox(&mut t.casts_no_shadow, "No shadow").on_hover_text("Casts no shadow when higher than its neighbours").changed();
                    changed |= ui
                        .checkbox(&mut t.turn_on_vertical_walls, "Turn on vertical walls")
                        .on_hover_text("As a wall, vertical walls show the picture turned a quarter, so planks or rows of stones run along every wall")
                        .changed();
                });
            });
        }
        if changed {
            let key = override_key(&self.settings.roots, &self.assets[id as usize]);
            self.settings.overrides.insert(key, self.assets[id as usize].attrs.clone());
            self.settings.save();
        }
        if !fence {
            self.rules_ui(ui, id);
        }
    }

    /// Borders with particular other terrains (or the terrains of a saved mix) that look their
    /// own way. With a random mix in use, they are set for every terrain of the mix.
    fn rules_ui(&mut self, ui: &mut egui::Ui, id: u32) {
        use bm_core::assets::{AssetKind, PairRule};
        use crate::picker::{level_ui, spacing_ui, BLEND_NAMES, EDGE_NAMES};
        let members: Vec<u32> = if self.terrain_mix.len() > 1 { self.terrain_mix.clone() } else { vec![id] };
        let Attrs::Terrain(base) = self.assets[id as usize].attrs.clone() else { return };
        let mut rules = base.rules.clone();
        let names: Vec<String> = rules
            .iter()
            .map(|r| match r.other.strip_prefix("mix:") {
                Some(m) => format!("Mix: {m}"),
                None => self.asset_by_key(&r.other).map_or_else(|| "(not in the library)".to_string(), |o| self.assets[o as usize].name.clone()),
            })
            .collect();
        // What a rule can be made for: the terrains on this map, and the saved mixes.
        let mut choices: Vec<(String, String)> = Vec::new();
        if let Some(doc) = &self.doc {
            for r in &doc.map.terrain_palette {
                if let Some(o) = self.index.find(AssetKind::Terrain, r) {
                    let a = &self.assets[o as usize];
                    let key = override_key(&self.settings.roots, a);
                    if !members.contains(&o) && !bm_core::fence::is_strip_path(&a.rel_path) && !choices.iter().any(|c| c.0 == key) {
                        choices.push((key, a.name.clone()));
                    }
                }
            }
        }
        choices.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
        for m in self.settings.mixes.keys() {
            choices.push((format!("mix:{m}"), format!("Mix: {m}")));
        }
        choices.retain(|c| !rules.iter().any(|r| r.other == c.0));
        let mut changed = false;
        let mut remove = None;
        egui::CollapsingHeader::new(egui::RichText::new(format!("Rules with other terrains ({})", rules.len())).color(BAR_TEXT))
            .id_salt("pair_rules")
            .show_unindented(ui, |ui| {
                ui.label(
                    egui::RichText::new(if members.len() > 1 {
                        "How every terrain of the mix meets these, in place of the usual. Everything else stays as set above."
                    } else {
                        "How this terrain meets these, in place of the usual. Everything else stays as set above."
                    })
                    .small()
                    .weak(),
                );
                for (k, r) in rules.iter_mut().enumerate() {
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("With {}", names[k])).strong());
                        if ui.small_button("Remove").clicked() {
                            remove = Some(k);
                        }
                    });
                    ui.push_id(("rule", k), |ui| {
                        changed |= level_ui(ui, "Edges", "How rough the border between the two is", &mut r.straightness, EDGE_NAMES, 78.0);
                        changed |= spacing_ui(ui, &mut r.spacing, 78.0);
                        changed |= level_ui(ui, "Blend", "How softly the two fade into each other", &mut r.fuzziness, BLEND_NAMES, 78.0);
                    });
                }
                if !choices.is_empty() {
                    ui.separator();
                    egui::ComboBox::from_id_salt("add_rule").selected_text("Add a rule for…").width(200.0).show_ui(ui, |ui| {
                        for (key, name) in &choices {
                            if ui.selectable_label(false, name).clicked() {
                                rules.push(PairRule { other: key.clone(), straightness: base.straightness, spacing: base.spacing, fuzziness: base.fuzziness });
                                changed = true;
                            }
                        }
                    });
                } else if rules.is_empty() {
                    ui.label(egui::RichText::new("Paint other terrains on the map (or save a mix) to make rules for them.").small().weak());
                }
            });
        if let Some(k) = remove {
            rules.remove(k);
            changed = true;
        }
        if changed {
            for m in members {
                if let Some(Attrs::Terrain(t)) = self.assets.get_mut(m as usize).map(|a| &mut a.attrs) {
                    t.rules = rules.clone();
                }
                let key = override_key(&self.settings.roots, &self.assets[m as usize]);
                self.settings.overrides.insert(key, self.assets[m as usize].attrs.clone());
            }
            self.settings.save();
        }
    }

    /// Right column of tool buttons.
    fn tool_column(&mut self, ctx: &egui::Context) {
        egui::Area::new(Id::unique("tool_column")).order(Order::Middle).anchor(Align2::RIGHT_TOP, vec2(-8.0, 8.0)).show(ctx, |ui| {
            glass().show(ui, |ui| {
                ui.set_width(150.0);
                let wide = |ui: &mut egui::Ui, text: String, selected: bool| {
                    ui.add_sized(vec2(150.0, 24.0), egui::Button::new(text).selected(selected))
                };
                if wide(ui, "Menu   Esc".into(), false).clicked() {
                    self.menu_open = true;
                }
                ui.add_space(4.0);
                if self.canvas.tool == Tool::Markers && self.canvas.markers.is_none() {
                    self.canvas.tool = Tool::Floor;
                }
                for (t, name, key) in Tool::ALL {
                    if t == Tool::Markers && self.canvas.markers.is_none() {
                        continue;
                    }
                    if wide(ui, format!("{name}   {key}"), self.canvas.tool == t).clicked() {
                        if t == Tool::Icon && self.active_icon.is_none() {
                            self.picker.show(bm_core::assets::AssetKind::Icon);
                        }
                        self.canvas.tool = t;
                    }
                }
                ui.add_space(4.0);
                if wide(ui, "Choose terrain   Shift+T".into(), false).clicked() {
                    self.picker.show(bm_core::assets::AssetKind::Terrain);
                }
                if wide(ui, "Choose icon   Shift+I".into(), false).on_hover_text("Or press I twice (Ctrl+I works too)").clicked() {
                    self.picker.show(bm_core::assets::AssetKind::Icon);
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for b in BRUSH_SIZES {
                        if ui.add_sized(vec2(28.0, 20.0), egui::Button::new(b.to_string()).selected(self.canvas.brush == b)).on_hover_text("Brush size").clicked() {
                            self.canvas.brush = b;
                        }
                    }
                });
                ui.checkbox(&mut self.canvas.show_grid, "Grid (Shift+G)");
            });
        });
    }

    /// Plane tabs at the top centre.
    fn plane_tabs(&mut self, ctx: &egui::Context) {
        let Some(doc) = &mut self.doc else { return };
        egui::Area::new(Id::unique("plane_tabs")).order(Order::Middle).anchor(Align2::CENTER_TOP, vec2(0.0, 8.0)).show(ctx, |ui| {
            glass().inner_margin(4).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut delete = None;
                    for i in 0..doc.map.planes.len() {
                        let name = doc.map.planes[i].name.clone();
                        let resp = ui
                            .add(egui::Button::new(&name).selected(i == self.canvas.plane))
                            .on_hover_text("Planes are separate levels, e.g. floors of a building. Right-click to rename or delete.");
                        if resp.clicked() && i != self.canvas.plane {
                            self.canvas.plane = i;
                            self.canvas.selected_icon = None;
                        }
                        resp.context_menu(|ui| {
                            let text = self.renaming_plane.get_or_insert_with(|| name.clone());
                            ui.label("Name");
                            ui.text_edit_singleline(text);
                            if ui.button("Rename").clicked() {
                                if let Some(t) = self.renaming_plane.take() {
                                    doc.history.record(i, &doc.map.planes[i]);
                                    doc.map.planes[i].name = t;
                                    doc.dirty = true;
                                }
                                ui.close();
                            }
                            if doc.map.planes.len() > 1 && ui.button("Delete plane").clicked() {
                                delete = Some(i);
                                ui.close();
                            }
                        });
                    }
                    if ui.button("+").on_hover_text("Add a plane").clicked() {
                        let base = &doc.map.planes[self.canvas.plane];
                        let n = doc.map.planes.len() + 1;
                        let plane = Plane::new(&format!("Level {n}"), base.width, base.height, NONE);
                        doc.history.record_map(&doc.map);
                        doc.map.planes.push(plane);
                        self.canvas.plane = doc.map.planes.len() - 1;
                        self.canvas.selected_icon = None;
                        doc.dirty = true;
                    }
                    if let Some(i) = delete {
                        doc.history.record_map(&doc.map);
                        doc.map.planes.remove(i);
                        self.canvas.plane = self.canvas.plane.min(doc.map.planes.len() - 1);
                        self.canvas.selected_icon = None;
                        doc.dirty = true;
                    }
                });
            });
        });
    }

    /// Small status line at the bottom left; only shows what matters right now.
    fn status_line(&mut self, ctx: &egui::Context) {
        let mut parts: Vec<(String, Option<Color32>)> = Vec::new();
        if let Some((x, y, h)) = self.hover {
            parts.push((format!("{x}, {y}  height {h:+}"), None));
        }
        let missing = self.canvas.missing_count();
        if missing > 0 && self.scan_rx.is_none() && self.doc.is_some() {
            parts.push((format!("{missing} images not found"), Some(Color32::from_rgb(230, 120, 140))));
        }
        let busy = self.scan_rx.is_some() || self.thumbs.pending() > 0 || self.terrain_tex.loading() || self.icon_tex.loading();
        if self.scan_rx.is_some() {
            parts.push(("indexing library…".into(), None));
        }
        if let Some(t) = &self.keep.status {
            parts.push((t.clone(), Some(Color32::from_rgb(240, 140, 120))));
        } else if let (Some(t), true) = (self.keep.last_ok, self.settings.autosave) {
            parts.push((format!("autosaved {}", crate::safekeeping::ago(t)), None));
        }
        if self.doc.is_some() {
            let mb = (self.terrain_tex.used_bytes() + self.icon_tex.used_bytes()) as f32 / (1024.0 * 1024.0);
            parts.push((format!("textures {mb:.0} / {} MB", self.settings.texture_budget_mb), None));
        }
        if parts.is_empty() && !busy {
            return;
        }
        let mut open_missing = false;
        egui::Area::new(Id::unique("status_line")).order(Order::Middle).anchor(Align2::LEFT_BOTTOM, vec2(8.0, -8.0)).show(ctx, |ui| {
            glass().inner_margin(5).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if busy {
                        ui.spinner();
                    }
                    for (i, (t, c)) in parts.iter().enumerate() {
                        if i > 0 {
                            ui.label(egui::RichText::new("·").weak());
                        }
                        let rt = egui::RichText::new(t).small();
                        match c {
                            Some(c) => {
                                if ui.add(egui::Label::new(rt.color(*c).underline()).sense(egui::Sense::click())).on_hover_text("Show and replace them").clicked() {
                                    open_missing = true;
                                }
                            }
                            None => {
                                ui.label(rt);
                            }
                        }
                    }
                });
            });
        });
        if open_missing {
            self.missing.open = true;
        }
    }

    fn picked(&mut self, id: u32) {
        let Some(a) = self.assets.get(id as usize) else { return };
        match &a.attrs {
            Attrs::Terrain(t) => {
                let _ = t;
                self.active_terrain = Some(id);
                self.terrain_mix.clear();
                if matches!(self.canvas.tool, Tool::Icon | Tool::Select | Tool::Elevation) {
                    self.canvas.tool = Tool::Floor;
                }
            }
            Attrs::Icon(_) => {
                self.icon_preset = None;
                self.icon_group.clear();
                self.hold_icon(id);
            }
        }
    }

    /// Puts icon `id` in hand, at the size it was last placed at.
    fn hold_icon(&mut self, id: u32) {
        let Some(a) = self.assets.get(id as usize) else { return };
        match &a.attrs {
            Attrs::Terrain(_) => {}
            Attrs::Icon(_) => {
                self.active_icon = Some(id);
                self.canvas.tool = Tool::Icon;
                // The size it was last placed at, like Floorplan Generator does.
                self.canvas.ghost_scale = self.settings.icon_sizes.get(&override_key(&self.settings.roots, a)).copied();
                self.canvas.ghost_vary = 1.0;
                self.canvas.ghost_stretch = (1.0, 1.0);
                self.canvas.selected_icon = None;
            }
        }
    }

    /// Maps from before solid wall squares were marked: squares of terrains that were walls
    /// become solid squares (once the library is known).
    fn upgrade_solid(&self, map: &mut Map) {
        if map.version >= 2 || self.scan_rx.is_some() {
            return;
        }
        let (index, assets) = (&self.index, &self.assets);
        map.upgrade_solid(|r| {
            index.find(bm_core::assets::AssetKind::Terrain, r).and_then(|id| assets.get(id as usize)).is_some_and(|a| matches!(&a.attrs, Attrs::Terrain(t) if t.wall))
        });
    }

    /// Converts open maps and rooms from before solid wall squares were marked, once the library
    /// has been scanned.
    fn upgrade_open_maps(&mut self) {
        if self.scan_rx.is_some() {
            return;
        }
        if let Some(mut doc) = self.doc.take() {
            self.upgrade_solid(&mut doc.map);
            self.doc = Some(doc);
        }
        if let Some(mut g) = self.generator.take() {
            for r in &mut g.scheme.rooms {
                self.upgrade_solid(&mut r.map);
            }
            self.generator = Some(g);
        }
        let mut lib = std::mem::take(self.room_lib.entries_mut());
        for e in &mut lib {
            self.upgrade_solid(&mut e.room.map);
        }
        *self.room_lib.entries_mut() = lib;
    }

    /// Makes a room follow the mouse, to be put down on the open map.
    fn start_placing(&mut self, r: bm_core::scheme::Room) {
        if self.doc.is_none() {
            self.message = Some("Open or make a map first, then put the room on it.".into());
            return;
        }
        if r.map.planes.is_empty() {
            return;
        }
        let mut r = r;
        self.upgrade_solid(&mut r.map);
        let mut pl = crate::place::Placing::new(r.name, r.map);
        pl.clear = self.canvas.place_clear;
        self.canvas.placing = Some(pl);
    }

    /// Esc, T, I, F1, F11. Esc closes the topmost thing that is open, or opens the menu.
    fn global_keys(&mut self, ctx: &egui::Context) {
        let modal = self.new_dialog.is_some() || self.confirm.is_some() || self.message.is_some();
        let typing = ctx.egui_wants_keyboard_input();
        let picker_was_open = self.picker.open.is_some();
        let (esc, f1, f11, t, shift_t, i, ctrl_i) = ctx.input_mut(|inp| {
            let plain = !inp.modifiers.ctrl && !inp.modifiers.command && !inp.modifiers.alt && !inp.modifiers.shift;
            let shift = inp.modifiers.shift && !inp.modifiers.ctrl && !inp.modifiers.command && !inp.modifiers.alt;
            (
                inp.consume_key(Modifiers::NONE, Key::Escape),
                inp.consume_key(Modifiers::NONE, Key::F1),
                inp.consume_key(Modifiers::NONE, Key::F11),
                plain && !typing && inp.key_pressed(Key::T),
                shift && !typing && inp.key_pressed(Key::T),
                plain && !typing && inp.key_pressed(Key::I),
                inp.consume_key(Modifiers::COMMAND, Key::I) || (shift && !typing && inp.key_pressed(Key::I)),
            )
        });
        if esc {
            if self.canvas.cancel_chance_box() {
                // The % box closes first.
            } else if self.canvas.placing.is_some() {
                self.canvas.placing = None;
            } else if self.picker.editing.is_some() {
                self.picker.editing = None;
            } else if self.picker.open.is_some() {
                self.picker.close();
            } else if self.help_open {
                self.help_open = false;
            } else if self.missing.open {
                self.missing.open = false;
            } else if self.menu_open {
                self.menu_open = false;
            } else if modal {
                self.new_dialog = None;
                self.confirm = None;
                self.message = None;
            } else if self.canvas.selected_icon.is_some() {
                self.canvas.selected_icon = None;
            } else {
                self.menu_open = true;
            }
        }
        if modal {
            return;
        }
        if f1 {
            self.help_open = !self.help_open;
        }
        if f11 {
            self.hide_ui = !self.hide_ui;
        }
        if self.picker.open.is_none() && !self.menu_open {
            if shift_t {
                self.picker.show(bm_core::assets::AssetKind::Terrain);
            } else if t {
                // T: the Terrain tool. Pressed again (or with no terrain chosen yet): choose one.
                if self.canvas.tool == Tool::Floor || self.active_terrain.is_none() {
                    self.picker.show(bm_core::assets::AssetKind::Terrain);
                }
                if self.doc.is_some() {
                    self.canvas.tool = Tool::Floor;
                }
            } else if ctrl_i {
                self.picker.show(bm_core::assets::AssetKind::Icon);
            } else if i {
                // I: the Icons tool. Pressed again (or with no map open): choose an icon.
                if self.canvas.tool == Tool::Icon || self.doc.is_none() {
                    self.picker.show(bm_core::assets::AssetKind::Icon);
                }
                if self.doc.is_some() {
                    self.canvas.tool = Tool::Icon;
                }
            }
        }
        // The key that opened a picker is not typed into its search box (its letter can come in
        // the same frame or the next one).
        if self.picker.open.is_some() && !picker_was_open {
            self.eat_key_text = 2;
        }
        if self.eat_key_text > 0 {
            ctx.input_mut(|inp| inp.events.retain(|e| !matches!(e, egui::Event::Text(t) if t.eq_ignore_ascii_case("i") || t.eq_ignore_ascii_case("t"))));
            self.eat_key_text -= 1;
        }
    }

    /// Opens the "Resize" window for the open map or room.
    fn open_resize(&mut self) {
        if let Some(p) = self.doc.as_ref().and_then(|d| d.map.planes.first()) {
            let room = self.canvas.markers.is_some();
            self.resize_dialog = Some(ResizeDialog { width: p.width, height: p.height, anchor: (1, 1), fill: !room });
        }
    }

    /// The "Resize" window: a new size for the map (all its levels) or room, growing or
    /// shrinking on the sides away from the anchor.
    fn resize_window(&mut self, ctx: &egui::Context) {
        let (Some(d), Some(doc)) = (&mut self.resize_dialog, &mut self.doc) else { return };
        let Some(p0) = doc.map.planes.first() else { return };
        let (ow, oh) = (p0.width, p0.height);
        let room = self.canvas.markers.is_some();
        let terrain_name = self.active_terrain.and_then(|i| self.assets.get(i as usize)).map(|a| a.name.clone());
        let mut open = true;
        let mut apply = false;
        egui::Window::new(if room { "Resize room" } else { "Resize map" })
            .collapsible(false)
            .resizable(false)
            .frame(framed())
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(format!("Now {ow} × {oh} squares"));
                egui::Grid::new("resize").num_columns(2).show(ui, |ui| {
                    ui.label("Width");
                    ui.add(egui::DragValue::new(&mut d.width).range(1..=1000).suffix(" squares"));
                    ui.end_row();
                    ui.label("Height");
                    ui.add(egui::DragValue::new(&mut d.height).range(1..=1000).suffix(" squares"));
                    ui.end_row();
                });
                ui.add_space(4.0);
                ui.label("Keep in place (squares are added or taken away on the other sides):");
                egui::Grid::new("anchor").spacing(egui::vec2(2.0, 2.0)).show(ui, |ui| {
                    for ay in 0..3u8 {
                        for ax in 0..3u8 {
                            let on = d.anchor == (ax, ay);
                            let r = ui.add_sized([28.0, 24.0], egui::Button::new("").selected(on));
                            if r.clicked() {
                                d.anchor = (ax, ay);
                            }
                            // The anchor as a square, its neighbours as arrows pointing away
                            // from it (where the squares are added).
                            let c = r.rect.center();
                            let col = ui.visuals().text_color();
                            let dir = egui::vec2(ax as f32 - d.anchor.0 as f32, ay as f32 - d.anchor.1 as f32);
                            if on {
                                ui.painter().rect_filled(egui::Rect::from_center_size(c, egui::vec2(9.0, 9.0)), 1.0, col);
                            } else if dir.x.abs() <= 1.0 && dir.y.abs() <= 1.0 {
                                let v = dir.normalized() * 8.0;
                                ui.painter().arrow(c - v * 0.6, v * 1.2, egui::Stroke::new(1.5, col));
                            }
                        }
                        ui.end_row();
                    }
                });
                ui.add_space(4.0);
                let grows = d.width > ow || d.height > oh;
                ui.add_enabled_ui(grows && terrain_name.is_some(), |ui| {
                    let text = match &terrain_name {
                        Some(n) => format!("Fill new squares with {n}"),
                        None => "Fill new squares (choose a terrain first)".to_string(),
                    };
                    ui.checkbox(&mut d.fill, text)
                        .on_hover_text(if room { "Left empty, new squares are not part of the room" } else { "Left empty, new squares show as blank" });
                });
                if d.width < ow || d.height < oh {
                    ui.label(egui::RichText::new("Squares taken away lose what is on them (Ctrl+Z brings them back).").small().color(Color32::from_rgb(230, 190, 120)));
                }
                ui.add_space(4.0);
                apply = ui.add_enabled((d.width, d.height) != (ow, oh), egui::Button::new("Resize")).clicked();
            });
        if apply {
            let (w, h) = (d.width, d.height);
            // Where the new top-left square lies on the old map.
            let off = |grow: i64, a: u8| -> i32 { (-(grow * a as i64) / 2) as i32 };
            let (x0, y0) = (off(w as i64 - ow as i64, d.anchor.0), off(h as i64 - oh as i64, d.anchor.1));
            let fill = if d.fill { self.active_terrain.and_then(|i| self.assets.get(i as usize)).map(asset_ref) } else { None };
            doc.history.record_map(&doc.map);
            let fill = fill.map(|r| doc.map.terrain_index(r));
            for plane in &mut doc.map.planes {
                let (pw, ph) = (plane.width as i32, plane.height as i32);
                let mut np = plane.reframe(x0, y0, w, h);
                if let Some(t) = fill {
                    for y in 0..h as i32 {
                        for x in 0..w as i32 {
                            let (sx, sy) = (x + x0, y + y0);
                            if sx < 0 || sy < 0 || sx >= pw || sy >= ph {
                                np.set_floor(x, y, t);
                            }
                        }
                    }
                }
                *plane = np;
            }
            for r in &mut doc.map.references {
                r.x -= x0 as f32;
                r.y -= y0 as f32;
            }
            let before = self.canvas.markers.clone().unwrap_or_default();
            if let Some(ms) = &mut self.canvas.markers {
                *ms = ms
                    .iter()
                    .filter_map(|m| {
                        let (x, y) = (m.x as i32 - x0, m.y as i32 - y0);
                        (x >= 0 && y >= 0 && x < w as i32 && y < h as i32).then_some(bm_core::scheme::Marker { x: x as u32, y: y as u32, ..*m })
                    })
                    .collect();
                // Older key steps would not fit the new size.
                self.canvas.keys.forget_undo();
            }
            let after = self.canvas.markers.clone().unwrap_or_default();
            doc.resizes.push(Resized { before: ((ow, oh), before), after: ((w, h), after) });
            doc.unresized.clear();
            doc.dirty = true;
            self.canvas.selected_icon = None;
            self.canvas.area = None;
            self.canvas.palette_changed();
            self.resize_dialog = None;
        } else if !open {
            self.resize_dialog = None;
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(d) = &mut self.new_dialog {
            let mut open = true;
            let mut create = false;
            egui::Window::new("New map").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO).open(&mut open).show(ctx, |ui| {
                egui::Grid::new("newmap").num_columns(2).show(ui, |ui| {
                    ui.label("Width (squares)");
                    ui.add(egui::DragValue::new(&mut d.width).range(1..=1000));
                    ui.end_row();
                    ui.label("Height (squares)");
                    ui.add(egui::DragValue::new(&mut d.height).range(1..=1000));
                    ui.end_row();
                });
                let base = self.active_terrain.and_then(|i| self.assets.get(i as usize));
                ui.label(match base {
                    Some(a) => format!("Filled with: {}", a.name),
                    None => "Empty. Choose a terrain first to fill the map with it.".into(),
                });
                if ui.button("Choose terrain…  (Shift+T)").clicked() {
                    self.picker.show(bm_core::assets::AssetKind::Terrain);
                }
                create = ui.button("Create").clicked();
            });
            if create {
                let base = self.active_terrain.and_then(|i| self.assets.get(i as usize)).map(asset_ref);
                let map = Map::new(d.width, d.height, base);
                self.new_dialog = None;
                self.set_doc(map, None);
            } else if !open {
                self.new_dialog = None;
            }
        }
        if let Some(p) = self.confirm.clone() {
            egui::Window::new("Unsaved changes").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO).show(ctx, |ui| {
                let quitting = matches!(p, Pending::Quit);
                ui.label(if quitting && self.scheme_dirty() && !self.dirty() {
                    "The scheme has changes that are not saved."
                } else if quitting && self.scheme_dirty() {
                    "The map and the scheme have changes that are not saved."
                } else {
                    "This map has changes that are not saved."
                });
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        self.confirm = None;
                        let map_ok = !self.dirty() || self.save(false);
                        let scheme_ok = !quitting || !self.scheme_dirty() || self.save_scheme(false);
                        if map_ok && scheme_ok {
                            self.run(p.clone());
                        }
                    }
                    if ui.button("Don't save").clicked() {
                        self.confirm = None;
                        if let Some(d) = &mut self.doc {
                            d.dirty = false;
                        }
                        if quitting {
                            if let Some(g) = &mut self.generator {
                                g.dirty = false;
                            }
                        }
                        self.run(p.clone());
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm = None;
                    }
                });
            });
        }
        if let Some(m) = self.notice.clone() {
            egui::Window::new("Note").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO).show(ctx, |ui| {
                ui.set_max_width(460.0);
                ui.label(m);
                if ui.button("OK").clicked() {
                    self.notice = None;
                }
            });
        }
        if let Some(m) = self.message.clone() {
            egui::Window::new("Problem").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO).show(ctx, |ui| {
                ui.label(m);
                if ui.button("OK").clicked() {
                    self.message = None;
                }
            });
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let title = match &self.doc {
            None => "Battlemap Generator".to_string(),
            Some(d) => {
                let name = d.path.as_ref().and_then(|p| p.file_name()).map_or_else(
                    || d.imported_from.as_ref().map_or("Untitled".into(), |n| format!("{n} (imported)")),
                    |n| n.to_string_lossy().into_owned(),
                );
                format!("{}{} - Battlemap Generator", if d.dirty { "*" } else { "" }, name)
            }
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}

/// A heading bar inside menus.
fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(6.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 2.0, crate::picker::BAR);
    ui.painter().text(rect.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, title, egui::FontId::proportional(14.0), BAR_TEXT);
    ui.add_space(2.0);
}

impl eframe::App for BattlemapApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if let Some(rx) = &self.packing {
            match rx.try_recv() {
                Ok(r) => {
                    self.packing = None;
                    match r {
                        Ok((n, p)) => {
                            let mb = std::fs::metadata(&p).map_or(0.0, |m| m.len() as f64 / 1e6);
                            self.notice = Some(format!("Packed the map with {n} pictures ({mb:.0} MB) into {}.", p.display()));
                        }
                        Err(e) => self.message = Some(e),
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => ui.ctx().request_repaint_after(std::time::Duration::from_millis(200)),
                Err(_) => self.packing = None,
            }
        }
        // A problem anywhere in the frame is caught: the work is rescued into the backups
        // folder and the app keeps going (the user is told, and can save).
        if let Err(problem) = crate::guarded(|| self.frame(ui, frame)) {
            let saved = self.rescue();
            let mut text = String::from("Something went wrong inside the app");
            if !problem.is_empty() {
                text.push_str(&format!(":\n{problem}"));
            }
            if saved.is_empty() {
                text.push_str("\n\nThere were no unsaved changes to rescue.");
            } else {
                text.push_str("\n\nYour unsaved work was copied to the backups folder (Menu > Autosave and backups). It is best to save now (Save as… to a new file to be safe) and restart the app.");
            }
            text.push_str(&format!("\n\nDetails are in:\n{}", crate::log_path().display()));
            self.message = Some(text);
            // Leave anything half-done behind.
            self.canvas.placing = None;
            self.export_job = None;
            ui.ctx().request_repaint();
        }
    }
}

impl BattlemapApp {
    fn frame(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let every = self.settings.autosave.then(|| std::time::Duration::from_secs(self.settings.autosave_minutes.max(1) as u64 * 60));
        // For testing the safety net: with BATTLEMAP_TEST_CRASH set, F12 causes a deliberate problem.
        if std::env::var_os("BATTLEMAP_TEST_CRASH").is_some() && ctx.input(|i| i.key_pressed(egui::Key::F12)) {
            panic!("deliberate test problem (F12 with BATTLEMAP_TEST_CRASH set)");
        }
        // Wake up now and then even when nothing happens, so autosave and the session note
        // keep going while the app sits idle.
        ctx.request_repaint_after(std::time::Duration::from_secs(10));
        if self.keep.tick(every) {
            let work = self.unsaved_work();
            self.keep.autosave_work(work);
        }
        if !crate::STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            crate::mark_started();
        }
        self.poll_scan(&ctx);
        self.upgrade_open_maps();
        self.thumbs.begin_frame(&ctx);
        self.terrain_tex.begin_frame(&ctx);
        self.icon_tex.begin_frame(&ctx);
        // Fence joint pieces still to be made for what is on screen.
        if crate::render::WANTED_NEW.swap(0, std::sync::atomic::Ordering::Relaxed) > 0 {
            ctx.request_repaint();
        }

        // Closing the window with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested()) && self.doc.as_ref().is_some_and(|d| d.library_room.is_some()) {
            self.store_room();
        }
        if ctx.input(|i| i.viewport().close_requested()) && (self.dirty() || self.scheme_dirty()) && !self.quit_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(Pending::Quit);
        }
        if self.quit_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.export_job.is_some() {
            self.export_frame(&ctx, ui);
            return;
        }
        self.global_keys(&ctx);
        let modal = self.new_dialog.is_some() || self.confirm.is_some() || self.message.is_some();
        if !modal {
            self.shortcuts(&ctx);
        }
        self.canvas.locked = modal || self.menu_open || self.help_open || self.picker.open.is_some() || self.missing.open;

        // The map fills the whole window; everything else floats over it.
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(Color32::from_gray(18))).show(ui, |ui| {
            let Some(doc) = &mut self.doc else { return };
            let mut env = Env {
                assets: &self.assets,
                roots: &self.settings.roots,
                index: &self.index,
                terrain_tex: &mut self.terrain_tex,
                icon_tex: &mut self.icon_tex,
                active_terrain: self.active_terrain,
                active_icon: self.active_icon,
                active_mix: &self.terrain_mix,
                mixes: &self.settings.mixes,
            };
            let out = self.canvas.ui(ui, &mut doc.map, &mut doc.history, &mut env);
            doc.dirty |= out.changed;
            if out.changed {
                doc.generated = false;
            }
            self.hover = out.hover;
            if self.canvas.show_grid != self.settings.show_grid {
                self.settings.show_grid = self.canvas.show_grid;
                self.settings.save();
            }
            let icons = (self.canvas.pick_by_pixels, &self.canvas.unit, self.canvas.measure, self.canvas.layer.clip_icons);
            if icons != (self.settings.pick_by_pixels, &self.settings.unit, self.settings.measure, self.settings.clip_icons) {
                self.settings.pick_by_pixels = self.canvas.pick_by_pixels;
                self.settings.clip_icons = self.canvas.layer.clip_icons;
                self.settings.unit = self.canvas.unit.clone();
                self.settings.measure = self.canvas.measure;
                self.settings.save();
            }
            if let Some(id) = out.picked_terrain {
                self.picked(id);
            }
            if out.drop_icon {
                self.active_icon = None;
                self.icon_preset = None;
            }
            if let Some(id) = out.picked_icon {
                // (Picked off the map: its stretch comes along, like its size.)
                let stretch = self.canvas.ghost_stretch;
                self.picked(id);
                if out.picked_scale.is_some() {
                    self.canvas.ghost_scale = out.picked_scale;
                    self.canvas.ghost_stretch = stretch;
                }
            }
            if let Some((id, scale)) = out.placed {
                if let Some(a) = self.assets.get(id as usize) {
                    let key = override_key(&self.settings.roots, a);
                    if self.settings.icon_sizes.get(&key) != Some(&scale) {
                        self.settings.icon_sizes.insert(key, scale);
                        self.settings.save();
                    }
                }
                // With a preset (or icons gathered for one) in use: the next one, at random.
                let next = match self.icon_preset.clone() {
                    Some(name) => self.pick_from_preset(&name, 0),
                    None if self.icon_group.len() > 1 => {
                        let k = self.roll(self.icon_group.len());
                        Some((self.icon_group[k], (100.0, 100.0)))
                    }
                    None => None,
                };
                if let Some((n, range)) = next {
                    self.hold_icon(n);
                    self.vary_size(range);
                }
            }
        });

        if self.doc.is_none() {
            self.start_screen(&ctx);
        } else if !self.hide_ui {
            self.info_panel(&ctx);
            self.tool_column(&ctx);
            self.plane_tabs(&ctx);
        }
        if let Some(doc) = &mut self.doc {
            if crate::reference::window(&ctx, framed(), &mut self.refs_open, &mut doc.map, &mut self.canvas) {
                doc.dirty = true;
            }
            let c = &mut self.canvas;
            // Key names belong to the open scheme; the key tools work on a copy.
            match &self.generator {
                Some(g) if c.keys.names != g.scheme.key_names => c.keys.names = g.scheme.key_names.clone(),
                None if !c.keys.names.is_empty() => c.keys.names.clear(),
                _ => {}
            }
            if let (false, crate::canvas::Tool::Markers, Some(ms)) = (self.hide_ui, c.tool, &mut c.markers) {
                let plane = doc.map.planes.get(c.plane);
                let size = plane.map_or((0, 0), |p| (p.width, p.height));
                let in_room = |x: u32, y: u32| plane.is_some_and(|p| x < p.width && y < p.height && p.floor_at(x, y) != NONE);
                if c.keys.window(&ctx, framed(), ms, &mut c.marker_number, &mut c.marker_kind, size, &in_room) {
                    doc.dirty = true;
                }
                if let Some(g) = &mut self.generator {
                    if c.keys.names != g.scheme.key_names {
                        g.scheme.key_names = c.keys.names.clone();
                        g.dirty = true;
                    }
                }
            }
        }
        if !self.hide_ui {
            self.status_line(&ctx);
        }
        self.picker.selected = [self.active_terrain, self.active_icon];
        self.picker.mix = self.terrain_mix.clone();
        self.picker.group = self.icon_group.clone();
        match self.picker.ui(&ctx, &mut self.assets, &self.settings.roots, &mut self.thumbs, &mut self.icon_tex, &mut self.terrain_tex) {
            Some(PickerEvent::Mixed(id)) => {
                if self.assets.get(id as usize).is_some_and(|a| a.kind == bm_core::assets::AssetKind::Icon) {
                    self.toggle_in_group(id);
                } else {
                    self.toggle_in_mix(id);
                }
            }
            Some(PickerEvent::Picked(id)) => {
                if let Some((kind, slot)) = self.missing.replacing.take() {
                    if let (Some(doc), Some(asset)) = (&mut self.doc, self.assets.get(id as usize)) {
                        if asset.kind == kind {
                            doc.history.record_map(&doc.map);
                            crate::missing::replace(&mut doc.map, kind, slot, asset, self.missing.size_factor());
                            doc.dirty = true;
                            self.canvas.library_changed();
                        }
                    }
                } else {
                    self.canvas.paint_level = None;
                    self.picked(id);
                }
            }
            Some(PickerEvent::OrderChanged) => {
                self.settings.folder_order = self.picker.order.clone();
                self.settings.save();
            }
            Some(PickerEvent::Changed(id)) => {
                if let Some(asset) = self.assets.get(id as usize) {
                    let key = override_key(&self.settings.roots, asset);
                    self.settings.overrides.insert(key, asset.attrs.clone());
                    self.settings.save();
                    self.canvas.library_changed();
                }
            }
            None => {}
        }
        // Closing the picker without choosing cancels a replacement.
        if self.missing.replacing.is_some() && self.picker.open.is_none() {
            self.missing.replacing = None;
        }
        self.missing.maybe_open(self.doc.as_ref().map(|d| &d.map), &self.index, self.scan_rx.is_none());
        if let Some(doc) = &mut self.doc {
            if self.missing.open && self.scan_rx.is_none() {
                let cache = directories::ProjectDirs::from("", "", "BattlemapGenerator")
                    .map(|d| d.cache_dir().join("fingerprints.json"))
                    .unwrap_or_else(|| std::env::temp_dir().join("BattlemapGenerator/fingerprints.json"));
                self.missing.start_search(&doc.map, &self.index, &self.assets, &self.settings.roots, cache);
            }
            if self.missing.poll(&mut doc.map, &self.index, &self.assets) {
                doc.dirty = true;
                self.canvas.library_changed();
            }
        }
        if let Some(doc) = &mut self.doc {
            match self.missing.ui(&ctx, &doc.map, &self.index, framed()) {
                Some(crate::missing::MissingAction::Replace(kind, _, name)) => {
                    let hint = crate::missing::search_hint(&name);
                    self.picker.show_for_replacement(kind, format!("Choose a replacement for \"{name}\"."), hint);
                }
                Some(crate::missing::MissingAction::RemoveIcons(slot)) => {
                    doc.history.record_map(&doc.map);
                    crate::missing::remove_icons(&mut doc.map, slot);
                    doc.dirty = true;
                }
                Some(crate::missing::MissingAction::AddFolder) => {
                    if let Some(path) = rfd::FileDialog::new().set_title("Floorplan Generator's data folder").pick_folder() {
                        if !self.settings.roots.iter().any(|r| r.path == path) {
                            self.settings.roots.push(LibraryRoot { path, kind: RootKind::Terrain });
                            self.missing.check_after_open();
                            self.rescan();
                        }
                    }
                }
                None => {}
            }
        }
        if let Some(doc) = &self.doc {
            let plane = &doc.map.planes[self.canvas.plane.min(doc.map.planes.len() - 1)];
            let name = doc
                .path
                .as_ref()
                .and_then(|p| p.file_stem())
                .map(|s| s.to_string_lossy().into_owned())
                .or_else(|| doc.imported_from.clone())
                .unwrap_or_else(|| "map".into());
            if let Some(crate::export::ExportWindowAction::Start(path)) = self.export_opts.ui(&ctx, framed(), (plane.width, plane.height), &name) {
                let (zoom, pan) = self.canvas.view();
                let restore = (zoom, pan, self.canvas.show_grid, self.hide_ui);
                let foundry = self.export_opts.foundry.then(|| {
                    let old = doc.map.version < 2;
                    let solid: Vec<bool> = doc
                        .map
                        .terrain_palette
                        .iter()
                        .map(|r| {
                            self.index
                                .find(bm_core::assets::AssetKind::Terrain, r)
                                .and_then(|id| self.assets.get(id as usize))
                                .is_some_and(|a| old && matches!(&a.attrs, bm_core::assets::Attrs::Terrain(t) if t.wall))
                        })
                        .collect();
                    let img = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let stem = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    bm_core::foundry::scene_json(plane, &solid, &stem, &img, self.export_opts.px_per_square)
                });
                match crate::export::ExportJob::new(path, &self.export_opts, (plane.width, plane.height), restore) {
                    Ok(mut job) => {
                        job.foundry = foundry;
                        self.export_job = Some(job);
                    }
                    Err(e) => self.message = Some(e),
                }
            }
        }
        let action = self.generator.as_mut().and_then(|g| g.ui(&ctx, framed()));
        match action {
            Some(SchemeAction::Generate(seed)) => {
                if self.doc.as_ref().is_some_and(|d| d.generated) {
                    self.generate(seed);
                } else {
                    self.request(Pending::Generate(seed));
                }
            }
            Some(SchemeAction::Edit(i)) => self.request(Pending::EditRoom(i)),
            Some(SchemeAction::CopyToLibrary(i)) => {
                self.store_room();
                if let Some(r) = self.generator.as_ref().and_then(|g| g.scheme.rooms.get(i)).cloned() {
                    match self.room_lib.add(&r) {
                        Ok(_) => {
                            self.room_lib.open = true;
                        }
                        Err(e) => self.message = Some(format!("Could not copy the room: {e}")),
                    }
                }
            }
            Some(SchemeAction::OpenLibrary) => self.room_lib.open = true,
            Some(SchemeAction::Place(i)) => {
                self.store_room();
                if let Some(r) = self.generator.as_ref().and_then(|g| g.scheme.rooms.get(i)).cloned() {
                    self.start_placing(r);
                }
            }
            Some(SchemeAction::DoneEditing) => self.leave_room(),
            Some(SchemeAction::Resize) => self.open_resize(),
            Some(SchemeAction::Save { save_as }) => {
                self.save_scheme(save_as);
            }
            Some(SchemeAction::Close) => {
                if let Some(d) = &mut self.doc {
                    if d.room.is_some() {
                        d.dirty = false;
                    }
                }
                self.leave_room();
                self.generator = None;
            }
            None => {}
        }
        let editing_lib = self.doc.as_ref().and_then(|d| d.library_room.clone());
        let folders = self.scheme_folders();
        let (assets, roots, index) = (&self.assets, &self.settings.roots, &self.index);
        let (terrain_tex, icon_tex, layer) = (&mut self.terrain_tex, &mut self.icon_tex, &mut self.room_preview);
        let mut preview = |painter: &egui::Painter, rect: egui::Rect, room: &bm_core::scheme::Room, changed: bool| {
            if changed {
                layer.invalidate();
            }
            let Some(plane) = room.map.planes.first() else { return };
            let (w, h) = (plane.width.max(1) as f32, plane.height.max(1) as f32);
            let z = (rect.width() / w).min(rect.height() / h);
            let origin = rect.center() - egui::vec2(w, h) * z * 0.5;
            let mut env = Env { assets, roots, index, terrain_tex: &mut *terrain_tex, icon_tex: &mut *icon_tex, active_terrain: None, active_icon: None, active_mix: &[], mixes: &self.settings.mixes };
            let (frame, range) = layer.draw_floors(painter, rect, &room.map, 0, &mut env, origin, z);
            layer.draw_icons_under_grid(painter, &room.map, 0, &mut env, origin, z, range);
            layer.draw_rest(painter, &frame, &room.map, 0, &mut env, origin, z, range);
            for m in room.markers.iter().filter(|m| m.kind != bm_core::scheme::MarkerKind::Blocked) {
                let c = origin + egui::vec2(m.x as f32 + 0.5, m.y as f32 + 0.5) * z;
                let col = crate::keys::key_color(m.number);
                painter.circle(c, (z * 0.3).clamp(3.0, 8.0), col, egui::Stroke::new(1.0, Color32::BLACK));
            }
        };
        match self.room_lib.ui(&ctx, framed(), self.generator.is_some(), editing_lib.as_deref(), &folders, &mut preview) {
            Some(crate::rooms::RoomAction::AddFolder(p)) => {
                if !self.settings.scheme_folders.contains(&p) {
                    self.settings.scheme_folders.push(p);
                    self.settings.save();
                }
            }
            Some(crate::rooms::RoomAction::OpenScheme(p)) => self.open_map(p),
            Some(crate::rooms::RoomAction::AddToScheme(r)) => {
                if let Some(g) = &mut self.generator {
                    g.add_room(r);
                }
            }
            Some(crate::rooms::RoomAction::Edit(p)) => {
                if self.dirty() {
                    self.message = Some("Save or close the open map first.".into());
                } else {
                    self.edit_library_room(p);
                }
            }
            Some(crate::rooms::RoomAction::New) => {
                let mut map = Map::new(12, 10, None);
                map.planes[0].name = "Room".into();
                let room = bm_core::scheme::Room {
                    name: "New room".into(),
                    rarity: bm_core::scheme::Rarity::Common,
                    unique: false,
                    rotate: true,
                    map,
                    markers: Vec::new(),
                };
                match self.room_lib.add(&room) {
                    Ok(p) if !self.dirty() => self.edit_library_room(p),
                    Ok(_) => self.message = Some("Made the room. Save or close the open map to edit it.".into()),
                    Err(e) => self.message = Some(format!("Could not make the room: {e}")),
                }
            }
            Some(crate::rooms::RoomAction::Done) => self.leave_room(),
            Some(crate::rooms::RoomAction::Place(r)) => self.start_placing(r),
            None => {}
        }
        self.menu_window(&ctx);
        self.backups_window(&ctx);
        self.recovery_window(&ctx);
        self.help_window(&ctx);
        self.dialogs(&ctx);
        self.resize_window(&ctx);
        self.update_title(&ctx);
    }
}

impl BattlemapApp {
    /// One frame of a running export: only the map is drawn, one piece at a time.
    fn export_frame(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let cancel = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let busy = self.terrain_tex.loading() || self.icon_tex.loading();
        let Some(job) = &mut self.export_job else { return };
        let step = if cancel { crate::export::Step::Finished(Err("Export cancelled.".into())) } else { job.step(ctx, busy) };
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(job.progress()));
        self.title.clear();
        match step {
            crate::export::Step::Draw { zoom, pan } => {
                self.canvas.set_view(zoom, pan);
                self.canvas.show_grid = job.grid;
                self.canvas.exporting = true;
                self.canvas.line_scale = job.oversampling() as f32;
            }
            crate::export::Step::Saving => {}
            crate::export::Step::Finished(result) => {
                let (zoom, pan, grid, _) = job.restore;
                self.canvas.set_view(zoom, pan);
                self.canvas.show_grid = grid;
                self.canvas.exporting = false;
                self.canvas.line_scale = 1.0;
                self.export_job = None;
                self.message = Some(match result {
                    Ok(path) if self.export_opts.foundry => {
                        format!("Exported to {}\n\nFoundry VTT walls: {}", path.display(), path.with_extension("json").display())
                    }
                    Ok(path) => format!("Exported to {}", path.display()),
                    Err(e) => e,
                });
                return;
            }
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(Color32::from_gray(18))).show(ui, |ui| {
            let Some(doc) = &mut self.doc else { return };
            let mut env = Env {
                assets: &self.assets,
                roots: &self.settings.roots,
                index: &self.index,
                terrain_tex: &mut self.terrain_tex,
                icon_tex: &mut self.icon_tex,
                active_terrain: self.active_terrain,
                active_icon: self.active_icon,
                active_mix: &self.terrain_mix,
                mixes: &self.settings.mixes,
            };
            self.canvas.ui(ui, &mut doc.map, &mut doc.history, &mut env);
        });
    }

    /// Shown when no map is open.
    fn start_screen(&mut self, ctx: &egui::Context) {
        egui::Area::new(Id::unique("start")).order(Order::Background).interactable(true).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            framed().show(ui, |ui| {
                ui.set_width(360.0);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new("Battlemap Generator").size(22.0).color(BAR_TEXT));
                    ui.add_space(10.0);
                    if self.settings.roots.is_empty() {
                        ui.label("Start by adding your library folder: the one holding your terrain and icons folders (named e.g. Terrain or Terrains, and Icons).");
                        if ui.button("Add library folder…").clicked() {
                            if let Some(path) = rfd::FileDialog::new().set_title("Choose a library folder").pick_folder() {
                                self.settings.roots.push(LibraryRoot { path, kind: RootKind::Auto });
                                self.rescan();
                            }
                        }
                        ui.add_space(8.0);
                    }
                    if ui.add_sized(vec2(200.0, 28.0), egui::Button::new("New map   Ctrl+N")).clicked() {
                        self.request(Pending::New);
                    }
                    if ui.add_sized(vec2(200.0, 28.0), egui::Button::new("Open map…   Ctrl+O")).clicked() {
                        self.request(Pending::Open(None));
                    }
                    let recent: Vec<PathBuf> = self.settings.recent.iter().take(6).cloned().collect();
                    if !recent.is_empty() {
                        ui.add_space(8.0);
                        ui.label(egui::RichText::new("Recent").weak());
                        for p in recent {
                            let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
                            if ui.link(name).on_hover_text(p.display().to_string()).clicked() {
                                self.request(Pending::Open(Some(p)));
                            }
                        }
                    }
                    ui.add_space(8.0);
                    if ui.small_button("Menu (Esc)").clicked() {
                        self.menu_open = true;
                    }
                });
            });
        });
    }
}

/// A window that cannot be folded must never stay folded. (Closing something inside a window
/// folds the window's body, and that state is remembered between runs; the menu got stuck
/// that way, showing only its title.)
fn keep_unfolded(ctx: &egui::Context, window_id: Id) {
    let id = window_id.with("collapsing");
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ctx, id, true);
    if !state.is_open() {
        state.set_open(true);
        state.store(ctx);
    }
}

/// What a repaired file needs to say to the user.
fn repaired_note(path: &std::path::Path, notes: &[String]) -> String {
    let mut list: Vec<String> = notes.iter().take(8).map(|n| format!("• {n}")).collect();
    if notes.len() > 8 {
        list.push(format!("• … and {} more", notes.len() - 8));
    }
    format!(
        "{} was damaged and has been repaired:\n\n{}\n\nThe file itself was not changed. Check the result, then save to keep the repaired version.",
        path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned()),
        list.join("\n")
    )
}
