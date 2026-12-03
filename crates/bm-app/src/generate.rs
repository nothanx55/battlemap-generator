//! The "Generate map" window: makes new maps from a scheme.

use bm_core::scheme::{Rarity, Scheme};
use eframe::egui::{self, vec2, Align2, RichText};

pub struct GenerateDialog {
    pub scheme: Scheme,
    pub name: String,
    pub seed: u64,
    /// Number of maps generated so far (for naming them).
    pub count: u32,
}

impl GenerateDialog {
    pub fn new(scheme: Scheme, name: String) -> Self {
        Self { scheme, name, seed: random_seed(), count: 0 }
    }

    /// Returns the seed to generate with, when a button is pressed. `open` is cleared on close.
    pub fn ui(&mut self, ctx: &egui::Context, frame: egui::Frame, open: &mut bool) -> Option<u64> {
        let mut go = None;
        egui::Window::new("Generate a map")
            .frame(frame)
            .collapsible(true)
            .resizable(false)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-12.0, -40.0))
            .open(open)
            .show(ctx, |ui| {
                ui.set_width(320.0);
                ui.label(RichText::new(&self.name).size(16.0).color(crate::picker::BAR_TEXT));
                let rooms = self.scheme.rooms.iter().filter(|r| r.rarity != Rarity::Foundation).count();
                let bases: Vec<String> = self
                    .scheme
                    .rooms
                    .iter()
                    .filter(|r| r.rarity == Rarity::Foundation)
                    .map(|r| format!("{} ({} × {})", r.name, r.map.planes[0].width, r.map.planes[0].height))
                    .collect();
                ui.label(format!("{rooms} rooms"));
                ui.label(format!("Foundation: {}", if bases.is_empty() { "none (cannot generate)".into() } else { bases.join(", ") }));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Seed");
                    ui.add(egui::DragValue::new(&mut self.seed).speed(1.0));
                })
                .response
                .on_hover_text("The same seed always makes the same map.");
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui.button("Generate a new map").on_hover_text("With a new random seed").clicked() {
                        self.seed = random_seed();
                        go = Some(self.seed);
                    }
                    if ui.button("Use this seed").clicked() {
                        go = Some(self.seed);
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Each room is placed on a numbered socket of the Foundation that matches one of its keys, where it does not overlap anything placed before.")
                        .small()
                        .weak(),
                );
            });
        if go.is_some() {
            self.count += 1;
        }
        go
    }
}

fn random_seed() -> u64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
    (t ^ (t >> 29)) % 1_000_000
}
