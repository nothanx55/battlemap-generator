//! Main window.

use crate::browser::{attributes_ui, Browser};
use crate::thumbs::Thumbs;
use bm_core::assets::{Asset, Attrs};
use bm_core::library::{scan, LibraryRoot, RootKind, ScanEvent};
use bm_core::thumbs::ThumbService;
use crossbeam_channel::Receiver;
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Settings saved between runs.
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub roots: Vec<LibraryRoot>,
    /// Thumbnails kept on the graphics card at once (each about 36 KB).
    pub thumb_budget: usize,
    /// Attribute edits, keyed by library path + relative path.
    pub overrides: BTreeMap<String, Attrs>,
}

impl Settings {
    fn file() -> Option<std::path::PathBuf> {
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
        let tmp = f.with_extension("json.tmp");
        if let Ok(text) = serde_json::to_string_pretty(self) {
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &f);
            }
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self { roots: Vec::new(), thumb_budget: 1500, overrides: BTreeMap::new() }
    }
}

pub struct BattlemapApp {
    settings: Settings,
    assets: Vec<Asset>,
    scan_rx: Option<Receiver<ScanEvent>>,
    thumbs: Thumbs,
    browser: Browser,
}

fn override_key(roots: &[LibraryRoot], a: &Asset) -> String {
    format!("{}|{}", roots[a.root].path.display(), a.rel_path)
}

impl BattlemapApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let _ = cc;
        let mut settings = Settings::load();
        // Folders given on the command line are added to the library.
        for arg in std::env::args_os().skip(1) {
            let path = std::path::PathBuf::from(arg);
            if path.is_dir() && !settings.roots.iter().any(|r| r.path == path) {
                settings.roots.push(LibraryRoot { path, kind: RootKind::Auto });
            }
        }
        let cache = directories::ProjectDirs::from("", "", "BattlemapGenerator")
            .map(|d| d.cache_dir().join("thumbs"))
            .unwrap_or_else(|| std::env::temp_dir().join("BattlemapGenerator/thumbs"));
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).saturating_sub(1).clamp(1, 4);
        let thumbs = Thumbs::new(ThumbService::start(cache, workers), settings.thumb_budget);
        settings.save();
        let mut app = Self { settings, assets: Vec::new(), scan_rx: None, thumbs, browser: Browser::default() };
        app.rescan();
        app
    }

    fn rescan(&mut self) {
        self.settings.save();
        self.assets.clear();
        self.thumbs.clear();
        self.browser.reset();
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
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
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
                    kind_changed |= ui.radio_value(&mut r.kind, k, l).on_hover_text(match k {
                        RootKind::Auto => "Files in folders named 'terrain' are terrain, in 'icons' are icons",
                        RootKind::Terrain => "Every image in this folder is a terrain",
                        RootKind::Icons => "Every image in this folder is an icon",
                    }).changed();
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
}

impl eframe::App for BattlemapApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_scan(&ctx);
        self.thumbs.begin_frame(&ctx);

        egui::Panel::top("menu").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("Library", |ui| self.library_menu(ui));
            });
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                let terr = self.assets.iter().filter(|a| a.kind == bm_core::assets::AssetKind::Terrain).count();
                ui.label(format!("{} terrains, {} icons", terr, self.assets.len() - terr));
                if self.scan_rx.is_some() {
                    ui.spinner();
                    ui.label("Indexing library…");
                }
                ui.separator();
                ui.label(format!("Thumbnails in memory: {} (limit {})", self.thumbs.loaded(), self.thumbs.budget));
                if self.thumbs.pending() > 0 {
                    ui.label(format!("· making {}", self.thumbs.pending()));
                }
            });
        });
        egui::Panel::left("browser").resizable(true).default_size(380.0).min_size(240.0).show(ui, |ui| {
            self.browser.ui(ui, &self.assets, &self.settings.roots, &mut self.thumbs);
        });
        egui::Panel::right("attributes").resizable(true).default_size(260.0).show(ui, |ui| {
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
        egui::CentralPanel::default().show(ui, |ui| {
            ui.centered_and_justified(|ui| {
                if self.settings.roots.is_empty() {
                    ui.label("Start by adding your library folders: Library > Add library folder…\n\nA folder containing 'terrain' and 'icons' subfolders works as-is.");
                } else {
                    ui.label("The map editor comes next.");
                }
            });
        });
    }
}
