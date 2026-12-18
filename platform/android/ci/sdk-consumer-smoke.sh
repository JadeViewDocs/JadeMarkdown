#!/usr/bin/env bash
# Device smoke for an independent app that depends on the packaged AAR.
set -euo pipefail
root="$(cd "$(dirname "$0")/../../.." && pwd)"
aar="${1:-$root/platform/android/library/build/outputs/aar/library-release.aar}"
aar="$(realpath -- "$aar")"
fixture="$root/tests/fixtures/sdk-load"
consumer="$root/platform/android/ci/sdk-consumer"
evidence="$root/platform/android/build/evidence"
mkdir -p "$evidence"
java_package=run.jade.markdown.sdkconsumer
export PATH="$ANDROID_HOME/emulator:$ANDROID_HOME/platform-tools:$PATH"
export ANDROID_SERIAL=emulator-5584

test -s "$aar"
sha256sum "$aar" | tee "$evidence/sdk-release-aar.sha256"
adb emu avd name | tr -d '\r' | grep -Fx jade_api35
test "$(adb shell getprop ro.product.cpu.abi | tr -d '\r')" = x86_64
adb shell input keyevent KEYCODE_WAKEUP
adb shell wm dismiss-keyguard
adb shell wm size 1080x2160
adb shell wm density 420
adb shell settings put global window_animation_scale 0
adb shell settings put global transition_animation_scale 0
adb shell settings put global animator_duration_scale 0
adb shell cmd uimode night no

gradle -p "$consumer" --no-daemon --max-workers=2 --console=plain \
  "-PjadeSdkAar=$aar" "-PjadeSdkFixture=$fixture" assembleDebug assembleDebugAndroidTest
apks="$consumer/build/outputs/apk"
shopt -s nullglob
debug=("$apks/debug/"*.apk)
test_apk=("$apks/androidTest/debug/"*.apk)
[[ ${#debug[@]} == 1 && ${#test_apk[@]} == 1 ]]
# Ensure Gradle incorporated the same AAR library bits, not a source-built replacement.
python3 - "$aar" "${debug[0]}" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1]) as aar, zipfile.ZipFile(sys.argv[2]) as apk:
    name = 'x86_64/libjade_markdown_android.so'
    assert aar.read('jni/' + name) == apk.read('lib/' + name), 'APK substituted or stripped the SDK library'
PY
adb install -r -t "${debug[0]}"
adb install -r -t "${test_apk[0]}"
adb logcat -c
status=0
timeout 100 adb shell am instrument -w -r "$java_package.test/$java_package.SdkSmoke" \
  | tee "$evidence/sdk-instrumentation.txt" || status=$?
adb logcat -d -v threadtime JadeSdkSmoke:I JadeMarkdown:I AndroidRuntime:E '*:S' > "$evidence/sdk-logcat.txt"
test "$status" = 0
grep -q 'INSTRUMENTATION_RESULT: jade=PASS' "$evidence/sdk-instrumentation.txt"
grep -q 'INSTRUMENTATION_CODE: -1' "$evidence/sdk-instrumentation.txt"
png=sdk-load-android-x86_64.png
adb exec-out run-as "$java_package" cat "files/$png" > "$evidence/$png"
python3 - "$evidence/$png" <<'PY'
from pathlib import Path
import struct, sys
png = Path(sys.argv[1]).read_bytes()
assert png.startswith(b'\x89PNG\r\n\x1a\n') and len(png) > 1024
assert all(size > 100 for size in struct.unpack('>II', png[16:24]))
PY
