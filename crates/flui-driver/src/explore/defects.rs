//! What is wrong with the screens an exploration comes by: `audit.screen` after each step the app was
//! waited for, and its findings told once for each kind.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use flui_protocol::audit::{AuditFinding, AuditParams, AuditRule, NotChecked, without_measures};
use flui_protocol::locator::Locator;
use flui_protocol::method::AuditScreen;
use flui_protocol::tree::ElementId;

use super::run::Run;
use super::screen::{Place, Shown};
use super::step::{Named, Step};
use crate::error::Result;

/// Something wrong with a screen that nothing failed on: what one rule says of the elements it finds,
/// told once however many screens show it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Defect {
    /// The rule broken.
    pub rule: AuditRule,
    /// What is wrong, as the first finding of the kind says it: the measures another element or screen has
    /// are not told.
    pub detail: String,
    /// The element of that finding; `None` where the app tells it from no other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element: Option<Locator>,
    /// The most elements one screen showed it on, of the findings an audit carries.
    pub elements: u32,
    /// The shortest way from a fresh start of the app to it that was walked: none where the app opens with it.
    pub steps: Vec<Step>,
    /// Whether these steps showed it in a start of the app of their own. False where they did not, or where the
    /// starts or the time for that were spent: then they are all the steps the search had taken when it saw it.
    pub is_seen_again: bool,
}

impl Defect {
    /// The element of the first finding, in words, such as `button "Save"`.
    #[must_use]
    pub fn named(&self) -> Option<String> {
        Some(Named(self.element.as_ref()?).to_string())
    }
}

impl fmt::Display for Defect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.rule.name())?;
        if let Some(element) = self.named() {
            write!(f, "{element}: ")?;
        }
        f.write_str(&self.detail)?;
        if self.elements > 1 {
            write!(f, " ({} elements)", self.elements)?;
        }
        if !self.is_seen_again {
            f.write_str(", these steps were not confirmed")?;
        }
        for (at, step) in self.steps.iter().enumerate() {
            write!(f, "\n    {}. {step}", at + 1)?;
        }
        Ok(())
    }
}

/// The defects of an exploration, in the order it came upon them.
#[derive(Default)]
pub(super) struct Defects {
    pub(super) found: Vec<Defect>,
    /// The screen each of `found` was seen on.
    seen_on: Vec<Place>,
    /// Where each kind is in `found`: a rule, and its wording without its measures.
    kinds: BTreeMap<(AuditRule, String), usize>,
    /// The audits the app answered.
    pub(super) audits: u32,
    /// The most findings one of them left out.
    pub(super) truncated: u32,
    /// The rules some audit did not carry through, each as the first of them says why.
    pub(super) not_checked: BTreeMap<AuditRule, NotChecked>,
}

impl Defects {
    /// Audits the screen `run` is on by `rules`. `path` led there from a fresh start of the app: to see
    /// the defect `sought` again, where one is, and the answer is whether it is there.
    ///
    /// An audit the app does not answer finds nothing: an app that is gone or hangs is found by the next
    /// step.
    ///
    /// # Errors
    ///
    /// The connection broke as an element was asked for its name.
    pub(super) fn look(
        &mut self,
        rules: &[AuditRule],
        run: &mut Run<'_, '_>,
        here: &Shown,
        path: &[Step],
        sought: Option<usize>,
    ) -> Result<bool> {
        let mut params = AuditParams::new(run.window());
        params.rules = rules.to_vec();
        let Ok(audit) = run.driver().call::<AuditScreen>(params) else {
            return Ok(false);
        };
        let mut is_there = false;
        self.audits += 1;
        self.truncated = self.truncated.max(audit.truncated);
        for skipped in audit.not_checked {
            self.not_checked.entry(skipped.rule).or_insert(skipped);
        }
        for (kind, (finding, elements)) in by_kind(audit.findings) {
            let known = self.kinds.get(&kind).copied();
            let is_sought = known.is_some() && known == sought;
            is_there |= is_sought;
            let most = known.map_or(0, |at| self.found[at].elements);
            if let Some(at) = known
                && !is_sought
                && self.found[at].steps.len() <= path.len()
            {
                self.found[at].elements = most.max(elements);
                continue;
            }
            // The element, the wording and the way are of one screen.
            let defect = Defect {
                rule: finding.rule,
                detail: finding.detail,
                element: super::locator(run, finding.node.element)?,
                elements: most.max(elements),
                steps: path.to_vec(),
                is_seen_again: path.is_empty() || sought.is_some(),
            };
            let on = here.place();
            if let Some(at) = known {
                (self.found[at], self.seen_on[at]) = (defect, on);
            } else {
                self.kinds.insert(kind, self.found.len());
                self.found.push(defect);
                self.seen_on.push(on);
            }
        }
        Ok(is_there)
    }

    /// The screen the way to the defect `nth` ends on.
    pub(super) fn seen_on(&self, nth: usize) -> Place {
        self.seen_on[nth]
    }
}

/// `findings` by their kind, each with the first of it and how many elements it is on.
fn by_kind(findings: Vec<AuditFinding>) -> BTreeMap<(AuditRule, String), (AuditFinding, u32)> {
    let mut kinds: BTreeMap<_, (AuditFinding, BTreeSet<ElementId>)> = BTreeMap::new();
    for finding in findings {
        let element = finding.node.element;
        let kind = (finding.rule, without_measures(&finding.detail));
        let (_, elements) = kinds
            .entry(kind)
            .or_insert_with(|| (finding, BTreeSet::new()));
        elements.insert(element);
    }
    let counted = |(finding, elements): (_, BTreeSet<_>)| {
        (finding, u32::try_from(elements.len()).unwrap_or(u32::MAX))
    };
    kinds
        .into_iter()
        .map(|(kind, found)| (kind, counted(found)))
        .collect()
}
