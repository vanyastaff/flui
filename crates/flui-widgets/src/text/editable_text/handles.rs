//! Touch handles of an editable text: a handle under the caret after a tap
//! ([`CaretHandle`] decides whether, and for how long), and one under each
//! end of a selection a touch made. They go in the nearest
//! [`Overlay`](crate::Overlay), each pinned under its end by a layer link
//! the field's [`RenderEditable`](flui_objects::RenderEditable) publishes,
//! and look as a [`SelectionArea`](crate::SelectionArea)'s do.

use flui_foundation::Subscription;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::{Rc, Weak};
use std::time::Duration;

use super::obscuring::{source_position_at_global, source_word_range_at_global};
use super::{CompositionCommit, EditableText, PlatformSelection};
#[cfg(doc)]
use crate::DefaultSelectionControls;
use crate::interaction::actions::ActionChain;
use crate::interaction::recognizer_attachment::RecognizerAttachment;
use crate::interaction::{DragSlot, GestureDetector, Listener};
use crate::overlay::{InsertPosition, OverlayEntry, OverlayHandle};
use crate::surface_point::surface_point_in_root;
use crate::text::controller::TextEditingController;
use crate::text::selection_area::handles::{LinkFollower, Look, play_step, run_direction_at};
use crate::text::text_store::with_editable_global;
use crate::text::{
    MagnifierChoice, MagnifierInfo, MenuHost, MenuSettings, PopupOrigin, SelectionMagnifier,
    ToolbarAnchors, editing_commands,
};
use crate::{HandleInfo, HandleSide, Positioned, SelectionHandles, Stack};
use flui_animation::{
    Animation, AnimationController, AnimationRegistry, AnimationStatus, DrivenController,
};
use flui_foundation::geometry::Offset;
use flui_foundation::panic::FirstPanic;
use flui_foundation::{ChangeNotifier, Listenable, TextDirection};
use flui_interaction::gesture::{GestureEndReason, GestureRecognizer, LongPressGestureRecognizer};
use flui_interaction::haptics::HapticsHandle;
use flui_interaction::pointer::HitTestBehavior;
use flui_layer::LayerLink;
use flui_painting::typography::TextPosition;
use flui_platform::TargetPlatform;
use flui_platform::input::capabilities::PointerKindSet;
use flui_rendering::pipeline::{LeaderWatch, PipelineCell};
use flui_view::environment::GesturePolicy;
use flui_view::prelude::*;
use flui_view::{BoxedView, View, ViewExt};

/// Whether a tap in an editable text shows a handle under its caret, which
/// a drag moves, and how long it stays without a touch.
///
/// A tap with a touch places the caret; [`for_platform`](Self::for_platform)
/// follows each platform's own fields: Android shows the handle and hides it
/// after four seconds without a touch, Windows shows it until the next key,
/// and iOS and macOS show none (their caret moves by a long press). A handle
/// also goes on a key, a mouse press, the focus leaving, or a change of the
/// text or the selection the handle did not make.
///
/// # Examples
///
/// ```rust
/// # use std::time::Duration;
/// # use flui_widgets::CaretHandle;
/// let shown_briefly = CaretHandle::on_tap().hide_after(Duration::from_secs(2));
/// assert_eq!(shown_briefly.hides_after(), Some(Duration::from_secs(2)));
/// assert!(!CaretHandle::NEVER.shows_on_tap());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaretHandle {
    shows_on_tap: bool,
    hide_after: Option<Duration>,
}

impl CaretHandle {
    /// No caret handle: a tap places the caret and shows nothing.
    pub const NEVER: Self = Self {
        shows_on_tap: false,
        hide_after: None,
    };

    /// How long an Android field shows its caret handle without a touch.
    const ANDROID_TIMEOUT: Duration = Duration::from_secs(4);

    /// A handle shown by a tap, until a key, a press elsewhere or the
    /// focus leaving takes it.
    #[must_use]
    pub const fn on_tap() -> Self {
        Self {
            shows_on_tap: true,
            hide_after: None,
        }
    }

    /// Also hide the handle once `timeout` has passed without a touch on it.
    #[must_use]
    pub const fn hide_after(mut self, timeout: Duration) -> Self {
        self.hide_after = Some(timeout);
        self
    }

    /// The caret handle `platform`'s own text fields show.
    #[must_use]
    pub const fn for_platform(platform: TargetPlatform) -> Self {
        match platform {
            TargetPlatform::iOS | TargetPlatform::MacOS => Self::NEVER,
            TargetPlatform::Windows => Self::on_tap(),
            _ => Self::on_tap().hide_after(Self::ANDROID_TIMEOUT),
        }
    }

    /// Whether a tap shows the handle.
    #[must_use]
    pub const fn shows_on_tap(&self) -> bool {
        self.shows_on_tap
    }

    /// How long the handle stays without a touch, if it hides by itself.
    #[must_use]
    pub const fn hides_after(&self) -> Option<Duration> {
        self.hide_after
    }
}

/// What a touch long press in an editable text selects, and what the same
/// touch moves as it drags. Either way the magnifier shows over the moving
/// end while the touch is down, and the handles show once it lifts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LongPressSelection {
    /// The word under the finger; dragging extends the selection word by
    /// word, keeping the pressed word. Android's and the desktop's.
    Word,
    /// A caret under the finger; dragging moves it between characters.
    /// iOS's.
    Caret,
}

impl LongPressSelection {
    /// What a long press selects in `platform`'s own text fields.
    #[must_use]
    pub const fn for_platform(platform: TargetPlatform) -> Self {
        match platform {
            TargetPlatform::iOS => Self::Caret,
            _ => Self::Word,
        }
    }
}

/// Which handles a field shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShownHandles {
    /// The one under the caret.
    Caret,
    /// One under each end of the selection.
    Selection,
    /// None: the caret, published for the toolbar over it alone, as a
    /// long press that placed it leaves a field that shows no caret
    /// handle. It goes with the toolbar.
    CaretToolbar,
}

/// What a touch that moves what it selected holds: a long press, or the drag of a double tap.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Press {
    /// The word it selected, which the touch extends from.
    Word(Range<usize>),
    /// The word a double tap selected, which its drag extends from.
    TappedWord(Range<usize>),
    /// The caret it placed, which the touch moves.
    Caret,
}

impl EditableText {
    /// A touch selection (a long press, as [`Self::long_press`] says, a
    /// double tap or a drag) shows a handle under each end, and a
    /// tap one under the caret as [`Self::caret_handle`] says; dragging a
    /// handle moves its end. They show in the nearest
    /// [`Overlay`](crate::Overlay), and none without one.
    #[must_use]
    pub fn handles(mut self, handles: impl SelectionHandles) -> Self {
        self.handles = Some(Rc::new(handles));
        self
    }

    /// Show `magnifier` while a finger drags a handle, in place of the
    /// nearest [`DefaultSelectionControls`]' or the platform's
    /// ([`PlainMagnifier::for_platform`](crate::text::PlainMagnifier::for_platform)).
    #[must_use]
    pub fn magnifier(mut self, magnifier: impl SelectionMagnifier) -> Self {
        self.magnifier = Some(MagnifierChoice::Show(Rc::new(magnifier)));
        self
    }

    /// Show no magnifier while a finger drags a handle, though a
    /// [`DefaultSelectionControls`] above or the platform gives one.
    #[must_use]
    pub fn no_magnifier(mut self) -> Self {
        self.magnifier = Some(MagnifierChoice::Hide);
        self
    }

    /// Whether a tap shows a handle under the caret, in place of the
    /// nearest [`DefaultSelectionControls`]' choice or the platform's
    /// ([`CaretHandle::for_platform`] of the [`PlatformConvention`](flui_view::environment::PlatformConvention)).
    #[must_use]
    pub fn caret_handle(mut self, caret_handle: CaretHandle) -> Self {
        self.caret_handle = Some(caret_handle);
        self
    }

    /// What a touch long press selects, and the same touch then moves, in
    /// place of the nearest [`DefaultSelectionControls`]' choice or the
    /// platform's ([`LongPressSelection::for_platform`] of the [`PlatformConvention`](flui_view::environment::PlatformConvention)).
    #[must_use]
    pub fn long_press(mut self, selection: LongPressSelection) -> Self {
        self.long_press = Some(selection);
        self
    }
}

/// What a field's handles reach in the field: its render object, its
/// controller and how its text is masked. Set once the field is mounted.
pub(super) struct HandleParts {
    pub(super) pipeline: Option<PipelineCell>,
    pub(super) inner_anchor: flui_objects::SubtreeAnchor,
    pub(super) controller: Rc<RefCell<TextEditingController>>,
    pub(super) obscure: Rc<Cell<bool>>,
    pub(super) obscuring_character: Rc<Cell<char>>,
    /// Rebuilds the field, which publishes the links of shown handles.
    pub(super) repaint: ChangeNotifier,
    pub(super) commit: CompositionCommit,
    pub(super) post_frame: Option<flui_scheduler::PostFrameHandle>,
    /// While the platform draws the field's selection UI, the handles, the
    /// magnifier and the toolbar show nothing, a touch under way when the
    /// platform took over included.
    pub(super) platform_selection: Rc<PlatformSelection>,
}

/// A field's handles: which are shown, the links the field publishes its
/// ends under, and the overlay entry that holds them while shown.
pub(super) struct FieldHandles {
    shown_handles: Cell<Option<ShownHandles>>,
    links: [LayerLink; 2],
    overlay: RefCell<Option<OverlayHandle>>,
    entry: RefCell<Option<OverlayEntry>>,
    look: RefCell<Option<Look>>,
    caret_handle: Cell<CaretHandle>,
    /// Where a handle drag holds its end, relative to the contact.
    grip: Cell<Option<(HandleSide, Offset<f64>)>>,
    /// The controller's selection, caret and revision the handles were last
    /// shown or moved for: any other change, an edit of the text that keeps
    /// the offsets included, takes them away.
    expected: RefCell<Option<(Range<usize>, TextPosition, u64)>>,
    /// While the handles change the controller themselves, the revision
    /// their own change makes. A change a listener makes in reply has a
    /// later revision and counts as an outside edit.
    own_revision: Cell<Option<u64>>,
    /// Set while a finger rests on a handle.
    held: Cell<bool>,
    parts: RefCell<Option<HandleParts>>,
    /// Hides the caret handle once its time without a touch is up.
    timer: RefCell<DrivenController>,
    timer_status: RefCell<Option<Subscription>>,
    animation_registry: RefCell<Option<AnimationRegistry>>,
    /// What a long press, or the drag of a double tap, selected, which the same touch moves.
    press: RefCell<Option<Press>>,
    /// What a long press selects, resolved at the field's last build.
    press_selects: Cell<LongPressSelection>,
    /// The end that press moves, which the magnifier shows
    /// over before the handles show.
    pressing: Cell<Option<HandleSide>>,
    /// The field's long-press recognizer, which [`Self::abandon`] cancels.
    long_press: RefCell<Weak<LongPressGestureRecognizer>>,
    /// Rebuild shown handles when the ends they follow change after a
    /// layout, so a handle sized from its line follows a new line height.
    watches: RefCell<Vec<(LeaderWatch, flui_foundation::Subscription)>>,
    warned: Cell<bool>,
    /// What a handle drag shows over the dragged end, resolved at the
    /// field's last build.
    magnifier: RefCell<Option<Rc<dyn SelectionMagnifier>>>,
    /// How far along the line from the dragged end the drag's magnifier
    /// sits: where the finger holds the end, less where the end is.
    magnifier_along: Cell<f64>,
    /// What a handle drag plays a step over a character with.
    haptics: RefCell<Option<HapticsHandle>>,
    /// The field's selection menu, whose toolbar shows over shown handles.
    menu: Rc<MenuHost>,
    /// Whether the finger on a handle has dragged it since it touched.
    touch_dragged: Cell<bool>,
}

impl FieldHandles {
    pub(super) fn new() -> Rc<Self> {
        Rc::new(Self {
            shown_handles: Cell::new(None),
            links: [LayerLink::new(), LayerLink::new()],
            overlay: RefCell::new(None),
            entry: RefCell::new(None),
            look: RefCell::new(None),
            caret_handle: Cell::new(CaretHandle::for_platform(TargetPlatform::Unknown)),
            grip: Cell::new(None),
            expected: RefCell::new(None),
            own_revision: Cell::new(None),
            held: Cell::new(false),
            parts: RefCell::new(None),
            timer: RefCell::new(
                AnimationController::builder(CaretHandle::ANDROID_TIMEOUT)
                    .debug_label("EditableText.caret_handle")
                    .build_on(None),
            ),
            timer_status: RefCell::new(None),
            animation_registry: RefCell::new(None),
            press: RefCell::new(None),
            press_selects: Cell::new(LongPressSelection::Word),
            pressing: Cell::new(None),
            long_press: RefCell::new(Weak::new()),
            watches: RefCell::new(Vec::new()),
            warned: Cell::new(false),
            menu: Rc::new(MenuHost::default()),
            touch_dragged: Cell::new(false),
            magnifier: RefCell::new(None),
            magnifier_along: Cell::new(0.0),
            haptics: RefCell::new(None),
        })
    }

    /// The field's selection menu.
    pub(super) fn menu(&self) -> &Rc<MenuHost> {
        &self.menu
    }

    /// Shows the menu's toolbar over shown handles, when the field has a
    /// menu; it follows its items' enablement while it shows.
    fn show_toolbar(self: &Rc<Self>, failure: &mut FirstPanic) {
        if self.shown_handles.get().is_none() {
            return;
        }
        let handles = Rc::downgrade(self);
        let changed: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(handles) = handles.upgrade() {
                let mut failure = FirstPanic::new();
                handles.refresh(&mut failure);
                failure.resume();
            }
        });
        if self.menu.start_toolbar(&changed) {
            self.refresh(failure);
        }
    }

    /// Resolves the field's menu in its build, its items performing
    /// through `chain`, the field's actions: a retired popup closes after
    /// the frame, and a shown toolbar shows the new items, follows their
    /// enablement, or goes with the look. A change of the field's direction
    /// builds the shown handles and magnifier again for the new one.
    pub(super) fn menu_configured(
        self: &Rc<Self>,
        ctx: &dyn BuildContext,
        settings: &MenuSettings,
        chain: Option<ActionChain>,
        origin: &PopupOrigin,
    ) {
        let editing = editing_commands(ctx);
        let owner = "an EditableText";
        let direction = self.menu.direction();
        (self.menu).configure(ctx, settings, &editing, chain, origin, owner);
        let mut failure = FirstPanic::new();
        // The handles and the magnifier are built for the field's direction:
        // a shown one is built again for the new one.
        if self.menu.direction() != direction {
            self.refresh(&mut failure);
        }
        let post_frame = self
            .parts
            .borrow()
            .as_ref()
            .and_then(|parts| parts.post_frame.clone());
        if !self.menu.configured(post_frame.as_ref()) {
            failure.resume();
            return;
        }
        // Taken away first, so a menu turned off leaves no toolbar.
        self.hide_toolbar(&mut failure);
        self.show_toolbar(&mut failure);
        self.drop_bare_caret(&mut failure);
        failure.resume();
    }

    fn hide_toolbar(&self, failure: &mut FirstPanic) {
        if self.menu.stop_toolbar() {
            self.refresh(failure);
        }
    }

    /// The toolbar was dismissed (an item chosen, a tap away): a caret
    /// published for it alone goes with it.
    fn toolbar_dismissed(&self, failure: &mut FirstPanic) {
        if self.shown_handles.get() == Some(ShownHandles::CaretToolbar) {
            self.hide(failure);
        } else {
            self.hide_toolbar(failure);
        }
    }

    /// A caret published for the toolbar alone goes when no toolbar shows
    /// over it: the menu has none, or a wake failed before it showed.
    fn drop_bare_caret(&self, failure: &mut FirstPanic) {
        if self.shown_handles.get() == Some(ShownHandles::CaretToolbar)
            && !self.menu.toolbar_shown()
        {
            self.hide(failure);
        }
    }

    /// The caret's handle was tapped: the toolbar shows, or goes when it
    /// showed, as the menu's policy lets a tap show it.
    fn caret_tapped(self: &Rc<Self>) {
        let mut failure = FirstPanic::new();
        if self.menu.toolbar_shown() {
            self.hide_toolbar(&mut failure);
        } else if self.menu.policy().on_caret_handle_tap() {
            self.show_toolbar(&mut failure);
        }
        failure.resume();
    }

    /// Mounts the handles on the field: what they reach, and the timer that
    /// hides a caret handle.
    pub(super) fn mount(self: &Rc<Self>, parts: HandleParts) {
        let post_frame = parts.post_frame.clone();
        let pipeline = parts.pipeline.clone();
        *self.parts.borrow_mut() = Some(parts);
        if let (Some(pipeline), Some(post_frame)) = (&pipeline, &post_frame) {
            let watches: Vec<(LeaderWatch, flui_foundation::Subscription)> = self
                .links
                .iter()
                .zip([HandleSide::Start, HandleSide::End])
                .enumerate()
                .map(|(index, (&link, side))| {
                    let watch = pipeline.watch_leader(link, post_frame.clone());
                    let handles = Rc::downgrade(self);
                    // The handles follow a move by themselves; their look
                    // depends on the leader's size and on the direction
                    // it is built for, and the toolbar's placement
                    // against the overlay on where the leader stands (its
                    // transform). A change of the clips alone, a window
                    // resize among them, places nothing again.
                    let geometry = watch.geometry();
                    let built = Cell::new((
                        geometry.map(|geometry| geometry.size),
                        self.handle_direction(self.shown_side(side)),
                    ));
                    let stands = Cell::new(geometry.and_then(|geometry| geometry.transform));
                    let listening = watch.listen(Rc::new(move || {
                        let Some(handles) = handles.upgrade() else {
                            return;
                        };
                        let geometry = handles
                            .watches
                            .borrow()
                            .get(index)
                            .and_then(|(watch, _)| watch.geometry());
                        let now = (
                            geometry.map(|geometry| geometry.size),
                            handles.handle_direction(handles.shown_side(side)),
                        );
                        let rebuilt = built.replace(now) != now;
                        let at = geometry.and_then(|geometry| geometry.transform);
                        let moved = stands.replace(at) != at;
                        let placed = rebuilt || (moved && handles.menu.toolbar_shown());
                        if handles.shown_handles.get().is_some() && placed {
                            let mut failure = FirstPanic::new();
                            handles.refresh(&mut failure);
                            failure.resume();
                        }
                    }));
                    (watch, listening)
                })
                .collect();
            *self.watches.borrow_mut() = watches;
        }
        let handles = Rc::downgrade(self);
        let subscription = self
            .timer
            .borrow()
            .controller()
            .listen_status(Rc::new(move |status| {
                if status != AnimationStatus::ForwardSettled {
                    return;
                }
                let handles = handles.clone();
                let hide = move |_timing: &flui_scheduler::FrameTiming| {
                    let Some(handles) = handles.upgrade() else {
                        return;
                    };
                    // A stopped timer settles too: only one whose time
                    // ran out, with no finger on the handle, hides it.
                    let ran_out = handles.timer.borrow().controller().value() >= 1.0;
                    if handles.shown_handles.get() == Some(ShownHandles::Caret)
                        && handles.grip.get().is_none()
                        && !handles.held.get()
                        && ran_out
                    {
                        let mut failure = FirstPanic::new();
                        handles.hide(&mut failure);
                        failure.resume();
                    }
                };
                // Out of the timer's own delivery: hiding rebuilds the field.
                if let Some(post_frame) = &post_frame {
                    let _ = post_frame.schedule(hide);
                }
            }));
        *self.timer_status.borrow_mut() = Some(subscription);
    }

    /// Whether a contact presses the text on, past a long press, or drags a handle.
    pub(super) fn are_held(&self) -> bool {
        self.press.borrow().is_some() || self.grip.get().is_some()
    }

    /// The links the field publishes its ends under: the caret under the
    /// first while the caret handle shows, both while the selection's do
    /// or a long press shows the magnifier over the end it moves.
    pub(super) fn published_links(&self) -> (Option<LayerLink>, Option<LayerLink>) {
        match (self.shown_handles.get(), self.pressing.get()) {
            (Some(ShownHandles::Caret | ShownHandles::CaretToolbar), _) => {
                (Some(self.links[0]), None)
            }
            (Some(ShownHandles::Selection), _) | (None, Some(_)) => {
                (Some(self.links[0]), Some(self.links[1]))
            }
            (None, None) => (None, None),
        }
    }

    /// Follows the overlay the handles go in and the registry their timer
    /// runs on; a moved overlay takes shown handles away.
    pub(super) fn set_scope(
        &self,
        overlay: Option<OverlayHandle>,
        animation_registry: Option<AnimationRegistry>,
        haptics: Option<HapticsHandle>,
    ) {
        *self.haptics.borrow_mut() = haptics;
        let moved = match (self.overlay.borrow().as_ref(), overlay.as_ref()) {
            (Some(old), Some(new)) => !old.is_same(new),
            (None, None) => false,
            _ => true,
        };
        let mut failure = FirstPanic::new();
        if moved {
            self.hide(&mut failure);
            *self.overlay.borrow_mut() = overlay;
        }
        if let Err(error) = self.timer.borrow_mut().rebind(animation_registry.as_ref()) {
            tracing::error!(%error, "an editable text's caret handle lost its frame registry");
        }
        *self.animation_registry.borrow_mut() = animation_registry;
        failure.resume();
    }

    /// Sets what the handles look like and when the caret's shows,
    /// rebuilding shown handles when the look changed.
    pub(super) fn set_look(self: &Rc<Self>, look: Look, caret_handle: CaretHandle) {
        let retimed =
            self.caret_handle.replace(caret_handle).hides_after() != caret_handle.hides_after();
        let old = self.look.borrow_mut().replace(look.clone());
        let mut failure = FirstPanic::new();
        if self.shown_handles.get() == Some(ShownHandles::Caret) && !caret_handle.shows_on_tap() {
            self.hide(&mut failure);
        } else {
            // A shown caret handle runs on the new timeout from now, or
            // stops running out; an unchanged policy keeps its time. This
            // runs in the field's build, where the timer can't change, so
            // after the frame.
            let post_frame = self
                .parts
                .borrow()
                .as_ref()
                .and_then(|parts| parts.post_frame.clone());
            if retimed && let Some(post_frame) = post_frame {
                let handles = Rc::downgrade(self);
                let _ = post_frame.schedule(move |_timing: &flui_scheduler::FrameTiming| {
                    if let Some(handles) = handles.upgrade() {
                        handles.restart_timer();
                    }
                });
            }
            if !old.is_some_and(|old| old.same(&look)) {
                self.refresh(&mut failure);
            }
        }
        failure.resume();
    }

    /// Rebuilds the handles when a drag shows a magnifier, which comes or
    /// goes with the drag; a wake that fails is held in `failure`.
    pub(super) fn refresh_magnifier(&self, failure: &mut FirstPanic) {
        if self.magnifier.borrow().is_some() {
            self.refresh(failure);
        }
    }

    /// Sets what a long press selects; one under way keeps what it began
    /// with.
    pub(super) fn set_long_press(&self, selection: LongPressSelection) {
        self.press_selects.set(selection);
    }

    /// Sets what a handle drag shows over its end, rebuilding the handles
    /// when a drag shows another one now.
    pub(super) fn set_magnifier(&self, magnifier: Option<Rc<dyn SelectionMagnifier>>) {
        let old = self.magnifier.replace(magnifier);
        let same = match (&old, &*self.magnifier.borrow()) {
            (Some(old), Some(new)) => Rc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if !same && self.grip.get().is_some() {
            let mut failure = FirstPanic::new();
            self.refresh(&mut failure);
            failure.resume();
        }
    }

    /// Shows the handles a touch left: the caret's while nothing is
    /// selected, when the field shows one, else the selection's. A field
    /// that shows no caret handle publishes the caret alone when
    /// `bare_caret`, for a toolbar the caller shows. Without an overlay
    /// there are none, which a debug build reports once.
    pub(super) fn show_for_touch(self: &Rc<Self>, bare_caret: bool, failure: &mut FirstPanic) {
        if self.platform_draws() {
            return;
        }
        let Some((selection, caret, revision)) = self.controller_state() else {
            return;
        };
        let shown_handles = if selection.is_empty() {
            if self.caret_handle.get().shows_on_tap() {
                ShownHandles::Caret
            } else if bare_caret {
                ShownHandles::CaretToolbar
            } else {
                self.hide(failure);
                return;
            }
        } else {
            ShownHandles::Selection
        };
        // A new touch takes the toolbar the last one showed.
        self.menu.stop_toolbar();
        let overlay = self.overlay.borrow().clone();
        let Some(overlay) = overlay else {
            if cfg!(debug_assertions) && !self.warned.replace(true) {
                tracing::warn!("an EditableText shows no touch handles: no Overlay is above it");
            }
            return;
        };
        *self.expected.borrow_mut() = Some((selection, caret, revision));
        self.shown_handles.set(Some(shown_handles));
        self.restart_timer();
        let entry = self.entry_to_insert();
        // The handles are recorded before the overlay and the field hear of
        // them, so a wake that fails there leaves state `hide` clears.
        match entry {
            Some(entry) => {
                failure.contain(|| overlay.insert(&entry, &InsertPosition::Top));
            }
            None => self.refresh(failure),
        }
        self.repaint_field(failure);
    }

    /// A new overlay entry for the handles, recorded as theirs, when they
    /// have none yet; the caller inserts it.
    fn entry_to_insert(self: &Rc<Self>) -> Option<OverlayEntry> {
        if self.entry.borrow().is_some() {
            return None;
        }
        let handles = Rc::downgrade(self);
        let entry = OverlayEntry::new(move |_ctx| {
            HandlesView {
                handles: handles.clone(),
            }
            .boxed()
        });
        *self.entry.borrow_mut() = Some(entry.clone());
        Some(entry)
    }

    /// Whether the platform draws the field's selection UI now, as the
    /// field's [`PlatformSelection`] says.
    fn platform_draws(&self) -> bool {
        self.parts
            .borrow()
            .as_ref()
            .is_some_and(|parts| parts.platform_selection.is_active())
    }

    /// The platform took the field's selection UI over: what the field
    /// shows of its own goes, and [`Self::platform_draws`] keeps any more
    /// from showing while the platform holds it.
    pub(super) fn platform_took_over(&self, failure: &mut FirstPanic) {
        self.abandon(failure);
        failure.contain(|| self.menu.close());
    }

    /// The field stopped taking touches here (it was disabled, given another
    /// controller, or lost the focus): the handles go, and a long press
    /// waiting for its deadline or under way is cancelled, so it selects
    /// nothing later. The handles go first, so the cancelled press finds no
    /// word to show handles for.
    pub(super) fn abandon(&self, failure: &mut FirstPanic) {
        self.hide(failure);
        let recognizer = self.long_press.borrow().upgrade();
        if let Some(recognizer) = recognizer {
            failure.contain(|| {
                let _ = recognizer.cancel();
            });
        }
    }

    /// Takes the handles away. Returns whether any were shown.
    pub(super) fn hide(&self, failure: &mut FirstPanic) -> bool {
        let was_shown = self.take_down(failure);
        if was_shown {
            self.repaint_field(failure);
        }
        was_shown
    }

    /// The field is going away: its handles leave the overlay, its timer
    /// stops for good, and the field, being unmounted, is not rebuilt.
    pub(super) fn retire(&self, failure: &mut FirstPanic) {
        self.take_down(failure);
        self.timer_status.borrow_mut().take();
        if let Err(error) = self.timer.borrow_mut().rebind(None) {
            tracing::error!(%error, "an editable text's caret handle lost its frame registry");
        }
        self.parts.borrow_mut().take();
    }

    fn take_down(&self, failure: &mut FirstPanic) -> bool {
        self.grip.set(None);
        self.held.set(false);
        self.press.borrow_mut().take();
        *self.expected.borrow_mut() = None;
        let _ = self.timer.borrow().controller().stop();
        self.menu.stop_toolbar();
        self.menu.give_up_opening();
        // A long press's magnifier counts: the field stops publishing its ends.
        let was_shown = self.shown_handles.replace(None).is_some() | self.pressing.take().is_some();
        let entry = self.entry.borrow_mut().take();
        if let Some(entry) = entry {
            failure.contain(|| entry.remove());
        }
        was_shown
    }

    /// The controller changed: shown handles stay only for a change they
    /// made themselves.
    pub(super) fn controller_changed(&self, failure: &mut FirstPanic) {
        let own = self.own_revision.get();
        if own.is_some() && own == self.controller_state().map(|(.., revision)| revision) {
            return;
        }
        // An edit during a long press or the drag of a double tap, whose handles show only once
        // it lifts, ends the press and its magnifier: what it holds is the old text's. The press
        // goes first, so the cancel finds nothing to show handles for.
        if self.shown_handles.get().is_none() {
            if self.press.borrow_mut().take().is_some() {
                let recognizer = self.long_press.borrow().upgrade();
                if let Some(recognizer) = recognizer {
                    failure.contain(|| {
                        let _ = recognizer.cancel();
                    });
                }
                self.hide(failure);
            }
            return;
        }
        let current = self.controller_state();
        if current != *self.expected.borrow() {
            self.hide(failure);
        }
    }

    /// A touch long press at `pointer`, a point of the surface that shows the field, selects what
    /// [`LongPressSelection`] says: the word under it (the whole text of an
    /// obscured field), or a caret there. Returns whether it selected; the
    /// magnifier then shows over the end the press moves.
    /// A panic from the controller's listeners is held in `failure`: the
    /// press still selected, so the caller still claims the contact.
    pub(super) fn long_pressed(
        self: &Rc<Self>,
        pointer: Offset<f64>,
        failure: &mut FirstPanic,
    ) -> bool {
        let Some(global) = self.pointer_in_root(pointer) else {
            return false;
        };
        let (press, side) = match self.press_selects.get() {
            LongPressSelection::Caret => {
                let Some(at) = self.source_position_at(global) else {
                    return false;
                };
                *self.press.borrow_mut() = Some(Press::Caret);
                failure.contain(|| {
                    self.move_controller(|controller| controller.move_caret_to(at, false));
                });
                (Press::Caret, HandleSide::Collapsed)
            }
            LongPressSelection::Word => {
                let Some(word) = self.word_at(global) else {
                    return false;
                };
                *self.press.borrow_mut() = Some(Press::Word(word.clone()));
                failure.contain(|| {
                    self.move_controller(|controller| {
                        controller.set_selection(word.start, word.end);
                    });
                });
                (Press::Word(word), HandleSide::End)
            }
        };
        // A listener that edited in reply ended the press.
        if self.press.borrow().as_ref() == Some(&press) {
            failure.contain(|| self.magnify_press(side, global));
        }
        true
    }

    /// The touch whose double tap selected `word` began to drag, and is at `pointer`: it goes on
    /// as a long press of that word does, with [`Self::press_moved`] and [`Self::press_ended`].
    /// Returns whether it does: not once something else has moved the selection off the word.
    pub(super) fn word_drag_started(
        self: &Rc<Self>,
        word: Range<usize>,
        pointer: Offset<f64>,
    ) -> bool {
        let selected = self.controller_state().map(|(selection, ..)| selection);
        if selected.as_ref() != Some(&word) {
            return false;
        }
        let Some(global) = self.pointer_in_root(pointer) else {
            return false;
        };
        let mut failure = FirstPanic::new();
        self.hide(&mut failure);
        *self.press.borrow_mut() = Some(Press::TappedWord(word));
        failure.contain(|| self.magnify_press(HandleSide::End, global));
        failure.contain(|| self.press_moved(pointer));
        failure.resume();
        true
    }

    /// The pressing touch moved to `pointer`, on the same surface: the caret goes there, or
    /// the selection runs from the pressed word to the word there, keeping
    /// the pressed word. The magnifier follows the finger over the end that
    /// moves.
    pub(super) fn press_moved(&self, pointer: Offset<f64>) {
        let Some(press) = self.press.borrow().clone() else {
            return;
        };
        let Some(global) = self.pointer_in_root(pointer) else {
            return;
        };
        let side = match press {
            Press::Caret => {
                if let Some(at) = self.source_position_at(global) {
                    self.move_controller(|controller| controller.move_caret_to(at, false));
                }
                HandleSide::Collapsed
            }
            Press::Word(pressed) | Press::TappedWord(pressed) => {
                let Some(word) = self.word_at(global) else {
                    return;
                };
                let (anchor, extent, side) = if word.start < pressed.start {
                    (pressed.end, word.start, HandleSide::Start)
                } else {
                    (pressed.start, word.end.max(pressed.end), HandleSide::End)
                };
                self.move_controller(|controller| controller.set_selection(anchor, extent));
                side
            }
        };
        if self.pressing.get().is_some() {
            if self.pressing.replace(Some(side)) != Some(side) {
                let mut failure = FirstPanic::new();
                self.refresh(&mut failure);
                failure.resume();
            }
            self.follow_finger(side, global);
        }
    }

    /// Shows the magnifier over `side`, the end a press at `global`
    /// moves, while the touch stays down; the field publishes its ends for
    /// it. Without a magnifier or an overlay it shows nothing.
    fn magnify_press(self: &Rc<Self>, side: HandleSide, global: Offset<f64>) {
        if self.magnifier.borrow().is_none() || self.platform_draws() {
            return;
        }
        let Some(overlay) = self.overlay.borrow().clone() else {
            return;
        };
        self.pressing.set(Some(side));
        self.magnifier_along.set(0.0);
        let mut failure = FirstPanic::new();
        self.follow_finger(side, global);
        match self.entry_to_insert() {
            Some(entry) => {
                failure.contain(|| overlay.insert(&entry, &InsertPosition::Top));
            }
            None => self.refresh(&mut failure),
        }
        self.repaint_field(&mut failure);
        failure.resume();
    }

    /// The pressing touch lifted or was cancelled: its magnifier goes,
    /// and the handles show for what it selected, with the toolbar as the
    /// menu's policy says: over the selection a word press left, or over the
    /// caret of a press that selected nothing, though the field shows no handle for
    /// it.
    pub(super) fn press_ended(self: &Rc<Self>, failure: &mut FirstPanic) {
        let pressed = self.press.borrow_mut().take().is_some();
        let magnified = self.pressing.take().is_some();
        if pressed {
            let toolbar = self.menu.policy().after_long_press();
            // A caret press leaves one, and so does a word press in an empty
            // field or past the text.
            let caret = self
                .controller_state()
                .is_some_and(|(selection, _, _)| selection.is_empty());
            self.show_for_touch(caret && toolbar, failure);
            let over = match self.shown_handles.get() {
                Some(ShownHandles::Selection) => true,
                Some(ShownHandles::Caret | ShownHandles::CaretToolbar) => caret,
                None => false,
            };
            if toolbar && over {
                self.show_toolbar(failure);
            }
            self.drop_bare_caret(failure);
        }
        if magnified {
            if self.shown_handles.get().is_none() {
                // No handles took over the magnifier's entry.
                self.take_down(failure);
                self.repaint_field(failure);
            } else {
                self.refresh(failure);
            }
        }
    }

    /// The long-press recognizer let its contact go. It does so for a contact that moved before
    /// its deadline too, whose drag of a double tap's word goes on.
    fn long_press_cancelled(self: &Rc<Self>, failure: &mut FirstPanic) {
        if !matches!(*self.press.borrow(), Some(Press::TappedWord(_))) {
            self.press_ended(failure);
        }
    }

    /// `pointer`, a point of the surface that shows the field, in the render root's coordinates.
    fn pointer_in_root(&self, pointer: Offset<f64>) -> Option<Offset<f64>> {
        let parts = self.parts.borrow();
        let parts = parts.as_ref()?;
        surface_point_in_root(parts.pipeline.as_ref()?, &parts.inner_anchor, pointer)
    }

    /// The word under `global`, or the whole text of an obscured field.
    fn word_at(&self, global: Offset<f64>) -> Option<Range<usize>> {
        let parts = self.parts.borrow();
        let parts = parts.as_ref()?;
        let obscured_text = parts
            .obscure
            .get()
            .then(|| parts.controller.borrow().value());
        source_word_range_at_global(
            parts.pipeline.as_ref()?,
            &parts.inner_anchor,
            global,
            obscured_text.as_ref().map(|value| value.as_str()),
        )
    }

    /// Changes the controller as the handles' own move, then follows what
    /// it holds. Owner code the controller runs sees no borrow held.
    fn move_controller(&self, change: impl FnOnce(&TextEditingController)) {
        let controller = self
            .parts
            .borrow()
            .as_ref()
            .map(|parts| Rc::clone(&parts.controller));
        let Some(controller) = controller else {
            return;
        };
        let controller = controller.borrow().clone();
        let own = controller.revision().wrapping_add(1);
        let outer = self.own_revision.replace(Some(own));
        let mut failure = FirstPanic::new();
        failure.contain(|| change(&controller));
        self.own_revision.set(outer);
        // A listener that edited in reply already took the handles down;
        // they only follow a controller left as their own change made it.
        if self.shown_handles.get().is_some() && controller.revision() == own {
            *self.expected.borrow_mut() = self.controller_state();
            let shown_handles = match self.expected.borrow().as_ref() {
                Some((selection, _, _)) if !selection.is_empty() => ShownHandles::Selection,
                _ => ShownHandles::Caret,
            };
            if self.shown_handles.replace(Some(shown_handles)) != Some(shown_handles) {
                self.repaint_field(&mut failure);
            }
            self.refresh(&mut failure);
        }
        failure.resume();
    }

    /// A drag of `side`'s handle began with the contact at `global`: the
    /// end keeps the distance it had from the contact, and a composition is
    /// committed first.
    fn drag_started(&self, side: HandleSide, global: Offset<f64>) {
        self.touch_dragged.set(true);
        let commit = self
            .parts
            .borrow()
            .as_ref()
            .map(|parts| parts.commit.clone());
        if let Some(commit) = commit {
            let mut calls = flui_platform::text::store::OwnerCalls::new();
            commit.run(&mut calls);
            calls.resume();
        }
        let _ = self.timer.borrow().controller().stop();
        let mut failure = FirstPanic::new();
        self.hide_toolbar(&mut failure);
        failure.resume();
        let grip = self.end_line(side).map(|(middle, _)| middle - global);
        self.grip.set(grip.map(|grip| (side, grip)));
        self.magnifier_along.set(0.0);
        // The magnifier shows over the end the drag holds.
        let mut failure = FirstPanic::new();
        self.refresh_magnifier(&mut failure);
        failure.resume();
    }

    /// `side`'s handle was dragged to `global`: its end moves there, and a
    /// selection's end never passes the other. Each step of the end plays
    /// a selection click, and the magnifier stays under the finger; both
    /// happen though a listener of the controller fails, whose first
    /// failure is resumed after.
    fn dragged(&self, side: HandleSide, global: Offset<f64>) {
        let Some((gripped, grip)) = self.grip.get() else {
            return;
        };
        if gripped != side {
            return;
        }
        let held = global + grip;
        let before = self.controller_state();
        let mut failure = FirstPanic::new();
        if let (Some(at), Some((selection, _, _))) = (self.source_position_at(held), &before) {
            failure.contain(|| match side {
                HandleSide::Start if at.offset < selection.end => {
                    self.move_controller(|controller| controller.select_to(selection.end, at));
                }
                HandleSide::End if at.offset > selection.start => {
                    self.move_controller(|controller| {
                        controller.select_to(selection.start, at);
                    });
                }
                HandleSide::Collapsed => {
                    self.move_controller(|controller| controller.move_caret_to(at, false));
                }
                _ => {}
            });
        }
        let moved = |state: Option<(Range<usize>, TextPosition, u64)>| {
            state.map(|(s, caret, _)| (s, caret))
        };
        if moved(self.controller_state()) != moved(before) {
            let haptics = self.haptics.borrow().clone();
            failure.contain(|| play_step(haptics.as_ref()));
        }
        failure.contain(|| self.follow_finger(side, held));
        failure.resume();
    }

    /// `side`'s handle was let go.
    fn drag_ended(self: &Rc<Self>, side: HandleSide) {
        if self.grip.get().is_some_and(|(gripped, _)| gripped == side) {
            self.grip.set(None);
            self.magnifier_along.set(0.0);
            let mut failure = FirstPanic::new();
            // The magnifier goes with the drag.
            self.refresh_magnifier(&mut failure);
            self.restart_timer();
            if self.menu.policy().after_handle_drag() {
                self.show_toolbar(&mut failure);
            }
            failure.resume();
        }
    }

    fn source_position_at(&self, global: Offset<f64>) -> Option<TextPosition> {
        let parts = self.parts.borrow();
        let parts = parts.as_ref()?;
        let obscuring = parts.obscure.get().then(|| parts.obscuring_character.get());
        let source = obscuring.map(|_| parts.controller.borrow().value());
        source_position_at_global(
            parts.pipeline.as_ref()?,
            &parts.inner_anchor,
            global,
            obscuring,
            source.as_ref().map_or("", |value| value.as_str()),
        )
    }

    /// Where `side`'s end sits: the middle of the caret there, in
    /// render-root coordinates, and the caret's height.
    fn end_line(&self, side: HandleSide) -> Option<(Offset<f64>, f64)> {
        self.caret_line(|editable| shown_end(editable, side))
    }

    /// The direction of the run `side`'s end sits in, while the field is
    /// laid out: see [`run_direction_at`].
    fn end_run_direction(&self, side: HandleSide) -> Option<TextDirection> {
        let parts = self.parts.borrow();
        let parts = parts.as_ref()?;
        with_editable_global(
            parts.pipeline.as_ref()?,
            &parts.inner_anchor,
            |editable, _to_root| {
                if !editable.has_layout() {
                    return None;
                }
                let position = shown_end(editable, side);
                run_direction_at(
                    editable.plain_text(),
                    position,
                    |range| editable.boxes_for_range(range),
                    Some(editable.text_direction()),
                )
            },
        )
    }

    /// The direction `side`'s handle is built for: a caret's is the
    /// direction the field lays its line out in, read at the field (the
    /// overlay the handles are built in may have another), as is an end's
    /// without a laid-out run.
    fn handle_direction(&self, side: HandleSide) -> TextDirection {
        match side {
            HandleSide::Collapsed => None,
            HandleSide::Start | HandleSide::End => self.end_run_direction(side),
        }
        .unwrap_or_else(|| self.menu.direction())
    }

    /// The side of the handle shown on the first link (`Start`) or the
    /// second (`End`): the first holds the caret's handle while no
    /// selection's handles show.
    fn shown_side(&self, link: HandleSide) -> HandleSide {
        match (link, self.shown_handles.get()) {
            (HandleSide::Start, Some(ShownHandles::Selection)) | (HandleSide::End, _) => link,
            _ => HandleSide::Collapsed,
        }
    }

    /// Where the controller now puts `side`'s end, laid out as the field
    /// last was: what the next layout moves the end's leader to while the
    /// text stays as it is, as it does through a handle drag.
    fn controller_end_line(&self, side: HandleSide) -> Option<(Offset<f64>, f64)> {
        let (mut selection, mut caret, _) = self.controller_state()?;
        let obscured = self.parts.borrow().as_ref().and_then(|parts| {
            parts.obscure.get().then(|| {
                (
                    parts.controller.borrow().value(),
                    parts.obscuring_character.get(),
                )
            })
        });
        if let Some((source, mask)) = obscured {
            let mut offsets = [selection.start, selection.end, caret.offset];
            let _ = super::obscuring::obscure(source.as_str(), &mut offsets, mask);
            selection = offsets[0]..offsets[1];
            caret = TextPosition::new(offsets[2], caret.affinity);
        }
        let selection = Some(selection).filter(|range| !range.is_empty());
        self.caret_line(|_| end_position(side, selection, caret))
    }

    /// The middle of the caret at the position `pick` chooses, in
    /// render-root coordinates, and the caret's height.
    fn caret_line(
        &self,
        pick: impl FnOnce(&flui_objects::RenderEditable) -> TextPosition,
    ) -> Option<(Offset<f64>, f64)> {
        let parts = self.parts.borrow();
        let parts = parts.as_ref()?;
        with_editable_global(
            parts.pipeline.as_ref()?,
            &parts.inner_anchor,
            |editable, to_root| {
                let caret = editable.caret_rect_at(pick(editable))?;
                let (x, y) =
                    to_root.transform_point(caret.left(), caret.top() + caret.height() / 2.0);
                Some((Offset::new(x, y), caret.height()))
            },
        )
    }

    /// Keeps a drag's magnifier under the finger, which holds `side`'s end
    /// at `held`: it sits that far along the line from where the end now
    /// goes, so it moves between characters while the end steps over them.
    fn follow_finger(&self, side: HandleSide, held: Offset<f64>) {
        let Some((end, _)) = self.controller_end_line(side) else {
            return;
        };
        let along = held.dx - end.dx;
        if self.magnifier_along.replace(along) != along {
            let mut failure = FirstPanic::new();
            self.refresh_magnifier(&mut failure);
            failure.resume();
        }
    }

    fn controller_state(&self) -> Option<(Range<usize>, TextPosition, u64)> {
        let parts = self.parts.borrow();
        let controller = parts.as_ref()?.controller.borrow();
        Some((
            controller.selection(),
            controller.caret_position(),
            controller.revision(),
        ))
    }

    /// A finger touched (`true`) or left (`false`) a handle: while one rests
    /// on it the caret handle's time stands still, and it runs again from
    /// the start when the finger lifts without dragging.
    fn held(&self, touching: bool) {
        self.held.set(touching);
        if touching {
            self.touch_dragged.set(false);
            let _ = self.timer.borrow().controller().stop();
        } else if self.grip.get().is_none() {
            self.restart_timer();
        }
    }

    /// Runs the caret handle's time without a touch from the start, or
    /// stops it when nothing hides by itself or a finger rests on it.
    fn restart_timer(&self) {
        let timer = self.timer.borrow();
        let controller = timer.controller();
        match self.caret_handle.get().hides_after() {
            Some(timeout)
                if self.shown_handles.get() == Some(ShownHandles::Caret)
                    && !self.held.get()
                    && self.animation_registry.borrow().is_some() =>
            {
                controller.set_duration(timeout);
                let _ = controller.forward_from(0.0);
            }
            _ => {
                let _ = controller.stop();
            }
        }
    }

    fn repaint_field(&self, failure: &mut FirstPanic) {
        let repaint = self
            .parts
            .borrow()
            .as_ref()
            .map(|parts| parts.repaint.clone());
        if let Some(repaint) = repaint {
            failure.contain(|| repaint.notify_listeners());
        }
    }

    fn refresh(&self, failure: &mut FirstPanic) {
        let entry = self.entry.borrow().clone();
        if let Some(entry) = entry {
            failure.contain(|| entry.mark_needs_build());
        }
    }
}

/// The touch long press of a field, built for the arena it is in.
pub(super) struct FieldLongPress {
    built_for: Option<GesturePolicy>,
    recognizer: Option<Rc<LongPressGestureRecognizer>>,
    pub(super) attachment: Rc<RecognizerAttachment<LongPressGestureRecognizer>>,
}

impl FieldLongPress {
    pub(super) fn new() -> Self {
        Self {
            built_for: None,
            recognizer: None,
            attachment: Rc::new(RecognizerAttachment::default()),
        }
    }

    /// Builds the recognizer for `policy`, once per policy. A long press
    /// selects through `handles`; `silence` stops the field's own drag for
    /// that contact.
    pub(super) fn build(
        &mut self,
        policy: GesturePolicy,
        handles: &Rc<FieldHandles>,
        silence: Rc<dyn Fn()>,
    ) {
        if self.built_for.as_ref() == Some(&policy) {
            return;
        }
        let (arena, settings) = (policy.arena().clone(), policy.settings().clone());
        let weak = Rc::downgrade(handles);
        let (pressed, moved, released, cancelled) =
            (weak.clone(), weak.clone(), weak.clone(), weak);
        let recognizer = LongPressGestureRecognizer::builder(arena)
            .settings(settings)
            .allowed_devices(PointerKindSet::TOUCH)
            .on_long_press_start(move |details| {
                if let Some(handles) = pressed.upgrade() {
                    let mut failure = FirstPanic::new();
                    handles.hide(&mut failure);
                    if handles.long_pressed(details.global_position, &mut failure) {
                        silence();
                    }
                    failure.resume();
                }
            })
            .on_long_press_move_update(move |details| {
                if let Some(handles) = moved.upgrade() {
                    handles.press_moved(details.global_position);
                }
            })
            .on_long_press_end(move |details| {
                if let Some(handles) = released.upgrade() {
                    let mut failure = FirstPanic::new();
                    failure.contain(|| handles.press_moved(details.global_position));
                    handles.press_ended(&mut failure);
                    failure.resume();
                }
            })
            .on_long_press_cancel(move |_details| {
                if let Some(handles) = cancelled.upgrade() {
                    let mut failure = FirstPanic::new();
                    handles.long_press_cancelled(&mut failure);
                    failure.resume();
                }
            })
            .build();
        self.attachment.attach(&recognizer);
        *handles.long_press.borrow_mut() = Rc::downgrade(&recognizer);
        let outgoing = self.recognizer.replace(recognizer);
        self.built_for = Some(policy);
        if let Some(outgoing) = outgoing {
            let _ = outgoing.cancel();
        }
    }

    pub(super) fn dispose(&mut self) {
        self.attachment.clear();
        if let Some(recognizer) = self.recognizer.take() {
            let _ = recognizer.cancel();
        }
    }
}

/// The shown handles, each following its end.
#[derive(Clone)]
struct HandlesView {
    handles: Weak<FieldHandles>,
}

impl std::fmt::Debug for HandlesView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HandlesView").finish_non_exhaustive()
    }
}

impl View for HandlesView {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl StatelessView for HandlesView {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let shown: Vec<BoxedView> = self.handles.upgrade().map_or_default(|handles| {
            let sides: &[(HandleSide, usize)] = match handles.shown_handles.get() {
                Some(ShownHandles::Caret) => &[(HandleSide::Collapsed, 0)],
                Some(ShownHandles::Selection) => &[(HandleSide::Start, 0), (HandleSide::End, 1)],
                Some(ShownHandles::CaretToolbar) | None => &[],
            };
            let mut shown: Vec<BoxedView> = sides
                .iter()
                .filter_map(|&(side, link)| handle(&handles, side, link, ctx))
                .collect();
            shown.extend(drag_magnifier(&handles, ctx));
            if handles.menu.toolbar_shown() {
                shown.extend(toolbar(&handles));
            }
            shown
        });
        Stack::new(shown)
    }
}

/// `side`'s handle under the end published under link `link`, which a drag
/// moves.
fn handle(
    handles: &Rc<FieldHandles>,
    side: HandleSide,
    link: usize,
    ctx: &dyn BuildContext,
) -> Option<BoxedView> {
    let look = handles.look.borrow().clone()?;
    let (_, line_height) = handles.end_line(side)?;
    let info = HandleInfo {
        side,
        direction: handles.handle_direction(side),
        line_height,
    };
    let (start, update, end) = (
        Rc::downgrade(handles),
        Rc::downgrade(handles),
        Rc::downgrade(handles),
    );
    let dragged = GestureDetector::new()
        .behavior(HitTestBehavior::Opaque)
        .gestures_offered_by("the text sets its selection")
        .drag(
            DragSlot::pan()
                .on_start(move |_ctx, details| {
                    if let Some(handles) = start.upgrade() {
                        handles.drag_started(side, details.global_position);
                    }
                })
                .on_update(move |_ctx, details| {
                    if let Some(handles) = update.upgrade() {
                        handles.dragged(side, details.global_position);
                    }
                })
                .on_end(move |_ctx, details| {
                    if let Some(handles) = end.upgrade() {
                        // A release ends where the finger lifted, which no
                        // update may have reported yet.
                        // The drag ends though that last move's listeners
                        // panic; the first failure resumes after.
                        let mut failure = FirstPanic::new();
                        if details.reason == GestureEndReason::Completed {
                            failure.contain(|| handles.dragged(side, details.global_position));
                        }
                        failure.contain(|| handles.drag_ended(side));
                        failure.resume();
                    }
                }),
        )
        .child(look.handles().build(&info, ctx));
    let anchor = look.handles().anchor(&info);
    // A finger resting on the handle keeps it, though it never drags: its
    // time runs again from the start once the finger lifts.
    let (down, up, cancel) = (
        Rc::downgrade(handles),
        Rc::downgrade(handles),
        Rc::downgrade(handles),
    );
    let held = Listener::new()
        .on_pointer_down(move |_ctx, _dispatch| {
            if let Some(handles) = down.upgrade() {
                handles.held(true);
            }
        })
        .on_pointer_up(move |_ctx, _dispatch| {
            if let Some(handles) = up.upgrade() {
                handles.held(false);
                // A finger that lifts from the caret's handle without
                // dragging it taps it.
                if side == HandleSide::Collapsed && !handles.touch_dragged.get() {
                    handles.caret_tapped();
                }
            }
        })
        .on_pointer_cancel(move |_ctx, _dispatch| {
            if let Some(handles) = cancel.upgrade() {
                handles.held(false);
            }
        })
        .child(dragged);
    Some(
        Positioned::new(LinkFollower::new(handles.links[link], held).anchored(anchor))
            .left(0.0)
            .top(0.0)
            .boxed(),
    )
}

/// The magnifier over the end a handle drag holds, if the field shows one.
fn drag_magnifier(handles: &Rc<FieldHandles>, ctx: &dyn BuildContext) -> Option<BoxedView> {
    let side = handles
        .grip
        .get()
        .map(|(side, _)| side)
        .or(handles.pressing.get())?;
    let look = handles.magnifier.borrow().clone()?;
    let (_, line_height) = handles.end_line(side)?;
    let link = match side {
        HandleSide::End => handles.links[1],
        HandleSide::Start | HandleSide::Collapsed => handles.links[0],
    };
    let info = MagnifierInfo::new(side, handles.menu.direction(), line_height);
    let along = handles.magnifier_along.get();
    Some(crate::text::magnifier(
        look.as_ref(),
        &info,
        link,
        along,
        ctx,
    ))
}

/// The menu's toolbar centred between the selection's two ends over it (the
/// caret while the caret's handle shows), or under it, clear of the end's
/// handle, while there is no room above: see [`crate::text::toolbar`].
/// Choosing an item takes it away.
fn toolbar(handles: &Rc<FieldHandles>) -> Option<BoxedView> {
    let (first, last) = match handles.shown_handles.get()? {
        ShownHandles::Caret | ShownHandles::CaretToolbar => {
            (HandleSide::Collapsed, HandleSide::Collapsed)
        }
        ShownHandles::Selection => (HandleSide::Start, HandleSide::End),
    };
    let start = handles.end_line(first)?;
    let end = handles.end_line(last)?;
    let overlay = handles.overlay.borrow().clone()?;
    let (pipeline, post_frame) = {
        let parts = handles.parts.borrow();
        let parts = parts.as_ref()?;
        (parts.pipeline.clone()?, parts.post_frame.clone())
    };
    let anchors = ToolbarAnchors::in_overlay(&overlay, &pipeline, start, end)?;
    let weak = Rc::downgrade(handles);
    let hide: Rc<dyn Fn()> = Rc::new(move || {
        if let Some(handles) = weak.upgrade() {
            let mut failure = FirstPanic::new();
            handles.toolbar_dismissed(&mut failure);
            failure.resume();
        }
    });
    crate::text::toolbar(&handles.menu, anchors, handles.links[0], post_frame, hide)
}

/// Where `editable` lays out `side`'s end: of its selection, while it holds
/// a non-empty one, else its caret.
fn shown_end(editable: &flui_objects::RenderEditable, side: HandleSide) -> TextPosition {
    let selection = editable.selection().filter(|range| !range.is_empty());
    end_position(side, selection.cloned(), editable.caret_position())
}

/// Where `side`'s end of `selection` (non-empty) sits, or the caret at
/// `caret` without one: the start before its first byte, the end after its
/// last.
fn end_position(
    side: HandleSide,
    selection: Option<Range<usize>>,
    caret: TextPosition,
) -> TextPosition {
    match (side, selection) {
        (HandleSide::Start, Some(range)) => TextPosition::downstream(range.start),
        (HandleSide::End, Some(range)) => TextPosition::upstream(range.end),
        _ => caret,
    }
}
