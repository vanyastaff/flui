//! [`ListWheelScrollView`] and its state, which owns the wheel's run.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{MotionPolicy, SharedCurve};
use flui_foundation::geometry::Axis;
use flui_foundation::panic::{catch, discard_payload};
use flui_foundation::{CreationSite, MutatedDuringBuild, Subscription, ViewKey};
use flui_objects::{
    ScrollItems, ScrolledItem, WheelConfig, WheelItemExtent, WheelOpacity, WheelShape,
};
use flui_platform::input::capabilities::PointerKindSet;
use flui_rendering::view::{CacheExtentStyle, ScrollPosition};
use flui_scheduler::PostFrameHandle;
use flui_view::View as _;
use flui_view::element::SliverWheel;
use flui_view::environment::MediaQuery;
use flui_view::handler::{ValueCallback, value_callback};
use flui_view::prelude::StatefulView;
use flui_view::{
    BoxedView, BuildContext, EventContext, EventOutcome, IntoView, LifecycleContext, ViewExt,
    ViewState, WriterSource,
};

use super::controller::ListWheelController;
use super::copies;
use super::run::{WheelItems, WheelRun};
use super::snap::WheelSnap;
use crate::localization::axis_direction_from_axis_reverse_and_directionality;
use crate::scroll::config::CountedItems;
use crate::scroll::sliver_list::wrap_builder_in_repaint_boundaries;
use crate::scroll::{
    ScrollController, ScrollView, Scrollable, SharedScrollPhysics, SharedSnapPolicy, Viewport,
};

type ItemBuilder = Rc<dyn Fn(usize) -> Option<BoxedView>>;
type FindIndex = Rc<dyn Fn(&dyn ViewKey) -> Option<usize>>;

/// A list whose items stand round a cylinder, the one at the centre selected: a picker of an
/// hour, a unit, a name.
///
/// Every scroll rests on an item. A fling coasts to one; a notch of a mouse wheel, an arrow key
/// and a step of a screen reader go to the next. Items are built as they turn into sight, each
/// laid out at the item extent along the axis and the viewport's extent across it.
///
/// The wheel stays on its item when the data changes under it: another count, another item
/// extent (a larger text scale), items that arrive after it was mounted. With
/// [`find_index_by_key`](Self::find_index_by_key) it follows the item through a new order too.
///
/// It is one stop of Tab, with a focus ring: the arrows turn it by an item, Home and End go to its
/// ends.
///
/// It fills what it is given, so it needs a bounded extent along its axis and across it.
///
/// A state keeps the controller, and its `build` clones it:
///
/// ```no_run
/// # use flui_widgets::{ListWheelController, ListWheelScrollView, SizedBox, Text};
/// fn picker(minutes: &ListWheelController) -> SizedBox {
///     SizedBox::height(216.0).child(
///         ListWheelScrollView::builder(60, 32.0, |minute| Text::new(format!("{minute:02}")))
///             .controller(minutes.clone())
///             .on_selected_item_changed(|_ctx, minute| println!("{minute} minutes")),
///     )
/// }
/// ```
#[derive(Clone, StatefulView)]
pub struct ListWheelScrollView {
    item_count: usize,
    item_extent: WheelItemExtent,
    builder: ItemBuilder,
    find_index_by_key: Option<FindIndex>,
    shape: WheelShape,
    off_center_opacity: WheelOpacity,
    is_looping: bool,
    controller: Option<ListWheelController>,
    on_selected_item_changed: Option<ValueCallback<usize>>,
    scroll_direction: Axis,
    reverse: bool,
    physics: Option<SharedScrollPhysics>,
    devices: Option<PointerKindSet>,
    semantic_label: Option<String>,
    autofocus: bool,
    #[view(site)]
    site: CreationSite,
}

impl fmt::Debug for ListWheelScrollView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListWheelScrollView")
            .field("item_count", &self.item_count)
            .field("item_extent", &self.item_extent)
            .field("shape", &self.shape)
            .field("off_center_opacity", &self.off_center_opacity)
            .field("controller", &self.controller)
            .field("scroll_direction", &self.scroll_direction)
            .field("reverse", &self.reverse)
            .finish_non_exhaustive()
    }
}

impl ListWheelScrollView {
    /// A vertical wheel of `item_count` items, `item_extent` logical pixels long each, the
    /// `index`th built by `builder`.
    ///
    /// # Panics
    ///
    /// Panics where [`WheelItemExtent::try_new`] refuses `item_extent`: outside 1 to 10 000 000.
    #[must_use]
    #[track_caller]
    pub fn builder<F, V>(item_count: usize, item_extent: f64, builder: F) -> Self
    where
        F: Fn(usize) -> V + 'static,
        V: IntoView,
    {
        let item_extent = match WheelItemExtent::try_new(item_extent) {
            Ok(extent) => extent,
            Err(error) => panic!("{error}; `WheelItemExtent::try_new` checks one"),
        };
        Self {
            item_count,
            item_extent,
            builder: Rc::new(move |index| Some(builder(index).into_view().boxed())),
            find_index_by_key: None,
            shape: WheelShape::default(),
            off_center_opacity: WheelOpacity::OPAQUE,
            is_looping: false,
            controller: None,
            on_selected_item_changed: None,
            scroll_direction: Axis::Vertical,
            reverse: false,
            physics: None,
            devices: None,
            semantic_label: None,
            autofocus: false,
            site: CreationSite::here(),
        }
    }

    /// Finds the index an item has now by its view's key. With it the wheel stays on its item,
    /// and an item in sight keeps its state, when the order changes. Without it the wheel stays
    /// on its index.
    #[must_use]
    pub fn find_index_by_key(
        mut self,
        find: impl Fn(&dyn ViewKey) -> Option<usize> + 'static,
    ) -> Self {
        self.find_index_by_key = Some(Rc::new(find));
        self
    }

    /// The cylinder the items stand on and the magnifier over its centre.
    #[must_use]
    pub fn shape(mut self, shape: WheelShape) -> Self {
        self.shape = shape;
        self
    }

    /// How opaque the items away from the centre are (all are, by default).
    #[must_use]
    pub fn off_center_opacity(mut self, opacity: WheelOpacity) -> Self {
        self.off_center_opacity = opacity;
        self
    }

    /// Whether the first item follows the last one and the wheel turns round and round (default
    /// `false`). A wheel of a few items then shows an item more than once.
    ///
    /// A move to an item goes to its nearest copy, and Home and End go to the first and the last
    /// item of the turn the wheel is in. An item asked for past the last one is counted round.
    ///
    /// Each copy of an item has a state of its own, so an item under a `GlobalKey`, which names
    /// one element, belongs on a wheel that shows it once. Through a new order an item keeps its
    /// state while it stays on its side of the seam between the last item and the first.
    #[must_use]
    pub fn looping(mut self, looping: bool) -> Self {
        self.is_looping = looping;
        self
    }

    /// The controller that reads and moves the selected item. It is kept in a state and not made
    /// in a `build`: a wheel given another controller goes to that one's item.
    #[must_use]
    pub fn controller(mut self, controller: ListWheelController) -> Self {
        self.controller = Some(controller);
        self
    }

    /// Calls `callback` with the index of the item that became selected, once per change and
    /// after the frame that shows it: for every item a fling passes in a frame of its own, and
    /// when a change of the data gave the wheel's item another index.
    #[must_use]
    #[track_caller]
    pub fn on_selected_item_changed<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, usize) -> R + 'static,
        R: EventOutcome,
    {
        self.on_selected_item_changed = Some(value_callback(callback));
        self
    }

    /// The axis the wheel turns along (vertical by default). A horizontal one follows the
    /// reading direction.
    #[must_use]
    pub fn scroll_direction(mut self, axis: Axis) -> Self {
        self.scroll_direction = axis;
        self
    }

    /// Whether the first item is at the end of the axis (default `false`).
    #[must_use]
    pub fn reverse(mut self, reverse: bool) -> Self {
        self.reverse = reverse;
        self
    }

    /// How the wheel resists a pull past its ends, in place of what the
    /// [`ScrollBehavior`](crate::ScrollBehavior) answers.
    #[must_use]
    pub fn physics(mut self, physics: SharedScrollPhysics) -> Self {
        self.physics = Some(physics);
        self
    }

    /// Admits only drags and presses of these pointer kinds.
    #[must_use]
    pub fn allowed_devices(mut self, devices: PointerKindSet) -> Self {
        self.devices = Some(devices);
        self
    }

    /// What assistive technology calls the wheel, on the node that has its value and its focus.
    #[must_use]
    pub fn semantic_label(mut self, label: impl Into<String>) -> Self {
        self.semantic_label = Some(label.into());
        self
    }

    /// Takes the keyboard focus when mounted (default `false`).
    #[must_use]
    pub fn autofocus(mut self, autofocus: bool) -> Self {
        self.autofocus = autofocus;
        self
    }

    fn items(&self) -> WheelItems {
        WheelItems {
            extent: self.item_extent,
            count: self.item_count,
            is_looping: self.is_looping,
        }
    }

    /// Where the item at `index` of `old` is in this wheel, found by its key.
    fn index_of(&self, old: &Self, index: usize) -> Option<usize> {
        let find = self.find_index_by_key.as_ref()?;
        let found = catch(|| {
            let item = (old.builder)(index)?;
            find(item.key()?)
        });
        match found {
            Ok(found) => found,
            Err(caught) => {
                tracing::error!(
                    index,
                    panic = caught.text(),
                    "looking for a wheel's item by its key panicked: it keeps its index"
                );
                discard_payload(caught.into_payload());
                None
            }
        }
    }
}

/// What a mounted wheel shares with its controller, its snap policy and its scroll listener.
pub(super) struct Wheel {
    scroll: ScrollController,
    run: Rc<Cell<WheelRun>>,
    /// The index the application was last told of, or would have been with a callback, or opened
    /// the wheel on.
    told: Cell<usize>,
    /// Counts the times it was told. A report asked for before one of them has nothing left to
    /// say, and one asked for by the callback waits for the next frame.
    tellings: Cell<u64>,
    callback: RefCell<Option<ValueCallback<usize>>>,
    reduced_motion: Cell<bool>,
    post_frame: RefCell<Option<PostFrameHandle>>,
    writer: WriterSource,
}

impl Wheel {
    pub(super) fn selected(&self) -> Option<usize> {
        self.run.get().item_at(self.scroll.pixels())
    }

    /// The item a motion in flight takes the wheel to, else the selected one, else the one it
    /// stands on once it has any.
    pub(super) fn heading_item(&self) -> usize {
        let run = self.run.get();
        run.item_at(
            self.scroll
                .bound_for()
                .unwrap_or_else(|| self.scroll.pixels()),
        )
        .or_else(|| run.wanted())
        .unwrap_or(0)
    }

    pub(super) fn go_to(
        &self,
        item: usize,
        motion: Option<(Duration, SharedCurve)>,
    ) -> Result<(), MutatedDuringBuild> {
        self.scroll.check_build()?;
        let run = self.run.get();
        let here = run.slot_at(self.scroll.pixels()).unwrap_or(0);
        let Some(slot) = run.nearest(item, here) else {
            self.run.set(run.wanting(item));
            return Ok(());
        };
        let target = run.offset_of(slot);
        match motion {
            Some((duration, curve)) if !self.reduced_motion.get() => {
                self.scroll.animate_to(target, duration, curve)
            }
            _ => self.scroll.jump_to(target),
        }
    }

    /// Opens on `item` of `view`.
    fn open(&self, view: &ListWheelScrollView, item: usize) {
        let (run, offset) = WheelRun::standing_on(item, view.items());
        self.run.set(run);
        self.scroll.restate(offset, run.end());
    }

    /// Takes the items of `new` in place of those of `old`, on the item the wheel is heading
    /// for.
    fn follow_view(&self, old: &ListWheelScrollView, new: &ListWheelScrollView) {
        let next = self.run.get().succeeded_by(
            new.items(),
            self.scroll.pixels(),
            self.scroll.bound_for(),
            |item| new.index_of(old, item),
        );
        // Both before the end of a motion is told, so that a listener reads the two that
        // belong together.
        self.run.set(next.run);
        if let Some(offset) = next.offset {
            self.scroll.restate(offset, next.run.end());
        }
    }

    /// Tells the application of the selected item after this frame, if it is another than the
    /// last one told. What is told is read then: the data may have changed since.
    fn report(self: &Rc<Self>) {
        if self.selected().is_none_or(|item| item == self.told.get()) {
            return;
        }
        let post_frame = self.post_frame.borrow().clone();
        let Some(post_frame) = post_frame else {
            tracing::warn!("a wheel's selected item has no frame to be told after");
            return;
        };
        let telling = self.tellings.get();
        let wheel = Rc::downgrade(self);
        if let Err(error) = post_frame.schedule(move |_timing| {
            if let Some(wheel) = wheel.upgrade()
                && wheel.tellings.get() == telling
            {
                wheel.tellings.set(telling.wrapping_add(1));
                wheel.tell();
            }
        }) {
            tracing::warn!(?error, "a wheel's selected item was not told");
        }
    }

    fn tell(&self) {
        let Some(item) = self.selected() else {
            return;
        };
        if self.told.replace(item) == item {
            return;
        }
        let callback = self.callback.borrow().clone();
        if let Some(callback) = callback {
            self.writer.write(|ctx| callback(ctx, item));
        }
    }
}

/// The items of the run a wheel stands on.
#[derive(Debug)]
struct RunItems(Rc<Cell<WheelRun>>);

impl ScrollItems for RunItems {
    fn item_at(&self, offset: f64) -> Option<ScrolledItem> {
        let run = self.0.get();
        let loops = run.looped();
        ScrolledItem::try_new(
            run.item_at(offset)?,
            loops.unwrap_or_else(|| run.slots()),
            loops.is_some(),
        )
    }
}

impl CountedItems for RunItems {
    fn ends(&self, from: f64) -> Option<[f64; 2]> {
        self.0.get().ends(from)
    }

    fn offset_of(&self, item: usize, from: f64) -> Option<f64> {
        let run = self.0.get();
        let slot = run.nearest(item, run.slot_at(from)?)?;
        Some(run.offset_of(slot))
    }
}

/// Persistent state of a [`ListWheelScrollView`].
pub struct ListWheelScrollViewState {
    wheel: Rc<Wheel>,
    /// The application's controller.
    controller: Option<ListWheelController>,
    snap: SharedSnapPolicy,
    scrolled: Option<Subscription>,
}

impl fmt::Debug for ListWheelScrollViewState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListWheelScrollViewState")
            .field("controller", &self.controller)
            .finish_non_exhaustive()
    }
}

impl StatefulView for ListWheelScrollView {
    type State = ListWheelScrollViewState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let (run, _) = WheelRun::standing_on(0, self.items());
        let run = Rc::new(Cell::new(run));
        let wheel = Rc::new(Wheel {
            scroll: ScrollController::new(),
            run: Rc::clone(&run),
            told: Cell::new(0),
            tellings: Cell::new(0),
            callback: RefCell::new(self.on_selected_item_changed.clone()),
            reduced_motion: Cell::new(MediaQuery::motion_of(ctx) == Some(MotionPolicy::Reduce)),
            post_frame: RefCell::new(ctx.post_frame_handle()),
            writer: ctx.writer_source(),
        });
        let controller = self.controller.clone();
        let item = controller.as_ref().map_or(0, |held| held.attach(&wheel));
        wheel.open(self, item);
        wheel.told.set(wheel.heading_item());
        let follower = Rc::downgrade(&wheel);
        let scrolled = wheel.scroll.listenable().listen(Rc::new(move || {
            if let Some(wheel) = follower.upgrade() {
                wheel.report();
            }
        }));
        ListWheelScrollViewState {
            wheel,
            controller,
            snap: Rc::new(WheelSnap(run)),
            scrolled: Some(scrolled),
        }
    }
}

impl ViewState<ListWheelScrollView> for ListWheelScrollViewState {
    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.wheel
            .reduced_motion
            .set(MediaQuery::motion_of(ctx) == Some(MotionPolicy::Reduce));
        *self.wheel.post_frame.borrow_mut() = ctx.post_frame_handle();
    }

    fn did_update_view(&mut self, old_view: &ListWheelScrollView, new_view: &ListWheelScrollView) {
        // Dropped last: it runs the `Drop` of what the application captured.
        let _replaced = self
            .wheel
            .callback
            .replace(new_view.on_selected_item_changed.clone());
        let is_swapped = match (&old_view.controller, &new_view.controller) {
            (Some(old), Some(new)) => !old.ptr_eq(new),
            (None, None) => false,
            _ => true,
        };
        if is_swapped {
            // Before the new data: the item it leaves with is one of the old.
            let incoming = new_view.controller.clone();
            if let Some(outgoing) = std::mem::replace(&mut self.controller, incoming) {
                outgoing.detach(&self.wheel, self.wheel.heading_item());
            }
        }
        match &self.controller {
            Some(controller) if is_swapped => {
                let item = controller.attach(&self.wheel);
                self.wheel.open(new_view, item);
            }
            _ => self.wheel.follow_view(old_view, new_view),
        }
        self.wheel.report();
    }

    fn build(&self, view: &ListWheelScrollView, ctx: &dyn BuildContext) -> impl IntoView {
        let axis_direction = axis_direction_from_axis_reverse_and_directionality(
            ctx,
            view.scroll_direction,
            view.reverse,
        );
        let mut config = WheelConfig::new(view.item_extent);
        config.shape = view.shape;
        config.off_center_opacity = view.off_center_opacity;
        let run = self.wheel.run.get();
        let looped = run.looped();
        let builder = match looped {
            Some(_) => copies::by_slot(run, &view.builder),
            None => Rc::clone(&view.builder),
        };
        let mut items = SliverWheel::with_config(
            config,
            run.slots(),
            wrap_builder_in_repaint_boundaries(&builder),
        );
        if let Some(count) = looped {
            items = items.semantics(copies::semantics(run, count));
        }
        if let Some(find) = &view.find_index_by_key {
            let find = match looped {
                Some(_) => copies::find_slot(run, Rc::clone(find)),
                None => Rc::clone(find),
            };
            items = items.find_index_by_key(move |key| find(key));
        }
        let mut scrollable = Scrollable::new(move |position: ScrollPosition| {
            Viewport::new(position, (items.clone(),))
                .axis_direction(axis_direction)
                // A wheel builds what is in sight.
                .cache_extent(0.0, CacheExtentStyle::Pixel)
                .boxed()
        })
        .controller(self.wheel.scroll.clone())
        .snap_policy(Rc::clone(&self.snap))
        .scroll_direction(view.scroll_direction)
        .reverse(view.reverse)
        .autofocus(view.autofocus)
        .axis_direction(axis_direction);
        let config = scrollable.scroll_config_mut();
        config.items = Some(Rc::new(RunItems(Rc::clone(&self.wheel.run))));
        config.is_tab_stop = true;
        if let Some(physics) = &view.physics {
            scrollable = scrollable.physics(Rc::clone(physics));
        }
        if let Some(devices) = view.devices {
            scrollable = scrollable.allowed_devices(devices);
        }
        if let Some(label) = &view.semantic_label {
            scrollable = scrollable.semantic_label(label.clone());
        }
        scrollable
    }

    fn dispose(&mut self) {
        drop(self.scrolled.take());
        if let Some(controller) = &self.controller {
            controller.detach(&self.wheel, self.wheel.heading_item());
        }
        // The callback may hold the controller; the wheel does not outlive its state for it.
        let outgoing = self.wheel.callback.take();
        drop(outgoing);
    }
}
