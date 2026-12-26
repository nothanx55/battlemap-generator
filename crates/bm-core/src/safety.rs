//! Keeping people's work safe: damaged files are repaired on opening instead of crashing the
//! app, files are only replaced once the new copy is complete and checked, and earlier
//! versions and autosaves are kept in a backups folder.

use crate::map::{Map, Plane, MAX_ELEVATION, MIN_ELEVATION, NONE};
use crate::scheme::Scheme;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Largest map side accepted from a file (anything bigger is a damaged size).
pub const MAX_SIDE: u32 = 2000;

fn fix_len<T: Clone>(v: &mut Vec<T>, n: usize, fill: T, what: &str, notes: &mut Vec<String>) {
    if v.len() != n {
        notes.push(format!("{what}: {} entries instead of {n}", v.len()));
        v.resize(n, fill);
    }
}

/// An optional per-edge list: empty, or exactly `n` long.
fn fix_optional<T: Clone>(v: &mut Vec<T>, n: usize, fill: T, what: &str, notes: &mut Vec<String>) {
    if !v.is_empty() && v.len() != n {
        notes.push(format!("{what}: {} entries instead of {n}", v.len()));
        v.resize(n, fill);
    }
}

fn finite_or(v: &mut f32, default: f32) -> bool {
    if v.is_finite() {
        false
    } else {
        *v = default;
        true
    }
}

impl Plane {
    /// Makes the level safe to use: sizes that fit, indices that exist, numbers that are numbers.
    /// Returns what had to be fixed (empty when it was fine).
    pub fn repair(&mut self, terrains: usize, icons: usize) -> Vec<String> {
        let mut notes = Vec::new();
        let (w, h) = (self.width.clamp(1, MAX_SIDE), self.height.clamp(1, MAX_SIDE));
        if (w, h) != (self.width, self.height) {
            notes.push(format!("size {} x {} changed to {w} x {h}", self.width, self.height));
            self.width = w;
            self.height = h;
        }
        let n = (w * h) as usize;
        let nv = ((w + 1) * h) as usize;
        let nh = (w * (h + 1)) as usize;
        fix_len(&mut self.floor, n, NONE, "floor", &mut notes);
        fix_len(&mut self.elevation, n, 0, "heights", &mut notes);
        fix_len(&mut self.walls_v, nv, NONE, "walls (vertical)", &mut notes);
        fix_len(&mut self.walls_h, nh, NONE, "walls (horizontal)", &mut notes);
        fix_optional(&mut self.wall_heights_v, nv, 0, "wall heights", &mut notes);
        fix_optional(&mut self.wall_heights_h, nh, 0, "wall heights", &mut notes);
        fix_optional(&mut self.slopes_v, nv, false, "slopes", &mut notes);
        fix_optional(&mut self.slopes_h, nh, false, "slopes", &mut notes);
        fix_optional(&mut self.gives_way_v, nv, false, "wall joints", &mut notes);
        fix_optional(&mut self.gives_way_h, nh, false, "wall joints", &mut notes);
        fix_optional(&mut self.solid, n, false, "solid squares", &mut notes);

        let mut bad = 0;
        for t in self.floor.iter_mut().chain(self.walls_v.iter_mut()).chain(self.walls_h.iter_mut()) {
            if *t != NONE && *t as usize >= terrains {
                *t = NONE;
                bad += 1;
            }
        }
        if bad > 0 {
            notes.push(format!("{bad} square{} or wall{} used a terrain that is not in the map's list", if bad == 1 { "" } else { "s" }, if bad == 1 { "" } else { "s" }));
        }
        let mut bad = 0;
        for e in self.elevation.iter_mut().chain(self.wall_heights_v.iter_mut()).chain(self.wall_heights_h.iter_mut()) {
            let c = (*e).clamp(MIN_ELEVATION, MAX_ELEVATION);
            if c != *e {
                *e = c;
                bad += 1;
            }
        }
        if bad > 0 {
            notes.push(format!("{bad} heights were out of range"));
        }

        let before = self.icons.len();
        self.icons.retain(|ic| (ic.icon as usize) < icons && ic.x.is_finite() && ic.y.is_finite());
        if self.icons.len() != before {
            notes.push(format!("{} icons were unusable and left out", before - self.icons.len()));
        }
        let mut bad = 0;
        for ic in &mut self.icons {
            let mut b = finite_or(&mut ic.angle, 0.0);
            if !(ic.scale.is_finite() && ic.scale > 0.0) {
                ic.scale = 1.0;
                b = true;
            }
            for v in [&mut ic.stretch_x, &mut ic.stretch_y] {
                if !(v.is_finite() && *v > 0.0) {
                    *v = 1.0;
                    b = true;
                }
            }
            if !ic.opacity.is_finite() || !(0.0..=1.0).contains(&ic.opacity) {
                ic.opacity = if ic.opacity.is_finite() { ic.opacity.clamp(0.0, 1.0) } else { 1.0 };
                b = true;
            }
            bad += b as usize;
        }
        if bad > 0 {
            notes.push(format!("{bad} icons had a broken angle, size or opacity"));
        }

        let before = self.windows.len();
        let (pw, ph) = (self.width, self.height);
        self.windows.retain(|win| if win.vertical { win.x <= pw && win.y < ph } else { win.x < pw && win.y <= ph });
        for win in &mut self.windows {
            if !(win.size.is_finite()) {
                win.size = 0.5;
            }
            if !(win.width.is_finite()) {
                win.width = 1.0;
            }
            win.size = win.size.clamp(0.2, 1.0);
            win.width = win.width.clamp(0.2, 1.0);
        }
        // A window needs a wall.
        let walls: Vec<bool> = self.windows.iter().map(|win| self.wall(win.edge()) != NONE).collect();
        let mut i = 0;
        self.windows.retain(|_| {
            i += 1;
            walls[i - 1]
        });
        if self.windows.len() != before {
            notes.push(format!("{} windows were outside the map or on no wall", before - self.windows.len()));
        }

        let before = self.patches.len();
        self.patches.retain(|p| p.x < pw && p.y < ph && (p.t as usize) < terrains);
        if self.patches.len() != before {
            notes.push(format!("{} patch settings pointed nowhere", before - self.patches.len()));
        }
        for p in &mut self.patches {
            finite_or(&mut p.straightness, 1.0);
            finite_or(&mut p.fuzziness, 2.0);
            finite_or(&mut p.spacing, 1.0);
            p.straightness = p.straightness.clamp(1.0, 4.0);
            p.fuzziness = p.fuzziness.clamp(1.0, 4.0);
            p.spacing = p.spacing.clamp(0.5, 3.0);
        }
        notes
    }
}

impl Map {
    /// Makes the whole map safe to use (see `Plane::repair`). Returns what had to be fixed.
    pub fn repair(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        if self.planes.is_empty() {
            notes.push("the map had no levels; an empty one was added".into());
            self.planes.push(Plane::new("Ground", 10, 10, NONE));
        }
        let (t, i) = (self.terrain_palette.len(), self.icon_palette.len());
        for p in &mut self.planes {
            let name = if p.name.is_empty() { "level".to_string() } else { format!("level '{}'", p.name) };
            notes.extend(p.repair(t, i).into_iter().map(|n| format!("{name}: {n}")));
        }
        let before = self.references.len();
        self.references.retain(|r| r.x.is_finite() && r.y.is_finite());
        for r in &mut self.references {
            finite_or(&mut r.opacity, 1.0);
            r.opacity = r.opacity.clamp(0.0, 1.0);
            if !(r.px_per_square.is_finite() && r.px_per_square > 0.0) {
                r.px_per_square = 64.0;
            }
        }
        if self.references.len() != before {
            notes.push("a reference map or picture had a broken position and was left out".into());
        }
        notes
    }

    /// Reads a map file, repairing what can be repaired. Returns the map and what was fixed
    /// (empty for a healthy file). Fails only if the file cannot be read as a map at all.
    pub fn load(text: &str) -> Result<(Map, Vec<String>), String> {
        let mut m: Map = serde_json::from_str(text).map_err(|e| format!("The file is not a readable map ({e})."))?;
        if m.version > crate::map::FORMAT_VERSION {
            return Err(format!("This map was made with a newer version (format {}).", m.version));
        }
        let notes = m.repair();
        Ok((m, notes))
    }
}

impl Scheme {
    /// Makes every room safe to use. Returns what had to be fixed.
    pub fn repair(&mut self) -> Vec<String> {
        let mut notes = Vec::new();
        for r in &mut self.rooms {
            notes.extend(r.map.repair().into_iter().map(|n| format!("room '{}': {n}", r.name)));
            r.map.planes.truncate(1);
            let (w, h) = (r.map.planes[0].width, r.map.planes[0].height);
            let before = r.markers.len();
            r.markers.retain(|m| m.x < w && m.y < h);
            if r.markers.len() != before {
                notes.push(format!("room '{}': {} keys were outside the room", r.name, before - r.markers.len()));
            }
        }
        notes
    }

    /// Reads a scheme file, repairing what can be repaired (see `Map::load`).
    pub fn load(text: &str) -> Result<(Scheme, Vec<String>), String> {
        let mut s: Scheme = serde_json::from_str(text).map_err(|e| format!("The file is not a readable scheme ({e})."))?;
        let notes = s.repair();
        Ok((s, notes))
    }
}

/// Writes `data` to `path` without ever leaving a broken file there: `check` must accept the
/// data first (e.g. it reads back as a map), it goes to a temporary file that is flushed to the
/// disk and read back, and only then replaces the old file. If anything fails, the old file is
/// untouched and the error says why.
pub fn write_verified(path: &Path, data: &[u8], check: impl Fn(&[u8]) -> Result<(), String>) -> Result<(), String> {
    check(data).map_err(|e| format!("The data to save did not pass its check, so nothing was written: {e}"))?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".saving.tmp");
    let tmp = PathBuf::from(tmp);
    let result = (|| {
        let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(data).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        drop(f);
        let back = std::fs::read(&tmp).map_err(|e| e.to_string())?;
        if back != data {
            return Err("the copy written to the disk did not match (disk full or failing?)".to_string());
        }
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            if let Ok(d) = std::fs::File::open(dir) {
                let _ = d.sync_all();
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Checks that saved map data reads back as the same map.
pub fn check_map(data: &[u8], map: &Map) -> Result<(), String> {
    let text = std::str::from_utf8(data).map_err(|e| e.to_string())?;
    let back: Map = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if back.planes.len() != map.planes.len() || back.terrain_palette != map.terrain_palette || back.icon_palette != map.icon_palette {
        return Err("it does not read back as the same map".into());
    }
    for (a, b) in back.planes.iter().zip(&map.planes) {
        if a.floor != b.floor || a.walls_v != b.walls_v || a.walls_h != b.walls_h || a.icons.len() != b.icons.len() {
            return Err("it does not read back as the same map".into());
        }
    }
    Ok(())
}

/// Checks that saved scheme data reads back with the same rooms.
pub fn check_scheme(data: &[u8], scheme: &Scheme) -> Result<(), String> {
    let text = std::str::from_utf8(data).map_err(|e| e.to_string())?;
    let back: Scheme = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if back.rooms.len() != scheme.rooms.len() {
        return Err("it does not read back with the same rooms".into());
    }
    Ok(())
}

/// Turns a map name into a safe folder name.
fn folder_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
        .take(60)
        .collect();
    let s = s.trim().to_string();
    if s.is_empty() { "untitled".into() } else { s }
}

/// UTC date and time as "2026-12-05 14-03-09" (fit for file names).
pub fn stamp(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days since 1970-01-01 to a calendar date (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02} {:02}-{:02}-{:02}", rest / 3600, rest / 60 % 60, rest % 60)
}

/// Why a backup was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupKind {
    /// Made on a timer while working.
    Autosave,
    /// The file as it was just before it was saved over.
    BeforeSave,
    /// Saved when something went wrong in the app.
    Rescue,
}

impl BackupKind {
    fn tag(self) -> &'static str {
        match self {
            BackupKind::Autosave => "autosave",
            BackupKind::BeforeSave => "before-save",
            BackupKind::Rescue => "rescue",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            BackupKind::Autosave => "autosave",
            BackupKind::BeforeSave => "before saving",
            BackupKind::Rescue => "rescued after a problem",
        }
    }
}

/// One file in the backups folder.
#[derive(Clone, Debug)]
pub struct Backup {
    pub path: PathBuf,
    /// The map or scheme it belongs to (its folder).
    pub name: String,
    pub kind: BackupKind,
    pub time: SystemTime,
    pub bytes: u64,
}

/// The backups folder: one folder per map or scheme, with timestamped copies in it. Only the
/// newest `keep` copies of each kind are kept for each.
#[derive(Clone, Debug)]
pub struct Backups {
    pub dir: PathBuf,
    pub keep: usize,
}

impl Backups {
    /// Stores a copy; returns where. Older copies of the same name and kind beyond `keep` are removed.
    pub fn store(&self, name: &str, kind: BackupKind, ext: &str, data: &[u8]) -> Result<PathBuf, String> {
        let folder = self.dir.join(folder_name(name));
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let base = format!("{} {}", stamp(SystemTime::now()), kind.tag());
        let mut path = folder.join(format!("{base}.{ext}"));
        let mut n = 2;
        while path.exists() {
            path = folder.join(format!("{base} {n}.{ext}"));
            n += 1;
        }
        write_verified(&path, data, |_| Ok(()))?;
        self.prune(&folder, kind);
        Ok(path)
    }

    /// Copies an existing file into the backups (before it is saved over). Missing files are fine.
    pub fn store_file(&self, name: &str, kind: BackupKind, file: &Path) -> Result<Option<PathBuf>, String> {
        let Ok(data) = std::fs::read(file) else { return Ok(None) };
        let ext = file.extension().map_or("bak".into(), |e| e.to_string_lossy().into_owned());
        self.store(name, kind, &ext, &data).map(Some)
    }

    fn entries(folder: &Path, name: &str) -> Vec<Backup> {
        let Ok(rd) = std::fs::read_dir(folder) else { return Vec::new() };
        let mut out = Vec::new();
        for e in rd.flatten() {
            let path = e.path();
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if stem.ends_with(".saving") || path.extension().is_some_and(|x| x == "tmp") {
                continue;
            }
            let kind = [BackupKind::Autosave, BackupKind::BeforeSave, BackupKind::Rescue]
                .into_iter()
                .find(|k| stem.contains(&format!(" {}", k.tag())));
            let (Some(kind), Ok(meta)) = (kind, e.metadata()) else { continue };
            if !meta.is_file() {
                continue;
            }
            out.push(Backup { path, name: name.to_string(), kind, time: meta.modified().unwrap_or(UNIX_EPOCH), bytes: meta.len() });
        }
        out
    }

    fn prune(&self, folder: &Path, kind: BackupKind) {
        let mut list: Vec<Backup> = Self::entries(folder, "").into_iter().filter(|b| b.kind == kind).collect();
        list.sort_by(|a, b| b.time.cmp(&a.time).then(b.path.cmp(&a.path)));
        for b in list.into_iter().skip(self.keep.max(1)) {
            let _ = std::fs::remove_file(b.path);
        }
    }

    /// Every backup, newest first.
    pub fn list(&self) -> Vec<Backup> {
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                if e.path().is_dir() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    out.extend(Self::entries(&e.path(), &name));
                }
            }
        }
        out.sort_by(|a, b| b.time.cmp(&a.time).then(b.path.cmp(&a.path)));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::{AssetRef, Edge, IconInstance, WallWindow, WindowAlign};

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bm-safety-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn sample() -> Map {
        let mut m = Map::new(6, 5, Some(AssetRef { path: "sand.png".into(), content: None, turn: Default::default() }));
        let t = m.terrain_index(AssetRef { path: "stone.png".into(), content: None, turn: Default::default() });
        let i = m.icon_index(AssetRef { path: "tree.png".into(), content: None, turn: Default::default() });
        let p = &mut m.planes[0];
        p.set_floor(1, 1, t);
        p.set_elevation(2, 2, 3);
        p.set_wall(Edge::V { x: 2, y: 1 }, t);
        p.set_window(Edge::V { x: 2, y: 1 }, Some(WallWindow::on(Edge::V { x: 2, y: 1 }, WindowAlign::Middle, 0.5)));
        p.icons.push(IconInstance {
            icon: i, x: 2.5, y: 2.5, angle: 0.0, scale: 1.0, mirror_x: false, mirror_y: false, above_walls: true, glow: true,
            layer: 0, chance: 100, id: 0, link: None, opacity: 1.0, on_walls: false, under_grid: false, stretch_x: 1.0, stretch_y: 1.0,
        });
        m
    }

    /// Every square, wall and icon of the map can be looked at without a crash.
    fn touch_everything(m: &Map) {
        for p in &m.planes {
            for y in 0..p.height {
                for x in 0..p.width {
                    let t = p.floor_at(x, y);
                    assert!(t == NONE || (t as usize) < m.terrain_palette.len());
                    let _ = (p.elevation_at(x, y), p.solid_at(x, y));
                }
            }
            for y in 0..=p.height {
                for x in 0..=p.width {
                    for e in [Edge::V { x, y }, Edge::H { x, y }] {
                        let _ = (p.wall(e), p.wall_height(e), p.slope(e), p.window(e));
                    }
                }
            }
            for ic in &p.icons {
                assert!((ic.icon as usize) < m.icon_palette.len());
                assert!(ic.x.is_finite() && ic.scale > 0.0);
            }
            let _ = p.patch_labels();
        }
        // And it saves to something that loads again.
        let text = m.to_json();
        let (back, notes) = Map::load(&text).expect("a repaired map saves and loads");
        assert!(notes.is_empty(), "a repaired map needs no more repairs: {notes:?}");
        assert_eq!(back.planes.len(), m.planes.len());
    }

    #[test]
    fn healthy_maps_load_without_notes() {
        let m = sample();
        let (back, notes) = Map::load(&m.to_json()).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(back, m);
    }

    #[test]
    fn damaged_maps_are_repaired() {
        let mut m = sample();
        let p = &mut m.planes[0];
        p.floor.truncate(7);
        p.elevation.push(9);
        p.walls_h.clear();
        p.solid = vec![true; 3];
        p.slopes_v = vec![true; 2];
        p.floor[0] = 40; // terrain that does not exist
        p.elevation[3] = 100;
        p.icons[0].angle = f32::NAN;
        p.icons.push(IconInstance { icon: 9, ..p.icons[0].clone() });
        p.icons.push(IconInstance { x: f32::INFINITY, ..p.icons[0].clone() });
        p.windows.push(WallWindow::on(Edge::H { x: 50, y: 50 }, WindowAlign::Start, 0.5));
        let mut text = m.to_json();
        // NaN and infinity are written as null, which a map cannot hold: that is a damaged file too.
        assert!(Map::load(&text).is_err() || text.contains("null"));
        text = text.replace("null", "0");
        let (fixed, notes) = Map::load(&text).expect("damaged sizes are repaired, not refused");
        assert!(!notes.is_empty());
        touch_everything(&fixed);
        // Repair in memory too (as before saving), including the non-finite numbers.
        let notes = m.repair();
        assert!(notes.iter().any(|n| n.contains("floor")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("icons")), "{notes:?}");
        touch_everything(&m);
        assert_eq!(m.planes[0].floor_at(0, 0), NONE);
        assert_eq!(m.planes[0].elevation_at(3, 0), MAX_ELEVATION);
    }

    #[test]
    fn absurd_sizes_and_empty_maps_are_repaired() {
        let mut m = sample();
        m.planes[0].width = 0;
        m.planes.push(Plane { width: 100_000, height: 100_000, ..m.planes[0].clone() });
        m.repair();
        touch_everything(&m);
        assert!(m.planes[1].width <= MAX_SIDE);
        let mut empty = sample();
        empty.planes.clear();
        empty.repair();
        touch_everything(&empty);
    }

    #[test]
    fn newer_or_unreadable_files_are_refused_cleanly() {
        let mut m = sample();
        m.version = 99;
        assert!(Map::load(&m.to_json()).unwrap_err().contains("newer"));
        for junk in ["", "{", "null", "[]", "{\"version\":1}", "not json at all", "\u{0}\u{1}"] {
            assert!(Map::load(junk).is_err(), "{junk:?}");
            assert!(Scheme::load(junk).is_err(), "{junk:?}");
        }
    }

    /// Random damage to a saved map never crashes loading or using it.
    #[test]
    fn randomly_damaged_files_never_crash() {
        let good = sample().to_json().into_bytes();
        let mut seed = 0x1234_5678_9abc_def0_u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut loaded = 0;
        for _ in 0..3000 {
            let mut b = good.clone();
            for _ in 0..(1 + next() % 4) {
                let i = (next() % b.len() as u64) as usize;
                match next() % 4 {
                    0 => b[i] = b"0123456789,[]{}\"-.e"[(next() % 19) as usize],
                    1 => {
                        b.remove(i);
                    }
                    2 => b.truncate(i),
                    _ => b.insert(i, b"0123456789"[(next() % 10) as usize]),
                }
                if b.is_empty() {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&b);
            if let Ok((m, _)) = Map::load(&text) {
                touch_everything(&m);
                loaded += 1;
            }
        }
        assert!(loaded > 50, "only {loaded} damaged files were readable at all");
    }

    #[test]
    fn schemes_are_repaired_too() {
        let mut room = sample();
        room.planes[0].floor.truncate(3);
        let mut s = Scheme {
            version: 1,
            key_names: Default::default(),
            rooms: vec![crate::scheme::Room {
                name: "Hall".into(),
                rarity: crate::scheme::Rarity::Common,
                unique: false,
                rotate: true,
                map: room,
                markers: vec![crate::scheme::Marker { x: 99, y: 0, kind: crate::scheme::MarkerKind::Blocked, number: 0 }],
            }],
        };
        let text = serde_json::to_string(&s).unwrap();
        let (fixed, notes) = Scheme::load(&text).unwrap();
        assert!(notes.iter().any(|n| n.contains("Hall")), "{notes:?}");
        assert!(fixed.rooms[0].markers.is_empty());
        touch_everything(&fixed.rooms[0].map);
        assert!(!s.repair().is_empty());
    }

    #[test]
    fn a_failed_save_leaves_the_old_file_untouched() {
        let d = tmpdir("save");
        let f = d.join("map.bmap");
        std::fs::write(&f, b"old contents").unwrap();
        // The check refuses the data: nothing is written.
        let r = write_verified(&f, b"new", |_| Err("broken".into()));
        assert!(r.is_err());
        assert_eq!(std::fs::read(&f).unwrap(), b"old contents");
        // Writing into a folder that does not exist fails cleanly too.
        assert!(write_verified(&d.join("missing/map.bmap"), b"new", |_| Ok(())).is_err());
        // A leftover temporary file from an earlier crash does not get in the way.
        std::fs::write(d.join("map.bmap.saving.tmp"), b"half a fi").unwrap();
        write_verified(&f, b"new contents", |_| Ok(())).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new contents");
        assert!(!d.join("map.bmap.saving.tmp").exists());
        // A real map: the check reads it back.
        let m = sample();
        let data = m.to_json();
        write_verified(&f, data.as_bytes(), |b| check_map(b, &m)).unwrap();
        assert!(write_verified(&f, b"{\"version\":2}", |b| check_map(b, &m)).is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), data);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn backups_are_kept_and_pruned() {
        let d = tmpdir("backups");
        let b = Backups { dir: d.clone(), keep: 3 };
        for k in 0..5 {
            b.store("My map: v2?", BackupKind::Autosave, "bmap", format!("{k}").as_bytes()).unwrap();
        }
        b.store("My map: v2?", BackupKind::BeforeSave, "bmap", b"old").unwrap();
        b.store("", BackupKind::Rescue, "bmscheme", b"s").unwrap();
        let list = b.list();
        let autos: Vec<_> = list.iter().filter(|x| x.kind == BackupKind::Autosave).collect();
        assert_eq!(autos.len(), 3, "only the newest 3 autosaves are kept");
        // The newest is kept: "4" was stored last.
        let newest = autos.iter().map(|x| std::fs::read_to_string(&x.path).unwrap()).max().unwrap();
        assert_eq!(newest, "4");
        assert_eq!(list.iter().filter(|x| x.kind == BackupKind::BeforeSave).count(), 1);
        assert!(list.iter().any(|x| x.name == "untitled" && x.kind == BackupKind::Rescue));
        assert!(list.iter().all(|x| !x.name.contains(':') && !x.name.contains('?')));
        // Copying a file that is not there is not an error.
        assert_eq!(b.store_file("x", BackupKind::BeforeSave, &d.join("nope.bmap")).unwrap(), None);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn stamps_are_dates() {
        assert_eq!(stamp(UNIX_EPOCH), "1970-01-01 00-00-00");
        assert_eq!(stamp(UNIX_EPOCH + std::time::Duration::from_secs(1_798_761_600 + 3661)), "2027-01-01 01-01-01");
    }
}
