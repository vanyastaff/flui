#!/usr/bin/env bash
# Writes `crates/flui-engine/src/device/bytecode/shipped.bin`, the Direct3D bytecode of the engine's
# own shaders that is built into it (ADR-0646). Run it when
# `every_shader_of_the_engine_is_shipped_as_bytecode` says that the file is out of date: a shader,
# naga or wgpu has changed.
#
#   tools/shipped-bytecode.sh
#   D3DCOMPILER_47=<path of d3dcompiler_47.dll> tools/shipped-bytecode.sh
#
# On Windows it needs nothing beside the toolchain. Elsewhere it builds the same test for Windows
# and runs it under Wine, whose own d3dcompiler_47 writes other bytecode than Microsoft's: name the
# x64 library of a Windows, or the one of https://github.com/mozilla/fxc2 (`dll/`). Needs `wine`,
# `mingw-w64` and `rustup target add x86_64-pc-windows-gnu`; `WINE` names another command than `wine`.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
test=gpu_context::shipped_bytecode_tests::every_shader_of_the_engine_is_shipped_as_bytecode
build=(test -p flui-engine --lib --features testing)
export FLUI_BLESS=1

case "$(uname -s)" in
MINGW* | MSYS* | CYGWIN*)
  cargo "${build[@]}" -- --exact "$test" --nocapture
  ;;
*)
  : "${D3DCOMPILER_47:?names no d3dcompiler_47.dll; the head of this script says where to take one}"
  prefix=$(mktemp -d)
  trap '${WINE%wine}wineserver -k || true; rm -rf "$prefix"' EXIT
  export WINEPREFIX=$prefix WINEDEBUG=-all WINEDLLOVERRIDES="d3dcompiler_47=n;mscoree=;mshtml="
  ${WINE:=wine} wineboot -i
  cp "$D3DCOMPILER_47" "$prefix/drive_c/windows/system32/d3dcompiler_47.dll"
  export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=$WINE
  cargo "${build[@]}" --target x86_64-pc-windows-gnu -- --exact "$test" --nocapture
  ;;
esac
git diff --stat -- crates/flui-engine/src/device/bytecode/shipped.bin
