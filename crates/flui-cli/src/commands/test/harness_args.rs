//! What a run is given for the standard harness: the filter and what follows `--`.
//!
//! The harness of one test's process cannot answer most of it, so the run does: it chooses the
//! tests, how many run at once and what of their output is shown. A flag it does not know goes to
//! each test's process.

use std::num::NonZeroUsize;

/// The arguments of a run for the harness, by who answers each.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct HarnessArgs {
    /// All of them, as given: what a program without the standard harness takes.
    pub(super) all: Vec<String>,
    /// The names of tests, or parts of them.
    pub(super) names: Vec<String>,
    /// Those that choose tests: what a program that lists its tests takes.
    pub(super) choosing: Vec<String>,
    /// Those the process of each test takes.
    pub(super) passed_on: Vec<String>,
    /// What a harness that runs whole takes besides names: neither its thread count nor what would
    /// change the form of its report.
    pub(super) flags: Vec<String>,
    /// The tests an attribute ignores are run.
    pub(super) takes_ignored: bool,
    /// The tests write to the terminal.
    pub(super) shows_output: bool,
    /// What the tests that passed printed is shown.
    pub(super) shows_passed_output: bool,
    /// How many tests run at once.
    pub(super) threads: Option<NonZeroUsize>,
    /// The harness is asked for its list or its help, and no test is run.
    pub(super) asks: bool,
}

impl HarnessArgs {
    /// The arguments `filter` and those `after_separator`, or why the harness would refuse them.
    pub(super) fn try_of(filter: Option<&str>, after_separator: &[String]) -> Result<Self, String> {
        let all: Vec<String> = filter
            .map(str::to_owned)
            .into_iter()
            .chain(after_separator.iter().cloned())
            .collect();
        let mut args = Self::default();
        let mut given = all.iter();
        while let Some(argument) = given.next() {
            if !argument.starts_with('-') {
                args.names.push(argument.clone());
                args.choosing.push(argument.clone());
                continue;
            }
            let (flag, value) = match argument.split_once('=') {
                Some((flag, value)) => (flag, Some(value.to_owned())),
                None => (argument.as_str(), None),
            };
            let mut value = || {
                value
                    .clone()
                    .or_else(|| given.next().cloned())
                    .ok_or_else(|| format!("`{flag}` of the test harness takes a value"))
            };
            match flag {
                "--exact" | "--test" | "--exclude-should-panic" => {
                    args.choosing.push(argument.clone());
                    args.flags.push(argument.clone());
                }
                "--bench" => {
                    args.choosing.push(argument.clone());
                    args.flags.push(argument.clone());
                    args.passed_on.push(argument.clone());
                }
                "--ignored" | "--include-ignored" => {
                    args.takes_ignored = true;
                    args.choosing.push(argument.clone());
                    args.flags.push(argument.clone());
                }
                "--skip" => {
                    let skipped = [flag.to_owned(), value()?];
                    args.choosing.extend(skipped.iter().cloned());
                    args.flags.extend(skipped);
                }
                "--nocapture" | "--no-capture" => {
                    args.shows_output = true;
                    args.flags.push(argument.clone());
                }
                "--show-output" => {
                    args.shows_passed_output = true;
                    args.flags.push(argument.clone());
                }
                "--test-threads" => {
                    let count = value()?;
                    args.threads = Some(count.parse().map_err(|_| {
                        format!("`{flag}` of the test harness takes a count above 0, not `{count}`")
                    })?);
                }
                "--list" | "--help" | "-h" => args.asks = true,
                // The run has a report and an order of its own.
                "-q" | "--quiet" | "--shuffle" => {}
                "--format" | "--color" | "--logfile" | "--shuffle-seed" => {
                    value()?;
                }
                // It allows the others, wherever they go.
                "-Z" => args.allow(&[flag.to_owned(), value()?]),
                _ if flag.starts_with("-Z") => args.allow(std::slice::from_ref(argument)),
                _ => {
                    args.passed_on.push(argument.clone());
                    args.flags.push(argument.clone());
                }
            }
        }
        args.all = all;
        Ok(args)
    }

    /// Takes `unstable`, which allows other flags.
    fn allow(&mut self, unstable: &[String]) {
        for taker in [&mut self.choosing, &mut self.passed_on, &mut self.flags] {
            taker.extend_from_slice(unstable);
        }
    }

    /// What a harness that runs the tests of `names` whole takes, `at_once` of them at a time.
    pub(super) fn whole(
        &self,
        names: impl IntoIterator<Item = String>,
        at_once: Option<NonZeroUsize>,
    ) -> Vec<String> {
        names
            .into_iter()
            .chain(self.flags.iter().cloned())
            .chain(at_once.map(|count| format!("--test-threads={count}")))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::HarnessArgs;

    fn owned(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|&text| text.to_owned()).collect()
    }

    fn read(given: &[&str]) -> HarnessArgs {
        HarnessArgs::try_of(None, &owned(given)).expect("arguments the harness takes")
    }

    /// Each argument reaches who answers it: the list, the processes of the tests, a harness that
    /// runs whole, or the run alone.
    #[test]
    fn each_argument_goes_to_who_answers_it() {
        for (given, names, choosing, passed_on, flags) in [
            (
                &["a", "--exact"][..],
                &["a"][..],
                &["a", "--exact"][..],
                &[][..],
                &["--exact"][..],
            ),
            (
                &["--skip", "a", "b"],
                &["b"],
                &["--skip", "a", "b"],
                &[],
                &["--skip", "a"],
            ),
            (&["--skip=a"], &[], &["--skip", "a"], &[], &["--skip", "a"]),
            (
                &["--format", "pretty", "--color=never", "-q"],
                &[],
                &[],
                &[],
                &[],
            ),
            (
                &["--logfile", "a", "--test-threads", "2"],
                &[],
                &[],
                &[],
                &[],
            ),
            (&["--nocapture"], &[], &[], &[], &["--nocapture"]),
            (
                &["-Z", "unstable-options", "--report-time"],
                &[],
                &["-Z", "unstable-options"],
                &["-Z", "unstable-options", "--report-time"],
                &["-Z", "unstable-options", "--report-time"],
            ),
            (
                &["-Zunstable-options", "--exclude-should-panic"],
                &[],
                &["-Zunstable-options", "--exclude-should-panic"],
                &["-Zunstable-options"],
                &["-Zunstable-options", "--exclude-should-panic"],
            ),
        ] {
            let args = read(given);
            assert_eq!(args.names, names, "{given:?}");
            assert_eq!(args.choosing, choosing, "{given:?}");
            assert_eq!(args.passed_on, passed_on, "{given:?}");
            assert_eq!(args.flags, flags, "{given:?}");
            assert_eq!(args.all, given, "{given:?}");
        }
    }

    #[test]
    fn a_flag_the_run_answers_is_read() {
        let named = HarnessArgs::try_of(Some("a"), &owned(&["b"])).expect("two names");
        assert_eq!(named.names, ["a", "b"]);
        assert!(read(&["--ignored"]).takes_ignored && read(&["--include-ignored"]).takes_ignored);
        assert!(read(&["--nocapture"]).shows_output && read(&["--no-capture"]).shows_output);
        assert!(read(&["--show-output"]).shows_passed_output);
        assert!(
            ["--list", "--help", "-h"]
                .iter()
                .all(|flag| read(&[flag]).asks)
        );
        for given in [&["--test-threads", "3"][..], &["--test-threads=3"]] {
            let args = read(given);
            assert_eq!(args.threads.map(usize::from), Some(3), "{given:?}");
            let whole = args.whole(["a".to_owned()], args.threads);
            assert_eq!(whole, ["a", "--test-threads=3"]);
        }
    }

    /// What the harness would refuse is refused before anything is built.
    #[test]
    fn a_flag_without_its_value_is_refused() {
        for given in [
            &["--skip"][..],
            &["--test-threads"],
            &["--test-threads=0"],
            &["--test-threads", "many"],
            &["--format"],
            &["-Z"],
        ] {
            let read = HarnessArgs::try_of(None, &owned(given));
            assert!(read.is_err(), "{given:?}: {read:?}");
        }
    }
}
