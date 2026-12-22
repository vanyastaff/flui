#!/usr/bin/env bash
# The device scenarios, then the engine's image and 3D readbacks on the emulator's GLES 3.0.
set -uo pipefail
status=0
cargo nextest run -p flui-cli --locked --no-capture --no-fail-fast --test cli_it \
  -E "test(=$SCENARIO) | test(=cli_live_device::an_android_emulator_reaches_the_application)" || status=1
[ "$status" = 0 ] || timeout 60 adb logcat -d -b crash
adb push engine-tests /data/local/tmp/engine-tests > /dev/null
for filter in image_mip_chain image_sampling image_shader image_range_readback image_tiles \
  scene3d_readback card_scene_readback external_yuv opacity isolation; do
  echo "::group::engine $filter"
  timeout 900 adb shell "cd /data/local/tmp && WGPU_BACKEND=gl FLUI_REQUIRE_GPU=1 RUST_BACKTRACE=0 \
    ./engine-tests --test-threads 1 $filter; echo exit \$?" | cut -c1-400 | tee "engine-$filter.log"
  echo "::endgroup::"
done
grep -H "test result\|FAILED\|^exit" engine-*.log
exit "$status"
