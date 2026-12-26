//! Import of Floorplan Generator maps (.illf).
//!
//! The format was worked out from saved maps (see `research/illf.py`):
//! * Numbers are little-endian. Text is XOR'd with 0x4F and ends with a 0x4F byte.
//! * Header: u32 magic, u32 version, 4 bytes, u16 number of extra planes.
//! * Each plane: name, i32, u16 width, u16 height, then (width+1) x (height+1) cells stored
//!   column by column, then the bytes A8 FF. A cell is: u16 floor, 4 x u16 edges (slot 0 = the
//!   cell's west edge, slot 1 = its north edge, slots 2-3 = diagonal walls), u16 count and
//!   count x 8 bytes of markers.
//! * Floor values below the built-in count are Floorplan Generator's own terrains; higher values
//!   index the file's terrain table (name, path, i32, flags, elevation). A texture appears once
//!   per elevation it is used at.
//! * Icons: i32 last index, then per icon: i32, name, 36 bytes (x, y, angle as 6-byte 32.16
//!   fixed point; u16 scale / 65536 at 18; u32 content fingerprint at 24; u32 flags at 28).

use crate::map::{AssetRef, Edge, IconInstance, Map, Plane, NONE};

/// Floorplan Generator's built-in terrains, in its internal order.
pub(crate) const BUILTIN: [&str; 79] = [
    "mapgrass", "mapshadeland", "mapsavanna", "mapsand", "mapwaste", "mapash", "mapsnow", "mapwater", "mapdeep",
    "mapblacksea", "mapwater", "mapfrozen", "mapcave", "maplava", "mapstone", "mapmarble", "mapchess", "mapcloud",
    "mapflames", "mapvoid", "mapsewer", "mapmurky", "mapstonewall3", "mapwoodfloor", "mapearth", "mapwoodwall",
    "mapsky", "mapcliff", "mapdeadgrass2", "mapwhite", "mapdarkgrey", "mapgrey", "mapbwsea", "mapbwfire",
    "mapgrassdark", "mapwhite", "mapdots", "mapstripes", "mapbwdebris", "mapcobble", "maphexfloor", "mapmudsnow",
    "mapspacestructure2", "mapspacecorridor2", "mapbwspace1", "mapbwcorridor1", "mapwhite", "mapgranite",
    "mapstone2", "mapbwlines", "mapbwlines", "mapblood", "mapwhite", "mapicewall", "mapbwmushroom",
    "mapstonewall4", "mapdarkness", "mapglitterwater1", "mapglitterwater2", "mapshallowsea2", "mapsea2",
    "mapdeepsea2", "mapseafoam1", "mapseafoam2", "mapseafoam3", "mapseafoam4", "mapclifffloor", "mapclifffloor2",
    "mapcliff", "mapgrass2", "mapmossy1", "mapmossydark1", "mapmossybrown1", "mapsandy1", "mapcrackedmud1",
    "mapbwmarblefloor1", "mapford", "mapfarm", "mapfarmgreen",
];

/// Folder name used in references to built-in terrains.
pub const BUILTIN_FOLDER: &str = "Floorplan Generator built-in";

pub(crate) const FLAG_OVER_WALLS: u32 = 1;
pub(crate) const FLAG_NO_SHADOW: u32 = 2;
pub(crate) const FLAG_MIRROR_X: u32 = 8;
pub(crate) const FLAG_MIRROR_Y: u32 = 16;

/// What could not be carried over, for telling the user.
#[derive(Debug, Default, Clone)]
pub struct ImportReport {
    pub diagonal_walls: usize,
    pub markers: usize,
}

pub(crate) struct Reader<'a> {
    pub(crate) b: &'a [u8],
    pub(crate) o: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn need(&self, n: usize) -> Result<(), String> {
        if self.o + n > self.b.len() {
            Err(format!("the file ends early (at byte {})", self.o))
        } else {
            Ok(())
        }
    }
    pub(crate) fn u16(&mut self) -> Result<u16, String> {
        self.need(2)?;
        let v = u16::from_le_bytes([self.b[self.o], self.b[self.o + 1]]);
        self.o += 2;
        Ok(v)
    }
    pub(crate) fn i32(&mut self) -> Result<i32, String> {
        self.need(4)?;
        let v = i32::from_le_bytes(self.b[self.o..self.o + 4].try_into().unwrap());
        self.o += 4;
        Ok(v)
    }
    pub(crate) fn bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        self.need(n)?;
        let s = &self.b[self.o..self.o + n];
        self.o += n;
        Ok(s)
    }
    pub(crate) fn text(&mut self) -> Result<String, String> {
        let end = self.b[self.o..].iter().position(|&c| c == 0x4F).ok_or("a name is not terminated")?;
        let s: String = self.b[self.o..self.o + end].iter().map(|&c| (c ^ 0x4F) as char).collect();
        self.o += end + 1;
        Ok(s)
    }
}

pub(crate) fn fixed(b: &[u8]) -> f32 {
    let mut v = [0u8; 8];
    v[..6].copy_from_slice(&b[..6]);
    if b[5] & 0x80 != 0 {
        v[6] = 0xFF;
        v[7] = 0xFF;
    }
    i64::from_le_bytes(v) as f32 / 65536.0
}

struct Cell {
    floor: u16,
    edges: [u16; 4],
    markers: usize,
}

/// The part of a stored texture path after its "terrain" folder, with forward slashes:
/// "C:\...\illfloor\terrain/(A) Floors/Stone__3.png" -> "(A) Floors/Stone__3.png".
pub(crate) fn terrain_rel(path: &str) -> String {
    let p = path.replace('\\', "/");
    let lower = p.to_lowercase();
    match lower.rfind("/terrain/") {
        Some(i) => p[i + "/terrain/".len()..].to_string(),
        None => p.rsplit('/').next().unwrap_or(&p).to_string(),
    }
}

pub fn import(bytes: &[u8]) -> Result<(Map, ImportReport), String> {
    let mut r = Reader { b: bytes, o: 0 };
    r.bytes(12)?;
    let extra = r.u16()? as usize;
    if extra > 64 {
        return Err("this does not look like a Floorplan Generator map".into());
    }
    let mut report = ImportReport::default();
    let mut raw_planes = Vec::new();
    for _ in 0..=extra {
        let name = r.text()?;
        r.i32()?;
        let (w, h) = (r.u16()? as u32, r.u16()? as u32);
        if w == 0 || h == 0 || w > 4000 || h > 4000 {
            return Err(format!("unexpected map size {w} x {h}"));
        }
        let (cw, ch) = (w + 1, h + 1);
        let mut cells = Vec::with_capacity((cw * ch) as usize);
        for _ in 0..cw * ch {
            let floor = r.u16()?;
            let edges = [r.u16()?, r.u16()?, r.u16()?, r.u16()?];
            let n = r.u16()? as usize;
            if n > 256 {
                return Err(format!("unexpected data at byte {}", r.o));
            }
            r.bytes(8 * n)?;
            cells.push(Cell { floor, edges, markers: n });
        }
        if r.bytes(2)? != [0xA8, 0xFF] {
            return Err(format!("plane end marker missing at byte {}", r.o - 2));
        }
        raw_planes.push((name, w, h, cells));
    }
    r.i32()?;
    let builtin = (r.i32()? + 1).max(0) as usize;
    let total = (r.i32()? + 1).max(0) as usize;
    // File terrain table: (reference, elevation).
    let mut table = Vec::new();
    for _ in 0..total.saturating_sub(builtin) {
        let _name = r.text()?;
        let path = r.text()?;
        r.i32()?;
        let _flags = r.i32()?;
        let elevation = r.i32()?;
        table.push((terrain_rel(&path), elevation.clamp(-5, 5) as i8));
    }

    let mut map = Map::new(1, 1, None);
    // Wall terrains are told apart from floors once the library is known.
    map.version = 1;
    map.planes.clear();
    let mut slot_of: std::collections::HashMap<u16, (u16, i8)> = std::collections::HashMap::new();
    let mut resolve = |map: &mut Map, v: u16| -> (u16, i8) {
        if v == 0xFFFF {
            return (NONE, 0);
        }
        if let Some(&s) = slot_of.get(&v) {
            return s;
        }
        let i = v as usize;
        let (path, e) = if i < builtin {
            (format!("{BUILTIN_FOLDER}/{}.tga", BUILTIN.get(i).copied().unwrap_or("unknown")), 0)
        } else if let Some((p, e)) = table.get(i - builtin) {
            (p.clone(), *e)
        } else {
            (format!("unknown terrain {i}"), 0)
        };
        let s = (map.terrain_index(AssetRef { path, content: None, turn: Default::default() }), e);
        slot_of.insert(v, s);
        s
    };

    for (pi, (name, w, h, cells)) in raw_planes.into_iter().enumerate() {
        let name = if name.is_empty() || name == "mapeditplane" { if pi == 0 { "Ground".to_string() } else { format!("Level {}", pi + 1) } } else { name };
        let mut plane = Plane::new(&name, w, h, NONE);
        let ch = h + 1;
        for (i, c) in cells.iter().enumerate() {
            let (x, y) = (i as u32 / ch, i as u32 % ch);
            if x < w && y < h {
                let (t, e) = resolve(&mut map, c.floor);
                plane.set_floor(x as i32, y as i32, t);
                plane.set_elevation(x as i32, y as i32, e);
            }
            if c.edges[0] != 0xFFFF && y < h {
                let (t, _) = resolve(&mut map, c.edges[0]);
                plane.set_wall(Edge::V { x, y }, t);
            }
            if c.edges[1] != 0xFFFF && x < w {
                let (t, _) = resolve(&mut map, c.edges[1]);
                plane.set_wall(Edge::H { x, y }, t);
            }
            // Only squares inside the map count: the extra border row and column can hold leftovers.
            if x < w && y < h {
                report.diagonal_walls += c.edges[2..].iter().filter(|&&e| e != 0xFFFF).count();
                report.markers += c.markers;
            }
        }
        map.planes.push(plane);
    }

    // Icons (they belong to the first plane).
    let last = r.i32()?;
    if !(-1..=1_000_000).contains(&last) {
        return Err(format!("unexpected icon count {last}"));
    }
    for _ in 0..(last + 1) {
        r.i32()?;
        let name = r.text()?;
        let f = r.bytes(36)?;
        if name.is_empty() {
            continue;
        }
        let flags = u32::from_le_bytes(f[28..32].try_into().unwrap());
        let scale = u16::from_le_bytes([f[18], f[19]]) as f32 / 65536.0;
        let content = u32::from_le_bytes(f[24..28].try_into().unwrap());
        let icon = map.icon_index(AssetRef { path: format!("{name}.png"), content: (content != 0).then_some(content), turn: Default::default() });
        // Floorplan Generator turns the picture clockwise by the angle and then mirrors it on
        // screen; we mirror the picture first and then turn it. Mirroring one way only reverses
        // the turn (checked against its own exports).
        let (mirror_x, mirror_y) = (flags & FLAG_MIRROR_X != 0, flags & FLAG_MIRROR_Y != 0);
        let raw_angle = fixed(&f[12..18]);
        let angle = if mirror_x != mirror_y { -raw_angle } else { raw_angle };
        if let Some(p) = map.planes.first_mut() {
            p.icons.push(IconInstance {
                icon,
                x: fixed(&f[0..6]),
                y: fixed(&f[6..12]),
                angle: angle.rem_euclid(360.0),
                scale: if scale > 0.0 { scale } else { 1.0 },
                mirror_x,
                mirror_y,
                above_walls: flags & FLAG_OVER_WALLS != 0,
                glow: flags & FLAG_NO_SHADOW == 0,
                layer: 0,
                chance: 100, id: 0, link: None, opacity: 1.0, on_walls: false, under_grid: false, stretch_x: 1.0, stretch_y: 1.0,
            });
        }
    }
    Ok((map, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_paths_lose_their_machine_part() {
        assert_eq!(terrain_rel("C:\\Users\\x\\AppData\\Roaming\\illfloor\\terrain/(A) Floors/Stone__3.png"), "(A) Floors/Stone__3.png");
        assert_eq!(terrain_rel("Stone.png"), "Stone.png");
    }

    #[test]
    fn fixed_point_is_signed() {
        assert_eq!(fixed(&[0, 0x80, 8, 0, 0, 0]), 8.5);
        assert_eq!(fixed(&[0, 0, 0xFF, 0xFF, 0xFF, 0xFF]), -1.0);
    }

    /// Reads the sample maps when they are available on this machine (they are not in the repository).
    #[test]
    fn sample_maps_import() {
        let Ok(dir) = std::env::var("ILLF_SAMPLES") else { return };
        let mut n = 0;
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().extension().is_some_and(|x| x == "illf") {
                let b = std::fs::read(e.path()).unwrap();
                import(&b).unwrap_or_else(|err| panic!("{}: {err}", e.path().display()));
                n += 1;
            }
        }
        assert!(n > 0);
    }
}
