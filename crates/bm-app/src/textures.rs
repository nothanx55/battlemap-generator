//! Full-size textures for the map view, loaded on worker threads.
//!
//! Live quality: images larger than `max_side` are scaled down for the screen only
//! (exports always use the original files). Least-recently-used textures are unloaded
//! when the memory budget is exceeded.

use crossbeam_channel::{unbounded, Receiver, Sender};
use eframe::egui::{self, ColorImage, TextureFilter, TextureHandle, TextureId, TextureOptions, TextureWrapMode};
use std::collections::HashMap;
use std::path::PathBuf;

pub struct LoadedTexture {
    pub tex: TextureHandle,
    /// Extra copies for terrains (see `TextureCache::levels`): (pixels of this copy per pixel of
    /// the original, texture), sharpest first.
    levels: Vec<(f32, TextureHandle)>,
    /// Icons: a small black silhouette for the shadow, made only from the solid parts of the
    /// picture, so see-through parts (smoke, soft decal edges, light pools) cast no dark halo.
    pub shadow: Option<TextureHandle>,
    /// Size of the original file in pixels (before any scaling for the screen).
    pub original: [u32; 2],
    bytes: usize,
    last_used: u64,
}

/// Which parts of an icon's picture are actually drawn (not see-through), kept small and kept
/// even when the picture itself is unloaded: for picking icons by their drawn parts and for
/// measuring them.
pub struct AlphaMask {
    w: u32,
    h: u32,
    alpha: Vec<u8>,
    /// The drawn part's bounds as shares of the picture: left, top, right, bottom.
    pub bounds: [f32; 4],
}

/// How solid a pixel must be to count as drawn (faint haze and soft fringes do not).
const SOLID: u8 = 48;

impl AlphaMask {
    fn of(img: &image::RgbaImage) -> Self {
        let (w, h) = img.dimensions();
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for (x, y, p) in img.enumerate_pixels() {
            if p[3] >= SOLID {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
        let bounds = if x1 > x0 && y1 > y0 {
            [x0 as f32 / w as f32, y0 as f32 / h as f32, x1 as f32 / w as f32, y1 as f32 / h as f32]
        } else {
            [0.0, 0.0, 1.0, 1.0]
        };
        let k = (w.max(h) as f32 / 256.0).max(1.0);
        let (sw, sh) = (((w as f32 / k).round() as u32).max(1), ((h as f32 / k).round() as u32).max(1));
        // Each small pixel keeps the most solid of the pixels it covers, so thin parts (a rope,
        // a table leg) can still be picked.
        let mut alpha = vec![0u8; (sw * sh) as usize];
        for (x, y, p) in img.enumerate_pixels() {
            let (sx, sy) = (((x as f32 / k) as u32).min(sw - 1), ((y as f32 / k) as u32).min(sh - 1));
            let a = &mut alpha[(sy * sw + sx) as usize];
            *a = (*a).max(p[3]);
        }
        AlphaMask { w: sw, h: sh, alpha, bounds }
    }

    /// Is the picture drawn at (u, v) (shares of its width and height)?
    pub fn solid(&self, u: f32, v: f32) -> bool {
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return false;
        }
        let x = ((u * self.w as f32) as u32).min(self.w - 1);
        let y = ((v * self.h as f32) as u32).min(self.h - 1);
        self.alpha[(y * self.w + x) as usize] >= SOLID
    }
}

enum Slot {
    Loading,
    Ready(LoadedTexture),
    Failed,
}

/// Makes a picture on a worker thread (in place of opening a file).
pub type Maker = Box<dyn FnOnce() -> Option<image::RgbaImage> + Send>;

struct Job {
    id: u32,
    path: PathBuf,
    make: Option<Maker>,
    max_side: u32,
    levels: bool,
    shadow: bool,
}

/// The image as shown normally, extra copies (ratio to the original, image), original size,
/// shadow silhouette.
type Loaded = (image::RgbaImage, Vec<(f32, image::RgbaImage)>, [u32; 2], Option<image::RgbaImage>, Option<AlphaMask>);

struct Done {
    id: u32,
    result: Option<Loaded>,
}

/// A small black silhouette of the solid parts of `img`, softened: faint pixels count for
/// nothing and only nearly opaque ones cast a full shadow.
fn shadow_mask(img: &image::RgbaImage) -> image::RgbaImage {
    let (w, h) = img.dimensions();
    let k = (w.max(h) as f32 / 128.0).max(1.0);
    let (sw, sh) = (((w as f32 / k).round() as u32).max(1), ((h as f32 / k).round() as u32).max(1));
    let small = image::imageops::resize(img, sw, sh, image::imageops::FilterType::Triangle);
    let mut m = image::RgbaImage::new(sw, sh);
    for (x, y, p) in small.enumerate_pixels() {
        let a = p[3] as f32 / 255.0;
        let t = ((a - 0.55) / 0.4).clamp(0.0, 1.0);
        m.put_pixel(x, y, image::Rgba([0, 0, 0, (t * t * (3.0 - 2.0 * t) * 255.0).round() as u8]));
    }
    image::imageops::blur(&m, 1.0)
}

impl LoadedTexture {
    /// The copy to use when one pixel of the original covers `screen_px` screen pixels: the
    /// smallest copy that still has at least one pixel per screen pixel (or the sharpest one).
    pub fn for_scale(&self, screen_px: f32) -> TextureId {
        let mut best = self.levels.first().map_or(self.tex.id(), |l| l.1.id());
        for (ratio, t) in &self.levels {
            if *ratio >= screen_px * 0.9 {
                best = t.id();
            }
        }
        best
    }
}

pub struct TextureCache {
    jobs: Sender<Job>,
    done: Receiver<Done>,
    slots: HashMap<u32, Slot>,
    masks: HashMap<u32, std::sync::Arc<AlphaMask>>,
    frame: u64,
    used_bytes: usize,
    /// Graphics memory budget for map textures, in bytes.
    pub budget_bytes: usize,
    /// Largest side, in pixels, of textures shown live.
    pub max_side: u32,
    /// Repeat the texture beyond its edges (terrains) instead of clamping (icons).
    pub repeat: bool,
    /// Also make a sharper, carefully enlarged copy for close zoom and smaller copies for far zoom
    /// (terrains), so floors look crisp close up and calm (not grainy) from afar.
    pub levels: bool,
    /// Also make a shadow silhouette (icons).
    pub shadow: bool,
    name: &'static str,
}

const OPTIONS: TextureOptions = TextureOptions {
    magnification: TextureFilter::Linear,
    minification: TextureFilter::Linear,
    wrap_mode: TextureWrapMode::ClampToEdge,
    mipmap_mode: Some(TextureFilter::Linear),
};

impl TextureCache {
    pub fn new(name: &'static str, workers: usize, budget_bytes: usize, max_side: u32) -> Self {
        let (jtx, jrx) = unbounded::<Job>();
        let (dtx, drx) = unbounded();
        for _ in 0..workers.max(1) {
            let jrx = jrx.clone();
            let dtx = dtx.clone();
            std::thread::spawn(move || {
                for job in jrx {
                    let made = job.make.map(|m| m().map(image::DynamicImage::ImageRgba8));
                    let opened = match made {
                        Some(img) => img,
                        None => image::open(&job.path).ok(),
                    };
                    let result = opened.map(|img| {
                        let original = [img.width(), img.height()];
                        let img = if img.width().max(img.height()) > job.max_side {
                            img.resize(job.max_side, job.max_side, image::imageops::FilterType::Triangle)
                        } else {
                            img
                        };
                        let img = img.into_rgba8();
                        let mut extra = Vec::new();
                        if job.levels {
                            let (w, h) = img.dimensions();
                            let ratio = w as f32 / original[0].max(1) as f32;
                            if w.max(h) <= 1024 && job.max_side >= 2048 {
                                let up = image::imageops::resize(&img, w * 2, h * 2, image::imageops::FilterType::Lanczos3);
                                extra.push((ratio * 2.0, up));
                            }
                            let mut k = 2;
                            while w / k >= 32 && h / k >= 32 && k <= 8 {
                                let down = image::imageops::resize(&img, w / k, h / k, image::imageops::FilterType::Triangle);
                                extra.push((ratio / k as f32, down));
                                k *= 2;
                            }
                        }
                        let shadow = job.shadow.then(|| shadow_mask(&img));
                        let mask = job.shadow.then(|| AlphaMask::of(&img));
                        (img, extra, original, shadow, mask)
                    });
                    if dtx.send(Done { id: job.id, result }).is_err() {
                        return;
                    }
                }
            });
        }
        Self { jobs: jtx, done: drx, slots: HashMap::new(), masks: HashMap::new(), frame: 0, used_bytes: 0, budget_bytes, max_side, repeat: false, levels: false, shadow: false, name }
    }

    pub fn clear(&mut self) {
        self.slots.clear();
        self.masks.clear();
        self.used_bytes = 0;
    }

    pub fn used_bytes(&self) -> usize {
        self.used_bytes
    }

    pub fn loading(&self) -> bool {
        self.slots.values().any(|s| matches!(s, Slot::Loading))
    }

    /// Call once per frame: uploads finished images (a few per frame) and enforces the budget.
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        let mut uploaded = 0usize;
        while uploaded < 64 * 1024 * 1024 {
            let Ok(d) = self.done.try_recv() else { break };
            let slot = match d.result {
                Some((img, extra, original, shadow, mask)) => {
                    if let Some(m) = mask {
                        self.masks.insert(d.id, std::sync::Arc::new(m));
                    }
                    let options = TextureOptions {
                        wrap_mode: if self.repeat { TextureWrapMode::Repeat } else { TextureWrapMode::ClampToEdge },
                        ..OPTIONS
                    };
                    let mut bytes = 0;
                    let mut upload = |img: &image::RgbaImage, name: String| {
                        let size = [img.width() as usize, img.height() as usize];
                        bytes += size[0] * size[1] * 4 * 4 / 3; // including mipmaps
                        ctx.load_texture(name, ColorImage::from_rgba_unmultiplied(size, img.as_raw()), options)
                    };
                    let ratio = img.width() as f32 / original[0].max(1) as f32;
                    let tex = upload(&img, format!("{}{}", self.name, d.id));
                    let mut levels: Vec<(f32, TextureHandle)> =
                        extra.iter().enumerate().map(|(k, (r, im))| (*r, upload(im, format!("{}{}-{k}", self.name, d.id)))).collect();
                    levels.push((ratio, tex.clone()));
                    levels.sort_by(|a, b| b.0.total_cmp(&a.0));
                    let shadow = shadow.map(|m| upload(&m, format!("{}{}-shadow", self.name, d.id)));
                    uploaded += bytes;
                    self.used_bytes += bytes;
                    Slot::Ready(LoadedTexture { tex, levels, shadow, original, bytes, last_used: self.frame })
                }
                None => Slot::Failed,
            };
            self.slots.insert(d.id, slot);
        }
        if self.loading() {
            ctx.request_repaint();
        }
        if self.used_bytes > self.budget_bytes {
            let mut ages: Vec<(u64, u32)> = self
                .slots
                .iter()
                .filter_map(|(id, s)| match s {
                    Slot::Ready(t) if t.last_used + 1 < self.frame => Some((t.last_used, *id)),
                    _ => None,
                })
                .collect();
            ages.sort_unstable();
            for (_, id) in ages {
                if self.used_bytes <= self.budget_bytes {
                    break;
                }
                if let Some(Slot::Ready(t)) = self.slots.remove(&id) {
                    self.used_bytes -= t.bytes;
                }
            }
        }
    }

    /// The texture if loaded; starts loading it otherwise.
    pub fn get(&mut self, id: u32, path: impl FnOnce() -> PathBuf) -> Option<&LoadedTexture> {
        let frame = self.frame;
        if !self.slots.contains_key(&id) {
            let job = Job { id, path: path(), make: None, max_side: self.max_side, levels: self.levels, shadow: self.shadow };
            if self.jobs.send(job).is_ok() {
                self.slots.insert(id, Slot::Loading);
            }
            return None;
        }
        match self.slots.get_mut(&id) {
            Some(Slot::Ready(t)) => {
                t.last_used = frame;
                Some(t)
            }
            _ => None,
        }
    }

    /// Like `get`, for a picture made by `make` (no extra copies for zoom levels).
    pub fn get_made(&mut self, id: u32, make: impl FnOnce() -> Maker) -> Option<&LoadedTexture> {
        let frame = self.frame;
        if !self.slots.contains_key(&id) {
            let job = Job { id, path: PathBuf::new(), make: Some(make()), max_side: self.max_side, levels: false, shadow: false };
            if self.jobs.send(job).is_ok() {
                self.slots.insert(id, Slot::Loading);
            }
            return None;
        }
        match self.slots.get_mut(&id) {
            Some(Slot::Ready(t)) => {
                t.last_used = frame;
                Some(t)
            }
            _ => None,
        }
    }

    /// Is it loaded? Marks it used, like `get`, without loading it.
    pub fn touch(&mut self, id: u32) -> bool {
        let frame = self.frame;
        match self.slots.get_mut(&id) {
            Some(Slot::Ready(t)) => {
                t.last_used = frame;
                true
            }
            _ => false,
        }
    }

    /// Original pixel size, if known.
    pub fn original_size(&self, id: u32) -> Option<[u32; 2]> {
        match self.slots.get(&id) {
            Some(Slot::Ready(t)) => Some(t.original),
            _ => None,
        }
    }

    /// The drawn parts of an icon's picture, once it has been loaded.
    pub fn mask(&self, id: u32) -> Option<&AlphaMask> {
        self.masks.get(&id).map(|m| &**m)
    }

    pub fn failed(&self, id: u32) -> bool {
        matches!(self.slots.get(&id), Some(Slot::Failed))
    }
}
