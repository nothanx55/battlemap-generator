//! Schemes: sets of ready-made rooms that the generator joins into new maps.
//!
//! A scheme has one or more Foundation rooms (the size and ground of the whole map, with
//! numbered sockets) and ordinary rooms. Each ordinary room has numbered keys; the generator
//! places a room so that one of its keys sits on an open socket with the same number, as long
//! as the room's squares and blocked squares do not overlap anything placed before.
//!
//! Floorplan Generator's .doer schemes are imported with the same meaning (layout in
//! `research/doer.py`).

use crate::illf::{self, Reader};
use crate::map::{AssetRef, Edge, IconInstance, Map, WallWindow, WindowAlign, NONE};
#[cfg(test)]
use crate::map::IconLink;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rarity {
    Common,
    Uncommon,
    Rare,
    /// The map's base: its size, ground and sockets.
    Foundation,
}

impl Rarity {
    pub const ALL: [Rarity; 4] = [Rarity::Common, Rarity::Uncommon, Rarity::Rare, Rarity::Foundation];

    pub fn name(self) -> &'static str {
        match self {
            Rarity::Common => "Common",
            Rarity::Uncommon => "Uncommon",
            Rarity::Rare => "Rare",
            Rarity::Foundation => "Foundation",
        }
    }

    fn weight(self) -> u32 {
        match self {
            Rarity::Common => 12,
            Rarity::Uncommon => 4,
            Rarity::Rare => 1,
            Rarity::Foundation => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MarkerKind {
    /// A key (in rooms) or socket (in a foundation) with a number.
    Key,
    /// A socket filled before all others (for special buildings).
    PriorityKey,
    /// Nothing else may be placed here.
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub x: u32,
    pub y: u32,
    pub kind: MarkerKind,
    /// Key number (keys and priority keys).
    #[serde(default)]
    pub number: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Room {
    pub name: String,
    pub rarity: Rarity,
    /// At most one copy per map.
    #[serde(default)]
    pub unique: bool,
    /// May be turned by 90, 180 or 270 degrees.
    #[serde(default)]
    pub rotate: bool,
    /// The room's squares, walls and icons. Squares left empty (no terrain) are not part of
    /// the room. Each icon has its own chance of appearing.
    pub map: Map,
    #[serde(default)]
    pub markers: Vec<Marker>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Scheme {
    pub version: u32,
    pub rooms: Vec<Room>,
    /// What each key number stands for ("4: houses"), shared by all rooms of the scheme.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub key_names: std::collections::BTreeMap<u32, String>,
}

impl Scheme {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("scheme serialises")
    }

    /// Reads a scheme, repairing damage (see `Scheme::load`).
    pub fn from_json(text: &str) -> Result<Self, String> {
        Scheme::load(text).map(|(s, _)| s)
    }
}

// ---------------------------------------------------------------- .doer import

const DOER_MAGIC: u32 = 0x8720e1;
const SPECIAL_KEY: u32 = 10001;
const SPECIAL_BLOCKED: u32 = 10002;
const SPECIAL_PRIORITY_KEY: u32 = 10024;
const PROP_ROTATION_IMMUNE: u32 = 10019;

pub fn import_doer(bytes: &[u8]) -> Result<Scheme, String> {
    let mut r = Reader { b: bytes, o: 0 };
    let magic = r.i32()? as u32;
    if magic != DOER_MAGIC {
        return Err("this does not look like a Floorplan Generator scheme".into());
    }
    r.i32()?;
    let builtin = (r.i32()? + 1).max(0) as usize;
    let total = (r.i32()? + 1).max(0) as usize;
    let mut table = Vec::new();
    for _ in 0..total.saturating_sub(builtin) {
        let _name = r.text()?;
        let path = r.text()?;
        r.i32()?;
        r.i32()?;
        let elevation = r.i32()?;
        table.push((illf::terrain_rel(&path), elevation.clamp(-5, 5) as i8));
    }
    let terrain = |v: u16| -> Option<(AssetRef, i8)> {
        if v == 0xFFFF {
            return None;
        }
        let i = v as usize;
        Some(if i < builtin {
            (AssetRef { path: format!("{}/{}.tga", illf::BUILTIN_FOLDER, illf::BUILTIN.get(i).copied().unwrap_or("unknown")), content: None, turn: Default::default() }, 0)
        } else if let Some((p, e)) = table.get(i - builtin) {
            (AssetRef { path: p.clone(), content: None, turn: Default::default() }, *e)
        } else {
            (AssetRef { path: format!("unknown terrain {i}"), content: None, turn: Default::default() }, 0)
        })
    };

    let last = r.i32()?;
    if !(-1..=100_000).contains(&last) {
        return Err(format!("unexpected room count {last}"));
    }
    let mut rooms = Vec::new();
    for _ in 0..(last + 1) {
        let name = r.text()?;
        let rarity_code = r.u16()?;
        let (w, h) = (r.u16()? as u32, r.u16()? as u32);
        let background = r.u16()?;
        if w == 0 || h == 0 || w > 2000 || h > 2000 {
            return Err(format!("room \"{name}\" has an unexpected size {w} x {h}"));
        }
        let mut map = Map::new(w, h, None);
        // Wall terrains are told apart from floors once the library is known.
        map.version = 1;
        let (rarity, unique) = match rarity_code {
            0 => (Rarity::Common, false),
            1 => (Rarity::Uncommon, false),
            2 => (Rarity::Rare, false),
            10 => (Rarity::Common, true),
            11 => (Rarity::Uncommon, true),
            12 => (Rarity::Rare, true),
            20 => (Rarity::Foundation, false),
            _ => (Rarity::Common, false),
        };
        // A foundation's background is the ground of the whole map; in other rooms the
        // background squares are not part of the room.
        let set = |map: &mut Map, x: u32, y: u32, v: u16| {
            if let Some((t, e)) = terrain(v) {
                let i = map.terrain_index(t);
                let p = &mut map.planes[0];
                p.set_floor(x as i32, y as i32, i);
                p.set_elevation(x as i32, y as i32, e);
            }
        };
        if rarity == Rarity::Foundation {
            for y in 0..h {
                for x in 0..w {
                    set(&mut map, x, y, background);
                }
            }
        }
        loop {
            let x = r.u16()?;
            if x == 0xFFFF {
                break;
            }
            let (y, t) = (r.u16()?, r.u16()?);
            if t != background || rarity == Rarity::Foundation {
                set(&mut map, x as u32, y as u32, t);
            }
        }
        loop {
            let x = r.u16()?;
            if x == 0xFFFF {
                break;
            }
            let y = r.u16()? as u32;
            let e = [r.u16()?, r.u16()?, r.u16()?, r.u16()?];
            let x = x as u32;
            for (slot, edge) in [(0, Edge::V { x, y }), (1, Edge::H { x, y })] {
                if let Some((t, _)) = terrain(e[slot]) {
                    let i = map.terrain_index(t);
                    map.planes[0].set_wall(edge, i);
                }
            }
        }
        let mut markers = Vec::new();
        loop {
            let x = r.u16()?;
            if x == 0xFFFF {
                break;
            }
            let (y, _slot) = (r.u16()? as u32, r.u16()?);
            let (code, value) = (r.i32()? as u32, r.i32()? as u32);
            let kind = match code {
                SPECIAL_KEY => Some(MarkerKind::Key),
                SPECIAL_PRIORITY_KEY => Some(MarkerKind::PriorityKey),
                SPECIAL_BLOCKED => Some(MarkerKind::Blocked),
                _ => None,
            };
            if let Some(kind) = kind {
                markers.push(Marker { x: x as u32, y, kind, number: if kind == MarkerKind::Blocked { 0 } else { value } });
            }
        }
        let mut rotate = true;
        loop {
            let code = r.i32()? as u32;
            if code == 0xFFFF_FFFF {
                break;
            }
            let value = r.i32()?;
            if code == PROP_ROTATION_IMMUNE {
                rotate = value == 0;
            }
        }
        let last_icon = {
            let b = r.bytes(2)?;
            i16::from_le_bytes([b[0], b[1]]) as i32
        };
        for _ in 0..(last_icon + 1).max(0) {
            let name = r.text()?;
            let f = r.bytes(34)?;
            let chance = u16::from_le_bytes([f[24], f[25]]);
            let content = u32::from_le_bytes(f[26..30].try_into().unwrap());
            let flags = u32::from_le_bytes(f[30..34].try_into().unwrap());
            if name.is_empty() {
                continue;
            }
            let icon = map.icon_index(AssetRef { path: format!("{name}.png"), content: (content != 0).then_some(content), turn: Default::default() });
            let (mirror_x, mirror_y) = (flags & illf::FLAG_MIRROR_X != 0, flags & illf::FLAG_MIRROR_Y != 0);
            let raw_angle = illf::fixed(&f[12..18]);
            let angle = if mirror_x != mirror_y { -raw_angle } else { raw_angle };
            let scale = illf::fixed(&f[18..24]);
            map.planes[0].icons.push(IconInstance {
                icon,
                x: illf::fixed(&f[0..6]),
                y: illf::fixed(&f[6..12]),
                angle: angle.rem_euclid(360.0),
                scale: if scale > 0.0 { scale } else { 1.0 },
                mirror_x,
                mirror_y,
                above_walls: flags & illf::FLAG_OVER_WALLS != 0,
                glow: flags & illf::FLAG_NO_SHADOW == 0,
                layer: 0,
                chance: chance.min(100) as u8, id: 0, link: None, opacity: 1.0, on_walls: false, under_grid: false, stretch_x: 1.0, stretch_y: 1.0,
            });
        }
        if r.u16()? != 0xFFB3 {
            return Err(format!("room \"{name}\": end marker missing at byte {}", r.o - 2));
        }
        map.planes[0].name = name.clone();
        rooms.push(Room { name, rarity, unique, rotate, map, markers });
    }
    Ok(Scheme { version: 1, rooms, key_names: Default::default() })
}

// ---------------------------------------------------------------- generator

/// Small, fast random numbers (the same seed always gives the same map).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { (self.next() % n as u64) as usize }
    }
}

/// Where a point (in squares) of a `w` x `h` room ends up when the room is mirrored
/// left-right (if `mirror`, first) and then turned `quarter` x 90 degrees clockwise.
pub fn place_point(w: f32, h: f32, quarter: u32, mirror: bool, x: f32, y: f32) -> (f32, f32) {
    let x = if mirror { w - x } else { x };
    match quarter % 4 {
        0 => (x, y),
        1 => (h - y, x),
        2 => (w - x, h - y),
        _ => (y, w - x),
    }
}

fn place_square(w: u32, h: u32, quarter: u32, mirror: bool, x: u32, y: u32) -> (u32, u32) {
    let (a, b) = place_point(w as f32, h as f32, quarter, mirror, x as f32 + 0.5, y as f32 + 0.5);
    (a.floor() as u32, b.floor() as u32)
}

/// The first level of a map, mirrored left-right (if `mirror`) and then turned `quarter`
/// x 90 degrees clockwise. Icons keep their chances and links.
pub fn transform_map(src: &Map, quarter: u32, mirror: bool) -> Map {
    let p = &src.planes[0];
    let (w, h) = (p.width, p.height);
    let q = quarter % 4;
    let (nw, nh) = if q % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = Map { version: src.version, terrain_palette: src.terrain_palette.clone(), icon_palette: src.icon_palette.clone(), planes: Vec::new(), references: Vec::new() };
    let mut np = crate::map::Plane::new(&p.name, nw, nh, NONE);
    let pt = |x: f32, y: f32| place_point(w as f32, h as f32, q, mirror, x, y);
    for y in 0..h {
        for x in 0..w {
            let (nx, ny) = place_square(w, h, q, mirror, x, y);
            np.set_floor(nx as i32, ny as i32, p.floor_at(x, y));
            np.set_solid(nx as i32, ny as i32, p.solid_at(x, y));
            np.set_elevation(nx as i32, ny as i32, p.elevation_at(x, y));
        }
    }
    // Walls: move both ends of each edge and rebuild the edge from them.
    let mut put = |e: Edge, v: u16| {
        let ((ax, ay), (bx, by)) = match e {
            Edge::V { x, y } => ((x as f32, y as f32), (x as f32, y as f32 + 1.0)),
            Edge::H { x, y } => ((x as f32, y as f32), (x as f32 + 1.0, y as f32)),
        };
        let (a, b) = (pt(ax, ay), pt(bx, by));
        let (ne, reversed) = if (a.0 - b.0).abs() < 0.01 {
            (Edge::V { x: a.0.round() as u32, y: a.1.min(b.1).round() as u32 }, a.1 > b.1)
        } else {
            (Edge::H { x: a.0.min(b.0).round() as u32, y: a.1.round() as u32 }, a.0 > b.0)
        };
        np.set_slope(ne, p.slope(e));
        if v == NONE {
            return;
        }
        np.set_wall(ne, v);
        np.set_wall_height(ne, p.wall_height(e));
        np.set_gives_way(ne, p.gives_way(e));
        if let Some(w) = p.window(e) {
            // The window's end of the wall may now be the other end.
            let align = match (w.align, reversed) {
                (WindowAlign::Start, true) => WindowAlign::End,
                (WindowAlign::End, true) => WindowAlign::Start,
                (a, _) => a,
            };
            np.set_window(ne, Some(WallWindow { fresh_pattern: w.fresh_pattern, width: w.width, ..WallWindow::on(ne, align, w.size) }));
        }
    };
    for y in 0..h {
        for x in 0..=w {
            let v = p.wall(Edge::V { x, y });
            if v != NONE || p.slope(Edge::V { x, y }) {
                put(Edge::V { x, y }, v);
            }
        }
    }
    for y in 0..=h {
        for x in 0..w {
            let v = p.wall(Edge::H { x, y });
            if v != NONE || p.slope(Edge::H { x, y }) {
                put(Edge::H { x, y }, v);
            }
        }
    }
    // Patches with their own name or look: anchored to one of their squares.
    for pl in &p.patches {
        if pl.x < w && pl.y < h {
            let (nx, ny) = place_square(w, h, q, mirror, pl.x, pl.y);
            np.patches.push(crate::map::PatchLook { x: nx, y: ny, ..pl.clone() });
        }
    }
    for c in &p.cliffs {
        if c.x < w && c.y < h {
            let (nx, ny) = place_square(w, h, q, mirror, c.x, c.y);
            np.cliffs.push(crate::map::CliffLook { x: nx, y: ny, ..c.clone() });
        }
    }
    for ic in &p.icons {
        let mut ic = ic.clone();
        (ic.x, ic.y) = pt(ic.x, ic.y);
        if mirror {
            // Mirroring the picture of a turned icon = the opposite turn, mirrored.
            ic.angle = -ic.angle;
            ic.mirror_x = !ic.mirror_x;
        }
        ic.angle = (ic.angle + 90.0 * q as f32).rem_euclid(360.0);
        np.icons.push(ic);
    }
    out.planes.push(np);
    out
}

/// Copies a room (the first level of `room`) onto level `pi` of `map` with its top-left square
/// at (`ox`, `oy`): its floors (where it has any), walls and icons. Each icon appears by its
/// chance and links, as when generating. Parts outside the map are left out.
pub fn stamp(map: &mut Map, pi: usize, room: &Map, ox: i32, oy: i32, rng: &mut Rng) {
    let rp = &room.planes[0];
    let mut terrain = std::collections::HashMap::new();
    let mut tindex = |map: &mut Map, v: u16| *terrain.entry(v).or_insert_with(|| map.terrain_index(room.terrain_palette[v as usize].clone()));
    for y in 0..rp.height {
        for x in 0..rp.width {
            let f = rp.floor_at(x, y);
            let (tx, ty) = (x as i32 + ox, y as i32 + oy);
            if f != NONE && map.planes[pi].contains(tx, ty) {
                let i = tindex(map, f);
                let p = &mut map.planes[pi];
                p.set_floor(tx, ty, i);
                p.set_solid(tx, ty, rp.solid_at(x, y));
                p.set_elevation(tx, ty, rp.elevation_at(x, y));
            }
        }
    }
    let shift = |x: u32, y: u32| -> Option<(u32, u32)> {
        let (x, y) = (x as i64 + ox as i64, y as i64 + oy as i64);
        (x >= 0 && y >= 0).then_some((x as u32, y as u32))
    };
    for y in 0..rp.height {
        for x in 0..=rp.width {
            let (ex, ey) = (x, y);
            let v = rp.wall(Edge::V { x, y });
            let sloped = rp.slope(Edge::V { x, y });
            if let (true, Some((x, y))) = (v != NONE || sloped, shift(x, y)) {
                let (from, to) = (Edge::V { x: ex, y: ey }, Edge::V { x, y });
                if sloped {
                    map.planes[pi].set_slope(to, true);
                }
                if v == NONE {
                    continue;
                }
                let i = tindex(map, v);
                map.planes[pi].set_wall(to, i);
                map.planes[pi].set_wall_height(to, rp.wall_height(from));
                map.planes[pi].set_gives_way(to, rp.gives_way(from));
                map.planes[pi].set_window(to, rp.window(from).map(|w| WallWindow { fresh_pattern: w.fresh_pattern, width: w.width, ..WallWindow::on(to, w.align, w.size) }));
            }
        }
    }
    for y in 0..=rp.height {
        for x in 0..rp.width {
            let (ex, ey) = (x, y);
            let v = rp.wall(Edge::H { x, y });
            let sloped = rp.slope(Edge::H { x, y });
            if let (true, Some((x, y))) = (v != NONE || sloped, shift(x, y)) {
                let (from, to) = (Edge::H { x: ex, y: ey }, Edge::H { x, y });
                if sloped {
                    map.planes[pi].set_slope(to, true);
                }
                if v == NONE {
                    continue;
                }
                let i = tindex(map, v);
                map.planes[pi].set_wall(to, i);
                map.planes[pi].set_wall_height(to, rp.wall_height(from));
                map.planes[pi].set_gives_way(to, rp.gives_way(from));
                map.planes[pi].set_window(to, rp.window(from).map(|w| WallWindow { fresh_pattern: w.fresh_pattern, width: w.width, ..WallWindow::on(to, w.align, w.size) }));
            }
        }
    }
    // Patches with their own name or look come along (replacing one anchored at the same square).
    for pl in &rp.patches {
        let (tx, ty) = (pl.x as i32 + ox, pl.y as i32 + oy);
        if pl.t == NONE || (pl.t as usize) >= room.terrain_palette.len() || !map.planes[pi].contains(tx, ty) {
            continue;
        }
        let t = tindex(map, pl.t);
        let p = &mut map.planes[pi];
        p.patches.retain(|o| !(o.x == tx as u32 && o.y == ty as u32));
        p.patches.push(crate::map::PatchLook { x: tx as u32, y: ty as u32, t, ..pl.clone() });
    }
    for c in &rp.cliffs {
        let (tx, ty) = (c.x as i32 + ox, c.y as i32 + oy);
        if map.planes[pi].contains(tx, ty) {
            let p = &mut map.planes[pi];
            p.cliffs.retain(|o| !(o.x == tx as u32 && o.y == ty as u32));
            p.cliffs.push(crate::map::CliffLook { x: tx as u32, y: ty as u32, ..c.clone() });
        }
    }
    let shown = decide_icons(&rp.icons, rng);
    let (mw, mh) = (map.planes[pi].width as f32, map.planes[pi].height as f32);
    for (ic, _) in rp.icons.iter().zip(shown).filter(|(_, on)| *on) {
        let mut ic = ic.clone();
        ic.chance = 100;
        ic.id = 0;
        ic.link = None;
        ic.x += ox as f32;
        ic.y += oy as f32;
        if ic.x < 0.0 || ic.y < 0.0 || ic.x > mw || ic.y > mh {
            continue;
        }
        ic.icon = map.icon_index(room.icon_palette[ic.icon as usize].clone());
        map.planes[pi].icons.push(ic);
    }
}

/// A room turned for the generator, with its keys and blocked squares turned along.
struct Turned {
    map: Map,
    keys: Vec<(u32, u32, u32)>,
    blocked: Vec<(u32, u32)>,
}

fn turn(room: &Room, quarter: u32) -> Turned {
    let p = &room.map.planes[0];
    let (w, h) = (p.width, p.height);
    let mut t = Turned { map: transform_map(&room.map, quarter, false), keys: Vec::new(), blocked: Vec::new() };
    for m in &room.markers {
        if m.x >= w || m.y >= h {
            continue;
        }
        let (x, y) = place_square(w, h, quarter, false, m.x, m.y);
        match m.kind {
            MarkerKind::Key | MarkerKind::PriorityKey => t.keys.push((x, y, m.number)),
            MarkerKind::Blocked => t.blocked.push((x, y)),
        }
    }
    t
}

/// Which icons of a room appear: each by its chance, once its link (if any) is satisfied.
/// A link to an icon that is not there is ignored; icons linked in a circle do not appear.
pub fn decide_icons(icons: &[IconInstance], rng: &mut Rng) -> Vec<bool> {
    #[derive(Clone, Copy, PartialEq)]
    enum S {
        Unknown,
        Busy,
        Done(bool),
    }
    fn resolve(i: usize, icons: &[IconInstance], state: &mut [S], rng: &mut Rng) -> bool {
        match state[i] {
            S::Done(v) => return v,
            S::Busy => return false,
            S::Unknown => {}
        }
        state[i] = S::Busy;
        let ok = match icons[i].link {
            None => true,
            Some(l) => match icons.iter().position(|ic| ic.id != 0 && ic.id == l.to) {
                None => true,
                Some(j) => resolve(j, icons, state, rng) == l.when_present,
            },
        };
        let roll = rng.below(100) as u8;
        let v = ok && roll < icons[i].chance;
        state[i] = S::Done(v);
        v
    }
    let mut state = vec![S::Unknown; icons.len()];
    (0..icons.len()).map(|i| resolve(i, icons, &mut state, rng)).collect()
}

pub struct GenerateReport {
    pub placed: usize,
    pub sockets: usize,
}

/// Makes a new map from a scheme. Returns an error if the scheme has no foundation.
pub fn generate(scheme: &Scheme, seed: u64) -> Result<(Map, GenerateReport), String> {
    let mut rng = Rng::new(seed);
    let foundations: Vec<&Room> = scheme.rooms.iter().filter(|r| r.rarity == Rarity::Foundation).collect();
    if foundations.is_empty() {
        return Err("This scheme has no Foundation room, which gives the map its size and ground.".into());
    }
    let base = foundations[rng.below(foundations.len())];
    let bp = &base.map.planes[0];
    let (w, h) = (bp.width, bp.height);

    // The new map starts as a copy of the foundation (without its markers).
    let mut map = base.map.clone();
    map.planes.truncate(1);
    map.planes[0].name = "Ground".into();
    let mut occupied = vec![false; (w * h) as usize];
    // Priority sockets first, then the others in random order.
    let mut priority = Vec::new();
    let mut sockets = Vec::new();
    for m in &base.markers {
        if m.x >= w || m.y >= h {
            continue;
        }
        match m.kind {
            MarkerKind::Blocked => occupied[(m.y * w + m.x) as usize] = true,
            MarkerKind::PriorityKey => priority.push((m.x, m.y, m.number)),
            MarkerKind::Key => sockets.push((m.x, m.y, m.number)),
        }
    }
    for i in (1..sockets.len()).rev() {
        let j = rng.below(i + 1);
        sockets.swap(i, j);
    }
    let total_sockets = priority.len() + sockets.len();
    let rooms: Vec<&Room> = scheme.rooms.iter().filter(|r| r.rarity != Rarity::Foundation && !r.map.planes.is_empty()).collect();
    let mut used_unique = vec![false; rooms.len()];
    let mut placed = 0;

    for (sx, sy, number, is_priority) in priority.into_iter().map(|(x, y, n)| (x, y, n, true)).chain(sockets.into_iter().map(|(x, y, n)| (x, y, n, false))) {
        if occupied[(sy * w + sx) as usize] {
            continue;
        }
        // Rooms that have a key with this number. Unique rooms are preferred on priority sockets.
        let fits: Vec<usize> = (0..rooms.len())
            .filter(|&i| !used_unique[i] && rooms[i].markers.iter().any(|m| m.kind != MarkerKind::Blocked && m.number == number))
            .collect();
        if fits.is_empty() {
            continue;
        }
        let weight = |i: usize| rooms[i].rarity.weight() * if is_priority && rooms[i].unique { 8 } else { 1 };
        let total: u32 = fits.iter().map(|&i| weight(i)).sum();
        for _attempt in 0..12 {
            let mut pick = (rng.next() % total.max(1) as u64) as u32;
            let mut ri = fits[0];
            for &i in &fits {
                if pick < weight(i) {
                    ri = i;
                    break;
                }
                pick -= weight(i);
            }
            let room = rooms[ri];
            let quarter = if room.rotate { rng.below(4) as u32 } else { 0 };
            let t = turn(room, quarter);
            let tp = &t.map.planes[0];
            let keys: Vec<&(u32, u32, u32)> = t.keys.iter().filter(|k| k.2 == number).collect();
            let &&(kx, ky, _) = &keys[rng.below(keys.len())];
            let (ox, oy) = (sx as i64 - kx as i64, sy as i64 - ky as i64);
            if ox < 0 || oy < 0 || ox + tp.width as i64 > w as i64 || oy + tp.height as i64 > h as i64 {
                continue;
            }
            let (ox, oy) = (ox as u32, oy as u32);
            let squares = (0..tp.height).flat_map(|y| (0..tp.width).map(move |x| (x, y))).filter(|&(x, y)| tp.floor_at(x, y) != NONE);
            let footprint: Vec<(u32, u32)> = squares.chain(t.blocked.iter().copied()).map(|(x, y)| (x + ox, y + oy)).collect();
            if footprint.iter().any(|&(x, y)| (x, y) != (sx, sy) && occupied[(y * w + x) as usize]) {
                continue;
            }
            // Fits: copy it in.
            for &(x, y) in &footprint {
                occupied[(y * w + x) as usize] = true;
            }
            occupied[(sy * w + sx) as usize] = true;
            stamp(&mut map, 0, &t.map, ox as i32, oy as i32, &mut rng);
            if room.unique {
                used_unique[ri] = true;
            }
            placed += 1;
            break;
        }
    }
    Ok((map, GenerateReport { placed, sockets: total_sockets }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(name: &str, w: u32, h: u32, rarity: Rarity) -> Room {
        Room { name: name.into(), rarity, unique: false, rotate: false, map: Map::new(w, h, None), markers: vec![] }
    }

    #[test]
    fn placed_rooms_keep_heights_and_patch_looks() {
        let mut r = Map::new(3, 2, Some(AssetRef { path: "stone.png".into(), content: None, turn: Default::default() }));
        r.planes[0].set_elevation(2, 0, 2);
        r.planes[0].patches.push(crate::map::PatchLook { x: 2, y: 0, t: 0, name: "dais".into(), own: true, straightness: 1.0, fuzziness: 1.0, spacing: 1.0, black_border: false, casts_no_shadow: false });
        // Turned a quarter: square (2, 0) of the 3 x 2 room lands on (1, 2).
        let turned = transform_map(&r, 1, false);
        assert_eq!(turned.planes[0].elevation_at(1, 2), 2);
        assert_eq!((turned.planes[0].patches[0].x, turned.planes[0].patches[0].y), (1, 2));
        let mut map = Map::new(10, 10, Some(AssetRef { path: "grass.png".into(), content: None, turn: Default::default() }));
        stamp(&mut map, 0, &turned, 4, 5, &mut Rng::new(1));
        let p = &map.planes[0];
        assert_eq!(p.elevation_at(5, 7), 2);
        assert_eq!(p.elevation_at(4, 5), 0);
        let pl = p.patches.iter().find(|pl| pl.name == "dais").expect("patch carried over");
        assert_eq!((pl.x, pl.y), (5, 7));
        assert_eq!(map.terrain_palette[pl.t as usize].path, "stone.png");
    }

    #[test]
    fn rooms_sit_on_matching_sockets() {
        let mut f = room("base", 20, 20, Rarity::Foundation);
        let g = f.map.terrain_index(AssetRef { path: "grass.png".into(), content: None, turn: Default::default() });
        f.map.planes[0].floor.iter_mut().for_each(|t| *t = g);
        f.markers.push(Marker { x: 5, y: 5, kind: MarkerKind::Key, number: 3 });
        f.markers.push(Marker { x: 15, y: 15, kind: MarkerKind::Key, number: 9 });
        let mut r = room("hut", 3, 3, Rarity::Common);
        let s = r.map.terrain_index(AssetRef { path: "stone.png".into(), content: None, turn: Default::default() });
        r.map.planes[0].floor.iter_mut().for_each(|t| *t = s);
        r.markers.push(Marker { x: 1, y: 2, kind: MarkerKind::Key, number: 3 });
        let scheme = Scheme { version: 1, rooms: vec![f, r], key_names: Default::default() };
        let (map, rep) = generate(&scheme, 7).unwrap();
        assert_eq!(rep.placed, 1);
        let p = &map.planes[0];
        let stone = map.terrain_palette.iter().position(|r| r.path == "stone.png").unwrap() as u16;
        // Key (1, 2) on socket (5, 5): the room covers x 4..=6, y 3..=5.
        assert_eq!(p.floor_at(4, 3), stone);
        assert_eq!(p.floor_at(6, 5), stone);
        assert_ne!(p.floor_at(15, 15), stone);
    }

    #[test]
    fn linked_icons_follow_their_condition() {
        let ic = |id: u32, chance: u8, link: Option<IconLink>| IconInstance {
            icon: 0, x: 0.0, y: 0.0, angle: 0.0, scale: 1.0, mirror_x: false, mirror_y: false,
            above_walls: false, glow: true, layer: 0, chance, id, link, opacity: 1.0, on_walls: false, under_grid: false, stretch_x: 1.0, stretch_y: 1.0,
        };
        let icons = vec![
            ic(1, 50, None),
            // Appears whenever icon 1 does.
            ic(2, 100, Some(IconLink { to: 1, when_present: true })),
            // Appears whenever icon 1 does not.
            ic(3, 100, Some(IconLink { to: 1, when_present: false })),
            // Linked in a circle: never.
            ic(4, 100, Some(IconLink { to: 5, when_present: true })),
            ic(5, 100, Some(IconLink { to: 4, when_present: true })),
            // Link to a missing icon: just its chance.
            ic(6, 100, Some(IconLink { to: 99, when_present: true })),
        ];
        let mut rng = Rng::new(3);
        let (mut seen_on, mut seen_off) = (false, false);
        for _ in 0..200 {
            let v = decide_icons(&icons, &mut rng);
            assert_eq!(v[1], v[0]);
            assert_eq!(v[2], !v[0]);
            assert!(!v[3] && !v[4]);
            assert!(v[5]);
            seen_on |= v[0];
            seen_off |= !v[0];
        }
        assert!(seen_on && seen_off);
    }

    #[test]
    fn turning_keeps_walls_on_the_room() {
        let mut r = room("r", 4, 2, Rarity::Common);
        let s = r.map.terrain_index(AssetRef { path: "s.png".into(), content: None, turn: Default::default() });
        r.map.planes[0].set_wall(Edge::V { x: 0, y: 0 }, s);
        r.map.planes[0].set_wall(Edge::H { x: 3, y: 2 }, s);
        let t = turn(&r, 1).map;
        let p = &t.planes[0];
        assert_eq!((p.width, p.height), (2, 4));
        // West edge of square (0, 0) becomes the north edge of square (1, 0).
        assert_ne!(p.wall(Edge::H { x: 1, y: 0 }), NONE);
        // South edge of square (3, 1) becomes the west edge of square (0, 3).
        assert_ne!(p.wall(Edge::V { x: 0, y: 3 }), NONE);
        // Mirrored: the west edge of square (0, 0) becomes the east edge of square (3, 0).
        let m = transform_map(&r.map, 0, true);
        assert_ne!(m.planes[0].wall(Edge::V { x: 4, y: 0 }), NONE);
    }

    #[test]
    fn sample_schemes_import_and_generate() {
        let Ok(dir) = std::env::var("DOER_SAMPLES") else { return };
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().extension().is_some_and(|x| x == "doer") {
                let s = import_doer(&std::fs::read(e.path()).unwrap()).unwrap_or_else(|err| panic!("{}: {err}", e.path().display()));
                assert_eq!(Scheme::from_json(&s.to_json()).unwrap(), s, "saving and loading keeps the scheme");
                let (_, rep) = generate(&s, 1).unwrap();
                println!("{}: {} rooms, placed {} on {} sockets", e.path().display(), s.rooms.len(), rep.placed, rep.sockets);
                assert!(rep.placed > 0);
            }
        }
    }
}
