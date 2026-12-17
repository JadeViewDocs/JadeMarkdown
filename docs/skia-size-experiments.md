# Skia size experiments

This page is a measurement log, not the current release recipe. See
[Windows x64 release builds](skia-build.md) for the supported build entry point.

## Historical Windows CPU Skia builds

The default Cargo build uses rust-skia's published Windows CPU/Paragraph archive, which includes PDF object files. The lean release artifact uses `--no-default-features` and a local cache rebuilt without PDF. The reader does not need ImGui, OpenGL, other GPU backends, SVG rendering, or animation.

For the tested x64 MSVC build:

1. Build normally first to get the pinned `skia-bindings` 0.159.0 Windows archive.
2. Get headers from [Skia m159.1](https://github.com/rust-skia/skia/tree/be6e1e7c0e0aa59be3cc8fd280ea479ce2c3f000) and use the `bindings.cpp` shipped by rust-skia 0.159.0.
3. Run `tools/build-pdf-free-binding.ps1` with that header directory, source file and the x64 `vcvars64.bat`. It recompiles just the C++ glue without `SK_SUPPORT_PDF`.
4. Run `tools/trim-skia.ps1` with the upstream `out/skia` directory, `lib.exe`, the rebuilt object, and an output tarball. It removes the separate PDF object files from `skia.lib` and replaces the PDF-enabled binding object. Font and ICU libraries are left intact.
5. Point `SKIA_BINARIES_URL` at `file://<absolute-path-to-tarball>`. Run `cargo build --release --locked --no-default-features --example reader`. Do not set `FORCE_SKIA_BINARIES_DOWNLOAD` for a crates.io copy: that flag expects a Git checkout. Verify that a linker map contains no PDF entries.

This is object-level stripping of the Windows CPU archive with its C++ glue recompiled to match. It is **not** a complete Skia source rebuild or an ICU data subset.

Measured on Windows x64: core `skia.lib` is 28,153,242 bytes (26.85 MiB); all native Skia-side link archives sum to 58,876,704 bytes (56.15 MiB). The finished reader is 9,632,768 bytes (9.19 MiB), including embedded ICU data. The verified release linker map contained no PDF symbols, and its imports contained no Skia DLL. The MSVC redistributable is still required on systems that do not already have it. PNG/JPEG support remains, and ICU data is embedded in the reader executable. The Skia archive and its license are local build inputs, not extra runtime DLLs.

## Optional Windows x64 system ICU build

Keep the normal Cargo build as the compatibility build. On Windows x64,
build the PDF-free archive first, then pass its extracted skia-binaries
directory, MSVC lib.exe, the Windows SDK x64 icu.lib, and an absolute output
tarball path to tools/build-windows-system-icu.ps1. Use that tarball with
SKIA_BINARIES_URL and the same Cargo command above. For the measured size,
set CARGO_PROFILE_RELEASE_OPT_LEVEL=z, CARGO_PROFILE_RELEASE_LTO=thin,
CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 and CARGO_PROFILE_RELEASE_STRIP=symbols.

The script preserves the pinned Skia Unicode adapters and links their public
ICU C API calls to Windows icu.dll. It includes no ICU dictionary or
implementation, needs no shipped icudtl.dat, and does not affect Linux or
the default Cargo build. The x64 forwarding layer is deliberately pinned
to this archive version and refuses unexpected member or symbol counts.
Windows builds lacking any required ICU export need the compatibility
build. Windows 10 and ARM64 have not yet been certified for this variant.

On the tested Windows 11 x64 machine, the reader is 5,152,768 bytes
(4.91 MiB), compared with 9,367,040 bytes (8.93 MiB) for the bundled-ICU
reader using the same size-optimized Rust profile. The executable imports
icu.dll. Native window smoke and all five renderer tests passed. Rendering
tests/fixtures/unicode-mixed.md at 240 and 605 pixels matched the bundled
build byte for byte, including CJK wrapping, bidirectional text and emoji.

## Additional Windows size profile

Keep the existing CPU renderer and image codecs. For the standalone
reader, retain the size settings above and use CARGO_PROFILE_RELEASE_LTO=fat
and CARGO_PROFILE_RELEASE_PANIC=abort. The script
tools/build-size-optimized-harfbuzz.ps1 can also repack the system ICU
cache using the HarfBuzz revision pinned by Skia's DEPS
(316e8022228475d7cf35c2b08f6acd5ebf93da57) and the same Skia revision's
third_party/harfbuzz/config-override.h. Use an x64 VS Developer PowerShell.
The feature flags are the same as the pinned Skia build; no shaping
feature is selectively disabled.

The complete Win11 x64 reader with title/copy controls is 4,773,376 bytes
(4.55 MiB), versus 4,958,208 bytes with the same Rust profile and the
upstream HarfBuzz objects. The mixed Unicode and PNG/JPEG image fixtures
rendered byte-identically at widths of 320 and 720 in this A/B check.
These numbers describe the executable, not the static archive or memory.

## Platform boundaries

Windows x64 can opt into the system ICU archive and the native Win32
clipboard used by this demo. The clipboard writes CF_UNICODETEXT and
CF_DIBV5, with no arboard dependency. A normal Cargo build and the
non-Windows renderer retain their existing Skia codecs and Unicode setup.

The Windows Imaging Component JPEG path was evaluated, not enabled.
The ordinary 252-by-74 JPEG fixture matched the bundled Skia decoder
pixel for pixel, but its EXIF orientation-6 variant was delivered
unrotated by the tested WIC frame API, while the reader honors the
orientation. Keep the existing codecs unless the alternative explicitly
preserves orientation and color profiles. Do not assume that macOS and
Linux provide the same system dependencies.

## Matched Windows size baselines

The measurement script tools/measure-windows-baseline.ps1 uses the same
Windows x64 size profile as the compact reader (z, fat LTO, one codegen
unit, panic abort, stripped symbols). It counts complete EXE files:

| Build | Bytes | KiB |
| --- | ---: | ---: |
| Empty Rust GUI executable | 97,792 | 95.5 |
| Empty Win32 window including winit and a softbuffer frame | 300,032 | 293 |
| Markdown parsing only, no window or Skia | 310,784 | 303.5 |
| Complete reader, system ICU and native clipboard | 4,775,424 | 4,663.5 |

Subtracting the matching window baseline leaves 4,475,392 bytes
(4.27 MiB), including Markdown parsing, layout, rendering, and app
features. This is not the isolated cost of Skia. The Rust crate totals
cannot be added independently because the optimized binaries share
startup and standard-library code. The unchanged EXE compresses to
2,229,923 bytes as an ordinary ZIP, separate from runtime EXE size.

On the optional Windows reader cache, tools/trim-svg-export.ps1 removes
the unused SVG output device and its entry point from the PDF-free C++
binding object. It does not change PNG/JPEG decoding, fonts, or the normal
cross-platform build. The Win11 x64 reader measured 4,697,088 bytes
(4.48 MiB), down 76.5 KiB from the previous Windows build. The SVG writer
symbols are absent. The media and mixed-script renders matched pixel
for pixel at widths 320 and 720, and the native smoke test passed.

The jade-markdown Cargo feature svg-export exposes Layout::export_svg
and .svg output from jade-render. Use the upstream binaries or the
system-ICU cache before the SVG-writer trimming step when enabling it.
The feature does not enable the optional Skia SVG DOM decoder.

Increasing linker ICF to eight iterations did not reduce the measured
reader. Rust opt-level=s added 55,808 bytes versus z. Both experiments
were reverted; no CPU SIMD paths were removed.

### Native Win32 presenter

The Windows demo now owns a top-down DIB and presents it with BitBlt
directly. This removes softbuffer and the demo's bytemuck dependency;
the core Skia renderer and image decoders are unchanged. The new GUI
EXE is 4,660,224 bytes (4.44 MiB), 37.5 KiB smaller than the previous
feature-off build. The matching native-window baseline is now 255.5 KiB,
also 37.5 KiB smaller. Empty Rust remains 95.5 KiB.

The final CPU frame buffers for the media fixture were byte-identical.
Five alternating warm runs, 80 redraws each, had median-of-run-medians
of 0.118 ms before and 0.112 ms after. These hidden-window redraw
measurements do not substitute for end-to-end display latency.

### Decoder replacement and Skia core experiments (Windows x64)

These are isolated A/B results, not the shipping configuration.

| Prototype | Reader bytes | Change versus 4,660,224-byte baseline |
| --- | ---: | ---: |
| Add Rust JPEG/GIF while retaining the linked Skia decoders | 4,872,192 | +207 KiB |
| Rust JPEG/GIF, remove their native registry entries, keep Skia PNG and other formats | 4,533,248 | -124 KiB |
| Decode external PNG in Rust as well, retaining Skia PNG for native users | 4,644,352 | -15.5 KiB |
| Recompile only SkOpts with size-oriented MSVC code generation, keeping SIMD | 4,644,352 | -15.5 KiB |

The JPEG/GIF prototype had no SkJpegCodec or SkWuffsCodec symbols in its
map. The tested GIF first frame and mixed-font/emoji render were identical.
The JPEG sample and its EXIF-rotated variant had matching dimensions and
orientation, but channel values differed by up to 4/255. ICC and high-bit
depth JPEG are not certified, so existing image decoders are unchanged.

SkOpts is unchanged as well. Its size-only recompile passed linking but
the sampled framebuffer hashes did not match, and this small saving
did not justify switching the CPU render pipeline.

Removing the default image-filter deserialization registrations in an
isolated Windows x64 Skia build reduced the matched reader from 4,660,224
to 4,639,744 bytes (-20 KiB). Legacy drop-shadow registration disappeared,
but the blur implementation remained linked. Three render fixtures at
320 and 720 px produced identical PNG bytes; the native reader smoke test
passed. The change is not adopted: it affects deserialization of general
Skia pictures without a meaningful reader size benefit.

A separate SkShadowUtils experiment kept the upstream fallback but removed
the shadow tessellation/cache path, without changing global SIMD options.
The matching Windows x64 reader dropped from 4,660,224 to 4,618,240 bytes
(-41 KiB); SkShadowTessellator was absent from the map. The same six PNG
renders matched, and native reader smoke passed. The default Skia build
still retains the original shadow path for host compatibility.

## Optional geometric shadows (Windows x64 CPU reader)

The Windows reader build script disables Skia's geometric ambient and spot
shadows by default. It leaves Windows window shadows, text antialiasing,
image filters, and image selection unchanged.

From an x64 Visual Studio Developer PowerShell, pass the PDF-free cache
with the original Skia shadow object and the pinned Skia source checkout:

```powershell
./tools/build-windows-reader.ps1 -BaseCache $cache -SkiaSource $skia
./tools/build-windows-reader.ps1 -BaseCache $cache -EnableShadows
```

The builds go to `target/windows-reader-shadow-off` and
`target/windows-reader-shadow-on`. The plain Cargo compatibility
build still uses the upstream archive and does not change Skia's behavior;
the switch selects the native archive at build time, not a UI preference
or a Cargo feature. macOS and Linux are unchanged.

To verify the switch itself, point `SKIA_BINARIES_URL` at the cache printed
for the build, set `JADE_EXPECT_SHADOWS` to `off` or `on`, and run
`cargo test --release --no-default-features --test native_shadow_switch -- --ignored`.


The Windows x64 on/off builds measured 4,661,248 and 4,614,144 bytes
respectively (46 KiB saved). Both passed native window smoke; the pixel
probe confirmed actual shadow paint only in the enabled build.


## C++ compiler A/B (Windows x64)

With all features unchanged, the size-oriented HarfBuzz object was
recompiled in isolation and tested in the same reader profile. The
4,660,224-byte baseline already used MSVC /O1. Adding /GL and linking
with /LTCG made the reader 4,695,040 bytes (+34 KiB); restricting
inlining with /Ob1 instead made it 4,668,416 bytes (+8 KiB). Both
variants passed native smoke and matched all six sample PNGs. Neither
was adopted. This measures HarfBuzz only, not whole-Skia C++ LTO.


## Headless renderer compiler A/B (Windows x64)

Run `cargo run --release --no-default-features --example renderer_bench`
with the chosen PDF-free Skia cache and the matched size profile. This
target does not enable the reader feature and has no window, GDI
presentation, file chooser, or clipboard. It warms the CPU raster path,
then reports separate layout and paint medians and a raw pixel hash.
Media layout includes local image loading; paint does not encode PNG.

With the same shadow-free cache, rebuilding just `SkOpts.cpp` with MSVC
produced 4,385,280 bytes at `/O2` and 4,372,992 at `/O2 /Os`. The stock
Clang-built object gave 4,422,656 bytes. The matched empty Rust executable
was 97,792 bytes, leaving 4,324,864 bytes for the stock headless renderer
plus benchmark harness. This is not the size of the rlib or archive.

Across four runs per variant, the two MSVC binaries matched each other's
pixels for all six fixture/width pairs, but both differed from stock in all
six. Paint medians did not consistently improve. The isolated `/Os`
increment saved 12 KiB against its MSVC control, not 48.5 KiB. Neither
candidate was adopted; the same-compiler Clang comparison is still pending.


Using the same portable Chromium clang-cl (24.0.0git, revision 87a9299d)
for both arms, the headless `SkOpts.cpp` A/B measured 4,414,464 bytes at
`-O2` and 4,398,592 at `-Oz`: a 15.5 KiB saving. The stock control was
4,422,656 bytes. The AVX2/ML3 archive references remained present, and all
six raw pixel hashes matched stock across twelve alternating runs.
Warm paint medians were mixed; in the 720 px Unicode case, `-Oz` measured
56.14 us against `-O2` at 44.23 us. The speed-oriented default stays in
place. This tested one hot C++ translation unit, not a full Skia rebuild.


Removing just the SkSL raster-shader debugging branch from
`SkRuntimeEffect::getRPProgram` saved 5.5 KiB against a same-Clang source
rebuild (4,425,216 to 4,419,584 bytes). All six headless pixel hashes
matched. The normal runtime compiler remains reachable through Skia's
built-in effects, including filter-result decal sampling. The linked
picture code includes buffer serialization and in-memory playback
dependencies, not simply a standalone .skp file reader. No change to
the default cache was made.
