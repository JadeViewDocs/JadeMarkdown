#!/usr/bin/env bash
# Standard disposable Linux CI runner; no exposed ports, credentials or device farm.
set -euo pipefail
cd "$(dirname "$0")/.."
out="$PWD/build/evidence"
mkdir -p "$out"
export PATH="$ANDROID_HOME/emulator:$ANDROID_HOME/platform-tools:$ANDROID_HOME/cmdline-tools/latest/bin:$PATH"
export ANDROID_SERIAL=emulator-5584
mode="${1:-all}"
if [[ "$mode" == stop ]]; then
  adb emu kill || true
  exit 0
fi
if [[ "$mode" == all || "$mode" == boot ]]; then
  image='system-images;android-35;google_apis;x86_64'
  test -e /dev/kvm
  export ANDROID_USER_HOME="$HOME/.android"
  export ANDROID_EMULATOR_HOME="$ANDROID_USER_HOME"
  export ANDROID_AVD_HOME
  ANDROID_AVD_HOME="$(mktemp -d "${RUNNER_TEMP:-/tmp}/jade-android.XXXXXXXX")"
  mkdir -p "$ANDROID_USER_HOME"
  avd="$ANDROID_AVD_HOME/jade_api35.avd"
  if ! test -w /dev/kvm; then
    if ! command -v setfacl >/dev/null; then
      sudo apt-get update -qq
      sudo apt-get install -y -qq acl
    fi
    sudo setfacl -m "u:$(id -un):rw" /dev/kvm
  fi
  "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" --install 'emulator' "$image" >/dev/null
  # The emulator enforces 6 GiB for userdata plus 20% headroom. Account for
  # building only after the device is ready. Never uninstall a local SDK.
  available() { df -Pm "$ANDROID_AVD_HOME" | awk 'NR==2 {print $4}'; }
  budget=7373
  if [[ "${MODE:-}" == smoke ]]; then budget=10445; fi
  df -h "$ANDROID_AVD_HOME"
  if [[ "${JADE_HOSTED_CI:-}" == true && "${GITHUB_ACTIONS:-}" == true ]]; then
    for extra in 29.0.14206865 30.0.16248370; do
      if (( $(available) >= budget )); then break; fi
      if [[ -f "$ANDROID_HOME/ndk/$extra/source.properties" ]]; then
        echo "Releasing unused NDK $extra on disposable VM only; keeping NDK 27."
        "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" --uninstall "ndk;$extra"
      fi
    done
  fi
  if (( $(available) < budget )); then
    echo "Need $budget MiB free, have $(available) MiB. Stopping before compilation." >&2
    exit 1
  fi
  emulator -accel-check
  echo no | avdmanager create avd -n jade_api35 -k "$image" --device pixel_6 --path "$avd" --force
  test -s "$avd/config.ini"
  # Modern images require at least 6 GiB for userdata. Do not allocate a separate SD card.
  sed -i -E '/^(hw\.sdCard|sdcard\.size)[[:space:]]*=/d' "$avd/config.ini"
  printf 'hw.sdCard=no\n' >> "$avd/config.ini"
  df -h "$avd"
  # Some SDK command-line tools put the pointer under a different XDG home than
  # the emulator. Both tools must resolve this disposable AVD, not an existing one.
  printf 'avd.ini.encoding=UTF-8\npath=%s\ntarget=android-35\n' "$avd" > "$ANDROID_AVD_HOME/jade_api35.ini"
  emulator -list-avds | tee "$out/devices.txt"
  grep -Fxq jade_api35 "$out/devices.txt"
  adb start-server
  if adb devices | grep -q "^${ANDROID_SERIAL}[[:space:]]"; then
    echo "Test device port is in use: $ANDROID_SERIAL" >&2
    exit 1
  fi
  nohup emulator -avd jade_api35 -port 5584 -no-window -no-audio -no-boot-anim -no-snapshot \
    -gpu swiftshader -accel on -memory 2560 -cores 2 -camera-front none -camera-back none \
    </dev/null >"$out/emulator.log" 2>&1 &
  pid=$!
  stop_emulator() {
    local result=$?
    kill "$pid" 2>/dev/null || true
    if (( result != 0 )); then tail -80 "$out/emulator.log"; fi
  }
  trap stop_emulator EXIT
  deadline=$((SECONDS + 300))
  while true; do
    kill -0 "$pid"
    booted="$(timeout 8 adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r' || true)"
    if [[ "$booted" == 1 ]]; then break; fi
    if (( SECONDS > deadline )); then echo 'Boot timed out' >&2; exit 1; fi
    sleep 2
  done

  adb shell getprop ro.product.cpu.abi | tr -d '\r' | tee "$out/emulator-abi.txt"
  grep -Fxq x86_64 "$out/emulator-abi.txt"
  adb shell pm path android | grep 'package:'
  echo "API 35: boot completed, package manager ready, x86_64 confirmed."
  if [[ "$mode" == boot ]]; then
    # Same job, later steps build and archive the APKs before invoking smoke.
    trap - EXIT
    exit 0
  fi
elif [[ "$mode" != smoke ]]; then
  echo "Usage: $0 [all|boot|smoke|stop]" >&2
  exit 2
fi
# Verify this is our disposable virtual device. The build may have outlasted
# the default screen timeout, so wake it immediately before injecting input.
adb emu avd name | tr -d '\r' | grep -Fx jade_api35
test "$(adb shell getprop sys.boot_completed | tr -d '\r')" = 1
adb shell input keyevent KEYCODE_WAKEUP
adb shell wm dismiss-keyguard
adb shell wm size 1080x2160
adb shell wm density 420
adb shell settings put global window_animation_scale 0
adb shell settings put global transition_animation_scale 0
adb shell settings put global animator_duration_scale 0
adb shell settings put system accelerometer_rotation 0
adb shell cmd uimode night no
adb install -r -t ../../examples/android/build/outputs/apk/debug/demo-debug.apk
adb install -r -t ../../examples/android/build/outputs/apk/androidTest/debug/demo-debug-androidTest.apk
adb logcat -c
status=0
timeout 160 adb shell am instrument -w -r run.jade.markdown.demo.test/run.jade.markdown.demo.Smoke \
  | tee "$out/instrumentation.txt" || status=$?
if ! grep -q 'INSTRUMENTATION_RESULT: jade=PASS' "$out/instrumentation.txt"; then
  timeout 10 adb exec-out screencap -p > "$out/display.png" || true
fi
adb logcat -d -v threadtime JadeSmoke:I JadeMarkdown:I AndroidRuntime:E libc:F DEBUG:F '*:S' | tee "$out/logcat.txt"
for name in preview zoom before-scroll scroll landscape restored foreground failure; do
  if adb shell run-as run.jade.markdown.demo ls "files/$name.png" >/dev/null 2>&1; then
    adb exec-out run-as run.jade.markdown.demo cat "files/$name.png" > "$out/$name.png"
  fi
done
test "$status" = 0
grep -q 'INSTRUMENTATION_RESULT: jade=PASS' "$out/instrumentation.txt"
grep -q 'INSTRUMENTATION_CODE: -1' "$out/instrumentation.txt"
for name in preview zoom scroll landscape restored foreground; do test -s "$out/$name.png"; done
