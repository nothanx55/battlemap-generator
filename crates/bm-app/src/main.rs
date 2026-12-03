// No console window behind the app on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

mod app;
mod canvas;
mod textures;
mod browser;
mod thumbs;

/// Set once the first frame has been drawn. A crash before that is treated as a graphics
/// problem and the app restarts itself with the OpenGL renderer.
pub static STARTED: AtomicBool = AtomicBool::new(false);
static OPENGL: AtomicBool = AtomicBool::new(false);

const OPENGL_FLAG: &str = "--opengl";

fn config_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "BattlemapGenerator").map(|d| d.config_dir().to_path_buf())
}

pub fn log_path() -> PathBuf {
    config_dir()
        .map(|d| d.join("battlemap.log"))
        .unwrap_or_else(|| std::env::temp_dir().join("battlemap.log"))
}

/// Appends a line to the log file, so problems on the user's PC can be diagnosed.
pub fn log(msg: &str) {
    let path = log_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{secs}] {msg}");
    }
}

/// Remembers that the default renderer failed, so later launches go straight to OpenGL.
fn opengl_marker() -> Option<PathBuf> {
    config_dir().map(|d| d.join("use-opengl"))
}

pub fn opengl_preferred() -> bool {
    opengl_marker().is_some_and(|m| m.exists())
}

pub fn opengl_active() -> bool {
    OPENGL.load(Ordering::SeqCst)
}

pub fn set_opengl_preferred(on: bool) {
    let Some(m) = opengl_marker() else { return };
    if on {
        if let Some(dir) = m.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&m, "Chosen in View menu.\n");
    } else {
        let _ = std::fs::remove_file(&m);
    }
}

fn show_error(text: &str) {
    let _ = rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Battlemap Generator")
        .set_description(text)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

/// Starts this program again with the OpenGL renderer. Returns true if that worked.
fn relaunch_with_opengl() -> bool {
    if let Some(m) = opengl_marker() {
        if let Some(dir) = m.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&m, "The default renderer failed on this PC.\n");
    }
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    args.push(OPENGL_FLAG.into());
    log("Restarting with OpenGL renderer");
    std::process::Command::new(exe).args(args).spawn().is_ok()
}

fn fail(reason: &str) -> ! {
    log(reason);
    if !OPENGL.load(Ordering::SeqCst) && !STARTED.load(Ordering::SeqCst) && relaunch_with_opengl() {
        std::process::exit(0);
    }
    show_error(&format!(
        "Battlemap Generator could not start.\n\n{reason}\n\nDetails are saved in:\n{}",
        log_path().display()
    ));
    std::process::exit(1);
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        let started = STARTED.load(Ordering::SeqCst);
        let msg = format!("Crash: {info}");
        if started {
            log(&msg);
            show_error(&format!(
                "Battlemap Generator crashed.\n\n{info}\n\nDetails are saved in:\n{}",
                log_path().display()
            ));
            std::process::exit(1);
        }
        fail(&msg);
    }));

    let args: Vec<String> = std::env::args().collect();
    let opengl = args.iter().any(|a| a == OPENGL_FLAG) || opengl_preferred();
    OPENGL.store(opengl, Ordering::SeqCst);
    log(&format!(
        "Starting version {} with {} renderer",
        env!("CARGO_PKG_VERSION"),
        if opengl { "OpenGL" } else { "default (DirectX/Vulkan)" }
    ));

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Battlemap Generator")
            .with_inner_size([1400.0, 900.0])
            .with_min_inner_size([800.0, 500.0]),
        renderer: if opengl { eframe::Renderer::Glow } else { eframe::Renderer::Wgpu },
        ..Default::default()
    };
    let result = eframe::run_native(
        "Battlemap Generator",
        options,
        Box::new(|cc| Ok(Box::new(app::BattlemapApp::new(cc)))),
    );
    match result {
        Ok(()) => log("Closed normally"),
        Err(e) => fail(&format!("Error: {e}")),
    }
}
