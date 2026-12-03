//! Builds the look of the map: floors with rough, soft borders, shadows at height changes and
//! along walls, and the walls themselves.
//!
//! The map is cut into blocks of 16 x 16 squares. Each block's geometry is built once, in map
//! units (1 = one square), and kept until something inside it (or a texture it uses) changes.
//! Every frame the visible blocks are only moved and scaled onto the screen, which keeps big
//! maps fast even on weak hardware.

use bm_core::map::{Edge, Plane, NONE};
use eframe::egui::{epaint::Vertex, epaint::WHITE_UV, pos2, vec2, Color32, Mesh, Painter, Pos2, Rect, Shape, TextureId, Vec2};
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};

pub const CHUNK: u32 = 16;
/// Half the thickness of an edge wall, in squares.
pub const WALL_HALF: f32 = 0.12;

/// How one terrain looks, as far as drawing is concerned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// The texture, or None while it loads (or when it is missing).
    pub tex: Option<TextureId>,
    /// Squares covered by one copy of the texture.
    pub repeat: (f32, f32),
    /// Colour used while the texture is not available.
    pub placeholder: Color32,
    /// 1 (wobbly borders) ..= 4 (straight).
    pub straightness: u8,
    /// 1 (crisp borders) ..= 4 (very soft).
    pub fuzziness: u8,
    pub wall: bool,
    pub casts_no_shadow: bool,
    pub black_border: bool,
}

impl Look {
    fn sig(&self, h: &mut impl Hasher) {
        self.tex.hash(h);
        self.repeat.0.to_bits().hash(h);
        self.repeat.1.to_bits().hash(h);
        self.placeholder.hash(h);
        (self.straightness, self.fuzziness, self.wall, self.casts_no_shadow, self.black_border).hash(h);
    }
}

/// Detail level, chosen from the zoom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Detail {
    /// Far away: plain squares and straight shadows.
    Low,
    Medium,
    High,
}

impl Detail {
    pub fn for_zoom(px_per_square: f32) -> Self {
        if px_per_square < 7.0 {
            Detail::Low
        } else if px_per_square < 24.0 {
            Detail::Medium
        } else {
            Detail::High
        }
    }
    fn segments(self) -> usize {
        match self {
            Detail::Low => 1,
            Detail::Medium => 6,
            Detail::High => 28,
        }
    }
}

#[derive(Default)]
struct Block {
    built: bool,
    key: u64,
    used: Vec<u16>,
    looks_sig: u64,
    last_frame: u64,
    base: Vec<Mesh>,
    over: Vec<Mesh>,
    shade: Mesh,
    wall_shade: Mesh,
    walls: Vec<Mesh>,
}

#[derive(Default)]
pub struct MapRenderer {
    blocks: HashMap<(usize, u32, u32), Block>,
    frame: u64,
    plane_size: (usize, u32, u32),
}

/// The visible blocks of one frame, ready to be drawn layer by layer.
pub struct Frame {
    keys: Vec<(usize, u32, u32)>,
    origin: Pos2,
    zoom: f32,
}

impl MapRenderer {
    pub fn clear(&mut self) {
        self.blocks.clear();
    }

    /// Terrains used by the visible part of the plane (with a one-square margin).
    pub fn visible_terrains(plane: &Plane, (bx0, bx1, by0, by1): (u32, u32, u32, u32)) -> Vec<u16> {
        let mut seen = vec![false; 0];
        let (x0, y0) = ((bx0 * CHUNK).saturating_sub(1), (by0 * CHUNK).saturating_sub(1));
        let (x1, y1) = ((bx1 * CHUNK + 1).min(plane.width), (by1 * CHUNK + 1).min(plane.height));
        for y in y0..y1 {
            for x in x0..x1 {
                mark(&mut seen, plane.floor_at(x, y));
            }
        }
        for y in y0..(y1 + 1).min(plane.height + 1) {
            for x in x0..(x1 + 1).min(plane.width + 1) {
                mark(&mut seen, plane.wall(Edge::V { x, y }));
                mark(&mut seen, plane.wall(Edge::H { x, y }));
            }
        }
        seen.iter().enumerate().filter(|(_, s)| **s).map(|(i, _)| i as u16).collect()
    }

    /// Blocks overlapping the map area `clip` (in squares).
    pub fn block_range(plane: &Plane, clip: Rect) -> (u32, u32, u32, u32) {
        let bw = plane.width.div_ceil(CHUNK);
        let bh = plane.height.div_ceil(CHUNK);
        let f = |v: f32, n: u32| ((v / CHUNK as f32).floor().max(0.0) as u32).min(n);
        (f(clip.min.x, bw), (f(clip.max.x, bw) + 1).min(bw), f(clip.min.y, bh), (f(clip.max.y, bh) + 1).min(bh))
    }

    /// Makes sure the visible blocks are built and current. `looks[t]` describes terrain t.
    pub fn prepare(
        &mut self,
        plane_index: usize,
        plane: &Plane,
        looks: &[Option<Look>],
        range: (u32, u32, u32, u32),
        detail: Detail,
        origin: Pos2,
        zoom: f32,
    ) -> Frame {
        self.frame += 1;
        if self.plane_size != (plane_index, plane.width, plane.height) {
            self.plane_size = (plane_index, plane.width, plane.height);
            self.blocks.retain(|k, _| k.0 != plane_index);
        }
        let mut keys = Vec::new();
        let (bx0, bx1, by0, by1) = range;
        for by in by0..by1 {
            for bx in bx0..bx1 {
                let id = (plane_index, bx, by);
                let key = content_key(plane, bx, by, detail);
                let block = self.blocks.entry(id).or_default();
                let fresh = block.key == key && block.looks_sig == looks_sig(&block.used, looks) && block.built;
                if !fresh {
                    *block = build_block(plane, looks, bx, by, detail);
                    block.key = key;
                    block.built = true;
                    block.looks_sig = looks_sig(&block.used, looks);
                }
                block.last_frame = self.frame;
                keys.push(id);
            }
        }
        // Forget blocks that have not been seen for a while.
        let now = self.frame;
        if self.blocks.len() > keys.len() + 64 {
            self.blocks.retain(|_, b| now - b.last_frame < 300);
        }
        Frame { keys, origin, zoom }
    }

    /// Floors, their borders and the shadows on them.
    pub fn draw_floors(&self, painter: &Painter, f: &Frame) {
        for layer in 0..3 {
            for k in &f.keys {
                let Some(b) = self.blocks.get(k) else { continue };
                match layer {
                    0 => b.base.iter().for_each(|m| emit(painter, m, f)),
                    1 => b.over.iter().for_each(|m| emit(painter, m, f)),
                    _ => emit(painter, &b.shade, f),
                }
            }
        }
    }

    /// Edge walls and their shadows.
    pub fn draw_walls(&self, painter: &Painter, f: &Frame) {
        for k in &f.keys {
            if let Some(b) = self.blocks.get(k) {
                emit(painter, &b.wall_shade, f);
            }
        }
        for k in &f.keys {
            if let Some(b) = self.blocks.get(k) {
                b.walls.iter().for_each(|m| emit(painter, m, f));
            }
        }
    }
}

fn mark(seen: &mut Vec<bool>, t: u16) {
    if t == NONE {
        return;
    }
    if seen.len() <= t as usize {
        seen.resize(t as usize + 1, false);
    }
    seen[t as usize] = true;
}

/// Copies a block mesh onto the screen.
fn emit(painter: &Painter, m: &Mesh, f: &Frame) {
    if m.indices.is_empty() {
        return;
    }
    let mut out = Mesh::with_texture(m.texture_id);
    out.indices = m.indices.clone();
    out.vertices = m
        .vertices
        .iter()
        .map(|v| Vertex { pos: f.origin + v.pos.to_vec2() * f.zoom, ..*v })
        .collect();
    painter.add(Shape::mesh(out));
}

fn looks_sig(used: &[u16], looks: &[Option<Look>]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for &t in used {
        match looks.get(t as usize).copied().flatten() {
            Some(l) => l.sig(&mut h),
            None => 0u8.hash(&mut h),
        }
    }
    h.finish()
}

/// Everything that can change a block's look, packed into one number.
fn content_key(plane: &Plane, bx: u32, by: u32, detail: Detail) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (plane.width, plane.height, detail).hash(&mut h);
    let (x0, y0) = ((bx * CHUNK).saturating_sub(2), (by * CHUNK).saturating_sub(2));
    let (x1, y1) = (((bx + 1) * CHUNK + 2).min(plane.width), ((by + 1) * CHUNK + 2).min(plane.height));
    let mut row: Vec<u8> = Vec::with_capacity(((x1 - x0) * 3) as usize);
    for y in y0..y1 {
        row.clear();
        for x in x0..x1 {
            row.extend_from_slice(&plane.floor_at(x, y).to_le_bytes());
            row.push(plane.elevation_at(x, y) as u8);
        }
        row.hash(&mut h);
    }
    for y in y0..(y1 + 1).min(plane.height + 1) {
        row.clear();
        for x in x0..(x1 + 1).min(plane.width + 1) {
            row.extend_from_slice(&plane.wall(Edge::V { x, y }).to_le_bytes());
            row.extend_from_slice(&plane.wall(Edge::H { x, y }).to_le_bytes());
        }
        row.hash(&mut h);
    }
    h.finish()
}

// ---------------------------------------------------------------------------------------------
// Noise for rough borders.

fn hash32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// Random value in -1..1 for integer position `i` on line `seed`.
fn rnd(seed: u32, i: i32) -> f32 {
    hash32(seed ^ hash32(i as u32)) as f32 / u32::MAX as f32 * 2.0 - 1.0
}

fn value_noise(seed: u32, t: f32) -> f32 {
    let i = t.floor();
    let f = t - i;
    let s = f * f * (3.0 - 2.0 * f);
    let a = rnd(seed, i as i32);
    let b = rnd(seed, i as i32 + 1);
    a + (b - a) * s
}

/// Fractal noise in about -1..1: large wobbles plus finer tears.
fn fractal(seed: u32, t: f32) -> f32 {
    let v = 0.5 * value_noise(seed, t * 1.7)
        + 0.28 * value_noise(seed ^ 0x9e37_79b9, t * 4.3)
        + 0.15 * value_noise(seed ^ 0x51ed_270b, t * 10.0)
        + 0.07 * value_noise(seed ^ 0x2545_f491, t * 21.0);
    (v * 1.6).clamp(-1.0, 1.0)
}

fn amplitude(straightness: u8) -> f32 {
    match straightness {
        0 | 1 => 0.24,
        2 => 0.16,
        3 => 0.08,
        _ => 0.0,
    }
}

fn feather(fuzziness: u8) -> f32 {
    match fuzziness {
        0 | 1 => 0.02,
        2 => 0.06,
        3 => 0.11,
        _ => 0.18,
    }
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

// ---------------------------------------------------------------------------------------------
// Building a block.

/// One border between two neighbouring squares: `a` on the minus side, `b` on the plus side.
#[derive(Clone, Copy)]
struct Side {
    t: u16,
    height: i32,
    look: Option<Look>,
}

impl Side {
    fn of(plane: &Plane, looks: &[Option<Look>], x: u32, y: u32) -> Self {
        let t = plane.floor_at(x, y);
        let look = if t == NONE { None } else { looks.get(t as usize).copied().flatten() };
        let wall = look.is_some_and(|l| l.wall);
        Side { t, height: plane.elevation_at(x, y) as i32 + if wall { 3 } else { 0 }, look }
    }
}

/// Roughness of a border between two terrains: the less straight one decides.
fn border_amp(a: &Side, b: &Side) -> f32 {
    let s = |s: &Side| s.look.map_or(4, |l| l.straightness);
    amplitude(s(a).min(s(b)))
}

fn differs(a: &Side, b: &Side) -> bool {
    a.t != b.t || a.height != b.height
}

/// Mesh builder that groups textured geometry by terrain, in a fixed order.
#[derive(Default)]
struct Layers {
    by_terrain: BTreeMap<u16, Mesh>,
}

impl Layers {
    fn mesh(&mut self, t: u16, tex: TextureId) -> &mut Mesh {
        self.by_terrain.entry(t).or_insert_with(|| Mesh::with_texture(tex))
    }
    fn into_vec(self) -> Vec<Mesh> {
        self.by_terrain.into_values().filter(|m| !m.indices.is_empty()).collect()
    }
}

fn world_uv(look: &Look, p: Pos2) -> Pos2 {
    pos2(p.x / look.repeat.0, p.y / look.repeat.1)
}

/// Adds a band between two curves offset from a line: point i is `base[i] + n * d0[i]` to
/// `base[i] + n * d1[i]`, with colours c0 / c1 at each side.
#[allow(clippy::too_many_arguments)]
fn band(m: &mut Mesh, base: &[Pos2], n: Vec2, d0: &[f32], d1: &[f32], c0: &[Color32], c1: &[Color32], uv: &dyn Fn(Pos2) -> Pos2) {
    let start = m.vertices.len() as u32;
    for i in 0..base.len() {
        let p0 = base[i] + n * d0[i];
        let p1 = base[i] + n * d1[i];
        m.vertices.push(Vertex { pos: p0, uv: uv(p0), color: c0[i] });
        m.vertices.push(Vertex { pos: p1, uv: uv(p1), color: c1[i] });
    }
    for i in 0..base.len().saturating_sub(1) as u32 {
        let a = start + i * 2;
        m.indices.extend_from_slice(&[a, a + 1, a + 3, a, a + 3, a + 2]);
    }
}

fn flat_uv(_: Pos2) -> Pos2 {
    WHITE_UV
}

fn build_block(plane: &Plane, looks: &[Option<Look>], bx: u32, by: u32, detail: Detail) -> Block {
    let (x0, y0) = (bx * CHUNK, by * CHUNK);
    let (x1, y1) = ((x0 + CHUNK).min(plane.width), (y0 + CHUNK).min(plane.height));
    let mut used = vec![false; 0];
    let mut base = Layers::default();
    let mut flat = Mesh::default();
    let mut over = Layers::default();
    let mut shade = Mesh::default();

    // Plain squares.
    for y in y0..y1 {
        for x in x0..x1 {
            let s = Side::of(plane, looks, x, y);
            if s.t == NONE {
                continue;
            }
            mark(&mut used, s.t);
            let r = Rect::from_min_size(pos2(x as f32, y as f32), vec2(1.0, 1.0));
            match s.look {
                Some(l @ Look { tex: Some(tex), .. }) => {
                    let uv = Rect::from_min_max(world_uv(&l, r.min), world_uv(&l, r.max));
                    base.mesh(s.t, tex).add_rect_with_uv(r, uv, Color32::WHITE);
                }
                Some(l) => flat.add_colored_rect(r, l.placeholder),
                None => flat.add_colored_rect(r, Color32::from_rgb(110, 40, 60)),
            }
            // A light touch of brightness for height, so levels stay readable.
            let e = plane.elevation_at(x, y) as i32;
            if e != 0 {
                let c = if e > 0 { Color32::from_white_alpha((e * 5) as u8) } else { Color32::from_black_alpha((-e * 12) as u8) };
                shade.add_colored_rect(r, c);
            }
        }
    }

    // Borders. A block owns the borders on the top and left side of each of its squares.
    let segs = detail.segments();
    for vertical in [true, false] {
        for y in y0..y1 {
            for x in x0..x1 {
                let (ax, ay) = if vertical { (x.wrapping_sub(1), y) } else { (x, y.wrapping_sub(1)) };
                if (vertical && x == 0) || (!vertical && y == 0) {
                    continue;
                }
                let a = Side::of(plane, looks, ax, ay);
                let b = Side::of(plane, looks, x, y);
                mark(&mut used, a.t);
                mark(&mut used, b.t);
                if !differs(&a, &b) {
                    continue;
                }
                // Floors stay straight along edge walls.
                let walled = |x: u32, y: u32| plane.wall(if vertical { Edge::V { x, y } } else { Edge::H { x, y } }) != NONE;
                let amp = if detail == Detail::Low || walled(x, y) { 0.0 } else { border_amp(&a, &b) };
                // Neighbouring stretches of the same line, to decide whether the edge
                // continues (keep the wobble) or ends (fade it out).
                let continues = |dt: i32| -> bool {
                    let (nx, ny, mx, my) = if vertical {
                        let ny = y as i32 + dt;
                        if ny < 0 || ny >= plane.height as i32 {
                            return false;
                        }
                        (ax, ny as u32, x, ny as u32)
                    } else {
                        let nx = x as i32 + dt;
                        if nx < 0 || nx >= plane.width as i32 {
                            return false;
                        }
                        (nx as u32, ay, nx as u32, y)
                    };
                    let (na, nb) = (Side::of(plane, looks, nx, ny), Side::of(plane, looks, mx, my));
                    let namp = if walled(mx, my) { 0.0 } else { border_amp(&na, &nb) };
                    differs(&na, &nb) && (namp - amp).abs() < 1e-4
                };
                let (keep_start, keep_end) = (continues(-1), continues(1));
                let (line, t0) = if vertical { (x, y) } else { (y, x) };
                let seed = hash32(line.wrapping_mul(2).wrapping_add(vertical as u32) ^ 0xa5a5_1234);
                let n = if vertical { vec2(1.0, 0.0) } else { vec2(0.0, 1.0) };
                let pts: Vec<Pos2> = (0..=segs)
                    .map(|i| {
                        let t = t0 as f32 + i as f32 / segs as f32;
                        if vertical { pos2(x as f32, t) } else { pos2(t, y as f32) }
                    })
                    .collect();
                let o: Vec<f32> = (0..=segs)
                    .map(|i| {
                        if amp == 0.0 {
                            return 0.0;
                        }
                        let u = i as f32 / segs as f32;
                        let ts = if keep_start { 1.0 } else { smooth(u / 0.45) };
                        let te = if keep_end { 1.0 } else { smooth((1.0 - u) / 0.45) };
                        amp * fractal(seed, t0 as f32 + u) * ts.min(te)
                    })
                    .collect();
                let zero = vec![0.0; o.len()];

                // Each terrain reaches across the line where the rough edge lies on the other side.
                if a.t != b.t && detail != Detail::Low {
                    let fw = feather(a.look.map_or(1, |l| l.fuzziness).max(b.look.map_or(1, |l| l.fuzziness)));
                    for (side, sign) in [(&a, 1.0f32), (&b, -1.0f32)] {
                        let Some(l @ Look { tex: Some(tex), .. }) = side.look else { continue };
                        if l.wall {
                            continue;
                        }
                        let reach: Vec<f32> = o.iter().map(|v| (v * sign).max(0.0) * sign).collect();
                        let edge: Vec<f32> = reach.iter().map(|r| r + fw * sign).collect();
                        let solid = vec![Color32::WHITE; o.len()];
                        let fade: Vec<Color32> = o.iter().map(|v| Color32::from_white_alpha((smooth((v * sign / fw.max(0.01)) + 0.5) * 255.0) as u8)).collect();
                        let clear = vec![Color32::TRANSPARENT; o.len()];
                        let uv = |p: Pos2| world_uv(&l, p);
                        let m = over.mesh(side.t, tex);
                        band(m, &pts, n, &zero, &reach, &solid, &solid, &uv);
                        band(m, &pts, n, &reach, &edge, &fade, &clear, &uv);
                    }
                }

                // Shadow from the higher side onto the lower side, starting at the rough edge.
                if a.height != b.height {
                    let (high, sign) = if a.height > b.height { (&a, 1.0f32) } else { (&b, -1.0f32) };
                    if !high.look.is_some_and(|l| l.casts_no_shadow) {
                        let diff = (a.height - b.height).abs().clamp(1, 4) as f32;
                        let width = 0.14 + 0.06 * diff;
                        let dark = (0.42 + 0.08 * diff).min(0.7);
                        let mid: Vec<f32> = o.iter().map(|v| v + sign * width * 0.35).collect();
                        let end: Vec<f32> = o.iter().map(|v| v + sign * width).collect();
                        let c0 = vec![Color32::from_black_alpha((dark * 255.0) as u8); o.len()];
                        let c1 = vec![Color32::from_black_alpha((dark * 0.45 * 255.0) as u8); o.len()];
                        let c2 = vec![Color32::TRANSPARENT; o.len()];
                        band(&mut shade, &pts, n, &o, &mid, &c0, &c1, &flat_uv);
                        band(&mut shade, &pts, n, &mid, &end, &c1, &c2, &flat_uv);
                    }
                }

                // Optional dark outline (terrain setting "black border").
                if a.t != b.t && (a.look.is_some_and(|l| l.black_border) || b.look.is_some_and(|l| l.black_border)) {
                    let w0: Vec<f32> = o.iter().map(|v| v - 0.025).collect();
                    let w1: Vec<f32> = o.iter().map(|v| v + 0.025).collect();
                    let c = vec![Color32::from_black_alpha(200); o.len()];
                    band(&mut shade, &pts, n, &w0, &w1, &c, &c, &flat_uv);
                }
            }
        }
    }

    // Edge walls.
    let mut walls = Layers::default();
    let mut wall_flat = Mesh::default();
    let mut wall_shade = Mesh::default();
    let h = WALL_HALF;
    let wall = |e: Edge| -> bool { plane.wall(e) != NONE };
    let last_x = (x1 == plane.width) as u32;
    let last_y = (y1 == plane.height) as u32;
    let mut pieces: Vec<(bool, u16, Rect)> = Vec::new();
    for y in y0..y1 + last_y {
        for x in x0..x1 + last_x {
            // Horizontal: runs through corners (extends over them).
            let t = plane.wall(Edge::H { x, y });
            if t != NONE && x < plane.width {
                let left = if x > 0 && wall(Edge::H { x: x - 1, y }) { 0.0 } else { h };
                let right = if wall(Edge::H { x: x + 1, y }) { 0.0 } else { h };
                pieces.push((false, t, Rect::from_min_max(pos2(x as f32 - left, y as f32 - h), pos2(x as f32 + 1.0 + right, y as f32 + h))));
            }
            // Vertical: stops against horizontal walls at corners.
            let t = plane.wall(Edge::V { x, y });
            if t != NONE && y < plane.height {
                let touches_h = |px: u32, py: u32| wall(Edge::H { x: px, y: py }) || (px > 0 && wall(Edge::H { x: px - 1, y: py }));
                let top = if y > 0 && wall(Edge::V { x, y: y - 1 }) { 0.0 } else if touches_h(x, y) { -h } else { h };
                let bottom = if wall(Edge::V { x, y: y + 1 }) { 0.0 } else if touches_h(x, y + 1) { -h } else { h };
                pieces.push((true, t, Rect::from_min_max(pos2(x as f32 - h, y as f32 - top), pos2(x as f32 + h, y as f32 + 1.0 + bottom))));
            }
        }
    }
    // Vertical pieces first, so horizontal ones cover the corners: always the same order,
    // so nothing flickers.
    pieces.sort_by_key(|p| !p.0);
    for &(vertical, t, r) in &pieces {
        mark(&mut used, t);
        ring_shadow(&mut wall_shade, r, 0.18, 150);
        match looks.get(t as usize).copied().flatten() {
            Some(l @ Look { tex: Some(tex), .. }) => {
                let m = walls.mesh(t, tex);
                let start = m.vertices.len() as u32;
                for p in [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()] {
                    // Vertical walls use the texture turned by 90 degrees, so it is never stretched.
                    let uv = if vertical { pos2(p.y / l.repeat.0, p.x / l.repeat.1) } else { world_uv(&l, p) };
                    m.vertices.push(Vertex { pos: p, uv, color: Color32::WHITE });
                }
                m.indices.extend_from_slice(&[start, start + 1, start + 2, start, start + 2, start + 3]);
            }
            Some(l) => wall_flat.add_colored_rect(r, l.placeholder),
            None => wall_flat.add_colored_rect(r, Color32::from_rgb(110, 40, 60)),
        }
    }
    // A wall piece order that puts all vertical pieces of every texture first would need one mesh
    // per texture and direction; corners of different wall textures are rare, so one mesh each.
    let mut base_v = base.into_vec();
    base_v.push(flat);
    let mut walls_v = walls.into_vec();
    walls_v.push(wall_flat);
    Block {
        used: used.iter().enumerate().filter(|(_, s)| **s).map(|(i, _)| i as u16).collect(),
        base: base_v,
        over: over.into_vec(),
        shade,
        wall_shade,
        walls: walls_v,
        ..Default::default()
    }
}

/// A soft shadow around a rectangle: dark at the rectangle, fading out over `width`.
fn ring_shadow(m: &mut Mesh, r: Rect, width: f32, alpha: u8) {
    let o = r.expand(width);
    let inner = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()];
    let outer = [o.left_top(), o.right_top(), o.right_bottom(), o.left_bottom()];
    let start = m.vertices.len() as u32;
    for p in inner {
        m.vertices.push(Vertex { pos: p, uv: WHITE_UV, color: Color32::from_black_alpha(alpha) });
    }
    for p in outer {
        m.vertices.push(Vertex { pos: p, uv: WHITE_UV, color: Color32::TRANSPARENT });
    }
    for i in 0..4u32 {
        let j = (i + 1) % 4;
        m.indices.extend_from_slice(&[start + i, start + j, start + 4 + j, start + i, start + 4 + j, start + 4 + i]);
    }
}
