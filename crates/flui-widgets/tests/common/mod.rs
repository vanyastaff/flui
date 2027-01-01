//! What several test files of this crate share: how a view is mounted, and the reads of a frame that
//! have no name in `flui_testing`.

#[allow(
    unused_imports,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub use flui_testing::fixture::{ProbeSignals, SignalProbe};

#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub mod owned_window;

#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub mod article_routes;

#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub mod paragraphs;

/// Runs a held accessibility action where the test stands: in a callback the action re-enters,
/// outside any UI runtime, or on a harness that dispatches only what it looked up itself.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn run_here(
    action: flui_semantics::SemanticsActionInvocation,
) -> Result<flui_widgets::ActionOutcome, flui_widgets::arguments::WrongArguments> {
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0424: the window's door looks an action up and runs it in one step, and the test needs time or a callback between the two"
    )]
    action.invoke()
}

/// Alternatives for a `Dismissible` under test whose alternatives are not
/// what the test is about: a context menu nobody opens, so the card keeps
/// its whole row. Its long press competes with a finger's drag, not a
/// mouse's.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn dismiss_alternatives() -> flui_widgets::GestureAlternatives {
    struct Dismiss;
    impl flui_widgets::Intent for Dismiss {}
    flui_widgets::GestureAlternatives::try_new(flui_widgets::Alternative::ContextMenu(
        flui_widgets::MenuSpec::new(
            flui_widgets::GestureCommand::new("Dismiss", Dismiss),
            |_ctx, _request| {},
        ),
    ))
    .expect("one labelled command")
}

/// Alternatives for an `InteractiveViewer` under test whose alternatives are
/// not what the test is about: zoom commands in a context menu nobody
/// opens, so the viewer keeps its whole row.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn viewer_alternatives() -> flui_widgets::GestureAlternatives {
    flui_widgets::GestureAlternatives::try_new(flui_widgets::Alternative::ContextMenu(
        flui_widgets::MenuSpec::new(
            flui_widgets::GestureCommand::new("Zoom in", flui_widgets::ZoomIntent::In),
            |_ctx, _request| {},
        )
        .item(flui_widgets::GestureCommand::new(
            "Zoom out",
            flui_widgets::ZoomIntent::Out,
        )),
    ))
    .expect("two labelled commands")
}

/// Alternatives for a `PageView` under test whose alternatives are not what
/// the test is about: page commands in a context menu nobody opens, so the
/// pager keeps its whole row.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn pager_alternatives() -> flui_widgets::GestureAlternatives {
    flui_widgets::GestureAlternatives::try_new(flui_widgets::Alternative::ContextMenu(
        flui_widgets::MenuSpec::new(
            flui_widgets::GestureCommand::new("Previous page", flui_widgets::PageIntent::Previous),
            |_ctx, _request| {},
        )
        .item(flui_widgets::GestureCommand::new(
            "Next page",
            flui_widgets::PageIntent::Next,
        )),
    ))
    .expect("two labelled commands")
}

/// The `RenderConstrainedBox`es (a `SizedBox`, a `ConstrainedBox`) of a view mounted under a
/// `flui_testing::fixture::Constrain`, in tree order: every one in the frame but the first,
/// which is the fixture's own.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn boxes_under_fixture(
    t: &mut flui_testing::scenario::Tester,
) -> Vec<flui_testing::frame::RenderGeometry> {
    let mut boxes = t
        .frame()
        .render_all::<flui_rendering::layout::Mounted<flui_objects::RenderConstrainedBox>>();
    assert!(
        !boxes.is_empty(),
        "the view is mounted under the `Constrain` fixture, whose box comes first"
    );
    boxes.remove(0);
    boxes
}

/// Whether this run holds the end of each test to a recomputation (`FLUI_TEST_RECOMPUTE`). A test
/// whose tree parts from its recomputation by what the test does on purpose says how in `reason`
/// and returns at `true`.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
#[must_use]
pub fn is_not_for_recomputation(reason: &str) -> bool {
    let asked = std::env::var_os("FLUI_TEST_RECOMPUTE").is_some_and(|asked| !asked.is_empty());
    if asked {
        eprintln!("not run, since its tree parts from its recomputation: {reason}");
    }
    asked
}

/// `view` alone in a window of `width` by `height` logical pixels.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
#[track_caller]
#[must_use]
pub fn in_window(
    view: impl flui_view::IntoView,
    width: u32,
    height: u32,
) -> flui_testing::scenario::Tester {
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
    Tester::mount_in(view, TestWindow::new(WindowSpec::new(width, height)))
}

/// `view` in a window of `width` by `height`, with what it started at mount come to rest.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
#[track_caller]
#[must_use]
pub fn settled_in_window(
    view: impl flui_view::IntoView,
    width: u32,
    height: u32,
) -> flui_testing::scenario::Tester {
    let mut t = in_window(view, width, height);
    t.wait_settled();
    t
}

/// How many views of type `V` the tree holds, by the name the inspector gives them.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn mounted_views<V>(t: &mut flui_testing::scenario::Tester) -> usize {
    let name = std::any::type_name::<V>();
    let kind = name.rsplit("::").next().unwrap_or(name);
    mounted_kind(t, kind)
}

/// How many live elements hold a view of the type named `kind`.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn mounted_kind(t: &mut flui_testing::scenario::Tester, kind: &str) -> usize {
    let tree = t.inspect_widget_tree(flui_protocol::inspect::InspectLevel::Summary);
    assert!(!tree.truncated, "the whole tree is read");
    tree.nodes.iter().filter(|node| node.kind == kind).count()
}

/// Where the frame lays out each paragraph that shows `name`, in tree order.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn texts_at(
    t: &mut flui_testing::scenario::Tester,
    name: &str,
) -> Vec<flui_foundation::geometry::Offset> {
    t.frame()
        .read_all::<flui_objects::RenderParagraph, String>(|paragraph| {
            paragraph
                .painter()
                .text()
                .map_or_default(flui_painting::typography::InlineSpan::to_plain_text)
                .to_string()
        })
        .into_iter()
        .filter(|(_, shown)| shown == name)
        .filter_map(|(geometry, _)| geometry.rect())
        .map(|bounds| flui_foundation::geometry::Offset::new(bounds.left(), bounds.top()))
        .collect::<Vec<_>>()
}

/// `view` as small as it asks to be, at the top left of the window: a root fills it otherwise.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
#[must_use]
pub fn at_the_corner(view: impl flui_view::IntoView) -> flui_testing::fixture::Constrain {
    flui_testing::fixture::Constrain::loose(flui_foundation::geometry::Size::new(4000.0, 4000.0))
        .child(view)
}

/// `view` at the size it asks for, up to `side` logical pixels each way, at the top left of the
/// tester's window.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
#[track_caller]
#[must_use]
pub fn loosely(view: impl flui_view::IntoView, side: f64) -> flui_testing::scenario::Tester {
    flui_testing::scenario::Tester::mount(
        flui_testing::fixture::Constrain::loose(flui_foundation::geometry::Size::new(side, side))
            .child(view),
    )
}

/// A frame registry of the test's own, for a scope that names another one than the window's: a
/// frame of the window does not tick it, [`Registry::frame`] does.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub struct Registry {
    pub driver: flui_animation::__runtime::AnimationRegistryDriver,
    pub clock: flui_animation::MotionClock,
    at: std::time::Duration,
}

#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
impl Registry {
    pub fn new() -> Self {
        Self {
            driver: flui_animation::__runtime::AnimationRegistryDriver::new(),
            clock: flui_animation::MotionClock::new(),
            at: std::time::Duration::ZERO,
        }
    }

    pub fn animation_registry(&self) -> flui_animation::AnimationRegistry {
        self.driver.animation_registry().clone()
    }

    /// One tick of the registry `after` the last, and the window's frame that shows it.
    pub fn frame(&mut self, t: &mut flui_testing::scenario::Tester, after: std::time::Duration) {
        self.at += after;
        self.driver.tick_all(&self.clock.frame(self.at));
        t.pump_for(after);
    }
}

/// The width of every sized box the frame lays out, in tree order.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn box_widths(t: &mut flui_testing::scenario::Tester) -> Vec<f64> {
    t.frame()
        .render_all::<flui_rendering::layout::Mounted<flui_objects::RenderConstrainedBox>>()
        .into_iter()
        .filter_map(|geometry| geometry.size)
        .map(|size| size.width)
        .collect()
}

/// Added to the clock of a tester just mounted before times that 60 Hz meets are read off the window:
/// the mount leaves the clock at 32 ms, and the tick of the display at 33.3 ms is due 0.12 ms late.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub const TICK_DUE: std::time::Duration = std::time::Duration::from_micros(1_600);

/// The opacity the window shows a rectangle of `color` at; `None` where it shows none.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn fill_opacity(
    t: &mut flui_testing::scenario::Tester,
    color: flui_painting::styling::Color,
) -> Option<f64> {
    let shown = t.frame().shown_commands();
    shown.iter().find_map(|shown| match &shown.command.op {
        flui_painting::DrawOp::Rect { paint, .. } if paint.color == color => Some(shown.opacity),
        _ => None,
    })
}

/// The size of each image the window draws, in paint order.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn drawn_image_sizes(
    t: &mut flui_testing::scenario::Tester,
) -> Vec<flui_foundation::geometry::Size> {
    let drawn = t.frame().draw_list();
    drawn
        .iter()
        .filter_map(|command| match &command.op {
            flui_painting::DrawOp::ImageRegion { region, .. } => {
                Some(command.payload(*region).dst.size())
            }
            _ => None,
        })
        .collect()
}

/// A field in a window whose input method reads and edits it through its store, as the text
/// services of Windows, macOS and iOS do. `platform` is the one whose conventions it follows.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
#[track_caller]
#[must_use]
pub fn served_on(
    view: impl flui_view::IntoView,
    platform: impl Into<Option<flui_platform::TargetPlatform>>,
) -> flui_testing::scenario::Tester {
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

    let mut spec = WindowSpec::default();
    if let Some(platform) = platform.into() {
        spec = spec.platform(platform);
    }
    let window =
        TestWindow::new(spec).text_services(flui_platform::text::store::SelectionUi::Field);
    Tester::mount_in(view, window)
}

/// [`served_on`], in a window that follows no platform's conventions.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
#[track_caller]
#[must_use]
pub fn served(view: impl flui_view::IntoView) -> flui_testing::scenario::Tester {
    served_on(view, None)
}

/// Whether the last frame drew `text` as a text of its own.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
#[track_caller]
pub fn shows(t: &mut flui_testing::scenario::Tester, text: &str) -> bool {
    !texts_at(t, text).is_empty()
}

/// `field` with a name, as an application gives each of its fields one.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn named_field(field: impl flui_view::IntoView) -> flui_widgets::Semantics {
    flui_widgets::Semantics::new().label("Field").child(field)
}

/// `view` in a window that follows the conventions of `platform` and is told its field's text.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn mounted_on(
    view: impl flui_view::IntoView,
    platform: flui_platform::TargetPlatform,
) -> flui_testing::scenario::Tester {
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

    Tester::mount_in(
        view,
        TestWindow::new(WindowSpec::default().platform(platform)),
    )
}

/// `view` filling a `platform` window of `width` by `height` whose input method serves the focused
/// field through its store and answers `ui` for who draws the selection.
#[allow(
    dead_code,
    reason = "each integration-test binary includes this module and uses a different subset of it"
)]
pub fn selection_drawn_by(
    ui: flui_platform::text::store::SelectionUi,
    view: impl flui_view::IntoView,
    (width, height): (u32, u32),
    platform: flui_platform::TargetPlatform,
) -> flui_testing::scenario::Tester {
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

    let window = TestWindow::new(WindowSpec::new(width, height).platform(platform));
    Tester::mount_in(view, window.text_services(ui))
}
