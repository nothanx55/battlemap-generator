//! Main window.

use crate::browser::{attributes_ui, Browser};
use crate::canvas::{Canvas, Env, Tool};
use crate::textures::TextureCache;
use crate::thumbs::Thumbs;
use bm_core::assets::{Asset, AssetKind, Attrs};
use bm_core::library::{asset_ref, scan, AssetIndex, LibraryRoot, RootKind, ScanEvent};
use bm_core::map::{History, Map, Plane, NONE};
use bm_core::thumbs::ThumbService;
use crossbeam_channel::Receiver;
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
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
            Quality::Balanced => 1024,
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
}

impl Settings {
    fn file() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "", "BattlemapGenerator").map(|d| d.config_dir().join("settings.json"))
    }

    pub fn load() -> Self {
        Self::file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Saves immediately, writing to a temporary file first so a crash never leaves a broken file.
    pub fn save(&self) {
        let Some(f) = Self::file() else { return };
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = write_safely(&f, text.as_bytes());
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
        }
    }
}

/// Writes to a temporary file, then replaces the target, so a crash never leaves half a file.
fn write_safely(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

/// The open map.
struct Doc {
    map: Map,
    path: Option<PathBuf>,
    dirty: bool,
    history: History,
}

/// Something waiting for "discard unsaved changes?".
#[derive(Clone)]
enum Pending {
    New,
    Open(Option<PathBuf>),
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
    browser: Browser,
    terrain_tex: TextureCache,
    icon_tex: TextureCache,
    canvas: Canvas,
    doc: Option<Doc>,
    active_terrain: Option<u32>,
    active_icon: Option<u32>,
    last_browser_selection: Option<u32>,
    new_dialog: Option<NewMapDialog>,
    confirm: Option<Pending>,
    quit_confirmed: bool,
    message: Option<String>,
    hover: Option<(i32, i32, i8)>,
    title: String,
}

fn override_key(roots: &[LibraryRoot], a: &Asset) -> String {
    format!("{}|{}", roots[a.root].path.display(), a.rel_path)
}

impl BattlemapApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // Ctrl+Plus / Ctrl+Minus change elevation instead of zooming the interface.
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let mut settings = Settings::load();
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
        let icon_tex = TextureCache::new("icon", workers.min(3), budget / 2, side);
        settings.save();
        let mut app = Self {
            settings,
            assets: Vec::new(),
            index: AssetIndex::default(),
            scan_rx: None,
            thumbs,
            browser: Browser::default(),
            terrain_tex,
            icon_tex,
            canvas: Canvas::default(),
            doc: None,
            active_terrain: None,
            active_icon: None,
            last_browser_selection: None,
            new_dialog: None,
            confirm: None,
            quit_confirmed: false,
            message: None,
            hover: None,
            title: String::new(),
        };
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
        self.browser.reset();
        self.active_terrain = None;
        self.active_icon = None;
        self.last_browser_selection = None;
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
            self.browser.assets_changed(&self.assets);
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

    fn dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| d.dirty)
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
                if let Some(path) = rfd::FileDialog::new().add_filter("Battlemap", &["bmap"]).set_title("Open map").pick_file() {
                    self.open_map(path);
                }
            }
            Pending::Quit => {
                self.quit_confirmed = true;
            }
        }
    }

    fn set_doc(&mut self, map: Map, path: Option<PathBuf>) {
        self.doc = Some(Doc { map, path, dirty: false, history: History::new(200) });
        self.canvas.reset_view();
    }

    fn open_map(&mut self, path: PathBuf) {
        let result = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| Map::from_json(&t));
        match result {
            Ok(map) => {
                self.remember(&path);
                self.set_doc(map, Some(path));
            }
            Err(e) => self.message = Some(format!("Could not open {}:\n{e}", path.display())),
        }
    }

    fn remember(&mut self, path: &std::path::Path) {
        self.settings.recent.retain(|p| p != path);
        self.settings.recent.insert(0, path.to_path_buf());
        self.settings.recent.truncate(10);
        self.settings.save();
    }

    /// Saves the map; asks for a file name if it has none (or `save_as`).
    fn save(&mut self, save_as: bool) -> bool {
        let Some(doc) = &self.doc else { return false };
        let path = match (&doc.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => {
                let Some(mut p) = rfd::FileDialog::new()
                    .add_filter("Battlemap", &["bmap"])
                    .set_title("Save map")
                    .set_file_name("map.bmap")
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
        match write_safely(&path, doc.map.to_json().as_bytes()) {
            Ok(()) => {
                if let Some(doc) = &mut self.doc {
                    doc.path = Some(path.clone());
                    doc.dirty = false;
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

    fn undo(&mut self, redo: bool) {
        if let Some(doc) = &mut self.doc {
            let ok = if redo { doc.history.redo(&mut doc.map) } else { doc.history.undo(&mut doc.map) };
            if ok {
                doc.dirty = true;
                self.canvas.selected_icon = None;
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
    }

    // ------------------------------------------------------------------ menus

    fn file_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("New map…  (Ctrl+N)").clicked() {
            self.request(Pending::New);
            ui.close();
        }
        if ui.button("Open…  (Ctrl+O)").clicked() {
            self.request(Pending::Open(None));
            ui.close();
        }
        let recent = self.settings.recent.clone();
        if !recent.is_empty() {
            ui.menu_button("Open recent", |ui| {
                for p in recent {
                    let name = p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
                    if ui.button(name).on_hover_text(p.display().to_string()).clicked() {
                        self.request(Pending::Open(Some(p)));
                        ui.close();
                    }
                }
            });
        }
        ui.separator();
        let has_doc = self.doc.is_some();
        if ui.add_enabled(has_doc, egui::Button::new("Save  (Ctrl+S)")).clicked() {
            self.save(false);
            ui.close();
        }
        if ui.add_enabled(has_doc, egui::Button::new("Save as…  (Ctrl+Shift+S)")).clicked() {
            self.save(true);
            ui.close();
        }
    }

    fn edit_menu(&mut self, ui: &mut egui::Ui) {
        let (can_undo, can_redo) = self.doc.as_ref().map_or((false, false), |d| (d.history.can_undo(), d.history.can_redo()));
        if ui.add_enabled(can_undo, egui::Button::new("Undo  (Ctrl+Z)")).clicked() {
            self.undo(false);
            ui.close();
        }
        if ui.add_enabled(can_redo, egui::Button::new("Redo  (Ctrl+Y)")).clicked() {
            self.undo(true);
            ui.close();
        }
    }

    fn view_menu(&mut self, ui: &mut egui::Ui) {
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
        ui.checkbox(&mut self.canvas.show_grid, "Grid");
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

    fn library_menu(&mut self, ui: &mut egui::Ui) {
        if ui.button("Add library folder…").clicked() {
            if let Some(path) = rfd::FileDialog::new().set_title("Choose a library folder").pick_folder() {
                if !self.settings.roots.iter().any(|r| r.path == path) {
                    self.settings.roots.push(LibraryRoot { path, kind: RootKind::Auto });
                    self.rescan();
                }
            }
            ui.close();
        }
        let mut remove = None;
        let mut kind_changed = false;
        for (i, r) in self.settings.roots.iter_mut().enumerate() {
            ui.separator();
            ui.label(r.path.display().to_string());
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

    // ------------------------------------------------------------------ panels

    fn map_bar(&mut self, ui: &mut egui::Ui) {
        let name = |id: Option<u32>, assets: &[Asset]| id.and_then(|i| assets.get(i as usize)).map_or("none".to_string(), |a| {
            let n: String = a.name.chars().take(22).collect();
            if n.len() < a.name.len() { format!("{n}…") } else { n }
        });
        let (terrain, icon) = (name(self.active_terrain, &self.assets), name(self.active_icon, &self.assets));
        ui.horizontal(|ui| {
            self.canvas.toolbar(ui);
            ui.separator();
            ui.label(format!("Terrain: {terrain}")).on_hover_text("Choose in the library on the left, or right-click the map to pick one up");
            ui.label(format!("Icon: {icon}"));
        });
        let Some(doc) = &mut self.doc else { return };
        ui.horizontal(|ui| {
            self.canvas.tool_options(ui);
            ui.separator();
            ui.label("Plane:").on_hover_text("Separate levels of the map, e.g. the floors of a building. Heights are set with the Elevation tool.");
            let current = doc.map.planes[self.canvas.plane].name.clone();
            egui::ComboBox::from_id_salt("plane").selected_text(current).show_ui(ui, |ui| {
                for (i, p) in doc.map.planes.iter().enumerate() {
                    if ui.selectable_label(i == self.canvas.plane, &p.name).clicked() && i != self.canvas.plane {
                        self.canvas.plane = i;
                        self.canvas.selected_icon = None;
                    }
                }
            });
            let name = &mut doc.map.planes[self.canvas.plane].name;
            if ui.add(egui::TextEdit::singleline(name).desired_width(120.0)).on_hover_text("Plane name").changed() {
                doc.dirty = true;
            }
            if ui.button("Add plane").clicked() {
                let base = &doc.map.planes[self.canvas.plane];
                let n = doc.map.planes.len() + 1;
                let plane = Plane::new(&format!("Level {n}"), base.width, base.height, NONE);
                doc.map.planes.push(plane);
                self.canvas.plane = doc.map.planes.len() - 1;
                self.canvas.selected_icon = None;
                doc.dirty = true;
            }
            if doc.map.planes.len() > 1
                && ui.button("Delete plane").on_hover_text("Cannot be undone. Double-click to confirm.").double_clicked()
            {
                doc.map.planes.remove(self.canvas.plane);
                self.canvas.plane = self.canvas.plane.saturating_sub(1);
                self.canvas.selected_icon = None;
                doc.history.clear();
                doc.dirty = true;
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let terr = self.assets.iter().filter(|a| a.kind == AssetKind::Terrain).count();
            ui.label(format!("{} terrains, {} icons", terr, self.assets.len() - terr));
            if self.scan_rx.is_some() {
                ui.spinner();
                ui.label("Indexing library…");
            }
            if self.thumbs.pending() > 0 {
                ui.label(format!("· making {} thumbnails", self.thumbs.pending()));
            }
            if self.doc.is_some() {
                ui.separator();
                if let Some((x, y, h)) = self.hover {
                    ui.label(format!("Square {x}, {y}  ·  height {h:+}"));
                }
                let missing = self.canvas.missing_count();
                if missing > 0 && self.scan_rx.is_none() {
                    ui.colored_label(egui::Color32::from_rgb(230, 120, 140), format!("{missing} images not found in the library"))
                        .on_hover_text("Shown in dark red on the map. Add the folder that holds them under Library.");
                }
                ui.separator();
                let mb = (self.terrain_tex.used_bytes() + self.icon_tex.used_bytes()) as f32 / (1024.0 * 1024.0);
                ui.label(format!("Textures: {mb:.1} MB of {} MB", self.settings.texture_budget_mb))
                    .on_hover_text("Graphics memory used by map textures. Change the limit and quality under View.");
                if self.terrain_tex.loading() || self.icon_tex.loading() {
                    ui.spinner();
                }
            }
        });
    }

    fn sync_browser_selection(&mut self) {
        let sel = self.browser.selected;
        if sel == self.last_browser_selection {
            return;
        }
        self.last_browser_selection = sel;
        let Some(id) = sel else { return };
        let Some(a) = self.assets.get(id as usize) else { return };
        match &a.attrs {
            Attrs::Terrain(t) => {
                self.active_terrain = Some(id);
                if t.wall {
                    self.canvas.tool = Tool::Wall;
                } else if matches!(self.canvas.tool, Tool::Wall | Tool::Icon | Tool::Select | Tool::Elevation) {
                    self.canvas.tool = Tool::Floor;
                }
            }
            Attrs::Icon(_) => {
                self.active_icon = Some(id);
                self.canvas.tool = Tool::Icon;
                self.canvas.ghost_scale = None;
            }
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
                    None => "Empty (select a terrain in the library first to fill the map with it)".into(),
                });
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
                ui.label("This map has changes that are not saved.");
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        self.confirm = None;
                        if self.save(false) {
                            self.run(p.clone());
                        }
                    }
                    if ui.button("Don't save").clicked() {
                        self.confirm = None;
                        if let Some(d) = &mut self.doc {
                            d.dirty = false;
                        }
                        self.run(p.clone());
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm = None;
                    }
                });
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
                let name = d.path.as_ref().and_then(|p| p.file_name()).map_or("Untitled".into(), |n| n.to_string_lossy().into_owned());
                format!("{}{} - Battlemap Generator", if d.dirty { "*" } else { "" }, name)
            }
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}

impl eframe::App for BattlemapApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if !crate::STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            crate::mark_started();
        }
        self.poll_scan(&ctx);
        self.thumbs.begin_frame(&ctx);
        self.terrain_tex.begin_frame(&ctx);
        self.icon_tex.begin_frame(&ctx);
        self.sync_browser_selection();

        // Closing the window with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested()) && self.dirty() && !self.quit_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(Pending::Quit);
        }
        if self.quit_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.new_dialog.is_none() && self.confirm.is_none() && self.message.is_none() {
            self.shortcuts(&ctx);
        }

        egui::Panel::top("menu").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| self.file_menu(ui));
                ui.menu_button("Edit", |ui| self.edit_menu(ui));
                ui.menu_button("View", |ui| self.view_menu(ui));
                ui.menu_button("Library", |ui| self.library_menu(ui));
            });
        });
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("browser").resizable(true).default_size(380.0).min_size(240.0).show(ui, |ui| {
            self.browser.ui(ui, &self.assets, &self.settings.roots, &mut self.thumbs);
        });
        egui::Panel::right("attributes").resizable(true).default_size(260.0).show(ui, |ui| {
            if let (Some(doc), true) = (&mut self.doc, self.canvas.selected_icon.is_some()) {
                if self.canvas.selection_ui(ui, &mut doc.map, &mut doc.history) {
                    doc.dirty = true;
                }
                ui.separator();
            }
            ui.heading("Attributes");
            ui.separator();
            match self.browser.selected.and_then(|i| self.assets.get_mut(i as usize)) {
                Some(asset) => {
                    if attributes_ui(ui, asset, &self.settings.roots) {
                        let key = override_key(&self.settings.roots, asset);
                        self.settings.overrides.insert(key, asset.attrs.clone());
                        self.settings.save();
                    }
                }
                None => {
                    ui.label("Select an asset to see and change how it behaves on the map.");
                }
            }
        });
        if self.doc.is_some() {
            egui::Panel::top("toolbar").show(ui, |ui| self.map_bar(ui));
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            let Some(doc) = &mut self.doc else {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 3.0);
                    if self.settings.roots.is_empty() {
                        ui.label("Start by adding your library folders: Library > Add library folder…");
                        ui.label("A folder containing 'terrain' and 'icons' subfolders works as-is.");
                        ui.add_space(12.0);
                    }
                    if ui.button("New map").clicked() {
                        self.request(Pending::New);
                    }
                    if ui.button("Open map…").clicked() {
                        self.request(Pending::Open(None));
                    }
                });
                return;
            };
            let mut env = Env {
                assets: &self.assets,
                roots: &self.settings.roots,
                index: &self.index,
                terrain_tex: &mut self.terrain_tex,
                icon_tex: &mut self.icon_tex,
                active_terrain: self.active_terrain,
                active_icon: self.active_icon,
            };
            let out = self.canvas.ui(ui, &mut doc.map, &mut doc.history, &mut env);
            doc.dirty |= out.changed;
            self.hover = out.hover;
            if let Some(id) = out.picked_terrain {
                self.active_terrain = Some(id);
            }
        });
        self.dialogs(&ctx);
        self.update_title(&ctx);
    }
}
