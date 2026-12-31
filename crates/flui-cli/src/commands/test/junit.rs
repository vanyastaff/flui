//! The run as JUnit's XML, the form in which CI services take the tests of any language.
//!
//! The form has no standard. What Jenkins, GitLab and GitHub's reporters all read is written, as
//! `cargo nextest` writes it: a suite per program, a case per test with the seconds it took, and in a
//! failed one what it printed. A reference that this machine could not verify is a property of its test,
//! `flui.unverified`: a CI service would show the test as one that verified it.

use std::fmt::Write as _;
use std::io;
use std::path::Path;
use std::time::Duration;

use super::harness_report::{Case, Failure, Outcome, Target};
use crate::error::CliError;

/// The report of one run, in the order its tests ended.
#[derive(Debug, Default)]
pub(super) struct JunitReport {
    suites: Vec<Suite>,
}

/// The tests of a program.
#[derive(Debug)]
struct Suite {
    target: Target,
    cases: Vec<(Case, Option<Failure>)>,
}

impl JunitReport {
    pub(super) fn case(&mut self, case: &Case) {
        let suite = self.suites.iter().position(|of| of.target == case.target);
        let at = suite.unwrap_or_else(|| {
            self.suites.push(Suite {
                target: case.target.clone(),
                cases: Vec::new(),
            });
            self.suites.len() - 1
        });
        self.suites[at].cases.push((case.clone(), None));
    }

    /// What the test of a case that was told printed.
    pub(super) fn failure(&mut self, failure: &Failure) {
        let cases = self
            .suites
            .iter_mut()
            .filter(|suite| suite.target == failure.target)
            .flat_map(|suite| &mut suite.cases);
        if let Some((_, printed)) = cases
            .rev()
            .find(|(case, printed)| printed.is_none() && case.name == failure.name)
        {
            *printed = Some(failure.clone());
        }
    }

    /// Writes the report of a run that `took` so long to `file`, whose directory is made. A run
    /// that `failed` through no test, or was stopped, is reported as an error: a
    /// CI service takes a report without one for a pass.
    pub(super) fn write(
        &self,
        file: &Path,
        took: Duration,
        failed: Option<&CliError>,
    ) -> io::Result<()> {
        if let Some(directory) = file.parent() {
            std::fs::create_dir_all(directory)?;
        }
        std::fs::write(file, self.xml(took, failed))
    }

    fn xml(&self, took: Duration, failed: Option<&CliError>) -> String {
        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        let all = || self.suites.iter().flat_map(|suite| &suite.cases);
        let is_told = all().any(|(case, _)| case.outcome.is_failure());
        let error = failed.filter(|error| !is_told || matches!(error, CliError::Interrupted));
        let _ = writeln!(
            xml,
            "<testsuites name=\"flui test\" {} time=\"{:.3}\">",
            counts(all(), error.is_some()),
            took.as_secs_f64()
        );
        if let Some(error) = error {
            let message = crate::format_error_chain(error);
            let _ = writeln!(
                xml,
                "  <testsuite name=\"flui test\" {}>\n    \
                 <testcase name=\"the run\" classname=\"flui test\">\n      \
                 <error type=\"error\" message=\"{}\"/>\n    </testcase>\n  </testsuite>",
                counts([].into_iter(), true),
                Text(&message)
            );
        }
        for Suite { target, cases } in &self.suites {
            let took: u64 = cases.iter().filter_map(|(case, _)| case.duration_ms).sum();
            let suite = Text(&target.to_string()).to_string();
            let _ = writeln!(
                xml,
                "  <testsuite name=\"{suite}\" {} time=\"{}\">",
                counts(cases.iter(), false),
                seconds(took)
            );
            for (case, printed) in cases {
                write_case(&mut xml, &suite, case, printed.as_ref());
            }
            xml.push_str("  </testsuite>\n");
        }
        xml.push_str("</testsuites>\n");
        xml
    }
}

/// How many `cases` there are, and how many ended each way, as attributes. The error of a run is
/// a case beside them.
fn counts<'a>(
    cases: impl Iterator<Item = &'a (Case, Option<Failure>)>,
    with_error: bool,
) -> String {
    let errors = u64::from(with_error);
    let (mut tests, mut failures, mut skipped) = (errors, 0, 0);
    for (case, _) in cases {
        tests += 1;
        failures += u64::from(case.outcome.is_failure());
        skipped += u64::from(case.outcome == Outcome::Ignored);
    }
    format!("tests=\"{tests}\" failures=\"{failures}\" errors=\"{errors}\" skipped=\"{skipped}\"")
}

fn write_case(xml: &mut String, suite: &str, case: &Case, printed: Option<&Failure>) {
    let name = Text(&case.name);
    let _ = write!(
        xml,
        "    <testcase name=\"{name}\" classname=\"{suite}\" time=\"{}\"",
        seconds(case.duration_ms.unwrap_or_default())
    );
    let mut within = String::new();
    if !case.unverified.is_empty() {
        within.push_str("      <properties>\n");
        for reference in &case.unverified {
            let reference = reference.to_string_lossy();
            let _ = writeln!(
                within,
                "        <property name=\"flui.unverified\" value=\"{}\"/>",
                Text(&reference)
            );
        }
        within.push_str("      </properties>\n");
    }
    match case.outcome {
        Outcome::Passed => {
            if let Some(attempts) = case.attempts {
                let _ = writeln!(
                    within,
                    "      <flakyFailure type=\"failure\" message=\"passed on attempt {attempts}\"/>"
                );
            }
        }
        Outcome::Ignored => {
            let reason = Text(case.reason.as_deref().unwrap_or_default());
            let _ = writeln!(within, "      <skipped message=\"{reason}\"/>");
        }
        Outcome::Failed | Outcome::TimedOut => {
            let kind = if case.outcome == Outcome::TimedOut {
                "timeout"
            } else {
                "failure"
            };
            let output = printed.map_or("", |failure| failure.output.as_str());
            let message = Text(why(output)).to_string();
            let _ = writeln!(
                within,
                "      <failure type=\"{kind}\" message=\"{message}\">{}</failure>",
                Text(output)
            );
        }
    }
    if within.is_empty() {
        xml.push_str("/>\n");
    } else {
        let _ = write!(xml, ">\n{within}    </testcase>\n");
    }
}

fn seconds(millis: u64) -> String {
    format!("{:.3}", Duration::from_millis(millis).as_secs_f64())
}

/// The line of `output` that says why a test failed: the panic's message, which follows the line
/// that names its place, or else the first line.
fn why(output: &str) -> &str {
    let mut lines = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let first = lines.clone().next().unwrap_or_default();
    lines
        .by_ref()
        .find(|line| line.starts_with("thread '") && line.contains("panicked at "))
        .and_then(|_| lines.next())
        .unwrap_or(first)
}

/// A text as XML holds it, in an attribute or between tags.
#[derive(Debug, Clone, Copy)]
struct Text<'a>(&'a str);

impl std::fmt::Display for Text<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for character in console::strip_ansi_codes(self.0).chars() {
            match character {
                '&' => f.write_str("&amp;")?,
                '<' => f.write_str("&lt;")?,
                '>' => f.write_str("&gt;")?,
                '"' => f.write_str("&quot;")?,
                '\t' | '\n' => f.write_char(character)?,
                '\r' => {}
                // XML 1.0 holds no other control character, escaped or not, nor these two.
                '\u{0}'..'\u{20}' | '\u{fffe}' | '\u{ffff}' => f.write_char('\u{fffd}')?,
                character => f.write_char(character)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Text, why};

    #[test]
    fn a_text_is_what_xml_may_hold() {
        for (text, held) in [
            (
                "a < b && c > \"d\"",
                "a &lt; b &amp;&amp; c &gt; &quot;d&quot;",
            ),
            ("\u{1b}[31mred\u{1b}[0m\tline\n", "red\tline\n"),
            ("nul \u{0} bell \u{7}", "nul \u{fffd} bell \u{fffd}"),
        ] {
            assert_eq!(Text(text).to_string(), held);
        }
    }

    #[test]
    fn a_failure_is_told_by_its_panics_message() {
        for (output, line) in [
            (
                "said before\nthread 'a' panicked at src/lib.rs:3:5:\nleft != right\nnote: run",
                "left != right",
            ),
            (
                "\nits process ended early: signal: 6\n",
                "its process ended early: signal: 6",
            ),
            ("", ""),
        ] {
            assert_eq!(why(output), line, "{output}");
        }
    }
}
