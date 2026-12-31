//! Main-thread public owner contracts with a private portal for every case.

#[cfg(target_os = "linux")]
use flui_native::testing::app;
#[cfg(target_os = "linux")]
#[path = "support/linux_preferences.rs"]
mod fixture;

/// The code a process ends with once the case it was started for came to its end.
#[cfg(target_os = "linux")]
const CASE_RAN: i32 = 86;

fn main() {
    #[cfg(target_os = "linux")]
    {
        let mut arguments = libtest_mimic::Arguments::from_args();
        arguments.test_threads = Some(1);
        let tests = fixture::linux::CASES
            .iter()
            .map(|&name| {
                libtest_mimic::Trial::test(name, move || {
                    if std::env::var_os("FLUI_PRIVATE_PORTAL_TEST_BUS").is_some() {
                        fixture::linux::run_case(name);
                        // A code of its own: a name that matches no case also ends with 0.
                        std::process::exit(CASE_RAN);
                    }
                    // Every case reads its languages from this environment.
                    let status = std::process::Command::new("dbus-run-session")
                        .arg(concat!(
                            "--config-file=",
                            env!("CARGO_MANIFEST_DIR"),
                            "/tests/support/private_bus.conf"
                        ))
                        .arg("--")
                        .arg(std::env::current_exe()?)
                        .args(["--exact", name, "--nocapture"])
                        .env("FLUI_PRIVATE_PORTAL_TEST_BUS", "1")
                        .env("LANG", "fr_CA.UTF-8")
                        .env("LANGUAGE", "fr_CA:en")
                        .env_remove("LC_ALL")
                        .env_remove("LC_MESSAGES")
                        .status()?;
                    if status.code() == Some(CASE_RAN) {
                        Ok(())
                    } else {
                        Err(format!("isolated portal case failed: {status}").into())
                    }
                })
            })
            .collect();
        libtest_mimic::run(&arguments, tests).exit();
    }
}
