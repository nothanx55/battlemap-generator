//! "Export as PNG": draws the map piece by piece with the normal map view at a fixed number of
//! pixels per square, captures each piece and joins them into one picture, so the export looks
//! exactly like the screen.

use crossbeam_channel::{bounded, Receiver};
use eframe::egui::{self, vec2, Align2, ColorImage, RichText, Vec2};
use std::path::PathBuf;
use std::sync::Arc;

/// Choices in the export window (remembered while the program runs).
pub struct ExportOptions {
    pub open: bool,
    pub px_per_square: u32,
    pub grid: bool,
    /// Also save a Foundry VTT scene (walls) next to the picture.
    pub foundry: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self { open: false, px_per_square: 64, grid: true, foundry: true }
    }
}

/// Largest picture side the export allows.
pub const MAX_SIDE: u32 = 32_000;

pub enum ExportWindowAction {
    Start(PathBuf),
}

impl ExportOptions {
    pub fn ui(&mut self, ctx: &egui::Context, frame: egui::Frame, map_size: (u32, u32), default_name: &str) -> Option<ExportWindowAction> {
        if !self.open {
            return None;
        }
        let mut action = None;
        let mut open = true;
        egui::Window::new("Export as PNG")
            .frame(frame)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label("Saves the current level of the map as one picture, exactly as it looks on screen.");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Pixels per square");
                    ui.add(egui::DragValue::new(&mut self.px_per_square).range(8..=400).speed(1.0));
                    for v in [50, 64, 100, 140] {
                        if ui.selectable_label(self.px_per_square == v, v.to_string()).clicked() {
                            self.px_per_square = v;
                        }
                    }
                });
                ui.checkbox(&mut self.grid, "Include the grid");
                ui.checkbox(&mut self.foundry, "Also save walls for Foundry VTT (a .json file next to the picture)").on_hover_text(
                    "In Foundry: create a scene, right-click it, choose Import Data and pick the .json file. \
                     Then set the scene's background to the exported picture if it is not found.",
                );
                let (w, h) = (map_size.0 * self.px_per_square, map_size.1 * self.px_per_square);
                let too_big = w > MAX_SIDE || h > MAX_SIDE;
                ui.label(
                    RichText::new(format!("Picture size: {w} × {h} pixels"))
                        .color(if too_big { egui::Color32::from_rgb(240, 120, 100) } else { crate::picker::BAR_TEXT }),
                );
                if too_big {
                    ui.label(format!("That is too big: at most {MAX_SIDE} pixels a side. Use fewer pixels per square."));
                }
                ui.label(RichText::new("Foundry VTT and Roll20 work well with 100 or 140; 50–70 suits printing at 1 inch squares.").small().weak());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(!too_big, egui::Button::new("Export…")).clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .set_title("Export as PNG")
                            .add_filter("PNG picture", &["png"])
                            .set_file_name(format!("{default_name}.png"))
                            .save_file()
                        {
                            let path = if path.extension().is_none() { path.with_extension("png") } else { path };
                            action = Some(ExportWindowAction::Start(path));
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        self.open = false;
                    }
                });
            });
        if !open || action.is_some() {
            self.open = false;
        }
        action
    }
}

/// A running export.
pub struct ExportJob {
    pub path: PathBuf,
    /// Pixels of the picture per square.
    px: u32,
    /// Picture size in pixels.
    size: [u32; 2],
    /// Pieces left to capture: top-left pixel of each.
    tiles: Vec<[u32; 2]>,
    tile_size: [u32; 2],
    total: usize,
    image: Option<image::RgbaImage>,
    /// Frames drawn since the current piece was set up.
    settled: u32,
    shot: Option<Receiver<Arc<ColorImage>>>,
    saving: Option<Receiver<Result<(), String>>>,
    pub grid: bool,
    /// Foundry scene text, written next to the picture when it is saved.
    pub foundry: Option<String>,
    /// View, grid setting and interface state to restore afterwards.
    pub restore: (f32, Vec2, bool, bool),
}

pub enum Step {
    /// Draw the map with this zoom and pan (in points) this frame.
    Draw { zoom: f32, pan: Vec2 },
    /// The picture is being written; draw nothing special.
    Saving,
    Finished(Result<PathBuf, String>),
}

impl ExportJob {
    pub fn new(path: PathBuf, opts: &ExportOptions, map_size: (u32, u32), restore: (f32, Vec2, bool, bool)) -> Result<Self, String> {
        let px = opts.px_per_square;
        let size = [map_size.0 * px, map_size.1 * px];
        let image = image::RgbaImage::new(size[0], size[1]);
        Ok(Self {
            path,
            px,
            size,
            tiles: Vec::new(),
            tile_size: [0, 0],
            total: 0,
            image: Some(image),
            settled: 0,
            shot: None,
            saving: None,
            grid: opts.grid,
            foundry: None,
            restore,
        })
    }

    pub fn progress(&self) -> String {
        if self.saving.is_some() {
            "Exporting: writing the picture…".to_string()
        } else {
            format!("Exporting: {} of {}", (self.total - self.tiles.len()).min(self.total) + 1, self.total.max(1))
        }
    }

    /// Call once per frame, before the map is drawn. `busy` = pictures are still loading.
    pub fn step(&mut self, ctx: &egui::Context, busy: bool) -> Step {
        ctx.request_repaint();
        let ppp = ctx.pixels_per_point();
        if let Some(rx) = &self.saving {
            return match rx.try_recv() {
                Ok(r) => Step::Finished(r.map(|_| self.path.clone())),
                Err(crossbeam_channel::TryRecvError::Empty) => Step::Saving,
                Err(_) => Step::Finished(Err("The export stopped unexpectedly.".into())),
            };
        }
        if self.tile_size == [0, 0] {
            // Pieces as big as the window (in screen pixels).
            let screen = ctx.content_rect().size() * ppp;
            let tw = (screen.x.floor() as u32).max(64);
            let th = (screen.y.floor() as u32).max(64);
            self.tile_size = [tw, th];
            for y in (0..self.size[1]).step_by(th as usize) {
                for x in (0..self.size[0]).step_by(tw as usize) {
                    self.tiles.push([x, y]);
                }
            }
            self.tiles.reverse();
            self.total = self.tiles.len();
        }
        let Some(&[tx, ty]) = self.tiles.last() else {
            // All pieces captured: write the file on another thread.
            let img = self.image.take().unwrap_or_default();
            let path = self.path.clone();
            let foundry = self.foundry.take();
            let (tx, rx) = bounded(1);
            std::thread::spawn(move || {
                let mut r = img.save_with_format(&path, image::ImageFormat::Png).map_err(|e| e.to_string());
                if let (Ok(()), Some(text)) = (&r, foundry) {
                    r = std::fs::write(path.with_extension("json"), text).map_err(|e| e.to_string());
                }
                let _ = tx.send(r);
            });
            self.saving = Some(rx);
            return Step::Saving;
        };
        let zoom = self.px as f32 / ppp;
        let pan = -vec2(tx as f32, ty as f32) / ppp;

        if let Some(rx) = &self.shot {
            if let Ok(shot) = rx.try_recv() {
                self.shot = None;
                self.paste(&shot, [tx, ty]);
                self.tiles.pop();
                self.settled = 0;
            }
        } else {
            self.settled = if busy { 0 } else { self.settled + 1 };
            // A few quiet frames so every picture of this piece is loaded and drawn.
            if self.settled >= 4 {
                let (stx, srx) = bounded(1);
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let _ = stx.send(img);
                })));
                self.shot = Some(srx);
            }
        }
        Step::Draw { zoom, pan }
    }

    fn paste(&mut self, shot: &ColorImage, [tx, ty]: [u32; 2]) {
        let Some(img) = &mut self.image else { return };
        let [sw, sh] = shot.resolution();
        let pixels = shot.pixels();
        let w = (self.tile_size[0].min(sw as u32)).min(self.size[0] - tx);
        let h = (self.tile_size[1].min(sh as u32)).min(self.size[1] - ty);
        for y in 0..h {
            for x in 0..w {
                let c = pixels[y as usize * sw + x as usize];
                img.put_pixel(tx + x, ty + y, image::Rgba([c.r(), c.g(), c.b(), 255]));
            }
        }
    }
}
