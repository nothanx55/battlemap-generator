//! Thumbnail textures on the graphics card, with a memory budget.
//! Thumbnails scrolled out of view are dropped when over budget and reloaded
//! from the disk cache when needed again.

use bm_core::assets::Asset;
use bm_core::library::{asset_path, LibraryRoot};
use bm_core::thumbs::{ThumbRequest, ThumbService};
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::sync::atomic::Ordering;

enum Entry {
    Pending,
    Ready { tex: TextureHandle, last_used: u64 },
    Failed,
}

pub struct Thumbs {
    service: ThumbService,
    entries: HashMap<u32, Entry>,
    frame: u64,
    /// Maximum number of thumbnail textures kept on the graphics card.
    pub budget: usize,
    pending: usize,
}

impl Thumbs {
    pub fn new(service: ThumbService, budget: usize) -> Self {
        Self { service, entries: HashMap::new(), frame: 0, budget, pending: 0 }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.pending = 0;
    }

    pub fn loaded(&self) -> usize {
        self.entries.values().filter(|e| matches!(e, Entry::Ready { .. })).count()
    }

    pub fn pending(&self) -> usize {
        self.pending
    }

    /// Call once per frame before drawing: takes finished thumbnails and enforces the budget.
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        self.service.frame.store(self.frame, Ordering::Relaxed);
        // Upload a limited number per frame so scrolling stays smooth.
        for _ in 0..48 {
            let Ok(r) = self.service.results.try_recv() else { break };
            self.pending = self.pending.saturating_sub(1);
            if r.skipped {
                self.entries.remove(&r.id);
                continue;
            }
            let entry = match r.image {
                Some(img) => {
                    let size = [img.width() as usize, img.height() as usize];
                    let color = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                    let tex = ctx.load_texture(format!("thumb{}", r.id), color, TextureOptions::LINEAR);
                    Entry::Ready { tex, last_used: self.frame }
                }
                None => Entry::Failed,
            };
            self.entries.insert(r.id, entry);
        }
        if self.pending > 0 {
            ctx.request_repaint();
        }
        self.evict();
    }

    fn evict(&mut self) {
        let ready = self.loaded();
        if ready <= self.budget {
            return;
        }
        let mut ages: Vec<(u64, u32)> = self
            .entries
            .iter()
            .filter_map(|(id, e)| match e {
                Entry::Ready { last_used, .. } => Some((*last_used, *id)),
                _ => None,
            })
            .collect();
        ages.sort_unstable();
        for (last_used, id) in ages.into_iter().take(ready - self.budget) {
            if last_used + 2 < self.frame {
                self.entries.remove(&id);
            }
        }
    }

    /// Returns the thumbnail if ready, requesting it in the background otherwise.
    /// `None` inside `Some` means the image could not be read.
    pub fn get(&mut self, id: u32, asset: &Asset, roots: &[LibraryRoot]) -> Option<Option<egui::TextureId>> {
        match self.entries.get_mut(&id) {
            Some(Entry::Ready { tex, last_used }) => {
                *last_used = self.frame;
                Some(Some(tex.id()))
            }
            Some(Entry::Failed) => Some(None),
            Some(Entry::Pending) => None,
            None => {
                let req = ThumbRequest {
                    id,
                    path: asset_path(roots, asset),
                    file_size: asset.file_size,
                    modified: asset.modified,
                    frame: self.frame,
                };
                if self.service.requests.send(req).is_ok() {
                    self.entries.insert(id, Entry::Pending);
                    self.pending += 1;
                }
                None
            }
        }
    }
}
