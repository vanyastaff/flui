//! `AnimatedIcon` and `AnimatedIconData`: checked data, the frame drawn at a progress (read
//! from the recorded path), the progress policy, right-to-left mirroring, the theme's size and
//! color, reduced motion, and semantics.

use std::time::Duration;

use crate::common::loosely;
use flui_animation::{AnimationController, ConstantAnimation, Cubic, MotionOverride};
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Point, Size};
use flui_objects::RenderIcon;
use flui_painting::DrawOp;
use flui_painting::paint::PathCommand;
use flui_painting::styling::Color;
use flui_testing::a11y::Role;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_widgets::{
    AnimatedIcon, AnimatedIconData, Directionality, Icon, IconCommand, IconCommandBuf, IconData,
    IconDataError, IconPath, IconPathBuf, IconTheme, IconThemeData, SizedBox,
};

/// A bar that slides down: its corner moves from (4, 4) to (4, 14) over two frames, the second
/// half of the way eased.
const BAR: AnimatedIconData = AnimatedIconData::from_static(
    24.0,
    &[0.0, 0.5, 1.0],
    &[],
    &[IconPath::new(
        &[1.0, 1.0, 0.5],
        &[
            IconCommand::move_to(&[[4.0, 4.0], [4.0, 9.0], [4.0, 14.0]]),
            IconCommand::line_to(&[[20.0, 4.0], [20.0, 9.0], [20.0, 14.0]]),
            IconCommand::cubic_to(&[
                [20.0, 6.0, 20.0, 8.0, 20.0, 8.0],
                [20.0, 11.0, 20.0, 13.0, 20.0, 13.0],
                [20.0, 16.0, 20.0, 18.0, 20.0, 18.0],
            ]),
            IconCommand::line_to(&[[4.0, 8.0], [4.0, 13.0], [4.0, 18.0]]),
            IconCommand::close(),
        ],
    )],
    true,
);

fn mount(view: impl flui_view::View) -> Tester {
    let mut t = loosely(view, 200.0);
    t.pump_for(Duration::ZERO);
    t
}

/// The one path drawn: its points, and its color.
fn drawn(t: &mut Tester) -> (Vec<Point<f64>>, Color) {
    let mut paths: Vec<_> = t
        .frame()
        .draw_list()
        .into_iter()
        .filter_map(|command| match &command.op {
            DrawOp::Path { path, paint } => Some((
                command
                    .payload(*path)
                    .commands()
                    .flat_map(|command| match command {
                        PathCommand::MoveTo(p) | PathCommand::LineTo(p) => vec![p],
                        PathCommand::CubicTo(a, b, p) => vec![a, b, p],
                        PathCommand::QuadraticTo(a, p) => vec![a, p],
                        PathCommand::Close => Vec::new(),
                    })
                    .collect::<Vec<_>>(),
                paint.color,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(paths.len(), 1, "one path: {paths:?}");
    paths.pop().expect("one path")
}

fn icon_at(progress: f64) -> AnimatedIcon {
    AnimatedIcon::new(BAR, ConstantAnimation::new(progress))
}

/// Constant data passes its check, and run-time data is refused for each rule it breaks.
#[test]
pub(crate) fn icon_data_is_checked() {
    assert_eq!(BAR.check(), Ok(()));
    let bar = |frames: Vec<[f64; 2]>| {
        IconPathBuf::new(
            vec![1.0; frames.len()],
            vec![IconCommandBuf::move_to(frames), IconCommandBuf::close()],
        )
    };
    let two = || bar(vec![[0.0, 0.0], [1.0, 1.0]]);
    let try_new = |times: Vec<f64>, paths: Vec<IconPathBuf>| {
        AnimatedIconData::try_new(24.0, times, Vec::new(), paths, false).err()
    };
    assert_eq!(try_new(vec![], vec![two()]), Some(IconDataError::Empty));
    assert_eq!(try_new(vec![0.0, 1.0], vec![]), Some(IconDataError::Empty));
    assert_eq!(
        try_new(vec![2.0, 3.0], vec![two()]),
        Some(IconDataError::Times),
        "a time line without 0 and 1"
    );
    assert_eq!(
        try_new(vec![0.0, 0.7, 0.5, 1.0], vec![bar(vec![[0.0, 0.0]; 4])]),
        Some(IconDataError::Times),
        "unordered times"
    );
    assert_eq!(
        try_new(vec![0.0, 0.5, 1.0], vec![two()]),
        Some(IconDataError::FrameCount { path: 0 }),
        "frames that do not match the times"
    );
    assert_eq!(
        try_new(vec![0.0, 1.0], vec![bar(vec![[0.0, f64::NAN], [1.0, 1.0]])]),
        Some(IconDataError::NonFinite { path: 0 })
    );
    assert_eq!(
        try_new(
            vec![0.0, 1.0],
            vec![IconPathBuf::new(
                vec![1.0, 1.5],
                vec![IconCommandBuf::move_to(vec![[0.0, 0.0]; 2])]
            )]
        ),
        Some(IconDataError::Opacity { path: 0 })
    );
    assert_eq!(
        try_new(
            vec![0.0, 1.0],
            vec![bar(vec![[-f64::MAX, 0.0], [f64::MAX, 0.0]])]
        ),
        None,
        "extreme but finite ends interpolate finitely through the middle"
    );
    assert_eq!(
        AnimatedIconData::try_new(
            24.0,
            vec![0.0, 1.0],
            vec![
                Cubic::new(0.4, 0.0, 0.2, 1.0),
                Cubic::new(0.4, 0.0, 0.2, 1.0)
            ],
            vec![two()],
            false
        )
        .err(),
        Some(IconDataError::Curves),
        "one curve per gap"
    );
    assert_eq!(
        AnimatedIconData::try_new(0.0, vec![0.0, 1.0], Vec::new(), vec![two()], false).err(),
        Some(IconDataError::ViewBox)
    );
}

/// The frame drawn at 0, 0.25, 0.5 and 1, scaled from the 24-unit view box to the icon's
/// 48 px; progress outside [0, 1] is clamped, and a progress that is not finite keeps the last
/// finite frame.
#[test]
pub(crate) fn the_frame_follows_the_progress() {
    let corner = |t: &mut Tester| drawn(t).0[0];
    let at = |progress: f64| {
        let mut t = mount(icon_at(progress).size(48.0));
        let corner = corner(&mut t);
        t.finish();
        corner
    };
    assert_eq!(at(0.0), Point::new(8.0, 8.0));
    assert_eq!(
        at(0.25),
        Point::new(8.0, 13.0),
        "a quarter of the way: half the first gap"
    );
    assert_eq!(at(0.5), Point::new(8.0, 18.0));
    assert_eq!(at(1.0), Point::new(8.0, 28.0));
    assert_eq!(at(1.5), at(1.0), "clamped above");
    assert_eq!(at(-1.0), at(0.0), "clamped below");
    assert_eq!(
        at(f64::NAN),
        at(0.0),
        "the first frame before any finite progress"
    );

    let controller = AnimationController::builder(Duration::from_millis(100)).build();
    controller.set_value(1.0).expect("no build is running");
    let mut t = loosely(AnimatedIcon::new(BAR, controller).size(48.0), 200.0);
    t.pump_for(Duration::ZERO);
    assert_eq!(corner(&mut t), Point::new(8.0, 28.0));
    let (_, color) = drawn(&mut t);
    assert!(
        (color.opacity() - 0.5).abs() < 0.01,
        "the path's opacity at the last frame"
    );
    t.finish();
}

/// The icon's size and color come from the ambient theme; data that matches the text
/// direction mirrors under right-to-left text.
#[test]
pub(crate) fn theme_and_direction_shape_the_icon() {
    let red = Color::rgb(255, 0, 0);
    let mut t = mount(IconTheme::new(
        IconThemeData::default().size(24.0).color(red),
        icon_at(0.0),
    ));
    let (points, color) = drawn(&mut t);
    assert_eq!(points[0], Point::new(4.0, 4.0), "24 px: the view box as is");
    assert_eq!(color, red);

    let mut rtl = mount(Directionality::new(
        TextDirection::Rtl,
        icon_at(0.0).size(24.0),
    ));
    assert_eq!(
        drawn(&mut rtl).0[0],
        Point::new(20.0, 4.0),
        "mirrored about the centre"
    );
    const STILL: AnimatedIconData = AnimatedIconData::from_static(
        24.0,
        &[0.0, 1.0],
        &[],
        &[IconPath::new(
            &[1.0, 1.0],
            &[
                IconCommand::move_to(&[[4.0, 4.0], [4.0, 4.0]]),
                IconCommand::close(),
            ],
        )],
        false,
    );
    let mut unmirrored = mount(Directionality::new(
        TextDirection::Rtl,
        AnimatedIcon::new(STILL, ConstantAnimation::new(0.0)).size(24.0),
    ));
    assert_eq!(
        drawn(&mut unmirrored).0[0],
        Point::new(4.0, 4.0),
        "not mirrored"
    );
    unmirrored.finish();
    rtl.finish();
    t.finish();
}

/// Under reduced motion a controller's run lands at its target on the next tick, and the icon
/// shows the target frame at once; without reduced motion it is part of the way.
#[test]
pub(crate) fn reduced_motion_shows_the_target_frame() {
    let run = |reduce: bool| {
        let mut t = loosely(SizedBox::shrink(), 200.0);
        let controller = AnimationController::builder(Duration::from_millis(400))
            .build_on(Some(&t.platform().animation_registry()));
        let icon = AnimatedIcon::new(BAR, controller.controller().clone()).size(48.0);
        t.replace_root(Constrain::loose(Size::new(200.0, 200.0)).child(icon));
        if reduce {
            t.platform().set_motion(MotionOverride::Reduce);
        }
        t.pump_for(Duration::ZERO);
        let _ = controller.controller().forward();
        t.pump_for(Duration::from_millis(16));
        t.pump_for(Duration::from_millis(16));
        let corner = drawn(&mut t).0[0];
        drop(controller);
        t.finish();
        corner
    };
    assert_eq!(run(true), Point::new(8.0, 28.0), "the target frame");
    let moving = run(false);
    assert!(
        moving.y > 8.0 && moving.y < 28.0,
        "part of the way: {moving:?}"
    );
}

/// The label lives on the icon, with no role of its own; the animation is not announced.
#[test]
pub(crate) fn the_label_lives_on_the_icon() {
    let mut t = mount(icon_at(0.5).semantic_label("Menu"));
    t.pump();
    let tree = t.platform().accessibility_tree();
    let node = tree.find_by_label("Menu").expect("the label");
    assert_ne!(node.role(), Role::Image, "an icon names what holds it");
    // A labelled node with no role is read as text: its value is its label,
    // never the animation's progress.
    assert!(
        node.value().is_none_or(|value| value == "Menu"),
        "no progress is announced: {:?}",
        node.value()
    );
    t.finish();
}

/// `IconData::match_text_direction` flips the glyph in paint under RTL: the painted glyph is
/// recorded under a transform whose x axis is negated, mapping the icon's box onto itself, and
/// LTR (or a glyph that does not match the direction) paints it unflipped.
#[test]
pub(crate) fn icon_mirrors_under_rtl() {
    /// The x scale and x translation of the transform the glyph paragraph is recorded under,
    /// relative to the icon's own offset.
    fn glyph_x_transform(direction: TextDirection, match_text_direction: bool) -> (f64, f64) {
        let data = IconData {
            match_text_direction,
            ..IconData::new(u32::from('A'))
        };
        let mut t = loosely(
            Directionality::new(direction, Icon::new(data).size(24.0)),
            200.0,
        );
        let icon = t.frame().only::<RenderIcon>().expect("one icon");
        let origin = icon.rect().expect("laid out").left();
        let transforms: Vec<_> = t
            .frame()
            .draw_list()
            .into_iter()
            .filter(|command| matches!(command.op, DrawOp::Paragraph { .. }))
            .map(|command| command.transform)
            .collect();
        assert_eq!(transforms.len(), 1, "one glyph paragraph is painted");
        t.finish();
        (transforms[0].m[0], transforms[0].m[12] - origin)
    }

    assert_eq!(
        glyph_x_transform(TextDirection::Rtl, true),
        (-1.0, 24.0),
        "RTL flips a matching glyph about the box: x -> 24 - x"
    );
    assert_eq!(
        glyph_x_transform(TextDirection::Ltr, true),
        (1.0, 0.0),
        "LTR keeps a matching glyph unflipped"
    );
    assert_eq!(
        glyph_x_transform(TextDirection::Rtl, false),
        (1.0, 0.0),
        "a glyph that does not match the direction stays unflipped under RTL"
    );
}
