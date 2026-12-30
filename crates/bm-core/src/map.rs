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

    /// The name to look the file up by when its folder moved: the file name, and for a fence
    /// (whose files all have the same names) its folder's name too.
    pub fn lookup_name(&self) -> String {
        let stem = self.file_stem();
        if crate::fence::is_strip(stem) {
            let mut parts = self.path.rsplit('/');
            parts.next();
            if let Some(folder) = parts.next() {
                return format!("{folder}/{stem}");
            }
        }
        stem.to_string()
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
    /// How see-through the icon is drawn: 1 = as the picture is, 0.2 = faint (its shadow fades too).
    #[serde(default = "full", skip_serializing_if = "is_one")]
    pub opacity: f32,
    /// Shown only where it overlaps walls (cracks, stains, damage on a wall), never on the
    /// floor around them.
    #[serde(default, skip_serializing_if = "is_false")]
    pub on_walls: bool,
    /// Drawn under the grid lines (and under walls), like a part of the floor: rugs, stains,
    /// markings on the ground.
    #[serde(default, skip_serializing_if = "is_false")]
    pub under_grid: bool,
    /// Stretched (or narrowed) across and along the picture, on top of `scale`: 1 = as drawn.
    #[serde(default = "full", skip_serializing_if = "is_one")]
    pub stretch_x: f32,
    #[serde(default = "full", skip_serializing_if = "is_one")]
    pub stretch_y: f32,
}

fn full() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

fn is_false(v: &bool) -> bool {
    !*v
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
    /// Height of each wall, like `elevation` for floors, laid out as `walls_v` / `walls_h`.
    /// Empty = all walls at height 0.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wall_heights_v: Vec<i8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wall_heights_h: Vec<i8>,
    /// Edges where the ground slopes from one height to the other instead of dropping (no
    /// cliff edge), laid out as `walls_v` / `walls_h`. Empty = none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slopes_v: Vec<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slopes_h: Vec<bool>,
    /// Wall sections that give way at their joints: where they meet other walls, they stop
    /// at the other wall's edge and let it run through. Laid out as `walls_v` / `walls_h`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gives_way_v: Vec<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gives_way_h: Vec<bool>,
    /// Wall sections that hold a window.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<WallWindow>,
    /// Patches of terrain with a name and / or their own look (see `PatchLook`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<PatchLook>,
    /// Squares that are solid wall blocks of their terrain (standing high, casting shadows),
    /// one per square, or empty when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub solid: Vec<bool>,
    /// Height patches whose edges have their own roughness (see `CliffLook`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cliffs: Vec<CliffLook>,
}

/// The edges of one height patch (all squares at the same height joined to square x, y): how
/// rough and how finely torn they are, whatever the terrain on them. Where two height patches
/// meet, the higher one's setting decides.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CliffLook {
    pub x: u32,
    pub y: u32,
    /// 1 (wobbly) ..= 4 (straight), as a terrain's edges.
    pub straightness: f32,
    #[serde(default = "one")]
    pub spacing: f32,
}

/// One patch of terrain (all squares of the same terrain joined to square x, y) with a name
/// and, if `own` is set, its own edge and blend settings instead of the whole map's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatchLook {
    pub x: u32,
    pub y: u32,
    /// The terrain the patch is made of; the patch is gone once square x, y is painted over.
    pub t: u16,
    #[serde(default)]
    pub name: String,
    /// Use the settings below (otherwise the terrain's whole-map look).
    #[serde(default)]
    pub own: bool,
    pub straightness: f32,
    pub fuzziness: f32,
    #[serde(default = "one")]
    pub spacing: f32,
    #[serde(default)]
    pub black_border: bool,
    #[serde(default)]
    pub casts_no_shadow: bool,
}

/// Where along its wall section a window sits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowAlign {
    /// Left end (top end on vertical walls).
    Start,
    #[default]
    Middle,
    /// Right end (bottom end on vertical walls).
    End,
}

/// A window in the wall on one edge: the wall looks cut down there, like a sill.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WallWindow {
    /// The edge (see `Edge`): vertical or horizontal, at x, y.
    pub vertical: bool,
    pub x: u32,
    pub y: u32,
    pub align: WindowAlign,
    /// Share of the wall section the window takes (its length), 0.2..=1.
    pub size: f32,
    /// Share of the wall's thickness the window takes (1 = from side to side), 0.2..=1.
    #[serde(default = "one")]
    pub width: f32,
    /// The wall's picture starts anew in the window (its bricks do not run on into the sill).
    #[serde(default = "yes")]
    pub fresh_pattern: bool,
}

impl WallWindow {
    pub fn edge(&self) -> Edge {
        if self.vertical { Edge::V { x: self.x, y: self.y } } else { Edge::H { x: self.x, y: self.y } }
    }

    pub fn on(e: Edge, align: WindowAlign, size: f32) -> Self {
        match e {
            Edge::V { x, y } => Self { vertical: true, x, y, align, size, width: 1.0, fresh_pattern: true },
            Edge::H { x, y } => Self { vertical: false, x, y, align, size, width: 1.0, fresh_pattern: true },
        }
    }

    /// The part of the section (0..1 along it, from its left / top end) the window takes.
    pub fn span(&self) -> (f32, f32) {
        let s = self.size.clamp(0.2, 1.0);
        match self.align {
            WindowAlign::Start => (0.0, s),
            WindowAlign::Middle => (0.5 - s / 2.0, 0.5 + s / 2.0),
            WindowAlign::End => (1.0 - s, 1.0),
        }
    }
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
            wall_heights_v: Vec::new(),
            wall_heights_h: Vec::new(),
            windows: Vec::new(),
            slopes_v: Vec::new(),
            slopes_h: Vec::new(),
            gives_way_v: Vec::new(),
            gives_way_h: Vec::new(),
            patches: Vec::new(),
            solid: Vec::new(),
            cliffs: Vec::new(),
        }
    }

    /// The height patch of square (x, y): all squares at its height joined to it.
    pub fn height_squares(&self, x: u32, y: u32) -> Vec<(u32, u32)> {
        if x >= self.width || y >= self.height {
            return Vec::new();
        }
        let e = self.elevation_at(x, y);
        let mut seen = vec![false; self.elevation.len()];
        let mut stack = vec![(x, y)];
        let mut out = Vec::new();
        while let Some((cx, cy)) = stack.pop() {
            let i = self.idx(cx, cy);
            if seen[i] || self.elevation[i] != e {
                continue;
            }
            seen[i] = true;
            out.push((cx, cy));
            if cx > 0 {
                stack.push((cx - 1, cy));
            }
            if cx + 1 < self.width {
                stack.push((cx + 1, cy));
            }
            if cy > 0 {
                stack.push((cx, cy - 1));
            }
            if cy + 1 < self.height {
                stack.push((cx, cy + 1));
            }
        }
        out
    }

    /// The record (index in `cliffs`) of the height patch of square (x, y), if it has one.
    pub fn cliff_at(&self, x: u32, y: u32) -> Option<usize> {
        if self.cliffs.is_empty() {
            return None;
        }
        let sq = self.height_squares(x, y);
        self.cliffs.iter().rposition(|c| sq.contains(&(c.x, c.y)))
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

    /// Paints a floor (a solid wall block there becomes floor).
    pub fn set_floor(&mut self, x: i32, y: i32, t: u16) -> bool {
        if !self.contains(x, y) {
            return false;
        }
        let i = self.idx(x as u32, y as u32);
        let changed = self.floor[i] != t || self.solid.get(i).copied().unwrap_or(false);
        self.floor[i] = t;
        if let Some(s) = self.solid.get_mut(i) {
            *s = false;
        }
        changed
    }

    /// Is the square a solid wall block?
    pub fn solid_at(&self, x: u32, y: u32) -> bool {
        self.solid.get(self.idx(x, y)).copied().unwrap_or(false)
    }

    /// Makes the square a solid wall block (or floor again). Returns whether anything changed.
    pub fn set_solid(&mut self, x: i32, y: i32, on: bool) -> bool {
        if !self.contains(x, y) {
            return false;
        }
        let i = self.idx(x as u32, y as u32);
        if self.solid.get(i).copied().unwrap_or(false) == on {
            return false;
        }
        if self.solid.len() != self.floor.len() {
            self.solid.resize(self.floor.len(), false);
        }
        self.solid[i] = on;
        true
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

    fn wall_slot(&self, e: Edge) -> Option<(bool, usize)> {
        match e {
            Edge::V { x, y } if x <= self.width && y < self.height => Some((true, (y * (self.width + 1) + x) as usize)),
            Edge::H { x, y } if x < self.width && y <= self.height => Some((false, (y * self.width + x) as usize)),
            _ => None,
        }
    }

    /// The squares of the patch at x, y: all squares of the same terrain joined to it (side by side).
    pub fn patch_squares(&self, x: u32, y: u32) -> Vec<(u32, u32)> {
        if x >= self.width || y >= self.height {
            return Vec::new();
        }
        let t = self.floor_at(x, y);
        let mut seen = vec![false; self.floor.len()];
        let mut stack = vec![(x, y)];
        let mut out = Vec::new();
        while let Some((cx, cy)) = stack.pop() {
            let i = self.idx(cx, cy);
            if seen[i] || self.floor[i] != t {
                continue;
            }
            seen[i] = true;
            out.push((cx, cy));
            if cx > 0 {
                stack.push((cx - 1, cy));
            }
            if cx + 1 < self.width {
                stack.push((cx + 1, cy));
            }
            if cy > 0 {
                stack.push((cx, cy - 1));
            }
            if cy + 1 < self.height {
                stack.push((cx, cy + 1));
            }
        }
        out
    }

    /// The floor squares (not solid) joined side by side to square x, y with the same terrain.
    pub fn floor_group(&self, x: u32, y: u32) -> Vec<(u32, u32)> {
        if x >= self.width || y >= self.height || self.solid_at(x, y) || self.floor_at(x, y) == NONE {
            return Vec::new();
        }
        let t = self.floor_at(x, y);
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let mut stack = vec![(x, y)];
        while let Some((cx, cy)) = stack.pop() {
            if cx >= self.width || cy >= self.height || self.solid_at(cx, cy) || self.floor_at(cx, cy) != t || !seen.insert((cx, cy)) {
                continue;
            }
            out.push((cx, cy));
            stack.extend([(cx.wrapping_sub(1), cy), (cx + 1, cy), (cx, cy.wrapping_sub(1)), (cx, cy + 1)]);
        }
        out
    }

    /// The solid wall squares joined (side by side) to square x, y with the same terrain.
    pub fn solid_group(&self, x: u32, y: u32) -> Vec<(u32, u32)> {
        if x >= self.width || y >= self.height || !self.solid_at(x, y) {
            return Vec::new();
        }
        let t = self.floor_at(x, y);
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let mut stack = vec![(x, y)];
        while let Some((cx, cy)) = stack.pop() {
            if cx >= self.width || cy >= self.height || !self.solid_at(cx, cy) || self.floor_at(cx, cy) != t || !seen.insert((cx, cy)) {
                continue;
            }
            out.push((cx, cy));
            stack.extend([(cx.wrapping_sub(1), cy), (cx + 1, cy), (cx, cy.wrapping_sub(1)), (cx, cy + 1)]);
        }
        out
    }

    /// Every square of terrain `t` on this level: solid ones, floor ones, or both (`None`).
    pub fn squares_of(&self, t: u16, solid: Option<bool>) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        for y in 0..self.height {
            for x in 0..self.width {
                if self.floor_at(x, y) == t && solid.is_none_or(|s| self.solid_at(x, y) == s) {
                    out.push((x, y));
                }
            }
        }
        out
    }

    /// Gives `squares` terrain `t`, keeping their heights and whether they are solid; named
    /// patches among them keep their name and look. Returns how many changed.
    pub fn replace_floor(&mut self, squares: &[(u32, u32)], t: u16) -> usize {
        let mut n = 0;
        for &(x, y) in squares {
            if x >= self.width || y >= self.height {
                continue;
            }
            let i = self.idx(x, y);
            if self.floor[i] != t {
                if let Some(p) = self.patches.iter_mut().find(|p| p.x == x && p.y == y && p.t == self.floor[i]) {
                    p.t = t;
                }
                self.floor[i] = t;
                n += 1;
            }
        }
        n
    }

    /// The two corner points of edge `e`.
    fn edge_ends(e: Edge) -> [(u32, u32); 2] {
        match e {
            Edge::V { x, y } => [(x, y), (x, y + 1)],
            Edge::H { x, y } => [(x, y), (x + 1, y)],
        }
    }

    /// The walls of the same terrain joined to the wall on edge `e` (end to end, round corners
    /// and at crossings).
    pub fn wall_group(&self, e: Edge) -> Vec<Edge> {
        let t = self.wall(e);
        if t == NONE {
            return Vec::new();
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        let mut stack = vec![e];
        let key = |e: Edge| match e {
            Edge::V { x, y } => (true, x, y),
            Edge::H { x, y } => (false, x, y),
        };
        while let Some(e) = stack.pop() {
            if self.wall(e) != t || !seen.insert(key(e)) {
                continue;
            }
            out.push(e);
            for (px, py) in Self::edge_ends(e) {
                // The four edges meeting at this corner.
                stack.push(Edge::H { x: px, y: py });
                if px > 0 {
                    stack.push(Edge::H { x: px - 1, y: py });
                }
                stack.push(Edge::V { x: px, y: py });
                if py > 0 {
                    stack.push(Edge::V { x: px, y: py - 1 });
                }
            }
        }
        out
    }

    /// Every wall of terrain `t` on this level.
    pub fn walls_of(&self, t: u16) -> Vec<Edge> {
        let mut out = Vec::new();
        for y in 0..self.height {
            for x in 0..=self.width {
                if self.wall(Edge::V { x, y }) == t {
                    out.push(Edge::V { x, y });
                }
            }
        }
        for y in 0..=self.height {
            for x in 0..self.width {
                if self.wall(Edge::H { x, y }) == t {
                    out.push(Edge::H { x, y });
                }
            }
        }
        out
    }

    /// Which patch record (index in `patches`) each square belongs to, if any. A record whose
    /// square has been painted over with another terrain counts for nothing.
    pub fn patch_labels(&self) -> Vec<Option<u16>> {
        let mut labels = vec![None; self.floor.len()];
        for (k, p) in self.patches.iter().enumerate() {
            if p.x >= self.width || p.y >= self.height || self.floor_at(p.x, p.y) != p.t || labels[self.idx(p.x, p.y)].is_some() {
                continue;
            }
            for (x, y) in self.patch_squares(p.x, p.y) {
                let i = self.idx(x, y);
                labels[i] = Some(k as u16);
            }
        }
        labels
    }

    /// The patch record covering square x, y, if any.
    pub fn patch_at(&self, x: u32, y: u32) -> Option<usize> {
        if x >= self.width || y >= self.height {
            return None;
        }
        self.patch_labels()[self.idx(x, y)].map(|k| k as usize)
    }

    /// Height of the wall on edge `e` (0 when there is none).
    pub fn wall_height(&self, e: Edge) -> i8 {
        match self.wall_slot(e) {
            Some((true, i)) => self.wall_heights_v.get(i).copied().unwrap_or(0),
            Some((false, i)) => self.wall_heights_h.get(i).copied().unwrap_or(0),
            None => 0,
        }
    }

    /// Sets the height of the wall on edge `e`. Returns whether anything changed.
    pub fn set_wall_height(&mut self, e: Edge, h: i8) -> bool {
        let h = h.clamp(MIN_ELEVATION, MAX_ELEVATION);
        let Some((v, i)) = self.wall_slot(e) else { return false };
        let (list, n) = if v { (&mut self.wall_heights_v, self.walls_v.len()) } else { (&mut self.wall_heights_h, self.walls_h.len()) };
        if list.get(i).copied().unwrap_or(0) == h {
            return false;
        }
        if list.len() != n {
            list.resize(n, 0);
        }
        list[i] = h;
        true
    }

    /// Does the ground slope across edge `e` (instead of a cliff edge)?
    pub fn slope(&self, e: Edge) -> bool {
        match self.wall_slot(e) {
            Some((true, i)) => self.slopes_v.get(i).copied().unwrap_or(false),
            Some((false, i)) => self.slopes_h.get(i).copied().unwrap_or(false),
            None => false,
        }
    }

    /// Makes the ground slope across edge `e` (or not). Returns whether anything changed.
    pub fn set_slope(&mut self, e: Edge, on: bool) -> bool {
        let Some((v, i)) = self.wall_slot(e) else { return false };
        let (list, n) = if v { (&mut self.slopes_v, self.walls_v.len()) } else { (&mut self.slopes_h, self.walls_h.len()) };
        if list.get(i).copied().unwrap_or(false) == on {
            return false;
        }
        if list.len() != n {
            list.resize(n, false);
        }
        list[i] = on;
        true
    }

    /// Does the wall on edge `e` give way to the walls it meets (see `gives_way_v`)?
    pub fn gives_way(&self, e: Edge) -> bool {
        match self.wall_slot(e) {
            Some((true, i)) => self.gives_way_v.get(i).copied().unwrap_or(false),
            Some((false, i)) => self.gives_way_h.get(i).copied().unwrap_or(false),
            None => false,
        }
    }

    /// Makes the wall on edge `e` give way at its joints (or not). Returns whether anything changed.
    pub fn set_gives_way(&mut self, e: Edge, on: bool) -> bool {
        let Some((v, i)) = self.wall_slot(e) else { return false };
        let (list, n) = if v { (&mut self.gives_way_v, self.walls_v.len()) } else { (&mut self.gives_way_h, self.walls_h.len()) };
        if list.get(i).copied().unwrap_or(false) == on {
            return false;
        }
        if list.len() != n {
            list.resize(n, false);
        }
        list[i] = on;
        true
    }

    /// The window in the wall on edge `e`, if any.
    pub fn window(&self, e: Edge) -> Option<&WallWindow> {
        self.windows.iter().find(|w| w.edge() == e)
    }

    /// Puts (or replaces, or with None removes) the window on edge `e`. Returns whether anything changed.
    pub fn set_window(&mut self, e: Edge, w: Option<WallWindow>) -> bool {
        let old = self.windows.iter().position(|o| o.edge() == e);
        match (old, w) {
            (Some(i), Some(w)) if self.windows[i] == w => false,
            (Some(i), Some(w)) => {
                self.windows[i] = w;
                true
            }
            (None, Some(w)) => {
                self.windows.push(w);
                true
            }
            (Some(i), None) => {
                self.windows.remove(i);
                true
            }
            (None, None) => false,
        }
    }

    pub fn set_wall(&mut self, e: Edge, t: u16) -> bool {
        if t == NONE {
            // The wall's height, window and joint setting go with it.
            self.set_wall_height(e, 0);
            self.set_window(e, None);
            self.set_gives_way(e, false);
        }
        let slot = match e {
            Edge::V { x, y } if x <= self.width && y < self.height => &mut self.walls_v[(y * (self.width + 1) + x) as usize],
            Edge::H { x, y } if x < self.width && y <= self.height => &mut self.walls_h[(y * self.width + x) as usize],
            _ => return false,
        };
        let changed = *slot != t;
        *slot = t;
        changed
    }

    /// A copy of the squares x0..x0+w, y0..y0+h: floors, heights, solid squares, the walls on
    /// and inside the rectangle (with their heights, slopes and windows), named patches, and the
    /// icons whose centre lies inside it. Links to icons left outside are dropped.
    pub fn crop(&self, x0: u32, y0: u32, w: u32, h: u32) -> Plane {
        let w = w.min(self.width.saturating_sub(x0));
        let h = h.min(self.height.saturating_sub(y0));
        self.reframe(x0 as i32, y0 as i32, w, h)
    }

    /// The level with a new size: w × h squares whose top-left square is square (x0, y0) of
    /// this one (which may lie outside it, to add squares on the left or top). What lies inside
    /// the new frame is kept as `crop` keeps it; new squares are empty.
    pub fn reframe(&self, x0: i32, y0: i32, w: u32, h: u32) -> Plane {
        let mut out = Plane::new(&self.name, w, h, NONE);
        let (ow, oh) = (self.width as i32, self.height as i32);
        // The square of this level at (x, y) of the new one, if there is one.
        let src = |x: u32, y: u32| -> Option<(u32, u32)> {
            let (sx, sy) = (x0 + x as i32, y0 + y as i32);
            (sx >= 0 && sy >= 0 && sx < ow && sy < oh).then_some((sx as u32, sy as u32))
        };
        for y in 0..h {
            for x in 0..w {
                let Some((sx, sy)) = src(x, y) else { continue };
                let (ix, iy) = (x as i32, y as i32);
                out.set_floor(ix, iy, self.floor_at(sx, sy));
                out.set_elevation(ix, iy, self.elevation_at(sx, sy));
                if self.solid_at(sx, sy) {
                    out.set_solid(ix, iy, true);
                }
            }
        }
        // An edge of this level at new position (x, y), if it is on it.
        let on = |x: i32, y: i32, vertical: bool| -> Option<Edge> {
            let (sx, sy) = (x0 + x, y0 + y);
            let ok = sx >= 0 && sy >= 0 && if vertical { sx <= ow && sy < oh } else { sx < ow && sy <= oh };
            ok.then(|| if vertical { Edge::V { x: sx as u32, y: sy as u32 } } else { Edge::H { x: sx as u32, y: sy as u32 } })
        };
        let mut edge = |from: Edge, to: Edge| {
            let t = self.wall(from);
            if t != NONE {
                out.set_wall(to, t);
                out.set_wall_height(to, self.wall_height(from));
                out.set_gives_way(to, self.gives_way(from));
                if let Some(win) = self.window(from) {
                    let (x, y) = match to {
                        Edge::V { x, y } | Edge::H { x, y } => (x, y),
                    };
                    out.set_window(to, Some(WallWindow { x, y, ..*win }));
                }
            }
            if self.slope(from) {
                out.set_slope(to, true);
            }
        };
        for y in 0..h {
            for x in 0..=w {
                if let Some(from) = on(x as i32, y as i32, true) {
                    edge(from, Edge::V { x, y });
                }
            }
        }
        for y in 0..=h {
            for x in 0..w {
                if let Some(from) = on(x as i32, y as i32, false) {
                    edge(from, Edge::H { x, y });
                }
            }
        }
        let (fx, fy) = (x0 as f32, y0 as f32);
        let inside = |x: f32, y: f32| x >= fx && y >= fy && x < fx + w as f32 && y < fy + h as f32;
        // A square of this level, moved into the new frame, if it lies in it.
        let moved = |x: u32, y: u32| -> Option<(u32, u32)> {
            let (nx, ny) = (x as i32 - x0, y as i32 - y0);
            (nx >= 0 && ny >= 0 && nx < w as i32 && ny < h as i32).then_some((nx as u32, ny as u32))
        };
        out.patches = self.patches.iter().filter_map(|p| moved(p.x, p.y).map(|(x, y)| PatchLook { x, y, ..p.clone() })).collect();
        out.cliffs = self.cliffs.iter().filter_map(|c| moved(c.x, c.y).map(|(x, y)| CliffLook { x, y, ..c.clone() })).collect();
        out.icons = self
            .icons
            .iter()
            .filter(|ic| inside(ic.x, ic.y))
            .map(|ic| IconInstance { x: ic.x - fx, y: ic.y - fy, ..ic.clone() })
            .collect();
        let kept: Vec<u32> = out.icons.iter().map(|ic| ic.id).filter(|&id| id != 0).collect();
        for ic in &mut out.icons {
            if ic.link.is_some_and(|l| !kept.contains(&l.to)) {
                ic.link = None;
            }
        }
        out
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
        let is_solid = |p: &Self, i: usize| p.solid.get(i).copied().unwrap_or(false);
        let target_solid = is_solid(self, start);
        let new_level = new_level.map(|l| l.clamp(MIN_ELEVATION, MAX_ELEVATION));
        if target == t && !target_solid && new_level.is_none_or(|l| l == level) {
            return 0;
        }
        let mut seen = vec![false; self.floor.len()];
        let mut stack = vec![(x as u32, y as u32)];
        let mut n = 0;
        while let Some((cx, cy)) = stack.pop() {
            let i = self.idx(cx, cy);
            if seen[i] || self.floor[i] != target || self.elevation[i] != level || is_solid(self, i) != target_solid {
                continue;
            }
            seen[i] = true;
            self.floor[i] = t;
            if let Some(s) = self.solid.get_mut(i) {
                *s = false;
            }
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
        self.icon_at_where(px, py, size_of, |_, _, _| true)
    }

    /// The topmost icon at a point for which `solid(icon type, u, v)` holds, where (u, v) is
    /// the point within its picture (0..1 left to right, top to bottom, as the file is): so
    /// see-through parts of a picture can be skipped, to reach the icon under them.
    pub fn icon_at_where(&self, px: f32, py: f32, size_of: impl Fn(u16) -> (f32, f32), solid: impl Fn(u16, f32, f32) -> bool) -> Option<usize> {
        self.draw_order().into_iter().rev().find_map(|i| {
            let ic = &self.icons[i];
            let (u, v) = icon_uv(ic, size_of(ic.icon), px, py)?;
            solid(ic.icon, u, v).then_some(i)
        })
    }
}

/// Where a point lies within an icon's picture (0..1 each way, as the file is), if on it.
/// `size` is the icon's size in squares at scale 1.
pub fn icon_uv(ic: &IconInstance, size: (f32, f32), px: f32, py: f32) -> Option<(f32, f32)> {
    let (w, h) = (size.0 * ic.scale * ic.stretch_x, size.1 * ic.scale * ic.stretch_y);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    // Rotate the point into the icon's frame.
    let (s, c) = (-ic.angle).to_radians().sin_cos();
    let (dx, dy) = (px - ic.x, py - ic.y);
    let (lx, ly) = (dx * c - dy * s, dx * s + dy * c);
    if lx.abs() > w / 2.0 || ly.abs() > h / 2.0 {
        return None;
    }
    let (mut u, mut v) = (lx / w + 0.5, ly / h + 0.5);
    if ic.mirror_x {
        u = 1.0 - u;
    }
    if ic.mirror_y {
        v = 1.0 - v;
    }
    Some((u, v))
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

/// 2: solid wall squares are marked on the map (before, a terrain made its squares walls).
pub const FORMAT_VERSION: u32 = 2;

impl Map {
    pub fn new(width: u32, height: u32, base: Option<AssetRef>) -> Self {
        let mut m = Map { version: FORMAT_VERSION, terrain_palette: Vec::new(), icon_palette: Vec::new(), planes: Vec::new(), references: Vec::new() };
        let floor = base.map_or(NONE, |r| m.terrain_index(r));
        m.planes.push(Plane::new("Ground", width, height, floor));
        m
    }

    /// Maps from before format 2 (and imports from Floorplan Generator): squares of terrains
    /// that were walls become solid wall squares, so every terrain is a plain floor from then on.
    pub fn upgrade_solid(&mut self, is_wall: impl Fn(&AssetRef) -> bool) {
        if self.version >= 2 {
            return;
        }
        let walls: Vec<bool> = self.terrain_palette.iter().map(&is_wall).collect();
        for p in &mut self.planes {
            for y in 0..p.height {
                for x in 0..p.width {
                    let t = p.floor_at(x, y);
                    if walls.get(t as usize).copied().unwrap_or(false) {
                        p.set_solid(x as i32, y as i32, true);
                    }
                }
            }
        }
        self.version = FORMAT_VERSION;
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

    /// Reads a map, repairing damage (see `Map::load`, which also says what was repaired).
    pub fn from_json(text: &str) -> Result<Self, String> {
        Map::load(text).map(|(m, _)| m)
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
    undo: Vec<Step>,
    redo: Vec<Step>,
    pub limit: usize,
}

/// One undo step: the planes it changed (usually one), or the whole map for changes beyond
/// planes (terrain and icon lists, adding or deleting levels).
enum Step {
    Planes(Vec<(usize, Plane)>),
    Whole(Box<Map>),
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self { undo: Vec::new(), redo: Vec::new(), limit }
    }

    /// Call before changing a plane.
    pub fn record(&mut self, plane_index: usize, before: &Plane) {
        self.record_planes(vec![(plane_index, before.clone())]);
    }

    /// Call before changing several planes at once: they undo together, in one step.
    pub fn record_planes(&mut self, before: Vec<(usize, Plane)>) {
        if before.is_empty() {
            return;
        }
        self.push(Step::Planes(before));
    }

    /// Call before a change to more than the planes (which images the map uses, its levels).
    pub fn record_map(&mut self, before: &Map) {
        self.push(Step::Whole(Box::new(before.clone())));
    }

    fn push(&mut self, step: Step) {
        self.undo.push(step);
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Drops the last record if the action turned out to change nothing.
    pub fn discard_if_unchanged(&mut self, map: &Map) {
        if self.undo.last().is_some_and(|s| s.matches(map)) {
            self.undo.pop();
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

impl Step {
    /// Would going back to this step change nothing?
    fn matches(&self, map: &Map) -> bool {
        match self {
            Step::Planes(ps) => ps.iter().all(|(i, p)| map.planes.get(*i) == Some(p)),
            Step::Whole(m) => {
                m.planes == map.planes && m.terrain_palette == map.terrain_palette && m.icon_palette == map.icon_palette && m.references == map.references
            }
        }
    }
}

/// Goes back (or forward) one step. Steps that would change nothing are skipped, so every
/// undo does something visible.
fn swap(from: &mut Vec<Step>, to: &mut Vec<Step>, map: &mut Map) -> bool {
    while let Some(step) = from.pop() {
        if step.matches(map) {
            continue;
        }
        match step {
            Step::Planes(ps) => {
                let mut back = Vec::with_capacity(ps.len());
                for (i, plane) in ps {
                    if let Some(slot) = map.planes.get_mut(i) {
                        back.push((i, std::mem::replace(slot, plane)));
                    }
                }
                if back.is_empty() {
                    continue;
                }
                to.push(Step::Planes(back));
            }
            Step::Whole(m) => {
                let back = std::mem::replace(map, *m);
                to.push(Step::Whole(Box::new(back)));
            }
        }
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn undo_skips_empty_steps_and_restores_whole_map_changes() {
        use super::*;
        let mut map = Map::new(4, 4, None);
        let mut h = History::new(10);
        // A real change, then a step that changed nothing.
        h.record(0, &map.planes[0]);
        map.planes[0].set_floor(1, 1, 3);
        h.record(0, &map.planes[0]);
        // A change to the levels: undone in one step.
        h.record_map(&map);
        map.planes.push(Plane::new("Up", 4, 4, 0));
        assert!(h.undo(&mut map));
        assert_eq!(map.planes.len(), 1);
        // The empty step is skipped: this undo takes back the floor.
        assert!(h.undo(&mut map));
        assert_eq!(map.planes[0].floor_at(1, 1), NONE);
        assert!(!h.undo(&mut map));
        assert!(h.redo(&mut map));
        assert_eq!(map.planes[0].floor_at(1, 1), 3);
        assert!(h.redo(&mut map));
        assert_eq!(map.planes.len(), 2);
    }

    #[test]
    fn several_planes_undo_in_one_step() {
        use super::*;
        let mut map = Map::new(4, 4, None);
        map.planes.push(Plane::new("Up", 4, 4, 0));
        let before = map.clone();
        let mut h = History::new(10);
        h.record_planes(vec![(0, map.planes[0].clone()), (1, map.planes[1].clone())]);
        map.planes[0].set_floor(1, 1, 3);
        map.planes[1].set_floor(2, 2, 3);
        assert!(h.undo(&mut map));
        assert!(map.planes == before.planes);
        assert!(!h.can_undo());
        assert!(h.redo(&mut map));
        assert_eq!((map.planes[0].floor_at(1, 1), map.planes[1].floor_at(2, 2)), (3, 3));
    }

    #[test]
    fn wall_groups_follow_corners() {
        let mut p = Plane::new("G", 5, 5, 0);
        for e in [Edge::H { x: 1, y: 1 }, Edge::H { x: 2, y: 1 }, Edge::V { x: 3, y: 1 }, Edge::V { x: 3, y: 2 }] {
            p.set_wall(e, 2);
        }
        p.set_wall(Edge::V { x: 3, y: 3 }, 4); // other terrain, stops the run
        p.set_wall(Edge::V { x: 3, y: 4 }, 2); // same terrain, not joined
        assert_eq!(p.wall_group(Edge::H { x: 1, y: 1 }).len(), 4);
        assert_eq!(p.walls_of(2).len(), 5);
        p.set_floor(0, 0, 3);
        p.set_solid(0, 0, true);
        p.set_floor(1, 0, 3);
        p.set_solid(1, 0, true);
        p.set_floor(0, 1, 3);
        p.set_floor(4, 4, 3);
        p.set_solid(4, 4, true);
        assert_eq!(p.solid_group(0, 0).len(), 2);
        let g = p.solid_group(0, 0);
        assert_eq!(p.replace_floor(&g, 1), 2);
        assert!(p.solid_at(0, 0) && p.floor_at(1, 0) == 1 && p.floor_at(0, 1) == 3);
    }

    fn test_icon() -> IconInstance {
        IconInstance {
            icon: 0, x: 0.0, y: 0.0, angle: 0.0, scale: 1.0,
            mirror_x: false, mirror_y: false, above_walls: true, glow: true, layer: 0, chance: 100, id: 0, link: None, opacity: 1.0, on_walls: false, under_grid: false, stretch_x: 1.0, stretch_y: 1.0,
        }
    }

    #[test]
    fn reframing_adds_empty_squares_and_moves_everything_along() {
        let mut p = Plane::new("G", 3, 2, 0);
        p.set_floor(0, 0, 1);
        p.set_wall(Edge::V { x: 3, y: 1 }, 2);
        p.set_wall(Edge::H { x: 0, y: 0 }, 2);
        p.icons.push(IconInstance { x: 0.5, y: 0.5, ..test_icon() });
        // Two more columns on the left, one more row at the bottom.
        let r = p.reframe(-2, 0, 5, 3);
        assert_eq!((r.width, r.height), (5, 3));
        assert_eq!(r.floor_at(0, 0), NONE);
        assert_eq!(r.floor_at(2, 0), 1);
        assert_eq!(r.floor_at(4, 1), 0);
        assert_eq!(r.floor_at(4, 2), NONE);
        assert_eq!(r.wall(Edge::V { x: 5, y: 1 }), 2);
        assert_eq!(r.wall(Edge::H { x: 2, y: 0 }), 2);
        assert_eq!((r.icons[0].x, r.icons[0].y), (2.5, 0.5));
        // Smaller again: the first column of the original goes, with its icon.
        let s = r.reframe(3, 0, 2, 2);
        assert_eq!((s.width, s.height), (2, 2));
        assert!(s.icons.is_empty());
        assert_eq!(s.wall(Edge::V { x: 2, y: 1 }), 2);
        assert_eq!(s.wall(Edge::H { x: 0, y: 0 }), NONE);
    }

    #[test]
    fn crop_keeps_what_is_inside() {
        let mut p = Plane::new("G", 6, 5, 0);
        p.set_floor(2, 1, 1);
        p.set_solid(3, 2, true);
        p.set_elevation(2, 2, 2);
        p.set_wall(Edge::V { x: 2, y: 1 }, 3);
        p.set_wall_height(Edge::V { x: 2, y: 1 }, 1);
        p.set_window(Edge::V { x: 2, y: 1 }, Some(WallWindow::on(Edge::V { x: 2, y: 1 }, WindowAlign::Middle, 0.5)));
        p.set_wall(Edge::H { x: 3, y: 4 }, 3);
        p.set_wall(Edge::V { x: 5, y: 1 }, 3);
        let c = p.crop(2, 1, 3, 3);
        assert_eq!((c.width, c.height), (3, 3));
        assert_eq!(c.floor_at(0, 0), 1);
        assert!(c.solid_at(1, 1));
        assert_eq!(c.elevation_at(0, 1), 2);
        assert_eq!(c.wall(Edge::V { x: 0, y: 0 }), 3);
        assert_eq!(c.wall_height(Edge::V { x: 0, y: 0 }), 1);
        assert_eq!(c.window(Edge::V { x: 0, y: 0 }).map(|w| (w.x, w.y, w.vertical)), Some((0, 0, true)));
        assert_eq!(c.wall(Edge::H { x: 1, y: 3 }), 3);
        assert_eq!(c.wall(Edge::V { x: 3, y: 0 }), 3);
    }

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
            mirror_x: false, mirror_y: false, above_walls: true, glow: true, layer: 0, chance: 100, id: 0, link: None, opacity: 1.0, on_walls: false, under_grid: false, stretch_x: 1.0, stretch_y: 1.0,
        });
        // A 4 × 1 icon rotated 90 degrees is 1 wide and 4 tall.
        let size = |_| (4.0, 1.0);
        assert_eq!(p.icon_at(5.0, 6.5, size), Some(0));
        assert_eq!(p.icon_at(6.5, 5.0, size), None);
    }

    #[test]
    fn height_patches_keep_their_own_edges() {
        let mut p = Plane::new("t", 5, 3, 0);
        for x in 1..3 {
            p.set_elevation(x, 1, 2);
        }
        p.cliffs.push(CliffLook { x: 2, y: 1, straightness: 4.0, spacing: 1.0 });
        assert_eq!(p.height_squares(1, 1).len(), 2);
        assert_eq!(p.cliff_at(1, 1), Some(0));
        assert_eq!(p.cliff_at(0, 0), None);
        // Saved and loaded again.
        let back: Plane = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back.cliffs, p.cliffs);
        // Cut out with the rest of the level.
        assert_eq!(p.crop(1, 0, 3, 3).cliffs[0].x, 1);
    }

    #[test]
    fn wall_heights_windows_and_patches() {
        use super::*;
        let mut p = Plane::new("t", 6, 4, 0);
        let e = Edge::H { x: 2, y: 1 };
        p.set_wall(e, 0);
        assert!(p.set_wall_height(e, 2));
        assert!(p.set_window(e, Some(WallWindow::on(e, WindowAlign::Start, 0.5))));
        assert_eq!(p.wall_height(e), 2);
        assert_eq!(p.window(e).map(|w| w.span()), Some((0.0, 0.5)));
        // Saved and loaded unchanged; plain maps stay without the new lists.
        let back: Plane = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        assert!(!serde_json::to_string(&Plane::new("t", 2, 2, 0)).unwrap().contains("windows"));
        // Removing the wall removes its height and window.
        p.set_wall(e, NONE);
        assert_eq!(p.wall_height(e), 0);
        assert!(p.window(e).is_none());
        // Two patches of terrain 1; the record covers only its own.
        for x in [0, 1, 4] {
            p.set_floor(x, 0, 1);
        }
        p.patches.push(PatchLook { x: 1, y: 0, t: 1, name: "a".into(), own: true, straightness: 1.0, fuzziness: 4.0, spacing: 1.0, black_border: false, casts_no_shadow: false });
        assert_eq!(p.patch_at(0, 0), Some(0));
        assert_eq!(p.patch_at(4, 0), None);
        p.set_floor(1, 0, 0);
        assert_eq!(p.patch_at(0, 0), None);
    }

    #[test]
    fn a_point_on_a_stretched_mirrored_icon_is_found_in_its_picture() {
        let mut p = Plane::new("t", 10, 10, 0);
        p.icons.push(IconInstance {
            icon: 0, x: 5.0, y: 5.0, angle: 0.0, scale: 1.0, mirror_x: true, mirror_y: false, above_walls: true, glow: true, layer: 0,
            chance: 100, id: 0, link: None, opacity: 1.0, on_walls: false, under_grid: false, stretch_x: 2.0, stretch_y: 0.5,
        });
        let size = |_| (2.0, 2.0);
        // 4 squares wide, 1 tall: x 3..7, y 4.5..5.5.
        assert_eq!(p.icon_at(6.5, 5.0, size), Some(0));
        assert_eq!(p.icon_at(5.0, 5.8, size), None);
        // Mirrored: the right end of the drawn icon is the left end of its picture.
        let (u, v) = icon_uv(&p.icons[0], (2.0, 2.0), 6.5, 5.0).unwrap();
        assert!((u - 0.125).abs() < 1e-5 && (v - 0.5).abs() < 1e-5);
        // Only the picture's left half is drawn: a click on the drawn icon's left end misses it.
        let solid = |_: u16, u: f32, _: f32| u < 0.5;
        assert_eq!(p.icon_at_where(6.5, 5.0, size, solid), Some(0));
        assert_eq!(p.icon_at_where(3.5, 5.0, size, solid), None);
    }
}
