//! What the end of a test asks of its connection (ADR-0400 §7), and how each answer is judged:
//! one rule for every connection that can make the check.

use std::time::Duration;

use super::{CallError, Connection};
use crate::audit::{AuditParams, AuditReport, AuditRule};
use crate::method::AuditScreen;
use crate::report::{Check, Outcome, UnpassedCheck};
use crate::wait::{Condition, UnsettledCause, WaitEnd, WaitOutcome};

/// How long the end of a test holds out for the application to settle.
pub const SETTLE_LIMIT: Duration = Duration::from_secs(5);

/// The checks a test's end asks of its connection (ADR-0400 §7). The default asks them all, with
/// the audit of [`EndChecks::RULES`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct EndChecks {
    /// Settle the window first, within the settle bound.
    pub settle: bool,
    /// Audit the settled frame by these rules; none audits nothing.
    pub audit: Vec<AuditRule>,
    /// The findings the test leaves on its screen on purpose: each rule is run, what it finds is
    /// passed over, and one that finds nothing fails, so an expectation does not outlive its cause.
    pub expected: Vec<ExpectedFinding>,
    /// Hold what the settled window published for assistive technology to its render tree as it
    /// stands: a render object that changed what it says or where it stands, and marked nothing, is
    /// named. A window that runs no frame at the end, being hidden, is not read.
    pub semantics: bool,
    /// Check that every value the test dropped was dropped.
    pub drop_ledger: bool,
    /// Check that nothing is left behind: no timer, ticker or background work, and once the root
    /// is unmounted no node in the window's element, render or semantics tree or in its retained
    /// scene, its root and the debug overlays' nodes aside (a window that runs no frame at the
    /// end, being hidden, assembles no semantics and retires no scene, so neither is read).
    pub left_behind: bool,
}

/// A finding a test leaves on its last frame on purpose ([`EndChecks::expected`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExpectedFinding {
    /// The rule that finds it.
    pub rule: AuditRule,
    /// Why the screen breaks the rule, for whoever reads the failure once it no longer does.
    pub reason: String,
}

impl Default for EndChecks {
    fn default() -> Self {
        Self {
            settle: true,
            audit: Self::RULES.to_vec(),
            expected: Vec::new(),
            semantics: true,
            drop_ledger: true,
            left_behind: true,
        }
    }
}

impl EndChecks {
    /// The rules every test's last frame is held to: a control has a name and can be reached, by the
    /// keyboard too, in the order the screen is read, content has its room, a cut text says that it is
    /// cut, the label of a control stands in the middle of its height, a gesture has another way (ADR-0596), two
    /// controls side by side do not share a name nor cover each other, and what lines up does so whole.
    /// Each is as a rule a defect on any platform and in any theme, so a test that leaves one on its screen
    /// on purpose says so ([`EndChecks::expect_finding`]).
    pub const RULES: &'static [AuditRule] = &[
        AuditRule::Unnamed,
        AuditRule::ContentOverflow,
        AuditRule::TextCut,
        AuditRule::Unreachable,
        AuditRule::NoKeyboard,
        AuditRule::FocusOrder,
        AuditRule::OffCentre,
        AuditRule::NoAlternative,
        AuditRule::SameName,
        AuditRule::Covered,
        AuditRule::NearMiss,
    ];

    /// No check: the connection only releases what it holds.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            settle: false,
            audit: Vec::new(),
            expected: Vec::new(),
            semantics: false,
            drop_ledger: false,
            left_behind: false,
        }
    }

    /// With the settle asked for or not.
    #[must_use]
    pub const fn settle(mut self, settle: bool) -> Self {
        self.settle = settle;
        self
    }

    /// Auditing by `rules`.
    #[must_use]
    pub fn audit(mut self, rules: Vec<AuditRule>) -> Self {
        self.audit = rules;
        self
    }

    /// Expecting `rule` to find something, for `reason` ([`Self::expected`]).
    #[must_use]
    pub fn expect_finding(mut self, rule: AuditRule, reason: impl Into<String>) -> Self {
        self.expected.push(ExpectedFinding {
            rule,
            reason: reason.into(),
        });
        self
    }

    /// With the published semantics held to the render tree or not.
    #[must_use]
    pub const fn semantics(mut self, check: bool) -> Self {
        self.semantics = check;
        self
    }

    /// With the drop ledger checked or not.
    #[must_use]
    pub const fn drop_ledger(mut self, check: bool) -> Self {
        self.drop_ledger = check;
        self
    }

    /// With what is left behind checked or not.
    #[must_use]
    pub const fn left_behind(mut self, check: bool) -> Self {
        self.left_behind = check;
        self
    }

    /// Wait for the window to settle, within [`SETTLE_LIMIT`], when that is asked for: the
    /// `settle` check, unless it passed.
    pub fn settled(&self, connection: &mut impl Connection) -> Option<UnpassedCheck> {
        self.settle
            .then(|| connection.wait(&Condition::Settled, SETTLE_LIMIT))
            .and_then(|waited| Self::judge_settle(&waited))
    }

    /// The `settle` check of a wait for settledness that ended as `waited`, unless it passed: a
    /// wait that failed fails the check with its error, and one that ended other than
    /// [`WaitEnd::Satisfied`] fails it naming each cause still listed.
    #[must_use]
    pub fn judge_settle(waited: &Result<WaitOutcome, CallError>) -> Option<UnpassedCheck> {
        let check = match waited {
            Err(error) => Check::new("settle", Outcome::of_failure(error)),
            Ok(outcome) if outcome.end != WaitEnd::Satisfied => Check::new(
                "settle",
                Outcome::Failed {
                    reason: format!("the application did not settle within {SETTLE_LIMIT:?}"),
                },
            )
            .causes(&outcome.unsettled),
            Ok(_) => return None,
        };
        UnpassedCheck::try_from_check(check)
    }

    /// Audit the window's frame by the rules asked for and the ones expected to find something:
    /// each finding of a rule not expected to fails the `audit` check, an expected one that is
    /// missing fails its own, and a rule that cannot run is cannot-verify, never a pass. No rule
    /// asks nothing.
    pub fn audited(&self, connection: &mut impl Connection) -> Vec<UnpassedCheck> {
        let mut rules = self.audit.clone();
        for expected in &self.expected {
            if !rules.contains(&expected.rule) {
                rules.push(expected.rule);
            }
        }
        if rules.is_empty() {
            return Vec::new();
        }
        let answered = connection.window().and_then(|window| {
            let mut params = AuditParams::new(window);
            params.rules = rules;
            connection.call::<AuditScreen>(params)
        });
        match answered {
            Ok(report) => self.judge_audit(&report),
            Err(error) => {
                let check = Check::new("audit", Outcome::of_failure(&error));
                UnpassedCheck::try_from_check(check).into_iter().collect()
            }
        }
    }

    /// The checks `report` leaves unpassed, as [`Self::audited`] says.
    #[must_use]
    pub fn judge_audit(&self, report: &AuditReport) -> Vec<UnpassedCheck> {
        let failed = |name: String, reason: String| Check::new(name, Outcome::Failed { reason });
        let is_expected = |rule| self.expected.iter().any(|expected| expected.rule == rule);
        let unexpected: Vec<_> = report
            .findings
            .iter()
            .filter(|finding| !is_expected(finding.rule))
            .collect();
        let mut unpassed = Vec::new();
        if !unexpected.is_empty() {
            let check = failed(
                "audit".to_owned(),
                format!("{} element(s) break a rule of the screen", unexpected.len()),
            );
            let check = unexpected.iter().fold(check, |check, finding| {
                check.evidence(format!(
                    "{:?} at {}: {}",
                    finding.rule, finding.node, finding.detail
                ))
            });
            unpassed.extend(UnpassedCheck::try_from_check(check));
        } else if report.truncated > 0 {
            unpassed.push(UnpassedCheck::cannot_verify(
                "audit".to_owned(),
                format!(
                    "{} finding(s) past the most a report lists may be of a rule nobody expects \
                     to find something",
                    report.truncated
                ),
                None,
            ));
        }
        for expected in &self.expected {
            let found = report
                .findings
                .iter()
                .any(|finding| finding.rule == expected.rule);
            if !found && report.truncated == 0 && report.checked.contains(&expected.rule) {
                unpassed.extend(UnpassedCheck::try_from_check(failed(
                    format!("audit {:?}", expected.rule),
                    format!(
                        "the test expects a finding (\"{}\"), and the screen breaks no such rule",
                        expected.reason
                    ),
                )));
            }
        }
        unpassed.extend(report.not_checked.iter().map(|skipped| {
            UnpassedCheck::cannot_verify(
                format!("audit {:?}", skipped.rule),
                skipped.reason.clone(),
                None,
            )
        }));
        unpassed.extend(report.text_scales_not_checked.iter().map(|skipped| {
            UnpassedCheck::cannot_verify(
                format!("audit at text scale {}", skipped.scale),
                skipped.reason.clone(),
                None,
            )
        }));
        unpassed
    }
}

impl Check {
    /// With each of `causes`, what keeps the application busy, as its evidence.
    #[must_use]
    pub fn causes<'a>(mut self, causes: impl IntoIterator<Item = &'a UnsettledCause>) -> Self {
        for cause in causes {
            self = self.evidence(format!(
                "{:?}, cleared by {:?}{}",
                cause.reason,
                cause.cleared_by,
                cause
                    .window
                    .map_or_else(String::new, |window| format!(" in {window}"))
            ));
        }
        self
    }
}
