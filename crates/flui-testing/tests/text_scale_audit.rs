//! `Tester::audit_text_scale` and `Tester::emulate` over screens built from widgets (ADR-0605): a
//! defect the text grows into is told at the smallest scale that shows it, a screen that was not
//! laid out at a scale is not passed at it, and the window is given back what it showed.

use std::time::Duration;

use flui_animation::{AnimationController, DrivenController, RepeatMode};
use flui_foundation::geometry::EdgeInsets;
use flui_painting::typography::TextStyle;
use flui_painting::{Alignment, TextSizing, TextSizingKind};
use flui_platform::Brightness;
use flui_protocol::audit::{AuditReport, AuditRule};
use flui_protocol::emulation::TextScale;
use flui_protocol::error::ErrorCode;
use flui_protocol::verdict::Verdict;
use flui_testing::scenario::matcher::exists;
use flui_testing::scenario::{
    EmulatedSettings, Motion, TestError, TestWindow, Tester, WindowSpec, find,
};
use flui_view::environment::{AnimationRegistryScope, MediaQuery};
use flui_view::prelude::*;
use flui_widgets::{
    Align, AnimatedPadding, GestureCommand, Intent, MenuAnchor, MenuStyle, MotionBuilder as _,
    RawButton, SizedBox, Text, WidgetsApp,
};

/// One line of text, 20 px high as authored, in a box of `height`.
fn boxed_line(height: f64) -> BoxedView {
    Align::new(Alignment::TOP_LEFT)
        .child(SizedBox::new(300.0, height).child(
            Text::new("Save").style(TextStyle::new().with_font_size(16.0).with_height(1.25)),
        ))
        .boxed()
}

fn mounted(screen: impl IntoView) -> Tester {
    Tester::mount_in(screen, TestWindow::new(WindowSpec::new(400, 300)))
}

/// The factor the window's text is sized by, as the media query tells its views.
fn scale(ctx: &dyn BuildContext) -> f64 {
    let sizing = MediaQuery::text_sizing_of(ctx).expect("a window's root tells its text sizing");
    match sizing.kind() {
        TextSizingKind::Fixed => 1.0,
        TextSizingKind::Linear(factor) => factor,
        kind => panic!("a headless window sizes its text by one factor, not {kind:?}"),
    }
}

/// The report of the audit at `scales`, whatever its verdict.
fn audited(t: &mut Tester, scales: &[f64]) -> AuditReport {
    match t.try_audit_text_scale(scales) {
        Ok(report) => report,
        Err(TestError::AuditFailed { report, .. }) => *report,
        Err(other) => panic!("the audit ran: {other}"),
    }
}

/// Each defect of `report`, with the scale it is told at.
fn told(report: &AuditReport) -> Vec<f64> {
    let scale = |finding: &flui_protocol::audit::AuditFinding| {
        finding.text_scale.expect("a finding names its scale").get()
    };
    report.findings.iter().map(scale).collect()
}

/// The scales of `report` that were judged, and those that were not.
fn judged(report: &AuditReport) -> (Vec<f64>, Vec<f64>) {
    (
        (report.text_scales.iter())
            .map(|checked| checked.scale.get())
            .collect(),
        (report.text_scales_not_checked.iter())
            .map(|skipped| skipped.scale.get())
            .collect(),
    )
}

/// A line of 20 px overflows its box of 30 px from the scale 2 on, whichever order the scales are
/// asked in, and the failure says from which scale.
#[test]
fn a_defect_is_told_once_at_the_smallest_scale_that_shows_it() {
    let mut t = mounted(boxed_line(30.0));
    let failed = t
        .try_audit_text_scale(&[3.0, 1.0, 2.0, 1.5])
        .expect_err("the line has no room at twice its size");
    assert!(
        failed.to_string().contains("from the text scale 2"),
        "{failed}"
    );
    let report = audited(&mut t, &[3.0, 1.0, 2.0, 1.5]);
    assert_eq!(told(&report), [2.0], "{report:?}");
    assert_eq!(judged(&report), (vec![1.0, 1.5, 2.0, 3.0], vec![]));
    assert_eq!(report.verdict, Verdict::Fail);
    t.finish();
}

/// The audit returns once the window has drawn its own frame again, so what is read or shot next is the
/// window as it was, not at the last scale.
#[test]
fn the_window_shows_its_own_text_once_an_audit_is_over() {
    let mut t = mounted(boxed_line(80.0));
    let line = find::text("Save");
    let own = t.rect(&line);
    assert_eq!(judged(&t.audit_text_scale(&[2.0])).0, [2.0]);
    assert_eq!(t.rect(&line), own);
    assert_eq!(
        t.audit(&[AuditRule::TextCut])
            .text_scale
            .map(TextScale::get),
        Some(1.0)
    );
    t.finish();
}

/// A line with room at every scale passes, and at the protocol's scales where none is named.
#[test]
fn a_screen_with_room_for_its_text_passes() {
    let mut t = mounted(boxed_line(60.0));
    let report = t.audit_text_scale(&[]);
    assert_eq!(judged(&report), (vec![1.0, 1.5, 2.0], vec![]));
    assert_eq!(judged(&t.audit_text_scale(&[1.25])).0, [1.25]);
    t.finish();
}

/// A line that is padded in over 200 ms to where it has no room, once its text is large.
#[derive(Clone, StatelessView)]
struct PaddedIn;

impl StatelessView for PaddedIn {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let top = if scale(ctx) > 1.0 { 40.0 } else { 0.0 };
        Align::new(Alignment::TOP_LEFT).child(
            SizedBox::new(300.0, 60.0).child(
                AnimatedPadding::new(EdgeInsets::new(top, 0.0, 0.0, 0.0))
                    .duration(Duration::from_millis(200))
                    .child(
                        Text::new("Save")
                            .style(TextStyle::new().with_font_size(16.0).with_height(1.25)),
                    ),
            ),
        )
    }
}

/// The audit judges the layout a transition ends in, not the frame after the set, in which the line
/// still has its room.
#[test]
fn a_window_is_judged_once_its_transition_has_ended() {
    let mut t = mounted(PaddedIn);
    let report = audited(&mut t, &[1.0, 1.5]);
    assert_eq!(told(&report), [1.5], "{report:?}");
    assert_eq!(judged(&report), (vec![1.0, 1.5], vec![]));
    t.finish();
}

/// Text whose size is animated without end once it is large.
#[derive(Clone, StatelessView)]
struct RestlessWhenLarge;

impl StatelessView for RestlessWhenLarge {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        if scale(ctx) > 1.5 {
            Restless.boxed()
        } else {
            Text::new("At rest").boxed()
        }
    }
}

/// Runs one animation again and again from its mount.
#[derive(Clone, StatefulView)]
struct Restless;

struct RestlessState {
    controller: DrivenController,
}

impl StatefulView for Restless {
    type State = RestlessState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        RestlessState {
            controller: AnimationController::builder(Duration::from_millis(300)).build_on(None),
        }
    }
}

impl ViewState<Restless> for RestlessState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.controller
            .rebind(AnimationRegistryScope::maybe_of(ctx).as_ref())
            .expect("the window's frame registry takes the controller");
        let _ = self.controller.controller().repeat(RepeatMode::Restart);
    }

    fn build(&self, _view: &Restless, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new("Restless")
    }
}

/// A scale at which the window was not judged is named with its reason, and such a report is no
/// pass: the window never comes to rest at it, or lays out nothing while it is hidden.
#[test]
fn a_scale_the_window_was_not_judged_at_is_no_pass() {
    type Case = (&'static str, fn() -> Tester, &'static [f64], &'static str);
    let cases: [Case; 2] = [
        (
            "a window that never comes to rest at 2",
            || mounted(RestlessWhenLarge),
            &[1.0, 1.5],
            "did not settle",
        ),
        (
            "a hidden window, whose last frame is at 1",
            || {
                let mut t = mounted(boxed_line(30.0));
                t.platform().set_window_visible(false);
                t
            },
            &[1.0],
            "laid out at 1",
        ),
    ];
    for (name, mount, at, why) in cases {
        let mut t = mount();
        let report = audited(&mut t, &[1.0, 1.5, 2.0]);
        assert_eq!(report.verdict, Verdict::CannotVerify, "{name}: {report:?}");
        assert_eq!(judged(&report).0, at, "{name}: {report:?}");
        for skipped in &report.text_scales_not_checked {
            assert!(skipped.reason.contains(why), "{name}: {skipped:?}");
        }
        assert_eq!(judged(&report).1.last(), Some(&2.0), "{name}: {report:?}");
        let failed = t
            .try_audit_text_scale(&[2.0])
            .expect_err("a window not judged is no pass")
            .to_string();
        assert!(
            failed.contains("the text scale 2 was not judged"),
            "{name}: {failed}"
        );
    }
}

/// A pass says what its row says: a text sized by its author does not grow, and is no finding.
#[test]
fn a_text_its_author_sizes_passes_as_it_is() {
    /// The line under a media query that takes no part of the user's text size.
    #[derive(Clone, StatelessView)]
    struct Fixed;

    impl StatelessView for Fixed {
        fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
            let mut media = MediaQuery::of(ctx);
            media.text_sizing = TextSizing::fixed();
            MediaQuery::new(media, boxed_line(30.0))
        }
    }

    let mut t = mounted(Fixed);
    assert_eq!(judged(&t.audit_text_scale(&[2.0])).0, [2.0]);
    t.finish();
}

#[derive(Clone, Debug, Intent)]
struct Export;

/// A menu is part of its window's tree: it opens at twice the text, and the audit reads its items. One
/// has room for its one letter as authored and none at twice, and is the one defect the audit tells.
#[test]
fn a_menu_opens_and_is_judged_at_twice_the_text() {
    let mut t = mounted(WidgetsApp::new(
        MenuAnchor::new(|menu, _ctx| {
            RawButton::new(Text::new("File")).on_pressed(move |ctx| menu.toggle(ctx))
        })
        .item(GestureCommand::new("W", Export))
        .style(MenuStyle::new().width(44.0))
        .boxed(),
    ));
    t.emulate(EmulatedSettings::new().text_scale(2.0));
    t.tap(&find::text("File"));
    let item = find::text("W");
    let large = t.rect(&item).height;
    let report = audited(&mut t, &[1.0, 2.0]);
    assert_eq!(judged(&report).0, [1.0, 2.0]);
    assert_eq!(told(&report), [2.0], "{report:?}");
    assert!(
        report.findings[0].detail.contains("the text \"W\""),
        "{report:?}"
    );
    t.emulate(EmulatedSettings::new());
    t.pump();
    let authored = t.rect(&item).height;
    assert!(
        large > authored,
        "the item is {large} px high at 2 and {authored} px as authored"
    );
    t.finish();
}

/// What the media query tells the views, as text.
#[derive(Clone, StatelessView)]
struct ScaleText;

impl StatelessView for ScaleText {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(format!(
            "{} {:?} {:?} {:?}",
            scale(ctx),
            MediaQuery::platform_brightness_of(ctx).expect("a brightness"),
            MediaQuery::high_contrast_of(ctx).expect("a contrast"),
            MediaQuery::motion_of(ctx).expect("a motion policy"),
        ))
    }
}

/// An emulated preference reaches the views as the host's would, takes the place of the set before
/// it, stands again after an audit, and ends with the empty set.
#[test]
fn an_emulated_preference_is_what_the_views_are_told() {
    fn shows(t: &mut Tester, emulated_settings: Option<EmulatedSettings>, told: &str) {
        if let Some(emulated_settings) = emulated_settings {
            t.emulate(emulated_settings);
            t.pump();
        }
        t.expect(&find::text(told), exists());
    }

    let mut t = mounted(ScaleText);
    shows(&mut t, None, "1 Light false Full");
    let dark = EmulatedSettings::new()
        .text_scale(1.3)
        .brightness(Brightness::Dark);
    shows(&mut t, Some(dark), "1.3 Dark false Full");
    let reduced = EmulatedSettings::new()
        .high_contrast(true)
        .motion(Motion::Reduce);
    shows(&mut t, Some(reduced), "1 Light true Reduce");
    shows(&mut t, Some(dark), "1.3 Dark false Full");
    t.audit_text_scale(&[2.0]);
    t.pump();
    shows(&mut t, None, "1.3 Dark false Full");
    shows(&mut t, Some(EmulatedSettings::new()), "1 Light false Full");
    t.finish();
}

/// A scale no window lays out at, and more of them than one audit runs, are refused with the reason
/// before anything is set.
#[test]
fn a_scale_the_protocol_refuses_is_an_error_of_the_call() {
    let nine = [1.0, 1.1, 1.2, 1.3, 1.4, 1.5, 1.6, 1.7, 1.8];
    let mut t = mounted(ScaleText);
    let refused = [
        ("no number", t.try_audit_text_scale(&[f64::NAN]).map(drop)),
        ("none at all", t.try_audit_text_scale(&[0.0]).map(drop)),
        ("nine", t.try_audit_text_scale(&nine).map(drop)),
        (
            "a set",
            t.try_emulate(EmulatedSettings::new().text_scale(-1.0)),
        ),
    ];
    for (name, refused) in refused {
        let Err(TestError::Agent { error, .. }) = refused else {
            panic!("{name}: {refused:?}");
        };
        assert_eq!(error.code, ErrorCode::InvalidArgument, "{name}: {error:?}");
    }
    t.pump();
    t.expect(&find::text("1 Light false Full"), exists());
    t.finish();
}
