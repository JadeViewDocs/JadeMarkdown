"""Keep the official OHOS Clang 15 CRC workaround local to the zlib CRC object."""
from pathlib import Path
import re
import sys


build = Path(sys.argv[1]).resolve()
if "aarch64-unknown-linux-ohos" not in build.parts:
    raise SystemExit(f"Refusing to patch a non-ARM64 OHOS build: {build}")
ninja = build / "obj/third_party/zlib/zlib_arm_crc32.ninja"
source = ninja.read_text(encoding="utf-8")
flag = "-march=armv8-a+aes+crc"
if flag not in source:
    source, count = re.subn(r"(?m)^(cflags_c =[^\r\n]*?)[ \t]*$", rf"\1 {flag}", source)
    if count != 1:
        raise SystemExit(f"Unexpected GN output in {ninja}; review the CRC workaround.")
    ninja.write_text(source, encoding="utf-8", newline="\n")
