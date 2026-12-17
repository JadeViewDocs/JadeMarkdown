#!/usr/bin/env bash
# Standard disposable Linux CI runner; no exposed ports, credentials or device farm.
set -euo pipefail
cd "$(dirname "$0")/.."
out="$PWD/build/evidence"
mkdir -p "$out"
export PATH="$ANDROID_HOME/emulator:$ANDROID_HOME/platform-tools:$ANDROID_HOME/cmdline-tools/latest/bin:$PATH"
image='system-images;android-35;google_apis;x86_64'
test -e /dev/kvm
if ! test -w /dev/kvm; then
  if ! command -v setfacl >/dev/null; then
    sudo apt-get update -qq
    sudo apt-get install -y -qq acl
  fi
  sudo setfacl -m "u:$(id -un):rw" /dev/kvm
fi
sdkmanager --install 'emulator' "$image" >/dev/null
emulator -accel-check
echo no | avdmanager create avd -n jade_api35 -k "$image" --device pixel_6 --force
adb start-server
emulator -avd jade_api35 -no-window -no-audio -no-boot-anim -no-snapshot -no-metrics \
  -gpu swiftshader -accel on -memory 2048 -cores 2 -camera-front none -camera-back none \
  >"$out/emulator.log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
timeout 210 adb wait-for-device
for i in {1..120}; do
  if [[ "$(adb shell getprop sys.boot_completed | tr -d '\r')" == 1 ]]; then break; fi
  kill -0 "$pid"
  sleep 2
done
test "$(adb shell getprop sys.boot_completed | tr -d '\r')" = 1
adb shell wm dismiss-keyguard
adb shell wm size 1080x2160
adb shell wm density 420
adb shell settings put global window_animation_scale 0
adb shell settings put global transition_animation_scale 0
adb shell settings put global animator_duration_scale 0
adb shell settings put system accelerometer_rotation 0
adb shell cmd uimode night no
adb shell getprop ro.product.cpu.abi | tee "$out/emulator-abi.txt"
grep -q x86_64 "$out/emulator-abi.txt"
adb install -r -t demo/build/outputs/apk/debug/demo-debug.apk
adb install -r -t demo/build/outputs/apk/androidTest/debug/demo-debug-androidTest.apk
adb logcat -c
status=0
timeout 160 adb shell am instrument -w -r run.jade.markdown.demo.test/run.jade.markdown.demo.Smoke \
  | tee "$out/instrumentation.txt" || status=$?
adb logcat -d -v threadtime JadeSmoke:I JadeMarkdown:I AndroidRuntime:E libc:F DEBUG:F '*:S' | tee "$out/logcat.txt"
for name in preview zoom before-scroll scroll landscape restored failure; do
  if adb shell run-as run.jade.markdown.demo test -f "files/$name.png"; then
    adb exec-out run-as run.jade.markdown.demo cat "files/$name.png" > "$out/$name.png"
  fi
done
test "$status" = 0
grep -q 'INSTRUMENTATION_RESULT: jade=PASS' "$out/instrumentation.txt"
grep -q 'INSTRUMENTATION_CODE: -1' "$out/instrumentation.txt"
for name in preview zoom scroll landscape restored; do test -s "$out/$name.png"; done
