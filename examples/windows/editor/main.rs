#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod files;
#[cfg(windows)]
mod source_control;
#[cfg(windows)]
#[path = "../../reader/app/surface.rs"]
mod surface;
#[cfg(windows)]
mod view;
#[cfg(windows)]
use app::{Mode, Wake};

#[cfg(windows)]
fn main() {
    if let Err(error) = app::run() {
        app::fatal(&error.to_string());
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("This authoring demo requires Windows.");
}
