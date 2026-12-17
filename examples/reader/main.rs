#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
#[path = "app/mod.rs"]
mod reader;

#[cfg(target_os = "linux")]
#[path = "linux/mod.rs"]
mod reader;

#[cfg(any(target_os = "windows", target_os = "linux"))]
include!("run.rs");

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn main() {
    eprintln!("The reference reader window is available on Windows and Linux.");
}
