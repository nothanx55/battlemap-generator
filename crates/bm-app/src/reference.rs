//! Reference maps and pictures: other files shown with the map while editing, beside it (to
//! continue its edges) or over it (to copy it). They are only looked at, never changed, and
//! never exported.

use crate::canvas::{Env, MapLayer};
use bm_core::map::{Map, Reference};
use crossbeam_channel::{bounded, Receiver};
use eframe::egui::{self, pos2, vec2, Color32, ColorImage, Pos2, Rect, Stroke, TextureHandle};

enum Loaded {
    Map(Box<Map>),
    Picture(ColorImage, [u32; 2]),
}

enum State {
    Loading(Receiver<Result<Loaded, String>>),
    Map(Box<Map>),
    /// Texture (possibly shrunk to fit the graphics card) and the picture's real size.
    Picture(TextureHandle, [u32; 2]),
    Failed(String),
}

pub struct RefView {
    state: State,
    layer: MapLayer,
}

/// Is this file a picture (rather than a map)?
pub fn is_picture(path: &str) -> bool {
    let p = path.to_lowercase();
    [".png", ".jpg", ".jpeg", ".webp"].iter().any(|e| p.ends_with(e))
}

impl RefView {
    pub fn load(path: &str, max_side: usize) -> Self {
        let (tx, rx) = bounded(1);
        let path = path.to_string();
        std::thread::spawn(move || {
            let r = if is_picture(&path) {
                image::open(&path).map_err(|e| e.to_string()).map(|img| {
                    let size = [img.width(), img.height()];
                    let img = if img.width() as usize > max_side || img.height() as usize > max_side {
                        img.resize(max_side as u32, max_side as u32, image::imageops::FilterType::Triangle)
                    } else {
                        img
                    };
                    let rgba = img.to_rgba8();
                    let ci = ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
                    Loaded::Picture(ci, size)
                })
            } else if path.to_lowercase().ends_with(".illf") {
                std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| bm_core::illf::import(&b)).map(|(m, _)| Loaded::Map(Box::new(m)))
            } else {
                std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| Map::from_json(&t)).map(|m| Loaded::Map(Box::new(m)))
            };
            let _ = tx.send(r);
        });
        Self { state: State::Loading(rx), layer: MapLayer::default() }
    }

    /// Call every frame: picks up a finished load.
    pub fn poll(&mut self, ctx: &egui::Context, name: &str) {
        if let State::Loading(rx) = &self.state {
            match rx.try_recv() {
                Ok(Ok(Loaded::Map(m))) => self.state = State::Map(m),
                Ok(Ok(Loaded::Picture(img, size))) => {
                    let tex = ctx.load_texture(format!("reference {name}"), img, egui::TextureOptions::LINEAR);
                    self.state = State::Picture(tex, size);
                }
                Ok(Err(e)) => self.state = State::Failed(e),
                Err(crossbeam_channel::TryRecvError::Empty) => ctx.request_repaint(),
                Err(_) => self.state = State::Failed("Could not be read.".into()),
            }
        }
    }

    /// Size in squares (None while loading or if it failed).
    pub fn size(&self, r: &Reference) -> Option<(f32, f32)> {
        match &self.state {
            State::Map(m) => m.planes.get(r.plane.min(m.planes.len().saturating_sub(1))).map(|p| (p.width as f32, p.height as f32)),
            State::Picture(_, [w, h]) => Some((*w as f32 / r.px_per_square.max(1.0), *h as f32 / r.px_per_square.max(1.0))),
            _ => None,
        }
    }

    /// Names of the levels of a map reference.
    pub fn planes(&self) -> Vec<String> {
        match &self.state {
            State::Map(m) => m.planes.iter().map(|p| p.name.clone()).collect(),
            _ => Vec::new(),
        }
    }

    /// Picture size in pixels.
    pub fn picture_size(&self) -> Option<[u32; 2]> {
        match &self.state {
            State::Picture(_, s) => Some(*s),
            _ => None,
        }
    }

    pub fn status(&self) -> Option<String> {
        match &self.state {
            State::Loading(_) => Some("Loading…".into()),
            State::Failed(e) => Some(format!("Could not open it: {e}")),
            _ => None,
        }
    }

    /// Draws it with its top-left corner at `origin` (screen), `z` screen points per square.
    pub fn draw(&mut self, painter: &egui::Painter, clip: Rect, r: &Reference, env: &mut Env, origin: Pos2, z: f32) {
        let Some((w, h)) = self.size(r) else { return };
        let area = Rect::from_min_size(origin, vec2(w, h) * z);
        if !area.intersects(clip) {
            return;
        }
        match &self.state {
            State::Map(m) => {
                let pi = r.plane.min(m.planes.len().saturating_sub(1));
                if r.outlines {
                    self.layer.draw_outlines(painter, clip, m, pi, env, origin, z);
                } else {
                    let (frame, range) = self.layer.draw_floors(painter, clip, m, pi, env, origin, z);
                    self.layer.draw_icons_under_grid(painter, m, pi, env, origin, z, range);
                    self.layer.draw_rest(painter, &frame, m, pi, env, origin, z, range);
                }
            }
            State::Picture(tex, _) => {
                let mut mesh = egui::Mesh::with_texture(tex.id());
                mesh.add_rect_with_uv(area, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                painter.add(egui::Shape::mesh(mesh));
            }
            _ => {}
        }
        // Its edge, so it is clear where it ends.
        painter.rect_stroke(area, 0.0, Stroke::new(1.5, Color32::from_rgb(120, 200, 255)), egui::StrokeKind::Middle);
    }
}

/// The "Reference maps and pictures" window. Returns true if the map's list changed.
pub fn window(ctx: &egui::Context, frame: egui::Frame, open: &mut bool, map: &mut Map, canvas: &mut crate::canvas::Canvas) -> bool {
    if !*open {
        return false;
    }
    let mut changed = false;
    let (pw, ph) = map.planes.get(canvas.plane).map_or((0.0, 0.0), |p| (p.width as f32, p.height as f32));
    let mut still_open = true;
    egui::Window::new("Reference maps and pictures")
        .frame(frame)
        .open(&mut still_open)
        .resizable(false)
        .default_pos(pos2(310.0, 60.0))
        .show(ctx, |ui| {
            ui.set_width(400.0);
            ui.label(
                "Show other maps or pictures with this map while you work: beside it, to continue its edges, \
                 or over it, to copy it. They are only shown, never changed, and never exported.",
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("Add a map…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Map", &["bmap", "illf"]).set_title("Choose a map to show").pick_file() {
                        let mut r = Reference::new(p.display().to_string());
                        r.x = pw; // to the right of this map, edge to edge
                        map.references.push(r);
                        canvas.ref_move = Some(map.references.len() - 1);
                        changed = true;
                    }
                }
                if ui.button("Add a picture…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Picture", &["png", "jpg", "jpeg", "webp"]).set_title("Choose a picture to show").pick_file() {
                        let mut r = Reference::new(p.display().to_string());
                        r.over = true;
                        r.opacity = 0.5;
                        r.px_per_square = 0.0; // fitted to the map's width once loaded
                        map.references.push(r);
                        canvas.ref_move = Some(map.references.len() - 1);
                        changed = true;
                    }
                }
            });
            if map.references.is_empty() {
                ui.add_space(4.0);
                ui.label(egui::RichText::new("None yet.").weak());
            }
            let mut remove = None;
            let mut reload = None;
            for (i, r) in map.references.iter_mut().enumerate() {
                ui.separator();
                let view = canvas.refs.get(&r.path);
                let picture = is_picture(&r.path);
                ui.horizontal(|ui| {
                    let (name, path) = (r.name().to_string(), r.path.clone());
                    changed |= ui.checkbox(&mut r.visible, egui::RichText::new(name).strong()).on_hover_text(path).changed();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Remove").clicked() {
                            remove = Some(i);
                        }
                        if ui.small_button("Reload").on_hover_text("Read the file again (after you changed it)").clicked() {
                            reload = Some(r.path.clone());
                        }
                    });
                });
                if let Some(s) = view.and_then(|v| v.status()) {
                    ui.label(egui::RichText::new(s).color(Color32::from_rgb(240, 160, 110)));
                }
                if !r.visible {
                    continue;
                }
                let size = view.and_then(|v| v.size(r));
                ui.horizontal(|ui| {
                    ui.label("Shown");
                    changed |= ui.selectable_value(&mut r.over, false, "Under my map").on_hover_text("Beside the map, or showing through its empty squares").changed();
                    changed |= ui.selectable_value(&mut r.over, true, "Over my map").on_hover_text("On top, to copy it").changed();
                });
                if !picture {
                    ui.horizontal(|ui| {
                        ui.label("As");
                        changed |= ui.selectable_value(&mut r.outlines, false, "The map").changed();
                        changed |= ui
                            .selectable_value(&mut r.outlines, true, "Outlines")
                            .on_hover_text("Only lines: walls (blue), where floors or heights change (yellow), icons (pink). Easy to copy over.")
                            .changed();
                    });
                    let planes = view.map(|v| v.planes()).unwrap_or_default();
                    if planes.len() > 1 {
                        ui.horizontal(|ui| {
                            ui.label("Level");
                            for (k, name) in planes.iter().enumerate() {
                                changed |= ui.selectable_value(&mut r.plane, k, name).changed();
                            }
                        });
                    }
                }
                ui.horizontal(|ui| {
                    ui.label("Opacity");
                    changed |= ui.add(egui::Slider::new(&mut r.opacity, 0.05..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0))).changed();
                });
                ui.horizontal(|ui| {
                    ui.label("Top-left corner at square");
                    let speed = if picture { 0.05 } else { 0.1 };
                    changed |= ui.add(egui::DragValue::new(&mut r.x).speed(speed).max_decimals(2).prefix("x ")).changed();
                    changed |= ui.add(egui::DragValue::new(&mut r.y).speed(speed).max_decimals(2).prefix("y ")).changed();
                    if !picture {
                        r.x = r.x.round();
                        r.y = r.y.round();
                    }
                });
                if let Some((w, h)) = size {
                    ui.horizontal(|ui| {
                        ui.label("Put it");
                        let mut put = |ui: &mut egui::Ui, label: &str, tip: &str, x: f32, y: f32| {
                            if ui.button(label).on_hover_text(tip).clicked() {
                                r.x = x;
                                r.y = y;
                                changed = true;
                            }
                        };
                        put(ui, "Left", "Edge to edge with this map's left side", -w, 0.0);
                        put(ui, "Right", "Edge to edge with this map's right side", pw, 0.0);
                        put(ui, "Above", "Edge to edge with this map's top", 0.0, -h);
                        put(ui, "Below", "Edge to edge with this map's bottom", 0.0, ph);
                        put(ui, "On it", "Same top-left corner as this map", 0.0, 0.0);
                    });
                }
                if picture {
                    ui.horizontal(|ui| {
                        ui.label("Picture pixels per square");
                        changed |= ui.add(egui::DragValue::new(&mut r.px_per_square).range(1.0..=2000.0).speed(0.1).max_decimals(2)).changed();
                        if let Some([w, _]) = view.and_then(|v| v.picture_size()) {
                            if ui.button("As wide as my map").clicked() && pw > 0.0 {
                                r.px_per_square = w as f32 / pw;
                                r.x = 0.0;
                                r.y = 0.0;
                                changed = true;
                            }
                        }
                    });
                    if let Some((w, h)) = size {
                        ui.label(egui::RichText::new(format!("Covers {w:.1} × {h:.1} squares")).small().weak());
                    }
                }
                let moving = canvas.ref_move == Some(i);
                if ui
                    .selectable_label(moving, if moving { "Alt+drag on the map moves this one" } else { "Move this one with Alt+drag" })
                    .on_hover_text("Hold Alt and drag on the map. Maps move by whole squares; pictures freely (Shift: maps too).")
                    .clicked()
                {
                    canvas.ref_move = if moving { None } else { Some(i) };
                }
            }
            if let Some(p) = reload {
                canvas.refs.remove(&p);
            }
            if let Some(i) = remove {
                map.references.remove(i);
                canvas.ref_move = None;
                changed = true;
            }
        });
    *open = still_open;
    changed
}
