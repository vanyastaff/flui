#!/usr/bin/env bash
# The engine's unit suite for the emulator, whose GLES 3.0 context no desktop driver gives.
set -euo pipefail
cargo ndk -t x86_64 --platform 26 test -p flui-engine --locked --features testing --lib --no-run
binary=$(find target/x86_64-linux-android -type f -name 'flui_engine-*' -perm -u+x ! -name '*.so' ! -name '*.d' | head -n 1)
[ -n "$binary" ]
cp "$binary" engine-tests
"$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip engine-tests
ls -la engine-tests
