"""Link the Rust 1.97/Skia 0.159 Emscripten proof with a single C SjLj ABI.

This is not a general-purpose linker. The Web crate uses panic=abort; Skia's
pinned FreeType/libpng were compiled with Emscripten (JS) setjmp/longjmp.
Rust's prebuilt std retains a Wasm exception *tag* reference, provided here
by the official SDK's own assembly. Never ignore unresolved symbols.
"""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def main():
    sdk = Path(os.environ["EMSDK"])
    emcc = os.environ["JADE_REAL_EMCC"]
    compiler = ["cmd.exe", "/D", "/C", emcc] if os.name == "nt" else [emcc]
    emscripten = Path(emcc).parent
    args = [arg for arg in sys.argv[1:] if arg != "-fwasm-exceptions"]
    suffix = ".exe" if os.name == "nt" else ""
    ar = next((d / ("llvm-ar" + suffix) for d in (sdk / "bin", sdk / "upstream/bin")
               if (d / ("llvm-ar" + suffix)).is_file()), None)
    cached = emscripten / "cache/sysroot/lib/wasm32-emscripten/libc++abi-legacyexcept.a"
    with tempfile.TemporaryDirectory(prefix="jade-emcc-") as tmp:
        tag = Path(tmp) / "cpp_exception.o"
        if ar and cached.is_file():
            tag.write_bytes(subprocess.check_output([str(ar), "p", str(cached), "__cpp_exception.o"]))
        else:
            definition = emscripten / "system/lib/libcxxabi/src/__cpp_exception.S"
            subprocess.run([*compiler, "-fwasm-exceptions", "-c", str(definition), "-o", str(tag)], check=True)
        return subprocess.call([*compiler, *args, str(tag)])


if __name__ == "__main__":
    raise SystemExit(main())