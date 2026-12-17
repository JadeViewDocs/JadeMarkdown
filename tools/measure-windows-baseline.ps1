# Match the Windows reader's release settings to measure fixed Rust and host overhead.
param([Parameter(Mandatory)][string]$Reader)
$ErrorActionPreference = 'Stop'
$readerPath = (Resolve-Path -LiteralPath $Reader).Path
$surface = Join-Path (Split-Path -Parent $PSScriptRoot) 'src/bin/reader/surface.rs'
$root = Join-Path ([IO.Path]::GetTempPath()) ('jade-size-baseline-' + [Guid]::NewGuid().ToString('N'))
$bin = Join-Path $root 'src/bin'
New-Item -ItemType Directory $bin | Out-Null
Copy-Item -LiteralPath $surface -Destination (Join-Path $root 'src/surface.rs')
@"
[package]
name = "jade-size-baseline"
version = "0.0.0"
edition = "2021"
publish = false
[dependencies]
winit = { version = "=0.30.13", default-features = false, features = ["rwh_06"] }
windows-sys = { version = "0.61", features = ["Win32_Foundation", "Win32_Graphics_Gdi"] }
pulldown-cmark = { version = "=0.13.6", default-features = false, features = ["html"] }
[profile.release]
opt-level = "z"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = "symbols"
"@ | Set-Content (Join-Path $root 'Cargo.toml') -Encoding ascii
@"
#![windows_subsystem = "windows"]
fn main() {}
"@ | Set-Content (Join-Path $bin 'empty-rust.rs') -Encoding ascii
@"
#![windows_subsystem = "windows"]
#[path = "../surface.rs"]
mod surface;
use std::sync::Arc;
use winit::{
    application::ApplicationHandler, event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop},
    window::{Window, WindowId},
};
struct Shell;
impl ApplicationHandler for Shell {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        let window = Arc::new(el.create_window(Window::default_attributes().with_visible(false)).unwrap());
        let mut surface = surface::Surface::new(window).unwrap();
        surface.resize(100.try_into().unwrap(), 100.try_into().unwrap()).unwrap();
        surface.pixels_mut().unwrap().fill(0x22);
        surface.present().unwrap();
        el.exit();
    }
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
}
fn main() { EventLoop::new().unwrap().run_app(&mut Shell).unwrap(); }
"@ | Set-Content (Join-Path $bin 'empty-win32-host.rs') -Encoding ascii
@"
#![windows_subsystem = "windows"]
use pulldown_cmark::{Options, Parser};
fn main() {
    let text = std::env::args().nth(1).unwrap_or_default();
    let options = Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_FOOTNOTES;
    std::hint::black_box(Parser::new_ext(&text, options).count());
}
"@ | Set-Content (Join-Path $bin 'parser-only.rs') -Encoding ascii
$target = if ($env:CARGO_TARGET_DIR) { [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR) } else { Join-Path $root 'target' }
$results = @()
foreach ($name in 'empty-rust','empty-win32-host','parser-only') {
    & cargo.exe build --manifest-path (Join-Path $root 'Cargo.toml') --target-dir $target --release --offline --bin $name
    if ($LASTEXITCODE) { throw "Could not build the $name baseline" }
    $bytes = (Get-Item -LiteralPath (Join-Path $target "release/$name.exe")).Length
    $results += [pscustomobject]@{ Name = $name; Bytes = $bytes; KiB = [Math]::Round($bytes / 1KB,2) }
}
$readerBytes = (Get-Item -LiteralPath $readerPath).Length
$results += [pscustomobject]@{ Name='complete-reader'; Bytes=$readerBytes; KiB=[Math]::Round($readerBytes / 1KB,2) }
$results
