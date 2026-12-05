//! Foundry VTT scene file: the exported picture plus walls that block movement and sight.
//!
//! Same layout as Floorplan Generator's Foundry export (which Foundry imports with
//! "Import Data" on a scene): wall coordinates include Foundry's scene padding (a quarter
//! of the map on each side, rounded up to whole squares).

use crate::map::{Plane, NONE};
use serde_json::json;

/// Wall lines in squares: (x0, y0, x1, y1). Drawn walls, plus the border between solid wall
/// squares and open floor. Straight runs are joined into one line. `solid` lists terrains whose
/// squares are solid as well (maps from before solid squares were marked).
pub fn wall_lines(plane: &Plane, solid: &[bool]) -> Vec<(u32, u32, u32, u32)> {
    let (w, h) = (plane.width, plane.height);
    let solid_here = |x: u32, y: u32| {
        let t = plane.floor[(y * w + x) as usize];
        plane.solid_at(x, y) || solid.get(t as usize).copied().unwrap_or(false)
    };
    let is_solid = |x: u32, y: u32| plane.floor[(y * w + x) as usize] != NONE && solid_here(x, y);
    let is_open = |x: u32, y: u32| plane.floor[(y * w + x) as usize] != NONE && !solid_here(x, y);
    // Vertical edge x (between columns x-1 and x), row y.
    let v = |x: u32, y: u32| {
        if plane.walls_v[(y * (w + 1) + x) as usize] != NONE {
            return true;
        }
        x > 0 && x < w && ((is_solid(x - 1, y) && is_open(x, y)) || (is_open(x - 1, y) && is_solid(x, y)))
    };
    // Horizontal edge y (between rows y-1 and y), column x.
    let hz = |x: u32, y: u32| {
        if plane.walls_h[(y * w + x) as usize] != NONE {
            return true;
        }
        y > 0 && y < h && ((is_solid(x, y - 1) && is_open(x, y)) || (is_open(x, y - 1) && is_solid(x, y)))
    };
    let mut out = Vec::new();
    for x in 0..=w {
        let mut start = None;
        for y in 0..=h {
            let on = y < h && v(x, y);
            match (on, start) {
                (true, None) => start = Some(y),
                (false, Some(s)) => {
                    out.push((x, s, x, y));
                    start = None;
                }
                _ => {}
            }
        }
    }
    for y in 0..=h {
        let mut start = None;
        for x in 0..=w {
            let on = x < w && hz(x, y);
            match (on, start) {
                (true, None) => start = Some(x),
                (false, Some(s)) => {
                    out.push((s, y, x, y));
                    start = None;
                }
                _ => {}
            }
        }
    }
    out
}

/// The scene file's text. `img` is the picture's file name, `px` pixels per square.
pub fn scene_json(plane: &Plane, solid: &[bool], name: &str, img: &str, px: u32) -> String {
    let (width, height) = (plane.width * px, plane.height * px);
    let pad = |side: u32| (side as f32 * 0.25 / px as f32).ceil() as u32 * px;
    let (ox, oy) = (pad(width), pad(height));
    let walls: Vec<_> = wall_lines(plane, solid)
        .into_iter()
        .map(|(x0, y0, x1, y1)| {
            json!({
                "c": [x0 * px + ox, y0 * px + oy, x1 * px + ox, y1 * px + oy],
                "move": 1, "sense": 1, "door": 0, "ds": 0
            })
        })
        .collect();
    let scene = json!({
        "name": name,
        "sort": 900000,
        "active": true,
        "initial": null,
        "img": img,
        "width": width,
        "height": height,
        "padding": 0.25,
        "backgroundColor": "#111111",
        "gridType": 1,
        "grid": px,
        "gridColor": "#111111",
        "gridAlpha": 0.0,
        "gridDistance": 5,
        "gridUnits": "ft",
        "walls": walls,
        "tokenVision": true,
        "fogExploration": true,
        "lights": [],
        "globalLight": false,
        "darkness": 0.35
    });
    serde_json::to_string_pretty(&scene).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::Edge;

    #[test]
    fn joins_runs_and_finds_rock_borders() {
        let mut p = Plane::new("g", 4, 3, 0);
        for x in 0..3 {
            p.set_wall(Edge::H { x, y: 1 }, 0);
        }
        // Column 3 is solid rock (terrain 1).
        for y in 0..3 {
            p.floor[(y * 4 + 3) as usize] = 1;
        }
        let lines = wall_lines(&p, &[false, true]);
        assert!(lines.contains(&(0, 1, 3, 1)), "{lines:?}");
        assert!(lines.contains(&(3, 0, 3, 3)), "{lines:?}");
        assert_eq!(lines.len(), 2);
        let js = scene_json(&p, &[false, true], "t", "t.png", 64);
        let v: serde_json::Value = serde_json::from_str(&js).unwrap();
        // 4 squares * 64 = 256 wide: padding 64; 192 high: padding 64.
        assert_eq!(v["walls"][0]["c"][0], 3 * 64 + 64);
    }
}
