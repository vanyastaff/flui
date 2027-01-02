//! Audits of a screen (ADR-0238 §10): rules run over the published tree, and a report that
//! says what was checked and what was not.
//!
//! A rule asked for that did not run keeps the report from `pass`: it is listed in
//! `not_checked` with why, and the verdict is `cannot_verify`.

use std::time::Duration;

use crate::emulation::TextScale;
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
        /// A gesture nothing else does the same as: no action of the element it is made on, or of one around it.
        NoAlternative => "no_alternative",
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
        /// A control read right after another of the same role, name and description.
        SameName => "same_name",
        /// A control others leave no room to press.
        Covered => "covered",
        /// A neighbour a few pixels off a line the others share.
        NearMiss => "near_miss",
    }
}

impl AuditRule {
    /// The rules a layout breaks when its text grows: what [`TextScaleParams`] asks for when it
    /// names none.
    pub const LAYOUT: &'static [Self] = &[
        Self::ContentOverflow,
        Self::TextCut,
        Self::Unreachable,
        Self::Covered,
        Self::OffCentre,
        Self::TargetSize,
    ];
}

/// `audit.screen`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AuditParams {
    /// The window.
    pub window: WindowId,
    /// The rules to apply; every one when empty.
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

/// `audit.text_scale`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "serde", serde(deny_unknown_fields))]
#[non_exhaustive]
pub struct TextScaleParams {
    /// The window.
    pub window: WindowId,
    /// The scales to lay the window out at, at most [`Self::MAX_SCALES`]; [`Self::DEFAULT_SCALES`]
    /// when empty. They are run from the smallest, each once.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub scales: Vec<TextScale>,
    /// The rules to apply; [`AuditRule::LAYOUT`] when empty.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub rules: Vec<AuditRule>,
    /// How long the window may take to settle at each scale, in milliseconds;
    /// [`Self::DEFAULT_SETTLE_MS`] when absent. A longer time than [`Self::MAX_SETTLE_MS`] is that long,
    /// as the timeout of a wait and of an act is its own most.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub settle_ms: Option<u64>,
}

impl TextScaleParams {
    /// The most scales one audit runs.
    pub const MAX_SCALES: usize = 8;

    /// The scales of an audit that names none, up to the 200 percent text may be asked to grow to
    /// (WCAG 2.2 SC 1.4.4).
    pub const DEFAULT_SCALES: [TextScale; 3] =
        [TextScale::ONE, TextScale::ONE_AND_A_HALF, TextScale::DOUBLE];

    /// How long the window may take to settle at each scale when the call does not say, in
    /// milliseconds.
    pub const DEFAULT_SETTLE_MS: u64 = 2_000;

    /// The longest the window may take to settle at each scale, in milliseconds; a longer time is
    /// this long.
    pub const MAX_SETTLE_MS: u64 = 60_000;

    /// `window` at the default scales, by the default rules.
    #[must_use]
    pub const fn new(window: WindowId) -> Self {
        Self {
            window,
            scales: Vec::new(),
            rules: Vec::new(),
            settle_ms: None,
        }
    }

    /// At `scales`.
    #[must_use]
    pub fn scales(mut self, scales: impl IntoIterator<Item = TextScale>) -> Self {
        self.scales = scales.into_iter().collect();
        self
    }

    /// By `rules`.
    #[must_use]
    pub fn rules(mut self, rules: impl IntoIterator<Item = AuditRule>) -> Self {
        self.rules = rules.into_iter().collect();
        self
    }

    /// With at most `settle_ms` milliseconds to settle at each scale.
    #[must_use]
    pub const fn settle_ms(mut self, settle_ms: u64) -> Self {
        self.settle_ms = Some(settle_ms);
        self
    }

    /// How long the window may take to settle at each scale.
    #[must_use]
    pub fn effective_settle(&self) -> Duration {
        let named = self.settle_ms.unwrap_or(Self::DEFAULT_SETTLE_MS);
        Duration::from_millis(named.min(Self::MAX_SETTLE_MS))
    }

    /// The longest the window may take to settle over the whole audit: at each scale, and once more
    /// as it is given back.
    #[must_use]
    pub fn holds_for(&self) -> Duration {
        let settles = 1 + match self.scales.len() {
            0 => Self::DEFAULT_SCALES.len(),
            // More of them are refused, or name one twice.
            named => named.min(Self::MAX_SCALES),
        };
        (self.effective_settle()).saturating_mul(u32::try_from(settles).unwrap_or(u32::MAX))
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
    /// The smallest scale at which the element breaks the rule, of the ones `audit.text_scale` ran.
    /// Absent in `audit.screen`, and where the audit cannot say it: a smaller scale left findings out
    /// of its report, did not run the rule whole or was not judged, and `detail` then names the scale
    /// the element was found at.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub text_scale: Option<TextScale>,
}

impl AuditFinding {
    /// `node` breaks `rule`.
    #[must_use]
    pub fn new(rule: AuditRule, node: ElementRef, detail: impl Into<String>) -> Self {
        Self {
            rule,
            node,
            detail: detail.into(),
            text_scale: None,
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

impl NotChecked {
    /// `rule` did not run, for `reason`.
    #[must_use]
    pub fn new(rule: AuditRule, reason: impl Into<String>) -> Self {
        Self {
            rule,
            reason: reason.into(),
        }
    }
}

/// What one scale of `audit.text_scale` came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TextScaleChecked {
    /// The scale.
    pub scale: TextScale,
    /// How many findings the screen had at it, those a smaller scale had already among them.
    pub findings: u32,
}

/// A scale asked of `audit.text_scale` that was not judged.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TextScaleNotChecked {
    /// The scale.
    pub scale: TextScale,
    /// Why it was not judged.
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
    /// The one factor the text of the frame that was read is laid out at; absent where its text is
    /// not sized by one factor, or by one that is no [`TextScale`], where the window has laid out no
    /// frame, and in the report of `audit.text_scale`, which reads several.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub text_scale: Option<TextScale>,
    /// The scales `audit.text_scale` judged, the smallest first.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub text_scales: Vec<TextScaleChecked>,
    /// The scales asked of `audit.text_scale` that were not judged: a report with one never passes.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub text_scales_not_checked: Vec<TextScaleNotChecked>,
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
            text_scale: None,
            text_scales: Vec::new(),
            text_scales_not_checked: Vec::new(),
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

    /// The report of a frame whose text is laid out at `scale`.
    #[must_use]
    pub const fn text_scale(mut self, scale: Option<TextScale>) -> Self {
        self.text_scale = scale;
        self
    }

    /// The report, with `scale` judged and `findings` found at it.
    #[must_use]
    pub fn text_scale_checked(mut self, scale: TextScale, findings: u32) -> Self {
        self.text_scales.push(TextScaleChecked { scale, findings });
        self
    }

    /// The report, with `scale` not judged for `reason`: a report with nothing found becomes
    /// `cannot_verify`.
    #[must_use]
    pub fn text_scale_not_checked(mut self, scale: TextScale, reason: impl Into<String>) -> Self {
        self.text_scales_not_checked.push(TextScaleNotChecked {
            scale,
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

/// The places of the source a finding's `detail` names, `src/cart.rs:14`, in their order. They tell two
/// defects of one kind apart within a build; [`without_measures`] leaves the line out, as an edit above it
/// moves it between two.
pub(crate) fn sources_of(detail: &str) -> impl Iterator<Item = &str> {
    // The words the rules write (`flui-runtime`'s `agent_audit`). The text a finding quotes may hold
    // them too, "Cake made at home", and then no line follows.
    detail.split(" made at ").skip(1).filter_map(|rest| {
        let line = rest.find(".rs:")? + ".rs:".len();
        let after = &rest[line..];
        let digits = after.find(|c: char| !c.is_ascii_digit());
        let digits = digits.unwrap_or(after.len());
        (digits > 0).then(|| &rest[..line + digits])
    })
}
