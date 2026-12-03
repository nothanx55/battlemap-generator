//! Full-size textures for the map view, loaded on worker threads.
//!
//! Live quality: images larger than `max_side` are scaled down for the screen only
//! (exports always use the original files). Least-recently-used textures are unloaded
//! when the memory budget is exceeded.

use crossbeam_channel::{unbounded, Receiver, Sender};
use eframe::egui::{self, ColorImage, TextureFilter, TextureHandle, TextureOptions, TextureWrapMode};
use std::collections::HashMap;
use std::path::PathBuf;

pub struct LoadedTexture {
    pub tex: TextureHandle,
    /// Size of the original file in pixels (before any scaling for the screen).
    pub original: [u32; 2],
    bytes: usize,
    last_used: u64,
}

enum Slot {
    Loading,
    Ready(LoadedTexture),
    Failed,
}

struct Job {
    id: u32,
    path: PathBuf,
    max_side: u32,
}

struct Done {
    id: u32,
    result: Option<(image::RgbaImage, [u32; 2])>,
}

pub struct TextureCache {
    jobs: Sender<Job>,
    done: Receiver<Done>,
    slots: HashMap<u32, Slot>,
    frame: u64,
    used_bytes: usize,
    /// Graphics memory budget for map textures, in bytes.
    pub budget_bytes: usize,
    /// Largest side, in pixels, of textures shown live.
    pub max_side: u32,
    /// Repeat the texture beyond its edges (terrains) instead of clamping (icons).
    pub repeat: bool,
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
                    let result = image::open(&job.path).ok().map(|img| {
                        let original = [img.width(), img.height()];
                        let img = if img.width().max(img.height()) > job.max_side {
                            img.resize(job.max_side, job.max_side, image::imageops::FilterType::Triangle)
                        } else {
                            img
                        };
                        (img.into_rgba8(), original)
                    });
                    if dtx.send(Done { id: job.id, result }).is_err() {
                        return;
                    }
                }
            });
        }
        Self { jobs: jtx, done: drx, slots: HashMap::new(), frame: 0, used_bytes: 0, budget_bytes, max_side, repeat: false, name }
    }

    pub fn clear(&mut self) {
        self.slots.clear();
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
                Some((img, original)) => {
                    let size = [img.width() as usize, img.height() as usize];
                    let bytes = size[0] * size[1] * 4 * 4 / 3; // including mipmaps
                    uploaded += bytes;
                    self.used_bytes += bytes;
                    let color = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                    let options = TextureOptions {
                        wrap_mode: if self.repeat { TextureWrapMode::Repeat } else { TextureWrapMode::ClampToEdge },
                        ..OPTIONS
                    };
                    let tex = ctx.load_texture(format!("{}{}", self.name, d.id), color, options);
                    Slot::Ready(LoadedTexture { tex, original, bytes, last_used: self.frame })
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
            let job = Job { id, path: path(), max_side: self.max_side };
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

    /// Original pixel size, if known.
    pub fn original_size(&self, id: u32) -> Option<[u32; 2]> {
        match self.slots.get(&id) {
            Some(Slot::Ready(t)) => Some(t.original),
            _ => None,
        }
    }

    pub fn failed(&self, id: u32) -> bool {
        matches!(self.slots.get(&id), Some(Slot::Failed))
    }
}
