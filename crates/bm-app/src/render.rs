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
    /// Where the texture's pattern starts (as a share of one copy): ground at another height
    /// shows another part of it, so a level does not look like the same ground carried on.
    /// Set per square while building; zero on the map's base level.
    pub shift: Vec2,
    /// A fence: walls of this terrain are drawn from the fence's own pictures.
    pub fence: Option<FenceLook>,
    /// Borders with particular other terrains: (the other's index in the map's list, edges,
    /// spacing, blend), in place of what the two terrains' settings give. `NO_RULE` for none.
    pub rules: [(u16, f32, f32, f32); MAX_RULES],
}

pub const MAX_RULES: usize = 16;
pub const NO_RULE: (u16, f32, f32, f32) = (u16::MAX, 0.0, 0.0, 0.0);

/// A fence's pictures, ready to draw (see `bm_core::fence`). The strip's texture is the look's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FenceLook {
    /// The strip running left to right: squares along, squares across.
    pub strip: (f32, f32),
    /// The strip running top to bottom: texture, squares along, squares across (None: the
    /// strip turned).
    pub strip_v: Option<(TextureId, f32, f32)>,
    /// Joint pieces by their arms (`bm_core::fence::N`...): texture, size in squares.
    pub joints: [Option<(TextureId, f32)>; 16],
    /// How far the solid part reaches either side of the line (for the shadow), in squares.
    pub solid_half: f32,
    /// How big it is drawn (1 = as made); all sizes above already include it.
    pub size: f32,
    /// Which fence (its library number), for its joint pieces made to fit (`BAKED`).
    pub id: u32,
    /// How many of those are ready (so the map is redrawn as they arrive).
    pub baked_gen: u32,
    /// Strip lengths in pixels of the pictures: left to right, top to bottom.
    pub strip_px: (u32, u32),
    /// Pixels of the pictures per square.
    pub px: f32,
    /// Round posts along the strips, for the shadow (how far along, radius; squares; radius 0:
    /// none): left to right, top to bottom.
    pub posts: [(f32, f32); 4],
    pub posts_v: [(f32, f32); 4],
}

/// A joint piece made to meet its strips without fading (`bm_core::fence::bake`): fence, size
/// (bits), arms, where it sits in the strips' pattern (pixels across, down).
pub type BakeKey = (u32, u32, u8, u32, u32);
/// Those ready to draw, and those asked for by the drawing (the map view makes them).
pub static BAKED: std::sync::LazyLock<std::sync::Mutex<HashMap<BakeKey, TextureId>>> = std::sync::LazyLock::new(Default::default);
/// Counts new wishes, so the view draws once more to start making them.
pub static WANTED_NEW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static WANTED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<BakeKey>>> = std::sync::LazyLock::new(Default::default);

impl Look {
    /// Every texture the look draws with, in a fixed order (for swapping in other copies).
    fn textures(&self) -> Vec<Option<TextureId>> {
        let mut v = vec![self.tex];
        if let Some(f) = &self.fence {
            v.push(f.strip_v.map(|s| s.0));
            v.extend(f.joints.iter().map(|j| j.map(|j| j.0)));
        }
        v
    }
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
        if let Some(f) = &self.fence {
            (f.strip.0.to_bits(), f.strip.1.to_bits(), f.solid_half.to_bits(), f.size.to_bits()).hash(h);
            (f.id, f.baked_gen, f.strip_px).hash(h);
            for p in f.posts.iter().chain(&f.posts_v) {
                (p.0.to_bits(), p.1.to_bits()).hash(h);
            }
            f.strip_v.map(|v| (v.1.to_bits(), v.2.to_bits())).hash(h);
            for j in &f.joints {
                j.map(|j| j.1.to_bits()).hash(h);
            }
        }
        for r in self.rules.iter().filter(|r| r.0 != u16::MAX) {
            (r.0, r.1.to_bits(), r.2.to_bits(), r.3.to_bits()).hash(h);
        }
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
    /// Textures of each used terrain when the block was built (see `Look::textures`).
    built_tex: Vec<Vec<Option<TextureId>>>,
    /// Textures to draw instead of those the block was built with (zoom picked other copies).
    swap: Vec<(TextureId, TextureId)>,
    last_frame: u64,
    base: Vec<Mesh>,
    /// Floors reaching across a border under a blend (drawn over all plain squares).
    ext: Vec<Mesh>,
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
    /// Shadows below height changes: their picture and the lower squares' outlines with
    /// positions in it as texture coordinates.
    cliff_shade: Option<(ColorImage, Mesh)>,
    cliff_shade_tex: Option<TextureHandle>,
}

#[derive(Default)]
pub struct MapRenderer {
    blocks: HashMap<(usize, u32, u32), Block>,
    frame: u64,
    plane_size: (usize, u32, u32),
    /// Pattern level of every square of the plane last drawn (see `pattern_levels`), with a
    /// fingerprint of the heights and slopes it was worked out from.
    pattern: (u64, Ground),
}

/// What the renderer works out for a whole level before building its blocks.
#[derive(Default)]
pub struct Ground {
    /// Pattern level of every square (see `pattern_levels`).
    pattern: Vec<i8>,
    /// Edge roughness and spacing of every square's height patch, if it has its own (see
    /// `CliffLook`); empty when no height patch has.
    cliff: Vec<Option<(f32, f32)>>,
}

impl Ground {
    pub fn of(plane: &Plane) -> Self {
        let mut cliff = Vec::new();
        if !plane.cliffs.is_empty() {
            cliff = vec![None; (plane.width * plane.height) as usize];
            for c in &plane.cliffs {
                for (x, y) in plane.height_squares(c.x, c.y) {
                    cliff[(y * plane.width + x) as usize] = Some((c.straightness.clamp(1.0, 4.0), c.spacing.clamp(0.3, 4.0)));
                }
            }
        }
        Ground { pattern: pattern_levels(plane), cliff }
    }

    fn cliff_at(&self, plane: &Plane, x: u32, y: u32) -> Option<(f32, f32)> {
        self.cliff.get((y * plane.width + x) as usize).copied().flatten()
    }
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
        // Borders and corners reach in from the squares around the blocks.
        let m = REACH;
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
        let sig = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (plane_index, plane.width, plane.height, &plane.elevation, &plane.slopes_v, &plane.slopes_h).hash(&mut h);
            for c in &plane.cliffs {
                (c.x, c.y, c.straightness.to_bits(), c.spacing.to_bits()).hash(&mut h);
            }
            h.finish()
        };
        if self.pattern.0 != sig || self.pattern.1.pattern.len() != (plane.width * plane.height) as usize {
            self.pattern = (sig, Ground::of(plane));
        }
        let ground = std::mem::take(&mut self.pattern.1);
        let mut keys = Vec::new();
        let (bx0, bx1, by0, by1) = range;
        // Rebuilding many blocks at once (a zoom past a detail step, a big edit) is spread over
        // frames: blocks already built keep showing until their turn comes.
        let start = std::time::Instant::now();
        let mut postponed = false;
        for by in by0..by1 {
            for bx in bx0..bx1 {
                let id = (plane_index, bx, by);
                let key = content_key(plane, &ground, bx, by, detail);
                let block = self.blocks.entry(id).or_default();
                let fresh = block.key == key && block.looks_sig == looks_sig(&block.used, looks) && block.built;
                if !fresh && block.built && start.elapsed().as_secs_f32() > REBUILD_BUDGET {
                    postponed = true;
                } else if !fresh {
                    *block = build_block(plane, looks, &ground, bx, by, detail);
                    block.key = key;
                    block.built = true;
                    block.looks_sig = looks_sig(&block.used, looks);
                    block.built_tex = block.used.iter().map(|&t| looks.get(t as usize).copied().flatten().map_or_else(Vec::new, |l| l.textures())).collect();
                }
                block.swap.clear();
                for (&t, olds) in block.used.iter().zip(&block.built_tex) {
                    let nows = looks.get(t as usize).copied().flatten().map_or_else(Vec::new, |l| l.textures());
                    for (&old, &now) in olds.iter().zip(&nows) {
                        if let (Some(old), Some(now)) = (old, now) {
                            if old != now && !block.swap.iter().any(|s| s.0 == old) {
                                block.swap.push((old, now));
                            }
                        }
                    }
                }
                if block.wall_shade_tex.is_none() {
                    if let Some((img, _)) = &block.wall_shade {
                        block.wall_shade_tex = Some(ctx.load_texture(format!("wall-shade-{bx}-{by}"), img.clone(), TextureOptions::LINEAR));
                    }
                }
                if block.cliff_shade_tex.is_none() {
                    if let Some((img, _)) = &block.cliff_shade {
                        block.cliff_shade_tex = Some(ctx.load_texture(format!("cliff-shade-{bx}-{by}"), img.clone(), TextureOptions::LINEAR));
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
        self.pattern.1 = ground;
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
        for layer in 0..4 {
            for k in &f.keys {
                let Some(b) = self.blocks.get(k) else { continue };
                match layer {
                    0 => b.base.iter().for_each(|m| emit(painter, m, f, &b.swap)),
                    1 => b.ext.iter().for_each(|m| emit(painter, m, f, &b.swap)),
                    2 => b.over.iter().for_each(|m| emit(painter, m, f, &b.swap)),
                    _ => {
                        emit(painter, &b.shade, f, &b.swap);
                        if let (Some((_, m)), Some(tex)) = (&b.cliff_shade, &b.cliff_shade_tex) {
                            let mut m = m.clone();
                            m.texture_id = tex.id();
                            emit(painter, &m, f, &[]);
                        }
                    }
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
fn content_key(plane: &Plane, ground: &Ground, bx: u32, by: u32, detail: Detail) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (plane.width, plane.height, detail).hash(&mut h);
    let m = REACH;
    let (x0, y0) = ((bx * CHUNK).saturating_sub(m), (by * CHUNK).saturating_sub(m));
    let (x1, y1) = (((bx + 1) * CHUNK + m).min(plane.width), ((by + 1) * CHUNK + m).min(plane.height));
    let mut row: Vec<u8> = Vec::with_capacity(((x1 - x0) * 3) as usize);
    for y in y0..y1 {
        row.clear();
        for x in x0..x1 {
            row.extend_from_slice(&plane.floor_at(x, y).to_le_bytes());
            row.push(plane.elevation_at(x, y) as u8);
            row.push(ground.pattern.get((y * plane.width + x) as usize).copied().unwrap_or(0) as u8);
            if let Some((st, sp)) = ground.cliff_at(plane, x, y) {
                row.extend_from_slice(&st.to_bits().to_le_bytes());
                row.extend_from_slice(&sp.to_bits().to_le_bytes());
            }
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
                row.push(plane.slope(e) as u8 + 2 * plane.gives_way(e) as u8);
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

/// Width (in squares) of the soft blend across a border, for a fuzziness of 1 (Crisp, a hard
/// edge) to 4. Softest is about a square and a half across (before it is kept within the
/// neighbouring squares, see `fade_width`).
fn feather(fuzziness: f32) -> f32 {
    levels(fuzziness, [0.0, 0.7, 1.05, 1.45])
}

/// Squares around a block whose floors can change its look (borders and rounded corners).
const REACH: u32 = 2;


fn straightness(s: &Side) -> f32 {
    s.look.map_or(4.0, |l| l.straightness)
}

fn fuzziness(s: &Side) -> f32 {
    s.look.map_or(1.0, |l| l.fuzziness)
}

/// Brightness change per level of height (lower ground darker, higher ground brighter).
const HEIGHT_STEP: f32 = 0.10;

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

/// The height inside square (x, y) at (fx, fy) (0..1 across it): its level, running evenly
/// towards the middle of a neighbour across each sloped side (so it is a plane: even all over).
fn square_height(plane: &Plane, x: u32, y: u32, fx: f32, fy: f32) -> f32 {
    let e = |dx: i32, dy: i32| -> f32 {
        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
        (if plane.contains(nx, ny) { plane.elevation_at(nx as u32, ny as u32) } else { plane.elevation_at(x, y) }) as f32
    };
    let e0 = e(0, 0);
    let mut h = e0;
    let sides = [(Edge::V { x, y }, -1, 0, fx), (Edge::V { x: x + 1, y }, 1, 0, 1.0 - fx), (Edge::H { x, y }, 0, -1, fy), (Edge::H { x, y: y + 1 }, 0, 1, 1.0 - fy)];
    for (edge, dx, dy, d) in sides {
        if plane.slope(edge) {
            h += (e(dx, dy) - e0) / 2.0 * (1.0 - d.clamp(0.0, 1.0));
        }
    }
    h
}

/// The height of the ground at a point (in the square it lies in, before borders tear).
fn height_at(plane: &Plane, p: Pos2) -> f32 {
    let x = (p.x.floor().max(0.0) as u32).min(plane.width.saturating_sub(1));
    let y = (p.y.floor().max(0.0) as u32).min(plane.height.saturating_sub(1));
    square_height(plane, x, y, p.x - x as f32, p.y - y as f32)
}

/// The colour that lightens (higher ground) or darkens (lower ground) a floor drawn with
/// vertex colour alpha `a` (0..255), at height `h`. Drawn with the floor's own picture:
/// lightening adds the picture again (keeping its colours rich), darkening is a black overlay.
fn height_color(h: f32, a: u8) -> Color32 {
    let w = a as f32 / 255.0 * HEIGHT_STEP * 255.0;
    if h >= 0.0 {
        let k = (h * w).round().clamp(0.0, 255.0) as u8;
        Color32::from_rgba_premultiplied(k, k, k, 0)
    } else {
        Color32::from_rgba_premultiplied(0, 0, 0, (-h * w).round().clamp(0.0, 255.0) as u8)
    }
}

/// Gives the triangles added to `m` from index `from` on their height's light or shade: each
/// triangle is followed at once by a copy in `height_color`. Drawn in that order, a floor
/// triangle drawn later over an earlier one (where torn outlines fold over each other) covers
/// the earlier one's light too, so no place is ever lit twice.
fn light_after(m: &mut Mesh, from: usize, height: &dyn Fn(Pos2) -> f32) {
    let tail = m.indices.split_off(from);
    let mut copies: HashMap<u32, u32> = HashMap::new();
    for t in tail.chunks(3) {
        m.indices.extend_from_slice(t);
        if t.iter().all(|&i| height(m.vertices[i as usize].pos).abs() < 1e-4) {
            continue;
        }
        for &i in t {
            let j = *copies.entry(i).or_insert_with(|| {
                let v = m.vertices[i as usize];
                m.vertices.push(Vertex { color: height_color(height(v.pos), v.color.a()), ..v });
                m.vertices.len() as u32 - 1
            });
            m.indices.push(j);
        }
    }
}


/// Darkness (0..1) of the shade at distance `d` (in squares) from a height change of `diff`
/// levels, on its lower side. Light comes from the top left (as in Floorplan Generator): where
/// the lower ground lies right of or below the higher (`cast`), the higher ground casts a shadow
/// a third of a square wide, darkest at the edge and fading evenly; on the other sides only a thin
/// dark line marks the foot of the edge.
fn cliff_alpha(diff: i32, d: f32, cast: bool) -> f32 {
    if cast {
        let dark = if diff.abs() <= 1 { 0.45 } else { 0.6 };
        dark * (1.0 - d / CLIFF_REACH).max(0.0)
    } else {
        let t = (1.0 - d / 0.12).max(0.0);
        0.42 * t * t
    }
}

/// Darkness (0..1) of the brink of a height change at distance `d` (in squares) from it, on its
/// higher side: the ground rounds off over the edge, so it darkens a little towards it, most
/// where the edge faces away from the light (`cast`). Uneven along the edge, as real ground is.
fn brink_alpha(d: f32, cast: bool, p: Pos2) -> f32 {
    let (dark, reach) = if cast { (0.4, BRINK) } else { (0.24, BRINK * 0.7) };
    let t = (1.0 - d / reach).max(0.0);
    if t <= 0.0 {
        return 0.0;
    }
    let uneven = 0.7 + 0.3 * vnoise2(0x3c6e_f372, p.x * 9.0, p.y * 9.0) + 0.15 * vnoise2(0xa54f_f53a, p.x * 31.0, p.y * 31.0);
    dark * t.powf(1.6) * uneven.clamp(0.3, 1.2)
}

/// How far the brink's shade reaches onto the higher ground, in squares.
const BRINK: f32 = 0.14;

/// The farthest a cliff shadow reaches, in squares.
const CLIFF_REACH: f32 = 0.34;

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
    /// The square at (x, y); `pattern` (from `pattern_levels`, or empty) sets where its
    /// texture's pattern starts.
    fn of(plane: &Plane, looks: &[Option<Look>], pattern: &[i8], x: u32, y: u32) -> Self {
        let t = plane.floor_at(x, y);
        let mut look = if t == NONE { None } else { looks.get(t as usize).copied().flatten() };
        if let (Some(l), Some(&level)) = (&mut look, pattern.get((y * plane.width + x) as usize)) {
            l.shift = pattern_shift(level);
        }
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

// How two floors meet, by Floorplan Generator's rules (measured from its own pictures):
// - the straighter floor decides how rough the line is, so tiles keep their clean edges next to
//   ragged grass, and two ragged floors tear into each other;
// - the softer floor decides how wide the blend is, but a Crisp floor stays sharp against
//   everything, and two straight floors always meet in a clean line;
// - the rougher floor spills over the straighter one: next to a straight floor the whole
//   blend lies on the straight floor's side, between two alike it lies evenly across the line.
// Only the two floors at a border count, so a blend never reaches past its neighbour.

/// The floor that spills over the other at their border (it is drawn over it, fading out):
/// the rougher one, or with equal settings the one later in the drawing order.
fn over_of<'s>(a: &'s Side, b: &'s Side) -> &'s Side {
    if a.look.is_some() != b.look.is_some() {
        return top_of(a, b);
    }
    let (sa, sb) = (straightness(a), straightness(b));
    if (sa - sb).abs() > 0.01 {
        if sa < sb { a } else { b }
    } else {
        top_of(a, b)
    }
}

/// A rule set for how these two floors meet (edges, spacing, blend), if either has one for the
/// other.
fn rule_of(a: &Side, b: &Side) -> Option<(f32, f32, f32)> {
    let (la, lb) = (a.look?, b.look?);
    let find = |l: &Look, other: u16| l.rules.iter().find(|r| r.0 == other).map(|r| (r.1, r.2, r.3));
    find(&la, lb.rank).or_else(|| find(&lb, la.rank))
}

/// Roughness of a border between two floors: the straighter one decides.
fn border_amp(a: &Side, b: &Side) -> f32 {
    if let Some((st, _, _)) = rule_of(a, b) {
        return amplitude(st.clamp(1.0, 4.0));
    }
    amplitude(straightness(a).max(straightness(b)))
}

/// How far apart the bumps of a rough border are: the rougher floor's setting.
fn border_spacing(a: &Side, b: &Side) -> f32 {
    if let Some((_, sp, _)) = rule_of(a, b) {
        return sp.clamp(0.3, 4.0);
    }
    over_of(a, b).look.map_or(1.0, |l| l.spacing).clamp(0.3, 4.0)
}

/// Width of the slight softening of a line next to a Crisp floor.
const CRISP_FEATHER: f32 = 0.05;

/// Width of the soft blend across a border: the softer floor decides, but Crisp floors keep an
/// almost sharp line. Straight floors blend too (their line stays straight, only the fade is soft).

fn border_feather(a: &Side, b: &Side) -> f32 {
    if let Some((_, _, fz)) = rule_of(a, b) {
        let f = feather(fz.clamp(1.0, 4.0));
        return if f < 0.01 { CRISP_FEATHER } else { f };
    }
    if crisp(a) || crisp(b) {
        // Even a Crisp line is softened over a few pixels, as in Floorplan Generator (about
        // 3 of 64 pixels per square), so it does not look cut out.
        return CRISP_FEATHER;
    }
    feather(fuzziness(a).max(fuzziness(b)))
}

/// How much of the blend lies on the spilling floor's own side of the line: half between
/// floors that are alike, none when the other one is straight.
fn border_inset(a: &Side, b: &Side) -> f32 {
    let over = over_of(a, b);
    let under = if std::ptr::eq(over, a) { b } else { a };
    let gap = straightness(under) - straightness(over);
    0.5 * (1.0 - smooth((straightness(under) - 3.0).max(0.0)) * smooth(gap / 1.5))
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
    pos2(q.x / look.repeat.0 + look.shift.x, q.y / look.repeat.1 + look.shift.y)
}

/// The pattern level of every square (row by row): ground joined at one height, or across a
/// slope, shares a level (the lowest height in it), so the texture's pattern runs on over
/// ramps but starts afresh at every cliff.
pub fn pattern_levels(plane: &Plane) -> Vec<i8> {
    let (w, h) = (plane.width as usize, plane.height as usize);
    let mut parent: Vec<u32> = (0..(w * h) as u32).collect();
    fn root(p: &mut [u32], mut i: u32) -> u32 {
        while p[i as usize] != i {
            p[i as usize] = p[p[i as usize] as usize];
            i = p[i as usize];
        }
        i
    }
    let elev = |x: usize, y: usize| plane.elevation_at(x as u32, y as u32);
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as u32;
            let join = |j: u32, p: &mut Vec<u32>| {
                let (a, b) = (root(p, i), root(p, j));
                if a != b {
                    p[a.max(b) as usize] = a.min(b);
                }
            };
            if x + 1 < w && (elev(x, y) == elev(x + 1, y) || plane.slope(Edge::V { x: x as u32 + 1, y: y as u32 })) {
                join(i + 1, &mut parent);
            }
            if y + 1 < h && (elev(x, y) == elev(x, y + 1) || plane.slope(Edge::H { x: x as u32, y: y as u32 + 1 })) {
                join(i + w as u32, &mut parent);
            }
        }
    }
    let mut low = vec![i8::MAX; w * h];
    for i in 0..w * h {
        let r = root(&mut parent, i as u32) as usize;
        low[r] = low[r].min(plane.elevation[i]);
    }
    (0..w * h).map(|i| low[root(&mut parent, i as u32) as usize]).collect()
}

/// Where the pattern of ground at pattern level `level` starts (see `Look::shift`).
fn pattern_shift(level: i8) -> Vec2 {
    if level == 0 {
        return Vec2::ZERO;
    }
    let k = hash32(0x5bd1_e995 ^ (level as i32 as u32));
    vec2((k & 0xffff) as f32 / 65536.0, (k >> 16) as f32 / 65536.0)
}

fn flat_uv(_: Pos2) -> Pos2 {
    WHITE_UV
}

// ---------------------------------------------------------------------------------------------
// Torn borders.

/// Smooth value noise in about -1..1, one layer.
fn vnoise2(seed: u32, x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let (fx, fy) = (x - ix, y - iy);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let v = |dx: i32, dy: i32| rnd(seed ^ hash32((ix as i32 + dx) as u32).wrapping_mul(31), iy as i32 + dy);
    let top = v(0, 0) + (v(1, 0) - v(0, 0)) * sx;
    let bottom = v(0, 1) + (v(1, 1) - v(0, 1)) * sx;
    top + (bottom - top) * sy
}

/// Fractal noise in about -1..1: rounded bumps with smaller bumps on them.
fn tear_noise(seed: u32, x: f32, y: f32) -> f32 {
    let mut v = 0.0;
    let mut a = 0.62;
    let mut f = 1.0;
    for k in 0..3u32 {
        v += a * vnoise2(seed ^ k.wrapping_mul(0x9e37_79b9), x * f + k as f32 * 7.31, y * f - k as f32 * 3.17);
        a *= 0.5;
        f *= 2.17;
    }
    // Squeezed softly into -1..1: a hard limit would flatten whole stretches of a border into
    // ruler-straight lines wherever the noise runs high.
    (v * 1.5).tanh()
}

/// How rough borders are drawn: every point near a border is moved by a smooth random offset,
/// the same for the floors on both sides, so neighbouring squares stay fitted together and
/// corners tear as naturally as straight stretches (Floorplan Generator tears its borders the
/// same way). How far points move (the roughness) and how fine the tears are (the spacing) are
/// set at each border, and run smoothly into each other where borders meet.
struct Warp {
    /// Lattice of points every half square: (ox, oy) is the first one, in half squares.
    ox: i32,
    oy: i32,
    w: i32,
    h: i32,
    amp: Vec<f32>,
    spacing: Vec<f32>,
    /// Middles of the edges that are borders (other edges only follow their corners).
    border: Vec<bool>,
    /// 1 on elevation edges (they crumble finely too), 0 elsewhere.
    crumble: Vec<f32>,
}

impl Warp {
    /// For the squares `x0..x1` x `y0..y1` (plus a square around them).
    fn new(plane: &Plane, looks: &[Option<Look>], ground: &Ground, (x0, x1, y0, y1): (u32, u32, u32, u32), detail: Detail) -> Self {
        let (rx0, ry0) = (x0.saturating_sub(1) as i32, y0.saturating_sub(1) as i32);
        let (rx1, ry1) = ((x1 + 1).min(plane.width) as i32, (y1 + 1).min(plane.height) as i32);
        let (ox, oy) = (rx0 * 2, ry0 * 2);
        let (w, h) = ((rx1 - rx0) * 2 + 1, (ry1 - ry0) * 2 + 1);
        let n = (w * h) as usize;
        let mut amp = vec![0.0f32; n];
        let mut spacing = vec![1.0f32; n];
        // Middles of the edges that are borders: their own roughness. Walls and the map's edge
        // keep floors straight.
        let mut border = vec![false; n];
        let mut wall = vec![false; n];
        let mut crumble = vec![0.0f32; n];
        let idx = |i: i32, j: i32| ((j - oy) * w + (i - ox)) as usize;
        for y in ry0..=ry1 {
            for x in rx0..=rx1 {
                for vertical in [true, false] {
                    let (i, j) = if vertical { (2 * x, 2 * y + 1) } else { (2 * x + 1, 2 * y) };
                    if i - ox >= w || j - oy >= h {
                        continue;
                    }
                    let k = idx(i, j);
                    let (ux, uy) = (x as u32, y as u32);
                    let at_edge = if vertical { x == 0 || ux >= plane.width || uy >= plane.height } else { y == 0 || uy >= plane.height || ux >= plane.width };
                    if at_edge {
                        border[k] = true;
                        wall[k] = true;
                        continue;
                    }
                    let edge = if vertical { Edge::V { x: ux, y: uy } } else { Edge::H { x: ux, y: uy } };
                    let a = if vertical { Side::of(plane, looks, &[], ux - 1, uy) } else { Side::of(plane, looks, &[], ux, uy - 1) };
                    let b = Side::of(plane, looks, &[], ux, uy);
                    if plane.wall(edge) != NONE {
                        border[k] = true;
                        wall[k] = true;
                    } else if differs(&a, &b) {
                        border[k] = true;
                        // A height change takes its height patch's own edges, if set (the higher
                        // patch's first); otherwise the floors decide.
                        let (ha, hb) = if vertical { ((ux - 1, uy), (ux, uy)) } else { ((ux, uy - 1), (ux, uy)) };
                        let own = if a.height != b.height && !plane.slope(edge) {
                            let (hi, lo) = if a.height > b.height { (ha, hb) } else { (hb, ha) };
                            ground.cliff_at(plane, hi.0, hi.1).or_else(|| ground.cliff_at(plane, lo.0, lo.1))
                        } else {
                            None
                        };
                        let (st_amp, sp) = match own {
                            Some((st, sp)) => (amplitude(st), sp),
                            None => (border_amp(&a, &b), border_spacing(&a, &b)),
                        };
                        amp[k] = if detail == Detail::Low { 0.0 } else { st_amp };
                        spacing[k] = sp;
                        if a.height != b.height && !plane.slope(edge) {
                            crumble[k] = 1.0;
                        }
                    }
                }
            }
        }
        // Grid points: the smoothest of the borders meeting there, so a rough border runs out
        // into a straight one.
        for y in ry0..=ry1 {
            for x in rx0..=rx1 {
                let (i, j) = (2 * x, 2 * y);
                let mut a = f32::MAX;
                let (mut s, mut c) = (0.0, 0);
                let mut cr = 1.0f32;
                for (di, dj) in [(0, -1), (0, 1), (-1, 0), (1, 0)] {
                    let (ni, nj) = (i + di, j + dj);
                    if ni < ox || nj < oy || ni - ox >= w || nj - oy >= h {
                        continue;
                    }
                    let k = idx(ni, nj);
                    if border[k] {
                        a = a.min(if wall[k] { 0.0 } else { amp[k] });
                        cr = cr.min(crumble[k]);
                        s += spacing[k];
                        c += 1;
                    }
                }
                let k = idx(i, j);
                if x == 0 || y == 0 || x as u32 >= plane.width || y as u32 >= plane.height {
                    a = 0.0;
                }
                if a < f32::MAX {
                    amp[k] = a;
                }
                if c > 0 {
                    spacing[k] = s / c as f32;
                    crumble[k] = cr;
                }
            }
        }
        Warp { ox, oy, w, h, amp, spacing, border, crumble }
    }

    fn lerp_at(&self, v: &[f32], p: Pos2) -> f32 {
        let fx = (p.x * 2.0 - self.ox as f32).clamp(0.0, (self.w - 1) as f32);
        let fy = (p.y * 2.0 - self.oy as f32).clamp(0.0, (self.h - 1) as f32);
        let (i, j) = ((fx.floor() as i32).min(self.w - 2).max(0), (fy.floor() as i32).min(self.h - 2).max(0));
        let (tx, ty) = (fx - i as f32, fy - j as f32);
        let at = |di: i32, dj: i32| {
            let (a, b) = ((i + di).min(self.w - 1), (j + dj).min(self.h - 1));
            v[(b * self.w + a) as usize]
        };
        let top = at(0, 0) * (1.0 - tx) + at(1, 0) * tx;
        let bottom = at(0, 1) * (1.0 - tx) + at(1, 1) * tx;
        top * (1.0 - ty) + bottom * ty
    }

    /// Roughness at a point (0 = the floors meet in a straight line there).
    fn amp_at(&self, p: Pos2) -> f32 {
        self.lerp_at(&self.amp, p)
    }

    /// Where a point of the grid lines is drawn (points elsewhere stay put). Borders tear; an
    /// edge between two squares of the same floor runs straight between its (moved) corners,
    /// so it never crosses a border nearby.
    fn at(&self, p: Pos2) -> Pos2 {
        let (on_v, on_h) = (p.x == p.x.round(), p.y == p.y.round());
        if on_v == on_h {
            return if on_v { self.torn(p) } else { p };
        }
        let (v0, t) = if on_v { (pos2(p.x, p.y.floor()), p.y - p.y.floor()) } else { (pos2(p.x.floor(), p.y), p.x - p.x.floor()) };
        let v1 = if on_v { v0 + vec2(0.0, 1.0) } else { v0 + vec2(1.0, 0.0) };
        let mid = (v0 + (v1 - v0) * 0.5) * 2.0;
        let (i, j) = (mid.x.round() as i32 - self.ox, mid.y.round() as i32 - self.oy);
        if i >= 0 && j >= 0 && i < self.w && j < self.h && self.border[(j * self.w + i) as usize] {
            return self.torn(p);
        }
        let (d0, d1) = (self.torn(v0) - v0, self.torn(v1) - v1);
        p + d0 + (d1 - d0) * t
    }

    /// A point of a border moved by the tearing. The sideways shift changes quickly going up
    /// or down and only slowly going across (and the other way round for the shift up and
    /// down), so vertical borders tear finely, horizontal ones too, and no border ever folds
    /// over itself; corners move with both and tear as well.
    ///
    /// The spacing is not used to scale positions directly: where it changes (one border meeting
    /// another with other settings), positions far from the map's corner would be squeezed and
    /// the border would tear into long spikes. Instead the tears are worked out at the spacings
    /// 1/4, 1/2, 1, 2 and 4, and the two around the wanted spacing are blended.
    fn torn(&self, p: Pos2) -> Pos2 {
        let a = self.amp_at(p);
        if a <= 0.0 {
            return p;
        }
        let l = self.lerp_at(&self.spacing, p).clamp(0.25, 4.0).log2();
        let k0 = l.floor().min(1.0);
        let t = l - k0;
        let at = |k: f32| -> Vec2 {
            let f = 2.4 / k.exp2();
            const SLOW: f32 = 0.15;
            vec2(tear_noise(0x2f6b_1d93, p.x * f * SLOW, p.y * f), tear_noise(0x85eb_ca6b, p.x * f, p.y * f * SLOW))
        };
        let mut d = if t < 1e-4 {
            at(k0)
        } else if t > 1.0 - 1e-4 {
            at(k0 + 1.0)
        } else {
            // Blending two unrelated tears flattens them a little: make up for it.
            (at(k0) * (1.0 - t) + at(k0 + 1.0) * t) / ((1.0 - t).powi(2) + t * t).sqrt()
        };
        d *= a;
        // Elevation edges crumble finely as well, so the brink is not one smooth line.
        let c = self.lerp_at(&self.crumble, p);
        if c > 0.0 {
            let fine = (a * 0.2).min(0.04) * c;
            let n = |seed: u32, f: f32| vec2(vnoise2(seed, p.x * f, p.y * f), vnoise2(seed ^ 0x68e3_1da4, p.x * f + 17.3, p.y * f - 5.1));
            d += (n(0x1b87_3593, 10.0) * 0.6 + n(0xcc9e_2d51, 23.0) * 0.25) * fine;
        }
        p + d
    }

    /// Is the square at (x, y) drawn as a plain square (no rough edge anywhere around it)?
    fn plain(&self, x: u32, y: u32) -> bool {
        let (i, j) = (2 * x as i32, 2 * y as i32);
        (0..=2).all(|dj| {
            (0..=2).all(|di| {
                if di == 1 && dj == 1 {
                    return true;
                }
                let (a, b) = (i + di - self.ox, j + dj - self.oy);
                a < 0 || b < 0 || a >= self.w || b >= self.h || self.amp[(b * self.w + a) as usize] <= 0.0
            })
        })
    }
}

/// Cuts a simple polygon into triangles (ear clipping), adding their corners (as `start` +
/// index into `pts`) to `out`. Works for any shape a torn square takes, however jagged.
fn triangulate(pts: &[Pos2], start: u32, out: &mut Vec<u32>) {
    let n = pts.len();
    if n < 3 {
        return;
    }
    let cross = |a: Pos2, b: Pos2, c: Pos2| (b - a).x * (c - a).y - (b - a).y * (c - a).x;
    let area: f32 = (0..n).map(|i| { let (a, b) = (pts[i], pts[(i + 1) % n]); a.x * b.y - b.x * a.y }).sum();
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    let inside = |p: Pos2, a: Pos2, b: Pos2, c: Pos2| cross(a, b, p) * sign >= 0.0 && cross(b, c, p) * sign >= 0.0 && cross(c, a, p) * sign >= 0.0;
    let mut idx: Vec<usize> = (0..n).collect();
    let mut i = 0;
    let mut since = 0;
    while idx.len() > 3 {
        let m = idx.len();
        let (ia, ib, ic) = (idx[(i + m - 1) % m], idx[i % m], idx[(i + 1) % m]);
        let (a, b, c) = (pts[ia], pts[ib], pts[ic]);
        let turn = cross(a, b, c) * sign;
        if turn.abs() < 1e-9 {
            // A point on a straight stretch: no triangle needed.
            idx.remove(i % m);
            since = 0;
            continue;
        }
        let ear = turn > 0.0 && !idx.iter().any(|&j| j != ia && j != ib && j != ic && pts[j] != a && pts[j] != b && pts[j] != c && inside(pts[j], a, b, c));
        if ear || since > m {
            // (A polygon that crosses itself has no ear left: cut anyway rather than stop.)
            out.extend_from_slice(&[start + ia as u32, start + ib as u32, start + ic as u32]);
            idx.remove(i % m);
            since = 0;
        } else {
            i = (i + 1) % m;
            since += 1;
        }
        if i >= idx.len() {
            i = 0;
        }
    }
    out.extend_from_slice(&[start + idx[0] as u32, start + idx[1] as u32, start + idx[2] as u32]);
}

/// A point on a grid line, the same however it is reached (so neighbours share their edges
/// exactly): `k` of `segs` steps along the edge starting at (x, y).
fn edge_point(vertical: bool, x: u32, y: u32, k: usize, segs: usize) -> Pos2 {
    let t = k as f32 / segs as f32;
    if vertical { pos2(x as f32, y as f32 + t) } else { pos2(x as f32 + t, y as f32) }
}

/// The outline of square (x, y), clockwise from its top left corner, `segs` points per side.
fn square_outline(x: u32, y: u32, segs: usize) -> Vec<Pos2> {
    let mut v = Vec::with_capacity(segs * 4);
    v.extend((0..segs).map(|k| edge_point(false, x, y, k, segs)));
    v.extend((0..segs).map(|k| edge_point(true, x + 1, y, k, segs)));
    v.extend((0..segs).map(|k| edge_point(false, x, y + 1, segs - k, segs)));
    v.extend((0..segs).map(|k| edge_point(true, x, y, segs - k, segs)));
    v
}

/// Adds a band between two curves offset from a line, with every point moved by the warp:
/// point i is `base[i] + n * d0[i]` to `base[i] + n * d1[i]`, with colours c0 / c1 at each side,
/// both made fainter by `weight[i]` if given.
#[allow(clippy::too_many_arguments)]
fn warped_band(m: &mut Mesh, warp: &Warp, base: &[Pos2], n: Vec2, d0: &[f32], d1: &[f32], c0: &[Color32], c1: &[Color32], uv: &dyn Fn(Pos2) -> Pos2, weight: Option<&[f32]>) {
    let start = m.vertices.len() as u32;
    for i in 0..base.len() {
        // Offsets from where the line is drawn, so the band follows its tears without folding.
        let b = warp.at(base[i]);
        let (p0, p1) = (b + n * d0[i], b + n * d1[i]);
        let w = weight.map_or(1.0, |w| w[i]);
        let fade = |c: Color32| if w >= 1.0 { c } else { c.gamma_multiply(w) };
        m.vertices.push(Vertex { pos: p0, uv: uv(p0), color: fade(c0[i]) });
        m.vertices.push(Vertex { pos: p1, uv: uv(p1), color: fade(c1[i]) });
    }
    for i in 0..base.len().saturating_sub(1) as u32 {
        let a = start + i * 2;
        m.indices.extend_from_slice(&[a, a + 1, a + 3, a, a + 3, a + 2]);
    }
}

/// A quarter ring round grid point `p`, in the quarter `dir` points into, from radius r0 to r1
/// (colours c0 to c1), with every point moved by the warp.
#[allow(clippy::too_many_arguments)]
fn warped_fan(m: &mut Mesh, warp: &Warp, p: Pos2, dir: Vec2, r0: f32, r1: f32, c0: Color32, c1: Color32, uv: &dyn Fn(Pos2) -> Pos2) {
    const ARC: usize = 8;
    let start = m.vertices.len() as u32;
    for k in 0..=ARC {
        let a = std::f32::consts::FRAC_PI_2 * k as f32 / ARC as f32;
        let d = vec2(a.cos() * dir.x, a.sin() * dir.y);
        let c = warp.at(p);
        let (q0, q1) = (c + d * r0, c + d * r1);
        m.vertices.push(Vertex { pos: q0, uv: uv(q0), color: c0 });
        m.vertices.push(Vertex { pos: q1, uv: uv(q1), color: c1 });
    }
    for k in 0..ARC as u32 {
        let a = start + k * 2;
        m.indices.extend_from_slice(&[a, a + 1, a + 3, a, a + 3, a + 2]);
    }
}

/// How much of the spilling floor shows at fraction t (0..1) across a blend (mottled in the
/// middle, so it blends like paint rather than a gradient) at point p. `patchy` (0..1, see
/// `patchiness`): wide blends break up into clumps of one floor or the other with a short fade
/// between, instead of a wide band where both show at half strength and look washed out.
fn top_share(t: f32, p: Pos2, patchy: f32) -> f32 {
    let n = noise2(0x6c8e_9cf5, p.x * 2.2 + t * 2.7, p.y * 2.2 - t * 1.9);
    let bell = (std::f32::consts::PI * t).sin();
    let soft = (1.0 - smooth(t) + 0.15 * n * bell).clamp(0.0, 1.0);
    if patchy <= 0.0 {
        return soft;
    }
    let fine = noise2(0x2f6b_a7c1, p.x * 4.6 - t * 3.1, p.y * 4.6 + t * 3.7);
    let v = 1.0 - t + (0.34 * n + 0.1 * fine) * bell;
    let clumps = smooth((v - 0.5) * 1.6 + 0.5);
    soft + (clumps - soft) * patchy
}

/// How patchy a blend of width `fw` is (see `top_share`): none for narrow blends, fully for
/// the softest.
fn patchiness(fw: f32) -> f32 {
    0.8 * smooth((fw - 0.6) / 0.8)
}

fn white(a: f32) -> Color32 {
    Color32::from_white_alpha((a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// Steps of a blend on the spilling floor's side of the line, and beyond it.
const STEPS_IN: usize = 4;
const STEPS_OUT: usize = 6;

/// Where the line lies across the blend at point p (as a fraction, 0 = the spilling floor's
/// side): `inset` (see `border_inset`), wandering a little along the border so the middle of
/// the fade is not ruler-straight. A blend that lies wholly beyond the line stays so.
fn fade_line(inset: f32, p: Pos2) -> f32 {
    if inset < 1e-3 {
        return 0.0;
    }
    (inset + 0.12 * (inset / 0.25).min(1.0) * noise2(0x2b7f_1c43, p.x * 0.9, p.y * 0.9)).clamp(0.0, 1.0)
}

/// Width of a blend at point p, kept short enough that neither side reaches past the
/// neighbouring square (where it would cover a third floor), with `amp` how far rough borders
/// move the line.
fn fade_width(fw: f32, line: f32, amp: f32, p: Pos2) -> f32 {
    blend_width(fw, p).min((0.92 - amp).max(0.3) / line.max(1.0 - line))
}

/// Fraction across a blend of step j on the spilling floor's side (`inside`) or beyond the line.
fn fade_t(line: f32, j: usize, inside: bool) -> f32 {
    if inside {
        line * j as f32 / STEPS_IN as f32
    } else {
        line + (1.0 - line) * j as f32 / STEPS_OUT as f32
    }
}

/// The points of a border, carried on past an end (fading out over `RUN_ON` squares) where
/// `on[end]`, with the weight of each point. A blend that runs on past the corner fills the bits
/// of its side that a torn corner pushes beyond the line's end, instead of stopping there with a
/// hard edge; it only runs on over its own floor, where it does not show otherwise.
fn run_on(pts: &[Pos2], on: [bool; 2]) -> (Vec<Pos2>, Vec<f32>) {
    const RUN_ON: f32 = 0.4;
    const STEPS: usize = 4;
    let last = pts.len() - 1;
    let dir = (pts[last] - pts[0]).normalized();
    let mut p = Vec::with_capacity(pts.len() + 2 * STEPS);
    let mut w = Vec::with_capacity(pts.len() + 2 * STEPS);
    if on[0] {
        for k in (1..=STEPS).rev() {
            let t = k as f32 / STEPS as f32;
            p.push(pts[0] - dir * RUN_ON * t);
            w.push(1.0 - smooth(t));
        }
    }
    p.extend_from_slice(pts);
    w.extend(std::iter::repeat_n(1.0, pts.len()));
    if on[1] {
        for k in 1..=STEPS {
            let t = k as f32 / STEPS as f32;
            p.push(pts[last] + dir * RUN_ON * t);
            w.push(1.0 - smooth(t));
        }
    }
    (p, w)
}

/// Width of a blend at point p: it varies a little along a border, so it looks natural.
fn blend_width(fw: f32, p: Pos2) -> f32 {
    fw * (1.0 + 0.35 * noise2(0x51ed_270b, p.x * 1.3, p.y * 1.3))
}

fn build_block(plane: &Plane, looks: &[Option<Look>], ground: &Ground, bx: u32, by: u32, detail: Detail) -> Block {
    let pattern = &ground.pattern[..];
    let (x0, y0) = (bx * CHUNK, by * CHUNK);
    let (x1, y1) = ((x0 + CHUNK).min(plane.width), (y0 + CHUNK).min(plane.height));
    let mut used = vec![false; 0];
    let mut base = Layers::default();
    let mut flat = Mesh::default();
    // The other floor reaching into the spilling floor's side of a blend: drawn after all
    // plain squares, before the blends.
    let mut ext = Layers::default();
    let mut over = Layers::default();
    let mut shade = Mesh::default();
    let warp = Warp::new(plane, looks, ground, (x0, x1, y0, y1), detail);
    let segs = detail.segments();

    // The squares, with their rough edges.
    for y in y0..y1 {
        for x in x0..x1 {
            let s = Side::of(plane, looks, pattern, x, y);
            if s.t == NONE {
                continue;
            }
            mark(&mut used, s.t);
            let plain = warp.plain(x, y);
            let r = Rect::from_min_size(pos2(x as f32, y as f32), vec2(1.0, 1.0));
            let fan = |m: &mut Mesh, uv: &dyn Fn(Pos2) -> Pos2, color: Color32| {
                if plain {
                    let i = m.vertices.len() as u32;
                    for p in [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()] {
                        m.vertices.push(Vertex { pos: p, uv: uv(p), color });
                    }
                    m.indices.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
                } else {
                    // The moved outline, cut into triangles.
                    let ring: Vec<Pos2> = square_outline(x, y, segs).iter().map(|p| warp.at(*p)).collect();
                    let start = m.vertices.len() as u32;
                    for q in &ring {
                        m.vertices.push(Vertex { pos: *q, uv: uv(*q), color });
                    }
                    triangulate(&ring, start, &mut m.indices);
                }
            };
            match s.look {
                Some(l @ Look { tex: Some(tex), .. }) => {
                    // The floor, each of its triangles followed by its height's light or shade
                    // (the height taken in this square, even where its outline reaches past it).
                    let m = base.mesh(s.key(), tex);
                    let from = m.indices.len();
                    fan(m, &|p| world_uv(&l, p), Color32::WHITE);
                    let (fx0, fy0) = (x as f32, y as f32);
                    light_after(m, from, &|q| square_height(plane, x, y, (q.x - fx0).clamp(0.0, 1.0), (q.y - fy0).clamp(0.0, 1.0)));
                }
                Some(l) => fan(&mut flat, &flat_uv, l.placeholder),
                None => fan(&mut flat, &flat_uv, Color32::from_rgb(110, 40, 60)),
            }
        }
    }

    // Borders. A block owns the borders on the top and left side of each of its squares.
    for vertical in [true, false] {
        for y in y0..y1 {
            for x in x0..x1 {
                let (ax, ay) = if vertical { (x.wrapping_sub(1), y) } else { (x, y.wrapping_sub(1)) };
                if (vertical && x == 0) || (!vertical && y == 0) {
                    continue;
                }
                let a = Side::of(plane, looks, pattern, ax, ay);
                let b = Side::of(plane, looks, pattern, x, y);
                mark(&mut used, a.t);
                mark(&mut used, b.t);
                if !differs(&a, &b) {
                    continue;
                }
                let edge = if vertical { Edge::V { x, y } } else { Edge::H { x, y } };
                // Walls separate floors: no blending underneath (or through) them.
                let walled = plane.wall(edge) != NONE;
                let n = if vertical { vec2(1.0, 0.0) } else { vec2(0.0, 1.0) };
                let pts: Vec<Pos2> = (0..=segs).map(|k| edge_point(vertical, x, y, k, segs)).collect();
                let len = pts.len();

                // Soft blend: the spilling floor fades out across the line, over the other
                // floor, which first reaches a little way into the spilling floor's side.
                // A height change (not a slope) is a hard edge: floors never blend across it.
                let cliff = a.height != b.height && !plane.slope(edge);
                let fw = if walled || cliff || detail == Detail::Low || a.rank == b.rank { 0.0 } else { border_feather(&a, &b) };
                if fw > 0.0 {
                    let top = over_of(&a, &b);
                    let (low, st) = if std::ptr::eq(top, &a) { (&b, 1.0f32) } else { (&a, -1.0f32) };
                    let inset = border_inset(&a, &b);
                    let amp = border_amp(&a, &b);
                    // The square past each end of the line on the given side (if on the map) and
                    // whether its floor is `t`.
                    let past = |end: u32, sq: (u32, u32), t: &Side| -> bool {
                        let step = |v: u32| if end == 0 { v.wrapping_sub(1) } else { v + 1 };
                        let (px, py) = if vertical { (sq.0, step(y)) } else { (step(x), sq.1) };
                        px < plane.width && py < plane.height && Side::of(plane, looks, pattern, px, py).rank == t.rank
                    };
                    let (top_sq, low_sq) = if st > 0.0 { ((ax, ay), (x, y)) } else { ((x, y), (ax, ay)) };
                    // The other floor fades in on the spilling floor's side, the spilling floor
                    // fades out on the other side: each runs on where that side goes on with
                    // its own floor.
                    let (pts_in, w_in) = run_on(&pts, [0, 1].map(|e| past(e, top_sq, low)));
                    let (pts_out, w_out) = run_on(&pts, [0, 1].map(|e| past(e, low_sq, top)));
                    let patchy = patchiness(fw);
                    let band = |m: &mut Mesh, pts: &[Pos2], w: &[f32], inside: bool, l: &Look| {
                        let len = pts.len();
                        let line: Vec<f32> = pts.iter().map(|p| fade_line(inset, *p)).collect();
                        let bw: Vec<f32> = pts.iter().zip(&line).map(|(p, l)| fade_width(fw, *l, amp, *p)).collect();
                        // Offsets (towards b) and shares of the spilling floor at step j.
                        let off = |j: usize| -> Vec<f32> { (0..len).map(|i| bw[i] * (fade_t(line[i], j, inside) - line[i]) * st).collect() };
                        let share = |j: usize| -> Vec<Color32> {
                            (0..len)
                                .map(|i| {
                                    let a = top_share(fade_t(line[i], j, inside), pts[i], patchy);
                                    white(if inside { 1.0 - a } else { a })
                                })
                                .collect()
                        };
                        for j in 0..if inside { STEPS_IN } else { STEPS_OUT } {
                            warped_band(m, &warp, pts, n, &off(j), &off(j + 1), &share(j), &share(j + 1), &|p| world_uv(l, p), Some(w));
                        }
                    };
                    // On the spilling floor's side, the other floor fades in towards the line...
                    if inset >= 1e-3 {
                        if let Some(l @ Look { tex: Some(tex), .. }) = low.look {
                            band(ext.mesh(low.key(), tex), &pts_in, &w_in, true, &l);
                        }
                    }
                    // ...and beyond it, the spilling floor fades out over the other floor.
                    if let Some(l @ Look { tex: Some(tex), .. }) = top.look {
                        band(over.mesh(top.key(), tex), &pts_out, &w_out, false, &l);
                    }
                }

                // Optional dark outline (terrain setting "black border").
                if a.rank != b.rank && (a.look.is_some_and(|l| l.black_border) || b.look.is_some_and(|l| l.black_border)) {
                    let c = vec![Color32::from_black_alpha(200); len];
                    warped_band(&mut shade, &warp, &pts, n, &vec![-0.025; len], &vec![0.025; len], &c, &c, &flat_uv, None);
                }
            }
        }
    }

    // Outer corners: where a floor spills over both its neighbours at a grid point, its blend
    // (and a higher floor's shadow) runs round the corner instead of leaving a notch.
    if detail != Detail::Low {
        for y in y0.max(1)..y1 {
            for x in x0.max(1)..x1 {
                let at = |dx: u32, dy: u32| Side::of(plane, looks, pattern, x - 1 + dx, y - 1 + dy);
                let sides = [[at(0, 0), at(1, 0)], [at(0, 1), at(1, 1)]];
                for qy in 0..2usize {
                    for qx in 0..2usize {
                        let q = &sides[qy][qx];
                        // Its neighbours across the two lines through the point.
                        let hn = &sides[qy][1 - qx];
                        let vn = &sides[1 - qy][qx];
                        let e_h = Edge::V { x, y: y - 1 + qy as u32 };
                        let e_v = Edge::H { x: x - 1 + qx as u32, y };
                        if plane.wall(e_h) != NONE || plane.wall(e_v) != NONE {
                            continue;
                        }
                        let p = pos2(x as f32, y as f32);
                        let dir = vec2(if qx == 0 { 1.0 } else { -1.0 }, if qy == 0 { 1.0 } else { -1.0 });
                        // Blend: a floor that spills over both neighbours fades out round the
                        // corner; a floor that both spill over fades in round it.
                        let diag = &sides[1 - qy][1 - qx];
                        // Only across lines that blend (not across a height change).
                        let level = |e: Edge, t: &Side, o: &Side| t.height == o.height || plane.slope(e);
                        let spills = |t: &Side, o: &Side, e: Edge| t.rank != o.rank && level(e, t, o) && std::ptr::eq(over_of(t, o), t) && border_feather(t, o) > 0.0;
                        let fan = |o: &Side| (border_feather(q, o), border_inset(q, o));
                        let (fh, fv) = (fan(hn), fan(vn));
                        let inset = fh.1.min(fv.1);
                        let line = fade_line(inset, p);
                        let fw = fade_width(fh.0.min(fv.0), line, border_amp(q, hn).max(border_amp(q, vn)), p);
                        let patchy = patchiness(fh.0.min(fv.0));
                        if diag.rank != q.rank && spills(q, hn, e_h) && spills(q, vn, e_v) {
                            if let Some(l @ Look { tex: Some(tex), .. }) = q.look {
                                let m = over.mesh(q.key(), tex);
                                for j in 0..STEPS_OUT {
                                    let (t0, t1) = (fade_t(line, j, false), fade_t(line, j + 1, false));
                                    warped_fan(m, &warp, p, dir, fw * (t0 - line), fw * (t1 - line), white(top_share(t0, p, patchy)), white(top_share(t1, p, patchy)), &|p| world_uv(&l, p));
                                }
                            }
                        }
                        if inset >= 1e-3 && diag.rank != q.rank && spills(hn, q, e_h) && spills(vn, q, e_v) {
                            if let Some(l @ Look { tex: Some(tex), .. }) = q.look {
                                let m = ext.mesh(q.key(), tex);
                                for j in 0..STEPS_IN {
                                    let (t0, t1) = (fade_t(line, j, true), fade_t(line, j + 1, true));
                                    warped_fan(m, &warp, p, dir, fw * (line - t1), fw * (line - t0), white(1.0 - top_share(t1, p, patchy)), white(1.0 - top_share(t0, p, patchy)), &|p| world_uv(&l, p));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let cliff_shade = cliff_shadow(plane, looks, pattern, &warp, segs, (x0, x1, y0, y1), detail);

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
    let fence_of = |t: u16| looks.get(t as usize).copied().flatten().and_then(|l| l.fence);
    let shadow_pieces: Vec<(bool, u16, Rect)> = near
        .iter()
        .map(|&(v, t, r)| match fence_of(t) {
            Some(f) => {
                let c = r.center();
                let h = f.solid_half;
                (v, t, if v { Rect::from_min_max(pos2(c.x - h, r.min.y), pos2(c.x + h, r.max.y)) } else { Rect::from_min_max(pos2(r.min.x, c.y - h), pos2(r.max.x, c.y + h)) })
            }
            None => (v, t, r),
        })
        .collect();
    // Round posts of fences cast round shadows: along the strips, and at every joint (whose
    // piece has one too).
    let mut discs: Vec<(Pos2, f32)> = Vec::new();
    for &(v, t, r) in &near {
        let Some(f) = fence_of(t) else { continue };
        let (posts, len) = if v { (f.posts_v, f.strip_v.map_or(f.strip.0, |s| s.1)) } else { (f.posts, f.strip.0) };
        let biggest = posts.iter().map(|p| p.1).fold(0.0f32, f32::max);
        if biggest <= 0.0 || len <= 0.0 {
            continue;
        }
        let c = r.center();
        let (a, b) = if v { (r.min.y, r.max.y) } else { (r.min.x, r.max.x) };
        let at = |d: f32| if v { pos2(c.x, d) } else { pos2(d, c.y) };
        for &(along, radius) in posts.iter().filter(|p| p.1 > 0.0) {
            let mut d = (a / len).floor() * len + along;
            while d < b {
                if d >= a {
                    discs.push((at(d), radius));
                }
                d += len;
            }
        }
        // Joints at either end of this piece of fence.
        let (gx, gy) = (c.x.floor() as u32, c.y.floor() as u32);
        let ends = if v { [(gx_of(c.x), gy), (gx_of(c.x), gy + 1)] } else { [(gx, gy_of(c.y)), (gx + 1, gy_of(c.y))] };
        for (px, py) in ends {
            let m = fence_arms(plane, px, py, t);
            if m != 0 && m != (bm_core::fence::N | bm_core::fence::S) && m != (bm_core::fence::E | bm_core::fence::W) {
                discs.push((pos2(px as f32, py as f32), biggest));
            }
        }
    }
    let wall_shadow = wall_shadow_image(&shadow_pieces, &discs, Rect::from_min_max(pos2(x0 as f32, y0 as f32), pos2(x1 as f32, y1 as f32)));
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
        let shapes: Vec<WallShape> = near.iter().filter(|p| fence_of(p.1).is_none()).map(|&(v, t, r)| shape_of(v, t, r)).collect();
        wall_shade_image(&shapes, shade_area)
    } else {
        None
    };
    let mut shade_mesh = Mesh::default();
    let mut wall_lift = Layers::default();
    for &(vertical, t, r) in &pieces {
        mark(&mut used, t);
        let look = looks.get(t as usize).copied().flatten();
        if look.is_some_and(|l| l.fence.is_some()) {
            continue;
        }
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
    // Blends get the light or shade of the ground they lie on as well (they lie only across
    // borders on one level or over slopes, where the height runs on smoothly).
    for m in ext.by_terrain.values_mut().chain(over.by_terrain.values_mut()) {
        light_after(m, 0, &|q| height_at(plane, q));
    }
    let ext_v = ext.into_vec();
    let mut walls_v = walls.into_vec();
    walls_v.push(wall_flat);
    walls_v.extend(wall_lift.into_vec());
    walls_v.extend(fence_meshes(plane, looks, (x0, x1 + last_x, y0, y1 + last_y)));
    let wall_shade = shade_img.map(|img| (img, shade_mesh));
    Block {
        used: used.iter().enumerate().filter(|(_, s)| **s).map(|(i, _)| i as u16).collect(),
        base: base_v,
        ext: ext_v,
        over: over.into_vec(),
        shade,
        wall_shadow,
        walls: walls_v,
        wall_shade,
        cliff_shade,
        ..Default::default()
    }
}

/// Shadows cast by higher ground onto the squares below it. Each lower square near a height
/// change gets a small picture of its shadow (darkness by distance to the nearest edge of higher
/// ground, so inner and outer corners join up by themselves), drawn inside the square's own
/// rough outline only, so no shadow ever falls on the higher ground.
fn cliff_shadow(plane: &Plane, looks: &[Option<Look>], pattern: &[i8], warp: &Warp, segs: usize, (x0, x1, y0, y1): (u32, u32, u32, u32), detail: Detail) -> Option<(ColorImage, Mesh)> {
    struct Cliff {
        pts: Vec<Pos2>,
        bounds: Rect,
        diff: i32,
        /// The lower side is right of or below the higher (it gets the cast shadow).
        cast: bool,
        vertical: bool,
        /// Where the line starts (its top or left end, before tearing).
        start: f32,
    }
    let res: f32 = match detail {
        Detail::Low => 10.0,
        Detail::Medium => 20.0,
        Detail::High => 32.0,
    };
    // A square's picture reaches this far past it (its outline moves with the rough edges).
    const MARGIN: f32 = 0.4;
    let tile = ((1.0 + 2.0 * MARGIN) * res).ceil() as usize;
    let (pw, ph) = (plane.width, plane.height);
    let mut cliffs: Vec<Cliff> = Vec::new();
    let mut found: HashMap<(bool, u32, u32), Option<usize>> = HashMap::new();
    // The height changes near square (x, y) whose lower side is at height h.
    // (Each with whether the square is on the line's higher side: it then gets the brink's
    // shade instead of the shadow.)
    let mut near = |x: u32, y: u32, h: i32| -> Vec<(usize, bool)> {
        let mut out = Vec::new();
        for vertical in [true, false] {
            let (ex0, ex1, ey0, ey1) = if vertical { (x as i64 - 1, x as i64 + 2, y as i64 - 1, y as i64 + 1) } else { (x as i64 - 1, x as i64 + 1, y as i64 - 1, y as i64 + 2) };
            for ey in ey0..=ey1 {
                for ex in ex0..=ex1 {
                    // The squares on either side of the line.
                    let (ax, ay) = if vertical { (ex - 1, ey) } else { (ex, ey - 1) };
                    if ax < 0 || ay < 0 || ex < 0 || ey < 0 || ex >= pw as i64 || ey >= ph as i64 || ax >= pw as i64 || ay >= ph as i64 {
                        continue;
                    }
                    let (ex, ey) = (ex as u32, ey as u32);
                    let i = *found.entry((vertical, ex, ey)).or_insert_with(|| {
                        let a = Side::of(plane, looks, pattern, ax as u32, ay as u32);
                        let b = Side::of(plane, looks, pattern, ex, ey);
                        let edge = if vertical { Edge::V { x: ex, y: ey } } else { Edge::H { x: ex, y: ey } };
                        if a.height == b.height || plane.slope(edge) {
                            return None;
                        }
                        let (high, low) = if a.height > b.height { (&a, &b) } else { (&b, &a) };
                        if high.look.is_some_and(|l| l.casts_no_shadow) || low.t == NONE {
                            return None;
                        }
                        let pts: Vec<Pos2> = (0..=segs).map(|k| warp.at(edge_point(vertical, ex, ey, k, segs))).collect();
                        let bounds = Rect::from_points(&pts);
                        cliffs.push(Cliff { pts, bounds, diff: high.height - low.height, cast: a.height > b.height, vertical, start: if vertical { ey as f32 } else { ex as f32 } });
                        Some(cliffs.len() - 1)
                    });
                    if let Some(i) = i {
                        // Only lines with their lower side at this square's height cast onto it.
                        let (a, b) = (plane.elevation_at(ax as u32, ay as u32) as i32, plane.elevation_at(ex, ey) as i32);
                        let wall = |x: u32, y: u32| looks.get(plane.floor_at(x, y) as usize).copied().flatten().is_some_and(|l| l.wall);
                        let (a, b) = (a + if wall(ax as u32, ay as u32) { 6 } else { 0 }, b + if wall(ex, ey) { 6 } else { 0 });
                        if a.min(b) == h {
                            out.push((i, false));
                        } else if a.max(b) == h {
                            out.push((i, true));
                        }
                    }
                }
            }
        }
        out
    };
    // The squares that get a shadow, with the lines casting it.
    let mut shaded: Vec<(u32, u32, Vec<(usize, bool)>)> = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let s = Side::of(plane, looks, pattern, x, y);
            if s.t == NONE {
                continue;
            }
            let list = near(x, y, s.height);
            if !list.is_empty() {
                shaded.push((x, y, list));
            }
        }
    }
    if shaded.is_empty() {
        return None;
    }
    let cols = (shaded.len() as f32).sqrt().ceil() as usize;
    let rows = shaded.len().div_ceil(cols);
    let (iw, ih) = (cols * tile, rows * tile);
    let mut pixels = vec![Color32::TRANSPARENT; iw * ih];
    let mut mesh = Mesh::default();
    let dist = |p: Pos2, pts: &[Pos2]| -> f32 {
        let mut best = f32::INFINITY;
        for w in pts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let ab = b - a;
            let t = ((p - a).dot(ab) / ab.length_sq().max(1e-12)).clamp(0.0, 1.0);
            best = best.min((a + ab * t - p).length_sq());
        }
        best.sqrt()
    };
    for (n, (x, y, list)) in shaded.iter().enumerate() {
        let (tx, ty) = ((n % cols) * tile, (n / cols) * tile);
        let origin = pos2(*x as f32 - MARGIN, *y as f32 - MARGIN);
        for j in 0..tile {
            for i in 0..tile {
                let p = origin + vec2((i as f32 + 0.5) / res, (j as f32 + 0.5) / res);
                let mut a = 0.0f32;
                for &(c, upper) in list {
                    let c = &cliffs[c];
                    if c.bounds.distance_to_pos(p) >= CLIFF_REACH {
                        continue;
                    }
                    if upper {
                        if c.bounds.distance_to_pos(p) < BRINK {
                            a = a.max(brink_alpha(dist(p, &c.pts), c.cast, p));
                        }
                        continue;
                    }
                    // The cast shadow falls down and to the right: none above / left of the
                    // line's start (a short fade instead of a cut).
                    let lead = if c.cast { smooth(((if c.vertical { p.y } else { p.x }) - c.start + 0.05) / 0.15) } else { 1.0 };
                    if lead > 0.0 {
                        a = a.max(lead * cliff_alpha(c.diff, dist(p, &c.pts), c.cast));
                    }
                }
                if a > 0.0 {
                    pixels[(ty + j) * iw + tx + i] = Color32::from_black_alpha((a * 255.0).round() as u8);
                }
            }
        }
        // The square's outline, as its floor is drawn.
        let uv = |p: Pos2| pos2((tx as f32 + (p.x - origin.x) * res) / iw as f32, (ty as f32 + (p.y - origin.y) * res) / ih as f32);
        let start = mesh.vertices.len() as u32;
        if warp.plain(*x, *y) {
            for p in [pos2(*x as f32, *y as f32), pos2(*x as f32 + 1.0, *y as f32), pos2(*x as f32 + 1.0, *y as f32 + 1.0), pos2(*x as f32, *y as f32 + 1.0)] {
                mesh.vertices.push(Vertex { pos: p, uv: uv(p), color: Color32::WHITE });
            }
            mesh.indices.extend_from_slice(&[start, start + 1, start + 2, start, start + 2, start + 3]);
        } else {
            let ring: Vec<Pos2> = square_outline(*x, *y, segs).iter().map(|p| warp.at(*p)).collect();
            for q in &ring {
                mesh.vertices.push(Vertex { pos: *q, uv: uv(*q), color: Color32::WHITE });
            }
            triangulate(&ring, start, &mut mesh.indices);
        }
    }
    Some((ColorImage::new([iw, ih], pixels), mesh))
}


/// The rectangles of the edge walls on the grid lines in `xa..xb` x `ya..yb`.
pub fn wall_pieces(plane: &Plane, xa: u32, xb: u32, ya: u32, yb: u32) -> Vec<(bool, u16, Rect)> {
    let h = WALL_HALF;
    let wall = |e: Edge| -> bool { plane.wall(e) != NONE };
    // How far a wall piece reaches past grid point (px, py) at one of its ends (negative: it
    // stops short of it). `own` is the piece's edge.
    //
    // By default horizontal walls run through corners and vertical ones stop against them,
    // except that a horizontal wall ending at a vertical one running straight through stops
    // against it (a T-junction stays one unbroken wall). A wall set to give way stops at the
    // edge of the others there, and the rule is worked out among the others alone.
    let end = |px: u32, py: u32, own: Edge| -> f32 {
        let arm = |e: Option<Edge>| e.filter(|&e| wall(e));
        let left = arm((px > 0).then(|| Edge::H { x: px - 1, y: py }));
        let right = arm(Some(Edge::H { x: px, y: py }));
        let up = arm((py > 0).then(|| Edge::V { x: px, y: py - 1 }));
        let down = arm(Some(Edge::V { x: px, y: py }));
        let arms = [left, right, up, down];
        let strong = |e: &Option<Edge>| e.is_some_and(|e| !plane.gives_way(e));
        let any_strong = arms.iter().any(|a| strong(a) && *a != Some(own));
        if plane.gives_way(own) && any_strong {
            return -h;
        }
        // The walls that count here.
        let counts = |a: &Option<Edge>| if arms.iter().any(strong) { strong(a) } else { a.is_some() };
        let [left, right, up, down] = arms.map(|a| counts(&a));
        match own {
            Edge::H { x, .. } => {
                let ahead = if x == px { left } else { right };
                if ahead {
                    0.0
                } else if up && down {
                    -h
                } else {
                    h
                }
            }
            Edge::V { y, .. } => {
                let ahead = if y == py { up } else { down };
                if ahead {
                    0.0
                } else if left || right {
                    -h
                } else {
                    h
                }
            }
        }
    };
    let mut pieces: Vec<(bool, u16, Rect)> = Vec::new();
    for y in ya..yb {
        for x in xa..xb {
            let e = Edge::H { x, y };
            let t = plane.wall(e);
            if t != NONE && x < plane.width {
                let (left, right) = (end(x, y, e), end(x + 1, y, e));
                pieces.push((false, t, Rect::from_min_max(pos2(x as f32 - left, y as f32 - h), pos2(x as f32 + 1.0 + right, y as f32 + h))));
            }
            let e = Edge::V { x, y };
            let t = plane.wall(e);
            if t != NONE && y < plane.height {
                let (top, bottom) = (end(x, y, e), end(x, y + 1, e));
                pieces.push((true, t, Rect::from_min_max(pos2(x as f32 - h, y as f32 - top), pos2(x as f32 + h, y as f32 + 1.0 + bottom))));
            }
        }
    }
    pieces
}

/// Fences (walls whose terrain is a fence) on the edges and grid points of `x0..x1` x `y0..y1`:
/// the strip along each wall section, then the joint pieces at corners, T-joints, crossings and
/// ends. A joint piece fades out along its arms into the strip below it, so both meet without a
/// seam. Where a joint piece is missing, the strips reach over the joint instead.
fn fence_meshes(plane: &Plane, looks: &[Option<Look>], (x0, x1, y0, y1): (u32, u32, u32, u32)) -> Vec<Mesh> {
    use bm_core::fence::{pick_joint, E, N, S, W};
    let fence = |e: Edge| -> Option<(u16, Look, FenceLook)> {
        let t = plane.wall(e);
        if t == NONE {
            return None;
        }
        let l = looks.get(t as usize).copied().flatten()?;
        Some((t, l, l.fence?))
    };
    // Arms of fence `t` at grid point (x, y).
    let arms = |x: u32, y: u32, t: u16| -> u8 {
        let mut m = 0;
        let is = |e: Edge| plane.wall(e) == t;
        if y > 0 && is(Edge::V { x, y: y - 1 }) {
            m |= N;
        }
        if is(Edge::H { x, y }) {
            m |= E;
        }
        if is(Edge::V { x, y }) {
            m |= S;
        }
        if x > 0 && is(Edge::H { x: x - 1, y }) {
            m |= W;
        }
        m
    };
    let have = |f: &FenceLook| -> Vec<u8> { (0..16u8).filter(|&m| f.joints[m as usize].is_some()).collect() };
    // Other walls (anything but fence `t`) and how far they reach around grid point (x, y).
    let others = wall_pieces(plane, x0.saturating_sub(1), (x1 + 1).min(plane.width + 1), y0.saturating_sub(1), (y1 + 1).min(plane.height + 1));
    let others_at = |x: u32, y: u32, t: u16| -> Vec<Rect> {
        let p = pos2(x as f32, y as f32);
        others.iter().filter(|o| o.1 != t && o.2.expand(0.01).contains(p)).map(|o| o.2).collect()
    };
    // Does a joint piece get drawn at (x, y) for fence `t`? Not an end piece where the fence runs
    // into another wall: it stops at that wall's edge instead.
    let joint_at = |x: u32, y: u32, t: u16, f: &FenceLook| -> Option<(u8, usize, u8)> {
        let m = arms(x, y, t);
        if m == 0 || m == (N | S) || m == (E | W) {
            return None;
        }
        if m.count_ones() == 1 && !others_at(x, y, t).is_empty() {
            return None;
        }
        let h = have(f);
        pick_joint(&h, m).map(|(i, k)| (m, h[i] as usize, k))
    };
    // The joint piece at (x, y) made to fit its strips, if ready (asked for if not), and how
    // far its arms reach.
    let baked_at = |x: u32, y: u32, t: u16, f: &FenceLook| -> Option<(TextureId, f32)> {
        let (m, piece, _) = joint_at(x, y, t, f)?;
        let (_, size) = f.joints[piece]?;
        if f.strip_px.0 == 0 || f.strip_px.1 == 0 {
            return None;
        }
        let phase = |at: u32, len: f32, px: u32| ((at as f32 / len).rem_euclid(1.0) * px as f32).round() as u32 % px;
        let ph = phase(x, f.strip.0, f.strip_px.0);
        let pv = phase(y, f.strip_v.map_or(f.strip.0, |v| v.1), f.strip_px.1);
        let key = (f.id, f.size.to_bits(), m, ph, pv);
        let ready = BAKED.lock().ok().and_then(|b| b.get(&key).copied());
        if ready.is_none() {
            if WANTED.lock().is_ok_and(|mut w| w.insert(key)) {
                WANTED_NEW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
        let sz = f.size.max(0.01);
        let lim = bm_core::fence::arm_reach(f.solid_half / sz, size / 2.0 / sz, sz, f.px) * sz;
        ready.map(|t| (t, lim))
    };
    // Meshes by (order, terrain, piece): vertical strips, then horizontal ones, then joints.
    let mut meshes: BTreeMap<(u8, u16, u64), Mesh> = BTreeMap::new();
    let quad = |m: &mut Mesh, corners: [Pos2; 4], uvs: [Pos2; 4]| {
        let i = m.vertices.len() as u32;
        for (p, uv) in corners.into_iter().zip(uvs) {
            m.vertices.push(Vertex { pos: p, uv, color: Color32::WHITE });
        }
        m.indices.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
    };
    for y in y0..y1 {
        for x in x0..x1 {
            for vertical in [true, false] {
                let e = if vertical { Edge::V { x, y } } else { Edge::H { x, y } };
                if (vertical && y >= plane.height) || (!vertical && x >= plane.width) {
                    continue;
                }
                let Some((t, l, f)) = fence(e) else { continue };
                let Some(tex) = l.tex else { continue };
                // How far past each end the strip reaches: over a corner or T-joint that has no
                // piece of its own (so the strips cover it), else up to the grid point. Where it
                // runs into another wall, it stops short at that wall's edge (negative).
                let reach = |px: u32, py: u32, along: u8| -> f32 {
                    let walls = others_at(px, py, t);
                    if !walls.is_empty() {
                        let (fx, fy) = (px as f32, py as f32);
                        // `along` points from the strip out past this end.
                        let back = walls
                            .iter()
                            .map(|r| match along {
                                N => r.max.y - fy,
                                S => fy - r.min.y,
                                W => r.max.x - fx,
                                _ => fx - r.min.x,
                            })
                            .fold(0.0f32, f32::max);
                        return -back.clamp(0.0, 0.6);
                    }
                    if let Some((_, lim)) = baked_at(px, py, t, &f) {
                        return -lim;
                    }
                    let m = arms(px, py, t);
                    let crosses = if vertical { m & (E | W) != 0 } else { m & (N | S) != 0 };
                    if crosses && m & along == 0 && joint_at(px, py, t, &f).is_none() { f.solid_half } else { 0.0 }
                };
                if vertical {
                    let (a, b) = (y as f32 - reach(x, y, N), y as f32 + 1.0 + reach(x, y + 1, S));
                    let c = x as f32;
                    let (tex, len, th, turned) = match f.strip_v {
                        Some((tv, len, th)) => (tv, len, th, false),
                        None => (tex, f.strip.0, f.strip.1, true),
                    };
                    let (l0, l1) = (c - th / 2.0, c + th / 2.0);
                    let corners = [pos2(l0, a), pos2(l1, a), pos2(l1, b), pos2(l0, b)];
                    let uvs = if turned {
                        // The strip turned so its top side faces left (light from the top left).
                        [pos2(a / len, 0.0), pos2(a / len, 1.0), pos2(b / len, 1.0), pos2(b / len, 0.0)]
                    } else {
                        [pos2(0.0, a / len), pos2(1.0, a / len), pos2(1.0, b / len), pos2(0.0, b / len)]
                    };
                    quad(meshes.entry((0, t, 0u64)).or_insert_with(|| Mesh::with_texture(tex)), corners, uvs);
                } else {
                    let (a, b) = (x as f32 - reach(x, y, W), x as f32 + 1.0 + reach(x + 1, y, E));
                    let c = y as f32;
                    let th = f.strip.1;
                    let (l0, l1) = (c - th / 2.0, c + th / 2.0);
                    let len = f.strip.0;
                    quad(
                        meshes.entry((1, t, 0)).or_insert_with(|| Mesh::with_texture(tex)),
                        [pos2(a, l0), pos2(b, l0), pos2(b, l1), pos2(a, l1)],
                        [pos2(a / len, 0.0), pos2(b / len, 0.0), pos2(b / len, 1.0), pos2(a / len, 1.0)],
                    );
                }
            }
        }
    }
    // Joint pieces, at the grid points.
    for y in y0..y1 {
        for x in x0..x1 {
            let candidates = [
                (y > 0).then(|| Edge::V { x, y: y - 1 }),
                Some(Edge::H { x, y }),
                Some(Edge::V { x, y }),
                (x > 0).then(|| Edge::H { x: x - 1, y }),
            ];
            let mut seen: Vec<u16> = Vec::new();
            for e in candidates.into_iter().flatten() {
                let Some((t, _, f)) = fence(e) else { continue };
                if seen.contains(&t) {
                    continue;
                }
                seen.push(t);
                let Some((m, piece, k)) = joint_at(x, y, t, &f) else { continue };
                let Some((tex, size)) = f.joints[piece] else { continue };
                let half = size / 2.0;
                let p = pos2(x as f32, y as f32);
                if let Some((baked, lim)) = baked_at(x, y, t, &f) {
                    let key = match baked {
                        TextureId::User(n) => n,
                        TextureId::Managed(n) => n | 1 << 63,
                    };
                    // Cut off where its arms reach, right where the strips start.
                    let side = |arm: u8| if m & arm != 0 { lim.min(half) } else { half };
                    let (a, b) = (p - vec2(side(W), side(N)), p + vec2(side(E), side(S)));
                    let uv = |q: Pos2| pos2((q.x - p.x + half) / size, (q.y - p.y + half) / size);
                    let corners = [a, pos2(b.x, a.y), b, pos2(a.x, b.y)];
                    quad(meshes.entry((3, t, key)).or_insert_with(|| Mesh::with_texture(baked)), corners, corners.map(uv));
                    continue;
                }
                let mesh = meshes.entry((2, t, piece as u64)).or_insert_with(|| Mesh::with_texture(tex));
                // Fading along the arms, just past the solid middle of the crossing, over a short
                // way, so the piece and the strip are never both half seen for long.
                let r0 = f.solid_half + 0.06 * f.size;
                let r1 = (r0 + 0.14 * f.size).min(half);
                let fade = |d: f32, arm: bool| -> f32 {
                    if !arm || d <= r0 || r1 <= r0 + 0.01 {
                        1.0
                    } else {
                        1.0 - smooth((d - r0) / (r1 - r0))
                    }
                };
                // Mesh lines at the fade's start, middle and end on both sides.
                let mut cuts: Vec<f32> = vec![-half, half, 0.0];
                for r in [r0, (r0 + r1) / 2.0, (r0 * 3.0 + r1) / 4.0, (r0 + r1 * 3.0) / 4.0, r1] {
                    if r < half {
                        cuts.extend([-r, r]);
                    }
                }
                cuts.sort_by(f32::total_cmp);
                cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
                let start = mesh.vertices.len() as u32;
                for &dy in &cuts {
                    for &dx in &cuts {
                        let fx = if dx > 0.0 { fade(dx, m & E != 0) } else { fade(-dx, m & W != 0) };
                        let fy = if dy > 0.0 { fade(dy, m & S != 0) } else { fade(-dy, m & N != 0) };
                        let a = fx.min(fy);
                        // The picture turned k quarters clockwise: undo the turn to find its pixel.
                        let (mut ix, mut iy) = (dx, dy);
                        for _ in 0..k {
                            (ix, iy) = (iy, -ix);
                        }
                        let c = (a * 255.0).round() as u8;
                        // Kept a hair inside the picture, so its edge never picks up the far side.
                        let uv = |v: f32| 0.003 + 0.994 * (v / size + 0.5);
                        mesh.vertices.push(Vertex { pos: p + vec2(dx, dy), uv: pos2(uv(ix), uv(iy)), color: Color32::from_rgba_premultiplied(c, c, c, c) });
                    }
                }
                let n = cuts.len() as u32;
                for j in 0..n - 1 {
                    for i in 0..n - 1 {
                        let a = start + j * n + i;
                        mesh.indices.extend_from_slice(&[a, a + 1, a + n + 1, a, a + n + 1, a + n]);
                    }
                }
            }
        }
    }
    meshes.into_values().filter(|m| !m.indices.is_empty()).collect()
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
fn gx_of(x: f32) -> u32 {
    x.round().max(0.0) as u32
}
fn gy_of(y: f32) -> u32 {
    y.round().max(0.0) as u32
}

/// Arms of fence (or wall) `t` at grid point (x, y).
fn fence_arms(plane: &Plane, x: u32, y: u32, t: u16) -> u8 {
    use bm_core::fence::{E, N, S, W};
    let is = |e: Edge| plane.wall(e) == t;
    let mut m = 0;
    if y > 0 && x <= plane.width && is(Edge::V { x, y: y - 1 }) {
        m |= N;
    }
    if x < plane.width && y <= plane.height && is(Edge::H { x, y }) {
        m |= E;
    }
    if y < plane.height && x <= plane.width && is(Edge::V { x, y }) {
        m |= S;
    }
    if x > 0 && y <= plane.height && is(Edge::H { x: x - 1, y }) {
        m |= W;
    }
    m
}

fn wall_shadow_image(pieces: &[(bool, u16, Rect)], discs: &[(Pos2, f32)], area: Rect) -> Option<(Rect, ColorImage)> {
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
    for &(c, radius) in discs {
        let reach = Rect::from_center_size(c, Vec2::splat(2.0 * (radius + SHADOW_REACH)));
        let ix0 = (((reach.min.x - area.min.x) / px).floor().max(0.0) as usize).min(w);
        let ix1 = (((reach.max.x - area.min.x) / px).ceil().max(0.0) as usize).min(w);
        let iy0 = (((reach.min.y - area.min.y) / px).floor().max(0.0) as usize).min(h);
        let iy1 = (((reach.max.y - area.min.y) / px).ceil().max(0.0) as usize).min(h);
        for iy in iy0..iy1 {
            let py = area.min.y + (iy as f32 + 0.5) * px;
            for ix in ix0..ix1 {
                let pxx = area.min.x + (ix as f32 + 0.5) * px;
                let d = ((pxx - c.x).hypot(py - c.y) - radius).max(0.0);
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
                    shift: Vec2::ZERO,
                    fence: None,
                    rules: [NO_RULE; MAX_RULES],
                })
            })
            .collect();
        println!("map {}x{}, {} terrains", plane.width, plane.height, looks.len());
        for detail in [Detail::Medium, Detail::High] {
            let t = std::time::Instant::now();
            let (mut verts, mut blocks) = (0usize, 0);
            for by in 0..plane.height.div_ceil(CHUNK) {
                for bx in 0..plane.width.div_ceil(CHUNK) {
                    let b = build_block(plane, looks.as_slice(), &Ground::of(plane), bx, by, detail);
                    verts += b.base.iter().chain(&b.over).map(|m| m.vertices.len()).sum::<usize>() + b.shade.vertices.len();
                    blocks += 1;
                }
            }
            println!("{detail:?}: {blocks} blocks in {:?}, {verts} vertices", t.elapsed());
            let t = std::time::Instant::now();
            for by in 0..plane.height.div_ceil(CHUNK) {
                for bx in 0..plane.width.div_ceil(CHUNK) {
                    std::hint::black_box(content_key(plane, &Ground::default(), bx, by, detail));
                }
            }
            println!("  content keys: {:?}", t.elapsed());
        }
    }
}


#[cfg(test)]
mod pattern_tests {
    use super::*;

    #[test]
    fn levels_split_at_cliffs_and_join_over_slopes() {
        // 4 x 1: heights 0 | 1 | 2 | 2, with a slope between the 1 and the 2.
        let mut p = Plane::new("t", 4, 1, 0);
        p.set_elevation(1, 0, 1);
        p.set_elevation(2, 0, 2);
        p.set_elevation(3, 0, 2);
        p.set_slope(Edge::V { x: 2, y: 0 }, true);
        assert_eq!(pattern_levels(&p), vec![0, 1, 1, 1]);
        assert_eq!(pattern_shift(0), Vec2::ZERO);
        assert_ne!(pattern_shift(1), Vec2::ZERO);
    }
}

#[cfg(test)]
mod wall_joint_tests {
    use super::*;

    /// A T: two horizontal walls meeting at x = 2, a vertical one going down from there.
    fn piece(p: &Plane, vertical: bool, x: u32) -> Rect {
        wall_pieces(p, 0, 5, 0, 3).into_iter().find(|(v, _, r)| *v == vertical && r.center().x.floor() as u32 == x).unwrap().2
    }

    #[test]
    fn a_wall_set_to_give_way_stops_at_the_others_edge() {
        let mut p = Plane::new("t", 4, 2, 0);
        p.set_wall(Edge::H { x: 1, y: 1 }, 1);
        p.set_wall(Edge::H { x: 2, y: 1 }, 2);
        p.set_wall(Edge::V { x: 2, y: 1 }, 2);
        let h = WALL_HALF;
        // By default the horizontal walls meet at the joint and the vertical one stops below them.
        assert_eq!(piece(&p, false, 1).max.x, 2.0);
        assert_eq!(piece(&p, false, 2).min.x, 2.0);
        assert_eq!(piece(&p, true, 2).min.y, 1.0 + h);
        // The left wall gives way: it stops at the joint's edge and the right wall covers it.
        p.set_gives_way(Edge::H { x: 1, y: 1 }, true);
        assert_eq!(piece(&p, false, 1).max.x, 2.0 - h);
        assert_eq!(piece(&p, false, 2).min.x, 2.0 - h);
        assert_eq!(piece(&p, true, 2).min.y, 1.0 + h);
        // Both horizontal walls give way: the vertical one runs up through the joint.
        p.set_gives_way(Edge::H { x: 2, y: 1 }, true);
        assert_eq!(piece(&p, false, 2).min.x, 2.0 + h);
        assert_eq!(piece(&p, true, 2).min.y, 1.0 - h);
        // Taking the wall away clears its setting.
        p.set_wall(Edge::H { x: 2, y: 1 }, NONE);
        assert!(!p.gives_way(Edge::H { x: 2, y: 1 }));
    }
}

#[cfg(test)]
mod fence_tests {
    use super::*;

    pub(super) fn fence_look() -> Look {
        let tex = TextureId::User(1);
        let mut joints = [None; 16];
        joints[(bm_core::fence::E | bm_core::fence::S) as usize] = Some((TextureId::User(2), 2.0));
        Look {
            tex: Some(tex), repeat: (1.0, 1.0), placeholder: Color32::WHITE, straightness: 4.0, fuzziness: 1.0, spacing: 1.0,
            wall: false, casts_no_shadow: false, black_border: false, turn: Default::default(), turn_on_vertical_walls: false,
            rank: 0, custom: false, shift: Vec2::ZERO,
            fence: Some(FenceLook { strip: (2.0, 0.6), strip_v: None, joints, solid_half: 0.2, size: 1.0, id: 0, baked_gen: 0, strip_px: (0, 0), px: 140.0, posts: [(0.0, 0.0); 4], posts_v: [(0.0, 0.0); 4] }),
            rules: [NO_RULE; MAX_RULES],
        }
    }

    #[test]
    fn fence_strips_and_turned_corner_pieces() {
        // An L of fence: two sections along the top, two down the left, meeting at (1, 1).
        let mut p = Plane::new("t", 4, 4, NONE);
        for x in 1..3 {
            p.set_wall(Edge::H { x, y: 1 }, 0);
        }
        for y in 1..3 {
            p.set_wall(Edge::V { x: 1, y }, 0);
        }
        let looks = vec![Some(fence_look())];
        let meshes = fence_meshes(&p, &looks, (0, 5, 0, 5));
        // Vertical strips, horizontal strips, the corner piece.
        assert_eq!(meshes.len(), 3);
        assert_eq!(meshes[0].indices.len(), 2 * 6);
        assert_eq!(meshes[1].indices.len(), 2 * 6);
        assert_eq!(meshes[2].texture_id, TextureId::User(2));
        // The corner piece (arms E and S) sits centred on (1, 1), 2 squares wide, unturned:
        // its top-left corner shows the picture's top-left corner, fully opaque.
        let v = &meshes[2].vertices[0];
        assert_eq!(v.pos, pos2(0.0, 0.0));
        assert!((v.uv - pos2(0.003, 0.003)).length() < 1e-4);
        assert_eq!(v.color.a(), 255);
        // Its E arm fades out into the strip shortly past the crossing, and stays solid before.
        let at = |x: f32, y: f32| meshes[2].vertices.iter().find(|v| (v.pos - pos2(x, y)).length() < 1e-4).unwrap().color.a();
        assert_eq!(at(2.0, 1.0), 0);
        assert_eq!(at(1.0 + 0.2 + 0.06 + 0.14, 1.0), 0);
        assert_eq!(at(1.0 + 0.2 + 0.06, 1.0), 255);
        // Its sides without arms stay solid to the edge.
        assert_eq!(at(0.0, 1.0), 255);
        // The ends at (3, 1) and (1, 3) have no piece of their own (only a corner is given, and an
        // end is not a turned corner): no more meshes.
    }
}

#[cfg(test)]
mod fence_wall_tests {
    use super::*;

    #[test]
    fn a_fence_stops_at_the_edge_of_a_wall_it_runs_into() {
        let mut look = super::fence_tests::fence_look();
        look.fence.as_mut().unwrap().joints[bm_core::fence::E as usize] = Some((TextureId::User(3), 2.0));
        // Terrain 0 a fence, terrain 1 an ordinary wall: wall along x 0..2 on y = 1, fence on 2..4.
        let mut p = Plane::new("t", 5, 3, NONE);
        p.set_wall(Edge::H { x: 0, y: 1 }, 1);
        p.set_wall(Edge::H { x: 1, y: 1 }, 1);
        p.set_wall(Edge::H { x: 2, y: 1 }, 0);
        p.set_wall(Edge::H { x: 3, y: 1 }, 0);
        let looks = vec![Some(look), None];
        let ms = fence_meshes(&p, &looks, (0, 6, 0, 4));
        // No end piece where it meets the wall (only at its free end, x = 4).
        let ends: Vec<&Mesh> = ms.iter().filter(|m| m.texture_id == TextureId::User(3)).collect();
        assert_eq!(ends.len(), 1);
        assert!(ends[0].vertices.iter().all(|v| v.pos.x >= 3.0 - 1e-3));
        // The strip starts right at the wall's end (the wall ends at x = 2: the fence goes on).
        let strip = ms.iter().find(|m| m.texture_id == TextureId::User(1)).unwrap();
        let min_x = strip.vertices.iter().map(|v| v.pos.x).fold(f32::MAX, f32::min);
        assert!((min_x - 2.0).abs() < 1e-3, "{min_x}");
        // Set to give way, the fence stops at the wall's edge, which now reaches past the joint.
        p.set_gives_way(Edge::H { x: 2, y: 1 }, true);
        let ms = fence_meshes(&p, &looks, (0, 6, 0, 4));
        let strip = ms.iter().find(|m| m.texture_id == TextureId::User(1)).unwrap();
        let min_x = strip.vertices.iter().map(|v| v.pos.x).fold(f32::MAX, f32::min);
        assert!((min_x - (2.0 + WALL_HALF)).abs() < 1e-3, "{min_x}");
    }
}

#[cfg(test)]
mod rule_tests {
    use super::*;

    #[test]
    fn a_rule_sets_how_two_floors_meet_and_only_those_two() {
        let floor = |t: u16, straightness: f32, fuzziness: f32| Look {
            straightness,
            fuzziness,
            fence: None,
            rank: t,
            ..super::fence_tests::fence_look()
        };
        // Tiles (straight, crisp) with a rule towards grass: ragged and softest.
        let mut tiles = floor(0, 4.0, 1.0);
        tiles.rules[0] = (1, 1.0, 2.0, 4.0);
        let (grass, mud) = (floor(1, 1.0, 3.0), floor(2, 1.0, 3.0));
        let side = |t: u16, l: Look| Side { t, rank: t, height: 0, look: Some(l) };
        let (a, b, c) = (side(0, tiles), side(1, grass), side(2, mud));
        // With grass: the rule, whichever side asks.
        assert!((border_amp(&a, &b) - amplitude(1.0)).abs() < 1e-6);
        assert!((border_amp(&b, &a) - amplitude(1.0)).abs() < 1e-6);
        assert!((border_feather(&a, &b) - feather(4.0)).abs() < 1e-6);
        assert!((border_spacing(&a, &b) - 2.0).abs() < 1e-6);
        // With mud: the usual (straight tiles keep a straight, crisp line).
        assert!((border_amp(&a, &c) - amplitude(4.0)).abs() < 1e-6);
        assert!((border_feather(&a, &c) - CRISP_FEATHER).abs() < 1e-6);
    }
}

#[cfg(test)]
mod tear_tests {
    use super::*;

    #[test]
    fn an_edge_meeting_borders_with_other_spacing_tears_without_spikes() {
        // Two floors meeting along y = 2; a height step along x = 20 whose edge is set to tear
        // twice as widely apart as the floors' border. (The spacing changes where they meet.)
        let mut p = Plane::new("t", 30, 4, 0);
        for y in 0..4 {
            for x in 0..30 {
                p.set_floor(x, y, if y < 2 { 0 } else { 1 });
                if x >= 20 {
                    p.elevation[(y * 30 + x) as usize] = 1;
                }
            }
        }
        p.cliffs.push(bm_core::map::CliffLook { x: 25, y: 1, straightness: 1.0, spacing: 2.0 });
        let floor = |t: u16| Some(Look { straightness: 1.0, fence: None, rank: t, ..super::fence_tests::fence_look() });
        let looks = vec![floor(0), floor(1)];
        let warp = Warp::new(&p, &looks, &Ground::of(&p), (14, 26, 0, 4), Detail::High);
        let mut prev = warp.at(pos2(20.0, 0.5));
        let mut moved = 0.0f32;
        for k in 1..=300 {
            let q = warp.at(pos2(20.0, 0.5 + k as f32 * 0.01));
            assert!((q - prev).length() < 0.06, "the edge jumps near y = {}", 0.5 + k as f32 * 0.01);
            moved = moved.max((q.x - 20.0).abs());
            prev = q;
        }
        assert!(moved > 0.02, "the edge should still tear");
    }
}

#[cfg(test)]
mod slope_light_tests {
    use super::*;

    #[test]
    fn no_place_is_lit_twice_where_torn_outlines_fold() {
        // Heights 3 above 2 with slopes between them, ragged floors (as in a map that showed
        // bright streaks across slopes, where torn outlines fold over each other at corners).
        let mut p = Plane::new("t", 8, 8, 0);
        for y in 0..8 {
            for x in 0..8 {
                let h = if x < 2 && y < 5 { 3 } else if x < 4 { 2 } else { 1 };
                p.elevation[(y * 8 + x) as usize] = h;
            }
        }
        for y in 1..7 {
            p.set_slope(Edge::V { x: 2, y }, true);
            p.set_slope(Edge::V { x: 4, y }, true);
        }
        p.set_slope(Edge::H { x: 1, y: 5 }, true);
        p.set_slope(Edge::H { x: 0, y: 5 }, true);
        let floor = |t: u16| Some(Look { straightness: 1.0, fuzziness: 4.0, fence: None, rank: t, ..super::fence_tests::fence_look() });
        // Two floors in a checker pattern, so there are blends as well.
        for y in 0..8 {
            for x in 0..8 {
                p.set_floor(x, y, ((x / 2 + y / 3) % 2) as u16);
            }
        }
        let looks = vec![floor(0), floor(1)];
        let ground = Ground::of(&p);
        let most = 3.0 * HEIGHT_STEP * 255.0 + 1.5;
        for detail in [Detail::Medium, Detail::High] {
            let b = build_block(&p, &looks, &ground, 0, 0, detail);
            let meshes: Vec<&Mesh> = b.base.iter().chain(&b.ext).chain(&b.over).collect();
            // Replay the drawing at many points: a picture triangle covers what was there by
            // its opacity, a light triangle adds its light.
            let n = 160;
            for j in 0..n {
                for i in 0..n {
                    let q = pos2(1.5 + 5.0 * (i as f32 + 0.37) / n as f32, 1.5 + 5.0 * (j as f32 + 0.61) / n as f32);
                    let mut lit = 0.0f32;
                    for m in &meshes {
                        for t in m.indices.chunks(3) {
                            let v = [0, 1, 2].map(|k| m.vertices[t[k] as usize]);
                            let (a, b2, c) = (v[0].pos, v[1].pos, v[2].pos);
                            let area = (b2 - a).x * (c - a).y - (b2 - a).y * (c - a).x;
                            if area.abs() < 1e-12 {
                                continue;
                            }
                            let w1 = ((q - a).x * (c - a).y - (q - a).y * (c - a).x) / area;
                            let w2 = ((b2 - a).x * (q - a).y - (b2 - a).y * (q - a).x) / area;
                            let w0 = 1.0 - w1 - w2;
                            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                                continue;
                            }
                            let at = |f: fn(&Color32) -> u8| w0 * f(&v[0].color) as f32 + w1 * f(&v[1].color) as f32 + w2 * f(&v[2].color) as f32;
                            let alpha = at(|c| c.a());
                            let red = at(|c| c.r());
                            if alpha > 0.5 {
                                lit *= 1.0 - alpha / 255.0;
                            } else {
                                lit += red;
                            }
                        }
                    }
                    assert!(lit <= most, "{detail:?}: lit {lit} (at most {most}) at {q:?}");
                }
            }
        }
    }
}
