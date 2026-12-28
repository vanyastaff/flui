use std::path::Path;
use std::str::FromStr as _;

use cargo_platform::Cfg;

use super::{CargoRustflags, RustflagsSource, release_rustflags, rustflags_source};

const TRIPLE: &str = "x86_64-unknown-linux-gnu";

fn table(text: &str) -> toml::Table {
    text.parse().expect("a fixture configuration")
}

fn linux_cfgs() -> Vec<Cfg> {
    ["unix", "target_os=\"linux\"", "target_arch=\"x86_64\""]
        .into_iter()
        .map(|cfg| Cfg::from_str(cfg).expect("a fixture cfg"))
        .collect()
}

/// One way an author gives rustflags, and the source cargo reads for it.
struct SourceCase {
    label: &'static str,
    vars: &'static [(&'static str, &'static str)],
    configs: Vec<toml::Table>,
    expected: RustflagsSource,
}

impl SourceCase {
    fn new(
        label: &'static str,
        vars: &'static [(&'static str, &'static str)],
        configs: Vec<toml::Table>,
        expected: RustflagsSource,
    ) -> Self {
        Self {
            label,
            vars,
            configs,
            expected,
        }
    }
}

/// The source cargo reads, for each way an author gives rustflags: the
/// variables before the files, a target's table before `build`, a
/// `cfg(…)` table only where it matches the target.
#[test]
fn the_rustflags_source_is_the_one_cargo_reads() {
    let target_file = table(&format!(
        "[target.{TRIPLE}]\nrustflags = [\"-Ctarget-cpu=native\"]\n"
    ));
    let cfg_linux =
        table("[target.'cfg(target_os = \"linux\")']\nrustflags = [\"-Cforce-frame-pointers\"]\n");
    let cfg_windows =
        table("[target.'cfg(windows)']\nrustflags = [\"-Ctarget-feature=+crt-static\"]\n");
    let linker_only = table(&format!("[target.{TRIPLE}]\nlinker = \"clang\"\n"));
    let build = table("[build]\nrustflags = [\"-Cdebuginfo=1\"]\n");
    let target = RustflagsSource::Target(TRIPLE.into());
    let cases = [
        SourceCase::new("nothing", &[], vec![], RustflagsSource::Build),
        SourceCase::new(
            "encoded over plain and files",
            &[
                ("CARGO_ENCODED_RUSTFLAGS", "-Ca\x1f-Cb"),
                ("RUSTFLAGS", "-Cc"),
            ],
            vec![target_file.clone()],
            RustflagsSource::Encoded("-Ca\x1f-Cb".into()),
        ),
        SourceCase::new(
            "an empty encoded variable is still the source",
            &[("CARGO_ENCODED_RUSTFLAGS", ""), ("RUSTFLAGS", "-Cc")],
            vec![],
            RustflagsSource::Encoded(String::new()),
        ),
        SourceCase::new(
            "plain over files",
            &[("RUSTFLAGS", "-Cc -Cd")],
            vec![target_file.clone()],
            RustflagsSource::Plain("-Cc -Cd".into()),
        ),
        SourceCase::new(
            "the target's variable",
            &[("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS", "-Ce")],
            vec![build.clone()],
            target.clone(),
        ),
        SourceCase::new(
            "the target's table over build",
            &[],
            vec![build.clone(), target_file],
            target.clone(),
        ),
        SourceCase::new(
            "a matching cfg table",
            &[],
            vec![cfg_linux, build.clone()],
            target,
        ),
        SourceCase::new(
            "a cfg table of another target",
            &[],
            vec![cfg_windows, build.clone()],
            RustflagsSource::Build,
        ),
        SourceCase::new(
            "a target table without rustflags",
            &[],
            vec![linker_only, build],
            RustflagsSource::Build,
        ),
        SourceCase::new(
            "a string in the nearest file replaces a farther one",
            &[],
            vec![
                table("[build]\nrustflags = \"-Ca  -Cb\"\n"),
                table("[build]\nrustflags = \"-Cfar\"\n"),
            ],
            RustflagsSource::Configured(vec!["-Ca".into(), "-Cb".into()]),
        ),
        SourceCase::new(
            "a string, then the variable",
            &[("CARGO_BUILD_RUSTFLAGS", "-Cvar")],
            vec![table("[build]\nrustflags = \"-Ca\"\n")],
            RustflagsSource::Configured(vec!["-Ca".into(), "-Cvar".into()]),
        ),
        SourceCase::new(
            "a target's string beside another table's arrays, farthest first",
            &[],
            vec![
                table(&format!(
                    "[target.{TRIPLE}]\nrustflags = \"-Ct\"\n[target.'cfg(unix)']\nrustflags = [\"-Cnear\"]\n"
                )),
                table("[target.'cfg(unix)']\nrustflags = [\"-Cfar\"]\n"),
            ],
            RustflagsSource::Configured(vec!["-Ct".into(), "-Cfar".into(), "-Cnear".into()]),
        ),
    ];
    let mut failures = Vec::new();
    for SourceCase {
        label,
        vars,
        configs,
        expected,
    } in cases
    {
        let found = RustflagsSource::of_build(
            TRIPLE,
            |name| {
                vars.iter()
                    .find(|(var, _)| *var == name)
                    .map(|(_, value)| (*value).to_owned())
            },
            &configs,
            || Ok(linux_cfgs()),
        )
        .expect("a source");
        if found != expected {
            failures.push(format!("{label}: {found:?}, expected {expected:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// rustc is asked for the target's cfgs only when a `cfg(…)` table needs
/// them: a build with none starts no `rustc`.
#[test]
fn the_target_cfgs_are_asked_only_for_a_cfg_table() {
    let source = RustflagsSource::of_build(
        TRIPLE,
        |_| None,
        &[table("[build]\nrustflags = [\"-Cdebuginfo=1\"]\n")],
        || panic!("no cfg table, so no rustc"),
    )
    .expect("a source");
    assert_eq!(source, RustflagsSource::Build);
}

/// Two flags a command adds, one of them holding a space.
const ADDED: [&str; 2] = ["-Cprofile-use=/home/me/code with space/p", "-Cb"];

fn added() -> Vec<String> {
    ADDED.map(str::to_owned).to_vec()
}

/// Added flags join the author's in the source cargo reads them from, after
/// them, and a path with a space stays one flag.
#[test]
fn added_flags_join_the_authors() {
    let encoded = |flags: &[&str]| CargoRustflags {
        args: Vec::new(),
        env: vec![("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"))],
    };
    let config = |key: &str| {
        let array = ADDED.map(|flag| format!("{flag:?}")).join(", ");
        CargoRustflags {
            args: vec!["--config".into(), format!("{key}=[{array}]")],
            env: Vec::new(),
        }
    };
    let cases = [
        (
            RustflagsSource::Encoded("-Ca\x1f-Cb=c d".into()),
            encoded(&["-Ca", "-Cb=c d", ADDED[0], ADDED[1]]),
        ),
        (RustflagsSource::Encoded(String::new()), encoded(&ADDED)),
        (
            RustflagsSource::Plain("  -Ca   -Cb ".into()),
            encoded(&["-Ca", "-Cb", ADDED[0], ADDED[1]]),
        ),
        (
            RustflagsSource::Target(TRIPLE.into()),
            config(&format!("target.\"{TRIPLE}\".rustflags")),
        ),
        (RustflagsSource::Build, config("build.rustflags")),
        (
            RustflagsSource::Configured(vec!["-Ca".into(), "-Cb".into()]),
            encoded(&["-Ca", "-Cb", ADDED[0], ADDED[1]]),
        ),
    ];
    let mut failures = Vec::new();
    for (source, expected) in cases {
        let found = source.joined(&added());
        if found != expected {
            failures.push(format!("{source:?}: {found:?}\n  expected {expected:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A `--config` value is TOML cargo parses back to the same flags, a
/// Windows path's backslashes included.
#[test]
fn a_config_value_parses_back_to_the_flags() {
    let windows = vec![r"-Cprofile-use=C:\Users\me\p".to_owned()];
    for flags in [added(), windows] {
        let CargoRustflags { args, .. } = RustflagsSource::Build.joined(&flags);
        let [flag, value] = args.as_slice() else {
            panic!("one --config: {args:?}");
        };
        assert_eq!(flag, "--config");
        let parsed: toml::Table = value.parse().expect("the value is TOML");
        let found: Vec<&str> = parsed["build"]["rustflags"]
            .as_array()
            .expect("an array")
            .iter()
            .map(|flag| flag.as_str().expect("a string"))
            .collect();
        assert_eq!(found, flags);
    }
}

/// No added flag gives cargo nothing: the author's stay where they are.
#[test]
fn no_added_flag_adds_nothing() {
    for source in [
        RustflagsSource::Encoded("-Ca".into()),
        RustflagsSource::Plain("-Ca".into()),
        RustflagsSource::Build,
    ] {
        assert_eq!(source.joined(&[]), CargoRustflags::default());
    }
}

/// A release build with no flag of its own leaves the author's flags to cargo
/// and only trims the paths.
#[test]
fn a_release_build_trims_paths_and_leaves_the_authors_flags() {
    let given = release_rustflags(Path::new("."), TRIPLE, &[]).expect("no source is read");
    assert_eq!(
        given,
        CargoRustflags {
            args: vec![
                "--config".into(),
                "profile.release.trim-paths=\"object\"".into(),
            ],
            env: Vec::new(),
        }
    );
}

/// A release build that adds flags of its own (`--pgo`) trims the paths beside
/// them. The flags travel by whichever source this process's environment names,
/// so the case holds with and without `RUSTFLAGS` set.
#[test]
fn a_release_build_with_flags_of_its_own_still_trims_paths() {
    let dir = Path::new(".");
    let joined = rustflags_source(dir, TRIPLE)
        .expect("a source")
        .joined(&added());
    let given = release_rustflags(dir, TRIPLE, &added()).expect("a source");
    let trim = ["--config", "profile.release.trim-paths=\"object\""];
    assert_eq!(given.env, joined.env);
    assert_eq!(
        given.args,
        [joined.args.as_slice(), &trim.map(str::to_owned)].concat()
    );
    assert_ne!(joined, CargoRustflags::default());
}
