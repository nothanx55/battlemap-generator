//! Putting a scheme room straight onto the map: the room follows the mouse as a see-through
//! preview (like placing a building in a strategy game); X turns it, M mirrors it, a click puts
//! it down. Each icon appears by its chance, as when generating, so every copy can differ.

use crate::canvas::{Env, MapLayer};
use bm_core::map::{Map, NONE};
use bm_core::scheme::{stamp, transform_map, Rng};
use eframe::egui::{self, vec2, Color32, Pos2, Rect, Stroke};

/// Which icons already on the map are removed where a room is put down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClearIcons {
    /// None: the room's things are added to what is there.
    Keep,
    /// Those standing on the room's floor squares.
    #[default]
    Floor,
    /// Every one inside the room's whole rectangle (its outline), floor or not.
    Area,
}

pub struct Placing {
    pub name: String,
    /// The room as it is in the scheme (first level only).
    room: Map,
    /// Quarter turns clockwise, applied after `mirror`.
    quarter: u32,
    mirror: bool,
    /// The room as it will be put down.
    shown: Map,
    layer: MapLayer,
    /// Top-left square under the cursor, while over the map.
    pub at: Option<(i32, i32)>,
    pub placed: usize,
    rolls: u64,
    /// Icons on the map removed where the room goes (trees, rocks...).
    pub clear: ClearIcons,
}

impl Placing {
    pub fn new(name: String, mut room: Map) -> Self {
        room.planes.truncate(1);
        room.references.clear();
        let shown = transform_map(&room, 0, false);
        Self { name, room, quarter: 0, mirror: false, shown, layer: MapLayer::default(), at: None, placed: 0, rolls: 0, clear: ClearIcons::default() }
    }

    fn update(&mut self) {
        self.shown = transform_map(&self.room, self.quarter, self.mirror);
        self.layer.invalidate();
    }

    /// A quarter turn clockwise (or back).
    pub fn turn(&mut self, back: bool) {
        self.quarter = (self.quarter + if back { 3 } else { 1 }) % 4;
        self.update();
    }

    /// Mirror what is shown left-right.
    pub fn mirror(&mut self) {
        self.mirror = !self.mirror;
        self.quarter = (4 - self.quarter) % 4;
        self.update();
    }

    /// Flip what is shown top-bottom.
    pub fn flip(&mut self) {
        self.mirror = !self.mirror;
        self.quarter = (6 - self.quarter) % 4;
        self.update();
    }

    pub fn size(&self) -> (u32, u32) {
        let p = &self.shown.planes[0];
        (p.width, p.height)
    }

    pub fn describe(&self) -> String {
        let mut s = match self.quarter {
            0 => String::new(),
            1 => "turned right".into(),
            2 => "turned around".into(),
            _ => "turned left".into(),
        };
        if self.mirror {
            s = if s.is_empty() { "mirrored".into() } else { format!("mirrored, {s}") };
        }
        if s.is_empty() { "as drawn".into() } else { s }
    }

    /// The room's top-left square when its middle is at `p` (squares).
    pub fn corner_for(&self, p: Pos2) -> (i32, i32) {
        let (w, h) = self.size();
        ((p.x - w as f32 / 2.0).round() as i32, (p.y - h as f32 / 2.0).round() as i32)
    }

    /// Puts the room down on level `pi` with its top-left square at `at`, rolling the icons' chances.
    pub fn put(&mut self, map: &mut Map, pi: usize, at: (i32, i32)) {
        self.rolls += 1;
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        let mut rng = Rng::new(t ^ self.rolls.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let p = &self.shown.planes[0];
        let (x0, y0) = (at.0 as f32, at.1 as f32);
        let (x1, y1) = (x0 + p.width as f32, y0 + p.height as f32);
        let covered = |x: f32, y: f32| match self.clear {
            ClearIcons::Keep => false,
            // The rectangle including its outline, so icons sitting on its border go too.
            ClearIcons::Area => x >= x0 && y >= y0 && x <= x1 && y <= y1,
            ClearIcons::Floor => {
                let (rx, ry) = ((x.floor() as i64) - at.0 as i64, (y.floor() as i64) - at.1 as i64);
                rx >= 0 && ry >= 0 && rx < p.width as i64 && ry < p.height as i64 && p.floor_at(rx as u32, ry as u32) != NONE
            }
        };
        map.planes[pi].icons.retain(|ic| !covered(ic.x, ic.y));
        stamp(map, pi, &self.shown, at.0, at.1, &mut rng);
        self.placed += 1;
    }

    /// The see-through preview at the cursor.
    pub fn draw(&mut self, painter: &egui::Painter, clip: Rect, env: &mut Env, origin: Pos2, z: f32) {
        let Some((x, y)) = self.at else { return };
        let o = origin + vec2(x as f32, y as f32) * z;
        let mut p = painter.clone();
        p.set_opacity(0.6);
        let (frame, range) = self.layer.draw_floors(&p, clip, &self.shown, 0, env, o, z);
        self.layer.draw_icons_under_grid(&p, &self.shown, 0, env, o, z, range);
        self.layer.draw_rest(&p, &frame, &self.shown, 0, env, o, z, range);
        let (w, h) = self.size();
        let area = Rect::from_min_size(o, vec2(w as f32, h as f32) * z);
        painter.rect_stroke(area, 0.0, Stroke::new(2.0, Color32::from_rgb(120, 230, 140)), egui::StrokeKind::Middle);
        painter.text(
            area.left_top() + vec2(0.0, -4.0),
            egui::Align2::LEFT_BOTTOM,
            format!("{}  ({w} x {h}, {})", self.name, self.describe()),
            egui::FontId::proportional(13.0),
            Color32::from_rgb(170, 245, 180),
        );
    }

    /// Buttons for the info panel. Returns false when placing should stop.
    pub fn options(&mut self, ui: &mut egui::Ui) -> bool {
        let mut keep = true;
        ui.label(egui::RichText::new(format!("Putting down: {}", self.name)).strong());
        ui.horizontal(|ui| {
            if ui.small_button("Turn").on_hover_text("A quarter turn clockwise (X; Shift+X turns back)").clicked() {
                self.turn(false);
            }
            if ui.small_button("Mirror").on_hover_text("Mirror left-right (M)").clicked() {
                self.mirror();
            }
            if ui.small_button("Flip").on_hover_text("Flip top-bottom (Shift+M)").clicked() {
                self.flip();
            }
            if ui.small_button("Stop").on_hover_text("Esc or right click").clicked() {
                keep = false;
            }
        });
        ui.label(egui::RichText::new(self.describe()).weak());
        ui.label("Clear icons already on the map:");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.clear, ClearIcons::Keep, "None")
                .on_hover_text("Icons already on the map stay; the room's own are added");
            ui.selectable_value(&mut self.clear, ClearIcons::Floor, "Under its floor")
                .on_hover_text("Trees, rocks and other icons standing on the room's floor squares are removed first");
            ui.selectable_value(&mut self.clear, ClearIcons::Area, "Whole room area")
                .on_hover_text("Every icon inside the room's green outline (or on it) is removed first, floor or not");
        });
        ui.label(
            egui::RichText::new(
                "Click to put the room down; each icon appears by its chance, so every copy can come out \
                 different. Keep clicking for more copies. Esc or right click: stop.",
            )
            .small()
            .weak(),
        );
        if self.placed > 0 {
            ui.label(egui::RichText::new(format!("Put down {} so far (Ctrl+Z undoes one).", self.placed)).small());
        }
        keep
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bm_core::map::{AssetRef, IconInstance};

    fn icon(x: f32, y: f32) -> IconInstance {
        IconInstance {
            icon: 0, x, y, angle: 0.0, scale: 1.0, mirror_x: false, mirror_y: false, above_walls: true, glow: false,
            layer: 0, chance: 100, id: 0, link: None, opacity: 1.0, on_walls: false, under_grid: false, stretch_x: 1.0, stretch_y: 1.0,
        }
    }

    #[test]
    fn clearing_icons_under_a_room() {
        let floor = AssetRef { path: "a.png".into(), content: None, turn: Default::default() };
        // A 3 x 3 room with floor only in its middle square.
        let mut room = Map::new(3, 3, None);
        let t = room.terrain_index(floor.clone());
        room.planes[0].set_floor(1, 1, t);
        let mut base = Map::new(10, 10, Some(floor));
        base.icon_index(AssetRef { path: "tree.png".into(), content: None, turn: Default::default() });
        // Room goes at (2, 2): on its floor, inside its outline, on its border, outside.
        base.planes[0].icons = vec![icon(3.5, 3.5), icon(2.5, 2.5), icon(5.0, 3.0), icon(7.5, 7.5)];
        let left = |clear| {
            let mut m = base.clone();
            let mut pl = Placing::new("r".into(), room.clone());
            pl.clear = clear;
            pl.put(&mut m, 0, (2, 2));
            m.planes[0].icons.len()
        };
        assert_eq!(left(ClearIcons::Keep), 4);
        assert_eq!(left(ClearIcons::Floor), 3);
        assert_eq!(left(ClearIcons::Area), 1);
    }
}
