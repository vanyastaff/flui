//! What is wrong with the screens an exploration comes by: `audit.screen` after each step the app was
//! waited for, and its findings told once for each kind.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use flui_protocol::audit::{AuditFinding, AuditParams, AuditReport, AuditRule, without_measures};
use flui_protocol::emulation::TextScale;
use flui_protocol::locator::Locator;
use flui_protocol::method::AuditScreen;
use flui_protocol::tree::ElementId;

use super::run::RunningApp;
use super::screen::{Place, Screen, WindowView};
use super::step::{LocatorName, Step, text_scale_after};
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
    /// It ends in the step that sets the text to another size where only that [shows it](Self::text_scale).
    pub steps: Vec<Step>,
    /// Whether these steps showed it in a start of the app of their own. False where they did not, or where the
    /// starts or the time for that were spent: then they are all the steps the search had taken when it saw it.
    pub is_seen_again: bool,
    /// The size of the text it shows at, where the app as it is shows none of it
    /// ([`Explore::at_larger_text`](super::Explore::at_larger_text)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_scale: Option<TextScale>,
}

impl Defect {
    /// The element of the first finding, in words, such as `button "Save"`.
    #[must_use]
    pub fn named(&self) -> Option<String> {
        Some(LocatorName(self.element.as_ref()?).to_string())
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

/// What became of the audits of a search. With none answered, that no [`Defect`] is told says nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Audits {
    /// Those that judged the screen they were asked of.
    pub answered: u32,
    /// Those that did not: the app did not answer, or did not lay the window out with the text they were for.
    pub unanswered: u32,
    /// Why the first of those did not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why_unanswered: Option<String>,
    /// The most findings one of them counted and did not carry.
    #[serde(default)]
    pub truncated: u32,
    /// The rules that did not run in some of them, or not over all of a screen: that such a rule names no defect
    /// is not that there is none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_checked: Vec<UncheckedRule>,
}

/// A rule some of the [`Audits`] did not carry through.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct UncheckedRule {
    /// Which.
    pub rule: AuditRule,
    /// How many of them did not.
    pub audits: u32,
    /// Why the first of those did not.
    pub reason: String,
}

impl Audits {
    /// One that did not judge its screen, and `why`.
    pub(super) fn went_unanswered(&mut self, why: String) {
        self.unanswered += 1;
        self.why_unanswered.get_or_insert(why);
    }

    fn answered(&mut self, audit: &AuditReport) {
        self.answered += 1;
        self.truncated = self.truncated.max(audit.truncated);
        for skipped in &audit.not_checked {
            let mut known = self.not_checked.iter_mut();
            match known.find(|known| known.rule == skipped.rule) {
                Some(known) => known.audits += 1,
                None => self.not_checked.push(UncheckedRule {
                    rule: skipped.rule,
                    audits: 1,
                    reason: skipped.reason.clone(),
                }),
            }
        }
    }
}

/// The defects of an exploration, in the order it came upon them.
#[derive(Default)]
pub(super) struct Defects {
    pub(super) found: Vec<Defect>,
    /// The size of text the screens are audited at beside their own.
    larger_text: Option<TextScale>,
    /// The screen each of `found` was seen on.
    seen_on: Vec<Place>,
    /// Where each kind is in `found`: a rule, and its wording without its measures.
    kinds: BTreeMap<(AuditRule, String), usize>,
    /// The audits of the app as it is.
    pub(super) audits: Audits,
    /// Those with its text at another size.
    pub(super) at_larger_text: Audits,
    /// The screens that had one of those.
    laid_out_larger: BTreeSet<Screen>,
}

impl Defects {
    pub(super) fn with(larger_text: Option<TextScale>) -> Self {
        Self {
            larger_text,
            ..Self::default()
        }
    }

    /// Audits the screen `run` is on by `rules`, with its text at the size `path` left it. `path` led there from
    /// a fresh start of the app: to see the defect `sought` again, where one is, and the answer is whether it is
    /// there.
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
        run: &mut RunningApp<'_, '_>,
        here: &WindowView,
        path: &[Step],
        sought: Option<usize>,
    ) -> Result<bool> {
        // Any other size `path` leaves is the one the app was started with.
        let scale = text_scale_after(path).filter(|scale| self.larger_text == Some(*scale));
        let mut params = AuditParams::new(run.window());
        params.rules = match scale {
            Some(_) => of_layout(rules),
            None => rules.to_vec(),
        };
        let audit = run.driver().call::<AuditScreen>(params);
        let audit = audit.map_err(|error| error.to_string());
        let audit = audit.and_then(|audit| match scale {
            Some(scale) if audit.text_scale != Some(scale) => Err(not_laid_out_at(scale, &audit)),
            _ => Ok(audit),
        });
        let mut uncounted = Audits::default();
        let audits = match (sought, scale) {
            // The way to a defect shortened: no look of the search's.
            (Some(_), _) => &mut uncounted,
            (None, None) => &mut self.audits,
            (None, Some(_)) => &mut self.at_larger_text,
        };
        let audit = match audit {
            Ok(audit) => audit,
            Err(why) => {
                audits.went_unanswered(why);
                return Ok(false);
            }
        };
        audits.answered(&audit);
        let mut is_there = false;
        for (kind, (finding, elements)) in by_kind(audit.findings) {
            let known = self.kinds.get(&kind).copied();
            // Seen with larger text alone, what the app shows as it is was not seen again.
            let is_sought = known.is_some_and(|at| {
                Some(at) == sought && (scale.is_none() || self.found[at].text_scale.is_some())
            });
            is_there |= is_sought;
            let mut most = elements;
            if let Some(at) = known {
                let had = &mut self.found[at];
                // What the app shows as it is, is told as that, however long the way.
                let (then, now) = (had.text_scale.is_some(), scale.is_some());
                if then == now {
                    most = most.max(had.elements);
                }
                if !is_sought && (then, had.steps.len()) <= (now, path.len()) {
                    if then == now {
                        had.elements = most;
                    }
                    continue;
                }
            }
            // The element, the wording and the way are of one screen.
            let defect = Defect {
                rule: finding.rule,
                detail: finding.detail,
                element: super::locator(run, finding.node.element)?,
                elements: most,
                steps: path.to_vec(),
                is_seen_again: path.is_empty() || sought.is_some(),
                text_scale: scale,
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

    /// Whether a screen like `here` was not laid out with larger text yet: from now on it was.
    pub(super) fn is_new_at_larger_text(&mut self, here: &WindowView) -> bool {
        self.laid_out_larger.insert(here.screen)
    }

    /// The screen the way to the defect `nth` ends on.
    pub(super) fn seen_on(&self, nth: usize) -> Place {
        self.seen_on[nth]
    }
}

/// Those of `rules` a layout breaks as its text grows; none named are all of them.
pub(super) fn of_layout(rules: &[AuditRule]) -> Vec<AuditRule> {
    let layout = AuditRule::LAYOUT.iter().copied();
    layout
        .filter(|rule| rules.is_empty() || rules.contains(rule))
        .collect()
}

/// Why `audit` says nothing of a window whose text is `scale` times its size.
fn not_laid_out_at(scale: TextScale, audit: &AuditReport) -> String {
    match audit.text_scale {
        Some(laid_out) => format!(
            "the last frame of the window is laid out at the text scale {laid_out}, not {scale}"
        ),
        None => "the text of the window's last frame is not sized by one factor".to_owned(),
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
