//! Packed maps: one zip with a map, every picture it uses and those pictures' settings, so a
//! map can be sent to someone (or kept) with everything needed to open it as it looks.
//!
//! Inside the zip:
//! - the map (`<name>.bmap`);
//! - `Library/Terrain/...` and `Library/Icons/...`: the pictures (whole folders for fences,
//!   which are made of several pictures), in their library folders;
//! - `pack.json`: the pictures' settings (edges, blend, px per square, fence size, rules...).
//!
//! Opening a packed map unpacks it into a folder beside the zip, adds its `Library` folder to
//! the library, takes over the settings of pictures that have none yet, and opens the map.

use bm_core::assets::Attrs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The settings file inside a pack.
#[derive(Serialize, Deserialize, Default)]
pub struct PackInfo {
    pub format: u32,
    /// The map's file name inside the pack.
    pub map: String,
    /// Picture settings, keyed by the picture's path inside `Library` (as `Terrain/...`).
    /// Border rules name other pictures as `pack:` + their path inside `Library`.
    pub overrides: BTreeMap<String, Attrs>,
}

/// A picture to pack: where it is, and its path inside `Library`.
pub struct Item {
    pub src: PathBuf,
    pub dest: String,
}

/// The rule prefix for pictures inside the pack.
pub const PACK_KEY: &str = "pack:";

/// A picture's path inside `Library`: its library-relative path under `Terrain` or `Icons`,
/// without a leading folder of that name (Floorplan Generator keeps terrain in `terrain/`).
pub fn dest_of(terrain: bool, rel_path: &str) -> String {
    let top = if terrain { "Terrain" } else { "Icons" };
    let rel = match rel_path.split_once('/') {
        Some((first, rest)) if first.eq_ignore_ascii_case(top) || first.eq_ignore_ascii_case(if terrain { "terrains" } else { "objects" }) => rest,
        _ => rel_path,
    };
    format!("{top}/{rel}")
}

/// Writes the pack. Returns how many pictures went in.
pub fn write(zip_path: &Path, map_name: &str, map_json: &str, items: &[Item], info: &PackInfo) -> Result<usize, String> {
    let tmp = zip_path.with_extension("zip.part");
    let file = std::fs::File::create(&tmp).map_err(|e| format!("Could not write {}: {e}", tmp.display()))?;
    let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(file));
    let text = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    // Pictures are compressed already.
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).large_file(true);
    let err = |e: &dyn std::fmt::Display| format!("Could not write the pack: {e}");
    zip.start_file(map_name, text).map_err(|e| err(&e))?;
    zip.write_all(map_json.as_bytes()).map_err(|e| err(&e))?;
    zip.start_file("pack.json", text).map_err(|e| err(&e))?;
    zip.write_all(serde_json::to_string_pretty(info).map_err(|e| err(&e))?.as_bytes()).map_err(|e| err(&e))?;
    let mut done = std::collections::HashSet::new();
    let mut count = 0;
    for it in items {
        if !done.insert(it.dest.to_lowercase()) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&it.src) else { continue };
        zip.start_file(format!("Library/{}", it.dest), stored).map_err(|e| err(&e))?;
        zip.write_all(&bytes).map_err(|e| err(&e))?;
        count += 1;
    }
    zip.finish().map_err(|e| err(&e))?.flush().map_err(|e| err(&e))?;
    std::fs::rename(&tmp, zip_path).map_err(|e| format!("Could not write {}: {e}", zip_path.display()))?;
    Ok(count)
}

/// Is this zip a packed map?
pub fn is_pack(zip_path: &Path) -> bool {
    std::fs::File::open(zip_path).ok().and_then(|f| zip::ZipArchive::new(f).ok()).is_some_and(|mut z| z.by_name("pack.json").is_ok())
}

/// Unpacks a packed map into `dest` (made if needed; files already there are replaced).
/// Returns the pack's settings and the unpacked map's path.
pub fn unpack(zip_path: &Path, dest: &Path) -> Result<(PackInfo, PathBuf), String> {
    let file = std::fs::File::open(zip_path).map_err(|e| format!("Could not open {}: {e}", zip_path.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("{} is not a readable zip: {e}", zip_path.display()))?;
    let mut info: Option<PackInfo> = None;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| format!("Could not read the pack: {e}"))?;
        // Only paths that stay inside the folder (a damaged or hostile zip cannot write elsewhere).
        let Some(rel) = f.enclosed_name() else { continue };
        if f.is_dir() {
            continue;
        }
        if rel == Path::new("pack.json") {
            let mut s = String::new();
            f.read_to_string(&mut s).map_err(|e| format!("Could not read the pack: {e}"))?;
            info = Some(serde_json::from_str(&s).map_err(|e| format!("The pack's settings are damaged: {e}"))?);
            continue;
        }
        let out = dest.join(&rel);
        if let Some(dir) = out.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Could not make {}: {e}", dir.display()))?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| format!("Could not write {}: {e}", out.display()))?;
        std::io::copy(&mut f, &mut w).map_err(|e| format!("Could not write {}: {e}", out.display()))?;
    }
    let info = info.ok_or("This zip is not a packed map (it has no pack.json).")?;
    let map = dest.join(&info.map);
    if !map.is_file() {
        return Err(format!("The pack has no map file {}.", info.map));
    }
    Ok((info, map))
}

/// The folder a pack is unpacked into: beside the zip, named after it.
pub fn unpack_folder(zip_path: &Path) -> PathBuf {
    let stem = zip_path.file_stem().map_or("Packed map".into(), |s| s.to_string_lossy().into_owned());
    zip_path.with_file_name(stem)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_unpacks_into_its_map_pictures_and_settings() {
        let dir = std::env::temp_dir().join(format!("bm-pack-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pic = dir.join("stone.png");
        std::fs::write(&pic, b"not really a png").unwrap();
        let mut info = PackInfo { format: 1, map: "Hall.bmap".into(), ..Default::default() };
        info.overrides.insert("Terrain/Floors/stone.png".into(), Attrs::Terrain(Default::default()));
        let items = [Item { src: pic, dest: dest_of(true, "terrain/Floors/stone.png") }];
        let zip = dir.join("Hall.zip");
        assert_eq!(write(&zip, "Hall.bmap", "{}", &items, &info).unwrap(), 1);
        assert!(is_pack(&zip));
        let (back, map) = unpack(&zip, &unpack_folder(&zip)).unwrap();
        assert_eq!(map, dir.join("Hall").join("Hall.bmap"));
        assert!(dir.join("Hall/Library/Terrain/Floors/stone.png").is_file());
        assert!(back.overrides.contains_key("Terrain/Floors/stone.png"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pictures_go_under_terrain_or_icons_once() {
        assert_eq!(dest_of(true, "terrain/(A) Walls/x.png"), "Terrain/(A) Walls/x.png");
        assert_eq!(dest_of(true, "Fences/Wicker/fence_strip_4sq.png"), "Terrain/Fences/Wicker/fence_strip_4sq.png");
        assert_eq!(dest_of(false, "(A) Design/(H) Doors/door.png"), "Icons/(A) Design/(H) Doors/door.png");
    }
}
