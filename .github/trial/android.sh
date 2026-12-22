#!/usr/bin/env bash
# The device scenarios with the emulator's screen beside them: every distinct frame is kept and
# printed, since the scenarios read the application's tree and not its pixels.
set -uo pipefail
mkdir -p shots
(
  last=""
  while sleep 3; do
    file="shots/$(date +%H%M%S).png"
    timeout 20 adb exec-out screencap -p > "$file" || true
    sum=$(md5sum < "$file")
    if [ "$sum" = "$last" ]; then rm "$file"; fi
    last="$sum"
  done
) &
watcher=$!
status=0
cargo nextest run -p flui-cli --locked --no-capture --no-fail-fast --test cli_it \
  -E "test(=$SCENARIO) | test(=cli_live_device::an_android_emulator_reaches_the_application)" || status=1
kill "$watcher"
[ "$status" = 0 ] || timeout 60 adb logcat -d -b crash
for file in shots/*.png; do
  echo "shot $(basename "$file") $(base64 -w0 "$file")"
done
exit "$status"
