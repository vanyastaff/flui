//! The owner half of `audit.screen` (ADR-0238 §10, ADR-0400 §5): the rules of a screen run over
//! the window's committed semantics tree and its last applied frame, at the owner's turn.
//!
//! The rules are not written here. `Unnamed`, `TargetSize`, `Unreachable`, `NoKeyboard` and
//! `FocusOrder`, over the order Tab has in the scope it moves in, are
//! `flui-semantics`' ([`SemanticsOwner::audit_unnamed`], [`SemanticsOwner::audit_target_size`],
//! [`SemanticsOwner::audit_unreachable`], [`SemanticsOwner::audit_no_keyboard`],
//! [`SemanticsOwner::audit_focus_order`]), `SameName` ([`SemanticsOwner::audit_same_name`]), `Covered`
//! ([`SemanticsOwner::audit_covered`], which asks a hit test which of two controls a press comes to), and so is
//! `NoAlternative`, over what the detectors of the frame
//! answer for ([`gestures`]); `TextContrast`,
//! `ContentOverflow`, `TextCut`, `OffCentre` and `NearMiss` are
//! `flui-rendering`'s ([`PipelineOwner::audit_text_contrast`],
//! [`PipelineOwner::audit_content_fit`], [`PipelineOwner::labels_off_centre`],
//! [`PipelineOwner::near_misses`]). This module
//! picks the rules asked for (each once, in the order first asked), gives each the facts the
//! window holds (its placement, its platform's minimum target, its scene), and folds what they
//! answer into one [`AuditReport`].
//!
//! # The report
//!
//! An empty `rules` asks for every rule the protocol names. A rule that ran is in `checked`,
//! with its findings. A rule asked for that did not run is in `not_checked` with why, and keeps
//! the report from `pass` (`cannot_verify` when nothing was found): a rule this agent does not
//! know, a semantics rule before the
//! window's first semantics tree is committed, and `text_contrast` before the window's first
//! frame is applied, as `off_centre`, `near_miss`, `content_overflow`, `text_cut` and `no_alternative` before it paints one. A window whose
//! tree is not committed yet is not an error: the audit
//! answers which rules it could not run, as for any other rule it cannot run.
//!
//! `text_contrast` judges every text the frame paints. When one or more of them cannot be
//! judged (its background is not one colour, it sits under an effect the rule does not
//! resolve, something is painted over it, the text below its contrast has no element to name),
//! the rule is listed in `not_checked` with how many, the first three quoted with why and the
//! rest counted, and the findings of the texts it judged are still reported: a partial check is
//! never a pass. The text of a disabled control, or of anything under one, is not judged: WCAG
//! 1.4.3 exempts an inactive component, so each such text is listed in `not_checked` with that
//! reason instead of a finding nobody can fix. Which controls are disabled comes from one read of
//! the committed semantics tree, at most [`INACTIVE_READ_NODES`] nodes; a text below its contrast
//! whose element that read did not reach (it failed, or the tree is larger) is listed in
//! `not_checked` with why, since it may be exempt, never reported as a finding.
//!
//! `content_overflow` and `text_cut` answer in part, in the same way, where a box the frame showed
//! changed since and awaits its layout, or where what had no room has no element to name.
//!
//! The report carries at most [`AuditReport::MAX_FINDINGS`] findings and counts the rest in its
//! `truncated`, so a screen of thousands of failing controls still answers in one bounded reply.
//!
//! The target-size minimum is the window's primary pointer's, the pointer a composed tap plays
//! with (`agent_gesture::primary_pointer`): a touch contact on Android, iOS and Fuchsia, a mouse
//! elsewhere, at the minimum the window's gesture settings resolve for it
//! (`GestureSettings::min_target`). Each finding names the pointer it was judged for. The testing
//! kit's gesture-alternatives check holds a control to a finger's minimum instead, since it
//! presses with one on every platform.
//!
//! [`SemanticsOwner::audit_unnamed`]: flui_semantics::SemanticsOwner::audit_unnamed
//! [`SemanticsOwner::audit_target_size`]: flui_semantics::SemanticsOwner::audit_target_size
//! [`PipelineOwner::audit_text_contrast`]: flui_rendering::PipelineOwner::audit_text_contrast
//! [`PipelineOwner::audit_content_fit`]: flui_rendering::PipelineOwner::audit_content_fit
//! [`PipelineOwner::labels_off_centre`]: flui_rendering::PipelineOwner::labels_off_centre
//! [`PipelineOwner::near_misses`]: flui_rendering::PipelineOwner::near_misses
//! [`SemanticsOwner::audit_same_name`]: flui_semantics::SemanticsOwner::audit_same_name
//! [`SemanticsOwner::audit_covered`]: flui_semantics::SemanticsOwner::audit_covered
//! [`SemanticsOwner::audit_unreachable`]: flui_semantics::SemanticsOwner::audit_unreachable
//! [`SemanticsOwner::audit_no_keyboard`]: flui_semantics::SemanticsOwner::audit_no_keyboard
//! [`SemanticsOwner::audit_focus_order`]: flui_semantics::SemanticsOwner::audit_focus_order

mod fit;
mod gestures;
mod near_miss;
mod off_centre;

use flui_foundation::geometry::{Offset, Point};
use flui_foundation::{FocusNodeId, RenderId};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::HitTestResult;
use flui_protocol::audit::{AuditFinding, AuditParams, AuditReport, AuditRule};
use flui_protocol::method;
use flui_protocol::tree::{ElementId, ElementRef, ReadQuery, WindowId};
use flui_rendering::audit::{ContrastOutcome, ContrastReading, TextContrast};
use flui_rendering::storage::RenderTree;
use flui_semantics::{MinimumTarget, SemanticsOwner, WireReadError};
use rustc_hash::FxHashMap;

use super::agent::{AgentError, IssuedHandles, placement_of, read_tree};
use super::agent_gesture::primary_pointer;
use super::agent_lease::hold;
use super::agent_serve::{Answer, Serve, ServeContext};
use crate::presentation::PresentationState;

/// How many texts a `text_contrast` entry of `not_checked` names; the rest are counted.
const NAMED_UNCHECKED_TEXTS: usize = 3;

/// How many characters of a text a finding quotes.
const QUOTED_CHARS: usize = 40;

impl Serve for method::AuditScreen {
    type Hold = hold::Nothing;

    fn record(report: &AuditReport, issued: &mut IssuedHandles) {
        for finding in &report.findings {
            issued.record(finding.node.element);
        }
    }

    /// Runs the rules asked for and answers what they found and what they could not check
    /// (module docs).
    fn serve(ctx: &mut ServeContext<'_, AuditReport>, params: AuditParams) -> Answer<AuditReport> {
        // How a render object paints, how its content fits and what a recognizer says it takes is app code.
        ctx.if_panics.set(AgentError::InspectPanicked);
        Answer::Now(Ok(audit(
            ctx.state,
            ctx.window,
            &params.rules,
            INACTIVE_READ_NODES,
        )))
    }
}

/// What one rule came to.
enum RuleOutcome {
    /// It ran over everything it applies to.
    Checked(Vec<AuditFinding>),
    /// It ran over part of what it applies to: these findings, and why the rest was not.
    Partly(Vec<AuditFinding>, String),
    /// It did not run, for this reason.
    NotChecked(String),
}

/// The report of `rules` (every rule when empty) over `state`'s window, reading at most
/// `inactive_read_nodes` semantics nodes for the controls `text_contrast` exempts
/// ([`INACTIVE_READ_NODES`] as served).
pub(super) fn audit(
    state: &PresentationState,
    window: WindowId,
    rules: &[AuditRule],
    inactive_read_nodes: usize,
) -> AuditReport {
    let mut asked: Vec<AuditRule> = Vec::new();
    for &rule in if rules.is_empty() {
        AuditRule::ALL
    } else {
        rules
    } {
        if !asked.contains(&rule) {
            asked.push(rule);
        }
    }
    let mut checked = Vec::new();
    let mut findings = Vec::new();
    let mut not_checked = Vec::new();
    // One walk answers both of its rules.
    let mut content_fit: Option<Option<fit::Reading>> = None;
    for rule in asked {
        let outcome = match rule {
            AuditRule::ContentOverflow | AuditRule::TextCut => {
                let reading = content_fit.get_or_insert_with(|| fit::read(state));
                fit::run(reading.as_ref(), window, rule)
            }
            _ => run(state, window, rule, inactive_read_nodes),
        };
        match outcome {
            RuleOutcome::Checked(found) => {
                checked.push(rule);
                findings.extend(found);
            }
            RuleOutcome::Partly(found, reason) => {
                findings.extend(found);
                not_checked.push((rule, reason));
            }
            RuleOutcome::NotChecked(reason) => not_checked.push((rule, reason)),
        }
    }
    not_checked
        .into_iter()
        .fold(
            AuditReport::new(checked, findings),
            |report, (rule, reason)| report.not_checked(rule, reason),
        )
        .text_scale(super::agent_emulation::laid_out_scale(state))
}

/// Runs `rule` over `state`'s window.
fn run(
    state: &PresentationState,
    window: WindowId,
    rule: AuditRule,
    inactive_read_nodes: usize,
) -> RuleOutcome {
    let placement = placement_of(state, window);
    match rule {
        AuditRule::Unnamed => semantics_rule(state, |owner| owner.audit_unnamed(placement)),
        AuditRule::TargetSize => match minimum_target(state) {
            (Some(minimum), pointer) => {
                let read = state.pipeline().with(|pipeline| {
                    semantics_outcome(pipeline.semantics_owner().map(|owner| {
                        owner.audit_target_size(minimum, placement, |id, rect| {
                            pipeline.revealed_size(id, rect)
                        })
                    }))
                });
                match read {
                    RuleOutcome::Checked(found) => RuleOutcome::Checked(
                        found
                            .into_iter()
                            .map(|finding| judged_for(finding, pointer))
                            .collect::<Vec<AuditFinding>>(),
                    ),
                    outcome => outcome,
                }
            }
            (None, pointer) => RuleOutcome::NotChecked(format!(
                "the minimum target of {pointer}, this window's primary pointer, is not a finite \
                 positive size"
            )),
        },
        AuditRule::TextContrast => text_contrast(state, window, inactive_read_nodes),
        AuditRule::FocusOrder => focus_order(state, window),
        AuditRule::OffCentre => off_centre::run(state, window),
        AuditRule::SameName => semantics_rule(state, |owner| owner.audit_same_name(placement)),
        AuditRule::Covered => covered(state, window),
        AuditRule::NearMiss => near_miss::run(state, window),
        AuditRule::NoAlternative => gestures::run(state, window),
        AuditRule::NoKeyboard => semantics_rule(state, |owner| owner.audit_no_keyboard(placement)),
        AuditRule::Unreachable => semantics_rule(state, |owner| owner.audit_unreachable(placement)),
        _ => RuleOutcome::NotChecked("this app's agent does not run this rule".to_owned()),
    }
}

/// `covered`, with what a press comes to read from hit tests of the window's primary pointer.
fn covered(state: &PresentationState, window: WindowId) -> RuleOutcome {
    let placement = placement_of(state, window);
    let pointer = primary_pointer(state);
    state.pipeline().with(|pipeline| {
        let hits = std::cell::RefCell::new(HitTestResult::new());
        let takes = |at: Point<f64>, one, other| {
            if scroll_apart(pipeline.render_tree(), one, other) {
                return false;
            }
            let mut hits = hits.borrow_mut();
            hits.clear();
            pipeline.hit_test_with_popups(Offset::new(at.x, at.y), pointer, &mut hits);
            let comes_to = |id| {
                (hits.path().iter()).any(|hit| {
                    std::iter::successors(Some(hit.target), |&at| pipeline.render_tree().parent(at))
                        .any(|at| at == id)
                })
            };
            comes_to(one) && !comes_to(other)
        };
        let level_box = |id| pipeline.level_box(id);
        let outcome = semantics_outcome(
            pipeline
                .semantics_owner()
                .map(|owner| owner.audit_covered(placement, takes, level_box)),
        );
        hits.borrow_mut().clear();
        outcome
    })
}

/// Whether a scroll view places `one` and `other`, which hold neither the other, each by itself: a header
/// that sticks covers a row until the row is scrolled on. The tree does not tell that header from a row, so two
/// rows of one list are apart as well.
fn scroll_apart(tree: &RenderTree, one: RenderId, other: RenderId) -> bool {
    let above = |id| std::iter::successors(Some(id), |&at| tree.parent(at));
    let holds_other: smallvec::SmallVec<[RenderId; 32]> = above(other).collect();
    let is_sliver = |id| tree.get(id).is_some_and(|node| node.as_box().is_none());
    let mut below = one;
    for at in above(one) {
        if holds_other.contains(&at) {
            return is_sliver(at) || is_sliver(below);
        }
        below = at;
    }
    false
}

/// `focus_order` over the scope Tab moves in now, the one around the focused node: a dialog's
/// while it is up.
fn focus_order(state: &PresentationState, window: WindowId) -> RuleOutcome {
    // Read before the tree is borrowed: an order is a policy, which is app code.
    let traversal: Vec<FocusNodeId> = state
        .focus_manager()
        .traversal_order()
        .iter()
        .map(|node| node.id())
        .collect();
    let placement = placement_of(state, window);
    semantics_rule(state, |owner| {
        owner.audit_focus_order(placement, &traversal)
    })
}

/// A rule of `flui-semantics`, `read` over `state`'s committed tree.
fn semantics_rule(
    state: &PresentationState,
    read: impl FnOnce(&SemanticsOwner) -> Result<Vec<AuditFinding>, WireReadError>,
) -> RuleOutcome {
    state
        .pipeline()
        .with(|pipeline| semantics_outcome(pipeline.semantics_owner().map(read)))
}

/// What a rule over the committed tree came to; `None` where no tree is kept.
fn semantics_outcome(read: Option<Result<Vec<AuditFinding>, WireReadError>>) -> RuleOutcome {
    match read {
        None | Some(Err(WireReadError::NoTree)) => RuleOutcome::NotChecked(NO_TREE.to_owned()),
        Some(Ok(found)) => RuleOutcome::Checked(found),
        Some(Err(_)) => {
            RuleOutcome::NotChecked("the published semantics tree is malformed".to_owned())
        }
    }
}

/// Why a semantics rule did not run before the first committed tree.
const NO_TREE: &str = "no semantics tree has been committed yet";

/// The minimum target of `state`'s window for its primary pointer, the pointer a composed tap
/// plays with ([`primary_pointer`]), and the pointer's name for a finding (module docs).
fn minimum_target(state: &PresentationState) -> (Option<MinimumTarget>, &'static str) {
    let kind = primary_pointer(state);
    let name = if kind == PointerKind::Touch {
        "a touch contact"
    } else {
        "a mouse"
    };
    (
        MinimumTarget::try_new(state.gesture_settings.provider().min_target_for(kind)),
        name,
    )
}

/// `finding` of `target_size`, naming the pointer whose minimum it was judged against.
fn judged_for(mut finding: AuditFinding, pointer: &str) -> AuditFinding {
    finding.detail = format!(
        "{}, judged for {pointer}, this window's primary pointer",
        finding.detail
    );
    finding
}

/// `text_contrast` over the frame `state`'s scene last applied, reading at most
/// `inactive_read_nodes` semantics nodes for the controls it exempts ([`Activity`]).
fn text_contrast(
    state: &PresentationState,
    window: WindowId,
    inactive_read_nodes: usize,
) -> RuleOutcome {
    let Ok(version) = state.scene.current_version() else {
        return RuleOutcome::NotChecked("a frame holds the window's scene".to_owned());
    };
    let Some(texts) = state
        .pipeline()
        .with(|pipeline| pipeline.audit_text_contrast(&version))
    else {
        return RuleOutcome::NotChecked("the window has not painted a frame yet".to_owned());
    };
    if texts.is_empty() {
        return RuleOutcome::Checked(Vec::new());
    }
    let activity = Activity::read(state, window, inactive_read_nodes);
    let mut findings = Vec::new();
    let mut unchecked: Vec<String> = Vec::new();
    for text in &texts {
        let element = text.element.map(flui_semantics::element_id_of);
        let active = match element.map(|element| activity.of(element)) {
            Some(Active::No) => {
                unchecked.push(format!(
                    "\"{}\": its control is disabled, and an inactive control's text has no \
                     contrast requirement",
                    quoted(&text.text)
                ));
                continue;
            }
            Some(Active::Unknown(why)) => Err(why),
            Some(Active::Yes) | None => Ok(()),
        };
        match (&text.outcome, text.element) {
            (ContrastOutcome::Meets(_), _) => {}
            (ContrastOutcome::Below(reading), Some(element)) => match active {
                Ok(()) => findings.push(AuditFinding::new(
                    AuditRule::TextContrast,
                    ElementRef::new(window, flui_semantics::element_id_of(element)),
                    below_detail(text, reading),
                )),
                // Below its contrast, but whether its control is disabled, which would exempt
                // it, is not known: neither a finding nor a pass.
                Err(why) => unchecked.push(format!(
                    "\"{}\": whether its control is disabled could not be read: {why}",
                    quoted(&text.text)
                )),
            },
            (ContrastOutcome::Below(_), None) => unchecked.push(format!(
                "\"{}\": the render object that paints it has no element",
                quoted(&text.text)
            )),
            (ContrastOutcome::NotChecked(why), _) => {
                unchecked.push(format!("\"{}\": {why}", quoted(&text.text)));
            }
            (_, _) => unchecked.push(format!(
                "\"{}\": an outcome this agent does not know",
                quoted(&text.text)
            )),
        }
    }
    if unchecked.is_empty() {
        return RuleOutcome::Checked(findings);
    }
    let count = unchecked.len();
    let more = match count.saturating_sub(NAMED_UNCHECKED_TEXTS) {
        0 => String::new(),
        more => format!("; and {more} more"),
    };
    let named = unchecked
        .iter()
        .take(NAMED_UNCHECKED_TEXTS)
        .map(String::as_str)
        .collect::<Vec<&str>>()
        .join("; ");
    RuleOutcome::Partly(
        findings,
        format!(
            "{count} of {} texts could not be judged: {named}{more}",
            texts.len()
        ),
    )
}

/// Which elements of a window's committed semantics tree are active, as far as one read of it
/// says: an inactive one is disabled, or under a disabled node, and WCAG 1.4.3 exempts its text
/// from the contrast requirement.
struct Activity {
    /// Each element the read reached, and whether it is inactive.
    read: FxHashMap<ElementId, bool>,
    /// Why the read left some elements out (it failed, or the tree has more nodes than it reads);
    /// `None` when it reached the whole tree.
    partial: Option<String>,
}

/// Whether one element is active.
enum Active<'a> {
    Yes,
    No,
    /// The read did not reach it, for this reason.
    Unknown(&'a str),
}

impl Activity {
    /// `state`'s committed tree read for activity, at most `max_nodes` nodes of it.
    fn read(state: &PresentationState, window: WindowId, max_nodes: usize) -> Self {
        let mut read = FxHashMap::default();
        let query = ReadQuery::new().max_nodes(max_nodes);
        let partial = match read_tree(state, window, &query, true) {
            Ok(tree) => {
                // The depth of the topmost disabled node the walk is under: what is deeper, until
                // one that is not, is below it.
                let mut disabled: Option<usize> = None;
                for node in &tree.nodes {
                    if disabled.is_none_or(|depth| node.depth() <= depth) {
                        disabled = node.disabled.then_some(node.depth());
                    }
                    read.insert(node.id, disabled.is_some());
                }
                tree.truncated.then(|| {
                    format!(
                        "the semantics tree has more than the {max_nodes} nodes the audit reads"
                    )
                })
            }
            Err(error) => Some(format!("the semantics tree could not be read ({error})")),
        };
        Self { read, partial }
    }

    /// Whether `element` is active: an element the read reached is as it found it; one it did not
    /// reach is active when the read reached the whole tree (it has no semantics node of its own),
    /// and unknown otherwise.
    fn of(&self, element: ElementId) -> Active<'_> {
        match (self.read.get(&element), &self.partial) {
            (Some(true), _) => Active::No,
            (Some(false), _) | (None, None) => Active::Yes,
            (None, Some(why)) => Active::Unknown(why),
        }
    }
}

/// The most semantics nodes `audit.screen` reads for the controls `text_contrast` exempts.
const INACTIVE_READ_NODES: usize = 1 << 16;

/// A finding's detail for a text below its contrast.
fn below_detail(text: &TextContrast, reading: &ContrastReading) -> String {
    let [fr, fg, fb, _] = reading.foreground.to_rgba8();
    let [br, bg, bb, _] = reading.background.to_rgba8();
    format!(
        "the text \"{}\" shows #{fr:02x}{fg:02x}{fb:02x} on #{br:02x}{bg:02x}{bb:02x}, a contrast \
         of {:.2}:1, under the {}:1 its {:.1} px{} size needs: darken or lighten one of them",
        quoted(&text.text),
        reading.ratio,
        reading.required,
        reading.font_size,
        if reading.bold { " bold" } else { "" },
    )
}

/// `text` as a finding quotes it: its first [`QUOTED_CHARS`] characters.
fn quoted(text: &str) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(QUOTED_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}
