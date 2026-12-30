//! Audits of a screen (ADR-0238 §10): rules run over the published tree, and a report that
//! says what was checked and what was not.
//!
//! A rule asked for that did not run keeps the report from `pass`: it is listed in
//! `not_checked` with why, and the verdict is `cannot_verify`.

use crate::tree::{ElementRef, WindowId};
use crate::verdict::Verdict;

vocabulary! {
    /// A rule an audit applies.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum AuditRule {
        /// An interactive element has no accessible name.
        Unnamed => "unnamed",
        /// Keyboard focus order disagrees with reading order.
        FocusOrder => "focus_order",
        /// An interactive element is smaller than the platform's minimum target.
        TargetSize => "target_size",
        /// A gesture has no semantics action that does the same.
        NoAlternative => "no_alternative",
        /// A gesture's semantics alternative has a different effect.
        AlternativeDiffers => "alternative_differs",
        /// Text whose colour contrasts too little with what is painted behind it.
        TextContrast => "text_contrast",
        /// Content past the edge of the box meant to hold it, or text painted past its box.
        ContentOverflow => "content_overflow",
        /// Text clipped, or lines of it left out, with no ellipsis.
        TextCut => "text_cut",
        /// An interactive element of no size, or outside the window where nothing scrolls it into view.
        Unreachable => "unreachable",
        /// An interactive element that takes no focus, where nothing publishes the keys that do the same.
        NoKeyboard => "no_keyboard",
        /// The label of a control stands a little above or below the centre of the box drawn around it.
        OffCentre => "off_centre",
    }
}

/// `audit.screen`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AuditParams {
    /// The window.
    pub window: WindowId,
    /// The rules to apply; every rule the method knows when empty.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub rules: Vec<AuditRule>,
}

impl AuditParams {
    /// Every rule over `window`.
    #[must_use]
    pub fn new(window: WindowId) -> Self {
        Self {
            window,
            rules: Vec::new(),
        }
    }
}

/// One element breaking one rule.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AuditFinding {
    /// The rule.
    pub rule: AuditRule,
    /// The element.
    pub node: ElementRef,
    /// What is wrong, for people.
    pub detail: String,
}

impl AuditFinding {
    /// `node` breaks `rule`.
    #[must_use]
    pub fn new(rule: AuditRule, node: ElementRef, detail: impl Into<String>) -> Self {
        Self {
            rule,
            node,
            detail: detail.into(),
        }
    }
}

/// A rule asked for that did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct NotChecked {
    /// The rule.
    pub rule: AuditRule,
    /// Why it did not run.
    pub reason: String,
}

/// What an audit answers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AuditReport {
    /// `pass` only when every rule asked for ran and found nothing.
    pub verdict: Verdict,
    /// What was found, the first [`AuditReport::MAX_FINDINGS`] of it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub findings: Vec<AuditFinding>,
    /// Findings past [`AuditReport::MAX_FINDINGS`], counted and not reported.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::skip::is_default")
    )]
    pub truncated: u32,
    /// The rules that ran.
    pub checked: Vec<AuditRule>,
    /// The rules asked for that did not run.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub not_checked: Vec<NotChecked>,
}

impl AuditReport {
    /// The most findings a report carries; the rest are counted in `truncated`, so a screen of
    /// thousands of failing controls still answers in one bounded reply, with its verdict.
    pub const MAX_FINDINGS: usize = 256;

    /// The report of `checked` rules finding `findings`, with every rule asked for run; the
    /// verdict follows from them. Findings past [`Self::MAX_FINDINGS`] are counted in
    /// `truncated`, not reported.
    #[must_use]
    pub fn new(checked: Vec<AuditRule>, mut findings: Vec<AuditFinding>) -> Self {
        let verdict = if findings.is_empty() {
            Verdict::Pass
        } else {
            Verdict::Fail
        };
        let past = findings.len().saturating_sub(Self::MAX_FINDINGS);
        findings.truncate(Self::MAX_FINDINGS);
        Self {
            verdict,
            findings,
            truncated: u32::try_from(past).unwrap_or(u32::MAX),
            checked,
            not_checked: Vec::new(),
        }
    }

    /// The report, with `rule` not run for `reason`: a report with nothing found becomes
    /// `cannot_verify`.
    #[must_use]
    pub fn not_checked(mut self, rule: AuditRule, reason: impl Into<String>) -> Self {
        self.not_checked.push(NotChecked {
            rule,
            reason: reason.into(),
        });
        if self.verdict == Verdict::Pass {
            self.verdict = Verdict::CannotVerify;
        }
        self
    }
}

/// `detail` without what a control's place and size change: `#` stands for each number, its sign and its
/// fraction included, and for each colour, `…` for the sides a content stands past, and that a target is
/// clipped is left out. The texts a finding quotes stay, since they say which control it is.
#[must_use]
pub fn without_measures(detail: &str) -> String {
    // The words the rules write (`flui-semantics::audit`, `flui-rendering::audit`).
    let mut detail = detail.to_owned();
    if let Some(from) = detail.find(", clipped from its ")
        && let Some(lasts) = detail[from..].find(" bounds")
    {
        detail.replace_range(from..from + lasts + " bounds".len(), "");
    }
    const PAST: &str = " standing up to ";
    if let Some(from) = detail.find(PAST)
        && let Some(lasts) = detail[from..].find(" edge, child ")
    {
        detail.replace_range(from + PAST.len()..from + lasts, "…");
    }
    let mut plain = String::with_capacity(detail.len());
    let mut rest = detail.chars().peekable();
    while let Some(c) = rest.next() {
        if c == '#' && rest.clone().take(6).filter(char::is_ascii_hexdigit).count() == 6 {
            plain.push('#');
            rest.nth(5);
            continue;
        }
        let is_a_sign = c == '-'
            && !plain.ends_with(char::is_alphanumeric)
            && rest.peek().is_some_and(char::is_ascii_digit);
        if !c.is_ascii_digit() && !is_a_sign {
            plain.push(c);
            continue;
        }
        plain.push('#');
        loop {
            while rest.next_if(char::is_ascii_digit).is_some() {}
            // A point ends a sentence where no digit follows it.
            let mut ahead = rest.clone();
            if ahead.next() != Some('.') || !ahead.next().is_some_and(|c| c.is_ascii_digit()) {
                break;
            }
            rest.next();
        }
    }
    plain
}
