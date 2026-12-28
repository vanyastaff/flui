### Fixed

- **`flui-cli`**: `flui platform add` and `remove` change only `[build] target_platforms` of
  `flui.toml`. They wrote the whole file anew, without its comments, its layout and the tables and
  keys the CLI does not read.
- **`flui-cli`**: a `/*` or `//` inside a string of `app/build.gradle.kts`, such as
  `pickFirsts += "**/*.so"`, is no comment. `flui build android` refused such a script for not reading
  properties it reads, or did not see a `minSdk` declared after the string.
- **`flui-cli`**: `flui create` refuses the names `flui`, `build`, `deps`, `examples` and `incremental`.
  Cargo builds no program of the last four, and the first is the framework's own crate, so the
  project was created and could never compile.
- **`flui-cli`**: the next steps of `flui create --path DIR` enter the directory the project is in.
- **`flui-cli`**: an Android build takes the release of the build-tools where a candidate of the same
  version (`36.0.0-rc5`) is installed beside it.
