#[cfg(target_os = "linux")]
#[path = "../reader/linux/mod.rs"]
mod reader;

#[cfg(target_os = "linux")]
include!("../reader/run.rs");

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("This reader example requires Linux.");
}
