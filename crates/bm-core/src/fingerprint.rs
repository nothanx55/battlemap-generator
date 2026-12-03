//! Floorplan Generator's content fingerprint of a picture file, and finding library pictures
//! by it (so maps still find icons that were renamed or moved since they were made).

use crate::assets::{Asset, AssetKind};
use crate::library::{asset_path, LibraryRoot};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The fingerprint Floorplan Generator stores for each placed icon. It depends only on the
/// file's bytes.
pub fn fingerprint(mut r: impl Read) -> std::io::Result<u32> {
    let mut buf = vec![0u8; 1 << 16];
    let (mut h, mut i) = (0u32, 0u32);
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            return Ok(h);
        }
        for &x in &buf[..n] {
            i = i.wrapping_add(1);
            let x = x as u32;
            h = h.rotate_left(6) ^ x;
            h = h.wrapping_add((x + 1).wrapping_mul(i) << 8);
        }
    }
}

/// Fingerprints already worked out, kept in a file so each picture is read only once.
#[derive(Default, Serialize, Deserialize)]
pub struct FingerprintCache {
    /// Full path -> (file size, modified time, fingerprint).
    entries: HashMap<String, (u64, u64, u32)>,
}

impl FingerprintCache {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(b) = serde_json::to_vec(self) {
            let _ = std::fs::write(path, b);
        }
    }
}

/// Library icons whose fingerprint is one of `wanted`: fingerprint -> asset index.
/// `done` counts the icons checked so far (for a progress display).
pub fn find_icons(
    assets: &[Asset],
    roots: &[LibraryRoot],
    wanted: &HashSet<u32>,
    cache_file: &Path,
    done: &AtomicUsize,
) -> HashMap<u32, u32> {
    let cache = FingerprintCache::load(cache_file);
    let found: Vec<(String, (u64, u64, u32), u32)> = assets
        .par_iter()
        .enumerate()
        .filter(|(_, a)| a.kind == AssetKind::Icon)
        .filter_map(|(id, a)| {
            let path: PathBuf = asset_path(roots, a);
            let key = path.to_string_lossy().into_owned();
            let hash = match cache.entries.get(&key) {
                Some(&(size, modified, h)) if size == a.file_size && modified == a.modified => h,
                _ => std::fs::File::open(&path).and_then(|f| fingerprint(std::io::BufReader::new(f))).ok()?,
            };
            done.fetch_add(1, Ordering::Relaxed);
            Some((key, (a.file_size, a.modified, hash), id as u32))
        })
        .collect();
    let mut cache = cache;
    let mut out = HashMap::new();
    for (key, entry, id) in found {
        if wanted.contains(&entry.2) {
            out.entry(entry.2).or_insert(id);
        }
        cache.entries.insert(key, entry);
    }
    cache.save(cache_file);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_reference_formula() {
        // Same steps as research/illf.py, written out for a short input.
        let data = b"\x89PNG\r\n";
        let mut h: u32 = 0;
        for (i, &x) in data.iter().enumerate() {
            h = (h << 6) | (h >> 26);
            h ^= x as u32;
            h = h.wrapping_add(((x as u32 + 1) * (i as u32 + 1)) << 8);
        }
        assert_eq!(fingerprint(&data[..]).unwrap(), h);
    }

    /// Checks the fingerprints stored in sample maps against the icon files, when available.
    #[test]
    fn sample_icons_match() {
        let (Ok(map), Ok(icons)) = (std::env::var("ILLF_MAP"), std::env::var("ILLF_ICONS")) else { return };
        let (m, _) = crate::illf::import(&std::fs::read(map).unwrap()).unwrap();
        let mut by_stem = HashMap::new();
        for e in walkdir::WalkDir::new(icons).into_iter().flatten() {
            if let Some(s) = e.path().file_stem() {
                by_stem.insert(s.to_string_lossy().to_lowercase(), e.path().to_path_buf());
            }
        }
        let mut checked = 0;
        for r in &m.icon_palette {
            if let (Some(c), Some(p)) = (r.content, by_stem.get(&r.file_stem().to_lowercase())) {
                assert_eq!(fingerprint(std::fs::File::open(p).unwrap()).unwrap(), c, "{}", r.path);
                checked += 1;
            }
        }
        assert!(checked > 0);
    }
}
