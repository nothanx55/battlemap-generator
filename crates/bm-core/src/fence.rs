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
    /// The strip's own file.
    pub strip_path: PathBuf,
    /// Strip: squares along, squares across.
    pub strip: (f32, f32),
    pub strip_v: Option<(PathBuf, f32, f32)>,
    /// Joint pieces: arms, file, size in squares.
    pub joints: Vec<(u8, PathBuf, f32)>,
    /// How far the solid part of the strip reaches either side of the line, in squares (for its
    /// shadow).
    pub solid_half: f32,
    /// Round posts along the strip (where it bulges wider than its rail), for the shadow: how
    /// far along, radius, in squares. Left to right, then top to bottom.
    pub posts: Vec<(f32, f32)>,
    pub posts_v: Vec<(f32, f32)>,
}

/// Posts along a strip: runs of the picture, across its length, whose solid part is clearly
/// wider than usual. `along_x`: the strip runs left to right.
fn posts_of(img: &image::RgbaImage, along_x: bool, px: f32) -> Vec<(f32, f32)> {
    let (w, h) = img.dimensions();
    let (len, across) = if along_x { (w, h) } else { (h, w) };
    let width: Vec<u32> = (0..len)
        .map(|i| (0..across).filter(|&j| (if along_x { img.get_pixel(i, j) } else { img.get_pixel(j, i) })[3] > 160).count() as u32)
        .collect();
    let mut sorted = width.clone();
    sorted.sort_unstable();
    let usual = sorted[sorted.len() / 2];
    if usual == 0 {
        return Vec::new();
    }
    let wide = |v: u32| v as f32 >= usual as f32 * 1.35 && v >= usual + 4;
    let mut out = Vec::new();
    let mut i = 0;
    while i < len as usize {
        if !wide(width[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < len as usize && wide(width[i]) {
            i += 1;
        }
        let biggest = width[start..i].iter().copied().max().unwrap_or(0);
        // A run wider than it is long is a post, not a longer bulge.
        if (i - start) as u32 <= biggest + 4 {
            out.push((((start + i) as f32 / 2.0) / px, biggest as f32 / 2.0 / px));
        }
    }
    // A post cut in half by the picture's ends: one post, at the start.
    if out.len() >= 2 {
        let (first, last) = (out[0], out[out.len() - 1]);
        if first.0 * px < first.1 * px + 2.0 && last.0 * px > len as f32 - last.1 * px - 2.0 {
            out.pop();
            out[0] = (0.0, first.1.max(last.1));
        }
    }
    out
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
    let posts = posts_of(&img, true, px);
    let mut parts = FenceParts { px_per_square: px, strip_path: strip.to_path_buf(), strip: (len, h as f32 / px), solid_half, posts, ..Default::default() };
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
            if let Ok(v) = image::open(&f).map(|i| i.to_rgba8()) {
                parts.posts_v = posts_of(&v, false, px);
                parts.strip_v = Some((f.clone(), l, v.width() as f32 / px));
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


/// How far a joint piece's arms reach from the joint, in squares of the pictures (`size`: how
/// big the fence is drawn). Past that the strip takes over. Two joints one square apart meet
/// halfway, unless the solid part of the fence is wider than that.
pub fn arm_reach(solid_half: f32, piece_half: f32, size: f32, px_per_square: f32) -> f32 {
    (0.5 / size.max(0.01)).max(solid_half + 0.15).min(piece_half - 2.0 / px_per_square)
}

/// Where the cut from joint piece to strip may start: just past the solid crossing.
pub fn cut_start(solid_half: f32) -> f32 {
    solid_half + 0.04
}

/// A joint piece made to meet the strips without any fading: along each arm, a cut line that
/// runs where the two pictures differ least (through gaps between sticks, mostly), with the
/// joint piece before it and the strip, at the very spot of its pattern it will continue
/// from, after it. Past `reach` (and two pixels more) the arm is left empty: the strip itself
/// is drawn there, and the piece is drawn only up to `reach`.
pub struct Bake {
    pub joint: PathBuf,
    /// Quarter turns clockwise to turn the joint picture.
    pub turns: u8,
    /// The arms, after turning.
    pub arms: u8,
    pub strip: PathBuf,
    /// The top-to-bottom strip; None: the strip turned (its top facing left).
    pub strip_v: Option<PathBuf>,
    /// Where in the strips' pattern (pixels) the joint sits: across, down.
    pub phase: (u32, u32),
    /// Pixels from the joint: the cut starts past `from`, the arm ends at `reach`.
    pub from: f32,
    pub reach: f32,
}

pub fn bake(b: &Bake) -> Option<image::RgbaImage> {
    let mut joint = image::open(&b.joint).ok()?.to_rgba8();
    for _ in 0..b.turns % 4 {
        joint = image::imageops::rotate90(&joint);
    }
    let strip = image::open(&b.strip).ok()?.to_rgba8();
    let strip_v = match &b.strip_v {
        Some(p) => Some(image::open(p).ok()?.to_rgba8()),
        None => None,
    };
    Some(bake_images(&joint, &strip, strip_v.as_ref(), b.arms, b.phase, b.from, b.reach))
}

fn premul(p: image::Rgba<u8>) -> [f32; 4] {
    let a = p[3] as f32 / 255.0;
    [p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, p[3] as f32]
}

pub fn bake_images(joint: &image::RgbaImage, strip: &image::RgbaImage, strip_v: Option<&image::RgbaImage>, arms: u8, phase: (u32, u32), from: f32, reach: f32) -> image::RgbaImage {
    let mut out = joint.clone();
    let size = joint.width().min(joint.height()) as i64;
    let c = size / 2;
    let (from, reach) = (from.max(0.0).ceil() as i64, (reach.floor() as i64).min(c));
    if reach <= from + 2 {
        return out;
    }
    for (bit, dir) in [(N, 0u8), (E, 1), (S, 2), (W, 3)] {
        if arms & bit == 0 {
            continue;
        }
        let vertical = dir % 2 == 0;
        // The strip this arm continues into: its picture, its length along and width across, and
        // a way to read it at (along, across) in its own pixels.
        let (pic, turned) = match (vertical, strip_v) {
            (true, Some(v)) => (v, false),
            (true, None) => (strip, true),
            _ => (strip, false),
        };
        let (len, thick) = if vertical && !turned { (pic.height() as i64, pic.width() as i64) } else { (pic.width() as i64, pic.height() as i64) };
        let read = |along: i64, across: i64| -> image::Rgba<u8> {
            if across < 0 || across >= thick {
                return image::Rgba([0, 0, 0, 0]);
            }
            let along = along.rem_euclid(len);
            if vertical && !turned { *pic.get_pixel(across as u32, along as u32) } else { *pic.get_pixel(along as u32, across as u32) }
        };
        let ph = if vertical { phase.1 } else { phase.0 } as i64;
        // Arm pixel i (0 at the joint, growing outward) and j (across, from -thick/2): the
        // piece's pixel and the strip's (along, across).
        let at = |i: i64, j: i64| -> (i64, i64) {
            match dir {
                0 => (c + j, c - 1 - i),
                1 => (c + i, c + j),
                2 => (c + j, c + i),
                _ => (c - 1 - i, c + j),
            }
        };
        let along_of = |i: i64| if dir == 0 || dir == 3 { ph - 1 - i } else { ph + i };
        // Turned: its top faces left, so across runs right to left... as drawn: left edge = top.
        let across_of = |j: i64| j + thick / 2;
        let inside = |x: i64, y: i64| x >= 0 && y >= 0 && x < size && y < size;
        let js: Vec<i64> = (-thick / 2..thick - thick / 2).collect();
        let n = (reach - from) as usize;
        // Cost of cutting at arm pixel `from + k` on row j: how different the two pictures are.
        let cost: Vec<Vec<f32>> = js
            .iter()
            .map(|&j| {
                (0..n)
                    .map(|k| {
                        let i = from + k as i64;
                        let (x, y) = at(i, j);
                        let a = if inside(x, y) { premul(*joint.get_pixel(x as u32, y as u32)) } else { [0.0; 4] };
                        let b = premul(read(along_of(i), across_of(j)));
                        (0..4).map(|q| (a[q] - b[q]).abs()).sum::<f32>()
                    })
                    .collect()
            })
            .collect();
        // Cheapest cut from one side of the strip to the other, moving at most one pixel per row.
        let rows = js.len();
        let mut acc = cost.clone();
        let mut from_k = vec![vec![0usize; n]; rows];
        for r in 1..rows {
            for k in 0..n {
                let mut best = (acc[r - 1][k], k);
                for kk in [k.wrapping_sub(1), k + 1] {
                    if kk < n && acc[r - 1][kk] < best.0 {
                        best = (acc[r - 1][kk], kk);
                    }
                }
                acc[r][k] += best.0;
                from_k[r][k] = best.1;
            }
        }
        let mut cut = vec![0usize; rows];
        cut[rows - 1] = (0..n).min_by(|&a, &b| acc[rows - 1][a].total_cmp(&acc[rows - 1][b])).unwrap_or(0);
        for r in (1..rows).rev() {
            cut[r - 1] = from_k[r][cut[r]];
        }
        for (r, &j) in js.iter().enumerate() {
            for i in from..c {
                let (x, y) = at(i, j);
                if !inside(x, y) {
                    continue;
                }
                let k = i - from;
                // The strip runs on two pixels past the reach, so where the drawing cuts the piece
                // off there, smoothing still finds strip on both sides (no faint line).
                let px = if i >= reach + 2 {
                    image::Rgba([0, 0, 0, 0])
                } else if k > cut[r] as i64 {
                    read(along_of(i), across_of(j))
                } else if k == cut[r] as i64 {
                    // One pixel half and half, so the cut is not jagged.
                    let (a, b) = (premul(*joint.get_pixel(x as u32, y as u32)), premul(read(along_of(i), across_of(j))));
                    let m: Vec<f32> = (0..4).map(|q| (a[q] + b[q]) / 2.0).collect();
                    let al = m[3].max(1e-3) / 255.0;
                    image::Rgba([(m[0] / al).min(255.0) as u8, (m[1] / al).min(255.0) as u8, (m[2] / al).min(255.0) as u8, m[3] as u8])
                } else {
                    continue;
                };
                out.put_pixel(x as u32, y as u32, px);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn posts_are_found_along_a_strip() {
        use image::{Rgba, RgbaImage};
        // A rail 6 pixels thick, 100 long, with a post 14 across centred at 50 and half a post at
        // each end.
        let img = RgbaImage::from_fn(100, 20, |x, y| {
            let d = |cx: f32| ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - 10.0).powi(2)).sqrt();
            let solid = (7..13).contains(&y) || d(50.0) < 7.0 || d(0.0) < 7.0 || d(100.0) < 7.0;
            Rgba([0, 0, 0, if solid { 255 } else { 0 }])
        });
        let posts = posts_of(&img, true, 50.0);
        assert_eq!(posts.len(), 2, "{posts:?}");
        assert!(posts[0].0 < 0.05 && (posts[1].0 - 1.0).abs() < 0.03, "{posts:?}");
        assert!((posts[1].1 - 0.14).abs() < 0.02, "{posts:?}");
    }

    #[test]
    fn a_made_joint_turns_into_the_strip_along_its_arms() {
        use image::{Rgba, RgbaImage};
        // Joint: solid red; strip: green, with a blue stripe at each pattern start.
        let joint = RgbaImage::from_pixel(40, 40, Rgba([255, 0, 0, 255]));
        let strip = RgbaImage::from_fn(30, 6, |x, _| if x == 0 { Rgba([0, 0, 255, 255]) } else { Rgba([0, 255, 0, 255]) });
        let out = bake_images(&joint, &strip, None, E, (25, 0), 4.0, 15.0);
        let c = 20;
        // At the crossing: the joint. Past the cut: the strip, at the right spot of its pattern
        // (pattern pixel 25 at the joint, so it starts over 5 pixels out).
        assert_eq!(*out.get_pixel(c + 2, c), Rgba([255, 0, 0, 255]));
        assert_eq!(*out.get_pixel(c + 5, c), Rgba([0, 0, 255, 255]));
        assert_eq!(*out.get_pixel(c + 14, c), Rgba([0, 255, 0, 255]));
        // Past the reach (and two pixels more): empty, the strip itself is drawn there.
        assert_eq!(*out.get_pixel(c + 16, c), Rgba([0, 255, 0, 255]));
        assert_eq!(out.get_pixel(c + 18, c)[3], 0);
        // Outside the strip's width, and the sides without arms: the joint as it was.
        assert_eq!(*out.get_pixel(c + 14, c + 10), Rgba([255, 0, 0, 255]));
        assert_eq!(*out.get_pixel(c - 14, c), Rgba([255, 0, 0, 255]));
    }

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
