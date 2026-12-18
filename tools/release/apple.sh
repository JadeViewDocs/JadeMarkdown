#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
label="${1:?supply SDK label}"
[[ "$label" =~ ^[a-zA-Z0-9][a-zA-Z0-9.-]*$ ]]
root="$PWD"
mkdir -p "$root/dist"
work="$(mktemp -d "$root/dist/apple.XXXXXXXX")"
out="$work/JadeMarkdown"
export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-1.100.1}"
target_dir="$root/target/apple-sdk"
export MACOSX_DEPLOYMENT_TARGET=13.0 IPHONEOS_DEPLOYMENT_TARGET=16.0
targets=(aarch64-apple-darwin x86_64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios)
rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --target "$(IFS=,; echo "${targets[*]}")"
for target in "${targets[@]}"; do
  cargo build --locked --release --manifest-path platform/apple/native/Cargo.toml \
    --features jade-markdown/upstream-cache,jade-markdown/prebuilt-only --target-dir "$target_dir" --target "$target"
done

mkdir -p "$out/Sources" "$work"/{macos,iphoneos,iphonesimulator,headers}
archive=libjade_markdown_apple.a
xcrun lipo -create "$target_dir"/{aarch64,x86_64}-apple-darwin/release/"$archive" -output "$work/macos/$archive"
cp "$target_dir/aarch64-apple-ios/release/$archive" "$work/iphoneos/$archive"
xcrun lipo -create "$target_dir"/{aarch64-apple-ios-sim,x86_64-apple-ios}/release/"$archive" -output "$work/iphonesimulator/$archive"
cp platform/apple/Sources/CJadeApple/include/JadeApple.h "$work/headers/"
printf '%s\n' 'module CJadeApple { header "JadeApple.h" export * }' > "$work/headers/module.modulemap"

xcodebuild -create-xcframework \
  -library "$work/macos/$archive" -headers "$work/headers" \
  -library "$work/iphoneos/$archive" -headers "$work/headers" \
  -library "$work/iphonesimulator/$archive" -headers "$work/headers" \
  -output "$out/CJadeApple.xcframework"

cp -R platform/apple/Sources/JadeAppleReader "$out/Sources/"
# Keep targets/frameworks in the checked-in package authoritative.
grep -Fq '.target(name: "CJadeApple")' platform/apple/Package.swift
sed -e 's/\.target(name: "CJadeApple")/.binaryTarget(name: "CJadeApple", path: "CJadeApple.xcframework")/' \
    -e '/\.linkedLibrary("jade_markdown_apple"),/d' platform/apple/Package.swift > "$out/Package.swift"
cp LICENSE LICENSE.marknative "$out/"
(
  cd "$work"
  ditto -c -k --keepParent JadeMarkdown "$root/dist/JadeMarkdown-Apple-$label.zip"
)
mkdir -p "$work/smoke/Sources/Smoke"
ditto -x -k "$root/dist/JadeMarkdown-Apple-$label.zip" "$work/smoke"
cat > "$work/smoke/Package.swift" <<'EOF'
// swift-tools-version: 5.9
import PackageDescription
let package = Package(
    name: "SDKSmoke", platforms: [.macOS(.v13), .iOS(.v16)],
    dependencies: [.package(path: "JadeMarkdown")],
    targets: [.executableTarget(name: "Smoke",
        dependencies: [.product(name: "JadeAppleReader", package: "JadeMarkdown")])]
)
EOF
cat > "$work/smoke/Sources/Smoke/SDKSmoke.swift" <<'EOF'
import AppKit
import JadeAppleReader

@main
enum SDKSmoke {
    @MainActor static func main() {
        let view = JadeReaderView(frame: NSRect(x: 0, y: 0, width: 320, height: 240))
        precondition(view.open("# JadeMarkdown\n\nPublished SDK smoke test"))
    }
}
EOF
swift run --package-path "$work/smoke" -j 2 Smoke
# Link a minimal iOS C consumer for every packaged UIKit architecture.
cat > "$work/smoke.c" <<'EOF'
#include "JadeApple.h"
int main(void) {
    Reader *reader = jade_apple_create("# JadeMarkdown", 0);
    if (!reader) return 1;
    jade_apple_destroy(reader);
    return 0;
}
EOF
for target in arm64-apple-ios16.0 arm64-apple-ios16.0-simulator x86_64-apple-ios16.0-simulator; do
  sdk=iphoneos
  [[ "$target" != *-simulator ]] || sdk=iphonesimulator
  xcrun --sdk "$sdk" clang -target "$target" -I"$work/headers" "$work/smoke.c" \
    "$work/$sdk/$archive" -lc++ -framework CoreFoundation -framework CoreGraphics \
    -framework CoreText -framework ImageIO -framework MobileCoreServices -framework UIKit \
    -o "$work/smoke-$target"
done
# Build the actual Swift wrapper for both UIKit slices; no device or signing needed.
for sdk in iphoneos iphonesimulator; do
  (
    cd "$work/smoke/JadeMarkdown"
    xcodebuild -scheme JadeAppleReader -destination "generic/platform=$(if [[ "$sdk" == iphoneos ]]; then echo iOS; else echo 'iOS Simulator'; fi)" \
      -derivedDataPath "$work/derived-$sdk" CODE_SIGNING_ALLOWED=NO -jobs 2 build
  )
done
