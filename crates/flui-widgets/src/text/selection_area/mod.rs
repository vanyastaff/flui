//! [`SelectionArea`]: static text beneath it becomes selectable as one
//! document, by assistive technology now, and by pointer and keyboard on the
//! same model (ADR-0214).
//!
//! Each [`Text`](crate::Text) beneath an area registers itself through the
//! inherited [`SelectionScope`] under a [`SemanticsAnchor`] of its own. The
//! paragraph publishes its runs and declares that anchor
//! (`RenderParagraph::set_selectable`); the area's node is a merge boundary
//! with the `Document` role that publishes the selection as positions in
//! those runs and takes `SetTextSelection` for the whole document. The
//! selection is held as two ([anchor], byte) ends, so it names a text by
//! identity, never by its place or its words. A
//! [`RichText`](crate::RichText) reads no area, as Flutter's reads none
//! (`flutter/flutter@3.50.1`, `packages/flutter/lib/src/widgets/text.dart`).
//!
//! A text in a widget among another's words names that text and the widget's
//! place in it ([`InlineHost`]), read from the scope the
//! outer `Text` puts around the widget, and stands there in the one order the
//! area reads its texts in (`order`, ADR-0452 §6).
//!
//! [anchor]: SemanticsAnchor

mod controller;
mod covered_part;
pub(crate) mod handles;
mod input;
mod keys;
mod membership;
mod menu;
mod order;
mod shown;

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::{Rc, Weak};

use flui_foundation::panic::FirstPanic;
use flui_foundation::{CreationSite, TextDirection, ViewKey};
use flui_interaction::focus::FocusNode;
use flui_interaction::{
    focus::KeyEventResult,
    text_input::{ClipboardCapability, ClipboardHandle},
};
use flui_layer::LayerLink;
use flui_objects::{AnchoredText, SubtreeAnchor, TextLeader};
use flui_painting::styling::Color;
use flui_painting::text_boundaries;
use flui_painting::typography::{PlaceholderOrdinal, SharedText, TextPosition};
use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
use flui_scheduler::PostFrameHandle;
use flui_semantics::{
    ActionOutcome, DocumentPosition, DocumentSelection, SemanticsAnchor, SemanticsRole,
};
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{
    BoxedView, EventContext, EventOutcome, InheritedView, LifecycleContext, RebuildHandle,
    RebuildReason, StatefulView, View, ViewExt, ViewState, WriterSource,
};

pub use self::controller::{SelectError, SelectionController};
use self::covered_part::CoveredPart;
pub use self::handles::{DotHandles, HandleInfo, HandleSide, SelectionHandles};
use self::handles::{HandleState, Look};
use self::input::{CaretMemory, PointerState, SelectionGestures};
pub(super) use self::membership::SelectionMembership;
use self::menu::AreaChain;
use self::order::{Coverage, InlineHost, OrderedText, ReadingOrder};
use super::primary_selection::PrimarySelectionOwner;
use super::selection_style::{DefaultSelectionStyle, SelectionStyle};
use crate::anchored_box::AnchoredBox;
use crate::interaction::Focus;
use crate::interaction::actions::{ActionScope, EnclosingActions};
use crate::text::{MagnifierChoice, MenuSettings, SelectionMagnifier, show_menu_action};
use crate::{DefaultSelectionControls, Overlay, Semantics};
use flui_view::handler::ref_callback;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

/// What a [`SelectionArea`] holds selected, in reading order.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SelectedText {
    /// The selected text: a `'\n'` between two texts, and a text inside a widget among another's
    /// words in its place there, with nothing for the widget itself.
    pub text: String,
}

/// A change of a [`SelectionArea`]'s selection, as its
/// [`on_selection_changed`](SelectionArea::on_selection_changed) hears it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SelectionChange {
    /// The text selected now; `None` once nothing, or only a caret, is
    /// selected.
    pub selected: Option<SelectedText>,
    /// What changed the selection.
    pub cause: SelectionChangeCause,
}

/// What changed a [`SelectionArea`]'s selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SelectionChangeCause {
    /// The user selected, by the given input.
    User(SelectionInput),
    /// A [`SelectionController`] call.
    Programmatic,
    /// A text that held an end of the selection left the area, and the
    /// end moved onto the texts that stay.
    TextRemoved,
}

/// The input a user selected by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SelectionInput {
    /// A mouse, pen or trackpad.
    Pointer,
    /// A touch: a long press, a tap or a handle's drag.
    Touch,
    /// A key, or a shortcut's select-all or dismiss.
    Keyboard,
    /// Assistive technology, through the document node.
    AssistiveTechnology,
}

/// Told each change of the selection.
type SelectionCallback = Rc<dyn Fn(&mut EventContext<'_>, &SelectionChange)>;

/// Makes the static text beneath it selectable as one document.
///
/// Every [`Text`](crate::Text) beneath the area joins it, except beneath a
/// [`SelectionContainer::disabled`]; a [`RichText`](crate::RichText) stays
/// out. A selection runs from one text to another in the order the published
/// document reads them, and every text between its two ends is selected
/// whole.
///
/// A text inside a widget that stands among another text's words
/// ([`InlineContentBuilder::widget`](crate::InlineContentBuilder::widget)) is
/// selected, copied and stepped through where the widget stands in the
/// sentence; a widget with no text is one character to the keys and leaves
/// nothing in the copy.
///
/// Assistive technology reads the texts by character and word and moves the
/// selection (ADR-0214): the area is a `Document` node that publishes the
/// selection, and the texts publish their runs. Text outside an area
/// publishes none of this and costs nothing more.
///
/// A mouse, pen or trackpad selects too: a drag selects by character, a
/// double click by word and a triple click a whole text, and Shift extends
/// from the selection's anchor. The keys move the moving end (Shift with the
/// arrows, Home and End, by word and to the ends of the line and of the texts with
/// the platform's modifiers; Left and Right by how the paragraph reads that the
/// selection began in), the
/// platform's select-all and copy chords select every text and copy the
/// selection, and Esc clears it. Selecting takes the focus; a blur keeps the
/// selection and paints it with [`SelectionStyle::inactive`]. A text that
/// leaves while holding an end hands the end to the selected text beside
/// it, and the selection clears once no selected text is left. The listener
/// hears of each change and what made it, and a [`controller`](Self::controller)
/// reads and moves the selection from outside.
///
/// A touch long press selects the word under it and shows a handle under
/// each end, in the nearest [`Overlay`]; dragging a handle
/// moves its end, and the handles follow the ends as the text scrolls. A
/// tap, Esc or a selection by mouse hides them. They look like
/// [`handles`](Self::handles) sets, else the nearest
/// [`DefaultSelectionControls`], else [`DotHandles`] in the opaque active
/// highlight colour. Without an overlay there are no handles, and a debug
/// build says so.
///
/// The selection menu offers copy and select all, then added commands: a
/// secondary click, the menu key or assistive technology's
/// `ShowContextMenu` opens it as a popup, and a long press or letting go of
/// a dragged handle shows it as a toolbar over the selection. It looks as
/// [`menu`](Self::menu) sets, else the nearest [`DefaultSelectionControls`].
///
/// # Examples
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// let _ = SelectionArea::new(Column::new((Text::new("Terms"), Text::new("Read them."))))
///     .on_selection_changed(|_ctx, change| {
///         if let Some(selected) = &change.selected {
///             println!("selected {:?}", selected.text);
///         }
///     });
/// ```
#[derive(Clone)]
pub struct SelectionArea {
    child: BoxedView,
    on_selection_changed: Option<SelectionCallback>,
    role: SemanticsRole,
    style: Option<SelectionStyle>,
    handles: Option<Rc<dyn SelectionHandles>>,
    controller: Option<SelectionController>,
    menu: MenuSettings,
    magnifier: Option<MagnifierChoice>,
    site: CreationSite,
}

impl std::fmt::Debug for SelectionArea {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectionArea")
            .field("child", &self.child)
            .field("on_selection_changed", &self.on_selection_changed.is_some())
            .field("role", &self.role)
            .field("style", &self.style)
            .field("handles", &self.handles.is_some())
            .field("controller", &self.controller.is_some())
            .finish_non_exhaustive()
    }
}

impl SelectionArea {
    /// Make the static text in `child` selectable.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: child.into_view().boxed(),
            on_selection_changed: None,
            role: SemanticsRole::Document,
            style: None,
            handles: None,
            controller: None,
            menu: MenuSettings::default(),
            magnifier: None,
            site: CreationSite::here(),
        }
    }

    /// Build the touch handles with `handles`, in place of the nearest
    /// [`DefaultSelectionControls`]' or [`DotHandles`] in the opaque active
    /// highlight colour.
    #[must_use]
    pub fn handles(mut self, handles: impl SelectionHandles) -> Self {
        self.handles = Some(Rc::new(handles));
        self
    }

    /// Show `magnifier` while a finger drags a handle, in place of the
    /// nearest [`DefaultSelectionControls`]' or the platform's
    /// ([`PlainMagnifier::for_platform`](crate::text::PlainMagnifier::for_platform)).
    /// Fields inside the area keep their own.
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

    /// Call `handler` after each change of the selection, with the text
    /// selected now and what changed it: the user's input, a
    /// [`controller`](Self::controller), or a text that left. It runs after
    /// the selection is committed, so it may rebuild the area.
    #[must_use]
    #[track_caller]
    pub fn on_selection_changed<F, R>(mut self, handler: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, &SelectionChange) -> R + 'static,
        R: EventOutcome,
    {
        self.on_selection_changed = Some(ref_callback(handler));
        self
    }

    /// Let `controller` read and move the selection while the area is
    /// mounted. One controller serves one area at a time.
    #[must_use]
    pub fn controller(mut self, controller: SelectionController) -> Self {
        self.controller = Some(controller);
        self
    }

    /// Highlight the selection with `style`, in place of the nearest
    /// [`DefaultSelectionStyle`]'s or [`SelectionStyle::default`].
    #[must_use]
    pub fn style(mut self, style: SelectionStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Set the area's accessible role (default [`SemanticsRole::Document`]).
    /// It must be a role assistive technology reads text ranges on; any
    /// other is a bug, reported in debug builds and published as `Document`.
    #[must_use]
    pub fn semantics_role(mut self, role: SemanticsRole) -> Self {
        let supported = matches!(role, SemanticsRole::Document);
        debug_assert!(
            supported,
            "BUG: a SelectionArea's role must support text ranges, not {role:?}"
        );
        self.role = if supported {
            role
        } else {
            SemanticsRole::Document
        };
        self
    }
}

impl View for SelectionArea {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl StatefulView for SelectionArea {
    type State = SelectionAreaState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        SelectionAreaState {
            model: Rc::new_cyclic(|this| SelectionModel {
                this: Weak::clone(this),
                registry: Rc::new(SelectionRegistry::default()),
                selection: RefCell::new(None),
                on_selection_changed: RefCell::new(self.on_selection_changed.clone()),
                rebuild: RefCell::new(Some(ctx.rebuild_handle())),
                pipeline: RefCell::new(None),
                primary: RefCell::default(),
                direction: Cell::new(TextDirection::Ltr),
                platform: Cell::new(flui_platform::TargetPlatform::Unknown),
                writer: ctx.writer_source(),
                clipboard: RefCell::new(None),
                focus: FocusNode::with_debug_label("SelectionArea"),
                focused: Cell::new(false),
                pointer: PointerState::default(),
                post_frame: RefCell::new(None),
                settle_pending: Cell::new(false),
                parts_order: RefCell::default(),
                order_followed: Cell::new(false),
                mounted: Cell::new(true),
                backward: Cell::new(false),
                caret: Cell::new(CaretMemory::default()),
                handles: HandleState::default(),
                controller: RefCell::new(self.controller.clone()),
                chain: AreaChain::default(),
                anchor: SubtreeAnchor::new(),
                cached_order: RefCell::new(None),
            }),
        }
    }
}

/// The area's selection model, shared with the semantics handler that moves
/// it.
#[doc(hidden)]
pub struct SelectionAreaState {
    model: Rc<SelectionModel>,
}

impl std::fmt::Debug for SelectionAreaState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectionAreaState")
            .field("selection", &self.model.selection.borrow())
            .field("texts", &self.model.registry.entries.borrow().len())
            .finish()
    }
}

impl ViewState<SelectionArea> for SelectionAreaState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        *self.model.pipeline.borrow_mut() = ctx.pipeline_owner();
        *self.model.primary.borrow_mut() = Rc::new(PrimarySelectionOwner::acquire(ctx));
        *self.model.clipboard.borrow_mut() = ctx.capability::<ClipboardCapability>().ok();
        *self.model.post_frame.borrow_mut() = ctx.post_frame_handle();
        *self.model.handles.overlay.borrow_mut() = Overlay::maybe_of(ctx);
        *self.model.handles.haptics.borrow_mut() = ctx.haptics();
        let model = Rc::downgrade(&self.model);
        *self.model.registry.on_change.borrow_mut() = Some(Box::new(move |change| {
            if let Some(model) = model.upgrade() {
                model.texts_changed(change);
            }
        }));
        self.model.watch_handle_lines();
        if let Some(controller) = self.model.controller.borrow().as_ref() {
            controller.attach(&self.model);
        }
    }

    /// Follows the overlay the handles go in and the haptics a handle drag
    /// plays.
    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        *self.model.handles.haptics.borrow_mut() = ctx.haptics();
        let overlay = Overlay::maybe_of(ctx);
        let moved = match (
            self.model.handles.overlay.borrow().as_ref(),
            overlay.as_ref(),
        ) {
            (Some(old), Some(new)) => !old.is_same(new),
            (None, None) => false,
            _ => true,
        };
        if moved {
            let mut failure = FirstPanic::new();
            self.model.hide_handles(&mut failure);
            *self.model.handles.overlay.borrow_mut() = overlay;
            failure.resume();
        }
    }

    fn did_update_view(&mut self, _old_view: &SelectionArea, new_view: &SelectionArea) {
        self.model
            .on_selection_changed
            .borrow_mut()
            .clone_from(&new_view.on_selection_changed);
        let same = match (
            self.model.controller.borrow().as_ref(),
            new_view.controller.as_ref(),
        ) {
            (Some(old), Some(new)) => old.ptr_eq(new),
            (None, None) => true,
            _ => false,
        };
        if !same {
            let old = self.model.controller.replace(new_view.controller.clone());
            if let Some(old) = old {
                old.detach(&self.model);
            }
            if let Some(new) = new_view.controller.as_ref() {
                new.attach(&self.model);
            }
        }
    }

    fn build(&self, view: &SelectionArea, ctx: &dyn BuildContext) -> impl IntoView {
        let style = view
            .style
            .or_else(|| DefaultSelectionStyle::maybe_of(ctx))
            .unwrap_or_default();
        let look = view
            .handles
            .clone()
            .or_else(|| DefaultSelectionControls::handles_of(ctx))
            .map_or_else(
                || Look::Dots(DotHandles::new(style.active.with_alpha(255))),
                Look::Given,
            );
        self.model.handles.set_look(look);
        (self.model.handles).set_magnifier(DefaultSelectionControls::magnifier_of(
            ctx,
            view.magnifier.as_ref(),
        ));
        self.model
            .platform
            .set(flui_view::environment::PlatformConvention::of(ctx));
        // The document reads its lines in the ambient direction.
        let direction = crate::Directionality::maybe_of(ctx).unwrap_or_default();
        // Shown handles are built for the direction they read in.
        if self.model.direction.replace(direction) != direction {
            let mut failure = FirstPanic::new();
            self.model.handles.refresh(&mut failure);
            failure.resume();
        }
        // Every commit rebuilds the area, so its actions follow the
        // selection (see `SelectionModel::action_chain`), and so does its
        // menu.
        let enclosing = EnclosingActions::depend_on(ctx);
        let chain = self.model.action_chain(enclosing);
        self.model.configure_menu(ctx, &view.menu, chain.clone());
        let content = SelectionGestures {
            model: Rc::clone(&self.model),
            child: SelectionScope {
                data: ScopeData {
                    registry: Some(Rc::clone(&self.model.registry)),
                    color: if self.model.focused.get() {
                        style.active
                    } else {
                        style.inactive
                    },
                    host: None,
                },
                child: view.child.clone(),
            }
            .boxed(),
        };
        let content = AnchoredBox::new(self.model.anchor.clone(), content);
        let (keys, focus_changed) = (Rc::downgrade(&self.model), Rc::downgrade(&self.model));
        // The area is focused by selecting in it, never by traversal; the
        // document node is what assistive technology reads.
        let focused = Focus::new(content)
            .focus_node(Rc::clone(&self.model.focus))
            .skip_traversal(true)
            .include_semantics(false)
            .on_key_event(move |ctx, event| {
                keys.upgrade()
                    .map_or(KeyEventResult::Ignored, |model| model.key(ctx, event))
            })
            .on_focus_change(move |_ctx, focused| {
                if let Some(model) = focus_changed.upgrade() {
                    model.focus_changed(focused);
                }
            });
        let actions = ActionScope::new(chain, focused);
        let model = Rc::clone(&self.model);
        let semantics = Semantics::new()
            .role(view.role)
            .merge_boundary(true)
            .text_direction(direction)
            .document_selection(self.model.selection.borrow().clone())
            .on_set_document_selection(move |ctx, selection| {
                let taken =
                    model.select(ctx, Some(&selection), SelectionInput::AssistiveTechnology);
                ActionOutcome::performed_if(taken)
            });
        // Assistive technology's menu acts on the area once it holds the
        // focus, as a secondary click gives it.
        let focus = Rc::clone(&self.model.focus);
        show_menu_action(semantics, &self.model.handles.menu, move |_ctx| {
            let _outcome = focus.request_focus();
        })
        .child(actions)
    }

    fn dispose(&mut self) {
        // A handler a frame already captured finds no area to rebuild.
        self.model.rebuild.borrow_mut().take();
        self.model.mounted.set(false);
        if let Some(controller) = self.model.controller.borrow().as_ref() {
            controller.detach(&self.model);
        }
        // A selection that is gone is no longer offered to other clients,
        // and its handles leave the overlay even when the backend fails.
        let mut failure = FirstPanic::new();
        let primary = self.model.primary.borrow().clone();
        failure.contain(|| primary.release());
        self.model.handles.hide(&mut failure);
        let menu = Rc::clone(&self.model.handles.menu);
        failure.contain(|| menu.close());
        failure.resume();
    }
}

struct SelectionModel {
    this: Weak<SelectionModel>,
    registry: Rc<SelectionRegistry>,
    selection: RefCell<Option<DocumentSelection>>,
    on_selection_changed: RefCell<Option<SelectionCallback>>,
    /// Made in `create_state`; `dispose` takes it, so a handler a frame
    /// already captured finds no area to rebuild.
    rebuild: RefCell<Option<RebuildHandle>>,
    pipeline: RefCell<Option<PipelineCell>>,
    /// The area's hold on the primary selection, acquired in `init_state`.
    primary: RefCell<Rc<PrimarySelectionOwner>>,
    /// The direction the area read as of its last build, which orders the
    /// texts along a line.
    direction: Cell<TextDirection>,
    /// The platform whose conventions the area followed as of its last
    /// build: which chord extends by word, whether a secondary press
    /// selects the word under it.
    pub(super) platform: Cell<flui_platform::TargetPlatform>,
    /// Where the listener hears of a change the pointer made.
    writer: WriterSource,
    /// Where Copy writes, acquired in `init_state`; `None` disables Copy.
    clipboard: RefCell<Option<ClipboardHandle>>,
    /// The node the area holds the focus with once the user selects in it.
    focus: Rc<FocusNode>,
    /// Whether the area holds the focus: a blur dims the highlight and
    /// keeps the selection.
    focused: Cell<bool>,
    pointer: PointerState,
    /// Where a text that leaves while holding an end has the selection
    /// moved after the frame, acquired in `init_state`.
    post_frame: RefCell<Option<PostFrameHandle>>,
    /// Whether the selection is already to be settled after the frame.
    settle_pending: Cell<bool>,
    /// The texts in the order the parts were last given in.
    parts_order: RefCell<Vec<SemanticsAnchor>>,
    /// Whether the order of the texts is looked at after the next frame.
    order_followed: Cell<bool>,
    /// Cleared when the area is disposed, so what was scheduled before then
    /// finds no area to tell.
    mounted: Cell<bool>,
    /// Whether the selection ran backward when the texts were last given their parts, its anchor
    /// after its focus: an end that leaves is moved to the side it was on.
    backward: Cell<bool>,
    /// What the keys remember about the moving end.
    caret: Cell<CaretMemory>,
    /// The touch handles.
    handles: HandleState,
    /// The area's actions, which its menu items perform through.
    chain: AreaChain,
    /// The area's content, which a popup no pointer opened is placed by.
    anchor: SubtreeAnchor,
    /// The controller the area serves, attached while it is mounted.
    controller: RefCell<Option<SelectionController>>,
    /// One-shot reading order computed immediately before [`Self::commit`] in the
    /// same synchronous input turn, consumed once by [`Self::covered`] so drag
    /// moves and key steps do not sort the area's texts twice.
    pub(super) cached_order: RefCell<Option<ReadingOrder>>,
}

impl SelectionModel {
    /// Takes `selection` from the user's `input` as the area's, once each
    /// end is snapped into a registered text: an end naming a text this area
    /// does not hold refuses the whole request; `None` selects nothing. A
    /// committed selection takes the focus. Tells the listener after the
    /// selection is committed and no borrow is held, since it may rebuild
    /// the area or select again. A wake or focus listener that panics still
    /// lets the listener hear of the committed selection; the first failure
    /// is resumed afterwards. Answers whether the request was taken.
    fn select(
        &self,
        ctx: &mut EventContext<'_>,
        selection: Option<&DocumentSelection>,
        input: SelectionInput,
    ) -> bool {
        self.commit(
            ctx,
            selection,
            SelectionChangeCause::User(input),
            CaretMemory::default(),
        )
    }

    /// [`select`](Self::select) for any `cause`: only the user's selection
    /// takes the focus, and a controller's hides the handles. `caret` is
    /// what the keys remember about the new moving end. The memory is
    /// stored with the selection, before any callback runs, so a panicking
    /// callback cannot part the two. The controller's listeners hear of the
    /// change after the area's listener.
    fn commit(
        &self,
        ctx: &mut EventContext<'_>,
        selection: Option<&DocumentSelection>,
        cause: SelectionChangeCause,
        caret: CaretMemory,
    ) -> bool {
        let cached_order = self.cached_order.borrow_mut().take();
        let selection = match selection {
            Some(selection) => match self.registry.snap(selection) {
                Some(snapped) => Some(snapped),
                None => return false,
            },
            None => None,
        };
        // The memory belongs to the latest input even when the ends stay
        // put: Shift+End at a short line's end forgets the column.
        self.caret.set(caret);
        if *self.selection.borrow() == selection {
            // A controller's selection hides the handles even when it keeps
            // the range a touch selected; the range is no change to report.
            if cause == SelectionChangeCause::Programmatic {
                let mut failure = FirstPanic::new();
                self.hide_handles(&mut failure);
                failure.resume();
            }
            return true;
        }
        *self.cached_order.borrow_mut() = cached_order;
        let covered = selection
            .as_ref()
            .and_then(|selection| self.covered(selection));
        let has_selection = covered.as_ref().is_some_and(Coverage::selects_any);
        self.cached_order.borrow_mut().take();
        let take_focus = matches!(cause, SelectionChangeCause::User(_)) && selection.is_some();
        let selected_any = selection.is_some();
        *self.selection.borrow_mut() = selection;
        let rebuild = self.rebuild.borrow().clone();
        let listener = self.on_selection_changed.borrow().clone();
        let selected = if listener.is_some() {
            let text = covered.as_ref().and_then(Coverage::text);
            text.map(|text| SelectedText { text })
        } else {
            None
        };
        let primary = self.primary.borrow().clone();
        let controller = self.controller.borrow().clone();
        let mut failure = FirstPanic::new();
        // Nothing selected has nothing to hold; otherwise the handles follow
        // the new ends, whose lines may differ in height; a controller's
        // selection is not under a finger, so it hides them. Hidden before the
        // highlight, which then publishes no ends.
        if selected_any && cause != SelectionChangeCause::Programmatic {
            self.handles.refresh(&mut failure);
        } else {
            self.handles.hide(&mut failure);
        }
        failure.contain(|| {
            if let Some(rebuild) = rebuild {
                rebuild.schedule(RebuildReason::StateChange);
            }
        });
        if take_focus && !self.focus.has_primary_focus() {
            failure.contain(|| {
                let _outcome = self.focus.request_focus();
            });
        }
        self.highlight(covered.as_ref(), &mut failure);
        // A frame whose drawing is suspended asks its host for the next one here.
        failure.contain(|| {
            if let Some(this) = self.this.upgrade() {
                this.follow_order();
            }
        });
        // The claim reads the selection when another client asks, so it
        // answers with what the area holds selected then.
        failure.contain(|| {
            primary.selection_changed(has_selection, || {
                let this = Weak::clone(&self.this);
                move || this.upgrade()?.selected_text()
            });
        });
        if let Some(listener) = listener {
            let change = SelectionChange { selected, cause };
            failure.contain(|| {
                listener(ctx, &change);
            });
            failure.retire(listener);
        }
        if let Some(controller) = controller {
            controller.notify(&mut failure);
        }
        failure.resume();
        true
    }

    /// Shows the handles under the selection's ends, when an overlay can
    /// hold them. A wake that fails is held in `failure`, after the ends
    /// are published.
    fn show_handles(self: &Rc<Self>, failure: &mut FirstPanic) {
        if !self.handles.shown.get() && self.handles.show(self, failure) {
            self.republish_ends(failure);
        }
    }

    /// Hides the handles, if they are shown. A wake that fails is held in
    /// `failure`, after the ends are withdrawn.
    fn hide_handles(&self, failure: &mut FirstPanic) {
        if self.handles.hide(failure) {
            self.republish_ends(failure);
        }
    }

    /// Derives again what each text highlights and which ends it holds the links of; the selection
    /// itself is unchanged.
    ///
    /// Where an end is in a text that has no place in the order, as one on a page that is covered,
    /// no part can be derived: each text keeps the one it has for when the page is back, one that
    /// joins has none until the parts are next derived, and the links of hidden handles are withdrawn
    /// all the same.
    fn republish_ends(&self, failure: &mut FirstPanic) {
        let selection = self.selection.borrow().clone();
        let covered = selection
            .as_ref()
            .and_then(|selection| self.covered(selection));
        if selection.is_none() || covered.is_some() {
            self.highlight(covered.as_ref(), failure);
        } else if !self.handles.shown.get() {
            let entries = self.registry.entries.borrow().clone();
            for entry in entries {
                if entry.handles.take() != (None, None) {
                    failure.contain(|| entry.schedule_rebuild());
                }
            }
        }
    }

    /// The direction the area reads in.
    fn text_direction(&self) -> TextDirection {
        self.direction.get()
    }

    /// The area gained or lost the focus: it rebuilds with the active or the
    /// dimmed highlight, and keeps its selection. Losing it hides the
    /// handles, which would otherwise stay above whatever took the focus,
    /// such as a route pushed over the area, and ends a long press's extension:
    /// that touch no longer selects in an area it left.
    fn focus_changed(&self, focused: bool) {
        if self.focused.replace(focused) == focused {
            return;
        }
        let mut failure = FirstPanic::new();
        if !focused {
            self.drag_ended(SelectionInput::Touch);
            self.hide_handles(&mut failure);
        }
        let rebuild = self.rebuild.borrow().clone();
        if let Some(rebuild) = rebuild {
            failure.contain(|| rebuild.schedule(RebuildReason::StateChange));
        }
        failure.resume();
    }

    /// The area's texts changed as `change` says, in a build or as it ends. While something is
    /// selected, the selection is settled over them after the frame, once they are laid out: see
    /// [`settle_selection`](Self::settle_selection). A text that holds no end, and in which no drag
    /// under way began, leaves nothing to
    /// settle. A text that moved takes the edge of its host's part along at once, in the build that
    /// moved it.
    /// Without a post-frame lane a selection keeps naming a departed
    /// text, which selects nothing until the user selects again.
    fn texts_changed(self: &Rc<Self>, change: TextsChange<'_>) {
        let holds_an_end = |text: &SemanticsAnchor| {
            self.selection.borrow().as_ref().is_some_and(|selection| {
                selection.anchor().text() == text || selection.focus().text() == text
            })
        };
        let settles = match change {
            TextsChange::Joined | TextsChange::Reworded => self.selection.borrow().is_some(),
            TextsChange::Moved(text) => {
                for beside in self.registry.settle_beside(text) {
                    beside.schedule_rebuild();
                }
                self.selection.borrow().is_some()
            }
            TextsChange::Left(text) => holds_an_end(text) || self.drag_began_in(text),
        };
        if !settles || self.settle_pending.replace(true) {
            return;
        }
        let Some(post_frame) = self.post_frame.borrow().clone() else {
            self.settle_pending.set(false);
            tracing::warn!("SelectionArea: no post-frame lane to settle the selection");
            return;
        };
        let model = Rc::downgrade(self);
        let scheduled = post_frame.schedule(move |_| {
            if let Some(model) = Weak::upgrade(&model) {
                model.settle_selection();
            }
        });
        if let Err(error) = scheduled {
            self.settle_pending.set(false);
            tracing::warn!(?error, "SelectionArea: the post-frame lane is closed");
        }
    }

    /// Follows the order of the texts while the selection runs over several of them: texts that
    /// change places tell nobody, so after a frame that laid something out and left them in
    /// another order each is given the part it covers now. The ends stay in their texts.
    ///
    /// A frame that lays nothing out costs one comparison, and one that does a pass over the texts
    /// of the area. Texts that a transform alone puts in another order wait for the next layout.
    fn follow_order(self: &Rc<Self>) {
        let selection = self.selection.borrow().clone();
        let spans_several = selection.is_some_and(|it| it.anchor().text() != it.focus().text())
            && self.mounted.get();
        if !spans_several || self.order_followed.replace(true) {
            return;
        }
        let Some(post_frame) = self.post_frame.borrow().clone() else {
            self.order_followed.set(false);
            return;
        };
        let laid_out = self.layouts_run();
        let model = Rc::downgrade(self);
        let scheduled = post_frame.schedule(move |_| {
            let Some(model) = Weak::upgrade(&model) else {
                return;
            };
            model.order_followed.set(false);
            // The watch goes on though the wake of a text fails.
            model.follow_order();
            if model.order_followed.get() && model.layouts_run() != laid_out && !model.is_in_order()
            {
                let mut failure = FirstPanic::new();
                model.republish_ends(&mut failure);
                failure.resume();
            }
        });
        if scheduled.is_err() {
            self.order_followed.set(false);
        }
    }

    /// Whether the texts follow each other as when they were last given their parts. One that is
    /// not shown now, or whose words were silenced, is passed over and keeps its part for when it is
    /// back.
    fn is_in_order(&self) -> bool {
        let given = self.parts_order.borrow();
        let mut given = given.iter();
        let follows = |text: &OrderedText| given.any(|it| *it == text.entry.anchor);
        self.ordered().iter().all(follows)
    }

    /// How many layouts the area's render tree has run; `None` while it is not to be read.
    fn layouts_run(&self) -> Option<u64> {
        let pipeline = self.pipeline.borrow().clone()?;
        pipeline.try_with_layout(PipelineOwner::layout_roots_total)
    }

    /// Settles the selection over the texts as they are now. While both of its ends are in texts of
    /// the area, each text is given the part it covers in their order now, where they have one
    /// ([`republish_ends`](Self::republish_ends)), and nobody is told: the selection is where it was.
    ///
    /// Otherwise it moves each end held by a text that left onto the edge of what the
    /// selection still highlights in the texts that stay: an end on the
    /// earlier side moves to the start of the first of them, an end on the
    /// later side to the end of the last. The side is the one it was on when the texts were last given
    /// their parts, whatever order they come in now. Nothing left highlighted on that side clears
    /// the selection. The listener hears of the result; the focus stays
    /// where it is.
    fn settle_selection(&self) {
        self.settle_pending.set(false);
        if !self.mounted.get() {
            return;
        }
        let selection = self.selection.borrow().clone();
        let stays = (selection.as_ref()).is_none_or(|it| self.registry.snap(it).is_some());
        if stays {
            // The ends are where they were, though a drag may have begun in a text that left.
            self.rebase_drag(|at| self.registry.holds(at.text()), selection.as_ref());
            let mut failure = FirstPanic::new();
            self.republish_ends(&mut failure);
            failure.resume();
            return;
        }
        let Some(selection) = selection else {
            return;
        };
        let ordered = self.ordered();
        let held = |at: &DocumentPosition| ordered.rank_of(at).is_some();
        let (anchor_held, focus_held) = (held(selection.anchor()), held(selection.focus()));
        let highlighted: Vec<DocumentPosition> = ordered
            .iter()
            .filter_map(|text| {
                let range = text.entry.highlighted()?;
                Some([text.at(range.start), text.at(range.end)])
            })
            .flatten()
            .collect();
        let next = highlighted
            .iter()
            .min_by(|a, b| ordered.compare(a, b))
            .zip(highlighted.iter().max_by(|a, b| ordered.compare(a, b)))
            .and_then(|(first, last)| {
                let backward = self.backward.get();
                if !anchor_held && !focus_held {
                    let (anchor, focus) = if backward {
                        (last, first)
                    } else {
                        (first, last)
                    };
                    return Some(DocumentSelection::new(anchor.clone(), focus.clone()));
                }
                // The kept end bounds the selection on one side; the departed end takes the other.
                // Texts put in another order as it left can leave nothing on that side.
                let kept_earlier = anchor_held != backward;
                let moved = if kept_earlier { last } else { first };
                let (kept, next) = if anchor_held {
                    let kept = selection.anchor();
                    (kept, DocumentSelection::new(kept.clone(), moved.clone()))
                } else {
                    let kept = selection.focus();
                    (kept, DocumentSelection::new(moved.clone(), kept.clone()))
                };
                let runs = ordered.compare(kept, moved);
                (if kept_earlier {
                    runs.is_lt()
                } else {
                    runs.is_gt()
                })
                .then_some(next)
            });
        self.rebase_drag(held, next.as_ref());
        *self.cached_order.borrow_mut() = Some(ordered);
        self.writer.write(|ctx| {
            self.commit(
                ctx,
                next.as_ref(),
                SelectionChangeCause::TextRemoved,
                CaretMemory::default(),
            );
        });
    }

    /// The text the area holds selected now; `None` when it covers none.
    /// The stored ends are snapped against the texts as they are now, as a
    /// paint does: a text rebuilt since may no longer have a boundary there.
    fn selected_text(&self) -> Option<String> {
        let selection = self.selection.borrow().clone()?;
        let selection = self.registry.snap(&selection)?;
        self.covered(&selection)?.text()
    }

    /// Gives each registered text its part of `covered` to highlight, and rebuilds only the texts
    /// whose part takes other bytes. A part is what bounds it ([`covered_part`]), so a text edited
    /// while selected highlights what it covers now; its layout paints only the lines it shows. A
    /// rebuild that panics stops neither the others nor the caller's listener: its failure is
    /// held in `failure`. While the handles are shown, the first text with a part publishes the
    /// start for its handle and the last the end.
    fn highlight(&self, covered: Option<&Coverage>, failure: &mut FirstPanic) {
        let shown = self.handles.shown.get();
        let entries = self.registry.entries.borrow().clone();
        let mut by_entry: Vec<(Option<CoveredPart>, HandleEnds)> =
            entries.iter().map(|_| (None, (None, None))).collect();
        if let Some(covered) = covered {
            let order = covered.order.iter().map(|text| text.entry.anchor.clone());
            self.parts_order.replace(order.collect());
            self.backward.set(covered.backward);
            for part in covered.highlighted() {
                if let Some((highlight, _)) = by_entry.get_mut(covered.order[part.rank].index) {
                    *highlight = Some(part.part());
                }
            }
            if let (true, Some(((start, _), (end, _)))) = (shown, covered.bounds()) {
                if let Some((_, ends)) = by_entry.get_mut(covered.order[start].index) {
                    ends.0 = Some(self.handles.link(HandleSide::Start));
                }
                if let Some((_, ends)) = by_entry.get_mut(covered.order[end].index) {
                    ends.1 = Some(self.handles.link(HandleSide::End));
                }
            }
        }
        let mut changed = Vec::new();
        for (entry, (part, ends)) in entries.into_iter().zip(by_entry) {
            let before = entry.highlighted();
            *entry.part.borrow_mut() = part;
            self.registry.settle_part(&entry);
            let moved = entry.handles.replace(ends) != ends;
            if entry.highlighted() != before || moved {
                changed.push(entry);
            }
        }
        for entry in changed {
            failure.contain(|| entry.schedule_rebuild());
        }
    }
}

/// What happened to the texts of an area.
pub(super) enum TextsChange<'a> {
    /// A text joined it.
    Joined,
    /// This one stands in another widget of a text, or in one of another text.
    Moved(&'a SemanticsAnchor),
    /// A text that widgets stand in or the selection covers shows other words: an end of the
    /// selection can have come to the other side of a widget, and where the highlight starts and
    /// ends, which the handles stand at, to another text.
    Reworded,
    /// This one left it.
    Left(&'a SemanticsAnchor),
}

/// Told of each change of an area's texts.
type TextsListener = Box<dyn Fn(TextsChange<'_>)>;

/// The texts registered with one area, in registration order.
#[derive(Default)]
pub(super) struct SelectionRegistry {
    entries: RefCell<Vec<Rc<SelectableEntry>>>,
    /// Index of each entry in `entries` by its unique anchor, keeping `holds`,
    /// `snap`, `register`, and `settle_part` `O(1)`.
    pub(super) by_anchor: RefCell<FxHashMap<SemanticsAnchor, usize>>,
    /// Told of each change of the texts, once the entries are no
    /// longer borrowed.
    on_change: RefCell<Option<TextsListener>>,
}

impl SelectionRegistry {
    fn register(&self, entry: &Rc<SelectableEntry>) {
        {
            let mut entries = self.entries.borrow_mut();
            let mut by_anchor = self.by_anchor.borrow_mut();
            if let Some(&at) = by_anchor.get(&entry.anchor)
                && entries.get(at).is_some_and(|held| Rc::ptr_eq(held, entry))
            {
                return;
            }
            if entries.iter().any(|held| Rc::ptr_eq(held, entry)) {
                return;
            }
            let at = entries.len();
            by_anchor.insert(entry.anchor.clone(), at);
            entries.push(Rc::clone(entry));
        }
        self.tell(TextsChange::Joined);
    }

    /// Lets `entry` go, with its highlight: a text that moves to another
    /// area must not paint this one's selection there.
    fn unregister(&self, entry: &Rc<SelectableEntry>) {
        let left = {
            let mut entries = self.entries.borrow_mut();
            let mut by_anchor = self.by_anchor.borrow_mut();
            let found = by_anchor
                .get(&entry.anchor)
                .copied()
                .filter(|&at| entries.get(at).is_some_and(|held| Rc::ptr_eq(held, entry)))
                .or_else(|| entries.iter().position(|held| Rc::ptr_eq(held, entry)));
            if let Some(at) = found {
                entries.remove(at);
                by_anchor.remove(&entry.anchor);
                for (index, remaining) in entries[at..].iter().enumerate() {
                    by_anchor.insert(remaining.anchor.clone(), at + index);
                }
                true
            } else {
                false
            }
        };
        if !left {
            return;
        }
        entry.part.borrow_mut().take();
        self.tell(TextsChange::Left(&entry.anchor));
    }

    fn tell(&self, change: TextsChange<'_>) {
        if let Some(on_change) = self.on_change.borrow().as_ref() {
            on_change(change);
        }
    }

    /// Whether `text` is one of the area's.
    fn holds(&self, text: &SemanticsAnchor) -> bool {
        self.by_anchor.borrow().contains_key(text)
    }

    /// `selection` with each end in a registered text, its byte clamped to
    /// that text's length and moved down to a grapheme boundary, so no end
    /// splits a user-perceived character; `None` when an end names a text
    /// this area does not hold.
    fn snap(&self, selection: &DocumentSelection) -> Option<DocumentSelection> {
        let entries = self.entries.borrow();
        let by_anchor = self.by_anchor.borrow();
        let snap = |at: &DocumentPosition| {
            let entry = by_anchor
                .get(at.text())
                .and_then(|&index| entries.get(index))?;
            let text = entry.text.borrow();
            let byte = text_boundaries::grapheme_floor(&text, at.byte());
            Some(DocumentPosition::new(at.text().clone(), byte))
        };
        Some(DocumentSelection::new(
            snap(selection.anchor())?,
            snap(selection.focus())?,
        ))
    }
}

/// One registered text: the anchor its node declares, its plain text, where
/// its paragraph is read, the part of it the selection highlights and what
/// rebuilds it when that part changes.
struct SelectableEntry {
    anchor: SemanticsAnchor,
    /// The paragraph's own flattened text, shared with it.
    text: RefCell<SharedText>,
    /// The byte of each placeholder in the text, with the ordinal of each one a widget fills.
    placeholders: RefCell<Vec<(usize, Option<PlaceholderOrdinal>)>>,
    /// The text the widget around this one stands in; `None` for a text of the area's own.
    host: RefCell<Option<InlineHost>>,
    /// Holds the paragraph's id while it is mounted.
    subtree: SubtreeAnchor,
    /// The part of it the selection covers.
    part: RefCell<Option<CoveredPart>>,
    /// The links it publishes the selection's start and end under, for the
    /// handles, while it holds them.
    handles: Cell<HandleEnds>,
    /// Made when the text joins; a text that leaves takes it, since what
    /// reads the area can still hold the entry.
    rebuild: RefCell<Option<RebuildHandle>>,
}

impl SelectableEntry {
    /// The bytes the selection covers of the text; `None` where it covers none.
    fn highlighted(&self) -> Option<Range<usize>> {
        let part = self.part.borrow();
        part.as_ref()
            .map(CoveredPart::bytes)
            .filter(|bytes| !bytes.is_empty())
    }

    /// Builds the text again, for the part of it the selection covers.
    fn schedule_rebuild(&self) {
        let rebuild = self.rebuild.borrow().clone();
        if let Some(rebuild) = rebuild {
            rebuild.schedule(RebuildReason::StateChange);
        }
    }
}

/// The links a text publishes the selection's start and end under.
pub(in crate::text) type HandleEnds = (Option<LayerLink>, Option<LayerLink>);

/// What a text publishes for the handles at the ends of `range`: the caret before its first byte
/// under the first of `links`, and the one after its last under the second. The start stands on the
/// line after it and the end on the line it ends, so an end at a soft wrap stays with its glyphs.
pub(in crate::text) fn handle_leaders(
    range: &Range<usize>,
    links: HandleEnds,
) -> SmallVec<[TextLeader; 2]> {
    [
        (links.0, TextPosition::downstream(range.start)),
        (links.1, TextPosition::upstream(range.end)),
    ]
    .into_iter()
    .filter_map(|(link, at)| Some(TextLeader::new(link?, AnchoredText::Caret(at))))
    .collect()
}

/// The selected bytes of one text, the colour that highlights them and the
/// links it publishes the selection's ends under.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Highlight {
    pub(super) range: Range<usize>,
    pub(super) color: Color,
    pub(super) handles: HandleEnds,
}

/// Hands the area's registry and highlight colour to the texts beneath it, and to those in a
/// widget among a text's words that text; a
/// disabled container hands no registry.
#[derive(Clone)]
pub(super) struct SelectionScope {
    data: ScopeData,
    child: BoxedView,
}

/// What a [`SelectionScope`] hands down.
#[derive(Clone)]
pub(super) struct ScopeData {
    registry: Option<Rc<SelectionRegistry>>,
    color: Color,
    /// The text the widget this is set around stands in; `None` around the area's own content.
    host: Option<InlineHost>,
}

impl std::fmt::Debug for SelectionScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectionScope")
            .field("enabled", &self.data.registry.is_some())
            .field("color", &self.data.color)
            .finish_non_exhaustive()
    }
}

impl SelectionScope {
    /// The registry of the area the text at `ctx` belongs to, the colour
    /// it highlights with and the text it is nested in, registering a dependency on them.
    fn registry_of(
        ctx: &dyn BuildContext,
    ) -> Option<(Rc<SelectionRegistry>, Color, Option<InlineHost>)> {
        ctx.depend_on::<Self, _>(|scope| {
            scope
                .data
                .registry
                .clone()
                .map(|registry| (registry, scope.data.color, scope.data.host.clone()))
        })
        .flatten()
    }
}

impl InheritedView for SelectionScope {
    type Data = ScopeData;

    fn data(&self) -> &Self::Data {
        &self.data
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        let registry_changed = match (&self.data.registry, &old.data.registry) {
            (Some(new), Some(old)) => !Rc::ptr_eq(new, old),
            (None, None) => false,
            _ => true,
        };
        registry_changed || self.data.color != old.data.color || self.data.host != old.data.host
    }
}

impl View for SelectionScope {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::inherited(self)
    }

    // The scope stands where its child stood among a text's widgets, so they reconcile by the
    // child's local key. A global key stays on the child alone: the registry holds one element
    // per global key.
    fn key(&self) -> Option<&dyn ViewKey> {
        self.child.key().filter(|key| !key.is_global_key())
    }
}

/// Takes a subtree out of the enclosing [`SelectionArea`]: its text is plain
/// static text again, as on a button's label.
#[derive(Clone, Debug)]
pub struct SelectionContainer {
    child: BoxedView,
    site: CreationSite,
}

impl SelectionContainer {
    /// `child`, whose text no enclosing area selects.
    #[track_caller]
    pub fn disabled(child: impl IntoView) -> Self {
        Self {
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }
}

impl View for SelectionContainer {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl StatelessView for SelectionContainer {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        SelectionScope {
            data: ScopeData {
                registry: None,
                color: Color::TRANSPARENT,
                host: None,
            },
            child: self.child.clone(),
        }
    }
}
