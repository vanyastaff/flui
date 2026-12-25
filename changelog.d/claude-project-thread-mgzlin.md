### Security

- A release build of `flui build` (every platform it builds) no longer writes the build machine's
  directories into the binary: cargo's `trim-paths` names a registry crate's source
  `/cargo/registry/…`, a path dependency's outside the workspace `/cargo/deps/<name>-<version>/…`
  and a generated file's `/cargo/build-dir/…`. A debug build keeps the full paths.
