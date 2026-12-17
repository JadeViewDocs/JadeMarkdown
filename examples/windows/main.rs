#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
#[path = "../reader/app/mod.rs"]
mod reader;

#[cfg(target_os = "windows")]
include!("../reader/run.rs");

#[cfg(not(target_os = "windows"))]
fn main() {
    eprintln!("This reader example requires Windows.");
}
