// No console window behind the app on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

mod app;
mod canvas;
mod export;
mod generate;
mod keys;
mod missing;
mod render;
mod rooms;
mod safekeeping;
mod textures;
mod picker;
mod pack;
mod place;
mod reference;
mod thumbs;

thread_local! {
    /// Set while the app's frame runs inside its safety net (see `guarded`): a problem there
    /// is caught, the work is rescued and the app keeps going instead of closing.
    static GUARDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What the last caught problem was (for the message shown to the user).
pub static LAST_PROBLEM: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Runs `f`; if it panics, returns the problem instead of closing the app.
pub fn guarded<R>(f: impl FnOnce() -> R) -> Result<R, String> {
    let outer = GUARDED.with(|g| g.replace(true));
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    GUARDED.with(|g| g.set(outer));
    r.map_err(|_| LAST_PROBLEM.lock().map(|s| s.clone()).unwrap_or_default())
}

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

const CHILD_FLAG: &str = "--child";
/// Exit code a child uses when it failed before drawing anything (the supervisor tries another renderer).
const EXIT_NOT_STARTED: i32 = 3;
/// Exit code a child uses after it already showed the user an error box itself.
const EXIT_REPORTED: i32 = 4;
const STARTED_ENV: &str = "BATTLEMAP_STARTED_FILE";

fn fail(reason: &str) -> ! {
    log(reason);
    if !STARTED.load(Ordering::SeqCst) {
        std::process::exit(EXIT_NOT_STARTED);
    }
    show_error(&format!(
        "Battlemap Generator crashed.\n\n{reason}\n\nDetails are saved in:\n{}",
        log_path().display()
    ));
    std::process::exit(EXIT_REPORTED);
}

/// Called on the first drawn frame: tells the supervisor the window really appeared.
pub fn mark_started() {
    log("First frame drawn");
    if let Ok(f) = std::env::var(STARTED_ENV) {
        let _ = std::fs::write(f, "started");
    }
}

fn describe_exit(code: Option<i32>) -> String {
    match code {
        None => "it was stopped without an exit code".into(),
        Some(c) => {
            let u = c as u32;
            let what = match u {
                0xC0000005 => " (memory access violation - often a graphics driver problem)",
                0xC00000FD => " (stack overflow)",
                0xC0000409 => " (stack buffer overrun / fast fail)",
                0xC0000135 => " (a required DLL is missing)",
                0xC0000142 => " (DLL initialisation failed)",
                0xC000001D => " (illegal instruction - the processor lacks a required feature)",
                _ => "",
            };
            format!("exit code {c} / 0x{u:08X}{what}")
        }
    }
}

/// The visible program: starts the real app as a child process and watches it. If the child dies
/// before showing a window (even from a hard crash that skips all error handling), it tries again
/// with the OpenGL renderer, and finally explains what happened instead of vanishing silently.
fn supervise() {
    let Ok(exe) = std::env::current_exe() else {
        run_app(false);
        return;
    };
    let pass: Vec<String> = std::env::args().skip(1).filter(|a| a != OPENGL_FLAG).collect();
    let forced_gl = std::env::args().any(|a| a == OPENGL_FLAG);
    let attempts: Vec<bool> = if forced_gl || opengl_preferred() { vec![true] } else { vec![false, true] };
    let started_file = std::env::temp_dir().join(format!("battlemap-started-{}", std::process::id()));
    let mut failures = Vec::new();
    for gl in attempts {
        let _ = std::fs::remove_file(&started_file);
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg(CHILD_FLAG).args(&pass).env(STARTED_ENV, &started_file);
        if gl {
            cmd.arg(OPENGL_FLAG);
        }
        let status = match cmd.status() {
            Ok(s) => s,
            Err(e) => {
                log(&format!("Could not start child process: {e}"));
                run_app(gl);
                return;
            }
        };
        let started = started_file.exists();
        let _ = std::fs::remove_file(&started_file);
        let name = if gl { "OpenGL" } else { "default (DirectX/Vulkan)" };
        if status.success() {
            return;
        }
        let code = status.code();
        if started {
            log(&format!("App closed unexpectedly with {} renderer: {}", name, describe_exit(code)));
            if code != Some(EXIT_REPORTED) {
                show_error(&format!(
                    "Battlemap Generator closed unexpectedly ({}).\n\nDetails are saved in:\n{}",
                    describe_exit(code),
                    log_path().display()
                ));
            }
            return;
        }
        let msg = format!("{name} renderer failed before the window appeared: {}", describe_exit(code));
        log(&msg);
        failures.push(msg);
        if !gl {
            set_opengl_preferred(true);
        }
    }
    show_error(&format!(
        "Battlemap Generator could not start.\n\n{}\n\nDetails are saved in:\n{}",
        failures.join("\n"),
        log_path().display()
    ));
}

fn run_app(opengl: bool) {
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
        Box::new(|cc| {
            log("Window and graphics ready, loading app");
            let app = app::BattlemapApp::new(cc);
            log("App loaded");
            Ok(Box::new(app))
        }),
    );
    match result {
        Ok(()) => log("Closed normally"),
        Err(e) => fail(&format!("Error: {e}")),
    }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        if GUARDED.with(|g| g.get()) {
            // Caught by `guarded`: note it and let the app rescue the work and carry on.
            let text = format!("{info}");
            log(&format!("Caught problem: {text}\n{}", std::backtrace::Backtrace::force_capture()));
            if let Ok(mut s) = LAST_PROBLEM.lock() {
                *s = text;
            }
            return;
        }
        fail(&format!("Crash: {info}"))
    }));
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == CHILD_FLAG) {
        run_app(args.iter().any(|a| a == OPENGL_FLAG));
    } else {
        supervise();
    }
}
