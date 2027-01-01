//! The selection menu of an `EditableText`: the toolbar a touch selection
//! shows over the selection, and the popup a secondary click, the menu key
//! or assistive technology opens, each offering what the field can do now
//! and the commands a `DefaultSelectionControls` and the field add. The app
//! is a `WidgetsApp`, whose `PlainSelectionMenu` draws both, so every
//! button and item below is found and pressed as assistive technology reads
//! it.
//!
//! The tests run on the scenario tester, except nine that stay on the widget
//! harness (`HarnessScene`), each for a read or a verb the tester does not
//! give; what is missing is listed under ADR-0400 in `docs/gaps.md`:
//!
//! - `a_long_press_shows_the_toolbar_whose_copy_writes_the_clipboard`,
//!   `a_secondary_click_opens_the_popup_on_the_selection` and
//!   `the_toolbar_follows_a_scroll` read the clipboard a Copy wrote, which
//!   `TestPlatform` does not give;
//! - `assistive_technology_cuts_and_pastes_in_an_unfocused_field`,
//!   `a_toolbar_cut_at_a_field_without_the_focus_is_refused` and
//!   `an_assistive_click_on_the_toolbar_takes_it_away` read the clipboard and
//!   send a node the action `Click` or `ShowContextMenu`, which `Tester` has no
//!   verb for;
//! - `the_menu_key_and_assistive_technology_open_the_popup` sends the
//!   `ShowContextMenu` action to a node;
//! - `a_field_rebuilt_with_other_commands_closes_the_popup` and
//!   `a_field_rebuilt_without_its_menu_takes_its_toolbar_away` rebuild one
//!   field under a page that stays, by a `SignalProbe`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::Listenable;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{EdgeInsets, Offset, Rect};
use flui_interaction::focus::FocusNode;
use flui_objects::{RenderEditable, RenderFollowerLayer};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_painting::typography::TextStyle;
use flui_platform::EventTime;
use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::input::pointer::PointerButton;
use flui_protocol::geometry::{LogicalPoint, LogicalRect};
use flui_protocol::input::PointerButton as WireButton;
use flui_protocol::locator::Locator;
use flui_protocol::wire::Role as WireRole;
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_rendering::layout::Mounted;
use flui_testing::a11y::{A11yTree, Action, ActionRequest, Role, TreeId};
use flui_testing::replay::{MouseScript, PointerScript};
use flui_testing::scenario::find::One;
use flui_testing::scenario::gesture::{Gesture, Pointer, tap_at};
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{Find, TestWindow, Tester, WindowSpec, find};
use flui_view::prelude::{Signal, SignalWriteExt};
use flui_view::{BoxedView, BuildContext, ViewExt};
use flui_widgets::RepaintBoundary;
use flui_widgets::{
    Actions, CallbackAction, CaretHandle, Column, ContextMenuArea, CustomPaint,
    DefaultSelectionControls, Directionality, EditableText, Focus, GestureCommand, HandleInfo,
    Intent, LongPressSelection, MenuItem, Padding, PlainSelectionMenu, ScrollController,
    ScrollView, SelectionHandles, SelectionMenu, SelectionMenuPolicy, SelectionPopup, Semantics,
    ShowContextMenuIntent, SingleChildScrollView, SizedBox, Text, TextEditingController,
    ToolbarPlacementWatch, ToolbarSide, WidgetsApp,
};

use crate::common::paragraphs::paragraphs;
use crate::common::{LaidOut, SignalProbe, lay_out, tight};
use flui_testing::scenario::HeldPointer;

const WORDS: &str = "alpha beta gamma";
const EDITING: [&str; 4] = ["Cut", "Copy", "Paste", "Select all"];
/// The side of the square handles.
const HANDLE: f64 = 22.0;
/// How far the toolbar stands over the line.
const TOOLBAR_GAP: f64 = 8.0;

/// Square handles that note the height of the line they hang from.
#[derive(Clone, Default)]
struct Square(Rc<Cell<f64>>);

impl SelectionHandles for Square {
    fn build(&self, info: &HandleInfo, _ctx: &dyn BuildContext) -> BoxedView {
        self.0.set(info.line_height);
        SizedBox::new(HANDLE, HANDLE).boxed()
    }
}

/// Shout the selection, a command the app adds for every field.
#[derive(Clone, Copy, Debug)]
struct Shout;
impl Intent for Shout {}

/// Whisper the selection, a command one field adds.
#[derive(Clone, Copy, Debug)]
struct Whisper;
impl Intent for Whisper {}

fn style() -> TextStyle {
    TextStyle::default().with_font_size(16.0)
}

/// What the app's page shares with a test: the field's controller and focus
/// node, a node outside it, the log its actions write and the line height its
/// handles heard.
#[derive(Clone)]
struct Parts {
    controller: TextEditingController,
    field_focus: Rc<FocusNode>,
    /// A node outside the field, holding the focus somewhere else.
    elsewhere: Rc<FocusNode>,
    log: Rc<RefCell<Vec<&'static str>>>,
    line_height: Rc<Cell<f64>>,
    /// Whether the field draws [`Square`] handles, a new look each build,
    /// rather than the app's, one look across rebuilds.
    square: bool,
    /// Whether the field is heard as "Field", as an application's field is.
    named: bool,
}

impl Parts {
    fn new(square: bool, named: bool) -> Self {
        Self {
            controller: TextEditingController::with_text(WORDS),
            field_focus: FocusNode::with_debug_label("field"),
            elsewhere: FocusNode::with_debug_label("elsewhere"),
            log: Rc::default(),
            line_height: Rc::default(),
            square,
            named,
        }
    }

    /// A field over [`WORDS`] in a `WidgetsApp`, configured by `field`,
    /// under `controls` (the app's own when `None`), with `Actions` above
    /// answering [`Shout`] and [`Whisper`] into the log, the page put in
    /// `frame`.
    fn app(
        &self,
        field: impl FnOnce(EditableText) -> EditableText,
        controls: Option<fn(DefaultSelectionControls) -> DefaultSelectionControls>,
        frame: impl FnOnce(BoxedView) -> BoxedView,
    ) -> WidgetsApp {
        let editable = EditableText::new(self.controller.clone(), Rc::clone(&self.field_focus))
            .text_style(style());
        let editable = field(if self.square {
            editable.handles(Square(Rc::clone(&self.line_height)))
        } else {
            editable
        });
        let editable = if self.named {
            Semantics::new().label("Field").child(editable).boxed()
        } else {
            editable.boxed()
        };
        let content = Column::new((SizedBox::new(400.0, 40.0).child(editable),)).boxed();
        let content = match controls {
            Some(controls) => controls(DefaultSelectionControls::new(content)).boxed(),
            None => content,
        };
        let (shout, whisper, menu) = (
            Rc::clone(&self.log),
            Rc::clone(&self.log),
            Rc::clone(&self.log),
        );
        let home = Actions::new(content)
            .action(CallbackAction::new(move |_ctx, _: &Shout| {
                shout.borrow_mut().push("shout");
            }))
            .action(CallbackAction::new(move |_ctx, _: &Whisper| {
                whisper.borrow_mut().push("whisper");
            }))
            .action(CallbackAction::new(
                move |_ctx, _: &ShowContextMenuIntent| {
                    menu.borrow_mut().push("menu");
                },
            ));
        // The field sits a toolbar's room below the top, so the toolbar
        // goes over the line.
        let room = Focus::new(SizedBox::new(400.0, 80.0)).focus_node(Rc::clone(&self.elsewhere));
        WidgetsApp::new(frame(Column::new((room, home)).boxed()))
    }
}

/// A 400 by 300 window.
fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 300))
}

struct Scene {
    t: Tester,
    parts: Parts,
}

impl Scene {
    /// A field over [`WORDS`] in a `WidgetsApp`, configured by `field`,
    /// under `controls` (the app's own when `None`).
    fn with(
        field: impl FnOnce(EditableText) -> EditableText,
        controls: Option<fn(DefaultSelectionControls) -> DefaultSelectionControls>,
    ) -> Self {
        Self::framed(field, controls, |page| page)
    }

    /// [`Self::with`], the page put in `frame` before the app takes it.
    fn framed(
        field: impl FnOnce(EditableText) -> EditableText,
        controls: Option<fn(DefaultSelectionControls) -> DefaultSelectionControls>,
        frame: impl FnOnce(BoxedView) -> BoxedView,
    ) -> Self {
        Self::framed_in(field, controls, frame, window())
    }

    /// [`Self::framed`], in `window`.
    fn framed_in(
        field: impl FnOnce(EditableText) -> EditableText,
        controls: Option<fn(DefaultSelectionControls) -> DefaultSelectionControls>,
        frame: impl FnOnce(BoxedView) -> BoxedView,
        window: TestWindow,
    ) -> Self {
        let parts = Parts::new(true, true);
        let app = parts.app(field, controls, frame);
        Self {
            t: Tester::mount_in(app, window),
            parts,
        }
    }

    /// The field with every toolbar trigger on and the app's handles, whose
    /// look stays the same when the field rebuilds.
    fn app_handles() -> Self {
        let parts = Parts::new(false, true);
        let app = parts.app(
            |field| field.menu_policy(SelectionMenuPolicy::ALWAYS),
            None,
            |page| page,
        );
        Self {
            t: Tester::mount_in(app, window()),
            parts,
        }
    }

    /// The field with every toolbar trigger on, whatever the host.
    fn plain() -> Self {
        Self::with(|field| field.menu_policy(SelectionMenuPolicy::ALWAYS), None)
    }

    /// Builds the app again around the same controller, focus nodes and
    /// log, with the field configured by `field`, so it updates in place.
    fn rebuild(&mut self, field: impl FnOnce(EditableText) -> EditableText) {
        let app = self.parts.app(field, None, |page| page);
        self.t.replace_root(app);
        self.settle();
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.t.pump_for(Duration::from_millis(16));
        }
    }

    /// The field's text box in the window.
    fn editable(&mut self) -> LogicalRect {
        let rect = self
            .t
            .frame()
            .only::<RenderEditable>()
            .expect("the test mounts one field")
            .rect()
            .expect("the field is laid out and placed");
        LogicalRect::new(rect.left(), rect.top(), rect.width(), rect.height())
    }

    /// The point `width` along the field's text, at the line's middle.
    fn along(&mut self, width: f64) -> LogicalPoint {
        let editable = self.editable();
        LogicalPoint::new(editable.x + width, editable.y + editable.height / 2.0)
    }

    /// The middle of the handle under the selection's end `width` along
    /// the line: its top centre is at the bottom of the caret there.
    fn end_handle(&mut self, width: f64) -> LogicalPoint {
        let editable = self.editable();
        LogicalPoint::new(
            editable.x + width,
            editable.y + self.parts.line_height.get() + HANDLE / 2.0,
        )
    }

    /// The handles and the toolbar's follower layers in the overlay.
    fn followers(&mut self) -> usize {
        self.t
            .frame()
            .render_all::<Mounted<RenderFollowerLayer>>()
            .len()
    }

    fn long_press(&mut self, at: LogicalPoint) {
        self.t.perform(
            &Gesture::new()
                .pointer(
                    Pointer::touch(at)
                        .down()
                        .hold(Duration::from_millis(800))
                        .up(),
                )
                .build(),
        );
        self.settle();
    }

    fn tap(&mut self, at: LogicalPoint) {
        self.t.perform(&tap_at(at));
        self.settle();
    }

    fn secondary_click(&mut self, at: LogicalPoint) {
        let mouse = HeldPointer::mouse();
        mouse.press_button(&mut self.t, at, WireButton::Secondary);
        self.t.pump_for(Duration::from_millis(16));
        mouse.release_button(&mut self.t, WireButton::Secondary);
        self.settle();
    }

    fn key(&mut self, key: &str) {
        self.t.press_keys(&[key]);
        self.settle();
    }

    /// The labels of the nodes with `role`, in tree order.
    fn labels(&mut self, role: WireRole) -> Vec<String> {
        let tree = self.t.snapshot();
        nodes_below_window(&tree)
            .into_iter()
            .filter(|node| node.role == role)
            .filter_map(|node| node.name.clone())
            .collect::<Vec<String>>()
    }

    /// The toolbar's buttons; empty while no toolbar shows.
    fn toolbar(&mut self) -> Vec<String> {
        if self
            .t
            .find_all(&find::role(WireRole::Toolbar).all())
            .is_empty()
        {
            return Vec::new();
        }
        self.labels(WireRole::Button)
    }

    /// The open popup's items; empty while none is open.
    fn popup(&mut self) -> Vec<String> {
        self.labels(WireRole::MenuItem)
    }

    /// The node with `role` and `label`.
    fn labelled(role: WireRole, label: &str) -> Find<One> {
        Find::from_locator(Locator::role(role).name(label))
    }

    /// The middle of the node with `role` and `label`.
    fn center_of(&mut self, role: WireRole, label: &str) -> LogicalPoint {
        self.t.rect(&Self::labelled(role, label)).center()
    }
}

/// The width of `words` in the field's style.
fn width_of(words: &str) -> f64 {
    let mut measured = Tester::mount_in(
        WidgetsApp::new(Column::new((Text::new(words).style(style()),))),
        window(),
    );
    let width = paragraphs(&mut measured)[0].rect.width();
    measured.finish();
    width
}

/// Where the text after `prefix` begins: a paragraph's width leaves out
/// trailing spaces, so this measures the prefix with a letter after it.
fn start_of(prefix: &str) -> f64 {
    width_of(&format!("{prefix}x")) - width_of("x")
}

fn strings(labels: &[&str]) -> Vec<String> {
    labels
        .iter()
        .map(|label| (*label).to_owned())
        .collect::<Vec<String>>()
}

/// The toolbar offers only what the field can do: an obscured field copies
/// and cuts nothing, so its toolbar has Paste and Select all.
///
/// Red-check: offer every item whatever its action says (Cut and Copy
/// show).
/// ```diff
/// src/text/selection_menu/host.rs
/// -            .filter(|item| item.is_enabled())
/// ```
#[test]
pub(crate) fn the_toolbar_offers_only_what_the_field_can_do() {
    let mut scene = Scene::with(|field| field.obscure_text(true), None);
    let at = scene.along(20.0);
    scene.long_press(at);
    assert_eq!(scene.parts.controller.selection(), 0..WORDS.len());
    assert_eq!(scene.toolbar(), strings(&["Paste", "Select all"]));
    scene.t.finish();
}

/// A `DefaultSelectionControls` command and the field's own follow the
/// editing commands, and perform through the app's `Actions`.
///
/// Red-check: leave out the scope's commands (Shout is missing).
/// ```diff
/// src/text/selection_menu/host.rs
/// -            .chain(scope_commands)
/// ```
#[test]
pub(crate) fn added_commands_follow_the_editing_commands() {
    let mut scene = Scene::with(
        |field| field.menu_command(GestureCommand::new("Whisper", Whisper)),
        Some(|controls| controls.command(GestureCommand::new("Shout", Shout))),
    );
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(
        scene.toolbar(),
        strings(&["Cut", "Copy", "Paste", "Select all", "Shout", "Whisper"])
    );
    let at = scene.center_of(WireRole::Button, "Shout");
    scene.tap(at);
    assert_eq!(*scene.parts.log.borrow(), ["shout"]);
    scene.t.finish();
}

/// Dragging a handle takes the toolbar away and its release shows it again;
/// a key takes it away with the handles.
///
/// Red-check: keep the toolbar through a handle drag.
/// ```diff
/// src/text/editable_text/handles.rs
/// -        self.hide_toolbar(&mut failure);
///  failure.resume();
///  let grip = self.end_line(side).map(|(middle, _)| middle - global);
/// ```
#[test]
pub(crate) fn a_handle_drag_hides_the_toolbar_until_it_lets_go() {
    let mut scene = Scene::plain();
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.toolbar(), strings(&EDITING));

    let from = scene.end_handle(width_of("alpha beta"));
    let to = scene.end_handle(width_of("alpha beta ga"));
    let finger = HeldPointer::touch();
    finger.press(&mut scene.t, from);
    for step in 1..=12_u32 {
        let along = f64::from(step) / 12.0;
        let at = LogicalPoint::new(
            from.x + (to.x - from.x) * along,
            from.y + (to.y - from.y) * along,
        );
        finger.move_to(&mut scene.t, at);
        scene.t.pump_for(Duration::from_millis(16));
    }
    // The frames after the last move have laid out the dragged handle.
    scene.settle();
    assert!(scene.toolbar().is_empty(), "a drag takes the toolbar");
    finger.release(&mut scene.t);
    scene.settle();
    assert_eq!(scene.parts.controller.selection(), 6..13);
    assert_eq!(scene.toolbar(), strings(&EDITING), "letting go shows it");

    scene.key("ArrowLeft");
    assert!(scene.toolbar().is_empty(), "a key takes it");
    scene.t.finish();
}

/// A policy that shows the toolbar after no long press shows none, and a
/// field with no menu opens no popup though the app gives one, and leaves
/// the menu key to an enclosing answer.
///
/// Red-check: ignore the field's policy (the toolbar shows).
/// ```diff
/// src/text/editable_text/handles.rs
/// -            let toolbar = self.menu.policy().after_long_press();
/// +            let toolbar = true;
/// ```
/// Red-check: bind the menu key in a field with no menu (the enclosing
/// answer is not heard).
/// ```diff
/// src/text/selection_menu/host.rs
/// -        if let Some(host) = self.owner_opens() {
/// +        if let Some(host) = self.host.upgrade() {
/// ```
#[test]
pub(crate) fn a_policy_or_no_menu_keeps_the_menu_away() {
    let mut scene = Scene::with(|field| field.menu_policy(SelectionMenuPolicy::NEVER), None);
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.parts.controller.selection(), 6..10);
    assert_eq!(scene.toolbar(), Vec::<String>::new());
    scene.t.finish();

    let mut scene = Scene::with(EditableText::no_menu, None);
    let _ = scene.parts.field_focus.request_focus();
    scene.parts.controller.set_selection(6, 10);
    scene.settle();
    let at = scene.along(width_of("alpha be"));
    scene.secondary_click(at);
    assert_eq!(scene.popup(), Vec::<String>::new());
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.toolbar(), Vec::<String>::new());
    // The menu key goes to the enclosing answer the field would hide.
    scene.key("ContextMenu");
    assert_eq!(*scene.parts.log.borrow(), ["menu"]);
    scene.t.finish();
}

/// A tap on the caret's handle shows the toolbar with what a caret allows,
/// paste and select all, and the next tap takes it away.
///
/// Red-check: let a lift from the caret's handle do nothing (no toolbar).
/// ```diff
/// src/text/editable_text/handles.rs
/// -                    handles.caret_tapped();
/// ```
#[test]
pub(crate) fn a_tap_on_the_caret_handle_toggles_the_toolbar() {
    let mut scene = Scene::with(
        |field| {
            field
                .caret_handle(CaretHandle::on_tap())
                .menu_policy(SelectionMenuPolicy::ALWAYS)
        },
        None,
    );
    let caret = start_of("alpha ");
    let at = scene.along(caret);
    scene.tap(at);
    assert_eq!(scene.parts.controller.caret_byte_offset(), 6);
    assert_eq!(
        scene.toolbar(),
        Vec::<String>::new(),
        "a tap shows no toolbar"
    );

    let at = scene.end_handle(caret);
    scene.tap(at);
    assert_eq!(scene.toolbar(), strings(&["Paste", "Select all"]));
    let at = scene.end_handle(caret);
    scene.tap(at);
    assert_eq!(scene.toolbar(), Vec::<String>::new());
    scene.t.finish();
}

/// A field rebuilt with another command while its toolbar shows offers it
/// at once.
///
/// Red-check: leave a shown toolbar as the field's last build left it
/// (Whisper is missing).
/// ```diff
/// src/text/editable_text/handles.rs
/// -        if !self.menu.configured(post_frame.as_ref()) {
/// +        if !self.menu.configured(post_frame.as_ref()) || true {
/// ```
#[test]
pub(crate) fn a_rebuilt_field_refreshes_its_shown_toolbar() {
    let mut scene = Scene::app_handles();
    let at = scene.along(width_of("alpha be"));
    scene.long_press(at);
    assert_eq!(scene.toolbar(), strings(&EDITING));

    scene.rebuild(|field| {
        field
            .menu_policy(SelectionMenuPolicy::ALWAYS)
            .menu_command(GestureCommand::new("Whisper", Whisper))
    });
    assert_eq!(
        scene.toolbar(),
        strings(&["Cut", "Copy", "Paste", "Select all", "Whisper"])
    );
    let at = scene.center_of(WireRole::Button, "Whisper");
    scene.tap(at);
    assert_eq!(*scene.parts.log.borrow(), ["whisper"]);

    scene.rebuild(|field| field.menu_policy(SelectionMenuPolicy::ALWAYS).no_menu());
    assert_eq!(scene.toolbar(), Vec::<String>::new());
    scene.t.finish();
}

/// A press held on a command runs it when the toolbar is built again with the same labels and
/// intents, and nothing when another label or another intent takes its place.
///
/// Red-check: keep the buttons whatever they offer; make a new toolbar of every build; tell
/// commands by their labels alone, or by their intents alone.
/// ```diff
/// src/text/selection_menu/toolbar.rs
/// -    #[view(key)]
/// ```
/// ```diff
/// src/text/selection_menu/toolbar.rs
/// -    commands: ValueKey<Vec<(String, TypeId)>>,
/// +    commands: flui_foundation::UniqueKey,
/// @@
/// -            commands: ValueKey::new(
/// +            commands: { let _ = ValueKey::new(
/// @@
/// -                    .collect::<Vec<(String, TypeId)>>(),
/// -            ),
/// +                    .collect::<Vec<(String, TypeId)>>()); flui_foundation::UniqueKey::new() },
/// ```
/// ```diff
/// src/text/selection_menu/toolbar.rs
/// -                    .map(|item| (item.label().to_owned(), item.intent_type()))
/// +                    .map(|item| (item.label().to_owned(), TypeId::of::<()>()))
/// ```
/// ```diff
/// src/text/selection_menu/toolbar.rs
/// -                    .map(|item| (item.label().to_owned(), item.intent_type()))
/// +                    .map(|item| (String::new(), item.intent_type()))
/// ```
#[test]
pub(crate) fn a_press_held_on_a_command_runs_no_other() {
    let offering = |command: GestureCommand| {
        move |field: EditableText| {
            field
                .menu_policy(SelectionMenuPolicy::ALWAYS)
                .menu_command(command)
        }
    };
    let whisper = || offering(GestureCommand::new("Whisper", Whisper));
    for (name, next, ran) in [
        (
            "the same command",
            GestureCommand::new("Whisper", Whisper),
            &["whisper"][..],
        ),
        ("another command", GestureCommand::new("Shout", Shout), &[]),
        ("another intent", GestureCommand::new("Whisper", Shout), &[]),
        ("another label", GestureCommand::new("Murmur", Whisper), &[]),
    ] {
        let mut scene = Scene::app_handles();
        scene.rebuild(whisper());
        let at = scene.along(width_of("alpha be"));
        scene.long_press(at);
        let at = scene.center_of(WireRole::Button, "Whisper");
        let finger = HeldPointer::touch();
        finger.press(&mut scene.t, at);
        scene.rebuild(offering(next));
        assert_eq!(scene.toolbar().len(), 5, "{name}: the toolbar still shows");
        finger.release(&mut scene.t);
        scene.settle();
        assert_eq!(*scene.parts.log.borrow(), ran, "{name}");
        scene.t.finish();
    }
}

/// Commands wider together than the window leave the trailing ones behind
/// "More", which shows them in a column with "Back"; assistive technology
/// finds exactly the buttons that show, and choosing a hidden command
/// performs it and takes the toolbar away. A toolbar shown again starts
/// from its row.
///
/// Red-check: lay every button out (no "More" button shows).
/// ```diff
/// /crates/flui-objects/src/layout/toolbar_items.rs
/// -        let row_len = row_len(&widths, held_back, max_width);
/// +        let row_len = items;
/// ```
/// Red-check: show the row's buttons under the column (Cut is still
/// announced).
/// ```diff
/// /crates/flui-objects/src/layout/toolbar_items.rs
/// -            slot >= self.row_len
/// +            true
/// ```
#[test]
pub(crate) fn a_toolbar_wider_than_the_window_moves_its_last_commands_behind_more() {
    let mut scene = Scene::with(
        |field| {
            field
                .menu_policy(SelectionMenuPolicy::ALWAYS)
                .menu_command(GestureCommand::new("Whisper to the far corner", Whisper))
        },
        Some(|controls| controls.command(GestureCommand::new("Shout across the room", Shout))),
    );
    let word = scene.along(width_of("alpha be"));
    scene.long_press(word);
    let row = scene.toolbar();
    assert_eq!(row.first().map(String::as_str), Some("Cut"));
    assert_eq!(row.last().map(String::as_str), Some("More"));
    assert!(
        !row.iter().any(|label| label == "Whisper to the far corner"),
        "the last command is behind More: {row:?}"
    );
    let inside = |scene: &mut Scene| {
        for label in scene.toolbar() {
            let bounds = scene.t.rect(&Scene::labelled(WireRole::Button, &label));
            assert!(
                bounds.x >= 0.0 && bounds.x + bounds.width <= 400.0 && bounds.y >= 0.0,
                "{label} is inside the window: {bounds:?}"
            );
        }
    };
    inside(&mut scene);

    let at = scene.center_of(WireRole::Button, "More");
    scene.tap(at);
    let column = scene.toolbar();
    let back = scene.center_of(WireRole::Button, "Back");
    let whisper = scene.center_of(WireRole::Button, "Whisper to the far corner");
    assert!(back.y < whisper.y, "Back heads the column: {column:?}");
    assert!(
        column.contains(&"Whisper to the far corner".to_owned())
            && !column.contains(&"Cut".to_owned()),
        "the column holds what the row left over: {column:?}"
    );
    assert_eq!(
        column.len() + row.len(),
        8,
        "every command shows in one of them, beside More and Back"
    );
    inside(&mut scene);

    let at = scene.center_of(WireRole::Button, "Back");
    scene.tap(at);
    assert_eq!(scene.toolbar(), row);
    let at = scene.center_of(WireRole::Button, "More");
    scene.tap(at);
    let at = scene.center_of(WireRole::Button, "Whisper to the far corner");
    scene.tap(at);
    assert_eq!(*scene.parts.log.borrow(), ["whisper"]);
    assert_eq!(scene.toolbar(), Vec::<String>::new());

    scene.long_press(word);
    assert_eq!(
        scene.toolbar(),
        row,
        "a toolbar shown again starts from its row"
    );
    scene.t.finish();
}

/// A field reading right to left lays its toolbar out from the right,
/// though the toolbar stands in an overlay above a left-to-right page.
///
/// Red-check: build the toolbar under the overlay's direction (Cut is left
/// of Copy).
/// ```diff
/// src/text/selection_menu/toolbar.rs
/// -    let direction = host.direction();
/// +    let direction = TextDirection::Ltr;
/// ```
#[test]
pub(crate) fn the_toolbar_reads_in_the_field_s_direction() {
    let mut scene = Scene::framed(
        |field| field.menu_policy(SelectionMenuPolicy::ALWAYS),
        None,
        |page| Directionality::new(TextDirection::Rtl, page).boxed(),
    );
    let at = scene.along(390.0);
    scene.long_press(at);
    assert_eq!(scene.toolbar(), strings(&EDITING));
    let (cut, copy) = (
        scene.center_of(WireRole::Button, "Cut"),
        scene.center_of(WireRole::Button, "Copy"),
    );
    assert!(cut.x > copy.x, "Cut starts the row from the right");
    scene.t.finish();
}

/// A field rebuilt with no menu while its popup is open closes the popup.
///
/// Red-check: close a replaced look's popup only at the next opening (it
/// stays open).
/// ```diff
/// src/text/selection_menu/host.rs
/// -        if self.has_retired()
/// +        if false
/// ```
#[test]
pub(crate) fn a_field_rebuilt_without_its_menu_closes_the_popup() {
    let mut scene = Scene::plain();
    let _ = scene.parts.field_focus.request_focus();
    scene.parts.controller.set_selection(6, 10);
    scene.settle();
    let at = scene.along(width_of("alpha be"));
    scene.secondary_click(at);
    assert_eq!(scene.popup(), strings(&EDITING));

    scene.rebuild(EditableText::no_menu);
    assert_eq!(scene.popup(), Vec::<String>::new());
    scene.t.finish();
}

/// A secondary click in a field inside a `ContextMenuArea` opens the
/// field's popup alone: the field's tap wins the arena over the area's.
///
/// Red-check: attach no secondary tap of its own to the field (the area's
/// menu opens alone).
/// ```diff
/// src/text/editable_text/pointer.rs
/// -        if gestures && self.touch_handles.menu().look().is_some() {
/// +        if false {
/// ```
#[test]
pub(crate) fn a_field_s_secondary_click_wins_over_an_enclosing_menu() {
    let mut scene = Scene::framed(
        |field| field,
        None,
        |page| {
            ContextMenuArea::try_new(GestureCommand::new("Shout", Shout), [])
                .expect("one labelled command")
                .child(page)
                .boxed()
        },
    );
    let _ = scene.parts.field_focus.request_focus();
    scene.parts.controller.set_selection(6, 10);
    scene.settle();
    let at = scene.along(width_of("alpha be"));
    scene.secondary_click(at);
    assert_eq!(scene.popup(), strings(&EDITING));
    // A menu closes when its commands are built again, as `FLUI_TEST_RECOMPUTE` has them be.
    scene.key("Escape");
    scene.t.finish();
}

/// Under [`LongPressSelection::Caret`], the caret a long press placed shows
/// the toolbar over it once the touch lifts, with what a caret allows,
/// though the field shows no handle for it; choosing an item performs it
/// and takes the toolbar away. A field that shows a caret handle shows
/// both, and a policy that shows nothing after a long press shows neither.
///
/// Red-check: show the toolbar after a long press only over a selection
/// (none over the caret).
/// ```diff
/// src/text/editable_text/handles.rs
/// -                Some(Shown::Caret | Shown::CaretToolbar) => caret,
/// +                Some(Shown::Caret | Shown::CaretToolbar) => false,
/// ```
/// Red-check: show it with a handle under the caret (one follower too many).
/// ```diff
/// src/text/editable_text/handles.rs
/// -                Shown::CaretToolbar
/// +                Shown::Caret
/// ```
#[test]
pub(crate) fn a_caret_long_press_shows_the_toolbar_over_the_caret() {
    let caret = |handle: CaretHandle, policy: SelectionMenuPolicy| {
        let mut scene = Scene::with(
            move |field| {
                field
                    .caret_handle(handle)
                    .long_press(LongPressSelection::Caret)
                    .menu_policy(policy)
            },
            None,
        );
        let at = scene.along(width_of("alpha be"));
        scene.long_press(at);
        assert_eq!(
            scene.parts.controller.selection(),
            8..8,
            "the press placed a caret"
        );
        scene
    };

    let mut bare = caret(CaretHandle::NEVER, SelectionMenuPolicy::ALWAYS);
    assert_eq!(bare.toolbar(), strings(&["Paste", "Select all"]));
    let mut handled = caret(CaretHandle::on_tap(), SelectionMenuPolicy::ALWAYS);
    assert_eq!(handled.toolbar(), strings(&["Paste", "Select all"]));
    assert_eq!(
        bare.followers() + 1,
        handled.followers(),
        "no handle under the caret of a field that shows none"
    );
    handled.t.finish();

    let at = bare.center_of(WireRole::Button, "Select all");
    bare.tap(at);
    assert_eq!(bare.parts.controller.selection(), 0..WORDS.len());
    assert_eq!(bare.toolbar(), Vec::<String>::new());
    bare.t.finish();

    let mut quiet = caret(CaretHandle::NEVER, SelectionMenuPolicy::NEVER);
    assert_eq!(quiet.toolbar(), Vec::<String>::new());
    assert_eq!(quiet.followers(), 0, "nothing follows the caret");
    quiet.t.finish();
}

/// A long press where no word is, in an empty field or past the text, leaves a
/// caret and offers what applies there, so an empty field can be pasted into.
///
/// Red-check: count only a caret press as one that leaves a caret.
/// ```diff
/// src/text/editable_text/handles.rs
/// -.is_some_and(|(selection, _, _)| selection.is_empty());
/// +.is_none();
/// ```
#[test]
pub(crate) fn a_word_long_press_in_an_empty_field_offers_paste() {
    for handle in [CaretHandle::NEVER, CaretHandle::on_tap()] {
        let mut scene = Scene::with(
            |field| {
                field
                    .caret_handle(handle)
                    .long_press(LongPressSelection::Word)
                    .menu_policy(SelectionMenuPolicy::ALWAYS)
            },
            None,
        );
        scene.parts.controller.clear();
        let at = scene.along(40.0);
        scene.long_press(at);
        assert_eq!(scene.parts.controller.selection(), 0..0);
        assert!(
            scene.toolbar().contains(&"Paste".to_owned()),
            "{handle:?}: {:?}",
            scene.toolbar()
        );
        scene.t.finish();
    }
}

/// Where the toolbar stands against the line of a selection: its bottom
/// [`TOOLBAR_GAP`] over the line, or its top [`TOOLBAR_BELOW_GAP`] under the
/// line, at the depth of the handle hanging there.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stands {
    Over,
    Under,
}

/// How far under the line a toolbar under the selection stands.
const TOOLBAR_BELOW_GAP: f64 = 20.0;

impl Scene {
    /// Whether the toolbar stands as `stands` against the field's line.
    fn assert_toolbar_stands(&mut self, stands: Stands, what: &str) {
        let bar = self.t.rect(&find::role(WireRole::Toolbar));
        let line = self.editable();
        let (edge, expected) = match stands {
            Stands::Over => (bar.y + bar.height, line.y - TOOLBAR_GAP),
            Stands::Under => (
                bar.y,
                line.y + self.parts.line_height.get() + TOOLBAR_BELOW_GAP,
            ),
        };
        assert!(
            (edge - expected).abs() < 0.5,
            "{what}: the toolbar stands {stands:?} the line at {expected}: {bar:?}"
        );
    }
}

/// The colours [`PointingMenu`] marks the selection in, over it and under it.
const MARK_OVER: Color = Color::rgb(250, 0, 0);
const MARK_UNDER: Color = Color::rgb(0, 0, 250);

/// A look that draws the plain toolbar and a 4 px mark centred where FLUI
/// says the selection is, in [`MARK_OVER`] from a toolbar over it and
/// [`MARK_UNDER`] from one under it. Its painter never asks to repaint on a
/// rebuild. A `cached` one stands behind a repaint boundary of its own, so a
/// mark that follows a move is one the placement's notice repainted.
#[derive(Debug, Clone, Copy)]
struct PointingMenu {
    cached: bool,
}

impl SelectionMenu for PointingMenu {
    fn toolbar(
        &self,
        items: &[MenuItem],
        placement: &ToolbarPlacementWatch,
        ctx: &dyn BuildContext,
    ) -> BoxedView {
        let pointing = CustomPaint::new()
            .foreground_painter(PointAt(placement.clone()))
            .child(PlainSelectionMenu.toolbar(items, placement, ctx));
        if self.cached {
            RepaintBoundary::new().child(pointing).boxed()
        } else {
            pointing.boxed()
        }
    }

    fn popup(&self) -> Rc<dyn SelectionPopup> {
        PlainSelectionMenu.popup()
    }
}

#[derive(Debug)]
struct PointAt(ToolbarPlacementWatch);

impl CustomPainter for PointAt {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        if let Some(placement) = self.0.get() {
            let color = match placement.side() {
                ToolbarSide::Above => MARK_OVER,
                ToolbarSide::Below => MARK_UNDER,
            };
            let at = placement.anchor();
            ctx.canvas().draw_rect(
                Rect::from_ltwh(at.dx - 2.0, at.dy - 2.0, 4.0, 4.0),
                &Paint::fill(color),
            );
        }
    }

    fn should_repaint(&self, _old_delegate: &dyn CustomPainter) -> bool {
        false
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        Some(Rc::new(self.0.clone()))
    }
}

impl Scene {
    /// Where [`PointingMenu`] marks the selection, and from which side.
    fn mark(&mut self) -> (Stands, LogicalPoint) {
        let drawn = self
            .t
            .frame()
            .draw_commands(&find::root())
            .expect("the window is drawn");
        let marks = [(Stands::Over, MARK_OVER), (Stands::Under, MARK_UNDER)]
            .into_iter()
            .flat_map(|(stands, color)| {
                drawn
                    .rects_of(color)
                    .into_iter()
                    .map(move |rect| (stands, rect))
            })
            .collect::<Vec<(Stands, Rect)>>();
        let [(stands, rect)] = marks.as_slice() else {
            panic!("the look draws one mark: {marks:?}");
        };
        (*stands, LogicalPoint::new(rect.center().x, rect.center().y))
    }

    /// Whether the mark stands off the edge of the toolbar's strip on the side it
    /// names, [`TOOLBAR_GAP`] over the line and [`TOOLBAR_BELOW_GAP`] under it, both as
    /// the frame drew them: the placement drawn is the one the toolbar was drawn at.
    fn assert_mark_beside_toolbar(&mut self, what: &str) {
        let strip = self
            .t
            .frame()
            .draw_commands(&find::role(WireRole::Toolbar))
            .expect("the toolbar shows")
            .rects()
            .first()
            .map(|(rect, _)| *rect)
            .expect("the plain toolbar draws its strip first");
        let bar = LogicalRect::new(strip.left(), strip.top(), strip.width(), strip.height());
        let (side, at) = self.mark();
        let (off, gap) = match side {
            Stands::Over => (at.y - (bar.y + bar.height), TOOLBAR_GAP),
            Stands::Under => (bar.y - at.y, TOOLBAR_BELOW_GAP),
        };
        assert!(
            (off - gap).abs() < 0.5,
            "{what}: the mark stands {gap} {side:?} the toolbar: {at:?}, \
             toolbar {bar:?}"
        );
    }

    /// Whether the mark is from the side `stands` at the middle of the
    /// selection `middle` along the line: on the line's top from over it,
    /// on its bottom from under it.
    fn assert_marked(&mut self, stands: Stands, middle: f64, what: &str) {
        let line = self.editable();
        let y = match stands {
            Stands::Over => line.y,
            Stands::Under => line.y + self.parts.line_height.get(),
        };
        let (side, at) = self.mark();
        assert!(
            side == stands && (at.x - (line.x + middle)).abs() < 0.5 && (at.y - y).abs() < 0.5,
            "{what}: the look is told the toolbar stands {stands:?} the selection at \
             ({}, {y}): {side:?} at {at:?}",
            line.x + middle
        );
    }
}

/// The toolbar centres between the x of the selection's two ends, and with a safe
/// area over the line it goes under the line, clear of the end's handle.
/// With room on neither side inside the safe area it keeps its height and
/// goes on the roomier side, over the line, moved down to stay
/// [`TOOLBAR_GAP`] inside the safe area. The look is told the side and where
/// the selection is from the toolbar.
///
/// Red-check: centre the toolbar on the selection's start (it stands half
/// the selected word to the left).
/// ```diff
/// src/text/selection_menu/toolbar.rs
/// -        Point::new(under.dx, under.dy + HANDLE_ROOM),
/// +        Point::new(over.dx, under.dy + HANDLE_ROOM),
/// ```
/// Red-check: place it in the whole overlay (the second row stands over the
/// line, in the safe area).
/// ```diff
/// src/text/selection_menu/toolbar.rs
/// -                PlacementArea::of(ctx),
/// +                PlacementArea::default(),
/// ```
/// Red-check: leave out the handle's clearance (the second row stands 8 under
/// the line).
/// ```diff
/// src/text/selection_menu/toolbar.rs
/// -        Point::new(under.dx, under.dy + HANDLE_ROOM),
/// +        Point::new(under.dx, under.dy),
/// ```
/// Red-check: shrink it to the roomier side (the third row's toolbar is
/// shorter).
/// ```diff
/// src/text/selection_menu/toolbar.rs
/// -        .no_fit(NoFit::Overlap)
/// +        .no_fit(NoFit::Shrink)
/// ```
#[test]
pub(crate) fn the_toolbar_centres_over_the_selection_and_keeps_clear_of_the_safe_area() {
    // The middle of "beta", which a long press in it selects.
    let middle = f64::midpoint(start_of("alpha "), width_of("alpha beta"));
    let mut height = None;
    for (name, safe_area, stands) in [
        ("room over the line", EdgeInsets::ZERO, Some(Stands::Over)),
        (
            "a safe area over the line",
            EdgeInsets::new(70.0, 0.0, 0.0, 0.0),
            Some(Stands::Under),
        ),
        (
            "room on neither side",
            EdgeInsets::new(30.0, 0.0, 140.0, 0.0),
            None,
        ),
    ] {
        // A wide window and the field away from its left edge, so the
        // centred toolbar meets no edge.
        let mut scene = Scene::framed_in(
            |field| field.menu_policy(SelectionMenuPolicy::ALWAYS),
            Some(|controls| controls.menu(PointingMenu { cached: false })),
            |page| Padding::only(300.0, 0.0, 0.0, 0.0).child(page).boxed(),
            TestWindow::new(WindowSpec::new(800, 300).safe_area(safe_area)),
        );
        let at = scene.along(width_of("alpha be"));
        scene.long_press(at);
        assert_eq!(scene.toolbar(), strings(&EDITING), "{name}");
        let bar = scene.t.rect(&find::role(WireRole::Toolbar));
        let centre = scene.editable().x + middle;
        assert!(
            (bar.x + bar.width / 2.0 - centre).abs() < 1.0,
            "{name}: the toolbar centres at {centre}: {bar:?}"
        );
        if let Some(stands) = stands {
            scene.assert_toolbar_stands(stands, name);
            scene.assert_marked(stands, middle, name);
            height.get_or_insert(bar.height);
        } else {
            let height = height.expect("an earlier row measured the toolbar");
            assert!(
                (bar.y - (safe_area.top + TOOLBAR_GAP)).abs() < 0.5
                    && (bar.height - height).abs() < 0.5,
                "{name}: the toolbar keeps its height {height} at the safe area's top: {bar:?}"
            );
            scene.assert_marked(Stands::Over, middle, name);
        }
        scene.t.finish();
    }
}

/// A toolbar a scroll pushed under the selection stays there while a
/// scroll back leaves room over the line only just, and goes back over the
/// line once the room there has some to spare. A look's mark painted with the
/// toolbar stands beside it in every frame; one behind a repaint boundary
/// follows each move by the placement's notice alone.
///
/// Red-check: place the toolbar afresh on each rebuild (it goes back over
/// the line at the first scroll back).
/// ```diff
/// src/text/selection_menu/toolbar.rs
/// -                self.placement.clone(),
/// +                PlacementMemory::new(),
/// ```
#[test]
pub(crate) fn the_toolbar_goes_back_over_the_selection_once_it_has_room_to_spare() {
    type Controls = fn(DefaultSelectionControls) -> DefaultSelectionControls;
    let looks: [(&str, Controls); 2] = [
        ("painted with the toolbar", |controls| {
            controls.menu(PointingMenu { cached: false })
        }),
        ("behind a repaint boundary", |controls| {
            controls.menu(PointingMenu { cached: true })
        }),
    ];
    for (look, controls) in looks {
        let scroll = ScrollController::new();
        let page = scroll.clone();
        let mut scene = Scene::framed(
            |field| field.menu_policy(SelectionMenuPolicy::ALWAYS),
            Some(controls),
            move |content| {
                SingleChildScrollView::new()
                    .controller(page)
                    .child(Column::new((
                        SizedBox::new(400.0, 100.0),
                        content,
                        SizedBox::new(400.0, 600.0),
                    )))
                    .boxed()
            },
        );
        let at = scene.along(width_of("alpha be"));
        scene.long_press(at);
        scene.assert_toolbar_stands(Stands::Over, "shown");
        let middle = f64::midpoint(start_of("alpha "), width_of("alpha beta"));
        scene.assert_marked(Stands::Over, middle, "shown");
        let height = scene.t.rect(&find::role(WireRole::Toolbar)).height;
        // The scroll at which the room over the line, inside the margin, is
        // the toolbar's height.
        let fits = scene.editable().y - 2.0 * TOOLBAR_GAP - height;
        for (offset, stands, what) in [
            (fits + 20.0, Stands::Under, "no room over the line"),
            (fits - 4.0, Stands::Under, "4 to spare over the line"),
            (fits - 20.0, Stands::Over, "20 to spare over the line"),
        ] {
            let what = format!("{look}, {what}");
            scroll.jump_to(offset).expect("no build is running");
            // Both a direct painter and one behind a repaint boundary draw
            // each placement in the frame that made it.
            for frame in 0..4 {
                scene.t.pump_for(Duration::from_millis(16));
                scene.assert_mark_beside_toolbar(&format!("{what}, frame {frame}"));
            }
            assert_eq!(scene.toolbar(), strings(&EDITING), "{what}");
            scene.assert_toolbar_stands(stands, &what);
            scene.assert_marked(stands, middle, &what);
        }
        scene.t.finish();
    }
}

// ============================================================================
// Tests that stay on the widget harness
// ============================================================================

struct HarnessScene {
    laid: LaidOut,
    controller: TextEditingController,
    field_focus: Rc<FocusNode>,
    /// A node outside the field, holding the focus somewhere else.
    elsewhere: Rc<FocusNode>,
    log: Rc<RefCell<Vec<&'static str>>>,
}
impl HarnessScene {
    /// A field over [`WORDS`] in a `WidgetsApp`, configured by `field`,
    /// under `controls` (the app's own when `None`), with `Actions` above
    /// answering [`Shout`] and [`Whisper`] into the log. Semantics on.
    fn with(
        field: impl FnOnce(EditableText) -> EditableText,
        controls: Option<fn(DefaultSelectionControls) -> DefaultSelectionControls>,
    ) -> Self {
        Self::framed(field, controls, |page| page)
    }

    /// [`Self::with`], the page put in `frame` before the app takes it.
    fn framed(
        field: impl FnOnce(EditableText) -> EditableText,
        controls: Option<fn(DefaultSelectionControls) -> DefaultSelectionControls>,
        frame: impl FnOnce(BoxedView) -> BoxedView,
    ) -> Self {
        let parts = Parts::new(true, false);
        let mut laid = lay_out(parts.app(field, controls, frame), tight(400.0, 300.0));
        laid.enable_semantics();
        laid.pump();
        Self {
            laid,
            controller: parts.controller,
            field_focus: parts.field_focus,
            elsewhere: parts.elsewhere,
            log: parts.log,
        }
    }

    /// The field with every toolbar trigger on, whatever the host.
    fn plain() -> Self {
        Self::with(|field| field.menu_policy(SelectionMenuPolicy::ALWAYS), None)
    }

    fn tree(&self) -> A11yTree {
        self.laid.a11y_tree().expect("semantics enabled")
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.laid.pump_for(Duration::from_millis(16));
        }
    }

    fn editable(&self) -> flui_foundation::RenderId {
        self.laid.find_all_by_render_type("RenderEditable")[0]
    }

    /// The point `width` along the field's text, at the line's middle.
    fn along(&self, width: f64) -> Offset<f64> {
        let editable = self.editable();
        let height = self.laid.size(editable).height;
        self.laid.absolute_offset(editable) + Offset::new(width, height / 2.0)
    }

    fn long_press(&mut self, at: Offset<f64>) {
        self.laid
            .replay(&PointerScript::long_press(at, Duration::from_millis(800)));
        self.settle();
    }

    fn tap(&mut self, at: Offset<f64>) {
        self.laid.replay(&PointerScript::tap(at));
        self.settle();
    }

    fn secondary_click(&mut self, at: Offset<f64>) {
        let click = MouseScript::new("secondary click")
            .press_button(at, PointerButton::SECONDARY)
            .wait(Duration::from_millis(16))
            .release()
            .build()
            .expect("the click releases its button");
        self.laid.replay(&click);
        self.settle();
    }

    fn click(&mut self, at: Offset<f64>) {
        let click = MouseScript::new("click")
            .press(at)
            .wait(Duration::from_millis(16))
            .release()
            .build()
            .expect("the click releases its button");
        self.laid.replay(&click);
        self.settle();
    }

    fn key(&mut self, key: NamedKey) {
        let manager = self.laid.focus_manager();
        for state in [KeyState::Down(KeyPress::First), KeyState::Up] {
            let event = KeyEvent::new(
                state,
                Key::Named(key),
                Code::Unidentified,
                EventTime::from_nanos(0),
            );
            let _ = manager.dispatch_key_event(&event);
        }
        self.settle();
    }

    /// The labels of the nodes with `role`, in tree order.
    fn labels(&self, role: Role) -> Vec<String> {
        self.tree()
            .nodes()
            .filter(|node| node.role() == role)
            .filter_map(|node| node.label().map(str::to_owned))
            .collect::<Vec<String>>()
    }

    /// The toolbar's buttons; empty while no toolbar shows.
    fn toolbar(&self) -> Vec<String> {
        if self.tree().find(Role::Toolbar).is_err() {
            return Vec::new();
        }
        self.labels(Role::Button)
    }

    /// The open popup's items; empty while none is open.
    fn popup(&self) -> Vec<String> {
        self.labels(Role::MenuItem)
    }

    /// The middle of the node with `role` and `label`.
    fn center_of(&self, role: Role, label: &str) -> Offset<f64> {
        let tree = self.tree();
        let node = tree
            .find_by_role_and_label(role, label)
            .unwrap_or_else(|error| panic!("{label} is shown: {error}"));
        let bounds = tree.window_bounds(&node).expect("the node has bounds");
        Offset::new(
            f64::midpoint(bounds.x0, bounds.x1),
            f64::midpoint(bounds.y0, bounds.y1),
        )
    }
}

/// A long press selects a word and shows the toolbar over it with the
/// editing commands; Copy writes the selection to the clipboard and takes
/// the toolbar away, leaving the selection.
///
/// Red-check: show no toolbar after a long press (no toolbar node).
/// ```diff
/// src/text/editable_text/handles.rs
/// -            if toolbar && over {
/// +            if false {
/// ```
/// Red-check: place it unclamped (it hangs off the left edge).
/// ```diff
/// /crates/flui-platform/src/window/popup.rs
/// -        let x = within(
/// -            x,
/// -            child.width,
/// -            (inside.left(), inside.right()),
/// -            direction == TextDirection::Ltr,
/// -        );
/// ```
#[test]
pub(crate) fn a_long_press_shows_the_toolbar_whose_copy_writes_the_clipboard() {
    let mut scene = HarnessScene::plain();
    scene.long_press(scene.along(width_of("alpha be")));
    assert_eq!(scene.controller.selection(), 6..10);
    assert_eq!(scene.toolbar(), strings(&EDITING));
    let tree = scene.tree();
    let bar = tree.find(Role::Toolbar).expect("a toolbar shows");
    let bar = tree.window_bounds(&bar).expect("the toolbar has bounds");
    let line_top = scene.laid.absolute_offset(scene.editable()).dy;
    assert!(
        (bar.y1 - (line_top - TOOLBAR_GAP)).abs() < 0.5,
        "the toolbar stands over the line: {bar:?}"
    );
    // Centred over the word, it would hang off the window's left edge.
    assert!(
        (bar.x0 - TOOLBAR_GAP).abs() < 0.5,
        "the toolbar is kept inside the window: {bar:?}"
    );

    scene.tap(scene.center_of(Role::Button, "Copy"));
    assert_eq!(scene.laid.clipboard().text().as_deref(), Some("beta"));
    assert!(
        scene.toolbar().is_empty(),
        "a chosen item takes the toolbar"
    );
    assert_eq!(
        scene.controller.selection(),
        6..10,
        "copy keeps the selection"
    );
}

/// A secondary click on the selection keeps it and opens the popup with the
/// editing commands; one elsewhere moves the caret there first, so only
/// Paste and Select all are offered. Choosing Copy copies.
///
/// Red-check: let a secondary press start the selection drag (the click on
/// the selection collapses it, and Cut and Copy are missing).
/// ```diff
/// src/text/editable_text/pointer.rs
/// -            self.handles.menu().secondary_down(position, at);
/// -            return;
/// +            self.handles.menu().secondary_down(position, at);
/// ```
#[test]
pub(crate) fn a_secondary_click_opens_the_popup_on_the_selection() {
    let mut scene = HarnessScene::plain();
    let _ = scene.field_focus.request_focus();
    scene.controller.set_selection(6, 10);
    scene.settle();

    scene.secondary_click(scene.along(width_of("alpha be")));
    assert_eq!(scene.controller.selection(), 6..10);
    assert_eq!(scene.popup(), strings(&EDITING));
    scene.click(scene.center_of(Role::MenuItem, "Copy"));
    assert_eq!(scene.laid.clipboard().text().as_deref(), Some("beta"));
    assert!(scene.popup().is_empty(), "a chosen item closes the popup");

    scene.controller.set_selection(6, 10);
    scene.settle();
    scene.secondary_click(scene.along(width_of("alpha beta")));
    assert_eq!(scene.controller.selection(), 6..10, "a click on its end");
    scene.key(NamedKey::Escape);

    scene.secondary_click(scene.along(width_of("alpha beta ga")));
    assert!(!scene.controller.has_selection(), "the caret moved there");
    assert_eq!(scene.popup(), strings(&["Paste", "Select all"]));
    scene.key(NamedKey::Escape);
    assert!(scene.popup().is_empty(), "Escape closes the popup");
}

/// The menu key in a focused field and assistive technology's
/// `ShowContextMenu` on it open the popup.
///
/// Red-check: leave `ShowContextMenuIntent` unbound in the field (the key
/// opens nothing).
/// ```diff
/// src/text/editable_text.rs
/// -                erased_action::<ShowContextMenuIntent>(ShowSelectionMenu::new(
/// -                    self.touch_handles.menu(),
/// -                    enclosing.as_ref(),
/// -                )),
/// ```
#[test]
pub(crate) fn the_menu_key_and_assistive_technology_open_the_popup() {
    let mut scene = HarnessScene::plain();
    let _ = scene.field_focus.request_focus();
    scene.controller.set_selection(0, 5);
    scene.settle();

    scene.key(NamedKey::ContextMenu);
    assert_eq!(scene.popup(), strings(&EDITING));
    assert!(scene.log.borrow().is_empty(), "the field answers the key");
    scene.key(NamedKey::Escape);
    assert_eq!(scene.popup(), Vec::<String>::new());

    // Assistive technology may open the menu of a field without the focus;
    // the field takes it, so paste and the edits act on it.
    let _ = scene.elsewhere.request_focus();
    scene.settle();
    assert!(!scene.field_focus.has_focus());
    let field = scene
        .tree()
        .nodes()
        .find(|node| node.role() == Role::TextInput)
        .expect("the field's node")
        .id();
    assert!(
        scene
            .tree()
            .nodes()
            .any(|node| node.id() == field && node.supports_action(Action::ShowContextMenu)),
        "the field offers ShowContextMenu"
    );
    scene
        .laid
        .invoke_semantics_action(ActionRequest {
            action: Action::ShowContextMenu,
            target_tree: TreeId::ROOT,
            target_node: field,
            data: None,
        })
        .expect("the field takes ShowContextMenu");
    scene.settle();
    assert_eq!(scene.popup(), strings(&EDITING));
    // The popup holds the focus while open and gives it back on closing.
    scene.key(NamedKey::Escape);
    assert!(scene.field_focus.has_focus(), "the menu focused the field");
}

/// The key each platform opens a context menu with opens the popup of the focused field: a Mac's
/// keyboard has no Menu key, so Control+Enter does it there, and it types no line.
#[test]
pub(crate) fn each_platforms_key_opens_the_popup() {
    use flui_platform::TargetPlatform;
    use flui_view::environment::PlatformConvention;

    for (platform, key) in [
        (TargetPlatform::MacOS, "Control+Enter"),
        (TargetPlatform::iOS, "Control+Enter"),
        (TargetPlatform::Android, "ContextMenu"),
        (TargetPlatform::Windows, "Shift+F10"),
    ] {
        let mut scene = Scene::framed(
            |field| field,
            None,
            |page| PlatformConvention::new(platform, page).boxed(),
        );
        let _ = scene.parts.field_focus.request_focus();
        scene.parts.controller.set_selection(0, 5);
        scene.settle();
        scene.key(key);
        assert_eq!(scene.popup(), strings(&EDITING), "{platform:?}: {key}");
        assert_eq!(scene.parts.controller.text(), WORDS, "{platform:?}");
        scene.key("Escape");
        assert_eq!(scene.popup(), Vec::<String>::new(), "{platform:?}");
        scene.t.finish();

        // A touch shows the toolbar, whose items take no focus: it names the same key, that of
        // the text's platform, though it stands in the overlay above that convention.
        let mut scene = HarnessScene::framed(
            |field| field.menu_policy(SelectionMenuPolicy::ALWAYS),
            None,
            |page| PlatformConvention::new(platform, page).boxed(),
        );
        scene.long_press(scene.along(width_of("alpha be")));
        assert!(!scene.toolbar().is_empty(), "{platform:?}: a toolbar");
        let named = scene
            .tree()
            .nodes()
            .filter(|node| node.raw().has_popup() == Some(accesskit::HasPopup::Menu))
            .find_map(|node| node.raw().keyboard_shortcut().map(str::to_owned))
            .unwrap_or_default();
        assert!(
            named.split(' ').any(|named| named == key),
            "{platform:?}: the toolbar names {named:?}, and {key} opens the menu"
        );
    }
}

/// Assistive technology cuts and pastes in a field that does not hold the
/// focus: it opens the field's popup, which focuses the field, and clicks
/// Cut, then Paste. The cut deletes once the clipboard took the text, and
/// the paste puts it back, both under the one rule their answers re-check.
///
/// Red-check: open the popup for assistive technology without focusing the
/// field first (the cut and the paste are refused at its start).
/// ```diff
/// src/text/editable_text/field_view.rs
/// -                focus.focus(ctx);
/// ```
#[test]
pub(crate) fn assistive_technology_cuts_and_pastes_in_an_unfocused_field() {
    let mut scene = HarnessScene::plain();
    scene.controller.set_selection(0, 5);
    let _ = scene.elsewhere.request_focus();
    scene.settle();
    assert!(!scene.field_focus.has_focus());

    let assistive_click = |scene: &mut HarnessScene, action: Action, role: Option<(Role, &str)>| {
        let tree = scene.tree();
        let target = match role {
            Some((role, label)) => tree
                .find_by_role_and_label(role, label)
                .ok()
                .map(|node| node.id()),
            None => tree
                .nodes()
                .find(|node| node.role() == Role::TextInput)
                .map(|node| node.id()),
        }
        .expect("the node assistive technology acts on");
        scene
            .laid
            .invoke_semantics_action(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node: target,
                data: None,
            })
            .expect("the node takes the action");
        scene.settle();
    };

    assistive_click(&mut scene, Action::ShowContextMenu, None);
    assistive_click(&mut scene, Action::Click, Some((Role::MenuItem, "Cut")));
    assert_eq!(scene.laid.clipboard().text().as_deref(), Some("alpha"));
    assert!(
        !scene.controller.text().starts_with("alpha"),
        "the cut deleted what the clipboard took"
    );

    scene.controller.set_caret_byte_offset(0);
    assistive_click(&mut scene, Action::ShowContextMenu, None);
    assistive_click(&mut scene, Action::Click, Some((Role::MenuItem, "Paste")));
    assert_eq!(scene.controller.text(), WORDS, "the paste put it back");
}

/// A toolbar's Cut clicked after the field lost the focus is refused, as a
/// paste is: nothing is written and nothing deleted, rather than the
/// clipboard taking text the cut's answer then never deletes.
///
/// Red-check: let the cut start at a field without the focus (the clipboard
/// takes "beta" and the field keeps it).
/// ```diff
/// src/text/editable_text/clipboard.rs
/// -            && (intent == CopySelectionTextIntent::Copy || self.admits_edit())
/// ```
#[test]
pub(crate) fn a_toolbar_cut_at_a_field_without_the_focus_is_refused() {
    let mut scene = HarnessScene::plain();
    scene.long_press(scene.along(width_of("alpha be")));
    assert_eq!(scene.toolbar(), strings(&EDITING));
    let cut = scene
        .tree()
        .find_by_role_and_label(Role::Button, "Cut")
        .expect("the toolbar offers Cut")
        .id();
    let _ = scene.elsewhere.request_focus();
    assert!(!scene.field_focus.has_focus());
    scene
        .laid
        .invoke_semantics_action(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: cut,
            data: None,
        })
        .expect("the button takes Click");
    scene.settle();
    assert_eq!(scene.laid.clipboard().text(), None, "nothing was written");
    assert_eq!(scene.controller.text(), WORDS, "nothing was deleted");
}

/// Assistive technology's click on a toolbar button performs it and takes
/// the toolbar away, as a tap does.
///
/// Red-check: leave the toolbar up after an item is chosen (it stays).
/// ```diff
/// src/text/selection_menu/toolbar.rs
/// -        .map(|item| item.when_chosen(Rc::clone(&chosen)))
/// +        .map(|item| item)
/// ```
#[test]
pub(crate) fn an_assistive_click_on_the_toolbar_takes_it_away() {
    let mut scene = HarnessScene::plain();
    scene.long_press(scene.along(width_of("alpha be")));
    assert_eq!(scene.toolbar(), strings(&EDITING));

    let tree = scene.tree();
    let copy = tree
        .find_by_role_and_label(Role::Button, "Copy")
        .expect("the toolbar offers Copy")
        .id();
    scene
        .laid
        .invoke_semantics_action(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: copy,
            data: None,
        })
        .expect("the button takes Click");
    scene.settle();
    assert_eq!(scene.laid.clipboard().text().as_deref(), Some("beta"));
    assert_eq!(scene.toolbar(), Vec::<String>::new());
}

/// The toolbar moves with the selection when the page scrolls under it: a
/// tap where Copy went copies. Scrolled to the window's top, it is placed
/// again, under the line.
///
/// Red-check: hear only a leader's resize (the scrolled toolbar leaves the
/// window).
/// ```diff
/// src/text/editable_text/handles.rs
/// -                        let placed = rebuilt || (moved && handles.menu.toolbar_shown());
/// +                        let placed = rebuilt;
/// ```
#[test]
pub(crate) fn the_toolbar_follows_a_scroll() {
    let scroll = ScrollController::new();
    let page = scroll.clone();
    let mut scene = HarnessScene::framed(
        |field| field.menu_policy(SelectionMenuPolicy::ALWAYS),
        None,
        move |content| {
            // Room over the field, so the scrolled toolbar still stands
            // over the line, and below it, so the page scrolls.
            let room = SizedBox::new(400.0, 100.0);
            SingleChildScrollView::new()
                .controller(page)
                .child(Column::new((room, content, SizedBox::new(400.0, 600.0))))
                .boxed()
        },
    );
    scene.long_press(scene.along(width_of("alpha be")));
    assert_eq!(scene.toolbar(), strings(&EDITING));
    let copy = scene.center_of(Role::Button, "Copy");

    let rise = 60.0;
    scroll.jump_to(rise).expect("no build is running");
    scene.settle();
    scene.tap(copy - Offset::new(0.0, rise));
    assert_eq!(scene.laid.clipboard().text().as_deref(), Some("beta"));

    // Scrolled up to the window's top, the line leaves no room over it:
    // the toolbar is placed again, under the selection.
    scene.long_press(scene.along(width_of("alpha be")));
    scroll.jump_to(150.0).expect("no build is running");
    scene.settle();
    let tree = scene.tree();
    let bar = tree.find(Role::Toolbar).expect("a toolbar shows");
    let bar = tree.window_bounds(&bar).expect("the toolbar has bounds");
    let line = scene.laid.absolute_offset(scene.editable()).dy;
    assert!(bar.y0 > line, "the toolbar went under the line: {bar:?}");
    scene.tap(scene.center_of(Role::Button, "Select all"));
    assert_eq!(scene.controller.selection(), 0..WORDS.len());
}

/// A field rebuilt with other commands while its popup is open closes the
/// popup, which offered the old ones. Only the field rebuilds, so the
/// app's look stays the same.
///
/// Red-check: close the open popup only when the look changes (it stays,
/// without Whisper).
/// ```diff
/// src/text/selection_menu/host.rs
/// -        if changed && same_look {
/// +        if false {
/// ```
#[test]
pub(crate) fn a_field_rebuilt_with_other_commands_closes_the_popup() {
    let controller = TextEditingController::with_text(WORDS);
    let field_focus = FocusNode::with_debug_label("field");
    let whisper = Rc::new(Cell::new(false));
    let count: Rc<RefCell<Option<Signal<u32>>>> = Rc::default();
    let probe = {
        let (controller, field_focus) = (controller.clone(), Rc::clone(&field_focus));
        let (whisper, count) = (Rc::clone(&whisper), Rc::clone(&count));
        SignalProbe::new(move |signals| {
            count.replace(Some(signals.count));
            let field =
                EditableText::new(controller.clone(), Rc::clone(&field_focus)).text_style(style());
            let field = if whisper.get() {
                field.menu_command(GestureCommand::new("Whisper", Whisper))
            } else {
                field
            };
            SizedBox::new(400.0, 40.0).child(field)
        })
    };
    let log: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let home = Actions::new(Column::new((probe.view(),)))
        .action(CallbackAction::new(|_ctx, _: &Whisper| {}));
    let page = Column::new((SizedBox::new(400.0, 80.0), home));
    let mut laid = lay_out(WidgetsApp::new(page), tight(400.0, 300.0));
    laid.enable_semantics();
    laid.pump();
    let mut scene = HarnessScene {
        laid,
        controller,
        field_focus,
        elsewhere: FocusNode::with_debug_label("elsewhere"),
        log,
    };
    let _ = scene.field_focus.request_focus();
    scene.controller.set_selection(6, 10);
    scene.settle();
    scene.secondary_click(scene.along(width_of("alpha be")));
    assert_eq!(scene.popup(), strings(&EDITING));

    whisper.set(true);
    let signal = count.borrow().expect("the probe built");
    probe
        .write(|ctx| signal.set(ctx, 1))
        .expect("the probe's signal takes it");
    scene.settle();
    assert_eq!(scene.popup(), Vec::<String>::new());
    scene.secondary_click(scene.along(width_of("alpha be")));
    assert_eq!(
        scene.popup(),
        strings(&["Cut", "Copy", "Paste", "Select all", "Whisper"])
    );
}

/// A field rebuilt with no menu while its toolbar shows takes the toolbar
/// away, though its handles look the same. Only the field rebuilds.
///
/// Red-check: only show the toolbar again after a rebuild, without taking it
/// away first (the old toolbar stays).
/// ```diff
/// src/text/editable_text/handles.rs
/// -        self.hide_toolbar(&mut failure);
///  self.show_toolbar(&mut failure);
/// ```
#[test]
pub(crate) fn a_field_rebuilt_without_its_menu_takes_its_toolbar_away() {
    let controller = TextEditingController::with_text(WORDS);
    let field_focus = FocusNode::with_debug_label("field");
    let off = Rc::new(Cell::new(false));
    let count: Rc<RefCell<Option<Signal<u32>>>> = Rc::default();
    let probe = {
        let (controller, field_focus) = (controller.clone(), Rc::clone(&field_focus));
        let (off, count) = (Rc::clone(&off), Rc::clone(&count));
        SignalProbe::new(move |signals| {
            count.replace(Some(signals.count));
            let field = EditableText::new(controller.clone(), Rc::clone(&field_focus))
                .text_style(style())
                .menu_policy(SelectionMenuPolicy::ALWAYS);
            let field = if off.get() { field.no_menu() } else { field };
            SizedBox::new(400.0, 40.0).child(field)
        })
    };
    let page = Column::new((SizedBox::new(400.0, 80.0), probe.view()));
    let mut laid = lay_out(WidgetsApp::new(page), tight(400.0, 300.0));
    laid.enable_semantics();
    laid.pump();
    let mut scene = HarnessScene {
        laid,
        controller,
        field_focus,
        elsewhere: FocusNode::with_debug_label("elsewhere"),
        log: Rc::default(),
    };
    scene.long_press(scene.along(width_of("alpha be")));
    assert_eq!(scene.toolbar(), strings(&EDITING));

    off.set(true);
    let signal = count.borrow().expect("the probe built");
    probe
        .write(|ctx| signal.set(ctx, 1))
        .expect("the probe's signal takes it");
    scene.settle();
    assert_eq!(scene.toolbar(), Vec::<String>::new());
    assert_eq!(scene.controller.selection(), 6..10, "the selection stays");
}
