#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
#[path = "app/mod.rs"]
mod reader;

#[cfg(target_os = "windows")]
fn main() {
    if let Err(err) = reader::run() {
        eprintln!("{err}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!("The reference reader window is currently Windows-only.");
}
