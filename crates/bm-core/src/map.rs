//! The map: squares with floor textures, an elevation layer, thin walls on square
//! edges, and placed icons. A map can hold several planes (e.g. separate floors of a
//! building).
//!
//! Coordinates are in squares. Square (x, y) covers [x, x+1] × [y, y+1].

use serde::{Deserialize, Serialize};

/// No terrain / no wall.
pub const NONE: u16 = u16::MAX;
pub const MIN_ELEVATION: i8 = -5;
pub const MAX_ELEVATION: i8 = 5;

/// Reference to an asset file, stored relative to the library so maps survive moving
/// folders. Resolved by `path` first (folder/file inside `terrain` or `icons`), then by
/// file name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AssetRef {
    pub path: String,
    /// Floorplan Generator's fingerprint of the file's bytes (imported maps), used to find
    /// the picture again after it was renamed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<u32>,
    /// How a terrain picture is laid down (see `Turn`). The same file turned another way is
    /// another palette entry.
    #[serde(default, skip_serializing_if = "Turn::is_none")]
    pub turn: Turn,
}

/// Orientation of a terrain picture on the map: quarter turns clockwise (0-3), then
/// mirrored left-right.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Turn(pub u8);

impl Turn {
    const MIRROR: u8 = 4;

    pub fn is_none(&self) -> bool {
        self.0 & 7 == 0
    }
    pub fn quarters(self) -> u8 {
        self.0 & 3
    }
    pub fn mirrored(self) -> bool {
        self.0 & Self::MIRROR != 0
    }
    fn make(quarters: u8, mirrored: bool) -> Self {
        Turn((quarters & 3) | if mirrored { Self::MIRROR } else { 0 })
    }
    /// Turned a quarter further clockwise (as seen on the map).
    pub fn turned(self) -> Self {
        // A mirrored picture turns the other way underneath the mirror.
        Self::make(if self.mirrored() { self.quarters() + 3 } else { self.quarters() + 1 }, self.mirrored())
    }
    /// Mirrored left-right (as seen on the map).
    pub fn mirror(self) -> Self {
        Self::make(self.quarters(), !self.mirrored())
    }
    /// Flipped top-bottom (as seen on the map): a mirror plus a half turn.
    pub fn flip(self) -> Self {
        Self::make(self.quarters() + 2, !self.mirrored())
    }
    /// Short description for the user, e.g. "turned 90° · mirrored".
    pub fn describe(self) -> String {
        let t = self;
        let mut parts = Vec::new();
        if t.quarters() != 0 {
            parts.push(format!("turned {}°", t.quarters() as u32 * 90));
        }
        if t.mirrored() {
            parts.push("mirrored".to_string());
        }
        if parts.is_empty() {
            "as is".to_string()
        } else {
            parts.join(" · ")
        }
    }
}

impl AssetRef {
    pub fn file_stem(&self) -> &str {
        let file = self.path.rsplit('/').next().unwrap_or(&self.path);
        file.rsplit_once('.').map_or(file, |(s, _)| s)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IconInstance {
    /// Index into `Map::icon_palette`.
    pub icon: u16,
    /// Centre position, in squares.
    pub x: f32,
    pub y: f32,
    /// Degrees, clockwise.
    pub angle: f32,
    /// 1.0 = the image's natural size at 64 pixels per square.
    pub scale: f32,
    #[serde(default)]
    pub mirror_x: bool,
    #[serde(default)]
    pub mirror_y: bool,
    /// Drawn above walls (true) or below them (false).
    #[serde(default = "yes")]
    pub above_walls: bool,
    /// Soft dark glow around the icon.
    #[serde(default = "yes")]
    pub glow: bool,
    /// -1 = under all other icons, 0 = normal, 1 = over all other icons
    /// (within its group: below or above walls).
    #[serde(default)]
    pub layer: i8,
    /// Chance, in percent, that the icon appears when its room is used by the generator
    /// (rooms of schemes only; always 100 on ordinary maps).
    #[serde(default = "hundred", skip_serializing_if = "is_hundred")]
    pub chance: u8,
    /// Stable number of the icon within its map, given when another icon links to it (0 = none).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub id: u32,
    /// Scheme rooms: the icon may only appear if another icon appears (or does not).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<IconLink>,
}

/// A condition on another icon of the same room (see `IconInstance::link`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IconLink {
    /// `id` of the other icon.
    pub to: u32,
    /// true: only if the other icon appears; false: only if it does not.
    pub when_present: bool,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

fn hundred() -> u8 {
    100
}

fn is_hundred(v: &u8) -> bool {
    *v == 100
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plane {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Floor terrain per square (index into `Map::terrain_palette`), row by row.
    pub floor: Vec<u16>,
    /// Elevation per square, −5..=5.
    pub elevation: Vec<i8>,
    /// Wall on the west edge of each square; `(width + 1) * height` entries
    /// (the extra column is the east edge of the last square).
    pub walls_v: Vec<u16>,
    /// Wall on the north edge of each square; `width * (height + 1)` entries.
    pub walls_h: Vec<u16>,
    pub icons: Vec<IconInstance>,
}

/// Which edge of a square.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// Vertical edge at x, between squares (x-1, y) and (x, y). x in 0..=width.
    V { x: u32, y: u32 },
    /// Horizontal edge at y, between squares (x, y-1) and (x, y). y in 0..=height.
    H { x: u32, y: u32 },
}

impl Plane {
    /// The icon's stable number, giving it one if it has none yet.
    pub fn icon_id(&mut self, i: usize) -> u32 {
        if self.icons[i].id == 0 {
            self.icons[i].id = self.icons.iter().map(|ic| ic.id).max().unwrap_or(0) + 1;
        }
        self.icons[i].id
    }

    pub fn new(name: &str, width: u32, height: u32, floor: u16) -> Self {
        let n = (width * height) as usize;
        Self {
            name: name.to_string(),
            width,
            height,
            floor: vec![floor; n],
            elevation: vec![0; n],
            walls_v: vec![NONE; ((width + 1) * height) as usize],
            walls_h: vec![NONE; (width * (height + 1)) as usize],
            icons: Vec::new(),
        }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && (x as u32) < self.width && (y as u32) < self.height
    }

    fn idx(&self, x: u32, y: u32) -> usize {
        (y * self.width + x) as usize
    }

    pub fn floor_at(&self, x: u32, y: u32) -> u16 {
        self.floor[self.idx(x, y)]
    }

    pub fn elevation_at(&self, x: u32, y: u32) -> i8 {
        self.elevation[self.idx(x, y)]
    }

    pub fn set_floor(&mut self, x: i32, y: i32, t: u16) -> bool {
        if !self.contains(x, y) {
            return false;
        }
        let i = self.idx(x as u32, y as u32);
        let changed = self.floor[i] != t;
        self.floor[i] = t;
        changed
    }

    /// Adds `delta` to the elevation, clamped to −5..=5.
    pub fn raise(&mut self, x: i32, y: i32, delta: i8) -> bool {
        if !self.contains(x, y) {
            return false;
        }
        let i = self.idx(x as u32, y as u32);
        let new = (self.elevation[i] + delta).clamp(MIN_ELEVATION, MAX_ELEVATION);
        let changed = new != self.elevation[i];
        self.elevation[i] = new;
        changed
    }

    pub fn set_elevation(&mut self, x: i32, y: i32, level: i8) -> bool {
        if !self.contains(x, y) {
            return false;
        }
        let i = self.idx(x as u32, y as u32);
        let level = level.clamp(MIN_ELEVATION, MAX_ELEVATION);
        let changed = level != self.elevation[i];
        self.elevation[i] = level;
        changed
    }

    pub fn wall(&self, e: Edge) -> u16 {
        match e {
            Edge::V { x, y } if x <= self.width && y < self.height => self.walls_v[(y * (self.width + 1) + x) as usize],
            Edge::H { x, y } if x < self.width && y <= self.height => self.walls_h[(y * self.width + x) as usize],
            _ => NONE,
        }
    }

    pub fn set_wall(&mut self, e: Edge, t: u16) -> bool {
        let slot = match e {
            Edge::V { x, y } if x <= self.width && y < self.height => &mut self.walls_v[(y * (self.width + 1) + x) as usize],
            Edge::H { x, y } if x < self.width && y <= self.height => &mut self.walls_h[(y * self.width + x) as usize],
            _ => return false,
        };
        let changed = *slot != t;
        *slot = t;
        changed
    }

    /// The edge closest to a point (in squares), if within `max_dist` squares of it.
    pub fn nearest_edge(&self, px: f32, py: f32, max_dist: f32) -> Option<Edge> {
        let (fx, fy) = (px.round(), py.round());
        let dv = (px - fx).abs();
        let dh = (py - fy).abs();
        let e = if dv < dh {
            Edge::V { x: fx.max(0.0) as u32, y: py.floor().max(0.0) as u32 }
        } else {
            Edge::H { x: px.floor().max(0.0) as u32, y: fy.max(0.0) as u32 }
        };
        let ok = match e {
            Edge::V { x, y } => x <= self.width && y < self.height,
            Edge::H { x, y } => x < self.width && y <= self.height,
        };
        (ok && dv.min(dh) <= max_dist).then_some(e)
    }

    /// Fills the connected area of squares with the same floor *and* elevation as (x, y).
    /// Walls on edges stop the fill. Returns the number of squares changed.
    pub fn bucket_fill(&mut self, x: i32, y: i32, t: u16) -> usize {
        self.bucket_fill_at(x, y, t, None)
    }

    /// Like `bucket_fill`, and also sets the filled squares to `new_level` when given.
    pub fn bucket_fill_at(&mut self, x: i32, y: i32, t: u16, new_level: Option<i8>) -> usize {
        if !self.contains(x, y) {
            return 0;
        }
        let start = self.idx(x as u32, y as u32);
        let (target, level) = (self.floor[start], self.elevation[start]);
        let new_level = new_level.map(|l| l.clamp(MIN_ELEVATION, MAX_ELEVATION));
        if target == t && new_level.is_none_or(|l| l == level) {
            return 0;
        }
        let mut seen = vec![false; self.floor.len()];
        let mut stack = vec![(x as u32, y as u32)];
        let mut n = 0;
        while let Some((cx, cy)) = stack.pop() {
            let i = self.idx(cx, cy);
            if seen[i] || self.floor[i] != target || self.elevation[i] != level {
                continue;
            }
            seen[i] = true;
            self.floor[i] = t;
            if let Some(l) = new_level {
                self.elevation[i] = l;
            }
            n += 1;
            if cx > 0 && self.wall(Edge::V { x: cx, y: cy }) == NONE {
                stack.push((cx - 1, cy));
            }
            if cx + 1 < self.width && self.wall(Edge::V { x: cx + 1, y: cy }) == NONE {
                stack.push((cx + 1, cy));
            }
            if cy > 0 && self.wall(Edge::H { x: cx, y: cy }) == NONE {
                stack.push((cx, cy - 1));
            }
            if cy + 1 < self.height && self.wall(Edge::H { x: cx, y: cy + 1 }) == NONE {
                stack.push((cx, cy + 1));
            }
        }
        n
    }

    /// Index of the topmost icon whose footprint contains the point, if any.
    /// `size_of` gives an icon's size in squares at scale 1.
    /// Icon indices in drawing order: below walls first, then above; within each, the
    /// "under all icons" ones first and the "over all icons" ones last.
    pub fn draw_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.icons.len()).collect();
        order.sort_by_key(|&i| (self.icons[i].above_walls, self.icons[i].layer));
        order
    }

    /// The topmost icon at a point, if any.
    pub fn icon_at(&self, px: f32, py: f32, size_of: impl Fn(u16) -> (f32, f32)) -> Option<usize> {
        self.draw_order().into_iter().rev().find_map(|i| {
            let ic = &self.icons[i];
            let (w, h) = size_of(ic.icon);
            let (w, h) = (w * ic.scale, h * ic.scale);
            // Rotate the point into the icon's frame.
            let (s, c) = (-ic.angle).to_radians().sin_cos();
            let (dx, dy) = (px - ic.x, py - ic.y);
            let (lx, ly) = (dx * c - dy * s, dx * s + dy * c);
            (lx.abs() <= w / 2.0 && ly.abs() <= h / 2.0).then_some(i)
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Map {
    /// File format version, for future upgrades.
    pub version: u32,
    pub terrain_palette: Vec<AssetRef>,
    pub icon_palette: Vec<AssetRef>,
    pub planes: Vec<Plane>,
    /// Other maps or pictures shown beside, under or over this one while editing (never part of
    /// the map itself, never exported).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<Reference>,
}

/// Another map (.bmap / .illf) or a picture shown with the map as a guide: beside it, to
/// continue its edges, or over it, to copy it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reference {
    /// Full path of the file.
    pub path: String,
    /// Where its top-left corner is, in squares of this map (may be negative or fractional).
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default = "yes")]
    pub visible: bool,
    /// 0..=1.
    #[serde(default = "one")]
    pub opacity: f32,
    /// Drawn over this map (to copy it) instead of under it.
    #[serde(default)]
    pub over: bool,
    /// Drawn as outlines (walls, floor borders, icon outlines) instead of as a picture.
    #[serde(default)]
    pub outlines: bool,
    /// Level of the other map to show.
    #[serde(default)]
    pub plane: usize,
    /// Pictures: how many of its pixels make one square.
    #[serde(default = "sixty_four")]
    pub px_per_square: f32,
}

fn one() -> f32 {
    1.0
}

fn sixty_four() -> f32 {
    64.0
}

impl Reference {
    pub fn new(path: String) -> Self {
        Self { path, x: 0.0, y: 0.0, visible: true, opacity: 1.0, over: false, outlines: false, plane: 0, px_per_square: 64.0 }
    }

    /// File name without folders.
    pub fn name(&self) -> &str {
        self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path)
    }
}

pub const FORMAT_VERSION: u32 = 1;

impl Map {
    pub fn new(width: u32, height: u32, base: Option<AssetRef>) -> Self {
        let mut m = Map { version: FORMAT_VERSION, terrain_palette: Vec::new(), icon_palette: Vec::new(), planes: Vec::new(), references: Vec::new() };
        let floor = base.map_or(NONE, |r| m.terrain_index(r));
        m.planes.push(Plane::new("Ground", width, height, floor));
        m
    }

    /// Palette index for a terrain, adding it if new.
    pub fn terrain_index(&mut self, r: AssetRef) -> u16 {
        index_of(&mut self.terrain_palette, r)
    }

    pub fn icon_index(&mut self, r: AssetRef) -> u16 {
        index_of(&mut self.icon_palette, r)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("map serialises")
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let m: Map = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if m.version > FORMAT_VERSION {
            return Err(format!("This map was made with a newer version (format {}).", m.version));
        }
        for p in &m.planes {
            let n = (p.width * p.height) as usize;
            if p.floor.len() != n
                || p.elevation.len() != n
                || p.walls_v.len() != ((p.width + 1) * p.height) as usize
                || p.walls_h.len() != (p.width * (p.height + 1)) as usize
            {
                return Err(format!("Plane '{}' is damaged (wrong size).", p.name));
            }
        }
        Ok(m)
    }
}

fn index_of(palette: &mut Vec<AssetRef>, r: AssetRef) -> u16 {
    if let Some(i) = palette.iter().position(|p| *p == r) {
        return i as u16;
    }
    palette.push(r);
    (palette.len() - 1) as u16
}

/// Undo/redo by keeping copies of the plane before each action. Planes are small
/// (a 100 × 100 map is about 60 KB), so this is simple and reliable.
#[derive(Default)]
pub struct History {
    undo: Vec<(usize, Plane)>,
    redo: Vec<(usize, Plane)>,
    pub limit: usize,
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self { undo: Vec::new(), redo: Vec::new(), limit }
    }

    /// Call before changing a plane.
    pub fn record(&mut self, plane_index: usize, before: &Plane) {
        self.undo.push((plane_index, before.clone()));
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Drops the last record if the action turned out to change nothing.
    pub fn discard_if_unchanged(&mut self, map: &Map) {
        if let Some((i, p)) = self.undo.last() {
            if map.planes.get(*i) == Some(p) {
                self.undo.pop();
            }
        }
    }

    pub fn undo(&mut self, map: &mut Map) -> bool {
        swap(&mut self.undo, &mut self.redo, map)
    }

    pub fn redo(&mut self, map: &mut Map) -> bool {
        swap(&mut self.redo, &mut self.undo, map)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

fn swap(from: &mut Vec<(usize, Plane)>, to: &mut Vec<(usize, Plane)>, map: &mut Map) -> bool {
    let Some((i, plane)) = from.pop() else { return false };
    let Some(slot) = map.planes.get_mut(i) else { return false };
    to.push((i, std::mem::replace(slot, plane)));
    true
}

#[cfg(test)]
mod tests {
    #[test]
    fn turns() {
        let id = Turn::default();
        // Four quarter turns, two mirrors or two flips get back to the start.
        assert_eq!(id.turned().turned().turned().turned(), id);
        assert_eq!(id.turned().mirror().mirror(), id.turned());
        assert_eq!(id.turned().flip().flip(), id.turned());
        // Mirror then flip is a half turn.
        assert_eq!(id.mirror().flip(), id.turned().turned());
        // All 8 orientations are reachable and distinct.
        let mut all = std::collections::HashSet::new();
        let mut t = id;
        for _ in 0..4 {
            all.insert(t);
            all.insert(t.mirror());
            t = t.turned();
        }
        assert_eq!(all.len(), 8);
        assert!(id.is_none() && !id.mirror().is_none());
    }

    use super::*;

    fn r(p: &str) -> AssetRef {
        AssetRef { path: p.into(), content: None, turn: Default::default() }
    }

    #[test]
    fn paint_fill_and_walls() {
        let mut m = Map::new(6, 4, Some(r("Floors/Dirt.png")));
        let stone = m.terrain_index(r("Floors/Stone.png"));
        let wall = m.terrain_index(r("Walls/Brick__w.png"));
        assert_eq!(m.terrain_index(r("Floors/Stone.png")), stone);
        let p = &mut m.planes[0];
        // A wall line at x = 3 splits the map in two; the fill must stop there.
        for y in 0..4 {
            p.set_wall(Edge::V { x: 3, y }, wall);
        }
        assert_eq!(p.bucket_fill(0, 0, stone), 12);
        assert_eq!(p.floor_at(2, 3), stone);
        assert_eq!(p.floor_at(3, 0), 0);
        // Elevation is separate from the floor and also bounds the fill.
        assert!(p.raise(4, 0, 5));
        assert_eq!(p.elevation_at(4, 0), MAX_ELEVATION);
        assert_eq!(p.bucket_fill(5, 0, stone), 11);
        assert_eq!(p.floor_at(4, 0), 0);
        assert_eq!(p.nearest_edge(3.05, 1.5, 0.2), Some(Edge::V { x: 3, y: 1 }));
        assert_eq!(p.nearest_edge(1.5, 4.0, 0.2), Some(Edge::H { x: 1, y: 4 }));
        assert_eq!(p.nearest_edge(1.5, 1.5, 0.2), None);
    }

    #[test]
    fn undo_redo_and_save() {
        let mut m = Map::new(3, 3, None);
        let t = m.terrain_index(r("a.png"));
        let mut h = History::new(10);
        h.record(0, &m.planes[0]);
        m.planes[0].set_floor(1, 1, t);
        let after = m.clone();
        assert!(h.undo(&mut m));
        assert_eq!(m.planes[0].floor_at(1, 1), NONE);
        assert!(h.redo(&mut m));
        assert_eq!(m, after);
        h.record(0, &m.planes[0]);
        h.discard_if_unchanged(&m);
        assert!(h.can_undo());
        let back = Map::from_json(&m.to_json()).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn icon_hit_test_respects_rotation() {
        let mut p = Plane::new("p", 10, 10, NONE);
        p.icons.push(IconInstance {
            icon: 0, x: 5.0, y: 5.0, angle: 90.0, scale: 1.0,
            mirror_x: false, mirror_y: false, above_walls: true, glow: true, layer: 0, chance: 100, id: 0, link: None,
        });
        // A 4 × 1 icon rotated 90 degrees is 1 wide and 4 tall.
        let size = |_| (4.0, 1.0);
        assert_eq!(p.icon_at(5.0, 6.5, size), Some(0));
        assert_eq!(p.icon_at(6.5, 5.0, size), None);
    }
}
