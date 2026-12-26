//! Scanning library folders for assets, on background threads.

use crate::assets::*;
use crossbeam_channel::{unbounded, Receiver};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RootKind {
    /// Files under a folder named `terrain` (or `Terrains`, `Textures`...) are terrains, under
    /// `icons` (or `Objects`...) are icons. The library folder itself may be such a folder.
    #[default]
    Auto,
    Terrain,
    Icons,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryRoot {
    pub path: PathBuf,
    pub kind: RootKind,
}

pub enum ScanEvent {
    Found(Vec<Asset>),
    /// Scan finished for this root; the number is how many assets were found.
    RootDone(usize, usize),
}

const EXTS: [&str; 5] = ["png", "tga", "jpg", "jpeg", "webp"];
const BATCH: usize = 512;

/// Starts scanning all roots in the background. Results arrive in batches.
pub fn scan(roots: Vec<LibraryRoot>) -> Receiver<ScanEvent> {
    let (tx, rx) = unbounded();
    std::thread::spawn(move || {
        for (ri, root) in roots.iter().enumerate() {
            let mut batch = Vec::with_capacity(BATCH);
            let mut count = 0;
            for entry in walkdir::WalkDir::new(&root.path).follow_links(true).into_iter().flatten() {
                if !entry.file_type().is_file() {
                    continue;
                }
                if let Some(a) = asset_from_path(ri, root, entry.path()) {
                    batch.push(a);
                    count += 1;
                    if batch.len() == BATCH && tx.send(ScanEvent::Found(std::mem::take(&mut batch))).is_err() {
                        return;
                    }
                }
            }
            if !batch.is_empty() {
                let _ = tx.send(ScanEvent::Found(batch));
            }
            let _ = tx.send(ScanEvent::RootDone(ri, count));
        }
    });
    rx
}

/// What a folder's name says its images are: "terrain", "terrains", "textures", "tiles" hold
/// terrain; "icons", "objects", "props", "tokens" hold icons (any letter case).
pub fn folder_kind(name: &str) -> Option<AssetKind> {
    match name.trim().to_ascii_lowercase().as_str() {
        "terrain" | "terrains" | "texture" | "textures" | "tiles" => Some(AssetKind::Terrain),
        "icon" | "icons" | "object" | "objects" | "props" | "tokens" => Some(AssetKind::Icon),
        _ => None,
    }
}

fn asset_from_path(ri: usize, root: &LibraryRoot, path: &Path) -> Option<Asset> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if !EXTS.contains(&ext.as_str()) {
        return None;
    }
    let rel = path.strip_prefix(&root.path).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let dirs = &parts[..parts.len() - 1];
    // Work out the kind, and where the category path starts.
    let (kind, cat_start) = match root.kind {
        RootKind::Terrain => (AssetKind::Terrain, 0),
        RootKind::Icons => (AssetKind::Icon, 0),
        RootKind::Auto => match dirs.iter().enumerate().find_map(|(i, d)| folder_kind(d).map(|k| (k, i + 1))) {
            Some(found) => found,
            // The library folder itself may be the terrain or icons folder.
            None => (root.path.file_name().and_then(|n| folder_kind(&n.to_string_lossy()))?, 0),
        },
    };
    let stem = path.file_stem()?.to_string_lossy();
    // A fence's pictures: only its strip is listed, under the fence folder's name.
    let fence_name = (kind == AssetKind::Terrain && crate::fence::is_strip(&stem)).then(|| dirs.last().cloned()).flatten();
    if kind == AssetKind::Terrain && crate::fence::is_part(&stem) {
        return None;
    }
    let (display, codes) = split_legacy_codes(&stem);
    let attrs = match kind {
        AssetKind::Terrain => Attrs::Terrain(terrain_attrs_from_codes(codes)),
        AssetKind::Icon => Attrs::Icon(icon_attrs_from_name(display, codes)),
    };
    let meta = std::fs::metadata(path).ok()?;
    Some(Asset {
        kind,
        root: ri,
        rel_path: parts.join("/"),
        name: fence_name.clone().unwrap_or_else(|| clean_display_name(display)),
        // A fence's own folder is the fence itself: list it in the folder around it.
        category: dirs.get(cat_start..dirs.len() - fence_name.is_some() as usize).unwrap_or(&[]).join("/"),
        file_size: meta.len(),
        modified: meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()),
        attrs,
    })
}

/// Full path of an asset on disk.
pub fn asset_path(roots: &[LibraryRoot], a: &Asset) -> PathBuf {
    let mut p = roots[a.root].path.clone();
    for part in a.rel_path.split('/') {
        p.push(part);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_terrain_and_icons() {
        let dir = std::env::temp_dir().join(format!("bm-scan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("terrain/(A) Floors")).unwrap();
        std::fs::create_dir_all(dir.join("icons/Trees/Big")).unwrap();
        std::fs::write(dir.join("terrain/(A) Floors/Stone__w4.png"), b"x").unwrap();
        std::fs::write(dir.join("icons/Trees/Big/Oak 3x3[tree].png"), b"x").unwrap();
        std::fs::write(dir.join("icons/readme.txt"), b"x").unwrap();
        let rx = scan(vec![LibraryRoot { path: dir.clone(), kind: RootKind::Auto }]);
        let mut found = Vec::new();
        for ev in rx {
            if let ScanEvent::Found(v) = ev {
                found.extend(v);
            }
        }
        found.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        assert_eq!(found.len(), 2);
        let icon = &found[0];
        assert_eq!(icon.kind, AssetKind::Icon);
        assert_eq!(icon.category, "Trees/Big");
        assert_eq!(icon.name, "Oak 3x3");
        let t = &found[1];
        assert_eq!(t.category, "(A) Floors");
        assert_eq!(t.name, "Stone");
        assert!(matches!(&t.attrs, Attrs::Terrain(a) if a.wall && a.straightness == 4.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fence_is_listed_once_under_its_folder_name() {
        let dir = std::env::temp_dir().join(format!("bm-scan-fence-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("terrain/Fences/Wicker fence")).unwrap();
        for f in ["fence_strip_2sq.png", "fence_strip_v_2sq.png", "fence_ES.png", "fence_NESW.png"] {
            std::fs::write(dir.join("terrain/Fences/Wicker fence").join(f), b"x").unwrap();
        }
        let rx = scan(vec![LibraryRoot { path: dir.clone(), kind: RootKind::Auto }]);
        let mut found = Vec::new();
        for ev in rx {
            if let ScanEvent::Found(v) = ev {
                found.extend(v);
            }
        }
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Wicker fence");
        assert_eq!(found[0].rel_path, "terrain/Fences/Wicker fence/fence_strip_2sq.png");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_fences_with_the_same_file_names_are_told_apart_in_maps() {
        let dir = std::env::temp_dir().join(format!("bm-scan-fences-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for f in ["Wicker fence", "Roofed fence"] {
            std::fs::create_dir_all(dir.join("terrain/Fences").join(f)).unwrap();
            std::fs::write(dir.join("terrain/Fences").join(f).join("fence_strip_2sq.png"), b"x").unwrap();
        }
        let mut found = Vec::new();
        for ev in scan(vec![LibraryRoot { path: dir.clone(), kind: RootKind::Auto }]) {
            if let ScanEvent::Found(v) = ev {
                found.extend(v);
            }
        }
        assert_eq!(found.len(), 2);
        let refs: Vec<String> = found.iter().map(|a| asset_ref(a).path).collect();
        assert_ne!(refs[0], refs[1]);
        let ix = AssetIndex::build(&found);
        for (i, a) in found.iter().enumerate() {
            assert_eq!(ix.find(AssetKind::Terrain, &asset_ref(a)), Some(i as u32));
            // Saved before the fence folder was moved elsewhere: found by its folder's name.
            let moved = crate::map::AssetRef { path: format!("Old place/{}/fence_strip_2sq.png", a.name), content: None, turn: Default::default() };
            assert_eq!(ix.find(AssetKind::Terrain, &moved), Some(i as u32), "{}", a.name);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_names_in_other_spellings() {
        let dir = std::env::temp_dir().join(format!("bm-scan-test2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Resources/Terrains/Stone")).unwrap();
        std::fs::create_dir_all(dir.join("Resources/Icons")).unwrap();
        std::fs::write(dir.join("Resources/Terrains/Stone/Flags.png"), b"x").unwrap();
        std::fs::write(dir.join("Resources/Icons/Barrel.png"), b"x").unwrap();
        let count = |root: std::path::PathBuf| {
            let mut found = Vec::new();
            for ev in scan(vec![LibraryRoot { path: root, kind: RootKind::Auto }]) {
                if let ScanEvent::Found(v) = ev {
                    found.extend(v);
                }
            }
            found.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
            found
        };
        let all = count(dir.clone());
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].kind, AssetKind::Terrain);
        assert_eq!(all[1].category, "Stone");
        // The terrain folder chosen directly as a library folder.
        let t = count(dir.join("Resources/Terrains"));
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].kind, t[0].category.as_str()), (AssetKind::Terrain, "Stone"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The library-relative reference stored in map files: `category/file.png` (for a fence,
/// whose files all have the same names, `category/fence folder/file.png`).
pub fn asset_ref(a: &Asset) -> crate::map::AssetRef {
    let mut parts = a.rel_path.rsplit('/');
    let file = parts.next().unwrap_or(&a.rel_path);
    let file = match parts.next() {
        Some(folder) if crate::fence::is_strip_path(&a.rel_path) => format!("{folder}/{file}"),
        _ => file.to_string(),
    };
    let path = if a.category.is_empty() { file } else { format!("{}/{}", a.category, file) };
    crate::map::AssetRef { path, content: None, turn: Default::default() }
}

/// Finds assets for map references: by exact library-relative path first, then by
/// file name (so maps still work after files are moved to another folder).
#[derive(Default)]
pub struct AssetIndex {
    by_path: std::collections::HashMap<(AssetKind, String), u32>,
    by_stem: std::collections::HashMap<(AssetKind, String), u32>,
    /// Lower-case stems in sorted order, for names stored cut short.
    sorted: Vec<(AssetKind, String, u32)>,
}

/// Floorplan Generator keeps at most this many characters of an icon's name.
const CUT_NAME_LEN: usize = 47;

impl AssetIndex {
    pub fn build(assets: &[Asset]) -> Self {
        let mut ix = Self::default();
        for (i, a) in assets.iter().enumerate() {
            let r = asset_ref(a);
            ix.by_stem.entry((a.kind, r.lookup_name().to_lowercase())).or_insert(i as u32);
            ix.by_path.entry((a.kind, r.path.to_lowercase())).or_insert(i as u32);
            ix.sorted.push((a.kind, r.file_stem().to_lowercase(), i as u32));
        }
        ix.sorted.sort();
        ix
    }

    pub fn find(&self, kind: AssetKind, r: &crate::map::AssetRef) -> Option<u32> {
        self.by_path
            .get(&(kind, r.path.to_lowercase()))
            .or_else(|| self.by_stem.get(&(kind, r.lookup_name().to_lowercase())))
            .copied()
            .or_else(|| self.find_cut_name(kind, &r.file_stem().to_lowercase()))
    }

    /// A name that was cut short when saved: the first library file whose name starts with it.
    fn find_cut_name(&self, kind: AssetKind, stem: &str) -> Option<u32> {
        if stem.chars().count() < CUT_NAME_LEN {
            return None;
        }
        let start = self.sorted.partition_point(|(k, s, _)| (*k, s.as_str()) < (kind, stem));
        self.sorted[start..].iter().take_while(|(k, s, _)| *k == kind && s.starts_with(stem)).map(|e| e.2).next()
    }
}
