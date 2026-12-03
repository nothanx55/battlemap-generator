//! Thumbnail cache: small previews made on worker threads and kept on disk,
//! so the library opens quickly after the first run.

use crossbeam_channel::{unbounded, Receiver, Sender};
use image::RgbaImage;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub const THUMB_SIZE: u32 = 96;
/// Bump when the thumbnail format changes, to ignore old cache files.
const CACHE_VERSION: u32 = 1;

pub struct ThumbRequest {
    pub id: u32,
    pub path: PathBuf,
    pub file_size: u64,
    pub modified: u64,
    /// UI frame number when this was requested; stale requests are skipped.
    pub frame: u64,
}

pub struct ThumbResult {
    pub id: u32,
    pub image: Option<RgbaImage>,
    /// True if the request was dropped because it was no longer on screen.
    pub skipped: bool,
}

/// Background thumbnail service. Send requests, poll results.
pub struct ThumbService {
    pub requests: Sender<ThumbRequest>,
    pub results: Receiver<ThumbResult>,
    /// The UI's current frame number. Requests older than `STALE_FRAMES` are skipped.
    pub frame: Arc<AtomicU64>,
}

const STALE_FRAMES: u64 = 30;

impl ThumbService {
    pub fn start(cache_dir: PathBuf, workers: usize) -> Self {
        let (req_tx, req_rx) = unbounded::<ThumbRequest>();
        let (res_tx, res_rx) = unbounded();
        let _ = std::fs::create_dir_all(&cache_dir);
        let frame = Arc::new(AtomicU64::new(0));
        for _ in 0..workers.max(1) {
            let rx = req_rx.clone();
            let tx = res_tx.clone();
            let dir = cache_dir.clone();
            let frame = frame.clone();
            std::thread::spawn(move || {
                for req in rx {
                    let stale = frame.load(Ordering::Relaxed).saturating_sub(req.frame) > STALE_FRAMES;
                    let result = if stale {
                        ThumbResult { id: req.id, image: None, skipped: true }
                    } else {
                        ThumbResult { id: req.id, image: thumbnail(&dir, &req), skipped: false }
                    };
                    if tx.send(result).is_err() {
                        return;
                    }
                }
            });
        }
        Self { requests: req_tx, results: res_rx, frame }
    }
}

fn cache_file(dir: &Path, req: &ThumbRequest) -> PathBuf {
    let mut h = blake3::Hasher::new();
    h.update(req.path.to_string_lossy().as_bytes());
    h.update(&req.file_size.to_le_bytes());
    h.update(&req.modified.to_le_bytes());
    h.update(&CACHE_VERSION.to_le_bytes());
    let hex = h.finalize().to_hex();
    dir.join(&hex[..2]).join(format!("{}.png", &hex[2..32]))
}

fn thumbnail(dir: &Path, req: &ThumbRequest) -> Option<RgbaImage> {
    let file = cache_file(dir, req);
    if let Ok(img) = image::open(&file) {
        return Some(img.into_rgba8());
    }
    let img = image::open(&req.path).ok()?;
    let t = img.thumbnail(THUMB_SIZE, THUMB_SIZE).into_rgba8();
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = t.save(&file);
    Some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_and_caches_thumbnail() {
        let base = std::env::temp_dir().join(format!("bm-thumb-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let src = base.join("big.png");
        RgbaImage::from_pixel(512, 256, image::Rgba([200, 10, 10, 255])).save(&src).unwrap();
        let svc = ThumbService::start(base.join("cache"), 2);
        let req = || ThumbRequest { id: 7, path: src.clone(), file_size: 1, modified: 2, frame: 0 };
        svc.requests.send(req()).unwrap();
        let r = svc.results.recv().unwrap();
        let img = r.image.unwrap();
        assert_eq!((img.width(), img.height()), (THUMB_SIZE, THUMB_SIZE / 2));
        assert!(cache_file(&base.join("cache"), &req()).exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
