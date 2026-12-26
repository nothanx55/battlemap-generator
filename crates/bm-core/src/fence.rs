//! Fences: walls drawn from pictures of their own instead of a wall texture.
//!
//! A fence is a folder in the terrain library holding:
//! - `fence_strip.png` (or `fence_strip_4sq.png`: 4 squares long): the fence running left to
//!   right, repeating seamlessly, its middle row on the wall's line. This is the file the
//!   library lists (under the folder's name), so it is picked like any wall texture.
//! - `fence_strip_v.png` / `fence_strip_v_4sq.png` (optional): the fence running top to bottom
//!   (for pictures lit from one side). Without it the strip is turned.
//! - Joint pieces (optional), named by the directions their arms point in, in the order N, E,
//!   S, W: `fence_ES.png` (a corner with arms to the right and down), `fence_NESW.png` (a
//!   cross), `fence_E.png` (an end, its arm to the right)... Each is centred on the joint.
//!   Missing ones are made by turning one with the same shape.
//!
//! All pictures of a fence have the same number of pixels per square (taken from the strip).

use std::path::{Path, PathBuf};

/// Directions of a joint's arms (bits).
pub const N: u8 = 1;
pub const E: u8 = 2;
pub const S: u8 = 4;
pub const W: u8 = 8;

/// The arms after turning a quarter clockwise (N becomes E...).
pub fn turn_arms(m: u8) -> u8 {
    ((m << 1) | (m >> 3)) & 15
}

/// "fence_strip_4sq" -> Some(4.0); "fence_strip" -> Some(1.0); anything else -> None.
fn strip_len(stem: &str, prefix: &str) -> Option<f32> {
    let s = stem.to_ascii_lowercase();
    let rest = s.strip_prefix(prefix)?;
    if rest.is_empty() {
        return Some(1.0);
    }
    let n = rest.strip_prefix('_')?.strip_suffix("sq")?;
    n.parse::<f32>().ok().filter(|&v| v > 0.0 && v <= 64.0)
}

/// Is this library file (its path) a fence's main strip?
pub fn is_strip_path(rel_path: &str) -> bool {
    let name = rel_path.rsplit('/').next().unwrap_or("");
    is_strip(name.rsplit_once('.').map_or(name, |s| s.0))
}

/// Is this file (by its name without extension) a fence's main strip, the one the library lists?
pub fn is_strip(stem: &str) -> bool {
    !stem.to_ascii_lowercase().starts_with("fence_strip_v") && strip_len(stem, "fence_strip").is_some()
}

/// Is this file one of a fence's other pictures (not listed in the library on its own)?
pub fn is_part(stem: &str) -> bool {
    let s = stem.to_ascii_lowercase();
    s.starts_with("fence_") && !is_strip(stem)
}

/// The arms of a joint piece from its name ("fence_ES" -> E | S).
pub fn joint_arms(stem: &str) -> Option<u8> {
    let s = stem.strip_prefix("fence_").or_else(|| stem.strip_prefix("Fence_"))?;
    if s.is_empty() {
        return None;
    }
    let mut m = 0;
    for c in s.chars() {
        m |= match c.to_ascii_uppercase() {
            'N' => N,
            'E' => E,
            'S' => S,
            'W' => W,
            _ => return None,
        };
    }
    Some(m)
}

/// The pictures of one fence, found next to its strip.
#[derive(Clone, Debug, Default)]
pub struct FenceParts {
    /// Pixels per square, from the strip's length.
    pub px_per_square: f32,
    /// Strip: squares along, squares across.
    pub strip: (f32, f32),
    pub strip_v: Option<(PathBuf, f32, f32)>,
    /// Joint pieces: arms, file, size in squares.
    pub joints: Vec<(u8, PathBuf, f32)>,
    /// How far the solid part of the strip reaches either side of the line, in squares (for its
    /// shadow).
    pub solid_half: f32,
}

fn dims(p: &Path) -> Option<(u32, u32)> {
    image::image_dimensions(p).ok()
}

/// Reads the fence whose strip is `strip` (None if it is not one, or cannot be read).
pub fn read(strip: &Path) -> Option<FenceParts> {
    let stem = strip.file_stem()?.to_string_lossy().into_owned();
    if !is_strip(&stem) {
        return None;
    }
    let len = strip_len(&stem, "fence_strip")?;
    let img = image::open(strip).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let px = w as f32 / len;
    // Rows whose pixels are mostly solid.
    let solid_rows = (0..h).filter(|&y| (0..w).filter(|&x| img.get_pixel(x, y)[3] > 160).count() as f32 > 0.5 * w as f32).collect::<Vec<_>>();
    let solid_half = match (solid_rows.first(), solid_rows.last()) {
        (Some(&a), Some(&b)) => ((h as f32 / 2.0 - a as f32).max(b as f32 + 1.0 - h as f32 / 2.0) / px).max(0.02),
        _ => 0.05,
    };
    let mut parts = FenceParts { px_per_square: px, strip: (len, h as f32 / px), solid_half, ..Default::default() };
    let dir = strip.parent()?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
    files.sort();
    for f in files {
        let ext = f.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        if !matches!(ext.as_str(), "png" | "webp" | "tga" | "jpg" | "jpeg") {
            continue;
        }
        let Some(s) = f.file_stem().map(|s| s.to_string_lossy().into_owned()) else { continue };
        if let Some(l) = strip_len(&s, "fence_strip_v") {
            if let Some((vw, _)) = dims(&f) {
                parts.strip_v = Some((f.clone(), l, vw as f32 / px));
            }
        } else if let Some(m) = joint_arms(&s) {
            if let Some((jw, _)) = dims(&f) {
                if !parts.joints.iter().any(|j| j.0 == m) {
                    parts.joints.push((m, f.clone(), jw as f32 / px));
                }
            }
        }
    }
    Some(parts)
}

/// The joint piece to draw for arms `want`: its index in `have` and how many quarter turns
/// (clockwise) it takes, preferring one drawn that way (so its light falls right).
pub fn pick_joint(have: &[u8], want: u8) -> Option<(usize, u8)> {
    if let Some(i) = have.iter().position(|&m| m == want) {
        return Some((i, 0));
    }
    for (i, &m) in have.iter().enumerate() {
        let mut t = m;
        for k in 1..4 {
            t = turn_arms(t);
            if t == want {
                return Some((i, k));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(is_strip("fence_strip_4sq"));
        assert!(is_strip("fence_strip"));
        assert!(!is_strip("fence_strip_v_4sq"));
        assert!(is_part("fence_strip_v_4sq"));
        assert!(is_part("fence_ES"));
        assert!(!is_part("Stone"));
        assert_eq!(joint_arms("fence_ES"), Some(E | S));
        assert_eq!(joint_arms("fence_NESW"), Some(15));
        assert_eq!(joint_arms("fence_strip"), None);
        assert_eq!(strip_len("fence_strip_2sq", "fence_strip"), Some(2.0));
    }

    #[test]
    fn joints_turn_to_fit() {
        // Only a corner with arms E and S: the other corners turn it.
        let have = [E | S];
        assert_eq!(pick_joint(&have, E | S), Some((0, 0)));
        assert_eq!(pick_joint(&have, S | W), Some((0, 1)));
        assert_eq!(pick_joint(&have, N | W), Some((0, 2)));
        assert_eq!(pick_joint(&have, N | E), Some((0, 3)));
        assert_eq!(pick_joint(&have, N | S), None);
    }
}
