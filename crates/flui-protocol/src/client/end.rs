//! What the end of a test asks of its connection (ADR-0400 §7), and how each answer is judged:
//! one rule for every connection that can make the check.

use std::time::Duration;

use super::{CallError, Connection};
use crate::audit::{AuditParams, AuditRule};
use crate::method::AuditAccessibility;
use crate::report::{Check, Outcome, UnpassedCheck};
use crate::wait::{Condition, UnsettledCause, WaitEnd, WaitOutcome};

/// How long the end of a test holds out for the application to settle.
pub const SETTLE_LIMIT: Duration = Duration::from_secs(5);

/// The checks a test's end asks of its connection (ADR-0400 §7). The default asks them all, with
/// the audit of [`AuditRule::Unnamed`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct EndChecks {
    /// Settle the window first, within the settle bound.
    pub settle: bool,
    /// Audit the settled frame by these rules; none audits nothing.
    pub audit: Vec<AuditRule>,
    /// Check that every value the test dropped was dropped.
    pub drop_ledger: bool,
    /// Check that nothing is left behind: no timer, ticker or background work, and once the root
    /// is unmounted no node in the window's element, render or semantics tree or in its retained
    /// scene, its root and the debug overlays' nodes aside (a window that runs no frame at the
    /// end, being hidden, assembles no semantics and retires no scene, so neither is read).
    pub left_behind: bool,
}

impl Default for EndChecks {
    fn default() -> Self {
        Self {
            settle: true,
            audit: vec![AuditRule::Unnamed],
            drop_ledger: true,
            left_behind: true,
        }
    }
}

impl EndChecks {
    /// No check: the connection only releases what it holds.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            settle: false,
            audit: Vec::new(),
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

    /// Audit the window's frame by the rules asked for: each finding fails the `audit` check, and
    /// a rule that cannot run is cannot-verify, never a pass. No rule asks nothing.
    pub fn audited(&self, connection: &mut impl Connection) -> Vec<UnpassedCheck> {
        if self.audit.is_empty() {
            return Vec::new();
        }
        let answered = connection.window().and_then(|window| {
            let mut params = AuditParams::new(window);
            params.rules.clone_from(&self.audit);
            connection.call::<AuditAccessibility>(params)
        });
        let report = match answered {
            Ok(report) => report,
            Err(error) => {
                let check = Check::new("audit", Outcome::of_failure(&error));
                return UnpassedCheck::try_from_check(check).into_iter().collect();
            }
        };
        let mut unpassed = Vec::new();
        if !report.findings.is_empty() {
            let mut check = Check::new(
                "audit",
                Outcome::Failed {
                    reason: format!(
                        "{} element(s) break an accessibility rule",
                        report.findings.len()
                    ),
                },
            );
            for finding in &report.findings {
                check = check.evidence(format!(
                    "{:?} at {}: {}",
                    finding.rule, finding.node, finding.detail
                ));
            }
            unpassed.extend(UnpassedCheck::try_from_check(check));
        }
        unpassed.extend(report.not_checked.iter().map(|skipped| {
            UnpassedCheck::cannot_verify(
                format!("audit {:?}", skipped.rule),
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
