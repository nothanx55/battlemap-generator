//! Builds the look of the map: floors with rough, soft borders, shadows at height changes and
//! along walls, and the walls themselves.
//!
//! The map is cut into blocks of 16 x 16 squares. Each block's geometry is built once, in map
//! units (1 = one square), and kept until something inside it (or a texture it uses) changes.
//! Every frame the visible blocks are only moved and scaled onto the screen, which keeps big
//! maps fast even on weak hardware.

use bm_core::map::{Edge, Plane, Turn, NONE};
use eframe::egui::{epaint::Vertex, ColorImage, Context, TextureHandle, TextureOptions, epaint::WHITE_UV, pos2, vec2, Color32, Mesh, Painter, Pos2, Rect, Shape, TextureId, Vec2};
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
    /// 1 (wobbly borders) ..= 4 (straight), any value between.
    pub straightness: f32,
    /// 1 (crisp borders) ..= 4 (very soft), any value between.
    pub fuzziness: f32,
    /// How far apart the bumps of a rough border are (1 = standard).
    pub spacing: f32,
    pub wall: bool,
    pub casts_no_shadow: bool,
    pub black_border: bool,
    /// How the picture is laid down (turned / mirrored).
    pub turn: Turn,
    /// Walls only: vertical walls show the picture turned a quarter, so its grain runs along
    /// the wall.
    pub turn_on_vertical_walls: bool,
    /// The terrain (index in the map's list) whose place in the drawing order this look takes:
    /// its own index, or for a patch with its own settings, its terrain's.
    pub rank: u16,
    /// A patch with its own settings: its settings decide its borders.
    pub custom: bool,
}

impl Look {
    /// Everything that shapes a block. Which copy of the texture is shown (sharper or smaller,
    /// chosen by zoom) is left out: it is swapped in when drawing, so zooming does not rebuild.
    fn sig(&self, h: &mut impl Hasher) {
        self.tex.is_some().hash(h);
        self.repeat.0.to_bits().hash(h);
        self.repeat.1.to_bits().hash(h);
        self.placeholder.hash(h);
        (self.straightness.to_bits(), self.fuzziness.to_bits(), self.spacing.to_bits()).hash(h);
        (self.wall, self.casts_no_shadow, self.black_border).hash(h);
        (self.turn, self.turn_on_vertical_walls, self.rank, self.custom).hash(h);
    }
}

/// Seconds per frame spent rebuilding blocks that are already showing (older versions of them).
const REBUILD_BUDGET: f32 = 0.008;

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
    /// Texture of each used terrain when the block was built.
    built_tex: Vec<Option<TextureId>>,
    /// Textures to draw instead of those the block was built with (zoom picked other copies).
    swap: Vec<(TextureId, TextureId)>,
    last_frame: u64,
    base: Vec<Mesh>,
    over: Vec<Mesh>,
    shade: Mesh,
    /// Shadow of the edge walls: the area it covers and its picture (uploaded when first drawn).
    wall_shadow: Option<(Rect, ColorImage)>,
    wall_shadow_tex: Option<TextureHandle>,
    walls: Vec<Mesh>,
    /// Shading on top of the walls (darker towards their outer edges): its picture, and the walls'
    /// outline with positions in that picture as texture coordinates.
    wall_shade: Option<(ColorImage, Mesh)>,
    wall_shade_tex: Option<TextureHandle>,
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
        // Blends reach in from a few squares around the blocks.
        let m = FIELD_REACH + 1;
        let (x0, y0) = ((bx0 * CHUNK).saturating_sub(m), (by0 * CHUNK).saturating_sub(m));
        let (x1, y1) = ((bx1 * CHUNK + m).min(plane.width), (by1 * CHUNK + m).min(plane.height));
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
        ctx: &Context,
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
        // Rebuilding many blocks at once (a zoom past a detail step, a big edit) is spread over
        // frames: blocks already built keep showing until their turn comes.
        let start = std::time::Instant::now();
        let mut postponed = false;
        for by in by0..by1 {
            for bx in bx0..bx1 {
                let id = (plane_index, bx, by);
                let key = content_key(plane, bx, by, detail);
                let block = self.blocks.entry(id).or_default();
                let fresh = block.key == key && block.looks_sig == looks_sig(&block.used, looks) && block.built;
                if !fresh && block.built && start.elapsed().as_secs_f32() > REBUILD_BUDGET {
                    postponed = true;
                } else if !fresh {
                    *block = build_block(plane, looks, bx, by, detail);
                    block.key = key;
                    block.built = true;
                    block.looks_sig = looks_sig(&block.used, looks);
                    block.built_tex = block.used.iter().map(|&t| looks.get(t as usize).copied().flatten().and_then(|l| l.tex)).collect();
                }
                block.swap.clear();
                for (&t, &old) in block.used.iter().zip(&block.built_tex) {
                    let now = looks.get(t as usize).copied().flatten().and_then(|l| l.tex);
                    if let (Some(old), Some(now)) = (old, now) {
                        if old != now && !block.swap.iter().any(|s| s.0 == old) {
                            block.swap.push((old, now));
                        }
                    }
                }
                if block.wall_shade_tex.is_none() {
                    if let Some((img, _)) = &block.wall_shade {
                        block.wall_shade_tex = Some(ctx.load_texture(format!("wall-shade-{bx}-{by}"), img.clone(), TextureOptions::LINEAR));
                    }
                }
                if block.wall_shadow_tex.is_none() {
                    if let Some((_, img)) = &block.wall_shadow {
                        block.wall_shadow_tex = Some(ctx.load_texture(format!("wall-shadow-{bx}-{by}"), img.clone(), TextureOptions::LINEAR));
                    }
                }
                block.last_frame = self.frame;
                keys.push(id);
            }
        }
        if postponed {
            ctx.request_repaint();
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
                    0 => b.base.iter().for_each(|m| emit(painter, m, f, &b.swap)),
                    1 => b.over.iter().for_each(|m| emit(painter, m, f, &b.swap)),
                    _ => emit(painter, &b.shade, f, &b.swap),
                }
            }
        }
    }

    /// Edge walls and their shadows.
    pub fn draw_walls(&self, painter: &Painter, f: &Frame) {
        for k in &f.keys {
            if let Some(b) = self.blocks.get(k) {
                if let (Some((area, _)), Some(tex)) = (&b.wall_shadow, &b.wall_shadow_tex) {
                    let mut m = Mesh::with_texture(tex.id());
                    m.add_rect_with_uv(*area, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    emit(painter, &m, f, &[]);
                }
            }
        }
        for k in &f.keys {
            if let Some(b) = self.blocks.get(k) {
                b.walls.iter().for_each(|m| emit(painter, m, f, &b.swap));
                if let (Some((_, m)), Some(tex)) = (&b.wall_shade, &b.wall_shade_tex) {
                    let mut m = m.clone();
                    m.texture_id = tex.id();
                    emit(painter, &m, f, &[]);
                }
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
fn emit(painter: &Painter, m: &Mesh, f: &Frame, swap: &[(TextureId, TextureId)]) {
    if m.indices.is_empty() {
        return;
    }
    let tex = swap.iter().find(|s| s.0 == m.texture_id).map_or(m.texture_id, |s| s.1);
    let mut out = Mesh::with_texture(tex);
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
    let m = FIELD_REACH + 1;
    let (x0, y0) = ((bx * CHUNK).saturating_sub(m), (by * CHUNK).saturating_sub(m));
    let (x1, y1) = (((bx + 1) * CHUNK + m).min(plane.width), ((by + 1) * CHUNK + m).min(plane.height));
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
            for e in [Edge::V { x, y }, Edge::H { x, y }] {
                row.push(plane.wall_height(e) as u8);
                row.push(plane.slope(e) as u8);
                if let Some(w) = plane.window(e) {
                    row.push(w.align as u8 + 1 + 8 * w.fresh_pattern as u8);
                    row.extend_from_slice(&w.size.to_bits().to_le_bytes());
                }
            }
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

/// Value for a setting of 1..=4 (any value between): `at` holds the values at 1, 2, 3 and 4.
fn levels(v: f32, at: [f32; 4]) -> f32 {
    let v = v.clamp(1.0, 4.0) - 1.0;
    let i = (v.floor() as usize).min(2);
    at[i] + (at[i + 1] - at[i]) * (v - i as f32)
}

/// How far a border wanders from the grid line (in squares). Straight (4) = not at all.
fn amplitude(straightness: f32) -> f32 {
    levels(straightness, [0.24, 0.15, 0.07, 0.0])
}

/// How far (in squares) a floor fades out across its border. Crisp (1) = a hard edge. The
/// same for drawn borders and smooth fields, so the two meet without a jump.
fn feather(fuzziness: f32) -> f32 {
    levels(fuzziness, [0.0, 0.3, 1.0, 2.0])
}

/// Width (in squares) of a soft blend drawn as a smooth field: each terrain fades into its
/// neighbours by its distance to them (the way round walls), so the blend follows the real shape
/// of the patches, with rounded corners and no steps. Only Crisp borders (no blend at all) keep
/// the drawn, hard edge.
fn field_width(fuzziness: f32) -> f32 {
    let w = feather(fuzziness);
    if w < 0.01 { 0.0 } else { w.max(0.08) }
}

/// How far (in squares) a soft blend may reach from its patch.
const FIELD_REACH: u32 = 3;

/// Slow wander of a soft blend's width, as a share of the width.
const FIELD_NOISE: f32 = 0.15;

/// Smooth 2D noise in about -1..1 with finer detail (for ragged soft edges).
fn fbm2(seed: u32, x: f32, y: f32) -> f32 {
    (0.6 * noise2(seed, x, y) + 0.3 * noise2(seed ^ 0x68e3_1da4, x * 2.7 + 13.1, y * 2.7 - 7.3) + 0.15 * noise2(seed ^ 0x1b56_c4e9, x * 6.1, y * 6.1)) * 1.25
}

/// Does the border between these two floors blend as a field (see `field_width`)?
fn field_pair(a: &Side, b: &Side) -> bool {
    let ok = |s: &Side| s.look.is_some_and(|l| l.tex.is_some() && !l.wall);
    a.rank != b.rank && ok(a) && ok(b) && !crisp(a) && !crisp(b) && field_width(blend_rules(a, b).look.map_or(1.0, |l| l.fuzziness)) > 0.0
}

/// Which of two floors fades out over the other: a patch with its own look, or else the softer
/// one. None when they are alike (the blend then lies evenly across the border).
fn blend_winner<'s>(a: &'s Side, b: &'s Side) -> Option<&'s Side> {
    let custom = |s: &Side| s.look.is_some_and(|l| l.custom);
    let soft = |s: &Side| s.look.map_or(1.0, |l| l.fuzziness);
    if custom(a) != custom(b) {
        Some(if custom(a) { a } else { b })
    } else if (soft(a) - soft(b)).abs() > 0.01 {
        Some(if soft(a) > soft(b) { a } else { b })
    } else {
        None
    }
}

/// The floor whose blend setting applies between two floors.
fn blend_rules<'s>(a: &'s Side, b: &'s Side) -> &'s Side {
    blend_winner(a, b).unwrap_or_else(|| top_of(a, b))
}

/// Brightness change per level of height (lower ground darker, higher ground brighter).
const HEIGHT_STEP: f32 = 0.08;

/// Darkening of lower ground: a black overlay (premultiplied), the same as multiplying the
/// colours, so they stay just as saturated.
fn tint_of(e: i32) -> [f32; 4] {
    [0.0, 0.0, 0.0, (-e).max(0) as f32 * HEIGHT_STEP * 255.0]
}

/// Brightening of higher ground: the floor's own picture added on top at this strength
/// (additive), which brightens it without washing it out.
fn lift_of(e: i32) -> [f32; 4] {
    let k = e.max(0) as f32 * HEIGHT_STEP * 255.0;
    [k, k, k, 0.0]
}

/// Height tint of one square. It is constant inside the square and fades into the neighbours'
/// tint over a short distance at the borders, so it never shows a hard, straight grid edge (the
/// rough cliff shadow marks the edge instead).
fn height_tint(plane: &Plane, x: u32, y: u32, m: &mut Mesh, tint_of: fn(i32) -> [f32; 4], uv: &dyn Fn(Pos2) -> Pos2) {
    let e = |dx: i32, dy: i32| -> i32 {
        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
        if plane.contains(nx, ny) { plane.elevation_at(nx as u32, ny as u32) as i32 } else { plane.elevation_at(x, y) as i32 }
    };
    let mut any = false;
    for dy in -1..=1 {
        for dx in -1..=1 {
            any |= e(dx, dy) != 0;
        }
    }
    if !any {
        return;
    }
    // Sloped sides (left, right, top, bottom): the height runs smoothly across them, from the
    // middle of this square to the middle of the neighbour, instead of stepping.
    let slope = [
        plane.slope(Edge::V { x, y }),
        plane.slope(Edge::V { x: x + 1, y }),
        plane.slope(Edge::H { x, y }),
        plane.slope(Edge::H { x, y: y + 1 }),
    ];
    // The tint of a height between whole levels: in between the tints of the levels around it.
    let tint_at = |h: f32| -> [f32; 4] {
        let (lo, hi) = (h.floor(), h.ceil());
        let (a, b) = (tint_of(lo as i32), tint_of(hi as i32));
        let k = h - lo;
        [0, 1, 2, 3].map(|i| a[i] + (b[i] - a[i]) * k)
    };
    // Height inside this square at (fx, fy), with its sloped sides.
    let e0 = e(0, 0) as f32;
    let height = |fx: f32, fy: f32| -> f32 {
        let mut h = e0;
        for (k, (dx, dy, d)) in [(-1, 0, fx), (1, 0, 1.0 - fx), (0, -1, fy), (0, 1, 1.0 - fy)].into_iter().enumerate() {
            if slope[k] {
                h += (e(dx, dy) as f32 - e0) / 2.0 * (1.0 - d).max(0.0);
            }
        }
        h
    };
    const F: f32 = 0.22;
    let sloped = slope.iter().any(|&s| s);
    let xs: &[f32] = if sloped { &[0.0, F, 0.5, 1.0 - F, 1.0] } else { &[0.0, F, 1.0 - F, 1.0] };
    let n = xs.len();
    let start = m.vertices.len() as u32;
    for (j, &fy) in xs.iter().enumerate() {
        for (i, &fx) in xs.iter().enumerate() {
            // Which neighbours this point is shared with (none across sloped sides: the height
            // there already runs over smoothly).
            let sx = if i == 0 && !slope[0] { -1 } else if i == n - 1 && !slope[1] { 1 } else { 0 };
            let sy = if j == 0 && !slope[2] { -1 } else if j == n - 1 && !slope[3] { 1 } else { 0 };
            let mut tints = vec![tint_at(height(fx, fy))];
            if sx != 0 { tints.push(tint_of(e(sx, 0))); }
            if sy != 0 { tints.push(tint_of(e(0, sy))); }
            if sx != 0 && sy != 0 { tints.push(tint_of(e(sx, sy))); }
            let mut acc = [0.0f32; 4];
            for t in &tints {
                for k in 0..4 {
                    acc[k] += t[k] / tints.len() as f32;
                }
            }
            let pos = pos2(x as f32 + fx, y as f32 + fy);
            m.vertices.push(Vertex { pos, uv: uv(pos), color: Color32::from_rgba_premultiplied(acc[0] as u8, acc[1] as u8, acc[2] as u8, acc[3] as u8) });
        }
    }
    let n = n as u32;
    for j in 0..n - 1 {
        for i in 0..n - 1 {
            let a = start + j * n + i;
            m.indices.extend_from_slice(&[a, a + 1, a + n + 1, a, a + n + 1, a + n]);
        }
    }
}

/// Cross-section of the shadow at a height change, from the edge towards the lower side:
/// (distance, colour) stops. It starts with a faint light rim on the high side and fades in over a
/// short distance, so the edge reads as a soft cliff instead of a drawn line.
fn cliff_profile(diff: i32) -> Vec<(f32, Color32)> {
    let d = diff.abs().clamp(1, 8) as f32;
    let width = 0.18 + 0.075 * d;
    let dark = (0.32 + 0.07 * d).min(0.72);
    let a = |k: f32| Color32::from_black_alpha((dark * k * 255.0) as u8);
    vec![(-0.07, Color32::TRANSPARENT), (-0.012, Color32::from_white_alpha(14)), (-0.011, a(0.0)), (0.035, a(0.9)), (width * 0.4, a(0.5)), (width, a(0.0))]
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
    /// Terrain as far as borders go: a patch with its own settings counts as its terrain.
    rank: u16,
    height: i32,
    look: Option<Look>,
}

impl Side {
    fn of(plane: &Plane, looks: &[Option<Look>], x: u32, y: u32) -> Self {
        let t = plane.floor_at(x, y);
        let look = if t == NONE { None } else { looks.get(t as usize).copied().flatten() };
        let wall = look.is_some_and(|l| l.wall);
        let rank = look.map_or(t, |l| l.rank);
        Side { t, rank, height: plane.elevation_at(x, y) as i32 + if wall { 6 } else { 0 }, look }
    }

    /// Place in the drawing order.
    fn key(&self) -> (u16, u16) {
        (self.rank, self.t)
    }
}

/// Which of two neighbouring floors lies on top: the one later in the map's list of floors
/// (drawn last), or the one that has a floor at all. Its settings decide the border.
fn top_of<'s>(a: &'s Side, b: &'s Side) -> &'s Side {
    match (a.look.is_some(), b.look.is_some()) {
        (true, false) => a,
        (false, true) => b,
        _ if b.key() > a.key() && b.t != NONE => b,
        _ => a,
    }
}

/// Whose settings decide the border between two floors: a patch with its own settings, else
/// the floor on top.
fn rules_of<'s>(a: &'s Side, b: &'s Side) -> &'s Side {
    match (a.look.is_some_and(|l| l.custom), b.look.is_some_and(|l| l.custom)) {
        (true, false) => a,
        (false, true) => b,
        _ => top_of(a, b),
    }
}

/// Roughness of a border between two floors: the floor on top decides.
fn border_amp(a: &Side, b: &Side) -> f32 {
    amplitude(rules_of(a, b).look.map_or(4.0, |l| l.straightness))
}

/// How far apart the bumps of a rough border are: the floor on top decides.
fn border_spacing(a: &Side, b: &Side) -> f32 {
    rules_of(a, b).look.map_or(1.0, |l| l.spacing).clamp(0.3, 4.0)
}

/// Width of the soft blend across a border: the floor on top decides.
fn border_feather(a: &Side, b: &Side) -> f32 {
    if crisp(a) || crisp(b) {
        return 0.0;
    }
    feather(blend_rules(a, b).look.map_or(1.0, |l| l.fuzziness))
}

/// A floor set to Crisp keeps a sharp edge against every neighbour, however soft that one is.
fn crisp(s: &Side) -> bool {
    s.look.is_some_and(|l| !l.wall && feather(l.fuzziness) < 0.01)
}

fn differs(a: &Side, b: &Side) -> bool {
    a.rank != b.rank || a.height != b.height
}

/// Mesh builder that groups textured geometry by terrain, in a fixed order.
#[derive(Default)]
struct Layers {
    by_terrain: BTreeMap<(u16, u16), Mesh>,
}

impl Layers {
    /// The mesh for a terrain, by its place in the drawing order (see `Side::key`).
    fn mesh(&mut self, key: (u16, u16), tex: TextureId) -> &mut Mesh {
        self.by_terrain.entry(key).or_insert_with(|| Mesh::with_texture(tex))
    }
    fn into_vec(self) -> Vec<Mesh> {
        self.by_terrain.into_values().filter(|m| !m.indices.is_empty()).collect()
    }
}

fn world_uv(look: &Look, p: Pos2) -> Pos2 {
    // Undo the picture's orientation: mirror back, then turn back.
    let mut q = p;
    if look.turn.mirrored() {
        q.x = -q.x;
    }
    for _ in 0..look.turn.quarters() {
        q = pos2(q.y, -q.x);
    }
    pos2(q.x / look.repeat.0, q.y / look.repeat.1)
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

/// A rounded corner: at a grid point where one square differs from the other three, that
/// square's corner is cut off by a curve (a fillet) and given to the other three.
struct Corner {
    /// Grid point.
    p: Pos2,
    /// Direction from the point into the cut square (each -1 or 1).
    dir: Vec2,
    cut: Side,
    rest: Side,
    radius: f32,
}

fn corner_at(plane: &Plane, looks: &[Option<Look>], x: u32, y: u32, detail: Detail) -> Option<Corner> {
    if detail == Detail::Low || x == 0 || y == 0 || x >= plane.width || y >= plane.height {
        return None;
    }
    // Floors stay straight along edge walls.
    if [Edge::V { x, y: y - 1 }, Edge::V { x, y }, Edge::H { x: x - 1, y }, Edge::H { x, y }].iter().any(|&e| plane.wall(e) != NONE) {
        return None;
    }
    let cells = [(x - 1, y - 1, -1.0, -1.0), (x, y - 1, 1.0, -1.0), (x - 1, y, -1.0, 1.0), (x, y, 1.0, 1.0)];
    let sides: Vec<Side> = cells.iter().map(|&(cx, cy, _, _)| Side::of(plane, looks, cx, cy)).collect();
    for i in 0..4 {
        let others: Vec<&Side> = (0..4).filter(|&j| j != i).map(|j| &sides[j]).collect();
        let same = others.iter().all(|o| !differs(o, others[0]));
        if same && differs(&sides[i], others[0]) {
            let amp = border_amp(&sides[i], others[0]);
            // Straight borders keep sharp corners, unless they blend softly: then the corner
            // is rounded off a little, as a blur would.
            // (Only outer corners of the floor on top: inner ones blend well by themselves.)
            let outer = std::ptr::eq(top_of(&sides[i], others[0]), &sides[i]);
            let radius = if amp > 0.0 { 0.14 + amp * 1.3 } else if outer { border_feather(&sides[i], others[0]) * 0.35 } else { 0.0 };
            if radius == 0.0 {
                return None;
            }
            return Some(Corner {
                p: pos2(x as f32, y as f32),
                dir: vec2(cells[i].2, cells[i].3),
                cut: sides[i],
                rest: *others[0],
                radius,
            });
        }
    }
    None
}

fn build_block(plane: &Plane, looks: &[Option<Look>], bx: u32, by: u32, detail: Detail) -> Block {
    let (x0, y0) = (bx * CHUNK, by * CHUNK);
    let (x1, y1) = ((x0 + CHUNK).min(plane.width), (y0 + CHUNK).min(plane.height));
    let mut used = vec![false; 0];
    let mut base = Layers::default();
    let mut flat = Mesh::default();
    let mut over = Layers::default();
    let mut shade = Mesh::default();
    let mut lift = Layers::default();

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
                    // Each corner gets its own picture position, so turned pictures work too.
                    let m = base.mesh(s.key(), tex);
                    let i = m.vertices.len() as u32;
                    for p in [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()] {
                        m.vertices.push(Vertex { pos: p, uv: world_uv(&l, p), color: Color32::WHITE });
                    }
                    m.indices.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
                }
                Some(l) => flat.add_colored_rect(r, l.placeholder),
                None => flat.add_colored_rect(r, Color32::from_rgb(110, 40, 60)),
            }
            height_tint(plane, x, y, &mut shade, tint_of, &|_| WHITE_UV);
            if let Some(l @ Look { tex: Some(tex), .. }) = s.look {
                if plane.elevation_at(x, y) > 0 || detail != Detail::Low {
                    height_tint(plane, x, y, lift.mesh(s.key(), tex), lift_of, &|p| world_uv(&l, p));
                }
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
                let spacing = border_spacing(&a, &b);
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
                    differs(&na, &nb) && (namp - amp).abs() < 1e-4 && (border_spacing(&na, &nb) - spacing).abs() < 1e-4
                };
                let (keep_start, keep_end) = (continues(-1), continues(1));
                // Rounded corners take over the last bit of the edge.
                let (end_x, end_y) = if vertical { (x, y + 1) } else { (x + 1, y) };
                let trim_s = if detail != Detail::Low { corner_at(plane, looks, x, y, detail).map_or(0.0, |c| c.radius) } else { 0.0 };
                let trim_e = if detail != Detail::Low { corner_at(plane, looks, end_x, end_y, detail).map_or(0.0, |c| c.radius) } else { 0.0 };
                let (line, t0) = if vertical { (x, y) } else { (y, x) };
                let (ta, tb) = (t0 as f32 + trim_s, t0 as f32 + 1.0 - trim_e);
                let seed = hash32(line.wrapping_mul(2).wrapping_add(vertical as u32) ^ 0xa5a5_1234);
                let n = if vertical { vec2(1.0, 0.0) } else { vec2(0.0, 1.0) };
                let pts: Vec<Pos2> = (0..=segs)
                    .map(|i| {
                        let t = ta + (tb - ta) * i as f32 / segs as f32;
                        if vertical { pos2(x as f32, t) } else { pos2(t, y as f32) }
                    })
                    .collect();
                let o: Vec<f32> = (0..=segs)
                    .map(|i| {
                        if amp == 0.0 {
                            return 0.0;
                        }
                        let t = ta + (tb - ta) * i as f32 / segs as f32;
                        let ts = if keep_start { 1.0 } else { smooth((t - ta) / 0.4) };
                        let te = if keep_end { 1.0 } else { smooth((tb - t) / 0.4) };
                        amp * fractal(seed, t / spacing) * ts.min(te)
                    })
                    .collect();
                let zero = vec![0.0; o.len()];

                // The floor on top owns the edge: the floor below reaches across the line only
                // where the top's rough edge lies on the top's side, then the top floor is drawn
                // up to its edge and fades out softly across it.
                if a.rank != b.rank && detail != Detail::Low && !(field_pair(&a, &b) && !walled(x, y)) {
                    let top = top_of(&a, &b);
                    let (low, st) = if std::ptr::eq(top, &a) { (&b, 1.0f32) } else { (&a, -1.0f32) };
                    // Walls separate floors: no blending underneath (or through) them.
                    let fw = if walled(x, y) { 0.0 } else { border_feather(&a, &b) };
                    let fseed = seed ^ 0x6c8e_9cf5;
                    // Distance of the edge from the line, towards the floor below; the blend width,
                    // varying a little along the edge so the blend looks natural.
                    let d: Vec<f32> = o.iter().map(|v| v * st).collect();
                    let bw: Vec<f32> = (0..=segs)
                        .map(|i| {
                            let t = ta + (tb - ta) * i as f32 / segs as f32;
                            fw * (1.0 + 0.45 * fractal(fseed, t * 1.3))
                        })
                        .collect();
                    // Narrow drawn blends lie evenly across the edge (fading out from it would
                    // leave the corners bare); wide ones are smooth fields, see `blend_fields`.
                    let h: Vec<f32> = bw.iter().map(|w| w * 0.5).collect();
                    let solid = vec![Color32::WHITE; o.len()];
                    if let Some(l @ Look { tex: Some(tex), .. }) = low.look {
                        let reach: Vec<f32> = d.iter().zip(&h).map(|(d, h)| (d - h).min(0.0) * st).collect();
                        band(over.mesh(low.key(), tex), &pts, n, &zero, &reach, &solid, &solid, &|p| world_uv(&l, p));
                    }
                    if let Some(l @ Look { tex: Some(tex), .. }) = top.look {
                        let uv = |p: Pos2| world_uv(&l, p);
                        let m = over.mesh(top.key(), tex);
                        let inner: Vec<f32> = d.iter().zip(&h).map(|(d, h)| (d - h).max(0.0) * st).collect();
                        band(m, &pts, n, &zero, &inner, &solid, &solid, &uv);
                        if fw > 0.0 {
                            // Several steps so the fade follows a smooth curve, with a mottled
                            // look in the middle so it blends like paint rather than a gradient.
                            const STEPS: usize = 8;
                            let at = |k: usize| -> Vec<f32> { d.iter().zip(&h).zip(&bw).map(|((d, h), w)| (d - h + w * k as f32 / STEPS as f32) * st).collect() };
                            let alpha = |k: usize| -> Vec<Color32> {
                                let s = k as f32 / STEPS as f32;
                                (0..=segs)
                                    .map(|i| {
                                        let t = ta + (tb - ta) * i as f32 / segs as f32;
                                        let mottle = 0.35 * fractal(fseed ^ (k as u32).wrapping_mul(0x9e37_79b9), t * 2.2) * (std::f32::consts::PI * s).sin();
                                        Color32::from_white_alpha(((1.0 - smooth(s) + mottle).clamp(0.0, 1.0) * 255.0) as u8)
                                    })
                                    .collect()
                            };
                            for k in 0..STEPS {
                                band(m, &pts, n, &at(k), &at(k + 1), &alpha(k), &alpha(k + 1), &uv);
                            }
                        }
                    }
                }

                // Shadow from the higher side onto the lower side, starting at the rough edge
                // (none where the ground slopes).
                let sloped = plane.slope(if vertical { Edge::V { x, y } } else { Edge::H { x, y } });
                if a.height != b.height && !sloped {
                    let (high, sign) = if a.height > b.height { (&a, 1.0f32) } else { (&b, -1.0f32) };
                    if !high.look.is_some_and(|l| l.casts_no_shadow) {
                        let prof = cliff_profile(a.height - b.height);
                        for w in prof.windows(2) {
                            let d0: Vec<f32> = o.iter().map(|v| v + sign * w[0].0).collect();
                            let d1: Vec<f32> = o.iter().map(|v| v + sign * w[1].0).collect();
                            band(&mut shade, &pts, n, &d0, &d1, &vec![w[0].1; o.len()], &vec![w[1].1; o.len()], &flat_uv);
                        }
                    }
                }

                // Optional dark outline (terrain setting "black border").
                if a.rank != b.rank && (a.look.is_some_and(|l| l.black_border) || b.look.is_some_and(|l| l.black_border)) {
                    let w0: Vec<f32> = o.iter().map(|v| v - 0.025).collect();
                    let w1: Vec<f32> = o.iter().map(|v| v + 0.025).collect();
                    let c = vec![Color32::from_black_alpha(200); o.len()];
                    band(&mut shade, &pts, n, &w0, &w1, &c, &c, &flat_uv);
                }
            }
        }
    }

    // Rounded corners.
    let arc_segs = (segs / 2).max(4);
    for y in y0..y1 {
        for x in x0..x1 {
            let Some(c) = corner_at(plane, looks, x, y, detail) else { continue };
            let r = c.radius;
            let centre = c.p + c.dir * r;
            // From the centre, the curve faces the grid point: angles between -dir.x and -dir.y.
            let a0 = (0.0f32).atan2(-c.dir.x);
            let mut a1 = (-c.dir.y).atan2(0.0);
            if (a1 - a0).abs() > std::f32::consts::PI {
                a1 += if a1 < a0 { std::f32::consts::TAU } else { -std::f32::consts::TAU };
            }
            let amp = border_amp(&c.cut, &c.rest);
            let spacing = border_spacing(&c.cut, &c.rest);
            let seed = hash32(x.wrapping_mul(7919) ^ y.wrapping_mul(104_729) ^ 0x51ed);
            let dirs: Vec<Vec2> = (0..=arc_segs).map(|k| {
                let a = a0 + (a1 - a0) * k as f32 / arc_segs as f32;
                vec2(a.cos(), a.sin())
            }).collect();
            let rho: Vec<f32> = (0..=arc_segs).map(|k| {
                let s = k as f32 / arc_segs as f32;
                r + amp * 0.6 * fractal(seed, s * 2.5 / spacing) * (std::f32::consts::PI * s).sin()
            }).collect();
            let arc: Vec<Pos2> = (0..=arc_segs).map(|k| centre + dirs[k] * rho[k]).collect();
            mark(&mut used, c.cut.t);
            mark(&mut used, c.rest.t);
            // The rest's terrain fills the cut-off corner, fading softly into the cut square.
            if c.cut.rank != c.rest.rank && !field_pair(&c.cut, &c.rest) {
                if let Some(l @ Look { tex: Some(tex), .. }) = c.rest.look {
                    let fw = border_feather(&c.cut, &c.rest);
                    let m = over.mesh(c.rest.key(), tex);
                    let start = m.vertices.len() as u32;
                    m.vertices.push(Vertex { pos: c.p, uv: world_uv(&l, c.p), color: Color32::WHITE });
                    for p in &arc {
                        m.vertices.push(Vertex { pos: *p, uv: world_uv(&l, *p), color: Color32::WHITE });
                    }
                    for k in 0..arc_segs as u32 {
                        m.indices.extend_from_slice(&[start, start + 1 + k, start + 2 + k]);
                    }
                    let inner: Vec<Pos2> = (0..=arc_segs).map(|k| centre + dirs[k] * (rho[k] - fw).max(0.0)).collect();
                    let s2 = m.vertices.len() as u32;
                    for k in 0..=arc_segs {
                        m.vertices.push(Vertex { pos: arc[k], uv: world_uv(&l, arc[k]), color: Color32::WHITE });
                        m.vertices.push(Vertex { pos: inner[k], uv: world_uv(&l, inner[k]), color: Color32::TRANSPARENT });
                    }
                    for k in 0..arc_segs as u32 {
                        let a = s2 + k * 2;
                        m.indices.extend_from_slice(&[a, a + 1, a + 3, a, a + 3, a + 2]);
                    }
                }
            }
            // Shadow along the curve, on the lower side (none where the ground slopes).
            let sloped = [Edge::V { x, y: y - 1 }, Edge::V { x, y }, Edge::H { x: x - 1, y }, Edge::H { x, y }].iter().any(|&e| plane.slope(e));
            if c.cut.height != c.rest.height && !sloped {
                let cut_high = c.cut.height > c.rest.height;
                let high = if cut_high { &c.cut } else { &c.rest };
                if !high.look.is_some_and(|l| l.casts_no_shadow) {
                    // Away from the centre = towards the rest (lower when the cut square is high).
                    let sign = if cut_high { 1.0 } else { -1.0 };
                    let at = |k: usize, d: f32| centre + dirs[k] * (rho[k] + sign * d).max(0.0);
                    let prof = cliff_profile(c.cut.height - c.rest.height);
                    for w in prof.windows(2) {
                        let (d0, d1, col0, col1) = (w[0].0, w[1].0, w[0].1, w[1].1);
                        let s0 = shade.vertices.len() as u32;
                        for k in 0..=arc_segs {
                            shade.vertices.push(Vertex { pos: at(k, d0), uv: WHITE_UV, color: col0 });
                            shade.vertices.push(Vertex { pos: at(k, d1), uv: WHITE_UV, color: col1 });
                        }
                        for k in 0..arc_segs as u32 {
                            let a = s0 + k * 2;
                            shade.indices.extend_from_slice(&[a, a + 1, a + 3, a, a + 3, a + 2]);
                        }
                    }
                }
            }
        }
    }

    // Soft blends as smooth fields.
    if detail != Detail::Low {
        blend_fields(plane, looks, (x0, x1, y0, y1), detail, &mut over, &mut used);
    }

    // Edge walls.
    let mut walls = Layers::default();
    let mut wall_flat = Mesh::default();
    let last_x = (x1 == plane.width) as u32;
    let last_y = (y1 == plane.height) as u32;
    let mut pieces = wall_pieces(plane, x0, x1 + last_x, y0, y1 + last_y);
    // One shadow for all walls together (including those just outside the block), so it is
    // equally strong everywhere, also where wall pieces meet.
    let near = wall_pieces(
        plane,
        x0.saturating_sub(1),
        (x1 + 2).min(plane.width + 1),
        y0.saturating_sub(1),
        (y1 + 2).min(plane.height + 1),
    );
    let wall_shadow = wall_shadow_image(&near, Rect::from_min_max(pos2(x0 as f32, y0 as f32), pos2(x1 as f32, y1 as f32)));
    // Vertical pieces first, so horizontal ones cover the corners: always the same order,
    // so nothing flickers.
    pieces.sort_by_key(|p| !p.0);
    let shade_area = Rect::from_min_max(pos2(x0 as f32, y0 as f32), pos2(x1 as f32, y1 as f32)).expand(0.45);
    let straightness = |t: u16| looks.get(t as usize).copied().flatten().map_or(4.0, |l| l.straightness);
    let shape_of = |vertical: bool, t: u16, r: Rect| {
        let st = straightness(t);
        WallShape::new(plane, vertical, r, st, wall_segments(detail, st))
    };
    let shade_img = if detail != Detail::Low {
        let shapes: Vec<WallShape> = near.iter().map(|&(v, t, r)| shape_of(v, t, r)).collect();
        wall_shade_image(&shapes, shade_area)
    } else {
        None
    };
    let mut shade_mesh = Mesh::default();
    let mut wall_lift = Layers::default();
    for &(vertical, t, r) in &pieces {
        mark(&mut used, t);
        let look = looks.get(t as usize).copied().flatten();
        let shape = shape_of(vertical, t, r);
        let c = r.center();
        let edge = if vertical { Edge::V { x: c.x.round() as u32, y: c.y.floor() as u32 } } else { Edge::H { x: c.x.floor() as u32, y: c.y.round() as u32 } };
        // Height: lower walls darker, higher ones brighter, exactly like floors.
        let e = plane.wall_height(edge) as i32;
        let dark = 1.0 - tint_of(e)[3] / 255.0;
        let tint = Color32::from_rgb(
            (WALL_TINT.r() as f32 * dark) as u8,
            (WALL_TINT.g() as f32 * dark) as u8,
            (WALL_TINT.b() as f32 * dark) as u8,
        );
        match look {
            // The picture lies the same way on all walls, so joints always match up (unless the
            // terrain asks for it to be turned on vertical walls, e.g. for planks).
            Some(l @ Look { tex: Some(tex), .. }) => {
                let l = if vertical && l.turn_on_vertical_walls { Look { turn: l.turn.turned(), ..l } } else { l };
                shape.fill(walls.mesh((t, t), tex), &|p| world_uv(&l, p), tint);
                if let Some(w) = plane.window(edge) {
                    // The window's part of the wall, lowered: drawn again darker, and with the
                    // picture laid anew if asked (so bricks do not run on into the sill).
                    let start = match edge {
                        Edge::V { y, .. } => y as f32,
                        Edge::H { x, .. } => x as f32,
                    };
                    let (s0, s1) = w.span();
                    let gap = |at_corner: bool| if at_corner { 0.09 } else { 0.0 };
                    let (a0, a1) = (start + s0 + gap(s0 <= 0.0), start + s1 - gap(s1 >= 1.0));
                    if a1 - a0 > 0.02 {
                        let shift = if w.fresh_pattern {
                            let h = hash32(start.to_bits() ^ (vertical as u32) << 31 ^ c.x.to_bits().rotate_left(7) ^ c.y.to_bits());
                            vec2(0.31 + (h & 0xff) as f32 / 255.0 * l.repeat.0, 0.57 + (h >> 8 & 0xff) as f32 / 255.0 * l.repeat.1)
                        } else {
                            Vec2::ZERO
                        };
                        shape.sill(walls.mesh((t, t), tex), &|p| world_uv(&l, p + shift), (a0, a1), w.width, tint);
                    }
                }
                if e > 0 {
                    let k = lift_of(e)[0].round().min(255.0) as u8;
                    shape.fill(wall_lift.mesh((t, t), tex), &|p| world_uv(&l, p), Color32::from_rgba_premultiplied(k, k, k, 0));
                }
            }
            Some(l) => shape.fill(&mut wall_flat, &|_| pos2(0.0, 0.0), l.placeholder),
            None => shape.fill(&mut wall_flat, &|_| pos2(0.0, 0.0), Color32::from_rgb(110, 40, 60)),
        }
        if shade_img.is_some() {
            let to_uv = |p: Pos2| pos2((p.x - shade_area.min.x) / shade_area.width(), (p.y - shade_area.min.y) / shade_area.height());
            shape.fill(&mut shade_mesh, &to_uv, Color32::WHITE);
        }
    }
    // A wall piece order that puts all vertical pieces of every texture first would need one mesh
    // per texture and direction; corners of different wall textures are rare, so one mesh each.
    let mut base_v = base.into_vec();
    base_v.push(flat);
    let mut walls_v = walls.into_vec();
    walls_v.push(wall_flat);
    walls_v.extend(wall_lift.into_vec());
    let wall_shade = shade_img.map(|img| (img, shade_mesh));
    Block {
        used: used.iter().enumerate().filter(|(_, s)| **s).map(|(i, _)| i as u16).collect(),
        base: base_v,
        over: { let mut v = over.into_vec(); v.extend(lift.into_vec()); v },
        shade,
        wall_shadow,
        walls: walls_v,
        wall_shade,
        ..Default::default()
    }
}


/// The rectangles of the edge walls on the grid lines in `xa..xb` x `ya..yb`.
pub fn wall_pieces(plane: &Plane, xa: u32, xb: u32, ya: u32, yb: u32) -> Vec<(bool, u16, Rect)> {
    let h = WALL_HALF;
    let wall = |e: Edge| -> bool { plane.wall(e) != NONE };
    let mut pieces: Vec<(bool, u16, Rect)> = Vec::new();
    for y in ya..yb {
        for x in xa..xb {
            // Horizontal: runs through corners (extends over them).
            let t = plane.wall(Edge::H { x, y });
            if t != NONE && x < plane.width {
                // A vertical wall running straight through the end point (T-junction): stop
                // against it, so it stays one unbroken wall.
                let through = |px: u32| y > 0 && wall(Edge::V { x: px, y: y - 1 }) && y < plane.height && wall(Edge::V { x: px, y });
                let left = if x > 0 && wall(Edge::H { x: x - 1, y }) { 0.0 } else if through(x) { -h } else { h };
                let right = if wall(Edge::H { x: x + 1, y }) { 0.0 } else if through(x + 1) { -h } else { h };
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
    pieces
}

/// Walls are drawn a little darker than their picture, so the light middle and the shaded
/// sides read as a rounded, solid top.
const WALL_TINT: Color32 = Color32::from_rgb(232, 230, 226);
/// How far the darkening on a wall's sides reaches in (squares), and how dark it gets.
const WALL_EDGE_SHADE: f32 = 0.12;
const WALL_EDGE_ALPHA: f32 = 145.0;
/// Pixels per square of the wall shading picture.
const SHADE_RES: f32 = 40.0;

/// Smooth 2D noise in about -1..1 (value noise on a grid, two octaves).
fn noise2(seed: u32, x: f32, y: f32) -> f32 {
    let layer = |seed: u32, x: f32, y: f32| {
        let (ix, iy) = (x.floor(), y.floor());
        let (fx, fy) = (x - ix, y - iy);
        let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
        let v = |dx: i32, dy: i32| rnd(seed ^ hash32((ix as i32 + dx) as u32).wrapping_mul(31), iy as i32 + dy);
        let top = v(0, 0) + (v(1, 0) - v(0, 0)) * sx;
        let bottom = v(0, 1) + (v(1, 1) - v(0, 1)) * sx;
        top + (bottom - top) * sy
    };
    0.65 * layer(seed, x, y) + 0.35 * layer(seed ^ 0x2545_f491, x * 2.3, y * 2.3)
}

/// Shading for the tops of all walls in `area`, treating joined walls as one shape: darker
/// towards the outer edges (following every chip of a rough wall), with an uneven, mottled
/// falloff so it reads as worn stone or plaster rather than a smooth tube.
fn wall_shade_image(shapes: &[WallShape], area: Rect) -> Option<ColorImage> {
    if shapes.is_empty() {
        return None;
    }
    let (w, hgt) = ((area.width() * SHADE_RES).ceil() as usize, (area.height() * SHADE_RES).ceil() as usize);
    let px = 1.0 / SHADE_RES;
    // Which pixels lie on top of a wall (all walls together).
    let mut inside = vec![false; w * hgt];
    for sh in shapes {
        // Pixel columns along the wall, rows across it.
        let (n_along, a_min, c_min, n_across) = if sh.vertical { (hgt, area.min.y, area.min.x, w) } else { (w, area.min.x, area.min.y, hgt) };
        for i in 0..sh.t.len().saturating_sub(1) {
            let (ta, tb) = (sh.t[i], sh.t[i + 1]);
            let ka = (((ta - a_min) / px - 0.5).ceil().max(0.0) as usize).min(n_along);
            let kb = (((tb - a_min) / px - 0.5).floor() as i64 + 1).clamp(0, n_along as i64) as usize;
            for k in ka..kb {
                let tc = a_min + (k as f32 + 0.5) * px;
                let f = if tb > ta { (tc - ta) / (tb - ta) } else { 0.0 };
                let s0 = sh.side0[i] + (sh.side0[i + 1] - sh.side0[i]) * f;
                let s1 = sh.side1[i] + (sh.side1[i + 1] - sh.side1[i]) * f;
                let ja = (((s0 - c_min) / px - 0.5).ceil().max(0.0) as usize).min(n_across);
                let jb = (((s1 - c_min) / px - 0.5).floor() as i64 + 1).clamp(0, n_across as i64) as usize;
                for j in ja..jb {
                    let idx = if sh.vertical { k * w + j } else { j * w + k };
                    inside[idx] = true;
                }
            }
        }
    }
    // Distance from each wall pixel to the nearest pixel outside the walls (only as far as the
    // shading reaches).
    let max_reach = WALL_EDGE_SHADE * 1.3;
    let rad = (max_reach * SHADE_RES).ceil() as i64 + 1;
    // Offsets to look at, nearest first: the first pixel outside found is the nearest one.
    let mut offsets: Vec<(i64, i64, i64)> = Vec::new();
    for dy in -rad..=rad {
        for dx in -rad..=rad {
            offsets.push((dx * dx + dy * dy, dx, dy));
        }
    }
    offsets.sort_unstable();
    // Pixels off the walls only show at the walls' very edge (where the picture is smoothed
    // between pixels): fully shaded, like the edge itself.
    let edge = Color32::from_black_alpha((WALL_EDGE_ALPHA * 0.8 * 0.9).clamp(0.0, 200.0) as u8);
    let mut any = false;
    let mut pixels = vec![edge; w * hgt];
    for iy in 0..hgt {
        for ix in 0..w {
            if !inside[iy * w + ix] {
                continue;
            }
            let d = {
                let mut best = i64::MAX;
                for &(q, dx, dy) in &offsets {
                    let (x, y) = (ix as i64 + dx, iy as i64 + dy);
                    if x < 0 || y < 0 || x >= w as i64 || y >= hgt as i64 {
                        continue;
                    }
                    if !inside[y as usize * w + x as usize] {
                        best = q;
                        break;
                    }
                }
                if best == i64::MAX { f32::INFINITY } else { ((best as f32).sqrt() - 0.5).max(0.0) * px }
            };
            let (x, y) = (area.min.x + ix as f32 * px, area.min.y + iy as f32 * px);
            // The edge band's width and strength wander a little along the wall.
            let n = noise2(0x7a3d, x * 7.0, y * 7.0);
            let reach = WALL_EDGE_SHADE * (1.0 + 0.3 * n);
            let s = (d / reach).clamp(0.0, 1.0);
            let body = (1.0 - s).powf(1.7);
            let mottle = 0.8 + 0.2 * noise2(0x1b87, x * 23.0, y * 23.0);
            let a = (WALL_EDGE_ALPHA * 0.8 * body * mottle).clamp(0.0, 200.0);
            any |= a > 0.5;
            pixels[iy * w + ix] = Color32::from_black_alpha(a as u8);
        }
    }
    any.then(|| ColorImage::new([w, hgt], pixels))
}

/// Outline of one wall piece: its two long sides follow the wall's line with a slight,
/// natural wobble (none at all for Straight walls, apart from a hint of texture).
struct WallShape {
    vertical: bool,
    /// Positions along the wall (x for horizontal walls, y for vertical ones).
    t: Vec<f32>,
    /// Across the wall: where the first (top / left) and second (bottom / right) side lie.
    side0: Vec<f32>,
    side1: Vec<f32>,
    /// Whether the first / last end is a free end (gets a soft edge like the sides).
    free0: bool,
    free1: bool,
}

/// How much a wall's sides wander (smooth, in squares) and how jagged they are (sharp chips).
fn wall_wobble(straightness: f32) -> (f32, f32) {
    (levels(straightness, [0.035, 0.022, 0.012, 0.0035]), levels(straightness, [0.032, 0.016, 0.005, 0.0]))
}

/// Noise in -1..1 that runs in straight lines between random points: sharp corners, like
/// chipped stone.
fn jag_noise(seed: u32, t: f32) -> f32 {
    let i = t.floor();
    let a = rnd(seed, i as i32);
    let b = rnd(seed, i as i32 + 1);
    a + (b - a) * (t - i)
}

/// Points along a wall per square: enough for its chips.
fn wall_segments(detail: Detail, straightness: f32) -> usize {
    match detail {
        Detail::Low => 1,
        Detail::Medium if straightness < 2.5 => 24,
        Detail::High if straightness < 2.5 => 72,
        d => d.segments(),
    }
}

impl WallShape {
    fn new(plane: &Plane, vertical: bool, r: Rect, straightness: f32, segs: usize) -> Self {
        let h = WALL_HALF;
        let (t0, t1, c) = if vertical { (r.min.y, r.max.y, r.center().x) } else { (r.min.x, r.max.x, r.center().y) };
        let (amp, jag) = wall_wobble(straightness);
        let n = ((t1 - t0) * segs as f32).ceil().max(1.0) as usize;
        let mut t: Vec<f32> = (0..=n).map(|i| t0 + (t1 - t0) * i as f32 / n as f32).collect();
        // Noise in map coordinates, so neighbouring pieces of the same wall line up.
        let line = c.round() as i32 as u32;
        let seed = hash32(line.wrapping_mul(2).wrapping_add(vertical as u32) ^ 0x3c6e_f372);
        // A gentle wander, plus (for rough walls) jagged chips with straight facets and the
        // odd deeper bite out of the edge.
        let wob = |side: u32, t: f32| {
            let s = seed ^ side.wrapping_mul(0x85eb_ca6b);
            let smooth = 0.75 * value_noise(s, t * 1.9) + 0.25 * value_noise(s ^ 0x5bd1_e995, t * 5.0);
            let chips = 0.6 * jag_noise(s ^ 0x1f12_3bb5, t * 8.0) + 0.4 * jag_noise(s ^ 0x7c3a_9d01, t * 21.0);
            let bite = ((jag_noise(s ^ 0x4a1b_7c2d, t * 3.3) - 0.45) * 2.0).max(0.0);
            amp * smooth + jag * (chips - 1.6 * bite)
        };
        // Grid points where other walls join this one's sides.
        let wall = |e: Edge| plane.wall(e) != NONE;
        let (mut joins0, mut joins1) = (Vec::new(), Vec::new());
        let l = c.round() as i32;
        for k in (t0.floor() as i32)..=(t1.ceil() as i32) {
            if k < 0 || l < 0 {
                continue;
            }
            let (ku, lu) = (k as u32, l as u32);
            // Horizontal piece on line y=l at x=k: vertical walls above / below.
            // Vertical piece on line x=l at y=k: horizontal walls to the left / right.
            let (before, after) = if vertical {
                (lu > 0 && wall(Edge::H { x: lu - 1, y: ku }), lu < plane.width && wall(Edge::H { x: lu, y: ku }))
            } else {
                (lu > 0 && wall(Edge::V { x: ku, y: lu - 1 }), lu < plane.height && wall(Edge::V { x: ku, y: lu }))
            };
            if before {
                joins0.push(k as f32);
            }
            if after {
                joins1.push(k as f32);
            }
        }
        // Points exactly at the sides of joining walls, so the outline can change right there.
        for &j in joins0.iter().chain(joins1.iter()) {
            for v in [j - h - 0.012, j - h, j + h, j + h + 0.012] {
                if v > t0 + 1e-3 && v < t1 - 1e-3 {
                    t.push(v);
                }
            }
        }
        t.sort_by(f32::total_cmp);
        t.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
        // Kind of each end: on a grid point it continues into the next piece; a piece that ends
        // just past the grid point (by h) stops against a crossing wall; otherwise
        // the end is free (open end or the outside of a corner).
        let off = |v: f32| v - v.round();
        let stop0 = (off(t0) - h).abs() < 1e-3;
        let stop1 = (off(t1) + h).abs() < 1e-3;
        let free0 = off(t0).abs() > 1e-3 && !stop0;
        let free1 = off(t1).abs() > 1e-3 && !stop1;
        // No wobble where walls meet: the sides run exactly straight there, so the joint closes
        // without gaps or bits sticking out.
        let ease = |d: f32| {
            let s = ((d - h) / 0.25).clamp(0.0, 1.0);
            s * s * (3.0 - 2.0 * s)
        };
        let calm = |t: f32, joins: &[f32]| {
            let mut k = joins.iter().fold(1.0f32, |k, &j| k.min(ease((t - j).abs())));
            if stop0 {
                k = k.min(ease(t - t0 + h));
            }
            if stop1 {
                k = k.min(ease(t1 - t + h));
            }
            k
        };
        let side0: Vec<f32> = t.iter().map(|&t| c - h - wob(1, t) * calm(t, &joins0)).collect();
        let side1: Vec<f32> = t.iter().map(|&t| c + h + wob(2, t) * calm(t, &joins1)).collect();
        Self { vertical, t, side0, side1, free0, free1 }
    }

    /// Where the two sides lie at position `a` along the wall.
    fn sides_at(&self, a: f32) -> (f32, f32) {
        let k = self.t.partition_point(|&t| t < a).clamp(1, self.t.len() - 1);
        let (ta, tb) = (self.t[k - 1], self.t[k]);
        let f = if tb > ta { ((a - ta) / (tb - ta)).clamp(0.0, 1.0) } else { 0.0 };
        (self.side0[k - 1] + (self.side0[k] - self.side0[k - 1]) * f, self.side1[k - 1] + (self.side1[k] - self.side1[k - 1]) * f)
    }

    /// A window: the wall between `a0` and `a1` along it, drawn again lower and darker (in its
    /// own outline, so it never sticks out of the wall), with a soft shadow from the upper /
    /// left rim and the wall at its first end. `width` is the share of the wall's thickness it
    /// takes (1: side to side, covering the wall's soft edge too). `tint` is the wall's colour.
    fn sill(&self, m: &mut Mesh, uv: &dyn Fn(Pos2) -> Pos2, (a0, a1): (f32, f32), width: f32, tint: Color32) {
        let width = width.clamp(0.2, 1.0);
        let full = width > 0.999;
        let (lo, hi) = ((1.0 - width) / 2.0, 1.0 - (1.0 - width) / 2.0);
        let mut cols = vec![a0];
        cols.extend(self.t.iter().copied().filter(|&t| t > a0 + 1e-3 && t < a1 - 1e-3));
        cols.push(a1);
        // Finer along the wall near the first end, for its shadow.
        for k in 1..4 {
            let v = a0 + 0.04 * k as f32;
            if v < a1 {
                cols.push(v);
            }
        }
        cols.sort_by(f32::total_cmp);
        cols.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
        const ROWS: [f32; 6] = [0.0, 0.12, 0.28, 0.5, 0.75, 1.0];
        let shade = |a: f32, f: f32| -> Color32 {
            let top = 1.0 - 0.32 * (1.0 - f / 0.55).max(0.0).powi(2);
            let end = 1.0 - 0.28 * (1.0 - (a - a0) / 0.14).max(0.0).powi(2);
            let k = 0.68 * top * end;
            Color32::from_rgb((tint.r() as f32 * k) as u8, (tint.g() as f32 * k) as u8, (tint.b() as f32 * k) as u8)
        };
        let start = m.vertices.len() as u32;
        // Across the wall: the window's rows, and (right across the wall) the wall's soft edge
        // beyond each side, fading out, so no strip of bright wall is left along the sides.
        const FEATHER: f32 = 0.012;
        let clear = Color32::from_rgba_premultiplied(0, 0, 0, 0);
        let n = ROWS.len() as u32 + if full { 2 } else { 0 };
        for &a in &cols {
            let (s0, s1) = self.sides_at(a);
            let at = |f: f32| s0 + (s1 - s0) * (lo + (hi - lo) * f);
            if full {
                let p = self.at(a, s0 - FEATHER);
                m.vertices.push(Vertex { pos: p, uv: uv(p), color: clear });
            }
            for f in ROWS {
                let p = self.at(a, at(f));
                m.vertices.push(Vertex { pos: p, uv: uv(p), color: shade(a, f) });
            }
            if full {
                let p = self.at(a, s1 + FEATHER);
                m.vertices.push(Vertex { pos: p, uv: uv(p), color: clear });
            }
        }
        for c in 0..cols.len() as u32 - 1 {
            for r in 0..n - 1 {
                let v = start + c * n + r;
                m.indices.extend_from_slice(&[v, v + 1, v + n + 1, v, v + n + 1, v + n]);
            }
        }
    }

    fn at(&self, t: f32, across: f32) -> Pos2 {
        if self.vertical { pos2(across, t) } else { pos2(t, across) }
    }

    fn fill(&self, m: &mut Mesh, uv: &dyn Fn(Pos2) -> Pos2, color: Color32) {
        self.strip(m, uv, &self.side0, &self.side1, color, color);
        // A very thin fade outside each long side, so the edge is smooth instead of jagged.
        const FEATHER: f32 = 0.012;
        let clear = Color32::from_rgba_premultiplied(0, 0, 0, 0);
        let out0: Vec<f32> = self.side0.iter().map(|v| v - FEATHER).collect();
        let out1: Vec<f32> = self.side1.iter().map(|v| v + FEATHER).collect();
        self.strip(m, uv, &out0, &self.side0, clear, color);
        self.strip(m, uv, &self.side1, &out1, color, clear);
        // Free ends get the same soft edge (including the little corners of the side fades).
        let last = self.t.len() - 1;
        for (free, i, dir) in [(self.free0, 0, -1.0f32), (self.free1, last, 1.0)] {
            if !free {
                continue;
            }
            let (t_in, t_out) = (self.t[i], self.t[i] + dir * FEATHER);
            let (a, b) = (self.side0[i], self.side1[i]);
            let start = m.vertices.len() as u32;
            for (t, cols) in [(t_in, [clear, color, color, clear]), (t_out, [clear, clear, clear, clear])] {
                for (k, across) in [a - FEATHER, a, b, b + FEATHER].into_iter().enumerate() {
                    let p = self.at(t, across);
                    m.vertices.push(Vertex { pos: p, uv: uv(p), color: cols[k] });
                }
            }
            for k in 0..3u32 {
                let (p, q) = (start + k, start + 4 + k);
                m.indices.extend_from_slice(&[p, p + 1, q + 1, p, q + 1, q]);
            }
        }
    }

    /// Band between two curves across the wall, with a colour on each.
    fn strip(&self, m: &mut Mesh, uv: &dyn Fn(Pos2) -> Pos2, a: &[f32], b: &[f32], ca: Color32, cb: Color32) {
        let start = m.vertices.len() as u32;
        for i in 0..self.t.len() {
            let (pa, pb) = (self.at(self.t[i], a[i]), self.at(self.t[i], b[i]));
            m.vertices.push(Vertex { pos: pa, uv: uv(pa), color: ca });
            m.vertices.push(Vertex { pos: pb, uv: uv(pb), color: cb });
        }
        for i in 0..self.t.len().saturating_sub(1) as u32 {
            let a = start + i * 2;
            m.indices.extend_from_slice(&[a, a + 1, a + 3, a, a + 3, a + 2]);
        }
    }
}

/// Shadow pixels per square.
const SHADOW_RES: usize = 32;
/// How far the wall shadow reaches, in squares.
const SHADOW_REACH: f32 = 0.3;
const SHADOW_ALPHA: f32 = 120.0;
/// A narrow, darker shadow right at the foot of the wall.
const CONTACT_REACH: f32 = 0.07;
const CONTACT_ALPHA: f32 = 22.0;

/// Soft shadow of the given walls inside `area`: each pixel is as dark as its distance to the
/// nearest wall says (not the sum of all walls), so joins and corners are not darker.
fn wall_shadow_image(pieces: &[(bool, u16, Rect)], area: Rect) -> Option<(Rect, ColorImage)> {
    if pieces.is_empty() || area.width() <= 0.0 || area.height() <= 0.0 {
        return None;
    }
    let (w, h) = ((area.width() as usize) * SHADOW_RES, (area.height() as usize) * SHADOW_RES);
    let mut dist = vec![f32::MAX; w * h];
    let px = 1.0 / SHADOW_RES as f32;
    for &(_, _, r) in pieces {
        let reach = r.expand(SHADOW_REACH);
        let ix0 = (((reach.min.x - area.min.x) / px).floor().max(0.0) as usize).min(w);
        let ix1 = (((reach.max.x - area.min.x) / px).ceil().max(0.0) as usize).min(w);
        let iy0 = (((reach.min.y - area.min.y) / px).floor().max(0.0) as usize).min(h);
        let iy1 = (((reach.max.y - area.min.y) / px).ceil().max(0.0) as usize).min(h);
        for iy in iy0..iy1 {
            let py = area.min.y + (iy as f32 + 0.5) * px;
            let dy = (r.min.y - py).max(py - r.max.y).max(0.0);
            for ix in ix0..ix1 {
                let pxx = area.min.x + (ix as f32 + 0.5) * px;
                let dx = (r.min.x - pxx).max(pxx - r.max.x).max(0.0);
                let d = (dx * dx + dy * dy).sqrt();
                let cell = &mut dist[iy * w + ix];
                if d < *cell {
                    *cell = d;
                }
            }
        }
    }
    let mut any = false;
    let pixels: Vec<Color32> = dist
        .iter()
        .map(|&d| {
            let s = (d / SHADOW_REACH).min(1.0);
            let k = 1.0 - s * s * (3.0 - 2.0 * s);
            let c = (1.0 - d / CONTACT_REACH).max(0.0);
            let a = (SHADOW_ALPHA * k * k.sqrt() + CONTACT_ALPHA * c * c).min(190.0) as u8;
            any |= a > 0;
            Color32::from_black_alpha(a)
        })
        .collect();
    any.then(|| (area, ColorImage::new([w, h], pixels)))
}




/// Soft blends: every point near other terrains gets a share of each terrain around it, from how
/// far inside or outside of that terrain it lies (and some 2D noise, so rough terrains wobble).
/// The shares only depend on the point, never on the square drawing it, so the blend runs
/// smoothly across square edges, also where three or more terrains meet. Each square draws the
/// terrains in one fixed order with see-through amounts that add up to exactly those shares.
fn blend_fields(plane: &Plane, looks: &[Option<Look>], (x0, x1, y0, y1): (u32, u32, u32, u32), detail: Detail, over: &mut Layers, used: &mut Vec<bool>) {
    // Cells per square of the distance grid.
    let res: i32 = if detail == Detail::High { 6 } else { 3 };
    let r = FIELD_REACH as i32;
    let wall_v = |x: u32, y: u32| plane.wall(Edge::V { x, y }) != NONE;
    let wall_h = |x: u32, y: u32| plane.wall(Edge::H { x, y }) != NONE;
    // Distance from each point to each terrain, the way round walls: a wall keeps the
    // terrains on its two sides apart, and through a doorway a blend fades out with the way
    // round the wall ends. Measured on a fine grid over this block and the squares around it,
    // where each cell keeps the nearest point of the terrain, so where nothing is in the way it
    // is the real straight distance. Every point gets one distance, whichever square draws it,
    // so the blend runs on without seams (also between blocks: the grid reaches far enough).
    let margin = r + 1;
    let (rx0, ry0) = ((x0 as i32 - margin).max(0), (y0 as i32 - margin).max(0));
    let (rx1, ry1) = ((x1 as i32 + margin).min(plane.width as i32), (y1 as i32 + margin).min(plane.height as i32));
    let (cw, ch) = ((rx1 - rx0) * res, (ry1 - ry0) * res);
    let cells = (cw.max(0) * ch.max(0)) as usize;
    const FAR: f32 = 8.0;
    // Open edge on the left of / above square (sx, sy).
    let open_v = |sx: i32, sy: i32| sx > 0 && sx < plane.width as i32 && sy >= 0 && sy < plane.height as i32 && !wall_v(sx as u32, sy as u32);
    let open_h = |sx: i32, sy: i32| sy > 0 && sy < plane.height as i32 && sx >= 0 && sx < plane.width as i32 && !wall_h(sx as u32, sy as u32);
    // Can one step from square a to the touching square b? Diagonally only when both ways
    // round the corner are open.
    let pass = |ax: i32, ay: i32, bx: i32, by: i32| -> bool {
        if bx < rx0 || by < ry0 || bx >= rx1 || by >= ry1 {
            return false;
        }
        match (bx - ax, by - ay) {
            (0, 0) => true,
            (_, 0) => open_v(ax.max(bx), ay),
            (0, _) => open_h(ax, ay.max(by)),
            _ => open_v(ax.max(bx), ay) && open_h(bx, ay.max(by)) && open_h(ax, ay.max(by)) && open_v(ax.max(bx), by),
        }
    };
    let centre = |cx: i32, cy: i32| pos2(rx0 as f32 + (cx as f32 + 0.5) / res as f32, ry0 as f32 + (cy as f32 + 0.5) / res as f32);
    // Distance (0 inside) and nearest point of terrain t for every cell.
    let measure = |t: u16| -> (Vec<f32>, Vec<Pos2>) {
        let mut dist = vec![FAR; cells];
        let mut near = vec![Pos2::ZERO; cells];
        let mut heap = std::collections::BinaryHeap::new();
        let is_t = |sx: i32, sy: i32| sx >= rx0 && sy >= ry0 && sx < rx1 && sy < ry1 && plane.floor_at(sx as u32, sy as u32) == t;
        for sy in ry0..ry1 {
            for sx in rx0..rx1 {
                if !is_t(sx, sy) {
                    continue;
                }
                // Only squares at the terrain's edge start the spread (from their rim).
                let edge = (-1..=1).any(|dy| (-1..=1).any(|dx| plane.contains(sx + dx, sy + dy) && !is_t(sx + dx, sy + dy)));
                for j in 0..res {
                    for i in 0..res {
                        let (cx, cy) = ((sx - rx0) * res + i, (sy - ry0) * res + j);
                        dist[(cy * cw + cx) as usize] = 0.0;
                        if edge && (i == 0 || j == 0 || i == res - 1 || j == res - 1) {
                            heap.push(std::cmp::Reverse((0u32, cx, cy)));
                        }
                    }
                }
            }
        }
        while let Some(std::cmp::Reverse((bits, cx, cy))) = heap.pop() {
            let i = (cy * cw + cx) as usize;
            let d = f32::from_bits(bits);
            if d > dist[i] {
                continue;
            }
            let (ax, ay) = (rx0 + cx / res, ry0 + cy / res);
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                let (nx, ny) = (cx + dx, cy + dy);
                if nx < 0 || ny < 0 || nx >= cw || ny >= ch {
                    continue;
                }
                let j = (ny * cw + nx) as usize;
                if dist[j] == 0.0 || !pass(ax, ay, rx0 + nx / res, ry0 + ny / res) {
                    continue;
                }
                let c = centre(nx, ny);
                // Nearest point: on the rim of this square of the terrain, or the one the cell
                // next to it found.
                let q = if d == 0.0 {
                    let (x0, y0) = (ax as f32, ay as f32);
                    pos2(c.x.clamp(x0, x0 + 1.0), c.y.clamp(y0, y0 + 1.0))
                } else {
                    near[i]
                };
                let nd = (c - q).length();
                if nd < dist[j] - 1e-5 && nd < FIELD_REACH as f32 + 0.5 {
                    dist[j] = nd;
                    near[j] = q;
                    heap.push(std::cmp::Reverse((nd.to_bits(), nx, ny)));
                }
            }
        }
        (dist, near)
    };
    let mut fields: std::collections::HashMap<u16, (Vec<f32>, Vec<Pos2>)> = std::collections::HashMap::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let b = Side::of(plane, looks, x, y);
            if !b.look.is_some_and(|l| l.tex.is_some() && !l.wall) {
                continue;
            }
            // The squares around (within reach) and their terrains. Walls are dealt with below,
            // when measuring distances.
            let (ox, oy) = (x as i32 - r, y as i32 - r);
            let mut window: Vec<(u16, u32, u32)> = Vec::new();
            let mut any_other = false;
            for sy in oy..=oy + 2 * r {
                for sx in ox..=ox + 2 * r {
                    if !plane.contains(sx, sy) {
                        continue;
                    }
                    let t = plane.floor_at(sx as u32, sy as u32);
                    if t != NONE {
                        any_other |= t != b.t;
                        window.push((t, sx as u32, sy as u32));
                    }
                }
            }
            if !any_other {
                continue;
            }
            // The terrains that blend with this square's (soft borders), in drawing order.
            let mut kinds: Vec<Side> = vec![b];
            for &(t, sx, sy) in &window {
                if kinds.iter().any(|k| k.t == t) {
                    continue;
                }
                let side = Side::of(plane, looks, sx, sy);
                if field_pair(&b, &side) {
                    kinds.push(side);
                }
            }
            if kinds.len() < 2 {
                continue;
            }
            kinds.truncate(8);
            let n = kinds.len();
            // Distance from a point to each terrain around, from the nearest points found by the
            // cells close to it (on this side of any wall).
            let mut around: Vec<u16> = window.iter().map(|w| w.0).collect();
            around.sort_unstable();
            around.dedup();
            for &t in &around {
                if !fields.contains_key(&t) {
                    let f = measure(t);
                    fields.insert(t, f);
                }
            }
            let groups = around.len();
            let maps: Vec<&(Vec<f32>, Vec<Pos2>)> = around.iter().map(|t| &fields[t]).collect();
            let dist_at = |p: Pos2, out: &mut [f32]| {
                out.iter_mut().for_each(|v| *v = FAR);
                let (u, w) = ((p.x - rx0 as f32) * res as f32 - 0.5, (p.y - ry0 as f32) * res as f32 - 0.5);
                let (u0, w0) = (u.floor() as i32, w.floor() as i32);
                for cy in w0..=w0 + 1 {
                    for cx in u0..=u0 + 1 {
                        if cx < 0 || cy < 0 || cx >= cw || cy >= ch {
                            continue;
                        }
                        let (sx, sy) = (rx0 + cx / res, ry0 + cy / res);
                        if !pass(x as i32, y as i32, sx, sy) {
                            continue;
                        }
                        let c = (cy * cw + cx) as usize;
                        for (g, (dist, near)) in maps.iter().map(|m| (&m.0, &m.1)).enumerate() {
                            let d = if dist[c] == 0.0 {
                                // Inside the terrain: the distance to that square of it.
                                let dx = (sx as f32 - p.x).max(p.x - (sx as f32 + 1.0)).max(0.0);
                                let dy = (sy as f32 - p.y).max(p.y - (sy as f32 + 1.0)).max(0.0);
                                (dx * dx + dy * dy).sqrt()
                            } else if dist[c] < FAR {
                                (p - near[c]).length()
                            } else {
                                FAR
                            };
                            if d < out[g] {
                                out[g] = d;
                            }
                        }
                    }
                }
            };
            let slot_of = |t: u16| around.iter().position(|&a| a == t).unwrap();
            let mut closest = vec![FAR; n];
            let mut row = vec![FAR; groups];
            for j in 0..=res {
                for i in 0..=res {
                    dist_at(pos2(x as f32 + i as f32 / res as f32, y as f32 + j as f32 / res as f32), &mut row);
                    for (k, c) in closest.iter_mut().enumerate() {
                        *c = c.min(row[slot_of(kinds[k].t)]);
                    }
                }
            }
            let n = kinds.len();
            // Blend width and roughness of each terrain against the others.
            let mut width = vec![0.0f32; n];
            let mut rough = vec![0.0f32; n];
            let mut spacing = vec![1.0f32; n];
            // Where each terrain's fade lies: 1 = it stays whole up to its edge and fades out
            // over its neighbours (it wins against one), 0 = it gives way, 0.5 = evenly across.
            let (mut wins, mut loses) = (vec![false; n], vec![false; n]);
            for i in 0..n {
                for j in 0..n {
                    if i != j && field_pair(&kinds[i], &kinds[j]) {
                        match blend_winner(&kinds[i], &kinds[j]) {
                            Some(w) if std::ptr::eq(w, &kinds[i]) => wins[i] = true,
                            Some(_) => loses[i] = true,
                            None => {}
                        }
                        width[i] = width[i].max(field_width(blend_rules(&kinds[i], &kinds[j]).look.map_or(2.0, |l| l.fuzziness)));
                        let rules = rules_of(&kinds[i], &kinds[j]).look;
                        let r = amplitude(rules.map_or(4.0, |l| l.straightness)) * 2.2;
                        if r > rough[i] {
                            rough[i] = r;
                            spacing[i] = border_spacing(&kinds[i], &kinds[j]);
                        }
                    }
                }
                if width[i] == 0.0 {
                    width[i] = 0.1;
                }
                // The fade and its noise must end within the squares looked at (or it would be
                // cut off in a straight line).
                let room = FIELD_REACH as f32 - 0.1 - 1.35 * rough[i] - 0.05;
                width[i] = width[i].min(room / (1.0 + 1.35 * FIELD_NOISE)).max(0.1);
            }
            // How far each terrain's blend can reach out of its squares (noise included), and
            // how deep inside them it is whole.
            let noise_max: Vec<f32> = (0..n).map(|k| 1.35 * (rough[k] + FIELD_NOISE * width[k])).collect();
            // Just past the narrow drawn blends (which lie evenly across the edge) the fade moves
            // out gradually, so the look does not jump.
            let lean = |w: f32| 0.5 * ((w - 0.45) / 0.6).clamp(0.0, 1.0);
            let bias: Vec<f32> = (0..n).map(|k| if wins[k] { 0.5 + lean(width[k]) } else if loses[k] { 0.5 - lean(width[k]) } else { 0.5 }).collect();
            let reach: Vec<f32> = (0..n).map(|k| bias[k] * width[k] + noise_max[k] + 0.05).collect();
            let whole: Vec<f32> = (0..n).map(|k| (1.0 - bias[k]) * width[k] + noise_max[k] + 0.05).collect();
            // Nothing reaches this square, and it reaches nothing that is drawn here: done.
            let own_reach = reach[0];
            let keep: Vec<bool> = (0..n).map(|k| k == 0 || closest[k] <= reach[k].max(own_reach)).collect();
            if keep.iter().filter(|&&k| k).count() < 2 {
                continue;
            }
            let kinds: Vec<Side> = kinds.into_iter().zip(&keep).filter(|(_, k)| **k).map(|(s, _)| s).collect();
            let width: Vec<f32> = width.into_iter().zip(&keep).filter(|(_, k)| **k).map(|(s, _)| s).collect();
            let rough: Vec<f32> = rough.into_iter().zip(&keep).filter(|(_, k)| **k).map(|(s, _)| s).collect();
            let reach: Vec<f32> = reach.into_iter().zip(&keep).filter(|(_, k)| **k).map(|(s, _)| s).collect();
            let whole: Vec<f32> = whole.into_iter().zip(&keep).filter(|(_, k)| **k).map(|(s, _)| s).collect();
            let bias: Vec<f32> = bias.into_iter().zip(&keep).filter(|(_, k)| **k).map(|(s, _)| s).collect();
            let spacing: Vec<f32> = spacing.into_iter().zip(&keep).filter(|(_, k)| **k).map(|(s, _)| s).collect();
            let n = kinds.len();
            // Finer mesh for narrow or rough blends (a wide smooth fade needs few points).
            let fine = (0..n).any(|k| width[k] < 0.6 || rough[k] > 0.05);
            let sub: u32 = match (detail == Detail::High, fine) {
                (true, true) => 10,
                (true, false) => 6,
                (false, true) => 5,
                (false, false) => 3,
            };
            let n1 = sub + 1;
            let nv = (n1 * n1) as usize;
            // Signed distance (negative inside) at each mesh corner to each terrain kept. It is
            // averaged with the distances on a small ring around the corner, which rounds the
            // corners of the patches (rough borders more) instead of leaving square steps.
            let pts: Vec<Pos2> = (0..n1 * n1).map(|k| pos2(x as f32 + (k % n1) as f32 / sub as f32, y as f32 + (k / n1) as f32 / sub as f32)).collect();
            let slots: Vec<usize> = around.iter().map(|&t| kinds.iter().position(|k| k.t == t).unwrap_or(n)).collect();
            let rho: Vec<f32> = (0..n).map(|k| (0.12 + 0.6 * rough[k]).min(0.5)).collect();
            let rmax = rho.iter().copied().fold(0.0f32, f32::max);
            let mut raw = vec![FAR; n + 1];
            let mut signed_at = |p: Pos2, out: &mut [f32]| -> bool {
                dist_at(p, &mut row);
                if row.iter().all(|&d| d >= FAR) {
                    return false;
                }
                raw.iter_mut().for_each(|v| *v = FAR);
                for g in 0..groups {
                    raw[slots[g]] = raw[slots[g]].min(row[g]);
                }
                for k in 0..n {
                    out[k] = if raw[k] > 0.0 {
                        raw[k]
                    } else {
                        -(0..=n).filter(|&j| j != k).map(|j| raw[j]).fold(FAR, f32::min).min(4.0)
                    };
                }
                true
            };
            let mut vk = vec![FAR; nv * n];
            let (mut ring, mut acc) = (vec![0.0f32; n], vec![0.0f32; n]);
            for (v, &p) in pts.iter().enumerate() {
                let centre = &mut vk[v * n..(v + 1) * n];
                signed_at(p, centre);
                acc.iter_mut().for_each(|a| *a = 0.0);
                let mut count = 0.0;
                for a in 0..4 {
                    let ang = a as f32 * std::f32::consts::FRAC_PI_2 + 0.4;
                    if signed_at(p + vec2(ang.cos(), ang.sin()) * rmax, &mut ring) {
                        acc.iter_mut().zip(&ring).for_each(|(a, r)| *a += r);
                        count += 1.0;
                    }
                }
                if count > 0.0 {
                    for k in 0..n {
                        centre[k] += (acc[k] / count - centre[k]) * rho[k] / rmax;
                    }
                }
            }
            let seeds: Vec<u32> = kinds.iter().map(|k| hash32((k.rank as u32).wrapping_mul(0x9e37_79b9) ^ 0x2c1b_3c6d)).collect();
            let own = 0;
            // Share of each terrain at mesh corner v (at p), adding up to 1.
            let shares = |v: usize, p: Pos2, m: &mut [f32]| {
                let row = &vk[v * n..(v + 1) * n];
                let mut total = 0.0;
                for k in 0..n {
                    // Signed distance: negative inside the terrain.
                    let d = row[k];
                    m[k] = if d > reach[k] {
                        0.0
                    } else {
                        let w = width[k];
                        if -d > whole[k] {
                            1.0
                        } else {
                            let noise = rough[k] * fbm2(seeds[k], p.x * 1.3 / spacing[k], p.y * 1.3 / spacing[k]) + w * FIELD_NOISE * noise2(seeds[k] ^ 0x5bd1_e995, p.x * 0.6, p.y * 0.6);
                            let v = ((-d + noise) / w + bias[k]).clamp(0.0, 1.0);
                            v * v * (3.0 - 2.0 * v)
                        }
                    };
                    total += m[k];
                }
                if total <= 1e-5 {
                    m.iter_mut().enumerate().for_each(|(k, v)| *v = (k == own) as u8 as f32);
                } else {
                    m.iter_mut().for_each(|v| *v /= total);
                }
            };
            let mut all = vec![0.0f32; pts.len() * n];
            for (v, &p) in pts.iter().enumerate() {
                shares(v, p, &mut all[v * n..(v + 1) * n]);
            }
            // Drawn in order (by drawing order), layer k needs this opacity so that, over the
            // layers before it, each terrain ends up with its share.
            let mut order: Vec<usize> = (0..n).collect();
            order.sort_by_key(|&k| kinds[k].key());
            let mut below = vec![0.0f32; pts.len()];
            let mut remap = vec![u32::MAX; pts.len()];
            for &k in &order {
                let mut first = true;
                let alpha: Vec<f32> = (0..pts.len())
                    .map(|v| {
                        let w = all[v * n + k];
                        first &= below[v] < 0.004;
                        let sum = below[v] + w;
                        below[v] = sum;
                        if sum > 1e-5 { w / sum } else { 0.0 }
                    })
                    .collect();
                // The square's own terrain is already there underneath: only needed where
                // terrains drawn before it cover it.
                if (k == own && first) || alpha.iter().all(|&a| a < 0.004) {
                    continue;
                }
                let kind = &kinds[k];
                let Some(l @ Look { tex: Some(tex), .. }) = kind.look else { continue };
                mark(used, kind.t);
                let m = over.mesh(kind.key(), tex);
                remap.iter_mut().for_each(|r| *r = u32::MAX);
                let mut vert = |m: &mut Mesh, v: usize| -> u32 {
                    if remap[v] == u32::MAX {
                        remap[v] = m.vertices.len() as u32;
                        let p = pts[v];
                        m.vertices.push(Vertex { pos: p, uv: world_uv(&l, p), color: Color32::from_white_alpha((alpha[v] * 255.0).round() as u8) });
                    }
                    remap[v]
                };
                for j in 0..sub {
                    for i in 0..sub {
                        let q = |i: u32, j: u32| (j * n1 + i) as usize;
                        let (a, b2, c, d) = (q(i, j), q(i + 1, j), q(i + 1, j + 1), q(i, j + 1));
                        if alpha[a] + alpha[b2] + alpha[c] + alpha[d] < 0.004 {
                            continue;
                        }
                        let (a, b2, c, d) = (vert(m, a), vert(m, b2), vert(m, c), vert(m, d));
                        m.indices.extend_from_slice(&[a, b2, c, a, c, d]);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// Times building every block of a real map (path in BM_BENCH_MAP). Run with
    /// `cargo test --release -p battlemap bench -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn build_speed() {
        let Ok(path) = std::env::var("BM_BENCH_MAP") else { return };
        let (map, _) = bm_core::illf::import(&std::fs::read(path).unwrap()).unwrap();
        let plane = &map.planes[0];
        let looks: Vec<Option<Look>> = (0..map.terrain_palette.len())
            .map(|t| {
                Some(Look {
                    tex: Some(TextureId::Managed(t as u64 + 1)),
                    repeat: (4.0, 4.0),
                    placeholder: Color32::GRAY,
                    straightness: 1.0,
                    fuzziness: std::env::var("FZ").map_or(3.0, |v| v.parse().unwrap()),
                    spacing: 1.0,
                    wall: false,
                    casts_no_shadow: false,
                    black_border: false,
                    turn: Default::default(),
                    turn_on_vertical_walls: false,
                    rank: t as u16,
                    custom: false,
                })
            })
            .collect();
        println!("map {}x{}, {} terrains", plane.width, plane.height, looks.len());
        for detail in [Detail::Medium, Detail::High] {
            let t = std::time::Instant::now();
            let (mut verts, mut blocks) = (0usize, 0);
            for by in 0..plane.height.div_ceil(CHUNK) {
                for bx in 0..plane.width.div_ceil(CHUNK) {
                    let b = build_block(plane, looks.as_slice(), bx, by, detail);
                    verts += b.base.iter().chain(&b.over).map(|m| m.vertices.len()).sum::<usize>() + b.shade.vertices.len();
                    blocks += 1;
                }
            }
            println!("{detail:?}: {blocks} blocks in {:?}, {verts} vertices", t.elapsed());
            let t = std::time::Instant::now();
            for by in 0..plane.height.div_ceil(CHUNK) {
                for bx in 0..plane.width.div_ceil(CHUNK) {
                    std::hint::black_box(content_key(plane, bx, by, detail));
                }
            }
            println!("  content keys: {:?}", t.elapsed());
            let t = std::time::Instant::now();
            for by in 0..plane.height.div_ceil(CHUNK) {
                for bx in 0..plane.width.div_ceil(CHUNK) {
                    let (x0, y0) = (bx * CHUNK, by * CHUNK);
                    let (x1, y1) = ((x0 + CHUNK).min(plane.width), (y0 + CHUNK).min(plane.height));
                    let (mut over, mut used) = (Layers::default(), Vec::new());
                    blend_fields(plane, &looks, (x0, x1, y0, y1), detail, &mut over, &mut used);
                }
            }
            println!("  blend fields alone: {:?}", t.elapsed());
        }
    }
}

