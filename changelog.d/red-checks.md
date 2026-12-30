### Added

- `cargo run -p red-checks` breaks the code as a test's `Red-check:` diff says and fails when the
  test does not notice. The tests of every crate but `flui-engine` name their breaks this way, and a
  test there that names one in words alone is refused. The breaks of a package are built once, each
  behind a switch, so most cost a second and not a build. `--since <commit>` tries the breaks a
  branch wrote, and `tools/preflight.sh` runs that. A diff that opens as ` ```diff windows ` is
  tried on that system alone.
