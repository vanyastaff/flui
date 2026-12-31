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
        .env(LACKS, "xvfb, x11")
        .run(|| assert_eq!(Capability::X11.offered(None::<u8>), None));
    elsewhere("another named as missing")
        .env(ACTIONS, "true")
        .env(LACKS, "xvfb")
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
