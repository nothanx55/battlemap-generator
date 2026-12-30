//! The map view: drawing the map and handling the editing tools.

use crate::render::{Detail, FenceLook, Frame, Look, MapRenderer};
use crate::textures::TextureCache;
use bm_core::assets::{Asset, AssetKind, Attrs};
use bm_core::library::{asset_path, asset_ref, AssetIndex, LibraryRoot};
use bm_core::map::{AssetRef, Edge, History, IconInstance, IconLink, Map, PatchLook, Plane, Turn, WallWindow, WindowAlign, MAX_ELEVATION, MIN_ELEVATION, NONE};
use bm_core::scheme::{Marker, MarkerKind};
use eframe::egui::{
    self, epaint::Vertex, pos2, vec2, Color32, Key, Mesh, PointerButton, Pos2, Rect, Sense, Shape, Stroke, TextureId,
    Vec2,
};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallMode {
    /// Walls along square edges.
    Build,
    /// Whole squares as solid walls.
    Solid,
    Window,
    /// Click walls to make them give way where they meet others (or back).
    Joints,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Floor,
    Fill,
    Rect,
    Wall,
    /// Click a wall, floor patch or solid block: all of it that is joined and looks the same
    /// takes the chosen terrain.
    Replace,
    Elevation,
    Icon,
    /// Keys, priority keys and blocked squares of a scheme room.
    Markers,
}

impl Tool {
    /// Tool, name, shortcut key.
    pub const ALL: [(Tool, &'static str, &'static str); 9] = [
        (Tool::Select, "Select", "S"),
        (Tool::Floor, "Terrain", "T"),
        (Tool::Fill, "Fill", "F"),
        (Tool::Rect, "Box", "B"),
        (Tool::Wall, "Walls", "W"),
        (Tool::Replace, "Replace", "R"),
        (Tool::Elevation, "Elevation", "E"),
        (Tool::Icon, "Icons", "I"),
        (Tool::Markers, "Room markers", "K"),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|t| t.0 == self).map_or("", |t| t.1)
    }

    /// Short help shown in the corner panel for this tool.
    pub fn hints(self) -> &'static [&'static str] {
        match self {
            Tool::Select => &[
                "Click an icon to select it, drag to move it",
                "Right click: pick an icon, a wall or the terrain",
                "Drag on an empty spot: mark an area (to make a room)",
                "X: rotate · Ctrl+wheel: rotate · Alt+wheel: resize",
                "M / Shift+M: mirror · < >: under / over walls",
                "U / O: under / over all icons · Shift+S: shadow",
                "Delete: remove · In rooms: % or hold C + wheel: chance to appear",
            ],
            Tool::Floor | Tool::Rect | Tool::Fill => &[
                "Right click: pick terrain (and its height), also under icons",
                "Shift+right click: select an icon there · Ctrl+right click: cut it",
                "1-5 or [ ]: brush size · Shift+T: choose terrain",
                "Ctrl +/-: raise / lower ground under cursor",
                "X: turn terrain · M / Shift+M: mirror / flip it",
            ],
            Tool::Replace => &[
                "Swaps one texture for another in one click:",
                "1. Choose the new terrain (Shift+T, or right click something on the map)",
                "2. Point at a wall, a floor patch or a solid block: what changes is outlined",
                "3. Click: all of it joined together and looking the same changes",
                "Shift+click: every one of that look on the whole map",
                "Ctrl+Shift+click: every one of that look on this level only",
                "Heights, windows and patch settings stay",
            ],
            Tool::Wall => &[
                "Line walls: drag along square edges · Solid walls: paint whole squares",
                "Windows: click walls to put windows in; right click removes one",
                "Joints: click a wall section so it gives way where walls meet",
                "D: delete the wall (Solid: the solid square) under the cursor",
                "Right click: pick the wall under the cursor",
                "Shift+T: choose wall terrain",
                "X: turn its picture · M / Shift+M: mirror / flip it",
            ],
            Tool::Elevation => &[
                "Raises or lowers ground whatever its terrain",
                "Right click: the opposite · 1-5: brush size",
                "Ctrl +/-: raise / lower under cursor",
                "L over a height edge: slope on / off (hold L and move along it)",
                "P: pick the height patch under the cursor (its own edges)",
            ],
            Tool::Icon => &[
                "Click to place · Right click: pick the icon under the cursor, or on empty ground put the icon away",
                "Ctrl+right click: cut a placed icon (to place again)",
                "Shift+right click: select a placed icon and edit it",
                "X: rotate (Shift+X: step) · Ctrl+wheel: rotate",
                "Alt+wheel: resize · M / Shift+M: mirror",
                "< >: under / over walls · U / O: under / over all icons",
                "Shift+S: shadow · G: snap",
                "Delete: remove icon under cursor · Shift+I or I again: choose icon",
                "In rooms: % or hold C + wheel: chance to appear",
            ],
            Tool::Markers => &[
                "Click or drag: put the chosen marker on squares",
                "Right click or drag: remove markers",
                "Keys: where this room may be attached (same number)",
                "Blocked: nothing else may be placed there",
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElevationMode {
    Raise,
    Lower,
    Set,
    /// Click or drag over height edges to make the ground slope there (right button: undo).
    Slope,
}

pub struct Env<'a> {
    pub assets: &'a [Asset],
    pub roots: &'a [LibraryRoot],
    pub index: &'a AssetIndex,
    pub terrain_tex: &'a mut TextureCache,
    pub icon_tex: &'a mut TextureCache,
    pub active_terrain: Option<u32>,
    pub active_icon: Option<u32>,
    /// Terrains painted mixed at random, one per square (empty: just `active_terrain`).
    pub active_mix: &'a [u32],
    /// Saved mixes (name -> terrain settings keys), for border rules made with a whole mix.
    pub mixes: &'a std::collections::BTreeMap<String, Vec<String>>,
}

#[derive(Default)]
pub struct Output {
    /// Terrain picked up with the right mouse button.
    pub picked_terrain: Option<u32>,
    /// Icon type picked up with the right mouse button.
    pub picked_icon: Option<u32>,
    /// Size of the icon picked or cut with the right mouse button.
    pub picked_scale: Option<f32>,
    /// Right click on empty ground with the Icons tool: put the icon in hand away.
    pub drop_icon: bool,
    /// An icon was placed: its type and size (to remember the size for next time).
    pub placed: Option<(u32, f32)>,
    pub changed: bool,
    /// Square under the cursor and its height.
    pub hover: Option<(i32, i32, i8)>,
}

/// How grid lines look.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GridStyle {
    /// true: engraved lines like Floorplan Generator's (a dark line with a light line beside it).
    pub beveled: bool,
    /// Colour and width (in screen pixels) of the simple style.
    pub color: [u8; 4],
    pub width: f32,
    /// Thickness of the beveled lines (1 = one picture pixel at 64 pixels per square, as in
    /// Floorplan Generator).
    pub bevel: f32,
}

impl Default for GridStyle {
    fn default() -> Self {
        Self { beveled: true, color: [0, 0, 0, 90], width: 1.0, bevel: 1.0 }
    }
}

pub const BRUSH_SIZES: [i32; 5] = [1, 2, 3, 5, 9];

pub struct Canvas {
    /// The random mix being painted (map terrain numbers) and this stroke's dice.
    mix: Vec<u16>,
    mix_seed: u32,
    pub tool: Tool,
    pub brush: i32,
    pub elevation_mode: ElevationMode,
    pub set_level: i8,
    pub show_grid: bool,
    pub grid_style: GridStyle,
    pub snap: bool,
    pub plane: usize,
    pub selected_icon: Option<usize>,
    /// Rotation and size for the next placed icon (None = automatic).
    pub ghost_angle: f32,
    pub ghost_scale: Option<f32>,
    /// Random size factor for the icon in hand (from an icon preset that varies sizes), on top
    /// of `ghost_scale`; 1 for none.
    pub ghost_vary: f32,
    pub ghost_mirror_x: bool,
    pub ghost_mirror_y: bool,
    /// How terrain is laid down when painting (turned / mirrored).
    pub terrain_turn: Turn,
    pub ghost_above_walls: bool,
    pub ghost_glow: bool,
    /// Opacity of icons put down (1 = as the picture is).
    pub ghost_opacity: f32,
    /// Chance (percent) that icons put down in a room appear when the room is used.
    pub ghost_chance: u8,
    /// The little box the % key opens to type a chance in.
    chance_box: Option<ChanceBox>,
    /// Wheel turned while C is held, not yet a whole step.
    chance_wheel: f32,
    /// Chance steps (of 5) for the selected icon, from the wheel.
    pending_chance: i32,
    /// Icons put down show only on walls.
    pub ghost_on_walls: bool,
    pub ghost_under_grid: bool,
    /// Stretch across and along the icon in hand (taken from an icon picked off the map).
    pub ghost_stretch: (f32, f32),
    /// Right-clicking picks an icon only where its picture is drawn, not its see-through parts.
    pub pick_by_pixels: bool,
    /// What one square measures, for the icon measurements (amount, unit).
    pub unit: (f32, String),
    /// Show the measured size of the icon in hand / selected on the map.
    pub measure: bool,
    /// Measured size (in squares, across and along the picture) of the icon in hand and of the
    /// selected icon, as last drawn.
    measured_ghost: Option<(f32, f32)>,
    measured_sel: Option<(f32, f32)>,
    /// Walls tool: build walls or put windows in them.
    pub wall_mode: WallMode,
    pub window_align: WindowAlign,
    /// Share of the wall section a new window takes.
    pub window_size: f32,
    /// Share of the wall's thickness new windows take.
    pub window_width: f32,
    /// New windows start the wall's picture anew.
    pub window_fresh: bool,
    /// Height of new walls; None = as high as the higher floor beside them.
    pub wall_level: Option<i8>,
    /// The terrain patch picked with P: level and one of its squares.
    pub selected_patch: Option<(usize, u32, u32)>,
    /// Height patch picked with P in the Elevation tool (level, a square of it).
    pub selected_height: Option<(usize, u32, u32)>,
    /// Area marked with the Select tool: level, first square, width and height (in squares).
    pub area: Option<(usize, u32, u32, u32, u32)>,
    /// Name for a room made from the area.
    pub area_name: String,
    /// While S is held: whether edges passed over become slopes (true) or edges again.
    slope_drag: Option<bool>,
    pub ghost_layer: i8,
    /// Height that painted floors get (picked up with the right mouse button); None keeps heights.
    pub paint_level: Option<i8>,
    /// Degrees turned by X.
    pub rotate_step: f32,
    /// Set while a window covers the map, so keys and clicks do not reach it.
    pub locked: bool,
    /// Set while exporting: no input, no cursor preview, no selection outline.
    pub exporting: bool,
    /// Line widths in screen pixels are multiplied by this (an export draws enlarged, then
    /// shrinks the picture).
    pub line_scale: f32,
    /// Markers of the scheme room being edited (None when editing an ordinary map).
    pub markers: Option<Vec<Marker>>,
    pub marker_kind: MarkerKind,
    pub marker_number: u32,
    /// Colours, finding, selecting and moving keys of the scheme room.
    pub keys: crate::keys::KeyTools,
    /// A scheme room following the mouse, to be put down with a click.
    pub placing: Option<crate::place::Placing>,
    /// The last "Clear icons" choice for putting rooms down, kept for the next room.
    pub place_clear: crate::place::ClearIcons,
    /// Waiting for a click on the icon that the icon with this index should depend on.
    pub linking: Option<(usize, bool)>,
    ctrl_held: bool,
    shift_held: bool,
    zoom: f32,
    pan: Vec2,
    fitted: bool,
    stroke: Option<StrokeState>,
    pending_rotate: f32,
    pending_scale: f32,
    pub layer: MapLayer,
    /// Loaded reference maps and pictures, by path.
    pub refs: std::collections::HashMap<String, crate::reference::RefView>,
    /// Reference (index in the map's list) that Alt+drag moves.
    pub ref_move: Option<usize>,
    /// Alt+drag in progress: pointer start and the reference's start position.
    ref_drag: Option<(Pos2, f32, f32)>,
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
    /// Select tool: dragging out an area (see `Canvas::area`).
    area: bool,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            mix: Vec::new(),
            mix_seed: 0x9e37_79b9,
            tool: Tool::Floor,
            brush: 1,
            elevation_mode: ElevationMode::Raise,
            set_level: 1,
            show_grid: true,
            grid_style: GridStyle::default(),
            snap: false,
            plane: 0,
            selected_icon: None,
            ghost_angle: 0.0,
            ghost_scale: None,
            ghost_vary: 1.0,
            ghost_mirror_x: false,
            ghost_mirror_y: false,
            terrain_turn: Turn::default(),
            ghost_above_walls: false,
            ghost_glow: true,
            ghost_opacity: 1.0,
            ghost_chance: 100,
            chance_box: None,
            chance_wheel: 0.0,
            pending_chance: 0,
            ghost_on_walls: false,
            ghost_under_grid: false,
            ghost_stretch: (1.0, 1.0),
            pick_by_pixels: true,
            unit: (1.0, "m".to_string()),
            measure: false,
            measured_ghost: None,
            measured_sel: None,
            wall_mode: WallMode::Build,
            window_align: WindowAlign::Middle,
            window_size: 0.5,
            window_width: 1.0,
            window_fresh: true,
            wall_level: None,
            selected_patch: None,
            selected_height: None,
            area: None,
            area_name: "New room".into(),
            slope_drag: None,
            ghost_layer: 0,
            paint_level: None,
            rotate_step: 15.0,
            locked: false,
            exporting: false,
            line_scale: 1.0,
            markers: None,
            marker_kind: MarkerKind::Key,
            marker_number: 1,
            keys: Default::default(),
            placing: None,
            place_clear: Default::default(),
            linking: None,
            ctrl_held: false,
            shift_held: false,
            zoom: 32.0,
            pan: Vec2::ZERO,
            fitted: false,
            stroke: None,
            pending_rotate: 0.0,
            pending_scale: 1.0,
            layer: MapLayer::default(),
            refs: Default::default(),
            ref_move: None,
            ref_drag: None,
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
/// Squares covered by one copy of a picture, at `pps` pixels per square (at least one).
/// Squares covered by one copy of a picture of `original` pixels at `pps` pixels per square:
/// whole squares, or for a small picture an even share of one (½, ⅓, ...), so the pattern
/// always lines up with the grid.
fn repeat(original: [u32; 2], pps: u16) -> (f32, f32) {
    let pps = pps.max(1) as f32;
    // Squares one picture covers: exactly as asked, except that nearly whole numbers (within
    // 3%) are made whole, so pictures a few pixels off a round size still line up with squares.
    let fit = |px: u32| {
        let r = px.max(1) as f32 / pps;
        let whole = if r >= 1.0 { r.round() } else { 1.0 / (1.0 / r).round().max(1.0) };
        if (r / whole - 1.0).abs() <= 0.03 { whole } else { r }
    };
    (fit(original[0]), fit(original[1]))
}

const LOADING: Color32 = Color32::from_gray(55);
const MISSING: Color32 = Color32::from_rgb(110, 40, 60);

impl Canvas {
    /// Call when a different map is loaded.
    pub fn reset_view(&mut self) {
        self.layer.invalidate();
        self.fitted = false;
        self.plane = 0;
        self.selected_icon = None;
        self.stroke = None;
    }

    pub fn view(&self) -> (f32, Vec2) {
        (self.zoom, self.pan)
    }

    pub fn set_view(&mut self, zoom: f32, pan: Vec2) {
        self.zoom = zoom;
        self.pan = pan;
        self.fitted = true;
    }

    /// Call after the library changes, so map references are looked up again.
    pub fn library_changed(&mut self) {
        self.layer.invalidate();
    }

    /// The map's image lists may have changed (undo): look them up again, keeping what is drawn.
    pub fn palette_changed(&mut self) {
        self.layer.resolved_key = (usize::MAX, 0, 0);
    }

    /// Number of map references not found in the library.
    pub fn missing_count(&self) -> usize {
        self.layer.resolved_terrain.iter().chain(&self.layer.resolved_icons).filter(|r| r.is_none()).count()
    }

    fn resolve(&mut self, map: &Map, env: &Env) {
        self.layer.resolve(map, env);
    }

    /// Icon size in squares at scale 1, from the image's pixel size (64 px per square).
    fn icon_size(icon_tex: &TextureCache, assets: &[Asset], asset: Option<u32>) -> (f32, f32) {
        icon_size(icon_tex, assets, asset)
    }

    /// The topmost icon at (x, y): with `pick_by_pixels`, only where its picture is drawn (its
    /// see-through parts let the icons under them be picked).
    fn icon_under(&self, plane: &Plane, x: f32, y: f32, icon_tex: &TextureCache, assets: &[Asset]) -> Option<usize> {
        let resolved = &self.layer.resolved_icons;
        let asset = |i: u16| resolved.get(i as usize).copied().flatten();
        let size = |i: u16| Self::icon_size(icon_tex, assets, asset(i));
        if !self.pick_by_pixels {
            return plane.icon_at(x, y, size);
        }
        plane.icon_at_where(x, y, size, |i, u, v| asset(i).and_then(|a| icon_tex.mask(a)).is_none_or(|m| m.solid(u, v)))
    }

    /// An icon drawn within `r` squares of (x, y), the nearest one first (by trying points
    /// around the cursor in widening rings).
    fn icon_near(&self, plane: &Plane, x: f32, y: f32, r: f32, icon_tex: &TextureCache, assets: &[Asset]) -> Option<usize> {
        for ring in 1..=3 {
            let d = r * ring as f32 / 3.0;
            for k in 0..12 {
                let a = k as f32 * std::f32::consts::TAU / 12.0;
                if let Some(i) = self.icon_under(plane, x + d * a.cos(), y + d * a.sin(), icon_tex, assets) {
                    return Some(i);
                }
            }
        }
        None
    }
}

/// Icon size in squares at scale 1, from the image's pixel size (64 px per square).
fn icon_size(icon_tex: &TextureCache, assets: &[Asset], asset: Option<u32>) -> (f32, f32) {
    {
        let Some(id) = asset else { return (1.0, 1.0) };
        match icon_tex.original_size(id) {
            Some([w, h]) => (w as f32 / 64.0, h as f32 / 64.0),
            None => match &assets[id as usize].attrs {
                Attrs::Icon(i) => i.footprint.map_or((1.0, 1.0), |(w, h)| (w as f32, h as f32)),
                _ => (1.0, 1.0),
            },
        }
    }
}

impl Canvas {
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

    // ------------------------------------------------------------------ panel

    /// Options for the current tool, shown in the corner panel.
    pub fn tool_options(&mut self, ui: &mut egui::Ui) {
        if let Some(pl) = &mut self.placing {
            let keep = pl.options(ui);
            self.place_clear = pl.clear;
            if !keep {
                self.placing = None;
            }
            return;
        }
        if matches!(self.tool, Tool::Floor | Tool::Fill | Tool::Rect | Tool::Wall | Tool::Replace) {
            ui.horizontal(|ui| {
                ui.label(format!("Terrain: {}", self.terrain_turn.describe()));
                if ui.small_button("Turn").on_hover_text("Turn a quarter clockwise (X)").clicked() {
                    self.terrain_turn = self.terrain_turn.turned();
                }
                if ui.small_button("Mirror").on_hover_text("Mirror left-right (M)").clicked() {
                    self.terrain_turn = self.terrain_turn.mirror();
                }
                if ui.small_button("Flip").on_hover_text("Flip top-bottom (Shift+M)").clicked() {
                    self.terrain_turn = self.terrain_turn.flip();
                }
                if !self.terrain_turn.is_none() && ui.small_button("Reset").clicked() {
                    self.terrain_turn = Turn::default();
                }
            });
        }
        if self.tool == Tool::Wall {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.wall_mode, WallMode::Build, "Line walls")
                    .on_hover_text("Drag along square edges to build thin walls");
                ui.selectable_value(&mut self.wall_mode, WallMode::Solid, "Solid walls")
                    .on_hover_text("Paint whole squares as solid walls of the chosen terrain (any terrain); D turns the square under the cursor back into floor");
                ui.selectable_value(&mut self.wall_mode, WallMode::Window, "Windows")
                    .on_hover_text("Click or drag over walls to put windows in them; right click removes one");
                ui.selectable_value(&mut self.wall_mode, WallMode::Joints, "Joints")
                    .on_hover_text("Where walls meet: click a wall section to make it give way, so it stops at the edge of the walls it meets and they run through the joint. Click again (or right click) to undo.");
            });
            ui.label(egui::RichText::new("To swap a wall's texture for another everywhere it runs: the Replace tool (Q).").small().weak());
            if self.wall_mode == WallMode::Joints {
                ui.label(egui::RichText::new("Orange sections give way: they stop at the edge of the walls they meet. Click or drag to mark; click again or right click to unmark.").small());
            } else if self.wall_mode != WallMode::Window {
                ui.horizontal(|ui| {
                    let mut on = self.wall_level.is_some();
                    if ui
                        .checkbox(&mut on, "Wall height")
                        .on_hover_text("Off: new walls are as high as the higher floor beside them. On: they get this height (like floors; higher is brighter).")
                        .changed()
                    {
                        self.wall_level = on.then_some(0);
                    }
                    match &mut self.wall_level {
                        Some(l) => {
                            let plus = if *l > 0 { "+" } else { "" };
                            ui.add(egui::DragValue::new(l).range(MIN_ELEVATION..=MAX_ELEVATION).prefix(plus));
                        }
                        None => {
                            ui.label(egui::RichText::new("as the floor").weak());
                        }
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label("Window at");
                    ui.selectable_value(&mut self.window_align, WindowAlign::Start, "Left/top");
                    ui.selectable_value(&mut self.window_align, WindowAlign::Middle, "Middle");
                    ui.selectable_value(&mut self.window_align, WindowAlign::End, "Right/bottom");
                });
                ui.horizontal(|ui| {
                    ui.add_sized(vec2(62.0, 18.0), egui::Label::new("Length"));
                    ui.add(egui::Slider::new(&mut self.window_size, 0.2..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)))
                        .on_hover_text("How much of the wall's length the window takes (100%: the whole section)");
                });
                ui.horizontal(|ui| {
                    ui.add_sized(vec2(62.0, 18.0), egui::Label::new("Thickness"));
                    ui.add(egui::Slider::new(&mut self.window_width, 0.2..=1.0).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)))
                        .on_hover_text("How much of the wall's thickness the window takes (100%: right across the wall, side to side; less: a slit in the middle)");
                });
                ui.checkbox(&mut self.window_fresh, "Own pattern in the window")
                    .on_hover_text("The wall's picture starts anew in the window, so bricks and seams do not run on into the sill. Click a window again to change it.");
            }
        }
        if matches!(self.tool, Tool::Floor | Tool::Fill | Tool::Rect) {
            ui.horizontal(|ui| {
                let mut on = self.paint_level.is_some();
                if ui
                    .checkbox(&mut on, "Also set height")
                    .on_hover_text("Painted squares get this height. Right-clicking a floor picks up its terrain and height.")
                    .changed()
                {
                    self.paint_level = on.then_some(0);
                }
                if let Some(l) = &mut self.paint_level {
                    let plus = if *l > 0 { "+" } else { "" };
                    ui.add(egui::DragValue::new(l).range(MIN_ELEVATION..=MAX_ELEVATION).prefix(plus));
                }
            });
        }
        if matches!(self.tool, Tool::Floor | Tool::Elevation) || (self.tool == Tool::Wall && self.wall_mode == WallMode::Solid) {
            ui.horizontal(|ui| {
                ui.label("Brush");
                for s in BRUSH_SIZES {
                    ui.selectable_value(&mut self.brush, s, s.to_string());
                }
            });
        }
        if self.tool == Tool::Elevation {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.elevation_mode, ElevationMode::Raise, "Raise");
                ui.selectable_value(&mut self.elevation_mode, ElevationMode::Lower, "Lower");
                ui.selectable_value(&mut self.elevation_mode, ElevationMode::Set, "Set to")
                    .on_hover_text("Paint an exact height. Right-click picks up the height under the cursor.");
                ui.selectable_value(&mut self.elevation_mode, ElevationMode::Slope, "Slopes")
                    .on_hover_text("Click or drag along height edges: the ground slopes there instead of dropping. Right button: back to an edge. (L over an edge does the same with any tool.)");
            });
            if self.elevation_mode == ElevationMode::Set {
                ui.add(egui::Slider::new(&mut self.set_level, MIN_ELEVATION..=MAX_ELEVATION).text("height"));
            }
        }
        if self.tool == Tool::Icon {
            let mut size = self.ghost_scale.map_or("auto".to_string(), size_text);
            if (self.ghost_vary - 1.0).abs() > 0.001 {
                size += &format!(" ×{:.0}%", self.ghost_vary * 100.0);
            }
            let mut flags = Vec::new();
            if self.ghost_mirror_x { flags.push("mirrored"); }
            if self.ghost_mirror_y { flags.push("flipped"); }
            flags.push(if self.ghost_above_walls { "over walls" } else { "under walls" });
            match self.ghost_layer {
                -1 => flags.push("under all icons"),
                1 => flags.push("over all icons"),
                _ => {}
            }
            if !self.ghost_glow { flags.push("no shadow"); }
            if self.ghost_under_grid { flags.push("under the grid"); }
            ui.label(egui::RichText::new(format!("angle {:.0}° · size {size} · {}", self.ghost_angle, flags.join(" · "))).small());
            if self.tool == Tool::Icon && self.markers.is_some() {
                ui.horizontal(|ui| {
                    ui.label("Chance to appear");
                    ui.add(egui::Slider::new(&mut self.ghost_chance, 0..=100).suffix("%"));
                })
                .response
                .on_hover_text("Icons put down in this room appear with this chance each time the room is generated or put on a map. Also: % to type it, hold C + wheel for steps of 5");
            }
            if self.tool == Tool::Icon {
                ui.horizontal(|ui| {
                    ui.label("Opacity");
                    ui.add(egui::Slider::new(&mut self.ghost_opacity, 0.05..=1.0).fixed_decimals(2));
                })
                .response
                .on_hover_text("Icons put down are this see-through (smoke, stains, light pools)");
                ui.checkbox(&mut self.ghost_on_walls, "Only on walls")
                    .on_hover_text("Icons put down show only where they cover a wall (cracks, damage, stains)");
                ui.checkbox(&mut self.ghost_under_grid, "Under the grid")
                    .on_hover_text("Icons put down lie under the grid lines (and walls), like part of the floor: rugs, stains, markings");
                if self.ghost_stretch != (1.0, 1.0) {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("stretched: width {:.0}% · height {:.0}%", self.ghost_stretch.0 * 100.0, self.ghost_stretch.1 * 100.0)).small());
                        if ui.small_button("Reset").clicked() {
                            self.ghost_stretch = (1.0, 1.0);
                        }
                    });
                }
            }
        }
        if matches!(self.tool, Tool::Icon | Tool::Select) {
            self.measure_ui(ui, if self.tool == Tool::Icon { self.measured_ghost } else { self.measured_sel });
            ui.checkbox(&mut self.pick_by_pixels, "Pick icons by their drawn pixels")
                .on_hover_text("Clicking picks an icon only where its picture is actually drawn: its see-through parts let you reach the icons under them");
            ui.checkbox(&mut self.layer.clip_icons, "Cut icons off at the map edge")
                .on_hover_text("Parts of icons that reach past the edge of the map are not drawn, nor in exported pictures");
        }
        if matches!(self.tool, Tool::Icon | Tool::Select) {
            ui.checkbox(&mut self.snap, "Snap to half squares (G)");
        }
        if self.tool == Tool::Markers {
            ui.horizontal(|ui| {
                use crate::keys::MarkerMode;
                ui.selectable_value(&mut self.keys.mode, MarkerMode::Paint, "Paint").on_hover_text("Click or drag to put markers; right button removes");
                ui.selectable_value(&mut self.keys.mode, MarkerMode::Select, "Select & move")
                    .on_hover_text("Click a key or drag a box; then drag, arrow keys, flip, turn, copy (Ctrl+C) and paste (Ctrl+V)");
            });
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.marker_kind, MarkerKind::Key, "Key");
                ui.selectable_value(&mut self.marker_kind, MarkerKind::PriorityKey, "Priority key")
                    .on_hover_text("In a Foundation: a socket that is filled before all others (for special buildings)");
                ui.selectable_value(&mut self.marker_kind, MarkerKind::Blocked, "Blocked");
            });
            if self.marker_kind != MarkerKind::Blocked {
                ui.horizontal(|ui| {
                    ui.label("Number");
                    ui.add(egui::DragValue::new(&mut self.marker_number).range(1..=99));
                    if let Some(name) = self.keys.name(self.marker_number) {
                        ui.label(egui::RichText::new(name).strong().color(crate::keys::key_color(self.marker_number)));
                    }
                })
                .response
                .on_hover_text("A room's key only fits a Foundation socket with the same number");
            }
        }
    }

    /// Settings of the selected icon on the map. Returns true if something changed.
    /// The library picture used for terrain `t` of the current map, if found.
    pub fn terrain_asset(&self, t: u16) -> Option<u32> {
        self.layer.resolved_terrain.get(t as usize).copied().flatten()
    }

    /// Settings of the picked height patch (P in the Elevation tool): its own cliff edges.
    /// Returns whether the map changed.
    pub fn height_patch_ui(&mut self, ui: &mut egui::Ui, map: &mut Map, history: &mut History) -> bool {
        let Some((pi, x, y)) = self.selected_height else { return false };
        let Some(plane) = map.planes.get_mut(pi).filter(|p| x < p.width && y < p.height) else {
            self.selected_height = None;
            return false;
        };
        let before = plane.clone();
        let size = plane.height_squares(x, y).len();
        let existing = plane.cliff_at(x, y);
        let mut own = existing.is_some();
        let mut rec = existing.map(|k| plane.cliffs[k].clone()).unwrap_or(bm_core::map::CliffLook { x, y, straightness: 2.0, spacing: 1.0 });
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.heading("Height patch");
            if ui.small_button("Let go").on_hover_text("P over it again does the same").clicked() {
                self.selected_height = None;
            }
        });
        let h = plane.elevation_at(x, y);
        ui.label(egui::RichText::new(format!("height {}{h} · {size} squares", if h > 0 { "+" } else { "" })).small());
        changed |= ui
            .checkbox(&mut own, "Own edges")
            .on_hover_text("On: the edges of this height patch have the roughness set here, whatever terrain is on them. Off: the terrains decide, as elsewhere")
            .changed();
        if own {
            use crate::picker::{level_ui, spacing_ui, EDGE_NAMES};
            changed |= level_ui(ui, "Edges", "How rough the edges of this height patch are (where it meets lower or higher ground). Where two height patches with their own edges meet, the higher one decides", &mut rec.straightness, EDGE_NAMES, 52.0);
            changed |= spacing_ui(ui, &mut rec.spacing, 52.0);
        }
        if changed {
            // Keep one record per height patch, anchored at the picked square.
            if let Some(k) = existing {
                plane.cliffs.remove(k);
            }
            plane.cliffs.retain(|c| !(c.x == x && c.y == y));
            if own {
                plane.cliffs.push(bm_core::map::CliffLook { x, y, ..rec });
            }
            history.record(pi, &before);
        }
        changed
    }

    /// Settings of the picked terrain patch (P). Returns whether the map changed.
    /// `terrain` gives a terrain's name and whole-map look (edges, blend, black border, no shadow).
    /// Returns whether the map changed, and a new whole-map look for a terrain, if one was set.
    #[allow(clippy::type_complexity)]
    pub fn patch_ui(&mut self, ui: &mut egui::Ui, map: &mut Map, history: &mut History, terrain: &dyn Fn(u16) -> (String, (f32, f32, f32, bool, bool)), replace_with: Option<(AssetRef, String)>) -> (bool, Option<(u16, (f32, f32, f32, bool, bool))>) {
        let Some((pi, x, y)) = self.selected_patch else { return (false, None) };
        let Some(plane) = map.planes.get(pi).filter(|p| x < p.width && y < p.height) else {
            self.selected_patch = None;
            return (false, None);
        };
        let t = plane.floor_at(x, y);
        if t == NONE {
            self.selected_patch = None;
            return (false, None);
        }
        let size = plane.patch_squares(x, y).len();
        let before = plane.clone();
        let existing = plane.patch_at(x, y);
        // Start from the patch's record, or from the terrain's whole-map look.
        let (tname, whole) = terrain(t);
        let mut rec = existing.map(|k| plane.patches[k].clone()).unwrap_or(PatchLook {
            x,
            y,
            t,
            name: String::new(),
            own: true,
            straightness: whole.0,
            fuzziness: whole.1,
            spacing: whole.2,
            black_border: whole.3,
            casts_no_shadow: whole.4,
        });
        let mut changed = false;
        let mut close = false;
        ui.horizontal(|ui| {
            ui.heading("Terrain patch");
            if ui.small_button("Let go").on_hover_text("P over it again does the same").clicked() {
                close = true;
            }
        });
        ui.label(egui::RichText::new(format!("{tname} · {size} squares{}", if pi != self.plane { " (other level)" } else { "" })).small());
        ui.horizontal(|ui| {
            ui.label("Name");
            changed |= ui.add(egui::TextEdit::singleline(&mut rec.name).desired_width(140.0).hint_text("e.g. Courtyard lawn")).changed();
        });
        // Swap the patch's terrain for the chosen one (T), keeping its shape, heights and look.
        let mut replace = None;
        match &replace_with {
            Some((r, name)) if map.terrain_palette.get(t as usize) != Some(r) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Replace with");
                    ui.label(egui::RichText::new(name).strong());
                    if ui.small_button("this patch").on_hover_text("Every square of this patch gets the chosen terrain").clicked() {
                        replace = Some(false);
                    }
                    if ui.small_button(format!("all {tname}")).on_hover_text("Every square of this terrain on this level gets the chosen terrain").clicked() {
                        replace = Some(true);
                    }
                });
            }
            _ => {
                ui.label(egui::RichText::new("To replace this patch: choose another terrain (Shift+T)").small().weak());
            }
        }
        // Each patch has its own look; or every patch of this terrain shares the whole-map look.
        let mut same = !rec.own;
        let mut global = None;
        let mut equalize = false;
        if ui
            .checkbox(&mut same, format!("Same look for all {tname} on this level"))
            .on_hover_text("On: every patch of this terrain looks the same (the settings below change them all). Off: this patch has its own look.")
            .changed()
        {
            rec.own = !same;
            (rec.straightness, rec.fuzziness, rec.spacing, rec.black_border, rec.casts_no_shadow) = whole;
            equalize = same;
            changed = true;
        }
        ui.label(
            egui::RichText::new(if same { "Changes below reach every patch of it on this level." } else { "Changes below reach only this patch." })
                .small()
                .weak(),
        );
        let mut v = if same { whole } else { (rec.straightness, rec.fuzziness, rec.spacing, rec.black_border, rec.casts_no_shadow) };
        use crate::picker::{level_ui, spacing_ui, BLEND_NAMES, EDGE_NAMES};
        let mut edited = level_ui(ui, "Edges", "How rough its borders with other floors and heights are. Where two floors meet, the straighter one decides, so two straight floors always meet in a straight line", &mut v.0, EDGE_NAMES, 52.0);
        edited |= spacing_ui(ui, &mut v.2, 52.0);
        edited |= level_ui(ui, "Blend", "How softly it fades into neighbouring floors. Where two floors meet, the softer one decides, unless either is Crisp (then the line stays almost sharp). A blend never reaches past the neighbouring square", &mut v.1, BLEND_NAMES, 52.0);
        ui.horizontal(|ui| {
            edited |= ui.checkbox(&mut v.3, "Black border").changed();
            edited |= ui.checkbox(&mut v.4, "No shadow").changed();
        });
        if edited {
            if same {
                global = Some((t, v));
            } else {
                (rec.straightness, rec.fuzziness, rec.spacing, rec.black_border, rec.casts_no_shadow) = v;
                changed = true;
            }
        }
        // Other named patches of this level, to find them again.
        let named: Vec<(usize, String, u32, u32)> = map.planes[pi]
            .patches
            .iter()
            .enumerate()
            .filter(|(k, p)| Some(*k) != existing && !p.name.is_empty() && p.x < map.planes[pi].width && p.y < map.planes[pi].height && map.planes[pi].floor_at(p.x, p.y) == p.t)
            .map(|(k, p)| (k, p.name.clone(), p.x, p.y))
            .collect();
        if !named.is_empty() {
            ui.label(egui::RichText::new("Other named patches:").small().weak());
            ui.horizontal_wrapped(|ui| {
                for (_, name, px, py) in named {
                    if ui.small_button(name).on_hover_text("Pick it and go there").clicked() {
                        self.selected_patch = Some((pi, px, py));
                        self.keys.fly_to = Some((px as f32 + 0.5, py as f32 + 0.5));
                    }
                }
            });
        }
        if close {
            self.selected_patch = None;
        }
        if let (Some(all), Some((r, _))) = (replace, replace_with) {
            let nt = map.terrain_index(r);
            let plane = &mut map.planes[pi];
            let squares = if all { plane.squares_of(t, None) } else { plane.patch_squares(x, y) };
            if plane.replace_floor(&squares, nt) > 0 {
                history.record(pi, &before);
                return (true, global);
            }
        }
        if !changed {
            return (false, global);
        }
        let plane = &mut map.planes[pi];
        if equalize {
            for p in plane.patches.iter_mut().filter(|p| p.t == t) {
                p.own = false;
            }
        }
        // Keep one record per patch: a record whose square was painted over (or that is now
        // plain again) is dropped.
        let keep = rec.own || !rec.name.is_empty();
        match existing {
            Some(k) if keep => plane.patches[k] = rec,
            Some(k) => {
                plane.patches.remove(k);
            }
            None if keep => plane.patches.push(rec),
            None => {}
        }
        let labels_ok: Vec<bool> = plane.patches.iter().map(|p| p.x < plane.width && p.y < plane.height && plane.floor_at(p.x, p.y) == p.t).collect();
        let mut i = 0;
        plane.patches.retain(|_| {
            i += 1;
            labels_ok[i - 1]
        });
        history.record(pi, &before);
        (true, global)
    }

    /// Measuring icons: on or off, what one square measures, and the measured size.
    fn measure_ui(&mut self, ui: &mut egui::Ui, size: Option<(f32, f32)>) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.measure, "Measure").on_hover_text(
                "Outline the drawn part of the icon in hand (or the selected one) on the map, with its width and height; see-through margins are left out",
            );
            if let Some((w, h)) = size.filter(|_| self.measure) {
                let (long, wide) = (w.max(h), w.min(h));
                ui.label(egui::RichText::new(format!("{} long × {} wide", length_text(long, &self.unit), length_text(wide, &self.unit))).strong());
            }
        });
        if self.measure {
            ui.horizontal(|ui| {
                ui.label("1 square =");
                ui.add(egui::DragValue::new(&mut self.unit.0).range(0.001..=100000.0).speed(0.05).max_decimals(3));
                ui.add(egui::TextEdit::singleline(&mut self.unit.1).desired_width(36.0));
                if ui.small_button("1 m").clicked() {
                    self.unit = (1.0, "m".to_string());
                }
                if ui.small_button("5 ft").clicked() {
                    self.unit = (5.0, "ft".to_string());
                }
            });
        }
    }

    pub fn selection_ui(&mut self, ui: &mut egui::Ui, map: &mut Map, history: &mut History) -> bool {
        let Some(i) = self.selected_icon else {
            self.linking = None;
            return false;
        };
        if self.linking.is_some_and(|(s, _)| s != i) || self.tool != Tool::Select {
            self.linking = None;
        }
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
            let speed = (ic.scale * 0.01) as f64;
            changed |= ui.add(egui::DragValue::new(&mut ic.scale).range(MIN_ICON_SCALE..=MAX_ICON_SCALE).speed(speed).max_decimals(5)).changed();
            ui.end_row();
            // Stretching: a share of the picture's own width or height (the picture is
            // distorted, but nothing is lost: back at 100% it is as before).
            for (label, v, tip) in [("Width", &mut ic.stretch_x, "Stretch or narrow the icon across its picture"), ("Height", &mut ic.stretch_y, "Stretch or shorten the icon along its picture")] {
                ui.label(label).on_hover_text(tip);
                let mut pct = *v * 100.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().slider_width = 130.0;
                    if ui.add(egui::Slider::new(&mut pct, 5.0..=500.0).logarithmic(true).suffix("%").max_decimals(0)).changed() {
                        *v = (pct / 100.0).max(0.001);
                        changed = true;
                    }
                    if (*v - 1.0).abs() > 1e-4 && ui.small_button("100%").clicked() {
                        *v = 1.0;
                        changed = true;
                    }
                });
                ui.end_row();
            }
        });
        changed |= ui.checkbox(&mut ic.mirror_x, "Mirror left-right").changed();
        changed |= ui.checkbox(&mut ic.mirror_y, "Mirror top-bottom").changed();
        changed |= ui.checkbox(&mut ic.above_walls, "Drawn above walls").changed();
        ui.horizontal(|ui| {
            changed |= ui.selectable_value(&mut ic.layer, -1, "Under all icons").changed();
            changed |= ui.selectable_value(&mut ic.layer, 0, "Normal").changed();
            changed |= ui.selectable_value(&mut ic.layer, 1, "Over all icons").changed();
        });
        changed |= ui.checkbox(&mut ic.glow, "Dark glow around it").changed();
        ui.horizontal(|ui| {
            ui.label("Opacity");
            changed |= ui.add(egui::Slider::new(&mut ic.opacity, 0.05..=1.0).fixed_decimals(2)).changed();
        })
        .response
        .on_hover_text("Lower it to make the icon fainter (smoke, stains, light pools); its shadow fades with it");
        changed |= ui
            .checkbox(&mut ic.on_walls, "Only on walls")
            .on_hover_text("Shown only where it covers a wall, so cracks and stains never spill onto the floor")
            .changed();
        changed |= ui
            .checkbox(&mut ic.under_grid, "Under the grid")
            .on_hover_text("Lies under the grid lines (and walls), like part of the floor: rugs, stains, markings")
            .changed();
        let mut link_action = None;
        if self.markers.is_some() {
            ui.horizontal(|ui| {
                ui.label("Chance to appear");
                changed |= ui.add(egui::Slider::new(&mut ic.chance, 0..=100).suffix("%")).changed();
            })
            .response
            .on_hover_text("When the generator uses this room (and the link below, if any, allows it)");
            link_action = Some(());
        }
        if link_action.is_some() {
            changed |= self.link_ui(ui, map, i);
        }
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

    /// The "Linked to" part of the selected icon's settings (scheme rooms only).
    fn link_ui(&mut self, ui: &mut egui::Ui, map: &mut Map, i: usize) -> bool {
        let pi = self.plane;
        let mut changed = false;
        let name_of = |map: &Map, idx: usize| -> String {
            let ic = &map.planes[pi].icons[idx];
            map.icon_palette.get(ic.icon as usize).map_or("icon".into(), |r| r.file_stem().to_string())
        };
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Link to another icon").color(crate::picker::BAR_TEXT));
        let link = map.planes[pi].icons[i].link;
        let target = link.and_then(|l| map.planes[pi].icons.iter().position(|ic| ic.id != 0 && ic.id == l.to));
        match (link, target) {
            (Some(l), Some(t)) => {
                let other = name_of(map, t);
                let mut when = l.when_present;
                ui.horizontal(|ui| {
                    ui.label("Only if");
                    ui.label(egui::RichText::new(&other).strong());
                });
                ui.horizontal(|ui| {
                    changed |= ui.radio_value(&mut when, true, "appears").changed();
                    changed |= ui.radio_value(&mut when, false, "does not appear").changed();
                });
                if let Some(l) = &mut map.planes[pi].icons[i].link {
                    l.when_present = when;
                }
                ui.horizontal(|ui| {
                    if ui.button("Show it").clicked() {
                        self.selected_icon = Some(t);
                    }
                    if ui.button("Remove link").clicked() {
                        map.planes[pi].icons[i].link = None;
                        changed = true;
                    }
                });
            }
            (Some(_), None) => {
                ui.label(egui::RichText::new("Linked to an icon that is no longer in this room (the link is ignored).").small());
                if ui.button("Remove link").clicked() {
                    map.planes[pi].icons[i].link = None;
                    changed = true;
                }
            }
            (None, _) => {
                if self.linking.is_some_and(|(s, _)| s == i) {
                    ui.label(egui::RichText::new("Now click the other icon on the map (right click: cancel).").color(Color32::from_rgb(240, 200, 110)));
                } else {
                    ui.horizontal(|ui| {
                        if ui.button("Only if… appears").on_hover_text("Then click the other icon on the map. This icon can only appear when that one does.").clicked() {
                            self.linking = Some((i, true));
                        }
                        if ui.button("Only if… does not").on_hover_text("Then click the other icon on the map. This icon can only appear when that one does not (one or the other).").clicked() {
                            self.linking = Some((i, false));
                        }
                    });
                }
            }
        }
        // Icons that depend on this one.
        let my_id = map.planes[pi].icons[i].id;
        if my_id != 0 {
            let n = map.planes[pi].icons.iter().filter(|ic| ic.link.is_some_and(|l| l.to == my_id)).count();
            if n > 0 {
                ui.label(egui::RichText::new(format!("{n} other icon{} depend{} on this one.", if n == 1 { "" } else { "s" }, if n == 1 { "s" } else { "" })).small());
            }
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

        if let Some((x, y)) = self.keys.fly_to.take() {
            self.zoom = self.zoom.max(24.0);
            self.pan = rect.size() / 2.0 - vec2(x, y) * self.zoom;
        }
        self.sync_references(ui.ctx(), map, &mut out);
        if !self.exporting {
            self.handle_view_input(ui, &resp, rect, env);
            if self.placing.is_some() {
                self.handle_placing(ui, &resp, map, history, rect.min + self.pan, &mut out);
            } else if !self.move_reference(ui, &resp, map, &mut out) {
                self.handle_edit_input(ui, &resp, map, history, env, rect.min + self.pan, &mut out);
            }
        }
        self.resolve(map, env);
        let origin = rect.min + self.pan;
        let zoom = self.zoom;
        let to_screen = move |x: f32, y: f32| origin + vec2(x, y) * zoom;

        self.draw(&painter, rect, map, env, origin);
        if let Some(pl) = self.placing.as_mut().filter(|_| !self.exporting) {
            pl.draw(&painter, rect, env, origin, zoom);
        }

        // Area marked with the Select tool.
        if let Some((ap, ax, ay, aw, ah)) = self.area.filter(|&(ap, ..)| ap == self.plane && !self.exporting) {
            let _ = ap;
            let r = Rect::from_min_max(to_screen(ax as f32, ay as f32), to_screen((ax + aw) as f32, (ay + ah) as f32));
            painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(255, 210, 90, 22));
            painter.rect_stroke(r, 0.0, Stroke::new(3.0, Color32::from_black_alpha(70)), egui::StrokeKind::Middle);
            painter.rect_stroke(r, 0.0, Stroke::new(1.5, Color32::from_rgb(255, 210, 90)), egui::StrokeKind::Middle);
        }

        // Outline of the picked height patch (Elevation tool).
        if let Some((sp, sx, sy)) = self.selected_height.filter(|&(sp, ..)| sp == self.plane && !self.exporting && self.tool == Tool::Elevation) {
            let squares: HashSet<(u32, u32)> = map.planes[sp].height_squares(sx, sy).into_iter().collect();
            for (width, color) in [(3.0, Color32::from_black_alpha(45)), (1.5, Color32::from_rgba_unmultiplied(255, 190, 90, 110))] {
                for &(x, y) in &squares {
                    let (xf, yf) = (x as f32, y as f32);
                    let inside = |dx: i32, dy: i32| {
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        nx >= 0 && ny >= 0 && squares.contains(&(nx as u32, ny as u32))
                    };
                    let stroke = Stroke::new(width, color);
                    if !inside(-1, 0) { painter.line_segment([to_screen(xf, yf), to_screen(xf, yf + 1.0)], stroke); }
                    if !inside(1, 0) { painter.line_segment([to_screen(xf + 1.0, yf), to_screen(xf + 1.0, yf + 1.0)], stroke); }
                    if !inside(0, -1) { painter.line_segment([to_screen(xf, yf), to_screen(xf + 1.0, yf)], stroke); }
                    if !inside(0, 1) { painter.line_segment([to_screen(xf, yf + 1.0), to_screen(xf + 1.0, yf + 1.0)], stroke); }
                }
            }
        }

        // Outline of the picked terrain patch.
        if let Some((sp, sx, sy)) = self.selected_patch.filter(|&(sp, ..)| sp == self.plane && !self.exporting) {
            let plane = &map.planes[sp];
            let squares: HashSet<(u32, u32)> = plane.patch_squares(sx, sy).into_iter().collect();
            let mut lines: Vec<[Pos2; 2]> = Vec::new();
            for &(x, y) in &squares {
                let (xf, yf) = (x as f32, y as f32);
                let inside = |dx: i32, dy: i32| {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    nx >= 0 && ny >= 0 && squares.contains(&(nx as u32, ny as u32))
                };
                if !inside(-1, 0) { lines.push([to_screen(xf, yf), to_screen(xf, yf + 1.0)]); }
                if !inside(1, 0) { lines.push([to_screen(xf + 1.0, yf), to_screen(xf + 1.0, yf + 1.0)]); }
                if !inside(0, -1) { lines.push([to_screen(xf, yf), to_screen(xf + 1.0, yf)]); }
                if !inside(0, 1) { lines.push([to_screen(xf, yf + 1.0), to_screen(xf + 1.0, yf + 1.0)]); }
            }
            for l in &lines {
                painter.line_segment(*l, Stroke::new(3.0, Color32::from_black_alpha(45)));
            }
            for l in &lines {
                painter.line_segment(*l, Stroke::new(1.5, Color32::from_rgba_unmultiplied(110, 230, 255, 95)));
            }
            if let Some(name) = plane.patch_at(sx, sy).map(|k| plane.patches[k].name.clone()).filter(|n| !n.is_empty()) {
                let top = squares.iter().min_by_key(|&&(x, y)| (y, x)).copied().unwrap_or((sx, sy));
                painter.text(
                    to_screen(top.0 as f32, top.1 as f32) + vec2(2.0, -3.0),
                    egui::Align2::LEFT_BOTTOM,
                    name,
                    egui::FontId::proportional(13.0),
                    Color32::from_rgba_unmultiplied(150, 235, 255, 200),
                );
            }
        }

        // Hover info and tool preview.
        if let Some(h) = resp.hover_pos().filter(|_| !self.exporting).map(|p| (p - origin) / zoom) {
            let (cx, cy) = (h.x.floor() as i32, h.y.floor() as i32);
            let plane = &map.planes[self.plane];
            if plane.contains(cx, cy) {
                out.hover = Some((cx, cy, plane.elevation_at(cx as u32, cy as u32)));
            }
            if self.placing.is_some() {
                return out;
            }
            let col = Color32::from_rgba_unmultiplied(255, 220, 120, 220);
            let outline = Stroke::new(1.5, col);
            let cell = |x: i32, y: i32| Rect::from_min_max(to_screen(x as f32, y as f32), to_screen(x as f32 + 1.0, y as f32 + 1.0));
            let brush_box = || {
                let lo = -(self.brush - 1) / 2;
                let r = Rect::from_min_max(
                    to_screen((cx + lo) as f32, (cy + lo) as f32),
                    to_screen((cx + lo + self.brush) as f32, (cy + lo + self.brush) as f32),
                );
                painter.rect_stroke(r, 0.0, outline, egui::StrokeKind::Inside);
            };
            match self.tool {
                Tool::Elevation if self.elevation_mode == ElevationMode::Slope => {
                    if let Some(e) = plane.nearest_edge(h.x, h.y, 0.35) {
                        let (a, b) = edge_points(e);
                        painter.line_segment([to_screen(a.0, a.1), to_screen(b.0, b.1)], Stroke::new(4.0, col));
                    }
                }
                Tool::Floor | Tool::Elevation => brush_box(),
                Tool::Wall if self.wall_mode == WallMode::Solid => brush_box(),
                Tool::Replace => {
                    let (walls, squares) = Self::replace_target(plane, h.to_pos2(), self.shift_held);
                    let hi = Color32::from_rgb(255, 200, 80);
                    for &e in &walls {
                        let (a, b) = edge_points(e);
                        painter.line_segment([to_screen(a.0, a.1), to_screen(b.0, b.1)], Stroke::new(6.0, Color32::from_black_alpha(120)));
                        painter.line_segment([to_screen(a.0, a.1), to_screen(b.0, b.1)], Stroke::new(3.5, hi));
                    }
                    let set: HashSet<(u32, u32)> = squares.iter().copied().collect();
                    for &(x, y) in &squares {
                        painter.rect_filled(cell(x as i32, y as i32), 0.0, Color32::from_rgba_unmultiplied(255, 200, 80, 40));
                        // Outline only the outside of the area.
                        let (xf, yf) = (x as f32, y as f32);
                        let has = |dx: i32, dy: i32| {
                            let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                            nx >= 0 && ny >= 0 && set.contains(&(nx as u32, ny as u32))
                        };
                        let st = Stroke::new(2.0, hi);
                        if !has(-1, 0) { painter.line_segment([to_screen(xf, yf), to_screen(xf, yf + 1.0)], st); }
                        if !has(1, 0) { painter.line_segment([to_screen(xf + 1.0, yf), to_screen(xf + 1.0, yf + 1.0)], st); }
                        if !has(0, -1) { painter.line_segment([to_screen(xf, yf), to_screen(xf + 1.0, yf)], st); }
                        if !has(0, 1) { painter.line_segment([to_screen(xf, yf + 1.0), to_screen(xf + 1.0, yf + 1.0)], st); }
                    }
                    let what = if !walls.is_empty() {
                        format!("{} wall section{}", walls.len(), if walls.len() == 1 { "" } else { "s" })
                    } else if !squares.is_empty() {
                        let solid = plane.solid_at(squares[0].0, squares[0].1);
                        format!("{} {}square{}", squares.len(), if solid { "solid " } else { "" }, if squares.len() == 1 { "" } else { "s" })
                    } else {
                        String::new()
                    };
                    if !what.is_empty() {
                        let label = match (env.active_terrain, self.shift_held) {
                            (None, _) => format!("{what}: choose the new terrain first (Shift+T)"),
                            (Some(_), false) => format!("Click: replace {what} · Shift: all of this look on the map"),
                            (Some(_), true) if self.ctrl_held || map.planes.len() <= 1 => format!("Click: replace {what} (all on this level)"),
                            (Some(_), true) => {
                                let more: usize = map.planes.iter().enumerate().filter(|(i, _)| *i != self.plane).map(|(_, pl)| {
                                    let (w, q) = Self::replace_look(plane, h.to_pos2()).map_or((Vec::new(), Vec::new()), |l| Self::replace_all_of(pl, l));
                                    w.len() + q.len()
                                }).sum();
                                format!("Click: replace {what} here + {more} on other levels (whole map) · Ctrl: this level only")
                            }
                        };
                        let at = to_screen(h.x, h.y) + vec2(16.0, 18.0);
                        let font = egui::FontId::proportional(13.0);
                        let galley = painter.layout_no_wrap(label, font, Color32::WHITE);
                        let r = Rect::from_min_size(at, galley.size()).expand(4.0);
                        painter.rect_filled(r, 4.0, Color32::from_black_alpha(190));
                        painter.galley(at, galley, Color32::WHITE);
                    }
                }
                Tool::Fill => {
                    painter.rect_stroke(cell(cx, cy), 0.0, outline, egui::StrokeKind::Inside);
                }
                Tool::Wall => {
                    if self.wall_mode == WallMode::Joints {
                        // The sections that give way, marked along their middle.
                        let mark = Stroke::new(3.0, Color32::from_rgb(255, 150, 40));
                        let ends = |e: Edge| {
                            let (a, b) = edge_points(e);
                            let (a, b) = (pos2(a.0, a.1), pos2(b.0, b.1));
                            let d = (b - a) * 0.2;
                            [to_screen((a + d).x, (a + d).y), to_screen((b - d).x, (b - d).y)]
                        };
                        let w = plane.width;
                        for (i, _) in plane.gives_way_v.iter().enumerate().filter(|(_, g)| **g) {
                            let e = Edge::V { x: i as u32 % (w + 1), y: i as u32 / (w + 1) };
                            if plane.wall(e) != NONE {
                                painter.line_segment(ends(e), mark);
                            }
                        }
                        for (i, _) in plane.gives_way_h.iter().enumerate().filter(|(_, g)| **g) {
                            let e = Edge::H { x: i as u32 % w.max(1), y: i as u32 / w.max(1) };
                            if plane.wall(e) != NONE {
                                painter.line_segment(ends(e), mark);
                            }
                        }
                    }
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
                        let scale = self.ghost_scale.unwrap_or_else(|| Self::auto_scale(env, id)) * self.ghost_vary;
                        let ghost = IconInstance {
                            icon: 0, x, y, angle: self.ghost_angle, scale,
                            mirror_x: self.ghost_mirror_x, mirror_y: self.ghost_mirror_y,
                            above_walls: self.ghost_above_walls, glow: self.ghost_glow, layer: self.ghost_layer, chance: self.chance_now(), id: 0, link: None, opacity: self.ghost_opacity, on_walls: self.ghost_on_walls, under_grid: self.ghost_under_grid, stretch_x: self.ghost_stretch.0, stretch_y: self.ghost_stretch.1,
                        };
                        draw_icon(&painter, env, Some(id), &ghost, origin, self.zoom, 0.6);
                        if ghost.chance < 100 && self.chance_box.is_none() {
                            chance_label(&painter, origin + h * self.zoom, ghost.chance);
                        }
                        let (size, bounds) = measured(env, Some(id), &ghost);
                        self.measured_ghost = Some(size);
                        if self.measure {
                            draw_measure(&painter, &ghost, icon_size(env.icon_tex, env.assets, Some(id)), bounds, origin, self.zoom, &self.unit);
                        }
                    }
                }
                Tool::Markers => {
                    painter.rect_stroke(cell(cx, cy), 0.0, outline, egui::StrokeKind::Inside);
                }
                Tool::Select => {}
            }
        }
        self.chance_box_ui(ui, map, history, &mut out);
        out
    }

    /// The box the % key opened: type a chance, Enter (or clicking elsewhere) keeps it, Esc
    /// (see the app) drops it.
    fn chance_box_ui(&mut self, ui: &egui::Ui, map: &mut Map, history: &mut History, out: &mut Output) {
        let Some(b) = &mut self.chance_box else { return };
        let mut done = false;
        egui::Area::new(egui::Id::unique("chance_box"))
            .fixed_pos(b.at + vec2(12.0, 10.0))
            .order(egui::Order::Foreground)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Chance");
                        let r = ui.add(egui::TextEdit::singleline(&mut b.text).desired_width(36.0).char_limit(3));
                        ui.label("%");
                        if b.fresh {
                            r.request_focus();
                            // Typing replaces the value shown.
                            if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                                st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(b.text.chars().count()))));
                                st.store(ui.ctx(), r.id);
                            }
                            b.fresh = false;
                        } else if r.lost_focus() {
                            done = true;
                        }
                        b.text.retain(|c| c.is_ascii_digit());
                    });
                    ui.label(egui::RichText::new("Enter: keep · Esc: cancel").small().weak());
                });
            });
        if !done {
            return;
        }
        let b = self.chance_box.take().unwrap();
        let Ok(v) = b.text.parse::<u32>() else { return };
        let v = v.min(100) as u8;
        if b.for_selected {
            let pi = self.plane;
            if let Some(i) = self.selected_icon.filter(|&i| i < map.planes[pi].icons.len()) {
                if map.planes[pi].icons[i].chance != v {
                    history.record(pi, &map.planes[pi]);
                    map.planes[pi].icons[i].chance = v;
                    out.changed = true;
                }
            }
        } else {
            self.ghost_chance = v;
        }
    }

    /// Closes the box the % key opened without keeping what was typed. True if it was open.
    pub fn cancel_chance_box(&mut self) -> bool {
        self.chance_box.take().is_some()
    }

    /// While a room follows the mouse: X / Shift+X turn it, M / Shift+M mirror or flip it, a
    /// click puts it down, right click stops.
    fn handle_placing(&mut self, ui: &egui::Ui, resp: &egui::Response, map: &mut Map, history: &mut History, origin: Pos2, out: &mut Output) {
        let Some(pl) = &mut self.placing else { return };
        let typing = ui.ctx().egui_wants_keyboard_input();
        let (turn, back, mirror, flip, put, stop, space) = ui.input(|i| {
            let m = i.modifiers;
            let plain = !m.ctrl && !m.command && !m.alt && !m.shift;
            let shift = m.shift && !m.ctrl && !m.command && !m.alt;
            (
                plain && i.key_pressed(Key::X),
                shift && i.key_pressed(Key::X),
                plain && i.key_pressed(Key::M),
                shift && i.key_pressed(Key::M),
                i.pointer.button_pressed(PointerButton::Primary),
                i.pointer.button_pressed(PointerButton::Secondary),
                i.key_down(Key::Space),
            )
        });
        if !typing {
            if turn || back {
                pl.turn(back);
            }
            if mirror {
                pl.mirror();
            }
            if flip {
                pl.flip();
            }
        }
        pl.at = resp.hover_pos().map(|p| pl.corner_for(((p - origin) / self.zoom).to_pos2()));
        if !resp.hovered() || self.locked || (space && !typing) {
            return;
        }
        if stop {
            self.placing = None;
            return;
        }
        if let (true, Some(at)) = (put, pl.at) {
            let pi = self.plane;
            history.record(pi, &map.planes[pi]);
            pl.put(map, pi, at);
            out.changed = true;
        }
    }

    /// Loads references the map lists, forgets the others, and picks up finished loads.
    fn sync_references(&mut self, ctx: &egui::Context, map: &mut Map, out: &mut Output) {
        let max_side = ctx.input(|i| i.max_texture_side).min(16384);
        self.refs.retain(|k, _| map.references.iter().any(|r| &r.path == k));
        for r in &mut map.references {
            let view = self.refs.entry(r.path.clone()).or_insert_with(|| crate::reference::RefView::load(&r.path, max_side));
            view.poll(ctx, r.name());
            // A new picture starts as wide as the map.
            if r.px_per_square <= 0.0 {
                if let (Some([w, _]), Some(p)) = (view.picture_size(), map.planes.first()) {
                    r.px_per_square = w as f32 / p.width.max(1) as f32;
                    out.changed = true;
                }
            }
        }
        if self.ref_move.is_some_and(|i| i >= map.references.len()) {
            self.ref_move = None;
        }
    }

    /// Alt+drag moves the chosen reference (by whole squares for maps; Shift: freely).
    /// Returns true while it takes the mouse.
    fn move_reference(&mut self, ui: &egui::Ui, resp: &egui::Response, map: &mut Map, out: &mut Output) -> bool {
        let Some(ri) = self.ref_move else {
            self.ref_drag = None;
            return false;
        };
        let (alt, shift, pressed, down, pos) = ui.input(|i| (i.modifiers.alt, i.modifiers.shift, i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.interact_pos()));
        if !down {
            self.ref_drag = None;
        }
        if self.locked || !(alt || self.ref_drag.is_some()) {
            return false;
        }
        let Some(r) = map.references.get_mut(ri) else { return false };
        if pressed && resp.hovered() {
            if let Some(p) = pos {
                self.ref_drag = Some((p, r.x, r.y));
            }
        }
        if let (Some((p0, x0, y0)), Some(p)) = (self.ref_drag, pos) {
            let d = (p - p0) / self.zoom;
            let free = shift || crate::reference::is_picture(&r.path);
            let (nx, ny) = if free { (x0 + d.x, y0 + d.y) } else { ((x0 + d.x).round(), (y0 + d.y).round()) };
            if (nx, ny) != (r.x, r.y) {
                r.x = nx;
                r.y = ny;
                out.changed = true;
            }
        }
        true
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
        let chance_wheel = self.markers.is_some()
            && matches!(self.tool, Tool::Icon | Tool::Select)
            && !ui.ctx().egui_wants_keyboard_input()
            && ui.input(|i| i.key_down(Key::C));
        let mut last_wheel = None;
        for ev in events {
            if let egui::Event::MouseWheel { unit, delta, modifiers, .. } = ev {
                let d = if delta.y != 0.0 { delta.y } else { delta.x };
                let steps = match unit {
                    egui::MouseWheelUnit::Point => d / 50.0,
                    egui::MouseWheelUnit::Line => d,
                    egui::MouseWheelUnit::Page => d * 10.0,
                };
                if chance_wheel {
                    // Some systems send each notch twice in one frame: count it once.
                    if last_wheel != Some(steps) {
                        self.wheel_chance(steps);
                    }
                    last_wheel = Some(steps);
                } else if modifiers.ctrl || modifiers.command {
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

    /// The chance icons put down now get: their own in a room, else always there.
    fn chance_now(&self) -> u8 {
        if self.markers.is_some() { self.ghost_chance } else { 100 }
    }

    /// The wheel turned while C is held (in a room): the chance of the icon in hand, or of the
    /// selected one, in steps of 5.
    fn wheel_chance(&mut self, steps: f32) {

        self.chance_wheel += steps;
        while self.chance_wheel.abs() >= 1.0 {
            let dir = self.chance_wheel.signum() as i32;
            self.chance_wheel -= dir as f32;
            if self.tool == Tool::Icon {
                self.ghost_chance = step_chance(self.ghost_chance, dir);
            } else {
                self.pending_chance += dir;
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
            self.ghost_scale = Some((base * factor).clamp(MIN_ICON_SCALE, MAX_ICON_SCALE));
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
        self.ctrl_held = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
        self.shift_held = ui.input(|i| i.modifiers.shift);
        let hover = resp.hover_pos().map(|p| ((p - origin) / self.zoom).to_pos2());

        // Keyboard shortcuts.
        if !typing && !self.locked {
            struct Keys {
                tool: Option<Tool>,
                brush: Option<i32>,
                rotate: bool,
                step: bool,
                mirror: bool,
                flip: bool,
                under: bool,
                over: bool,
                shadow: bool,
                bottom: bool,
                top: bool,
                snap: bool,
                grid: bool,
                del: bool,
                del_wall: bool,
                smaller: bool,
                bigger: bool,
                up: bool,
                down: bool,
                patch: bool,
                slope: bool,
                slope_held: bool,
            }
            let k = ui.input(|i| {
                let m = i.modifiers;
                let ctrl = m.ctrl || m.command;
                let plain = !ctrl && !m.alt && !m.shift;
                let mut tool = None;
                for (k, t) in [
                    (Key::S, Tool::Select),
                    (Key::F, Tool::Fill),
                    (Key::B, Tool::Rect),
                    (Key::W, Tool::Wall),
                    (Key::E, Tool::Elevation),
                    (Key::K, Tool::Markers),
                    (Key::R, Tool::Replace),
                ] {
                    if plain && i.key_pressed(k) {
                        tool = Some(t);
                    }
                }
                let mut brush = None;
                // By the modifiers held at the key press itself, so a quick Shift+5 (%) never
                // counts as 5 when Shift is let go within the same frame.
                let pressed_plain = |k: Key| {
                    i.events.iter().any(|e| matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. }
                        if *key == k && !modifiers.shift && !modifiers.ctrl && !modifiers.alt && !modifiers.command))
                };
                for (k, b) in [(Key::Num1, 1), (Key::Num2, 2), (Key::Num3, 3), (Key::Num4, 5), (Key::Num5, 9)] {
                    if plain && pressed_plain(k) {
                        brush = Some(b);
                    }
                }
                let typed = |c: &str| i.events.iter().any(|e| matches!(e, egui::Event::Text(t) if t == c));
                Keys {
                    tool,
                    brush,
                    rotate: plain && i.key_pressed(Key::X),
                    step: m.shift && !ctrl && i.key_pressed(Key::X),
                    mirror: plain && i.key_pressed(Key::M),
                    flip: m.shift && !ctrl && i.key_pressed(Key::M),
                    under: typed("<") || (plain && i.key_pressed(Key::Comma)),
                    over: typed(">") || (plain && i.key_pressed(Key::Period)),
                    shadow: m.shift && !ctrl && i.key_pressed(Key::S),
                    bottom: plain && i.key_pressed(Key::U),
                    top: plain && i.key_pressed(Key::O),
                    snap: plain && i.key_pressed(Key::G),
                    grid: m.shift && !ctrl && i.key_pressed(Key::G),
                    del: i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                    del_wall: plain && i.key_pressed(Key::D),
                    smaller: i.key_pressed(Key::OpenBracket),
                    bigger: i.key_pressed(Key::CloseBracket),
                    up: (ctrl || plain) && (i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals)),
                    down: (ctrl || plain) && i.key_pressed(Key::Minus),
                    patch: plain && i.key_pressed(Key::P),
                    slope: plain && i.key_pressed(Key::L),
                    slope_held: i.key_down(Key::L) && !m.shift && !ctrl,
                }
            });
            // %: type the chance of the icon in hand (or of the selected icon), in a room.
            let percent = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(t) if t.contains('%'))));
            if percent && self.markers.is_some() && matches!(self.tool, Tool::Icon | Tool::Select) {
                let selected = self.selected_icon.filter(|&i| i < map.planes[pi].icons.len());
                let now = match (self.tool, selected) {
                    (Tool::Select, Some(i)) => Some(map.planes[pi].icons[i].chance),
                    (Tool::Icon, _) => Some(self.ghost_chance),
                    _ => None,
                };
                if let (Some(now), Some(at)) = (now, ui.input(|i| i.pointer.latest_pos())) {
                    self.chance_box = Some(ChanceBox { at, text: now.to_string(), for_selected: self.tool == Tool::Select, fresh: true });
                }
            }
            // L over a height edge: slope on / off; holding L and moving does the same along it.
            let edge = hover.and_then(|h| map.planes[pi].nearest_edge(h.x, h.y, 0.35));
            if k.slope {
                if let Some(e) = edge {
                    history.record(pi, &map.planes[pi]);
                    let on = !map.planes[pi].slope(e);
                    map.planes[pi].set_slope(e, on);
                    self.slope_drag = Some(on);
                    out.changed = true;
                }
            } else if let (Some(on), true, Some(e)) = (self.slope_drag, k.slope_held, edge) {
                out.changed |= map.planes[pi].set_slope(e, on);
            }
            if !k.slope_held {
                self.slope_drag = None;
            }
            if k.patch && self.tool == Tool::Elevation {
                // Pick the height patch under the cursor (or let go of it).
                let at = hover.filter(|h| map.planes[pi].contains(h.x.floor() as i32, h.y.floor() as i32)).map(|h| (h.x as u32, h.y as u32));
                let same = match (at, self.selected_height) {
                    (Some((x, y)), Some((sp, sx, sy))) if sp == pi => map.planes[pi].height_squares(sx, sy).contains(&(x, y)),
                    _ => false,
                };
                self.selected_height = if same { None } else { at.map(|(x, y)| (pi, x, y)) };
            } else if k.patch {
                // Pick the patch under the cursor (or let go of it).
                let at = hover.filter(|h| map.planes[pi].contains(h.x.floor() as i32, h.y.floor() as i32)).map(|h| (h.x as u32, h.y as u32));
                let same = match (at, self.selected_patch) {
                    (Some((x, y)), Some((sp, sx, sy))) if sp == pi => map.planes[pi].patch_squares(sx, sy).contains(&(x, y)),
                    _ => false,
                };
                self.selected_patch = if same { None } else { at.map(|(x, y)| (pi, x, y)) };
            }
            if let Some(t) = k.tool.filter(|&t| t != Tool::Markers || self.markers.is_some()) {
                self.tool = t;
            }
            if let Some(b) = k.brush {
                self.brush = b;
            }
            let terrain_tool = matches!(self.tool, Tool::Floor | Tool::Fill | Tool::Rect | Tool::Wall | Tool::Replace);
            if terrain_tool && (k.rotate || k.mirror || k.flip) {
                if k.rotate {
                    self.terrain_turn = self.terrain_turn.turned();
                }
                if k.mirror {
                    self.terrain_turn = self.terrain_turn.mirror();
                }
                if k.flip {
                    self.terrain_turn = self.terrain_turn.flip();
                }
            } else if k.rotate {
                self.rotate(self.rotate_step, env);
            }
            if k.step {
                self.rotate_step = match self.rotate_step as i32 {
                    15 => 45.0,
                    45 => 90.0,
                    _ => 15.0,
                };
            }
            if k.snap {
                self.snap = !self.snap;
            }
            if k.grid {
                self.show_grid = !self.show_grid;
            }
            let bi = BRUSH_SIZES.iter().position(|&b| b == self.brush).unwrap_or(0);
            if k.smaller {
                self.brush = BRUSH_SIZES[bi.saturating_sub(1)];
            }
            if k.bigger {
                self.brush = BRUSH_SIZES[(bi + 1).min(BRUSH_SIZES.len() - 1)];
            }
            // Icon flags: for the icon about to be placed, or the selected one.
            // U / O toggle between "under / over all icons" and normal.
            let layer = |cur: i8| if k.bottom { if cur == -1 { 0 } else { -1 } } else if k.top { if cur == 1 { 0 } else { 1 } } else { cur };
            if (!terrain_tool && (k.mirror || k.flip)) || k.under || k.over || k.shadow || k.bottom || k.top {
                let sel = self.selected_icon.filter(|&i| self.tool == Tool::Select && i < map.planes[pi].icons.len());
                if let Some(i) = sel {
                    history.record(pi, &map.planes[pi]);
                    let ic = &mut map.planes[pi].icons[i];
                    ic.mirror_x ^= k.mirror;
                    ic.mirror_y ^= k.flip;
                    if k.under { ic.above_walls = false; }
                    if k.over { ic.above_walls = true; }
                    ic.glow ^= k.shadow;
                    ic.layer = layer(ic.layer);
                    history.discard_if_unchanged(map);
                    out.changed = true;
                } else {
                    self.ghost_mirror_x ^= k.mirror;
                    self.ghost_mirror_y ^= k.flip;
                    if k.under { self.ghost_above_walls = false; }
                    if k.over { self.ghost_above_walls = true; }
                    self.ghost_glow ^= k.shadow;
                    self.ghost_layer = layer(self.ghost_layer);
                }
            }
            if k.del && self.tool != Tool::Markers {
                // The selected icon, or else the icon under the cursor.
                let target = self.selected_icon.filter(|_| self.tool == Tool::Select).or_else(|| {
                    let h = hover?;
                    self.icon_under(&map.planes[pi], h.x, h.y, env.icon_tex, env.assets)
                });
                if let Some(i) = target.filter(|&i| i < map.planes[pi].icons.len()) {
                    history.record(pi, &map.planes[pi]);
                    map.planes[pi].icons.remove(i);
                    self.selected_icon = None;
                    out.changed = true;
                }
            }
            if k.del_wall && self.tool == Tool::Wall && self.wall_mode == WallMode::Solid {
                if let Some(h) = hover {
                    history.record(pi, &map.planes[pi]);
                    for (x, y) in brush_cells(h.x.floor() as i32, h.y.floor() as i32, self.brush) {
                        out.changed |= map.planes[pi].set_solid(x, y, false);
                    }
                    history.discard_if_unchanged(map);
                }
            } else if k.del_wall {
                if let Some(e) = hover.and_then(|h| map.planes[pi].nearest_edge(h.x, h.y, 0.5)) {
                    history.record(pi, &map.planes[pi]);
                    out.changed |= map.planes[pi].set_wall(e, NONE);
                    history.discard_if_unchanged(map);
                }
            }
            // Plus / Minus: raise or lower the ground under the brush.
            if (k.up || k.down) && self.stroke.is_none() {
                if let Some(h) = hover {
                    history.record(pi, &map.planes[pi]);
                    let mut any = false;
                    for (x, y) in brush_cells(h.x.floor() as i32, h.y.floor() as i32, self.brush) {
                        any |= map.planes[pi].raise(x, y, if k.up { 1 } else { -1 });
                    }
                    history.discard_if_unchanged(map);
                    out.changed |= any;
                }
            }
        }

        // Chance of the selected icon (C + wheel).
        if self.pending_chance != 0 {
            if let Some(i) = self.selected_icon.filter(|&i| i < map.planes[pi].icons.len()) {
                history.record(pi, &map.planes[pi]);
                let ic = &mut map.planes[pi].icons[i];
                let dir = self.pending_chance.signum();
                for _ in 0..self.pending_chance.abs() {
                    ic.chance = step_chance(ic.chance, dir);
                }
                out.changed = true;
            }
            self.pending_chance = 0;
        }

        // Rotation / resizing of the selected icon (keys or wheel).
        if self.pending_rotate != 0.0 || self.pending_scale != 1.0 {
            if let Some(i) = self.selected_icon.filter(|&i| i < map.planes[pi].icons.len()) {
                history.record(pi, &map.planes[pi]);
                let ic = &mut map.planes[pi].icons[i];
                ic.angle = (ic.angle + self.pending_rotate).rem_euclid(360.0);
                ic.scale = (ic.scale * self.pending_scale).clamp(MIN_ICON_SCALE, MAX_ICON_SCALE);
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

        // Room markers: put or remove while a button is held.
        if self.tool == Tool::Markers {
            let size = (map.planes[pi].width, map.planes[pi].height);
            if let Some(ms) = &mut self.markers {
                if !typing && !self.locked {
                    let h = hover.map(|h| (h.x.floor() as i32, h.y.floor() as i32));
                    out.changed |= self.keys.keys(ui, ms, h, size);
                }
                if self.keys.mode == crate::keys::MarkerMode::Select {
                    if let Some(p) = pos {
                        let active = !self.locked && resp.hovered() && !(space && !typing);
                        let shift = ui.input(|i| i.modifiers.shift);
                        out.changed |= self.keys.select_input(ms, p, active, p_pressed, p_down, s_pressed, shift, size);
                    }
                    return;
                }
            }
            if let (Some(ms), Some(p)) = (&mut self.markers, pos) {
                let plane = &map.planes[pi];
                let (x, y) = (p.x.floor() as i32, p.y.floor() as i32);
                if (p_pressed || s_pressed) && resp.hovered() && plane.contains(x, y) && !self.locked && !(space && !typing) {
                    self.keys.snapshot(ms);
                }
                if !self.locked && resp.hovered() && !(space && !typing) && plane.contains(x, y) && (p_down || s_down || p_pressed || s_pressed) {
                    let (x, y) = (x as u32, y as u32);
                    let before = ms.len();
                    let old: Vec<Marker> = ms.iter().filter(|m| m.x == x && m.y == y).copied().collect();
                    ms.retain(|m| m.x != x || m.y != y);
                    let put = p_down || p_pressed;
                    if put {
                        let number = if self.marker_kind == MarkerKind::Blocked { 0 } else { self.marker_number };
                        ms.push(Marker { x, y, kind: self.marker_kind, number });
                    }
                    let same = old.len() == 1 && put && old[0] == *ms.last().unwrap();
                    out.changed |= !(same || (before == ms.len() && old.is_empty()));
                }
            }
            return;
        }

        // Start a new action.
        if self.stroke.is_none() && !self.locked && resp.hovered() && !(space && !typing) && (p_pressed || s_pressed) {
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
                if s.area {
                    let plane = &map.planes[pi];
                    let (ax, ay) = (s.start.x.floor() as i32, s.start.y.floor() as i32);
                    let (bx, by) = (p.x.floor() as i32, p.y.floor() as i32);
                    let clamp = |v: i32, n: u32| v.clamp(0, n as i32 - 1) as u32;
                    let (x0, x1) = (clamp(ax.min(bx), plane.width), clamp(ax.max(bx), plane.width));
                    let (y0, y1) = (clamp(ay.min(by), plane.height), clamp(ay.max(by), plane.height));
                    let moved = (p - s.start).length() > 0.3;
                    self.area = moved.then_some((pi, x0, y0, x1 - x0 + 1, y1 - y0 + 1));
                }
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
                            s.changed |= map.planes[pi].set_floor(x, y, self.mixed(x, y, s.paint));
                            if let Some(l) = self.paint_level {
                                s.changed |= map.planes[pi].set_elevation(x, y, l);
                            }
                        }
                    }
                }
                if !s.area {
                    history.discard_if_unchanged(map);
                }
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
            area: false,
        };
        let assets = env.assets;
        let active_terrain = env.active_terrain;
        let turn = self.terrain_turn;
        let terrain_paint = |map: &mut Map| active_terrain.map(|id| map.terrain_index(AssetRef { turn, ..asset_ref(&assets[id as usize]) }));
        // Right click picks what is under the cursor (except where it has its own meaning).
        // (Shift / Ctrl + right click reach an icon with every tool.)
        let to_icon = self.shift_held || self.ctrl_held;
        let picks = !primary && (to_icon || !(self.tool == Tool::Elevation && self.elevation_mode != ElevationMode::Set));
        if picks {
            if self.tool == Tool::Select {
                // Picking something else lets go of the selected icon (picking it again re-selects it).
                self.selected_icon = None;
            }
            let (ctrl, shift) = (self.ctrl_held, self.shift_held);
            let icon_tex = &*env.icon_tex;
            // Terrain tools pick the terrain even under icons (Shift / Ctrl + right click still
            // reach an icon there); the Icons tool also catches an icon just beside the cursor.
            let terrain_tool = matches!(self.tool, Tool::Floor | Tool::Fill | Tool::Rect | Tool::Replace);
            let hit = if (self.tool == Tool::Wall || self.tool == Tool::Elevation || terrain_tool) && !shift && !ctrl {
                None
            } else {
                let plane = &map.planes[pi];
                self.icon_under(plane, p.x, p.y, icon_tex, assets).or_else(|| {
                    if self.tool != Tool::Icon {
                        return None;
                    }
                    if self.pick_by_pixels {
                        return self.icon_near(plane, p.x, p.y, 0.15, icon_tex, assets);
                    }
                    plane
                        .icons
                        .iter()
                        .enumerate()
                        .map(|(i, ic)| (i, (ic.x - p.x).hypot(ic.y - p.y)))
                        .filter(|&(_, d)| d < 0.45)
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                        .map(|(i, _)| i)
                })
            };
            if let Some(i) = hit {
                if shift {
                    // Select it, to change its settings in the corner panel or drag it around.
                    self.tool = Tool::Select;
                    self.selected_icon = Some(i);
                    return;
                }
                let ic = map.planes[pi].icons[i].clone();
                out.picked_icon = self.layer.resolved_icons.get(ic.icon as usize).copied().flatten();
                out.picked_scale = Some(ic.scale);
                self.ghost_angle = ic.angle;
                self.ghost_mirror_x = ic.mirror_x;
                self.ghost_mirror_y = ic.mirror_y;
                self.ghost_above_walls = ic.above_walls;
                self.ghost_glow = ic.glow;
                self.ghost_opacity = ic.opacity;
                if self.markers.is_some() {
                    self.ghost_chance = ic.chance;
                }
                self.ghost_on_walls = ic.on_walls;
                self.ghost_under_grid = ic.under_grid;
                self.ghost_layer = ic.layer;
                self.ghost_stretch = (ic.stretch_x, ic.stretch_y);
                if ctrl {
                    // Cut: take it off the map, ready to be placed somewhere else.
                    history.record(pi, &map.planes[pi]);
                    map.planes[pi].icons.remove(i);
                    self.selected_icon = None;
                    out.changed = true;
                }
                return;
            }
            if self.tool == Tool::Icon {
                // Nothing to pick up here: empty the hand.
                out.drop_icon = true;
                self.selected_icon = None;
                return;
            }
            if self.tool == Tool::Elevation {
                if map.planes[pi].contains(cx, cy) {
                    self.set_level = map.planes[pi].elevation_at(cx as u32, cy as u32);
                }
                return;
            }
            let find = |map: &Map, t: u16| map.terrain_palette.get(t as usize).and_then(|r| env.index.find(AssetKind::Terrain, r));
            if self.tool == Tool::Wall && self.wall_mode == WallMode::Joints {
                if let Some(e) = map.planes[pi].nearest_edge(p.x, p.y, 0.5) {
                    history.record(pi, &map.planes[pi]);
                    out.changed |= map.planes[pi].set_gives_way(e, false);
                    history.discard_if_unchanged(map);
                }
                return;
            }
            if self.tool == Tool::Wall && self.wall_mode == WallMode::Window {
                if let Some(e) = map.planes[pi].nearest_edge(p.x, p.y, 0.5) {
                    history.record(pi, &map.planes[pi]);
                    out.changed |= map.planes[pi].set_window(e, None);
                    history.discard_if_unchanged(map);
                }
                return;
            }
            if (self.tool == Tool::Wall && self.wall_mode != WallMode::Solid) || self.tool == Tool::Replace || self.tool == Tool::Select {
                // The edge wall nearest the cursor, or else the floor (e.g. a solid wall square).
                if let Some(e) = map.planes[pi].nearest_edge(p.x, p.y, 0.3) {
                    let t = map.planes[pi].wall(e);
                    if t != NONE {
                        if self.wall_level.is_some() {
                            self.wall_level = Some(map.planes[pi].wall_height(e));
                        }
                        out.picked_terrain = find(map, t);
                        self.terrain_turn = map.terrain_palette.get(t as usize).map_or_else(Turn::default, |r| r.turn);
                        if self.tool == Tool::Select {
                            // A wall picked while selecting: carry on with the Walls tool.
                            self.tool = Tool::Wall;
                            self.wall_mode = WallMode::Build;
                        }
                        return;
                    }
                }
            }
            if map.planes[pi].contains(cx, cy) {
                let t = map.planes[pi].floor_at(cx as u32, cy as u32);
                out.picked_terrain = find(map, t);
                if let Some(r) = map.terrain_palette.get(t as usize) {
                    self.terrain_turn = r.turn;
                }
                if self.tool != Tool::Wall {
                    self.paint_level = Some(map.planes[pi].elevation_at(cx as u32, cy as u32));
                }
            }
            return;
        }
        // A random mix: each square painted gets one of its terrains, new dice every stroke.
        self.mix = if env.active_mix.len() > 1 {
            env.active_mix.iter().filter_map(|&id| assets.get(id as usize)).map(|a| map.terrain_index(AssetRef { turn, ..asset_ref(a) })).collect()
        } else {
            Vec::new()
        };
        self.mix_seed = self.mix_seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
        match self.tool {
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
                let before = map.planes[pi].floor.clone();
                out.changed |= map.planes[pi].bucket_fill_at(cx, cy, t, self.paint_level) > 0;
                self.scatter(&mut map.planes[pi], &before, t);
                history.discard_if_unchanged(map);
            }
            Tool::Wall if self.wall_mode == WallMode::Solid => {
                let Some(t) = terrain_paint(map) else { return };
                s.paint = t;
                history.record(pi, &map.planes[pi]);
                self.apply(&mut s, p, map);
                self.stroke = Some(s);
            }
            Tool::Replace => {
                let Some(t) = terrain_paint(map) else { return };
                // Shift: everywhere on the map (Ctrl too: only this level).
                let levels: Vec<usize> = if self.shift_held && !self.ctrl_held && map.planes.len() > 1 { (0..map.planes.len()).collect() } else { vec![pi] };
                let look = Self::replace_look(&map.planes[pi], p);
                history.record_planes(levels.iter().map(|&i| (i, map.planes[i].clone())).collect());
                for &i in &levels {
                    let (walls, squares) = if i == pi || look.is_none() {
                        Self::replace_target(&map.planes[i], p, self.shift_held)
                    } else {
                        Self::replace_all_of(&map.planes[i], look.unwrap())
                    };
                    let plane = &mut map.planes[i];
                    for e in walls {
                        out.changed |= plane.set_wall(e, t);
                    }
                    let before = plane.floor.clone();
                    out.changed |= plane.replace_floor(&squares, t) > 0;
                    self.scatter(plane, &before, t);
                }
                history.discard_if_unchanged(map);
            }
            Tool::Wall => {
                if self.wall_mode == WallMode::Build {
                    let Some(t) = terrain_paint(map) else { return };
                    s.paint = t;
                }
                if self.wall_mode == WallMode::Joints {
                    // The first wall clicked decides: mark (or unmark) every section dragged over.
                    let Some(e) = map.planes[pi].nearest_edge(p.x, p.y, 0.5).filter(|&e| map.planes[pi].wall(e) != NONE) else { return };
                    s.paint = !map.planes[pi].gives_way(e) as u16;
                }
                history.record(pi, &map.planes[pi]);
                if let Some(e) = map.planes[pi].nearest_edge(p.x, p.y, 0.5) {
                    s.changed |= self.put_wall(&mut map.planes[pi], e, s.paint);
                }
                self.stroke = Some(s);
            }
            Tool::Elevation => {
                history.record(pi, &map.planes[pi]);
                self.apply(&mut s, p, map);
                self.stroke = Some(s);
            }
            Tool::Icon => {
                let Some(id) = env.active_icon else { return };
                let base = self.ghost_scale.unwrap_or_else(|| Self::auto_scale(env, id));
                let scale = base * self.ghost_vary;
                let icon = map.icon_index(asset_ref(&env.assets[id as usize]));
                let (x, y) = self.snap_point(p.x, p.y);
                history.record(pi, &map.planes[pi]);
                map.planes[pi].icons.push(IconInstance {
                    icon, x, y, angle: self.ghost_angle, scale,
                    mirror_x: self.ghost_mirror_x, mirror_y: self.ghost_mirror_y,
                    above_walls: self.ghost_above_walls, glow: self.ghost_glow, layer: self.ghost_layer, chance: self.chance_now(), id: 0, link: None, opacity: self.ghost_opacity, on_walls: self.ghost_on_walls, under_grid: self.ghost_under_grid, stretch_x: self.ghost_stretch.0, stretch_y: self.ghost_stretch.1,
                });
                // The usual size is remembered, not the random one.
                out.placed = Some((id, base));
                out.changed = true;
            }
            Tool::Markers => {}
            Tool::Select => {
                if !primary {
                    self.linking = None;
                    return;
                }
                let hit = self.icon_under(&map.planes[pi], p.x, p.y, env.icon_tex, assets);
                // Finishing a link: the clicked icon becomes the condition of the selected one.
                if let Some((src, when)) = self.linking.take() {
                    if let Some(j) = hit.filter(|&j| j != src && src < map.planes[pi].icons.len()) {
                        history.record(pi, &map.planes[pi]);
                        let id = map.planes[pi].icon_id(j);
                        map.planes[pi].icons[src].link = Some(IconLink { to: id, when_present: when });
                        out.changed = true;
                    }
                    self.selected_icon = Some(src);
                    return;
                }
                self.selected_icon = hit;
                if let Some(i) = hit {
                    let ic = &map.planes[pi].icons[i];
                    s.icon_offset = vec2(ic.x - p.x, ic.y - p.y);
                    history.record(pi, &map.planes[pi]);
                    self.stroke = Some(s);
                } else {
                    // Empty spot: drag out an area (to make a room from); a click lets go of it.
                    self.area = None;
                    s.area = true;
                    self.stroke = Some(s);
                }
            }
        }
    }

    /// Applies the current stroke at point `p` (in squares).
    /// What a Replace click at `p` changes: the wall nearest the cursor and those of the same
    /// look joined to it, or else the solid block under it; with `all`, every one of that look.
    /// What the Replace tool points at: a wall of this terrain (true) or squares of it
    /// (false), with whether they are solid.
    fn replace_look(plane: &Plane, p: Pos2) -> Option<(u16, bool, bool)> {
        if let Some(e) = plane.nearest_edge(p.x, p.y, 0.25).filter(|&e| plane.wall(e) != NONE) {
            return Some((plane.wall(e), true, false));
        }
        let (x, y) = (p.x.floor() as i32, p.y.floor() as i32);
        if !plane.contains(x, y) {
            return None;
        }
        let t = plane.floor_at(x as u32, y as u32);
        (t != NONE).then(|| (t, false, plane.solid_at(x as u32, y as u32)))
    }

    /// Everything of that look on a plane.
    fn replace_all_of(plane: &Plane, (t, wall, solid): (u16, bool, bool)) -> (Vec<Edge>, Vec<(u32, u32)>) {
        if wall {
            (plane.walls_of(t), Vec::new())
        } else {
            (Vec::new(), plane.squares_of(t, Some(solid)))
        }
    }

    fn replace_target(plane: &Plane, p: Pos2, all: bool) -> (Vec<Edge>, Vec<(u32, u32)>) {
        if let Some(e) = plane.nearest_edge(p.x, p.y, 0.25).filter(|&e| plane.wall(e) != NONE) {
            return (if all { plane.walls_of(plane.wall(e)) } else { plane.wall_group(e) }, Vec::new());
        }
        let (x, y) = (p.x.floor() as i32, p.y.floor() as i32);
        if !plane.contains(x, y) {
            return (Vec::new(), Vec::new());
        }
        let (x, y) = (x as u32, y as u32);
        let t = plane.floor_at(x, y);
        let solid = plane.solid_at(x, y);
        let squares = match (all, solid) {
            (true, _) if t == NONE => Vec::new(),
            (true, s) => plane.squares_of(t, Some(s)),
            (false, true) => plane.solid_group(x, y),
            (false, false) => plane.floor_group(x, y),
        };
        (Vec::new(), squares)
    }

    /// Walls tool on edge `e`: builds a wall of terrain `paint` (at the chosen height, or as
    /// high as the floor beside it), or in Window mode puts a window in the wall there.
    fn put_wall(&self, plane: &mut Plane, e: Edge, paint: u16) -> bool {
        if self.wall_mode == WallMode::Joints {
            return plane.wall(e) != NONE && plane.set_gives_way(e, paint != 0);
        }
        if self.wall_mode == WallMode::Window {
            if plane.wall(e) == NONE {
                return false;
            }
            return plane.set_window(e, Some(WallWindow { fresh_pattern: self.window_fresh, width: self.window_width, ..WallWindow::on(e, self.window_align, self.window_size) }));
        }
        let mut changed = plane.set_wall(e, paint);
        let level = self.wall_level.unwrap_or_else(|| {
            let (a, b) = match e {
                Edge::V { x, y } => ((x as i32 - 1, y as i32), (x as i32, y as i32)),
                Edge::H { x, y } => ((x as i32, y as i32 - 1), (x as i32, y as i32)),
            };
            let h = |(x, y): (i32, i32)| plane.contains(x, y).then(|| plane.elevation_at(x as u32, y as u32));
            h(a).into_iter().chain(h(b)).max().unwrap_or(0)
        });
        changed |= plane.set_wall_height(e, level);
        changed
    }

    /// The terrain for square (x, y): `t`, or one of the random mix.
    fn mixed(&self, x: i32, y: i32, t: u16) -> u16 {
        if self.mix.is_empty() {
            return t;
        }
        let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ self.mix_seed;
        h ^= h >> 16;
        h = h.wrapping_mul(0x7feb_352d);
        h ^= h >> 15;
        h = h.wrapping_mul(0x846c_a68b);
        h ^= h >> 16;
        self.mix[h as usize % self.mix.len()]
    }

    /// After filling with `t`: with a random mix, the squares that just became `t` get mixed.
    fn scatter(&self, plane: &mut bm_core::map::Plane, before: &[u16], t: u16) {
        if self.mix.is_empty() {
            return;
        }
        for i in 0..plane.floor.len().min(before.len()) {
            if plane.floor[i] == t && before[i] != t {
                let (x, y) = ((i as u32 % plane.width) as i32, (i as u32 / plane.width) as i32);
                let v = self.mixed(x, y, t);
                plane.replace_floor(&[(x as u32, y as u32)], v);
            }
        }
    }

    fn apply(&self, s: &mut StrokeState, p: Pos2, map: &mut Map) {
        let plane = &mut map.planes[self.plane];
        let primary = s.button == PointerButton::Primary;
        let (cx, cy) = (p.x.floor() as i32, p.y.floor() as i32);
        match self.tool {
            Tool::Floor => {
                for (x, y) in brush_cells(cx, cy, self.brush) {
                    if s.visited.insert((x, y)) {
                        s.changed |= plane.set_floor(x, y, self.mixed(x, y, s.paint));
                        if let Some(l) = self.paint_level {
                            s.changed |= plane.set_elevation(x, y, l);
                        }
                    }
                }
            }
            Tool::Elevation if self.elevation_mode == ElevationMode::Slope => {
                if let Some(e) = plane.nearest_edge(p.x, p.y, 0.35) {
                    s.changed |= plane.set_slope(e, primary);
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
                            (ElevationMode::Slope, _) => false,
                        };
                    }
                }
            }
            Tool::Wall if self.wall_mode == WallMode::Solid => {
                for (x, y) in brush_cells(cx, cy, self.brush) {
                    if s.visited.insert((x, y)) {
                        s.changed |= plane.set_floor(x, y, s.paint);
                        s.changed |= plane.set_solid(x, y, true);
                        if let Some(l) = self.wall_level {
                            s.changed |= plane.set_elevation(x, y, l);
                        }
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
                    s.changed |= self.put_wall(plane, e, s.paint);
                }
            }
            Tool::Select if s.area => {}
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
            Tool::Rect | Tool::Fill | Tool::Icon | Tool::Markers | Tool::Replace => {}
        }
    }

    // ------------------------------------------------------------------ drawing

    fn draw(&mut self, painter: &egui::Painter, clip: Rect, map: &Map, env: &mut Env, origin: Pos2) {
        let plane = &map.planes[self.plane];
        let z = self.zoom;
        let to_screen = |x: f32, y: f32| origin + vec2(x, y) * z;

        let map_rect = Rect::from_min_max(to_screen(0.0, 0.0), to_screen(plane.width as f32, plane.height as f32));
        painter.rect_filled(map_rect, 0.0, Color32::from_gray(30));

        // Reference maps and pictures under the map (beside it, or showing through empty squares).
        if !self.exporting {
            self.draw_references(painter, clip, map, env, origin, false);
        }

        let (frame, range) = self.layer.draw_floors(painter, clip, map, self.plane, env, origin, z);
        self.layer.draw_icons_under_grid(painter, map, self.plane, env, origin, z, range);
        if self.show_grid && z >= 6.0 {
            self.draw_grid(painter, range, &to_screen);
        }
        self.layer.draw_rest(painter, &frame, map, self.plane, env, origin, z, range);

        if !self.exporting {
            self.draw_references(painter, clip, map, env, origin, true);
        }

        // Selection outline.
        if let Some(ic) = self.selected_icon.filter(|_| !self.exporting).and_then(|i| plane.icons.get(i)) {
            let a = self.layer.icon_asset(ic.icon);
            let (w, h) = icon_size(env.icon_tex, env.assets, a);
            let pts = icon_corners(ic, w, h, origin, z, 1.0).to_vec();
            painter.add(Shape::closed_line(pts, Stroke::new(2.0, Color32::from_rgb(90, 200, 255))));
            let (size, bounds) = measured(env, a, ic);
            self.measured_sel = Some(size);
            if self.measure {
                draw_measure(painter, ic, (w, h), bounds, origin, z, &self.unit);
            }
        } else {
            self.measured_sel = None;
        }

        if let Some(ms) = self.markers.as_ref().filter(|_| !self.exporting) {
            self.keys.draw(painter, ms, &to_screen, z);
            // Icon links: a line from the icon that decides to the icon that depends on it.
            for ic in &plane.icons {
                let Some(l) = ic.link else { continue };
                let Some(t) = plane.icons.iter().find(|o| o.id != 0 && o.id == l.to) else { continue };
                let col = if l.when_present { Color32::from_rgb(110, 220, 120) } else { Color32::from_rgb(240, 100, 90) };
                let (a, b) = (to_screen(t.x, t.y), to_screen(ic.x, ic.y));
                painter.line_segment([a, b], Stroke::new(3.0, Color32::from_black_alpha(160)));
                painter.line_segment([a, b], Stroke::new(1.5, col));
                painter.circle_filled(a, 3.5, col);
                painter.circle(b, 5.0, Color32::from_black_alpha(120), Stroke::new(1.5, col));
            }
        }

        painter.rect_stroke(map_rect, 0.0, Stroke::new(1.0, Color32::from_gray(90)), egui::StrokeKind::Outside);
    }

    /// The map's references that are drawn under (`over` false) or over it.
    fn draw_references(&mut self, painter: &egui::Painter, clip: Rect, map: &Map, env: &mut Env, origin: Pos2, over: bool) {
        let z = self.zoom;
        for r in map.references.iter().filter(|r| r.visible && r.over == over) {
            let Some(view) = self.refs.get_mut(&r.path) else { continue };
            let o = origin + vec2(r.x, r.y) * z;
            let mut p = painter.clone();
            p.set_opacity(r.opacity);
            view.draw(&p, clip, r, env, o, z);
        }
    }

    /// Grid lines over the floors.
    fn draw_grid(&self, painter: &egui::Painter, (x0, x1, y0, y1): (u32, u32, u32, u32), to_screen: &dyn Fn(f32, f32) -> Pos2) {
        let z = self.zoom;
        // Fade the grid out when zoomed far out, so it never turns into a grey haze.
        let fade = ((z - 6.0) / 14.0).clamp(0.0, 1.0);
        let (top, bottom) = (to_screen(0.0, y0 as f32).y, to_screen(0.0, y1 as f32).y);
        let (left, right) = (to_screen(x0 as f32, 0.0).x, to_screen(x1 as f32, 0.0).x);
        if self.grid_style.beveled {
            // Floorplan Generator's look: a dark line, and a light line just below / right of it,
            // each one image pixel wide at 64 pixels per square (never thinner than a screen pixel).
            let px = self.line_scale / painter.ctx().pixels_per_point();
            let k = self.grid_style.bevel.clamp(0.25, 6.0);
            let w = (z / 64.0 * k).clamp(px, (4.0 * k * self.line_scale).max(px));
            let dark = Color32::from_rgba_unmultiplied(82, 82, 82, (125.0 * fade) as u8);
            let light = Color32::from_rgba_unmultiplied(185, 185, 185, (88.0 * fade) as u8);
            for x in x0..=x1 {
                let sx = to_screen(x as f32, 0.0).x;
                painter.rect_filled(Rect::from_min_max(pos2(sx - w, top), pos2(sx, bottom)), 0.0, dark);
                painter.rect_filled(Rect::from_min_max(pos2(sx, top), pos2(sx + w, bottom)), 0.0, light);
            }
            for y in y0..=y1 {
                let sy = to_screen(0.0, y as f32).y;
                painter.rect_filled(Rect::from_min_max(pos2(left, sy - w), pos2(right, sy)), 0.0, dark);
                painter.rect_filled(Rect::from_min_max(pos2(left, sy), pos2(right, sy + w)), 0.0, light);
            }
        } else {
            let [r, g, b, a] = self.grid_style.color;
            let c = Stroke::new(self.grid_style.width * self.line_scale, Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * fade) as u8));
            for x in x0..=x1 {
                painter.line_segment([to_screen(x as f32, y0 as f32), to_screen(x as f32, y1 as f32)], c);
            }
            for y in y0..=y1 {
                painter.line_segment([to_screen(x0 as f32, y as f32), to_screen(x1 as f32, y as f32)], c);
            }
        }
    }

}

/// Everything needed to draw one map: its palette looked up in the library, and its floors and
/// walls built into blocks (kept until something changes).
pub struct MapLayer {
    pub resolved_terrain: Vec<Option<u32>>,
    /// Orientation of each terrain palette entry.
    terrain_turns: Vec<Turn>,
    pub resolved_icons: Vec<Option<u32>>,
    resolved_key: (usize, usize, usize),
    renderer: MapRenderer,
    /// The level as drawn when patches have their own look (see `patched`).
    patch_cache: Option<PatchCache>,
    /// Fences found so far, by the library number of their strip (None: not a fence).
    fences: std::cell::RefCell<std::collections::HashMap<u32, Option<std::rc::Rc<bm_core::fence::FenceParts>>>>,
    /// Icons are cut off at the map's edge: what reaches past it is not drawn (or exported).
    pub clip_icons: bool,
}

/// A copy of a level in which each patch with its own look has its own terrain number (after
/// the map's terrains), so the renderer draws it with that look.
struct PatchCache {
    key: u64,
    plane: Plane,
    /// For each extra terrain number: the terrain, and the index of its patch record (None:
    /// solid wall squares of that terrain).
    extra: Vec<(u16, Option<usize>)>,
}

fn patch_key(map: &Map, pi: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let p = &map.planes[pi];
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (pi, map.terrain_palette.len(), p.width, p.height).hash(&mut h);
    (&p.floor, &p.elevation, &p.walls_v, &p.walls_h, &p.wall_heights_v, &p.wall_heights_h, &p.solid, map.version).hash(&mut h);
    (&p.slopes_v, &p.slopes_h, &p.gives_way_v, &p.gives_way_h).hash(&mut h);
    for w in &p.windows {
        (w.vertical, w.x, w.y, w.align as u8, w.size.to_bits(), w.width.to_bits(), w.fresh_pattern).hash(&mut h);
    }
    for pt in &p.patches {
        (pt.x, pt.y, pt.t, pt.own, pt.straightness.to_bits(), pt.fuzziness.to_bits(), pt.spacing.to_bits(), pt.black_border, pt.casts_no_shadow).hash(&mut h);
    }
    h.finish()
}

impl Default for MapLayer {
    fn default() -> Self {
        Self {
            resolved_terrain: Vec::new(),
            terrain_turns: Vec::new(),
            resolved_icons: Vec::new(),
            resolved_key: (usize::MAX, 0, 0),
            renderer: MapRenderer::default(),
            patch_cache: None,
            fences: Default::default(),
            clip_icons: true,
        }
    }
}

impl MapLayer {
    pub fn invalidate(&mut self) {
        self.renderer.clear();
        self.resolved_key = (usize::MAX, 0, 0);
        self.fences.borrow_mut().clear();
    }

    /// The fence whose strip is library picture `id`, with its pictures loaded as far as they
    /// are (None if it is not a fence, or its strip is not loaded yet).
    fn fence_look(&self, id: u32, env: &mut Env, screen_px_per_square: f32, strip_loaded: bool) -> Option<FenceLook> {
        let a = &env.assets[id as usize];
        if !bm_core::fence::is_strip_path(&a.rel_path) {
            return None;
        }
        let size = match &a.attrs {
            Attrs::Terrain(t) => t.fence_size.clamp(0.25, 1.5),
            _ => 1.0,
        };
        let parts = self.fences.borrow_mut().entry(id).or_insert_with(|| bm_core::fence::read(&asset_path(env.roots, a)).map(std::rc::Rc::new)).clone()?;
        if !strip_loaded {
            return None;
        }
        let ratio = screen_px_per_square / (parts.px_per_square * size).max(1.0);
        let mut load = |path: &std::path::Path| -> Option<eframe::egui::TextureId> {
            use std::hash::{Hash, Hasher};
            // Fence pictures are not in the library: numbers of their own, from their path.
            let mut h = std::collections::hash_map::DefaultHasher::new();
            path.hash(&mut h);
            let pid = 0x8000_0000 | (h.finish() as u32 & 0x7fff_ffff);
            env.terrain_tex.get(pid, || path.to_path_buf()).map(|t| t.for_scale(ratio))
        };
        // Everything drawn `size` times as big.
        let strip_v = parts.strip_v.as_ref().and_then(|(p, len, th)| load(p).map(|t| (t, len * size, th * size)));
        let mut joints = [None; 16];
        for (m, p, s) in &parts.joints {
            joints[*m as usize] = load(p).map(|t| (t, s * size));
        }
        // Joint pieces made to fit their strips, as the drawing asked for them.
        let px = parts.px_per_square;
        let size_bits = size.to_bits();
        let wanted: Vec<crate::render::BakeKey> = crate::render::WANTED.lock().map(|w| w.iter().filter(|k| k.0 == id && k.1 == size_bits).copied().collect()).unwrap_or_default();
        for key in wanted {
            let (_, _, m, ph, pv) = key;
            let have: Vec<u8> = parts.joints.iter().map(|j| j.0).collect();
            let Some((i, turns)) = bm_core::fence::pick_joint(&have, m) else {
                crate::render::WANTED.lock().map(|mut w| w.remove(&key)).ok();
                continue;
            };
            let (_, joint, piece) = parts.joints[i].clone();
            let bake = bm_core::fence::Bake {
                joint,
                turns,
                arms: m,
                strip: parts.strip_path.clone(),
                strip_v: parts.strip_v.as_ref().map(|v| v.0.clone()),
                phase: (ph, pv),
                from: bm_core::fence::cut_start(parts.solid_half) * px,
                reach: bm_core::fence::arm_reach(parts.solid_half, piece / 2.0, size, px) * px,
            };
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (&parts.strip_path, key).hash(&mut h);
            let tid = 0x8000_0000 | (h.finish() as u32 & 0x7fff_ffff);
            let made = env.terrain_tex.get_made(tid, || Box::new(move || bm_core::fence::bake(&bake))).map(|t| t.tex.id());
            let failed = env.terrain_tex.failed(tid);
            if made.is_some() || failed {
                crate::render::WANTED.lock().map(|mut w| w.remove(&key)).ok();
            }
            if let Some(t) = made {
                crate::render::BAKED.lock().map(|mut b| b.insert(key, t)).ok();
            }
        }
        // Still in the texture cache (it unloads what goes unused): forget those it dropped.
        let baked_gen = crate::render::BAKED
            .lock()
            .map(|mut b| {
                b.retain(|k, _| {
                    if k.0 != id || k.1 != size_bits {
                        return true;
                    }
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    (&parts.strip_path, *k).hash(&mut h);
                    let tid = 0x8000_0000 | (h.finish() as u32 & 0x7fff_ffff);
                    env.terrain_tex.touch(tid)
                });
                b.keys().filter(|k| k.0 == id && k.1 == size_bits).count() as u32
            })
            .unwrap_or(0);
        let strip_px = ((parts.strip.0 * px).round() as u32, parts.strip_v.as_ref().map_or(parts.strip.0, |v| v.1).mul_add(px, 0.0).round() as u32);
        let posts_of = |v: &[(f32, f32)]| {
            let mut out = [(0.0, 0.0); 4];
            for (o, p) in out.iter_mut().zip(v) {
                *o = (p.0 * size, p.1 * size);
            }
            out
        };
        Some(FenceLook {
            strip: (parts.strip.0 * size, parts.strip.1 * size),
            strip_v,
            joints,
            solid_half: parts.solid_half * size,
            size,
            id,
            baked_gen,
            strip_px,
            px,
            posts: posts_of(&parts.posts),
            // No strip of its own top to bottom: the turned one, posts and all.
            posts_v: posts_of(if parts.strip_v.is_some() { &parts.posts_v } else { &parts.posts }),
        })
    }

    pub fn resolve(&mut self, map: &Map, env: &Env) {
        let key = (env.assets.len(), map.terrain_palette.len(), map.icon_palette.len());
        if key == self.resolved_key {
            return;
        }
        self.resolved_key = key;
        self.terrain_turns = map.terrain_palette.iter().map(|r| r.turn).collect();
        self.resolved_terrain = map.terrain_palette.iter().map(|r| env.index.find(AssetKind::Terrain, r)).collect();
        self.resolved_icons = map.icon_palette.iter().map(|r| env.index.find(AssetKind::Icon, r)).collect();
    }

    pub fn icon_asset(&self, i: u16) -> Option<u32> {
        self.resolved_icons.get(i as usize).copied().flatten()
    }

    fn look(&self, t: u16, env: &mut Env, screen_px_per_square: f32) -> Look {
        let id = self.resolved_terrain.get(t as usize).copied().flatten();
        let attrs = id.and_then(|id| match &env.assets[id as usize].attrs {
            Attrs::Terrain(a) => Some(a.clone()),
            _ => None,
        });
        let attrs = attrs.unwrap_or_default();
        // Sharpest copy that the current zoom can show (screen pixels per pixel of the original).
        let tex = id.and_then(|id| {
            let t = env.terrain_tex.get(id, || asset_path(env.roots, &env.assets[id as usize]))?;
            let per_square = t.original[0] as f32 / repeat(t.original, attrs.px_per_square).0;
            Some((t.for_scale(screen_px_per_square / per_square.max(1.0)), t.original))
        });
        let missing = id.is_none_or(|id| env.terrain_tex.failed(id));
        let (rw, rh) = tex.map_or((1.0, 1.0), |(_, o)| repeat(o, attrs.px_per_square));
        Look {
            tex: tex.map(|(t, _)| t),
            repeat: (rw, rh),
            placeholder: if missing { MISSING } else { LOADING },
            straightness: attrs.straightness,
            fuzziness: attrs.fuzziness,
            spacing: attrs.spacing,
            // Every terrain is a floor; solid wall squares are marked on the map.
            wall: false,
            casts_no_shadow: attrs.casts_no_shadow,
            black_border: attrs.black_border,
            turn: self.terrain_turns.get(t as usize).copied().unwrap_or_default(),
            turn_on_vertical_walls: attrs.turn_on_vertical_walls,
            rank: t,
            custom: false,
            shift: Vec2::ZERO,
            fence: id.and_then(|id| self.fence_look(id, env, screen_px_per_square, tex.is_some())),
            rules: self.rules_of(&attrs, env),
        }
    }

    /// A terrain's border rules, with the other terrains as their places in the map's list.
    fn rules_of(&self, attrs: &bm_core::assets::TerrainAttrs, env: &Env) -> [(u16, f32, f32, f32); crate::render::MAX_RULES] {
        let mut out = [crate::render::NO_RULE; crate::render::MAX_RULES];
        if attrs.rules.is_empty() {
            return out;
        }
        // The settings key of every terrain in the map's list.
        let keys: Vec<Option<String>> = self
            .resolved_terrain
            .iter()
            .map(|id| id.and_then(|id| env.assets.get(id as usize)).map(|a| settings_key(env.roots, a)))
            .collect();
        let mut n = 0;
        for r in &attrs.rules {
            let others: Vec<&String> = match r.other.strip_prefix("mix:") {
                Some(name) => env.mixes.get(name).map(|v| v.iter().collect()).unwrap_or_default(),
                None => vec![&r.other],
            };
            for (t, k) in keys.iter().enumerate() {
                if n < out.len() && k.as_ref().is_some_and(|k| others.contains(&k)) && !out[..n].iter().any(|o| o.0 == t as u16) {
                    out[n] = (t as u16, r.straightness, r.spacing, r.fuzziness);
                    n += 1;
                }
            }
        }
        out
    }

    /// Was this terrain a wall (its squares solid) in maps from before solid squares were marked?
    pub fn terrain_is_old_wall(&self, t: u16, env: &Env) -> bool {
        self.resolved_terrain
            .get(t as usize)
            .copied()
            .flatten()
            .is_some_and(|id| matches!(&env.assets[id as usize].attrs, Attrs::Terrain(a) if a.wall))
    }

    /// Squares of the plane inside `clip` (screen), as x0, x1, y0, y1.
    pub fn visible_squares(plane: &Plane, clip: Rect, origin: Pos2, z: f32) -> (u32, u32, u32, u32) {
        let x0 = (((clip.min.x - origin.x) / z).floor().max(0.0) as u32).min(plane.width);
        let x1 = (((clip.max.x - origin.x) / z).ceil().max(0.0) as u32).min(plane.width);
        let y0 = (((clip.min.y - origin.y) / z).floor().max(0.0) as u32).min(plane.height);
        let y1 = (((clip.max.y - origin.y) / z).ceil().max(0.0) as u32).min(plane.height);
        (x0, x1, y0, y1)
    }

    /// Floors, borders and shadows of the visible part. Returns what `draw_rest` needs.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_floors(&mut self, painter: &egui::Painter, clip: Rect, map: &Map, pi: usize, env: &mut Env, origin: Pos2, z: f32) -> (Frame, (u32, u32, u32, u32)) {
        self.resolve(map, env);
        // Patches with their own look: draw a copy of the level in which they have their own
        // terrain numbers.
        // Solid wall squares too: they get their terrain's look, standing high. (Maps from before
        // solid squares were marked: squares of terrains that were walls, until converted.)
        let old_walls: Vec<bool> = if map.version < 2 {
            (0..map.terrain_palette.len()).map(|t| self.terrain_is_old_wall(t as u16, env)).collect()
        } else {
            Vec::new()
        };
        let src = &map.planes[pi];
        let solid_at = |i: usize| src.solid.get(i).copied().unwrap_or(false) || old_walls.get(src.floor[i] as usize).copied().unwrap_or(false);
        let any_solid = src.solid.iter().any(|&s| s) || old_walls.iter().any(|&w| w);
        if src.patches.iter().any(|p| p.own) || any_solid {
            let key = patch_key(map, pi) ^ {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                old_walls.hash(&mut h);
                h.finish()
            };
            if self.patch_cache.as_ref().is_none_or(|c| c.key != key) {
                let labels = src.patch_labels();
                let mut plane = Plane { icons: Vec::new(), ..src.clone() };
                let mut extra: Vec<(u16, Option<usize>)> = Vec::new();
                let mut number: Vec<Option<u16>> = vec![None; src.patches.len()];
                let mut solid_number: Vec<Option<u16>> = vec![None; map.terrain_palette.len()];
                for (i, l) in labels.iter().enumerate() {
                    let t = src.floor[i];
                    if t != NONE && solid_at(i) {
                        if let Some(slot) = solid_number.get_mut(t as usize) {
                            plane.floor[i] = *slot.get_or_insert_with(|| {
                                extra.push((t, None));
                                (map.terrain_palette.len() + extra.len() - 1) as u16
                            });
                        }
                        continue;
                    }
                    let Some(k) = l.map(|k| k as usize) else { continue };
                    if !src.patches[k].own {
                        continue;
                    }
                    let n = *number[k].get_or_insert_with(|| {
                        extra.push((src.patches[k].t, Some(k)));
                        (map.terrain_palette.len() + extra.len() - 1) as u16
                    });
                    plane.floor[i] = n;
                }
                self.patch_cache = Some(PatchCache { key, plane, extra });
            }
        } else {
            self.patch_cache = None;
        }
        let plane = self.patch_cache.as_ref().map_or(&map.planes[pi], |c| &c.plane);
        let (x0, x1, y0, y1) = Self::visible_squares(plane, clip, origin, z);
        let world_clip = Rect::from_min_max(pos2(x0 as f32, y0 as f32), pos2(x1 as f32, y1 as f32));
        let range = MapRenderer::block_range(plane, world_clip);
        let n_extra = self.patch_cache.as_ref().map_or(0, |c| c.extra.len());
        let mut looks: Vec<Option<Look>> = vec![None; map.terrain_palette.len() + n_extra];
        let px = z * painter.ctx().pixels_per_point();
        for t in MapRenderer::visible_terrains(plane, range) {
            let look = match t as usize {
                i if i < map.terrain_palette.len() => Some(self.look(t, env, px)),
                i => self.patch_cache.as_ref().and_then(|c| c.extra.get(i - map.terrain_palette.len())).map(|&(base, k)| {
                    let Some(k) = k else {
                        return Look { wall: true, rank: t, ..self.look(base, env, px) };
                    };
                    let p = &map.planes[pi].patches[k];
                    Look {
                        straightness: p.straightness.clamp(1.0, 4.0),
                        fuzziness: p.fuzziness.clamp(1.0, 4.0),
                        spacing: p.spacing.clamp(0.3, 4.0),
                        black_border: p.black_border,
                        casts_no_shadow: p.casts_no_shadow,
                        custom: true,
                        ..self.look(base, env, px)
                    }
                }),
            };
            if let Some(slot) = looks.get_mut(t as usize) {
                *slot = look;
            }
        }
        let plane = self.patch_cache.as_ref().map_or(&map.planes[pi], |c| &c.plane);
        let frame = self.renderer.prepare(painter.ctx(), pi, plane, &looks, range, Detail::for_zoom(z), origin, z);
        self.renderer.draw_floors(painter, &frame);
        (frame, (x0, x1, y0, y1))
    }

    /// Icons below walls, walls, then the other icons.
    #[allow(clippy::too_many_arguments)]
    /// Icons that lie under the grid (drawn right after the floors).
    pub fn draw_icons_under_grid(&self, painter: &egui::Painter, map: &Map, pi: usize, env: &mut Env, origin: Pos2, z: f32, range: (u32, u32, u32, u32)) {
        if map.planes[pi].icons.iter().any(|ic| ic.under_grid) {
            self.draw_icons(painter, map, pi, env, origin, z, range, true);
        }
    }

    /// Icons (except those under the grid), with the walls between those under and over walls.
    pub fn draw_rest(&self, painter: &egui::Painter, frame: &Frame, map: &Map, pi: usize, env: &mut Env, origin: Pos2, z: f32, range: (u32, u32, u32, u32)) {
        self.draw_icons(painter, map, pi, env, origin, z, range, false);
        self.renderer.draw_walls(painter, frame);
        self.draw_icons_over_walls(painter, map, pi, env, origin, z, range);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_icons_over_walls(&self, painter: &egui::Painter, map: &Map, pi: usize, env: &mut Env, origin: Pos2, z: f32, range: (u32, u32, u32, u32)) {
        self.icons_pass(painter, map, pi, env, origin, z, range, &|ic| ic.above_walls && !ic.under_grid);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_icons(&self, painter: &egui::Painter, map: &Map, pi: usize, env: &mut Env, origin: Pos2, z: f32, range: (u32, u32, u32, u32), under_grid: bool) {
        if under_grid {
            self.icons_pass(painter, map, pi, env, origin, z, range, &|ic| ic.under_grid);
        } else {
            self.icons_pass(painter, map, pi, env, origin, z, range, &|ic| !ic.above_walls && !ic.under_grid);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn icons_pass(&self, painter: &egui::Painter, map: &Map, pi: usize, env: &mut Env, origin: Pos2, z: f32, (x0, x1, y0, y1): (u32, u32, u32, u32), which: &dyn Fn(&IconInstance) -> bool) {
        let plane = &map.planes[pi];
        if !plane.icons.iter().any(which) {
            return;
        }
        // Cut off at the map's edge, if asked (the shadows too).
        let clipped;
        let painter = if self.clip_icons {
            let edge = Rect::from_min_max(origin, origin + vec2(plane.width as f32, plane.height as f32) * z);
            clipped = painter.with_clip_rect(painter.clip_rect().intersect(edge));
            &clipped
        } else {
            painter
        };
        let visible = |ic: &IconInstance| {
            let r = 4.0 * (ic.scale * ic.stretch_x.max(ic.stretch_y)).max(1.0) + 8.0;
            ic.x + r >= x0 as f32 && ic.x - r <= x1 as f32 && ic.y + r >= y0 as f32 && ic.y - r <= y1 as f32
        };
        let order = plane.draw_order();
        // Icons kept to the walls: the walls' rectangles on screen (edge walls and squares
        // painted with a wall terrain).
        let walls: Option<Vec<Rect>> = plane.icons.iter().any(|ic| ic.on_walls && which(ic) && visible(ic)).then(|| {
            let mut rects: Vec<Rect> = crate::render::wall_pieces(plane, x0, (x1 + 1).min(plane.width + 1), y0, (y1 + 1).min(plane.height + 1))
                .into_iter()
                .map(|(_, _, r)| r)
                .collect();
            let old = map.version < 2;
            for y in y0..y1 {
                for x in x0..x1 {
                    let t = plane.floor_at(x, y);
                    if t != NONE && (plane.solid_at(x, y) || (old && self.terrain_is_old_wall(t, env))) {
                        rects.push(Rect::from_min_size(pos2(x as f32, y as f32), vec2(1.0, 1.0)));
                    }
                }
            }
            rects.into_iter().map(|r| Rect::from_min_max(origin + r.min.to_vec2() * z, origin + r.max.to_vec2() * z)).collect()
        });
        let mut draw = |ic: &IconInstance| {
            let w = if ic.on_walls { Some(walls.as_deref().unwrap_or(&[])) } else { None };
            draw_icon_in(painter, env, self.icon_asset(ic.icon), ic, origin, z, 1.0, w);
        };
        for &i in order.iter().filter(|&&i| which(&plane.icons[i]) && visible(&plane.icons[i])) {
            draw(&plane.icons[i]);
        }
    }

    /// The map as lines: walls, borders between different floors or heights, icon outlines.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_outlines(&mut self, painter: &egui::Painter, clip: Rect, map: &Map, pi: usize, env: &mut Env, origin: Pos2, z: f32) {
        self.resolve(map, env);
        let plane = &map.planes[pi];
        let (x0, x1, y0, y1) = Self::visible_squares(plane, clip, origin, z);
        let pt = |x: u32, y: u32| origin + vec2(x as f32, y as f32) * z;
        let border = Stroke::new(1.2, Color32::from_rgb(255, 235, 160));
        let wall = Stroke::new(3.0, Color32::from_rgb(90, 220, 255));
        let key = |x: u32, y: u32| (plane.floor_at(x, y), plane.elevation_at(x, y));
        for y in y0..y1 {
            for x in x0..x1 {
                if x + 1 < plane.width && key(x, y) != key(x + 1, y) {
                    painter.line_segment([pt(x + 1, y), pt(x + 1, y + 1)], border);
                }
                if y + 1 < plane.height && key(x, y) != key(x, y + 1) {
                    painter.line_segment([pt(x, y + 1), pt(x + 1, y + 1)], border);
                }
            }
        }
        for y in y0..y1 {
            for x in x0..=x1.min(plane.width) {
                if plane.wall(Edge::V { x, y }) != NONE {
                    painter.line_segment([pt(x, y), pt(x, y + 1)], wall);
                }
            }
        }
        for y in y0..=y1.min(plane.height) {
            for x in x0..x1 {
                if plane.wall(Edge::H { x, y }) != NONE {
                    painter.line_segment([pt(x, y), pt(x + 1, y)], wall);
                }
            }
        }
        let icon_line = Stroke::new(1.5, Color32::from_rgb(255, 140, 200));
        for ic in &plane.icons {
            if ic.x < x0 as f32 - 4.0 || ic.x > x1 as f32 + 4.0 || ic.y < y0 as f32 - 4.0 || ic.y > y1 as f32 + 4.0 {
                continue;
            }
            let a = self.icon_asset(ic.icon);
            if let Some(id) = a {
                tex_info(env.icon_tex, env.assets, env.roots, id);
            }
            let (w, h) = icon_size(env.icon_tex, env.assets, a);
            let pts = icon_corners(ic, w, h, origin, z, 1.0).to_vec();
            painter.add(Shape::closed_line(pts, icon_line));
            painter.circle_filled(origin + vec2(ic.x, ic.y) * z, 2.0, icon_line.color);
        }
    }
}

/// The size of the drawn part of an icon (its see-through margins left out), in squares across
/// and along its picture, and where that part lies in the picture (shares: left, top, right,
/// bottom). Until the picture is loaded, the whole picture.
fn measured(env: &Env, asset: Option<u32>, ic: &IconInstance) -> ((f32, f32), [f32; 4]) {
    let (w, h) = icon_size(env.icon_tex, env.assets, asset);
    let b = asset.and_then(|a| env.icon_tex.mask(a)).map_or([0.0, 0.0, 1.0, 1.0], |m| m.bounds);
    ((w * ic.scale * ic.stretch_x * (b[2] - b[0]), h * ic.scale * ic.stretch_y * (b[3] - b[1])), b)
}

/// A length in the map's units (`unit`: what one square measures, and the unit's name).
pub fn length_text(squares: f32, unit: &(f32, String)) -> String {
    let v = squares * unit.0;
    let digits = if v >= 100.0 { 0 } else if v >= 10.0 { 1 } else { 2 };
    format!("{v:.digits$} {}", unit.1)
}

/// Outlines the drawn part of an icon on the map, with its width and height written along it.
#[allow(clippy::too_many_arguments)]
fn draw_measure(painter: &egui::Painter, ic: &IconInstance, size: (f32, f32), b: [f32; 4], origin: Pos2, zoom: f32, unit: &(f32, String)) {
    let (w, h) = (size.0 * ic.scale * ic.stretch_x, size.1 * ic.scale * ic.stretch_y);
    // The part's edges in the icon's own frame (squares from its middle), mirrored as drawn.
    let (mut l, mut r) = ((b[0] - 0.5) * w, (b[2] - 0.5) * w);
    let (mut t, mut bt) = ((b[1] - 0.5) * h, (b[3] - 0.5) * h);
    if ic.mirror_x {
        (l, r) = (-r, -l);
    }
    if ic.mirror_y {
        (t, bt) = (-bt, -t);
    }
    let (s, c) = ic.angle.to_radians().sin_cos();
    let at = |lx: f32, ly: f32| origin + (vec2(ic.x, ic.y) + vec2(lx * c - ly * s, lx * s + ly * c)) * zoom;
    let gold = Color32::from_rgb(255, 200, 60);
    let pts = vec![at(l, t), at(r, t), at(r, bt), at(l, bt)];
    painter.add(Shape::closed_line(pts.clone(), Stroke::new(1.5, gold)));
    // Each size written along its own side, just outside the outline, upright: the longer one
    // as "long", the shorter as "wide" (as one says of a coffin or a table, however it lies).
    let font = egui::FontId::proportional(13.0);
    let label = |a: Pos2, b: Pos2, inward: Pos2, text: String| {
        let g = painter.layout_no_wrap(text, font.clone(), Color32::WHITE);
        let mut dir = (b - a).normalized();
        if dir.x < -1e-3 || (dir.x.abs() <= 1e-3 && dir.y > 0.0) {
            dir = -dir;
        }
        let normal = vec2(-dir.y, dir.x);
        let mid = a + (b - a) * 0.5;
        let out = if (inward - mid).dot(normal) > 0.0 { -normal } else { normal };
        let centre = mid + out * (g.size().y * 0.5 + 6.0);
        let (hw, hh) = (g.size().x * 0.5 + 4.0, g.size().y * 0.5 + 2.0);
        let corner = |sx: f32, sy: f32| centre + dir * (sx * hw) + normal * (sy * hh);
        painter.add(Shape::convex_polygon(vec![corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)], Color32::from_black_alpha(190), Stroke::NONE));
        let angle = dir.y.atan2(dir.x);
        let start = centre - dir * (g.size().x * 0.5) - normal * (g.size().y * 0.5);
        painter.add(egui::epaint::TextShape::new(start, g, Color32::WHITE).with_angle(angle));
    };
    let (across, along) = (r - l, bt - t);
    let centre = at((l + r) / 2.0, (t + bt) / 2.0);
    let (long, wide) = if across >= along { ("long", "wide") } else { ("wide", "long") };
    label(at(l, t), at(r, t), centre, format!("{} {long}", length_text(across, unit)));
    label(at(l, t), at(l, bt), centre, format!("{} {wide}", length_text(along, unit)));
}

fn icon_corners(ic: &IconInstance, w: f32, h: f32, origin: Pos2, zoom: f32, grow: f32) -> [Pos2; 4] {
    let (hw, hh) = (w * ic.scale * ic.stretch_x * grow / 2.0, h * ic.scale * ic.stretch_y * grow / 2.0);
    let (s, c) = ic.angle.to_radians().sin_cos();
    let centre = origin + vec2(ic.x, ic.y) * zoom;
    [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)].map(|(lx, ly)| centre + vec2(lx * c - ly * s, lx * s + ly * c) * zoom)
}

/// Clips the polygon (points with their texture coordinates) to `r` (Sutherland–Hodgman).
/// The box the % key opens: where it is on screen, what is typed, and whether it is for the
/// selected icon (else for icons put down next).
struct ChanceBox {
    at: Pos2,
    text: String,
    for_selected: bool,
    fresh: bool,
}

/// A chance one step of 5 up (`dir` > 0) or down, to the next multiple of 5.
pub fn step_chance(c: u8, dir: i32) -> u8 {
    let c = c as i32;
    let n = if dir > 0 { (c / 5 + 1) * 5 } else { ((c + 4) / 5 - 1) * 5 };
    n.clamp(0, 100) as u8
}

/// A small, faded "50%" just below and right of the cursor.
fn chance_label(painter: &egui::Painter, cursor: Pos2, chance: u8) {
    let font = egui::FontId::proportional(11.0);
    let galley = painter.layout_no_wrap(format!("{chance}%"), font, Color32::from_white_alpha(215));
    let at = cursor + vec2(14.0, 12.0);
    let r = Rect::from_min_size(at, galley.size()).expand2(vec2(3.0, 1.0));
    painter.rect_filled(r, 3.0, Color32::from_black_alpha(120));
    painter.galley(at, galley, Color32::WHITE);
}

fn clip_poly(poly: &[(Pos2, Pos2)], r: Rect) -> Vec<(Pos2, Pos2)> {
    let mut out: Vec<(Pos2, Pos2)> = poly.to_vec();
    // Each side of the rectangle: (inside test value of a point; positive = inside).
    let sides: [&dyn Fn(Pos2) -> f32; 4] = [&|p| p.x - r.min.x, &|p| r.max.x - p.x, &|p| p.y - r.min.y, &|p| r.max.y - p.y];
    for side in sides {
        if out.is_empty() {
            break;
        }
        let input = std::mem::take(&mut out);
        for k in 0..input.len() {
            let (a, b) = (input[k], input[(k + 1) % input.len()]);
            let (da, db) = (side(a.0), side(b.0));
            if da >= 0.0 {
                out.push(a);
            }
            if (da >= 0.0) != (db >= 0.0) {
                let t = da / (da - db);
                out.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
            }
        }
    }
    out
}

/// Draws an icon. `walls` (screen rectangles) limits it to the walls (see `IconInstance::on_walls`).
#[allow(clippy::too_many_arguments)]
fn draw_icon_in(painter: &egui::Painter, env: &mut Env, asset: Option<u32>, ic: &IconInstance, origin: Pos2, zoom: f32, alpha: f32, walls: Option<&[Rect]>) {
    let (w, h) = icon_size(env.icon_tex, env.assets, asset);
    let loaded = asset.and_then(|id| env.icon_tex.get(id, || asset_path(env.roots, &env.assets[id as usize])).map(|t| (t.tex.id(), t.shadow.as_ref().map(|s| s.id()))));
    let Some((tex, shadow_tex)) = loaded else {
        // Not loaded yet (or missing): an outline as placeholder.
        let col = if asset.is_none_or(|id| env.icon_tex.failed(id)) { MISSING } else { Color32::from_gray(120) };
        let pts = icon_corners(ic, w, h, origin, zoom, 1.0).to_vec();
        painter.add(Shape::closed_line(pts, Stroke::new(1.0, col)));
        return;
    };
    let (u0, u1) = if ic.mirror_x { (1.0, 0.0) } else { (0.0, 1.0) };
    let (v0, v1) = if ic.mirror_y { (1.0, 0.0) } else { (0.0, 1.0) };
    let uvs = [pos2(u0, v0), pos2(u1, v0), pos2(u1, v1), pos2(u0, v1)];
    let alpha = alpha * ic.opacity.clamp(0.0, 1.0);
    // One copy of the picture (or its shadow), moved by `off`, clipped to the walls if asked.
    let corners = icon_corners(ic, w, h, origin, zoom, 1.0);
    let mesh_for = |color: Color32, off: Vec2, m: &mut Mesh| {
        let poly: [(Pos2, Pos2); 4] = [0, 1, 2, 3].map(|k| (corners[k] + off, uvs[k]));
        let mut add = |pts: &[(Pos2, Pos2)]| {
            if pts.len() < 3 {
                return;
            }
            let start = m.vertices.len() as u32;
            for &(p, uv) in pts {
                m.vertices.push(Vertex { pos: p, uv, color });
            }
            for k in 1..pts.len() as u32 - 1 {
                m.indices.extend_from_slice(&[start, start + k, start + k + 1]);
            }
        };
        match walls {
            None => add(&poly),
            Some(rects) => {
                let bb = Rect::from_points(&poly.iter().map(|p| p.0).collect::<Vec<_>>());
                for r in rects.iter().filter(|r| r.intersects(bb)) {
                    add(&clip_poly(&poly, *r));
                }
            }
        }
    };
    if ic.glow && alpha > 0.02 {
        // Shadow in two parts, each built from copies of the icon's solid silhouette: a tight,
        // dark contact shadow that hugs its outline (so it sits on the ground instead of
        // floating over it), and a wider, soft shadow falling down and to the right.
        let st = shadow_tex.unwrap_or(tex);
        let mut m = Mesh::with_texture(st);
        let fade = if alpha < 1.0 { alpha * alpha } else { 1.0 };
        let mut ring = |count: usize, centre: Vec2, radius: f32, a: f32| {
            for k in 0..count {
                let ang = k as f32 * std::f32::consts::TAU / count as f32 + 0.3;
                let off = (centre + vec2(ang.cos(), ang.sin()) * radius) * zoom;
                mesh_for(Color32::from_black_alpha((a * fade).round() as u8), off, &mut m);
            }
        };
        ring(8, vec2(0.03, 0.055), 0.07, 9.0);
        ring(8, vec2(0.02, 0.035), 0.04, 13.0);
        ring(6, vec2(0.006, 0.012), 0.014, 24.0);
        painter.add(Shape::mesh(m));
    }
    let mut m = Mesh::with_texture(tex);
    mesh_for(Color32::from_white_alpha((alpha * 255.0).round() as u8), Vec2::ZERO, &mut m);
    painter.add(Shape::mesh(m));
}

fn draw_icon(painter: &egui::Painter, env: &mut Env, asset: Option<u32>, ic: &IconInstance, origin: Pos2, zoom: f32, alpha: f32) {
    draw_icon_in(painter, env, asset, ic, origin, zoom, alpha, None);
}

#[cfg(test)]
mod mix_tests {
    use super::*;

    #[test]
    fn a_random_mix_spreads_its_terrains_over_the_squares_filled() {
        let mut c = Canvas { mix: vec![3, 4, 5], ..Default::default() };
        let mut p = bm_core::map::Plane::new("t", 12, 12, 0);
        let before = p.floor.clone();
        for y in 0..12 {
            for x in 0..12 {
                p.set_floor(x, y, 3);
            }
        }
        c.scatter(&mut p, &before, 3);
        let count = |t: u16| p.floor.iter().filter(|&&f| f == t).count();
        for t in [3, 4, 5] {
            assert!(count(t) > 25, "{t}: {}", count(t));
        }
        // The same square gets the same pick within a stroke, a new one in the next.
        assert_eq!(c.mixed(2, 5, 3), c.mixed(2, 5, 3));
        let first: Vec<u16> = (0..20).map(|x| c.mixed(x, 0, 3)).collect();
        c.mix_seed = c.mix_seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
        assert_ne!(first, (0..20).map(|x| c.mixed(x, 0, 3)).collect::<Vec<_>>());
        // Without a mix, just the terrain.
        c.mix.clear();
        assert_eq!(c.mixed(1, 1, 7), 7);
    }
}

#[cfg(test)]
mod repeat_tests {
    use super::repeat;

    #[test]
    fn pixels_per_square_typed_in_are_used_as_they_are() {
        // A 1024 px picture: 512 -> 2 squares, 600 -> 1.71 squares (not snapped to 2).
        assert_eq!(repeat([1024, 1024], 512), (2.0, 2.0));
        assert!((repeat([1024, 1024], 600).0 - 1024.0 / 600.0).abs() < 1e-4);
        // A picture a few pixels off a round size still covers whole squares.
        assert_eq!(repeat([1000, 1000], 64), (16.0, 16.0));
        assert_eq!(repeat([250, 250], 512), (0.5, 0.5));
    }
}

/// The key a library file's settings are kept under (its library folder and path in it).
pub fn settings_key(roots: &[LibraryRoot], a: &Asset) -> String {
    format!("{}|{}", roots[a.root].path.display(), a.rel_path)
}

/// Icon sizes have practically no limits: down to where an icon is gone, up to far past any map.
/// (Not zero: an icon at size zero could never be grown back.)
pub const MIN_ICON_SCALE: f32 = 0.0001;
pub const MAX_ICON_SCALE: f32 = 100_000.0;

/// An icon size, with as many digits as a small one needs.
fn size_text(s: f32) -> String {
    match s {
        s if s >= 1.0 => format!("{s:.2}"),
        s if s >= 0.01 => format!("{s:.3}"),
        s => format!("{s:.5}"),
    }
}
