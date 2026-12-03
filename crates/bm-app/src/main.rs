// No console window behind the app on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;

mod app;
mod canvas;
mod textures;
mod browser;
mod thumbs;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Battlemap Generator")
            .with_inner_size([1400.0, 900.0])
            .with_min_inner_size([800.0, 500.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Battlemap Generator",
        options,
        Box::new(|cc| Ok(Box::new(app::BattlemapApp::new(cc)))),
    )
}
