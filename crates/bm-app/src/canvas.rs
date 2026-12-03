//! The map view: drawing the map and handling the editing tools.

use crate::textures::TextureCache;
use bm_core::assets::{Asset, AssetKind, Attrs};
use bm_core::library::{asset_path, asset_ref, AssetIndex, LibraryRoot};
use bm_core::map::{Edge, History, IconInstance, Map, Plane, MAX_ELEVATION, MIN_ELEVATION, NONE};
use eframe::egui::{
    self, epaint::Vertex, pos2, vec2, Color32, Key, Mesh, PointerButton, Pos2, Rect, Sense, Shape, Stroke, TextureId,
    Vec2,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Floor,
    Fill,
    Rect,
    Wall,
    Elevation,
    Icon,
}

impl Tool {
    pub const ALL: [(Tool, &'static str, &'static str); 7] = [
        (Tool::Select, "Select", "V - click an icon to select it, drag to move it.\nQ/E or Ctrl+wheel rotates, Alt+wheel resizes, Delete removes."),
        (Tool::Floor, "Floor", "B - paint the selected terrain.\nRight-click picks up the terrain under the cursor."),
        (Tool::Fill, "Fill", "G - fill an area of the same terrain and height. Walls stop the fill.\nRight-click picks up the terrain under the cursor."),
        (Tool::Rect, "Rectangle", "R - drag out a rectangle of the selected terrain.\nRight-click picks up the terrain under the cursor."),
        (Tool::Wall, "Walls", "W - drag along square edges to build walls with the selected terrain.\nRight-drag removes walls."),
        (Tool::Elevation, "Elevation", "H - raise or lower the ground under the brush, whatever its terrain.\nRight-click does the opposite. Ctrl+Plus / Ctrl+Minus also work with any tool."),
        (Tool::Icon, "Icon", "I - click to place the selected icon.\nQ/E or Ctrl+wheel rotates, Alt+wheel resizes, right-click resets."),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElevationMode {
    Raise,
    Lower,
    Set,
}

pub struct Env<'a> {
    pub assets: &'a [Asset],
    pub roots: &'a [LibraryRoot],
    pub index: &'a AssetIndex,
    pub terrain_tex: &'a mut TextureCache,
    pub icon_tex: &'a mut TextureCache,
    pub active_terrain: Option<u32>,
    pub active_icon: Option<u32>,
}

#[derive(Default)]
pub struct Output {
    /// Terrain picked up with the right mouse button.
    pub picked_terrain: Option<u32>,
    pub changed: bool,
    /// Square under the cursor and its height.
    pub hover: Option<(i32, i32, i8)>,
}

pub const BRUSH_SIZES: [i32; 5] = [1, 2, 3, 5, 9];

pub struct Canvas {
    pub tool: Tool,
    pub brush: i32,
    pub elevation_mode: ElevationMode,
    pub set_level: i8,
    pub show_grid: bool,
    pub snap: bool,
    pub plane: usize,
    pub selected_icon: Option<usize>,
    /// Rotation and size for the next placed icon (None = automatic).
    pub ghost_angle: f32,
    pub ghost_scale: Option<f32>,
    zoom: f32,
    pan: Vec2,
    fitted: bool,
    stroke: Option<StrokeState>,
    pending_rotate: f32,
    pending_scale: f32,
    resolved_terrain: Vec<Option<u32>>,
    resolved_icons: Vec<Option<u32>>,
    resolved_key: (usize, usize, usize),
}

struct StrokeState {
    button: PointerButton,
    last: Pos2,
    start: Pos2,
    visited: HashSet<(i32, i32)>,
    paint: u16,
    /// Walls: true = horizontal edges, decided after the first movement.
    wall_axis: Option<bool>,
    icon_offset: Vec2,
    changed: bool,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            tool: Tool::Floor,
            brush: 1,
            elevation_mode: ElevationMode::Raise,
            set_level: 1,
            show_grid: true,
            snap: false,
            plane: 0,
            selected_icon: None,
            ghost_angle: 0.0,
            ghost_scale: None,
            zoom: 32.0,
            pan: Vec2::ZERO,
            fitted: false,
            stroke: None,
            pending_rotate: 0.0,
            pending_scale: 1.0,
            resolved_terrain: Vec::new(),
            resolved_icons: Vec::new(),
            resolved_key: (usize::MAX, 0, 0),
        }
    }
}

/// Squares covered by a brush of `size` centred on (x, y).
fn brush_cells(x: i32, y: i32, size: i32) -> impl Iterator<Item = (i32, i32)> {
    let lo = -(size - 1) / 2;
    let hi = lo + size;
    (lo..hi).flat_map(move |dy| (lo..hi).map(move |dx| (x + dx, y + dy)))
}

fn edge_points(e: Edge) -> ((f32, f32), (f32, f32)) {
    match e {
        Edge::V { x, y } => ((x as f32, y as f32), (x as f32, y as f32 + 1.0)),
        Edge::H { x, y } => ((x as f32, y as f32), (x as f32 + 1.0, y as f32)),
    }
}

fn tex_info(cache: &mut TextureCache, assets: &[Asset], roots: &[LibraryRoot], id: u32) -> Option<(TextureId, [u32; 2])> {
    cache.get(id, || asset_path(roots, &assets[id as usize])).map(|t| (t.tex.id(), t.original))
}

/// How many squares one copy of a texture covers (64 pixels per square).
fn repeat(original: [u32; 2]) -> (u32, u32) {
    ((original[0] / 64).max(1), (original[1] / 64).max(1))
}

const LOADING: Color32 = Color32::from_gray(55);
const MISSING: Color32 = Color32::from_rgb(110, 40, 60);

impl Canvas {
    /// Call when a different map is loaded.
    pub fn reset_view(&mut self) {
        self.fitted = false;
        self.plane = 0;
        self.selected_icon = None;
        self.stroke = None;
        self.resolved_key = (usize::MAX, 0, 0);
    }

    /// Call after the library changes, so map references are looked up again.
    pub fn library_changed(&mut self) {
        self.resolved_key = (usize::MAX, 0, 0);
    }

    /// Number of map references not found in the library.
    pub fn missing_count(&self) -> usize {
        self.resolved_terrain.iter().chain(&self.resolved_icons).filter(|r| r.is_none()).count()
    }

    fn resolve(&mut self, map: &Map, env: &Env) {
        let key = (env.assets.len(), map.terrain_palette.len(), map.icon_palette.len());
        if key == self.resolved_key {
            return;
        }
        self.resolved_key = key;
        self.resolved_terrain = map.terrain_palette.iter().map(|r| env.index.find(AssetKind::Terrain, r)).collect();
        self.resolved_icons = map.icon_palette.iter().map(|r| env.index.find(AssetKind::Icon, r)).collect();
    }

    /// Icon size in squares at scale 1, from the image's pixel size (64 px per square).
    fn icon_size(icon_tex: &TextureCache, assets: &[Asset], asset: Option<u32>) -> (f32, f32) {
        let Some(id) = asset else { return (1.0, 1.0) };
        match icon_tex.original_size(id) {
            Some([w, h]) => (w as f32 / 64.0, h as f32 / 64.0),
            None => match &assets[id as usize].attrs {
                Attrs::Icon(i) => i.footprint.map_or((1.0, 1.0), |(w, h)| (w as f32, h as f32)),
                _ => (1.0, 1.0),
            },
        }
    }

    /// Default size for a newly placed icon: fits its footprint when the name gives one
    /// (e.g. "Table 2x1"), otherwise the image's own size at 64 pixels per square.
    fn auto_scale(env: &Env, id: u32) -> f32 {
        let fp = match &env.assets[id as usize].attrs {
            Attrs::Icon(i) => i.footprint,
            _ => None,
        };
        match (fp, env.icon_tex.original_size(id)) {
            (Some((fw, _)), Some([w, _])) if w > 0 => fw as f32 * 64.0 / w as f32,
            _ => 1.0,
        }
    }

    // ------------------------------------------------------------------ toolbar

    pub fn toolbar(&mut self, ui: &mut egui::Ui) {
        for (t, label, tip) in Tool::ALL {
            ui.selectable_value(&mut self.tool, t, label).on_hover_text(tip);
        }
        ui.separator();
        ui.checkbox(&mut self.show_grid, "Grid");
    }

    /// Options for the current tool (brush size etc.).
    pub fn tool_options(&mut self, ui: &mut egui::Ui) {
        if matches!(self.tool, Tool::Floor | Tool::Elevation) {
            ui.label("Brush:").on_hover_text("[ and ] change the size");
            for s in BRUSH_SIZES {
                ui.selectable_value(&mut self.brush, s, s.to_string());
            }
        }
        if self.tool == Tool::Elevation {
            ui.separator();
            ui.selectable_value(&mut self.elevation_mode, ElevationMode::Raise, "Raise");
            ui.selectable_value(&mut self.elevation_mode, ElevationMode::Lower, "Lower");
            ui.selectable_value(&mut self.elevation_mode, ElevationMode::Set, "Set to")
                .on_hover_text("Paint an exact height. Right-click picks up the height under the cursor.");
            if self.elevation_mode == ElevationMode::Set {
                ui.add(egui::Slider::new(&mut self.set_level, MIN_ELEVATION..=MAX_ELEVATION));
            }
        }
        if matches!(self.tool, Tool::Icon | Tool::Select) {
            ui.checkbox(&mut self.snap, "Snap to half squares");
        }
    }

    /// Settings of the selected icon on the map. Returns true if something changed.
    pub fn selection_ui(&mut self, ui: &mut egui::Ui, map: &mut Map, history: &mut History) -> bool {
        let Some(i) = self.selected_icon else { return false };
        let pi = self.plane;
        let Some(before) = map.planes.get(pi).cloned() else { return false };
        if i >= map.planes[pi].icons.len() {
            self.selected_icon = None;
            return false;
        }
        let mut changed = false;
        ui.heading("Selected icon");
        if let Some(r) = map.icon_palette.get(map.planes[pi].icons[i].icon as usize) {
            ui.label(&r.path);
        }
        let ic = &mut map.planes[pi].icons[i];
        egui::Grid::new("icon_props").num_columns(2).show(ui, |ui| {
            ui.label("Angle");
            changed |= ui.add(egui::DragValue::new(&mut ic.angle).range(0.0..=359.9).speed(1.0).suffix("°")).changed();
            ui.end_row();
            ui.label("Size");
            changed |= ui.add(egui::DragValue::new(&mut ic.scale).range(0.05..=20.0).speed(0.01)).changed();
            ui.end_row();
        });
        changed |= ui.checkbox(&mut ic.mirror_x, "Mirror left-right").changed();
        changed |= ui.checkbox(&mut ic.mirror_y, "Mirror top-bottom").changed();
        changed |= ui.checkbox(&mut ic.above_walls, "Drawn above walls").changed();
        changed |= ui.checkbox(&mut ic.glow, "Dark glow around it").changed();
        let (mut front, mut back, mut delete) = (false, false, false);
        ui.horizontal(|ui| {
            front = ui.button("To front").clicked();
            back = ui.button("To back").clicked();
            delete = ui.button("Delete").clicked();
        });
        let icons = &mut map.planes[pi].icons;
        if front {
            let ic = icons.remove(i);
            icons.push(ic);
            self.selected_icon = Some(icons.len() - 1);
            changed = true;
        } else if back {
            let ic = icons.remove(i);
            icons.insert(0, ic);
            self.selected_icon = Some(0);
            changed = true;
        } else if delete {
            icons.remove(i);
            self.selected_icon = None;
            changed = true;
        }
        if changed {
            history.record(pi, &before);
        }
        changed
    }

    // ------------------------------------------------------------------ main

    pub fn ui(&mut self, ui: &mut egui::Ui, map: &mut Map, history: &mut History, env: &mut Env) -> Output {
        let mut out = Output::default();
        self.plane = self.plane.min(map.planes.len().saturating_sub(1));
        self.resolve(map, env);
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_gray(18));

        let (pw, ph) = (map.planes[self.plane].width, map.planes[self.plane].height);
        if !self.fitted && rect.width() > 10.0 {
            self.zoom = ((rect.width() - 40.0) / pw as f32).min((rect.height() - 40.0) / ph as f32).clamp(2.0, 128.0);
            self.pan = (rect.size() - vec2(pw as f32, ph as f32) * self.zoom) / 2.0;
            self.fitted = true;
        }

        self.handle_view_input(ui, &resp, rect, env);
        self.handle_edit_input(ui, &resp, map, history, env, rect.min + self.pan, &mut out);
        self.resolve(map, env);
        let origin = rect.min + self.pan;
        let zoom = self.zoom;
        let to_screen = move |x: f32, y: f32| origin + vec2(x, y) * zoom;

        self.draw(&painter, rect, map, env, origin);

        // Hover info and tool preview.
        if let Some(h) = resp.hover_pos().map(|p| (p - origin) / zoom) {
            let (cx, cy) = (h.x.floor() as i32, h.y.floor() as i32);
            let plane = &map.planes[self.plane];
            if plane.contains(cx, cy) {
                out.hover = Some((cx, cy, plane.elevation_at(cx as u32, cy as u32)));
            }
            let col = Color32::from_rgba_unmultiplied(255, 220, 120, 220);
            let outline = Stroke::new(1.5, col);
            let cell = |x: i32, y: i32| Rect::from_min_max(to_screen(x as f32, y as f32), to_screen(x as f32 + 1.0, y as f32 + 1.0));
            match self.tool {
                Tool::Floor | Tool::Elevation => {
                    let lo = -(self.brush - 1) / 2;
                    let r = Rect::from_min_max(
                        to_screen((cx + lo) as f32, (cy + lo) as f32),
                        to_screen((cx + lo + self.brush) as f32, (cy + lo + self.brush) as f32),
                    );
                    painter.rect_stroke(r, 0.0, outline, egui::StrokeKind::Inside);
                }
                Tool::Fill => {
                    painter.rect_stroke(cell(cx, cy), 0.0, outline, egui::StrokeKind::Inside);
                }
                Tool::Wall => {
                    if self.stroke.is_none() {
                        if let Some(e) = plane.nearest_edge(h.x, h.y, 0.5) {
                            let (a, b) = edge_points(e);
                            painter.line_segment([to_screen(a.0, a.1), to_screen(b.0, b.1)], Stroke::new(4.0, col));
                        }
                    }
                }
                Tool::Rect => {
                    if let Some(s) = &self.stroke {
                        let (sx, sy) = (s.start.x.floor() as i32, s.start.y.floor() as i32);
                        let r = Rect::from_min_max(
                            to_screen(sx.min(cx) as f32, sy.min(cy) as f32),
                            to_screen((sx.max(cx) + 1) as f32, (sy.max(cy) + 1) as f32),
                        );
                        painter.rect_stroke(r, 0.0, Stroke::new(2.0, col), egui::StrokeKind::Inside);
                    } else {
                        painter.rect_stroke(cell(cx, cy), 0.0, outline, egui::StrokeKind::Inside);
                    }
                }
                Tool::Icon => {
                    if let Some(id) = env.active_icon {
                        let (x, y) = self.snap_point(h.x, h.y);
                        let scale = self.ghost_scale.unwrap_or_else(|| Self::auto_scale(env, id));
                        let ghost = IconInstance {
                            icon: 0, x, y, angle: self.ghost_angle, scale,
                            mirror_x: false, mirror_y: false, above_walls: true, glow: true,
                        };
                        self.draw_icon(&painter, env, Some(id), &ghost, origin, 0.6);
                    }
                }
                Tool::Select => {}
            }
        }
        out
    }

    fn snap_point(&self, x: f32, y: f32) -> (f32, f32) {
        if self.snap {
            ((x * 2.0).round() / 2.0, (y * 2.0).round() / 2.0)
        } else {
            (x, y)
        }
    }

    fn handle_view_input(&mut self, ui: &egui::Ui, resp: &egui::Response, rect: Rect, env: &mut Env) {
        // Pan with the middle mouse button, or Space + left drag.
        let space = ui.input(|i| i.key_down(Key::Space)) && !ui.ctx().egui_wants_keyboard_input();
        if resp.dragged_by(PointerButton::Middle) || (space && resp.dragged_by(PointerButton::Primary)) {
            self.pan += resp.drag_delta();
        }
        if !resp.hovered() {
            return;
        }
        let Some(mouse) = resp.hover_pos() else { return };
        let events = ui.input(|i| i.events.clone());
        for ev in events {
            if let egui::Event::MouseWheel { unit, delta, modifiers, .. } = ev {
                let d = if delta.y != 0.0 { delta.y } else { delta.x };
                let steps = match unit {
                    egui::MouseWheelUnit::Point => d / 50.0,
                    egui::MouseWheelUnit::Line => d,
                    egui::MouseWheelUnit::Page => d * 10.0,
                };
                if modifiers.ctrl || modifiers.command {
                    self.rotate(-steps.signum() * 15.0, env);
                } else if modifiers.alt {
                    self.resize(1.1f32.powf(steps), env);
                } else {
                    let old = self.zoom;
                    self.zoom = (self.zoom * 1.15f32.powf(steps)).clamp(1.0, 400.0);
                    // Keep the point under the cursor still.
                    let local = mouse - rect.min - self.pan;
                    self.pan -= local * (self.zoom / old - 1.0);
                }
            }
        }
    }

    fn rotate(&mut self, deg: f32, _env: &mut Env) {
        if self.tool == Tool::Icon {
            self.ghost_angle = (self.ghost_angle + deg).rem_euclid(360.0);
        } else {
            self.pending_rotate += deg;
        }
    }

    fn resize(&mut self, factor: f32, env: &mut Env) {
        if self.tool == Tool::Icon {
            let base = match (self.ghost_scale, env.active_icon) {
                (Some(s), _) => s,
                (None, Some(id)) => Self::auto_scale(env, id),
                (None, None) => 1.0,
            };
            self.ghost_scale = Some((base * factor).clamp(0.05, 20.0));
        } else {
            self.pending_scale *= factor;
        }
    }

    // ------------------------------------------------------------------ editing

    #[allow(clippy::too_many_arguments)]
    fn handle_edit_input(
        &mut self,
        ui: &egui::Ui,
        resp: &egui::Response,
        map: &mut Map,
        history: &mut History,
        env: &mut Env,
        origin: Pos2,
        out: &mut Output,
    ) {
        let pi = self.plane;
        let typing = ui.ctx().egui_wants_keyboard_input();
        let hover = resp.hover_pos().map(|p| ((p - origin) / self.zoom).to_pos2());

        // Keyboard shortcuts.
        if !typing {
            let keys = ui.input(|i| {
                let plain = !i.modifiers.ctrl && !i.modifiers.command && !i.modifiers.alt;
                let mut tool = None;
                for (k, t) in [
                    (Key::V, Tool::Select),
                    (Key::B, Tool::Floor),
                    (Key::G, Tool::Fill),
                    (Key::R, Tool::Rect),
                    (Key::W, Tool::Wall),
                    (Key::H, Tool::Elevation),
                    (Key::I, Tool::Icon),
                ] {
                    if plain && i.key_pressed(k) {
                        tool = Some(t);
                    }
                }
                let ctrl = i.modifiers.ctrl || i.modifiers.command;
                (
                    tool,
                    plain && i.key_pressed(Key::Q),
                    plain && i.key_pressed(Key::E),
                    i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                    i.key_pressed(Key::OpenBracket),
                    i.key_pressed(Key::CloseBracket),
                    ctrl && (i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals)),
                    ctrl && i.key_pressed(Key::Minus),
                    i.key_pressed(Key::Escape),
                )
            });
            let (tool, q, e, del, smaller, bigger, up, down, esc) = keys;
            if let Some(t) = tool {
                self.tool = t;
            }
            if q {
                self.rotate(-15.0, env);
            }
            if e {
                self.rotate(15.0, env);
            }
            let bi = BRUSH_SIZES.iter().position(|&b| b == self.brush).unwrap_or(0);
            if smaller {
                self.brush = BRUSH_SIZES[bi.saturating_sub(1)];
            }
            if bigger {
                self.brush = BRUSH_SIZES[(bi + 1).min(BRUSH_SIZES.len() - 1)];
            }
            if esc {
                self.selected_icon = None;
            }
            if del && self.tool == Tool::Select {
                if let Some(i) = self.selected_icon.take() {
                    if i < map.planes[pi].icons.len() {
                        history.record(pi, &map.planes[pi]);
                        map.planes[pi].icons.remove(i);
                        out.changed = true;
                    }
                }
            }
            // Ctrl+Plus / Ctrl+Minus: raise or lower the ground under the brush.
            if (up || down) && self.stroke.is_none() {
                if let Some(h) = hover {
                    history.record(pi, &map.planes[pi]);
                    let mut any = false;
                    for (x, y) in brush_cells(h.x.floor() as i32, h.y.floor() as i32, self.brush) {
                        any |= map.planes[pi].raise(x, y, if up { 1 } else { -1 });
                    }
                    history.discard_if_unchanged(map);
                    out.changed |= any;
                }
            }
        }

        // Rotation / resizing of the selected icon (keys or wheel).
        if self.pending_rotate != 0.0 || self.pending_scale != 1.0 {
            if let Some(i) = self.selected_icon.filter(|&i| i < map.planes[pi].icons.len()) {
                history.record(pi, &map.planes[pi]);
                let ic = &mut map.planes[pi].icons[i];
                ic.angle = (ic.angle + self.pending_rotate).rem_euclid(360.0);
                ic.scale = (ic.scale * self.pending_scale).clamp(0.05, 20.0);
                out.changed = true;
            }
            self.pending_rotate = 0.0;
            self.pending_scale = 1.0;
        }

        let (p_pressed, s_pressed, p_down, s_down, space, latest) = ui.input(|i| {
            (
                i.pointer.button_pressed(PointerButton::Primary),
                i.pointer.button_pressed(PointerButton::Secondary),
                i.pointer.primary_down(),
                i.pointer.secondary_down(),
                i.key_down(Key::Space),
                i.pointer.latest_pos(),
            )
        });
        let pos = latest.map(|p| ((p - origin) / self.zoom).to_pos2());

        // Start a new action.
        if self.stroke.is_none() && resp.hovered() && !(space && !typing) && (p_pressed || s_pressed) {
            if let Some(p) = pos {
                let button = if p_pressed { PointerButton::Primary } else { PointerButton::Secondary };
                self.begin(button, p, map, history, env, out);
            }
        }

        // Continue or finish it.
        if let Some(mut s) = self.stroke.take() {
            let down = if s.button == PointerButton::Primary { p_down } else { s_down };
            if let Some(p) = pos {
                let dist = (p - s.last).length();
                if dist > 0.0 {
                    let steps = (dist / 0.2).ceil().max(1.0) as usize;
                    for k in 1..=steps {
                        let q = s.last + (p - s.last) * (k as f32 / steps as f32);
                        self.apply(&mut s, q, map);
                    }
                }
                s.last = p;
            }
            if down {
                self.stroke = Some(s);
            } else {
                if self.tool == Tool::Rect {
                    let p = pos.unwrap_or(s.last);
                    let (ax, bx) = (s.start.x.floor() as i32, p.x.floor() as i32);
                    let (ay, by) = (s.start.y.floor() as i32, p.y.floor() as i32);
                    for y in ay.min(by)..=ay.max(by) {
                        for x in ax.min(bx)..=ax.max(bx) {
                            s.changed |= map.planes[pi].set_floor(x, y, s.paint);
                        }
                    }
                }
                history.discard_if_unchanged(map);
                out.changed |= s.changed;
            }
        }
    }

    fn begin(&mut self, button: PointerButton, p: Pos2, map: &mut Map, history: &mut History, env: &mut Env, out: &mut Output) {
        let pi = self.plane;
        let primary = button == PointerButton::Primary;
        let (cx, cy) = (p.x.floor() as i32, p.y.floor() as i32);
        let mut s = StrokeState {
            button,
            last: p,
            start: p,
            visited: HashSet::new(),
            paint: NONE,
            wall_axis: None,
            icon_offset: Vec2::ZERO,
            changed: false,
        };
        let assets = env.assets;
        let active_terrain = env.active_terrain;
        let terrain_paint = |map: &mut Map| active_terrain.map(|id| map.terrain_index(asset_ref(&assets[id as usize])));
        match self.tool {
            Tool::Floor | Tool::Fill | Tool::Rect if !primary => {
                // Eyedropper.
                if map.planes[pi].contains(cx, cy) {
                    let t = map.planes[pi].floor_at(cx as u32, cy as u32);
                    out.picked_terrain = map.terrain_palette.get(t as usize).and_then(|r| env.index.find(AssetKind::Terrain, r));
                }
            }
            Tool::Floor | Tool::Rect => {
                let Some(t) = terrain_paint(map) else { return };
                s.paint = t;
                history.record(pi, &map.planes[pi]);
                self.apply(&mut s, p, map);
                self.stroke = Some(s);
            }
            Tool::Fill => {
                let Some(t) = terrain_paint(map) else { return };
                history.record(pi, &map.planes[pi]);
                out.changed |= map.planes[pi].bucket_fill(cx, cy, t) > 0;
                history.discard_if_unchanged(map);
            }
            Tool::Wall => {
                if primary {
                    let Some(t) = terrain_paint(map) else { return };
                    s.paint = t;
                }
                history.record(pi, &map.planes[pi]);
                if let Some(e) = map.planes[pi].nearest_edge(p.x, p.y, 0.5) {
                    s.changed |= map.planes[pi].set_wall(e, s.paint);
                }
                self.stroke = Some(s);
            }
            Tool::Elevation => {
                if !primary && self.elevation_mode == ElevationMode::Set {
                    if map.planes[pi].contains(cx, cy) {
                        self.set_level = map.planes[pi].elevation_at(cx as u32, cy as u32);
                    }
                    return;
                }
                history.record(pi, &map.planes[pi]);
                self.apply(&mut s, p, map);
                self.stroke = Some(s);
            }
            Tool::Icon => {
                if !primary {
                    self.ghost_angle = 0.0;
                    self.ghost_scale = None;
                    return;
                }
                let Some(id) = env.active_icon else { return };
                let scale = self.ghost_scale.unwrap_or_else(|| Self::auto_scale(env, id));
                let icon = map.icon_index(asset_ref(&env.assets[id as usize]));
                let (x, y) = self.snap_point(p.x, p.y);
                history.record(pi, &map.planes[pi]);
                map.planes[pi].icons.push(IconInstance {
                    icon, x, y, angle: self.ghost_angle, scale,
                    mirror_x: false, mirror_y: false, above_walls: true, glow: true,
                });
                out.changed = true;
            }
            Tool::Select => {
                if !primary {
                    return;
                }
                let (resolved, icon_tex) = (&self.resolved_icons, &*env.icon_tex);
                let hit = map.planes[pi]
                    .icon_at(p.x, p.y, |i| Self::icon_size(icon_tex, assets, resolved.get(i as usize).copied().flatten()));
                self.selected_icon = hit;
                if let Some(i) = hit {
                    let ic = &map.planes[pi].icons[i];
                    s.icon_offset = vec2(ic.x - p.x, ic.y - p.y);
                    history.record(pi, &map.planes[pi]);
                    self.stroke = Some(s);
                }
            }
        }
    }

    /// Applies the current stroke at point `p` (in squares).
    fn apply(&self, s: &mut StrokeState, p: Pos2, map: &mut Map) {
        let plane = &mut map.planes[self.plane];
        let primary = s.button == PointerButton::Primary;
        let (cx, cy) = (p.x.floor() as i32, p.y.floor() as i32);
        match self.tool {
            Tool::Floor => {
                for (x, y) in brush_cells(cx, cy, self.brush) {
                    if s.visited.insert((x, y)) {
                        s.changed |= plane.set_floor(x, y, s.paint);
                    }
                }
            }
            Tool::Elevation => {
                for (x, y) in brush_cells(cx, cy, self.brush) {
                    // Each square changes at most once per stroke.
                    if s.visited.insert((x, y)) {
                        s.changed |= match (self.elevation_mode, primary) {
                            (ElevationMode::Raise, true) | (ElevationMode::Lower, false) => plane.raise(x, y, 1),
                            (ElevationMode::Lower, true) | (ElevationMode::Raise, false) => plane.raise(x, y, -1),
                            (ElevationMode::Set, _) => plane.set_elevation(x, y, self.set_level),
                        };
                    }
                }
            }
            Tool::Wall => {
                if s.wall_axis.is_none() {
                    let d = p - s.start;
                    if d.length() > 0.4 {
                        s.wall_axis = Some(d.x.abs() > d.y.abs());
                    }
                }
                if p.x < 0.0 || p.y < 0.0 {
                    return;
                }
                let e = match s.wall_axis {
                    Some(true) => Some(Edge::H { x: p.x.floor() as u32, y: p.y.round() as u32 }),
                    Some(false) => Some(Edge::V { x: p.x.round() as u32, y: p.y.floor() as u32 }),
                    None => plane.nearest_edge(p.x, p.y, 0.5),
                };
                if let Some(e) = e {
                    s.changed |= plane.set_wall(e, s.paint);
                }
            }
            Tool::Select => {
                if let Some(i) = self.selected_icon.filter(|&i| i < plane.icons.len()) {
                    let target = p + s.icon_offset;
                    let (x, y) = self.snap_point(target.x, target.y);
                    let ic = &mut plane.icons[i];
                    if ic.x != x || ic.y != y {
                        ic.x = x;
                        ic.y = y;
                        s.changed = true;
                    }
                }
            }
            Tool::Rect | Tool::Fill | Tool::Icon => {}
        }
    }

    // ------------------------------------------------------------------ drawing

    fn terrain_tex(&self, t: u16, env: &mut Env) -> Option<(TextureId, (u32, u32))> {
        self.resolved_terrain
            .get(t as usize)
            .copied()
            .flatten()
            .and_then(|id| tex_info(env.terrain_tex, env.assets, env.roots, id))
            .map(|(tex, o)| (tex, repeat(o)))
    }

    fn draw(&self, painter: &egui::Painter, clip: Rect, map: &Map, env: &mut Env, origin: Pos2) {
        let plane = &map.planes[self.plane];
        let z = self.zoom;
        let to_screen = |x: f32, y: f32| origin + vec2(x, y) * z;
        let sq = |x: u32, y: u32| Rect::from_min_max(to_screen(x as f32, y as f32), to_screen(x as f32 + 1.0, y as f32 + 1.0));

        // Visible squares only.
        let x0 = (((clip.min.x - origin.x) / z).floor().max(0.0) as u32).min(plane.width);
        let x1 = (((clip.max.x - origin.x) / z).ceil().max(0.0) as u32).min(plane.width);
        let y0 = (((clip.min.y - origin.y) / z).floor().max(0.0) as u32).min(plane.height);
        let y1 = (((clip.max.y - origin.y) / z).ceil().max(0.0) as u32).min(plane.height);

        let map_rect = Rect::from_min_max(to_screen(0.0, 0.0), to_screen(plane.width as f32, plane.height as f32));
        painter.rect_filled(map_rect, 0.0, Color32::from_gray(30));

        // Floors, batched into one mesh per texture.
        let mut info: HashMap<u16, Option<(TextureId, (u32, u32))>> = HashMap::new();
        let mut meshes: HashMap<TextureId, Mesh> = HashMap::new();
        let mut flat = Mesh::default();
        for y in y0..y1 {
            for x in x0..x1 {
                let t = plane.floor_at(x, y);
                if t == NONE {
                    continue;
                }
                let ti = *info.entry(t).or_insert_with(|| self.terrain_tex(t, env));
                match ti {
                    Some((tex, (rw, rh))) => {
                        let (u, v) = ((x % rw) as f32 / rw as f32, (y % rh) as f32 / rh as f32);
                        let uv = Rect::from_min_size(pos2(u, v), vec2(1.0 / rw as f32, 1.0 / rh as f32));
                        meshes.entry(tex).or_insert_with(|| Mesh::with_texture(tex)).add_rect_with_uv(sq(x, y), uv, Color32::WHITE);
                    }
                    None => {
                        let id = self.resolved_terrain.get(t as usize).copied().flatten();
                        let missing = id.is_none_or(|id| env.terrain_tex.failed(id));
                        flat.add_colored_rect(sq(x, y), if missing { MISSING } else { LOADING });
                    }
                }
            }
        }
        for (_, m) in meshes {
            painter.add(Shape::mesh(m));
        }
        painter.add(Shape::mesh(flat));

        // Elevation: brighter when high, darker when low, and a shaded drop between levels.
        // (A quick preview; proper cliffs come with the shading step.)
        let mut elev = Mesh::default();
        let lvl = |x: u32, y: u32| plane.elevation_at(x, y) as i32;
        let cliff = |d: i32| Color32::from_black_alpha((60 + 40 * d.abs()).min(200) as u8);
        for y in y0..y1 {
            for x in x0..x1 {
                let l = lvl(x, y);
                if l != 0 {
                    let c = if l > 0 { Color32::from_white_alpha((l * 14) as u8) } else { Color32::from_black_alpha((-l * 42) as u8) };
                    elev.add_colored_rect(sq(x, y), c);
                }
                if x + 1 < plane.width {
                    let d = l - lvl(x + 1, y);
                    if d != 0 {
                        let (ex, w) = (x as f32 + 1.0, 0.12 * d.abs() as f32);
                        let (a, b) = if d > 0 { (ex, ex + w) } else { (ex - w, ex) };
                        elev.add_colored_rect(Rect::from_min_max(to_screen(a, y as f32), to_screen(b, y as f32 + 1.0)), cliff(d));
                    }
                }
                if y + 1 < plane.height {
                    let d = l - lvl(x, y + 1);
                    if d != 0 {
                        let (ey, w) = (y as f32 + 1.0, 0.12 * d.abs() as f32);
                        let (a, b) = if d > 0 { (ey, ey + w) } else { (ey - w, ey) };
                        elev.add_colored_rect(Rect::from_min_max(to_screen(x as f32, a), to_screen(x as f32 + 1.0, b)), cliff(d));
                    }
                }
            }
        }
        painter.add(Shape::mesh(elev));

        if self.show_grid && z >= 6.0 {
            let c = Stroke::new(1.0, Color32::from_black_alpha(if z >= 20.0 { 60 } else { 35 }));
            for x in x0..=x1 {
                painter.line_segment([to_screen(x as f32, y0 as f32), to_screen(x as f32, y1 as f32)], c);
            }
            for y in y0..=y1 {
                painter.line_segment([to_screen(x0 as f32, y as f32), to_screen(x1 as f32, y as f32)], c);
            }
        }

        // Icons below walls, walls, then the other icons.
        let visible = |ic: &IconInstance| {
            let r = 4.0 * ic.scale.max(1.0) + 8.0;
            ic.x + r >= x0 as f32 && ic.x - r <= x1 as f32 && ic.y + r >= y0 as f32 && ic.y - r <= y1 as f32
        };
        for ic in plane.icons.iter().filter(|ic| !ic.above_walls && visible(ic)) {
            let a = self.resolved_icons.get(ic.icon as usize).copied().flatten();
            self.draw_icon(painter, env, a, ic, origin, 1.0);
        }
        self.draw_walls(painter, plane, env, origin, (x0, x1, y0, y1));
        for ic in plane.icons.iter().filter(|ic| ic.above_walls && visible(ic)) {
            let a = self.resolved_icons.get(ic.icon as usize).copied().flatten();
            self.draw_icon(painter, env, a, ic, origin, 1.0);
        }

        // Selection outline.
        if let Some(ic) = self.selected_icon.and_then(|i| plane.icons.get(i)) {
            let a = self.resolved_icons.get(ic.icon as usize).copied().flatten();
            let (w, h) = Self::icon_size(env.icon_tex, env.assets, a);
            let pts = self.icon_corners(ic, w, h, origin, 1.0).to_vec();
            painter.add(Shape::closed_line(pts, Stroke::new(2.0, Color32::from_rgb(90, 200, 255))));
        }

        painter.rect_stroke(map_rect, 0.0, Stroke::new(1.0, Color32::from_gray(90)), egui::StrokeKind::Outside);
    }

    fn draw_walls(&self, painter: &egui::Painter, plane: &Plane, env: &mut Env, origin: Pos2, (x0, x1, y0, y1): (u32, u32, u32, u32)) {
        let z = self.zoom;
        let to_screen = |x: f32, y: f32| origin + vec2(x, y) * z;
        let half = 0.11f32;
        let mut shadow = Mesh::default();
        let mut flat = Mesh::default();
        let mut meshes: HashMap<TextureId, Mesh> = HashMap::new();
        let mut info: HashMap<u16, Option<(TextureId, (u32, u32))>> = HashMap::new();
        let mut walls = Vec::new();
        for y in y0.saturating_sub(1)..(y1 + 1).min(plane.height + 1) {
            for x in x0.saturating_sub(1)..(x1 + 1).min(plane.width + 1) {
                for e in [Edge::V { x, y }, Edge::H { x, y }] {
                    let t = plane.wall(e);
                    if t != NONE {
                        walls.push((e, t));
                    }
                }
            }
        }
        for (e, t) in walls {
            let ((ax, ay), (bx, by)) = edge_points(e);
            // Extended by half the thickness so corners join cleanly.
            let r = Rect::from_min_max(pos2(ax.min(bx) - half, ay.min(by) - half), pos2(ax.max(bx) + half, ay.max(by) + half));
            let sr = Rect::from_min_max(to_screen(r.min.x, r.min.y), to_screen(r.max.x, r.max.y));
            shadow.add_colored_rect(sr.expand(0.12 * z), Color32::from_black_alpha(60));
            shadow.add_colored_rect(sr.expand(0.05 * z), Color32::from_black_alpha(90));
            match *info.entry(t).or_insert_with(|| self.terrain_tex(t, env)) {
                Some((tex, (rw, rh))) => {
                    let (rw, rh) = (rw as f32, rh as f32);
                    let (u, v) = (r.min.x.rem_euclid(rw), r.min.y.rem_euclid(rh));
                    let uv = Rect::from_min_max(pos2(u / rw, v / rh), pos2((u + r.width()) / rw, (v + r.height()) / rh));
                    meshes.entry(tex).or_insert_with(|| Mesh::with_texture(tex)).add_rect_with_uv(sr, uv, Color32::WHITE);
                }
                None => flat.add_colored_rect(sr, Color32::from_gray(70)),
            }
        }
        painter.add(Shape::mesh(shadow));
        for (_, m) in meshes {
            painter.add(Shape::mesh(m));
        }
        painter.add(Shape::mesh(flat));
    }

    fn icon_corners(&self, ic: &IconInstance, w: f32, h: f32, origin: Pos2, grow: f32) -> [Pos2; 4] {
        let (hw, hh) = (w * ic.scale * grow / 2.0, h * ic.scale * grow / 2.0);
        let (s, c) = ic.angle.to_radians().sin_cos();
        let centre = origin + vec2(ic.x, ic.y) * self.zoom;
        [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)].map(|(lx, ly)| centre + vec2(lx * c - ly * s, lx * s + ly * c) * self.zoom)
    }

    fn draw_icon(&self, painter: &egui::Painter, env: &mut Env, asset: Option<u32>, ic: &IconInstance, origin: Pos2, alpha: f32) {
        let info = asset.and_then(|id| tex_info(env.icon_tex, env.assets, env.roots, id));
        let (w, h) = Self::icon_size(env.icon_tex, env.assets, asset);
        let Some((tex, _)) = info else {
            // Not loaded yet (or missing): an outline as placeholder.
            let col = if asset.is_none_or(|id| env.icon_tex.failed(id)) { MISSING } else { Color32::from_gray(120) };
            let pts = self.icon_corners(ic, w, h, origin, 1.0).to_vec();
            painter.add(Shape::closed_line(pts, Stroke::new(1.0, col)));
            return;
        };
        let (u0, u1) = if ic.mirror_x { (1.0, 0.0) } else { (0.0, 1.0) };
        let (v0, v1) = if ic.mirror_y { (1.0, 0.0) } else { (0.0, 1.0) };
        let uvs = [pos2(u0, v0), pos2(u1, v0), pos2(u1, v1), pos2(u0, v1)];
        let quad = |grow: f32, color: Color32| {
            let mut m = Mesh::with_texture(tex);
            for (p, uv) in self.icon_corners(ic, w, h, origin, grow).into_iter().zip(uvs) {
                m.vertices.push(Vertex { pos: p, uv, color });
            }
            m.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
            Shape::mesh(m)
        };
        if ic.glow && alpha >= 1.0 {
            // Quick preview of the soft dark glow; the final look comes with the shading step.
            painter.add(quad(1.10, Color32::from_black_alpha(45)));
            painter.add(quad(1.05, Color32::from_black_alpha(70)));
        }
        painter.add(quad(1.0, Color32::from_white_alpha((alpha * 255.0) as u8)));
    }
}
