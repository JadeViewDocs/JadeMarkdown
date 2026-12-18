"""Verify native architecture, JNI exports and 16 KiB ELF segment alignment in both packages."""
import argparse
import hashlib
import pathlib
import re
import struct
import subprocess
import tempfile
import zipfile

root = pathlib.Path(__file__).resolve().parents[1]
out = root / "build/evidence"
out.mkdir(parents=True, exist_ok=True)
name = "libjade_markdown_android.so"
exports = {"open", "paint", "hit", "suspend", "close",
           "accessibilitySnapshot", "accessibilityActivate", "accessibilityReveal",
           "accessibilitySetSelection", "setFonts", "codeCopy"}
parser = argparse.ArgumentParser()
parser.add_argument("--smoke-x86", action="store_true", help="Only the emulator APK is built")
parser.add_argument("--aar-only", action="store_true", help="Verify only the dual ABI SDK AAR")
args = parser.parse_args()
if args.smoke_x86 and args.aar_only:
    parser.error("--smoke-x86 and --aar-only are mutually exclusive")
smoke = args.smoke_x86
architectures = {"x86_64": 62}
if not smoke:
    architectures["arm64-v8a"] = 183


def check_library(blob, abi):
    assert blob[:6] == b"\x7fELF\x02\x01", "not a 64-bit little endian ELF"
    assert struct.unpack_from("<H", blob, 18)[0] == architectures[abi], "wrong ELF machine"
    offset = struct.unpack_from("<Q", blob, 32)[0]
    size, count = struct.unpack_from("<HH", blob, 54)
    alignments = []
    for i in range(count):
        hdr = struct.unpack_from("<IIQQQQQQ", blob, offset + size * i)
        if hdr[0] == 1:  # PT_LOAD
            assert hdr[7] >= 16384 and (hdr[2] - hdr[3]) % 16384 == 0, "not 16 KiB aligned"
            alignments.append(hdr[7])
    assert alignments
    with tempfile.NamedTemporaryFile(suffix=".so") as f:
        f.write(blob)
        f.flush()
        symbols = subprocess.check_output(["readelf", "--dyn-syms", "-W", f.name], text=True)
        for method in exports:
            assert f"Java_run_jade_markdown_NativeBridge_{method}" in symbols
        dynamic = subprocess.check_output(["readelf", "--dynamic", "-W", f.name], text=True)
        needed = re.findall(r"\(NEEDED\).*?\[([^\]]+)\]", dynamic)
        assert "libjnigraphics.so" in needed, "missing Android bitmap bridge"
        assert "libc++_shared.so" not in needed, "shared C++ runtime was not packaged"
        print(abi, "NEEDED:", ", ".join(needed))
    print(f"{abi}: bytes={len(blob)} PT_LOAD={alignments} JNI={len(exports)} "
          f"sha256={hashlib.sha256(blob).hexdigest()}")


packages = [] if args.aar_only else [(root.parent.parent / "examples/android/build/outputs/apk/debug/demo-debug.apk", "lib")]
if not smoke:
    packages.append((root / "library/build/outputs/aar/library-release.aar", "jni"))
for package, libdir in packages:
    print(package.name, package.stat().st_size)
    with zipfile.ZipFile(package) as z:
        libraries = {path for path in z.namelist() if path.endswith("/" + name)}
        assert libraries == {f"{libdir}/{abi}/{name}" for abi in architectures}, "unexpected ABI set"
        for architecture in architectures:
            item = z.getinfo(f"{libdir}/{architecture}/{name}")
            if libdir == "lib":
                assert item.compress_type == zipfile.ZIP_STORED, "APK native libraries must be uncompressed"
            check_library(z.read(item), architecture)

for triple in (["x86_64-linux-android"] if smoke else ["x86_64-linux-android", "aarch64-linux-android"]):
    keys = list((root.parent.parent / "target" / triple / "release/build").glob("**/out/skia/key.txt"))
    expected = f"-{triple}-jpegd-jpege-pdf-textlayout"
    assert any(key.read_text().strip().endswith(expected) for key in keys), f"missing CPU prebuilt: {triple}"
    print("Skia binary-cache:", ", ".join(key.read_text().strip() for key in keys))
