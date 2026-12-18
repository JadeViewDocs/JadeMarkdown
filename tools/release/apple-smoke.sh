#!/usr/bin/env bash
# Test the exact distributed archive, including both public Swift view wrappers.
set -euo pipefail
archive="${1:?supply packaged Apple SDK ZIP}"
destination="${2:?supply PNG output directory}"
root="$(cd "$(dirname "$0")/../.." && pwd)"
[[ -f "$archive" ]]
mkdir -p "$destination"
destination="$(cd "$destination" && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/jade-apple-smoke.XXXXXXXX")"
trap 'rm -rf -- "$work"' EXIT
ditto -x -k "$archive" "$work"
test -f "$work/JadeMarkdown/CJadeApple.xcframework/Info.plist"
mkdir -p "$work/Sources/SDKSmokeHarness" "$work/Tests/SDKSmokeTests/Resources"
printf '%s\n' 'public enum SDKSmokeHarness {}' > "$work/Sources/SDKSmokeHarness/Harness.swift"
cp "$root/tools/release/AppleSDKSmokeTests.swift" "$work/Tests/SDKSmokeTests/"
cp "$root"/tests/fixtures/sdk-load/{document.md,pixel.png} "$work/Tests/SDKSmokeTests/Resources/"
cat > "$work/Package.swift" <<'EOF'
// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "SDKSmoke",
    platforms: [.macOS(.v13), .iOS(.v16)],
    products: [.library(name: "SDKSmokeHarness", targets: ["SDKSmokeHarness"])],
    dependencies: [.package(path: "JadeMarkdown")],
    targets: [
        .target(name: "SDKSmokeHarness"),
        .testTarget(name: "SDKSmokeTests", dependencies: [
            "SDKSmokeHarness", .product(name: "JadeAppleReader", package: "JadeMarkdown"),
        ], resources: [.process("Resources")]),
    ]
)
EOF
cd "$work"
xcodebuild -list -json > "$work/schemes.json"
scheme="$(python3 - "$work/schemes.json" <<'PY'
import json, sys
m = json.load(open(sys.argv[1]))
schemes = m.get('workspace', m.get('project', {})).get('schemes', [])
for name in ('SDKSmoke', 'SDKSmoke-Package', 'SDKSmokeHarness'):
    if name in schemes:
        print(name)
        break
else:
    raise SystemExit('SDK smoke scheme unavailable: ' + repr(schemes))
PY
)"
xcrun simctl list devices available --json > "$work/devices.json"
sim="$(python3 - "$work/devices.json" <<'PY'
import json, re, sys
devices = json.load(open(sys.argv[1]))['devices']
choices = []
for key, group in devices.items():
    if (runtime := re.search(r'\.iOS-(\d+(?:-\d+)*)$', key)) is None:
        continue
    version = tuple(map(int, runtime.group(1).split('-')))
    if version[0] < 16:
        continue
    for device in group:
        if device.get('isAvailable') and 'iPhone' in device['name']:
            choices.append((device['state'] == 'Booted', version, device['name'], device['udid']))
if not choices:
    raise SystemExit('No eligible iOS 16+ iPhone simulator; no runtime evidence produced')
print(max(choices)[-1])
PY
)"
for platform in macos ios-simulator; do
    target='platform=macOS'
    [[ "$platform" != ios-simulator ]] || target="platform=iOS Simulator,id=$sim"
    xcodebuild -scheme "$scheme" -destination "$target" \
        -derivedDataPath "$work/derived-$platform" -resultBundlePath "$work/$platform.xcresult" \
        -parallel-testing-enabled NO CODE_SIGNING_ALLOWED=NO -jobs 2 test
    xcrun xcresulttool export attachments --path "$work/$platform.xcresult" --output-path "$work/$platform-attachments"
    python3 - "$work/$platform-attachments" "$destination/$platform.png" <<'PY'
from pathlib import Path
import json
import sys

folder, output = map(Path, sys.argv[1:])
def walk(obj):
    if isinstance(obj, dict):
        yield obj
        for child in obj.values():
            yield from walk(child)
    elif isinstance(obj, list):
        for child in obj:
            yield from walk(child)

manifest = json.loads((folder / "manifest.json").read_text())
files = []
for item in walk(manifest):
    expected = item.get("suggestedHumanReadableName", "")
    exported = item.get("exportedFileName", "")
    if "jade-sdk-document" in expected and exported:
        candidate = folder / Path(exported).name
        if candidate.is_file():
            png = candidate.read_bytes()
            if len(png) > 4000 and png.startswith(b"\x89PNG\r\n\x1a\n"):
                files.append(png)
if len(files) != 1:
    raise SystemExit(f"Expected one SDK render PNG, found {len(files)}: {folder}")
output.write_bytes(files[0])
PY
done
