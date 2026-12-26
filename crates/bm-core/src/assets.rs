//! Assets: terrain textures and icons found in the user's library folders.
//!
//! Behaviour such as "is a wall" or "casts long shadows" is stored as attributes that the
//! user edits in the app. Old Floorplan Generator filename codes (`Name__w35.png`) are only
//! read once, as starting values.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AssetKind {
    Terrain,
    Icon,
}

/// How a terrain texture behaves on the map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainAttrs {
    pub wall: bool,
    /// 1 (wobbly borders) ..= 4 (perfectly straight), any value between.
    pub straightness: f32,
    /// 1 (crisp transition) ..= 4 (wide, soft transition), any value between.
    pub fuzziness: f32,
    /// How far apart the bumps of a rough border are: 1 as standard, 2 twice as far.
    #[serde(default = "one")]
    pub spacing: f32,
    pub black_border: bool,
    pub never_shaded: bool,
    pub casts_no_shadow: bool,
    pub reduced_wall_shade: bool,
    /// How many pixels of the picture make one square (64 as in Floorplan Generator). A picture
    /// enlarged 4 times keeps its size on the map with 256.
    #[serde(default = "default_px_per_square")]
    pub px_per_square: u16,
    /// Walls: vertical walls show the picture turned a quarter, so lengthwise patterns (planks,
    /// stones in rows) run along every wall.
    #[serde(default)]
    pub turn_on_vertical_walls: bool,
    /// Fences: how big the fence's pictures are drawn (1 = as made; 0.5 = half as thick, with
    /// everything in it half as big, so nothing is squashed).
    #[serde(default = "one")]
    pub fence_size: f32,
    /// Borders with particular other terrains that look different from the usual (where the
    /// two terrains' own settings decide).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<PairRule>,
}

/// How a terrain meets one particular other terrain (or each terrain of a saved mix), in place
/// of what the two terrains' own settings would give.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairRule {
    /// The other terrain (its settings key: library folder + "|" + path in it), or "mix:" and
    /// the name of a saved mix.
    pub other: String,
    /// As in `TerrainAttrs`.
    pub straightness: f32,
    pub spacing: f32,
    pub fuzziness: f32,
}

fn one() -> f32 {
    1.0
}

fn default_px_per_square() -> u16 {
    64
}

impl Default for TerrainAttrs {
    fn default() -> Self {
        Self {
            wall: false,
            straightness: 1.0,
            fuzziness: 2.0,
            spacing: 1.0,
            black_border: false,
            never_shaded: false,
            casts_no_shadow: false,
            reduced_wall_shade: false,
            px_per_square: 64,
            turn_on_vertical_walls: false,
            fence_size: 1.0,
            rules: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IconShadow {
    #[default]
    Normal,
    Low,
    Long,
}

/// How an icon behaves on the map.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IconAttrs {
    pub shadow: IconShadow,
    /// Drawn on top of walls.
    pub door: bool,
    /// Drawn below everything else.
    pub carpet: bool,
    /// Size in squares, if the filename says so (e.g. "3x2").
    pub footprint: Option<(u8, u8)>,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Attrs {
    Terrain(TerrainAttrs),
    Icon(IconAttrs),
}

/// Splits a file stem into (display name, legacy code string).
/// `"Boardwalk__3"` -> `("Boardwalk", "3")`.
pub fn split_legacy_codes(stem: &str) -> (&str, &str) {
    match stem.rfind("__") {
        Some(i) if i > 0 => (&stem[..i], &stem[i + 2..]),
        _ => (stem, ""),
    }
}

/// Starting terrain attributes from old filename codes:
/// `w` wall, `1`-`4` straightness, `5`-`8` fuzziness 1-4, `b` black border,
/// `s` never shaded, `S` casts no shadow, `n` reduced wall shade.
pub fn terrain_attrs_from_codes(codes: &str) -> TerrainAttrs {
    let mut a = TerrainAttrs::default();
    for c in codes.chars() {
        match c {
            'w' => a.wall = true,
            '1'..='4' => a.straightness = (c as u8 - b'0') as f32,
            '5'..='8' => a.fuzziness = (c as u8 - b'4') as f32,
            'b' => a.black_border = true,
            's' => a.never_shaded = true,
            'S' => a.casts_no_shadow = true,
            'n' => a.reduced_wall_shade = true,
            _ => {}
        }
    }
    a
}

/// Starting icon attributes from old filename codes (`l` low shadow, `h` long shadow,
/// `d` door, `c` carpet) plus a footprint like `2x1` and tags like `[tree,forest]`
/// found anywhere in the name.
pub fn icon_attrs_from_name(display: &str, codes: &str) -> IconAttrs {
    let mut a = IconAttrs::default();
    for c in codes.chars() {
        match c {
            'l' => a.shadow = IconShadow::Low,
            'h' => a.shadow = IconShadow::Long,
            'd' => a.door = true,
            'c' => a.carpet = true,
            _ => {}
        }
    }
    a.footprint = display.split(|c: char| c == ' ' || c == '[').find_map(parse_footprint);
    if let (Some(s), Some(e)) = (display.find('['), display.rfind(']')) {
        if s < e {
            a.tags = display[s + 1..e]
                .split(',')
                .map(|t| t.trim().to_lowercase())
                .filter(|t| !t.is_empty())
                .collect();
        }
    }
    a
}

fn parse_footprint(tok: &str) -> Option<(u8, u8)> {
    let (w, h) = tok.split_once('x')?;
    let w: u8 = w.parse().ok()?;
    let h: u8 = h.parse().ok()?;
    (w > 0 && h > 0 && w <= 64 && h <= 64).then_some((w, h))
}

/// Display name without footprint and tag decorations, for tidy lists.
pub fn clean_display_name(display: &str) -> String {
    let base = match display.find('[') {
        Some(i) => &display[..i],
        None => display,
    };
    base.trim().to_string()
}

/// One asset file in a library folder.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Asset {
    pub kind: AssetKind,
    /// Index of the library root this asset was found in.
    pub root: usize,
    /// Path relative to the root, with `/` separators. Stable across machines.
    pub rel_path: String,
    pub name: String,
    /// Folder path inside the terrain/icons folder, e.g. `(A) Floors`.
    pub category: String,
    pub file_size: u64,
    pub modified: u64,
    pub attrs: Attrs,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_terrain_codes() {
        let (name, codes) = split_legacy_codes("Roof_01_up__w35");
        assert_eq!(name, "Roof_01_up");
        let a = terrain_attrs_from_codes(codes);
        assert!(a.wall);
        assert_eq!(a.straightness, 3.0);
        assert_eq!(a.fuzziness, 1.0);
        assert_eq!(terrain_attrs_from_codes(""), TerrainAttrs::default());
    }

    #[test]
    fn icon_footprint_and_tags() {
        let a = icon_attrs_from_name("VT Tree Poplar 18 5x5[tree,forest,woods]", "");
        assert_eq!(a.footprint, Some((5, 5)));
        assert_eq!(a.tags, vec!["tree", "forest", "woods"]);
        let b = icon_attrs_from_name("Door Big", "dh");
        assert!(b.door);
        assert_eq!(b.shadow, IconShadow::Long);
        assert_eq!(clean_display_name("VT Tree 5x5[tree]"), "VT Tree 5x5");
    }
}
