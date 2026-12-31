//! What a test does without what it needs from the machine: `testing::capability`.

use flui_foundation::panic::catch;
use flui_foundation::testing::capability::Capability;
use flui_foundation::testing::child::{self, Child};

const ACTIONS: &str = "GITHUB_ACTIONS";
const LACKS: &str = "FLUI_LACKS";

/// A child on a machine outside GitHub Actions whose environment names nothing missing.
fn elsewhere(case: &str) -> Child {
    child::of_this_test()
        .case(case)
        .env_remove(ACTIONS)
        .env_remove(LACKS)
}

fn refusal(found: Option<u8>) -> String {
    let failure = catch(|| Capability::X11.offered(found)).expect_err("the test fails");
    failure.text().expect("it says why").to_owned()
}

#[test]
fn a_test_ends_early_only_where_the_machine_may_lack_what_it_needs() {
    elsewhere("found").run(|| assert_eq!(Capability::X11.offered(Some(7)), Some(7)));
    elsewhere("missing").run(|| assert_eq!(Capability::X11.offered(None::<u8>), None));

    elsewhere("found on actions")
        .env(ACTIONS, "true")
        .run(|| assert_eq!(Capability::X11.offered(Some(7)), Some(7)));
    elsewhere("missing on actions")
        .env(ACTIONS, "true")
        .run(|| assert!(refusal(None).contains("`x11`"), "it names what to add"));

    elsewhere("named as missing")
        .env(ACTIONS, "true")
        .env(LACKS, "Xvfb, x11")
        .run(|| assert_eq!(Capability::X11.offered(None::<u8>), None));
    elsewhere("another named as missing")
        .env(ACTIONS, "true")
        .env(LACKS, "Xvfb")
        .run(|| assert!(refusal(None).contains("`x11`")));
    elsewhere("named and found")
        .env(ACTIONS, "true")
        .env(LACKS, "x11")
        .run(|| assert_eq!(Capability::X11.offered(Some(7)), Some(7)));
}

/// A name misspelt would leave the job red with no sign why, or a later rename a check off.
#[test]
fn a_job_names_only_capabilities_there_are() {
    elsewhere("unknown")
        .env(LACKS, "x12")
        .run(|| assert!(refusal(Some(7)).contains("x12")));
    #[cfg(unix)]
    elsewhere("not text")
        .env(
            LACKS,
            <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"x11,\xff"),
        )
        .run(|| assert!(refusal(Some(7)).contains(LACKS)));
    for known in Capability::ALL {
        elsewhere(known.name())
            .env(LACKS, known.name())
            .run(|| assert_eq!(Capability::X11.offered(Some(7)), Some(7)));
    }
}

#[test]
fn an_attempt_that_failed_says_why() {
    elsewhere("on actions").env(ACTIONS, "true").run(|| {
        let failure = catch(|| Capability::Gpu.tried(Err::<(), _>("no adapter answers")))
            .expect_err("the test fails");
        let text = failure.text().expect("it says why");
        assert!(
            text.contains("`gpu`") && text.contains("no adapter answers"),
            "{text}"
        );
    });
}

/// A program is looked for by the name a job gives it.
#[cfg(unix)]
#[test]
fn a_program_that_does_not_start_is_missing() {
    let bin = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("capability");
    std::fs::create_dir_all(&bin).expect("a directory");
    // The children come here too, and find it made.
    match std::os::unix::fs::symlink("/usr/bin/true", bin.join("weston")) {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        made => made.expect("a program"),
    }
    elsewhere("on a path with one of the two")
        .env("PATH", &bin)
        .run(|| {
            assert!(Capability::Weston.starts());
            assert!(!Capability::Sway.starts());
        });
}

/// A capability whose name starts nothing is refused, not found missing.
#[test]
fn a_capability_that_is_no_program_is_not_started() {
    let refused = catch(|| Capability::AtSpi.starts()).expect_err("it is no program");
    let said = refused.text().expect("it has a text");
    assert_eq!(said, "BUG: `at-spi` is no program to start");
}
