//! The window an element is presented in (ADR-0237): `LifecycleContext::window`
//! hands a lifecycle hook a handle that reads the window's state, queues
//! commands through the host's control and goes closed with the window; the
//! host's system notices reach `LifecycleHandle::subscribe_notices` once, in
//! order, and are not replayed.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Point, Rect, Size};
use flui_foundation::{IdMint, NativeViewId, PressId, RenderId, TextDirection};
use flui_objects::RenderSizedBox;
use flui_platform::menu::{
    BarPlace, MenuBarEvent, MenuBarMenus, MenuBarPicture, MenuCommand, MenuTable,
};
use flui_platform::native_view::{
    FocusSide, NativeViewCommand, NativeViewError, NativeViewEvent, NativeViewSource,
};
use flui_platform::popup::{
    PlacementSide, PopupArea, PopupCommand, PopupDismissal, PopupEvent, PopupGeneration, PopupPage,
    PopupPlacement, WorkAreas,
};
use flui_platform::{
    AdmissionError, AppTitleBar, ControlsOffset, DisplayId, DisplayKey, DisplayRegistry,
    HostNotice, IconImage, SubmitError, SystemControls, WindowCapabilities, WindowCommand,
    WindowControl, WindowFrame, WindowGeometry, WindowIcon, WindowMode, WindowPosition,
    WindowState,
};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::SubtreeAnchor;
use flui_rendering::protocol::BoxProtocol;
use flui_view::__runtime::{BuildOwner, ElementTree};
use flui_view::__runtime::{LifecycleSource, WindowSource};
use flui_view::RebuildReason;
use flui_view::prelude::*;
use flui_view::{ShowPopupError, WindowClosed, WindowHandle, WindowPopup};

type Answer = Box<dyn Fn(&WindowCommand)>;

/// A control that records the commands it was handed.
#[derive(Clone)]
struct StubControl {
    submitted: Rc<RefCell<Vec<WindowCommand>>>,
    closes: Rc<Cell<usize>>,
    /// What the window honours, published once when the control was made.
    capabilities: WindowCapabilities,
    /// Run inside each command it takes, as a window system that answers at once.
    answers: Rc<RefCell<Option<Answer>>>,
    /// What the window says of itself, in place of the state it starts in.
    stands: Rc<RefCell<Option<WindowState>>>,
}

impl Default for StubControl {
    fn default() -> Self {
        Self {
            submitted: Rc::default(),
            closes: Rc::default(),
            capabilities: WindowCapabilities::ALL
                .publish()
                .expect("the process has publications left"),
            answers: Rc::default(),
            stands: Rc::default(),
        }
    }
}

impl WindowControl for StubControl {
    fn state(&self) -> WindowState {
        if let Some(stands) = &*self.stands.borrow() {
            return stands.clone();
        }
        let size = Size::new(320.0, 240.0);
        WindowState::new(
            WindowGeometry::try_new(None, size).expect("a finite size"),
            flui_platform::WindowExtent::try_new(size).expect("a finite size"),
        )
        .with_title(Some("Stub".to_owned()))
        .with_capabilities(self.capabilities)
    }
    fn submit(&self, command: WindowCommand) -> Result<(), SubmitError> {
        let admitted = command.admit(&self.state().capabilities)?;
        self.submitted.borrow_mut().push(admitted.command().clone());
        if let Some(answer) = &*self.answers.borrow() {
            answer(admitted.command());
        }
        Ok(())
    }
    fn request_close(&self, _asker: flui_platform::CloseAsker) {
        self.closes.set(self.closes.get() + 1);
    }
}

#[derive(Clone)]
struct Leaf;

impl RenderView for Leaf {
    type Protocol = BoxProtocol;
    type RenderObject = RenderSizedBox;
    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSizedBox::shrink()
    }
    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

impl View for Leaf {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::render_variable(self)
    }
}

/// A view whose `init_state` records what `LifecycleContext::window` answered.
#[derive(Clone, StatefulView)]
struct Asker {
    taken: Rc<RefCell<Vec<Option<WindowHandle>>>>,
}

struct AskerState {
    taken: Rc<RefCell<Vec<Option<WindowHandle>>>>,
}

impl StatefulView for Asker {
    type State = AskerState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        AskerState {
            taken: Rc::clone(&self.taken),
        }
    }
}

impl ViewState<Asker> for AskerState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.taken.borrow_mut().push(ctx.window());
    }

    fn build(&self, _view: &Asker, _ctx: &dyn BuildContext) -> impl IntoView {
        Leaf
    }
}

fn mount(control: Option<StubControl>) -> (Option<WindowSource>, Option<WindowHandle>) {
    let taken = Rc::new(RefCell::new(Vec::new()));
    let mut owner = BuildOwner::new();
    let source = control.map(|control| {
        let source = WindowSource::new(control);
        owner.set_window_handle(source.handle());
        source
    });
    let mut tree = ElementTree::new();
    let root = tree.mount_root(
        &Asker {
            taken: Rc::clone(&taken),
        }
        .boxed(),
        &mut owner.element_owner_mut(),
    );
    owner.schedule_build_for(root, 0, RebuildReason::InitialMount);
    owner.build_scope(&mut tree);
    let handle = taken.borrow().first().cloned().expect("init_state ran");
    (source, handle)
}

#[test]
fn a_lifecycle_hook_receives_the_window_it_is_presented_in() {
    let control = StubControl::default();
    let (_source, handle) = mount(Some(control));
    let handle = handle.expect("a presentation with a window hands it to init_state");
    let state = handle.state().expect("open");
    assert_eq!(state.title.as_deref(), Some("Stub"));
    assert_eq!(state.content_size, Size::new(320.0, 240.0));
    assert_eq!(
        handle.state().map(|state| state.capabilities),
        Ok(WindowCapabilities::ALL)
    );
}

#[test]
fn an_owner_without_a_window_hands_none() {
    let (_source, handle) = mount(None);
    assert!(handle.is_none());
}

#[test]
fn commands_reach_the_control_checked_and_in_order() {
    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (_source, handle) = mount(Some(control));
    let handle = handle.expect("window");
    handle.set_title("A").expect("accepted");
    let icon: WindowIcon = IconImage::try_new(1, vec![255; 4])
        .expect("one pixel is an image")
        .into();
    handle.set_icon(Some(icon.clone())).expect("accepted");
    handle.set_mode(WindowMode::Maximized).expect("accepted");
    let frame = WindowFrame::AppTitleBar(AppTitleBar::new().with_system_controls(
        SystemControls::Offset(ControlsOffset::try_new(17.0, 9.0).expect("finite offset")),
    ));
    handle.set_frame(frame).expect("accepted");
    assert_eq!(
        handle.set_size(
            flui_platform::WindowExtent::try_new(Size::new(0.0, 10.0)).expect("a finite extent")
        ),
        Err(SubmitError::Admission(AdmissionError::InvalidGeometry(
            flui_platform::InvalidGeometry::Empty {
                width: 0.0,
                height: 10.0
            }
        ))),
        "a size that describes no window is refused before the control"
    );
    let attention = Some(flui_platform::Attention::UntilSeen);
    handle.request_attention(attention).expect("accepted");
    handle.exclude_from_capture(true).expect("accepted");
    handle.hide().expect("accepted");
    assert_eq!(
        *submitted.borrow(),
        [
            WindowCommand::SetTitle("A".into()),
            WindowCommand::SetIcon(Some(icon)),
            WindowCommand::SetMode(WindowMode::Maximized),
            WindowCommand::SetFrame(frame),
            WindowCommand::RequestAttention(attention),
            WindowCommand::ExcludeFromCapture(true),
            WindowCommand::Hide
        ]
    );
}

#[test]
fn two_handles_are_equal_where_they_are_of_one_window() {
    let (_source, first) = mount(Some(StubControl::default()));
    let (_other, second) = mount(Some(StubControl::default()));
    let (first, second) = (first.expect("window"), second.expect("window"));
    assert!(first == first.clone() && first != second);
}

#[test]
fn closing_asks_the_control_and_does_not_close_the_handle() {
    let control = StubControl::default();
    let closes = Rc::clone(&control.closes);
    let (_source, handle) = mount(Some(control));
    let handle = handle.expect("window");
    handle.request_close().expect("accepted");
    assert_eq!(closes.get(), 1);
    assert!(handle.state().is_ok(), "a vetoed close leaves the window");
}

#[test]
fn the_handle_goes_closed_with_its_window_and_does_not_keep_it_alive() {
    let control = StubControl::default();
    let (source, handle) = mount(Some(control));
    let handle = handle.expect("window");
    let seen = Rc::new(Cell::new(0));
    let counted = Rc::clone(&seen);
    let (_, subscription) = handle
        .subscribe(move |_| counted.set(counted.get() + 1))
        .expect("open");

    let source = source.expect("source");
    source.close();
    assert_eq!(handle.state(), Err(WindowClosed));
    assert_eq!(handle.set_title("late"), Err(SubmitError::Closed));
    drop(subscription);

    let (source, handle) = mount(Some(StubControl::default()));
    let handle = handle.expect("window");
    drop(source);
    assert_eq!(
        handle.state(),
        Err(WindowClosed),
        "a handle outliving its host answers closed"
    );
}

/// A control whose first read of the state is overtaken: while it answers, the
/// host publishes a newer state, as an owner turn that interleaves with a
/// subscription would.
struct Overtaken {
    host: Rc<RefCell<Option<Rc<WindowSource>>>>,
    reads: Cell<usize>,
}

impl WindowControl for Overtaken {
    fn state(&self) -> WindowState {
        let size = Size::new(320.0, 240.0);
        let first = WindowState::new(
            WindowGeometry::try_new(None, size).expect("a finite size"),
            flui_platform::WindowExtent::try_new(size).expect("a finite size"),
        );
        if self.reads.replace(self.reads.get() + 1) == 0 {
            let newer = first
                .successor(first.clone().with_title(Some("newer".to_owned())))
                .expect("a change publishes");
            let host = self.host.borrow().clone().expect("the host is wired");
            host.publish(newer);
            host.drain();
        }
        first
    }
    fn submit(&self, _: WindowCommand) -> Result<(), SubmitError> {
        Ok(())
    }
    fn request_close(&self, _asker: flui_platform::CloseAsker) {}
}

#[test]
fn a_state_published_while_subscribing_is_not_lost() {
    let host = Rc::new(RefCell::new(None));
    let source = Rc::new(WindowSource::new(Overtaken {
        host: Rc::clone(&host),
        reads: Cell::new(0),
    }));
    *host.borrow_mut() = Some(Rc::clone(&source));
    let handle = source.handle();

    let heard = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&heard);
    let (returned, _subscription) = handle
        .subscribe(move |state| seen.borrow_mut().push(state.revision.get()))
        .expect("open");

    let newest_known = heard
        .borrow()
        .last()
        .copied()
        .unwrap_or_else(|| returned.revision.get());
    assert_eq!(
        newest_known,
        1,
        "the subscriber is told of the state published during the subscription \
         (heard {:?}, returned revision {})",
        heard.borrow(),
        returned.revision.get()
    );
    host.borrow_mut().take();
}

/// A control that reports `backdrop` and, on its first read, may have the
/// host publish `overtaken_by` first, as an owner turn interleaving with
/// the read would.
struct BackdropControl {
    host: std::rc::Weak<WindowSource>,
    backdrop: bool,
    overtaken_by: Option<bool>,
    reads: Cell<usize>,
}

impl BackdropControl {
    fn state_with(backdrop: bool) -> WindowState {
        let size = Size::new(320.0, 240.0);
        WindowState::new(
            WindowGeometry::try_new(None, size).expect("a finite size"),
            flui_platform::WindowExtent::try_new(size).expect("a finite size"),
        )
        .with_backdrop(backdrop)
    }

    fn source(backdrop: bool, overtaken_by: Option<bool>) -> Rc<WindowSource> {
        Rc::new_cyclic(|host| {
            WindowSource::new(Self {
                host: host.clone(),
                backdrop,
                overtaken_by,
                reads: Cell::new(0),
            })
        })
    }
}

impl WindowControl for BackdropControl {
    fn state(&self) -> WindowState {
        if self.reads.replace(self.reads.get() + 1) == 0
            && let Some(newer) = self.overtaken_by
        {
            let host = self.host.upgrade().expect("the host is open");
            host.publish(Self::state_with(newer));
        }
        Self::state_with(self.backdrop)
    }
    fn submit(&self, _: WindowCommand) -> Result<(), SubmitError> {
        Ok(())
    }
    fn request_close(&self, _asker: flui_platform::CloseAsker) {}
}

/// What a window's frames clear to (ADR-0469 §1): the colour set through the
/// handle, transparent while the window system draws a backdrop; the first
/// read takes the control's backdrop unless a newer state was published
/// while it answered, and each change, and only a change, runs the hook.
/// Fails if a published backdrop is lost to an older answer, if an equal
/// colour or backdrop asks for a frame, or if a closed source still asks.
#[test]
fn the_scene_background_follows_the_colour_and_the_backdrop_known_last() {
    use flui_layer::SceneBackground;
    use flui_painting::styling::OpaqueColor;

    let source = BackdropControl::source(true, None);
    let handle = source.handle();
    let changes = Rc::new(Cell::new(0));
    let counted = Rc::clone(&changes);
    source.on_background_change(move || counted.set(counted.get() + 1));
    assert_eq!(
        source.scene_background(),
        SceneBackground::Transparent {
            fallback: OpaqueColor::WHITE
        },
        "the first read takes the control's backdrop"
    );

    handle.set_background(OpaqueColor::WHITE).expect("open");
    assert_eq!(changes.get(), 0, "the colour it has is no change");
    handle.set_background(OpaqueColor::BLACK).expect("open");
    assert_eq!(changes.get(), 1);

    source.publish(BackdropControl::state_with(false));
    assert_eq!(
        changes.get(),
        1,
        "a published state runs no code the source does not own"
    );
    source.drain();
    assert_eq!(changes.get(), 2, "a backdrop that goes asks for a frame");
    assert_eq!(
        source.scene_background(),
        SceneBackground::Opaque(OpaqueColor::BLACK)
    );
    source.publish(BackdropControl::state_with(false));
    source.drain();
    assert_eq!(changes.get(), 2, "the backdrop it had is no change");

    source.publish(BackdropControl::state_with(true));
    source.close();
    assert_eq!(changes.get(), 2, "a closed window asks for no frame");
    assert_eq!(handle.set_background(OpaqueColor::WHITE), Err(WindowClosed));

    let overtaken = BackdropControl::source(false, Some(true));
    assert_eq!(
        overtaken.scene_background(),
        SceneBackground::Transparent {
            fallback: OpaqueColor::WHITE
        },
        "a state published while the control answered is newer than its answer"
    );
}

/// A change hook that panics loses nothing (ADR-0287): the state that changed
/// the backdrop reaches the subscribers and the frames clear to it, the panic
/// resumes after them, and the next change runs the hook again.
/// Fails if `publish` runs the hook before it commits the state, or if the
/// hook's panic skips the subscribers.
#[test]
fn a_panicking_background_hook_loses_no_state() {
    use flui_layer::SceneBackground;
    use flui_painting::styling::OpaqueColor;

    let source = BackdropControl::source(true, None);
    let handle = source.handle();
    let _ = source.scene_background();
    let heard = Rc::new(Cell::new(None));
    let seen = Rc::clone(&heard);
    let (_, _subscription) = handle
        .subscribe(move |state| seen.set(Some(state.backdrop)))
        .expect("open");
    let runs = Rc::new(Cell::new(0));
    let counted = Rc::clone(&runs);
    source.on_background_change(move || {
        counted.set(counted.get() + 1);
        panic!("the host's wake panics");
    });

    source.publish(BackdropControl::state_with(false));
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| source.drain()));
    assert!(caught.is_err(), "the hook's panic resumes");
    assert_eq!(runs.get(), 1);
    assert_eq!(heard.get(), Some(false), "the subscribers had the state");
    assert_eq!(
        source.scene_background(),
        SceneBackground::Opaque(OpaqueColor::WHITE)
    );

    source.publish(BackdropControl::state_with(true));
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| source.drain()));
    assert!(caught.is_err());
    assert_eq!(runs.get(), 2, "the next change runs the hook again");
    assert_eq!(heard.get(), Some(true));

    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        handle.set_background(OpaqueColor::BLACK)
    }));
    assert!(caught.is_err());
    assert_eq!(
        source.scene_background(),
        SceneBackground::Transparent {
            fallback: OpaqueColor::BLACK
        },
        "the colour is set before the hook runs"
    );
}

/// The hook runs with no borrow of the source held: it may read the
/// background, set the colour and replace itself, and a replaced hook is
/// dropped with no borrow held, so its captures may reach the source too.
/// Fails with a `BorrowMutError` if either runs inside the hook's borrow.
#[test]
fn the_background_hook_may_reach_its_source() {
    use flui_layer::SceneBackground;
    use flui_painting::styling::OpaqueColor;

    /// Runs its call when it is dropped.
    struct OnDrop(Option<Box<dyn FnOnce()>>);
    impl Drop for OnDrop {
        fn drop(&mut self) {
            if let Some(call) = self.0.take() {
                call();
            }
        }
    }

    let source = BackdropControl::source(false, None);
    let handle = source.handle();
    let read = Rc::new(Cell::new(None));
    let reader = Rc::clone(&read);
    let weak = Rc::downgrade(&source);
    let installs_reader = OnDrop(Some(Box::new(move || {
        let source = weak.upgrade().expect("the source is open");
        let again = Rc::downgrade(&source);
        source.on_background_change(move || {
            let source = again.upgrade().expect("the source is open");
            reader.set(Some(source.scene_background()));
            source
                .handle()
                .set_background(OpaqueColor::BLACK)
                .expect("open");
            source.on_background_change(|| {});
        });
    })));
    source.on_background_change(move || {
        let _held = &installs_reader;
    });
    // Dropping the first hook installs the reader through the source.
    source.on_background_change(|| {});

    handle.set_background(OpaqueColor::BLACK).expect("open");
    assert_eq!(
        read.get(),
        Some(SceneBackground::Opaque(OpaqueColor::BLACK)),
        "the hook read the source"
    );
}

#[test]
fn notices_arrive_once_in_order_and_are_not_replayed() {
    let source = LifecycleSource::new();
    let handle = source.handle();
    source.commit_notice(HostNotice::Sleep).expect("open");
    source.drain();

    let log = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&log);
    let token = handle
        .subscribe_notices(move |notice| {
            seen.borrow_mut().push(match notice {
                HostNotice::Wake => "wake",
                HostNotice::SessionLocked => "locked",
                _ => "other",
            });
        })
        .expect("open");
    assert!(log.borrow().is_empty(), "a late subscriber is not replayed");
    source
        .commit_notice(HostNotice::SessionLocked)
        .expect("open");
    source.commit_notice(HostNotice::Wake).expect("open");
    assert!(log.borrow().is_empty(), "committing calls nothing");
    source.drain();
    assert_eq!(*log.borrow(), ["locked", "wake"]);

    drop(token);
    source.commit_notice(HostNotice::Wake).expect("open");
    source.drain();
    assert_eq!(
        log.borrow().len(),
        2,
        "a dropped token cancels the callback"
    );

    source.begin_close();
    assert!(handle.subscribe_notices(|_| {}).is_err());
    assert!(source.commit_notice(HostNotice::Wake).is_err());
}

const ON: WindowCommand = WindowCommand::KeepScreenOn(true);
const OFF: WindowCommand = WindowCommand::KeepScreenOn(false);

/// The window is asked for its screen with the first hold and lets it go with
/// the last, whichever that is; one that closed is asked for nothing.
#[test]
fn the_screen_stays_on_until_the_last_hold_is_dropped() {
    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control));
    let handle = handle.expect("window");

    let film = handle.keep_screen_on().expect("accepted");
    let route = handle.keep_screen_on().expect("accepted");
    assert_eq!(*submitted.borrow(), [ON]);
    drop(film);
    assert_eq!(*submitted.borrow(), [ON], "the other hold still stands");
    drop(route);
    assert_eq!(*submitted.borrow(), [ON, OFF]);

    let late = handle.keep_screen_on().expect("accepted");
    source.expect("source").close();
    drop(late);
    assert_eq!(*submitted.borrow(), [ON, OFF, ON]);
    let refused = handle.keep_screen_on().map(drop);
    assert_eq!(refused, Err(SubmitError::Closed));
}

/// A window out of sight, by any of the ways there are, lets its screen go
/// while the hold stands, and takes it back as it is seen again; a hold taken
/// there waits.
#[test]
fn a_window_out_of_sight_lets_the_screen_go() {
    type Hidden = fn(WindowState) -> WindowState;
    let ways: [(&str, Hidden); 3] = [
        ("minimized", |state| state.with_mode(WindowMode::Minimized)),
        ("hidden", |state| state.with_visible(false)),
        ("covered", |state| state.with_occluded(true)),
    ];
    for (way, hidden) in ways {
        let control = StubControl::default();
        let submitted = Rc::clone(&control.submitted);
        let (source, handle) = mount(Some(control.clone()));
        let (source, handle) = (source.expect("source"), handle.expect("window"));
        let publish = |state| {
            source.publish(state);
            source.drain();
        };

        let hold = handle.keep_screen_on().expect("accepted");
        publish(control.state().with_title(Some("renamed".to_owned())));
        assert_eq!(*submitted.borrow(), [ON], "{way}: nothing hid the window");
        publish(hidden(control.state()));
        assert_eq!(*submitted.borrow(), [ON, OFF], "{way}");
        publish(control.state());
        assert_eq!(*submitted.borrow(), [ON, OFF, ON], "{way}: seen again");
        publish(hidden(control.state()));
        drop(hold);

        submitted.borrow_mut().clear();
        let waits = handle.keep_screen_on().expect("accepted");
        assert_eq!(*submitted.borrow(), [], "{way}: nobody sees the window");
        publish(control.state());
        assert_eq!(*submitted.borrow(), [ON], "{way}: the hold waited");
        drop(waits);
    }
}

/// Where the window keeps no screen on, the caller hears it at once, though
/// the window is out of sight and would be asked later.
#[test]
fn a_window_that_keeps_no_screen_on_refuses_the_hold() {
    let control = StubControl {
        capabilities: WindowCapabilities::NONE
            .publish()
            .expect("the process has publications left"),
        ..StubControl::default()
    };
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control.clone()));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    for state in [control.state(), control.state().with_visible(false)] {
        source.publish(state);
        source.drain();
        let refused = handle.keep_screen_on().map(drop).unwrap_err();
        assert!(refused.unsupported().is_some(), "{refused}");
    }
    assert_eq!(*submitted.borrow(), []);
}

const FULL: WindowCommand = WindowCommand::SetMode(WindowMode::Fullscreen);
const NORMAL: WindowCommand = WindowCommand::SetMode(WindowMode::Normal);
const MAXIMIZED: WindowCommand = WindowCommand::SetMode(WindowMode::Maximized);

/// A window whose mode the test sets, and what it was asked.
struct Moded {
    control: StubControl,
    source: WindowSource,
    handle: WindowHandle,
}

impl Moded {
    fn new(mode: WindowMode) -> Self {
        let control = StubControl::default();
        let source = WindowSource::new(control.clone());
        let window = Self {
            handle: source.handle(),
            control,
            source,
        };
        window.stands(mode);
        window
    }

    fn stands(&self, mode: WindowMode) {
        let state = self.control.state().with_mode(mode);
        *self.control.stands.borrow_mut() = Some(state);
    }

    /// The system reports `mode`.
    fn is(&self, mode: WindowMode) {
        self.stands(mode);
        self.source.publish(self.control.state());
        self.source.drain();
    }

    fn enter(&self) -> flui_view::FullscreenHold {
        self.handle.enter_fullscreen().expect("accepted")
    }

    /// What the window was asked since the last look.
    fn asked(&self) -> Vec<WindowCommand> {
        std::mem::take(&mut self.control.submitted.borrow_mut())
    }
}

/// The last hold dropped gives the window the mode it had before the first, also
/// before the system answered; one that was fullscreen already stays so.
#[test]
fn the_last_hold_gives_the_window_its_mode_back() {
    for (before, asked) in [
        (WindowMode::Normal, NORMAL),
        (WindowMode::Maximized, MAXIMIZED),
    ] {
        let window = Moded::new(before);
        let film = window.enter();
        assert_eq!(window.asked(), [FULL]);
        window.is(WindowMode::Fullscreen);
        let captions = window.enter();
        drop(film);
        assert_eq!(window.asked(), [], "the other hold still stands");
        drop(captions);
        assert_eq!(window.asked(), std::slice::from_ref(&asked));

        let window = Moded::new(before);
        drop(window.enter());
        assert_eq!(window.asked(), [FULL, asked], "not there yet");
    }

    let window = Moded::new(WindowMode::Fullscreen);
    drop(window.enter());
    assert_eq!(window.asked(), [], "it was fullscreen without a hold");
    let film = window.enter();
    window.is(WindowMode::Normal);
    assert!(film.has_left(), "the user took it out all the same");
    drop(film);
    assert_eq!(window.asked(), []);
    window.is(WindowMode::Fullscreen);

    let hold = window.enter();
    window.source.close();
    drop(hold);
    assert_eq!(window.asked(), []);
    let closed = window.handle.enter_fullscreen().map(drop);
    assert_eq!(closed, Err(SubmitError::Closed));
}

/// Only a window that was there can leave: not one on its way in, which another
/// change may publish, nor a minimized one. One that left takes no mode away,
/// and a new hold enters again.
#[test]
fn a_window_the_user_took_out_of_fullscreen_is_left_alone() {
    let window = Moded::new(WindowMode::Normal);
    let film = window.enter();
    window.is(WindowMode::Normal);
    assert!(!film.has_left(), "it is on its way");
    window.is(WindowMode::Fullscreen);
    window.is(WindowMode::Minimized);
    assert!(!film.has_left(), "it is minimized");
    window.is(WindowMode::Fullscreen);
    assert_eq!(window.asked(), [FULL]);

    window.is(WindowMode::Maximized);
    assert!(film.has_left());
    drop(film);
    assert_eq!(window.asked(), [], "the user's mode stands");

    let film = window.enter();
    window.is(WindowMode::Fullscreen);
    window.is(WindowMode::Normal);
    let again = window.enter();
    assert_eq!(window.asked(), [FULL, FULL]);
    assert!(!again.has_left(), "it is on its way");
    window.is(WindowMode::Fullscreen);
    assert!(film.has_left(), "it is fullscreen for the other hold");
    window.is(WindowMode::Normal);
    assert!(again.has_left());
    window.is(WindowMode::Fullscreen);
    assert!(!film.has_left() && !again.has_left(), "the user came back");
    window.is(WindowMode::Normal);
    drop((film, again));
    assert_eq!(
        window.asked(),
        [NORMAL],
        "a split screen hears that nobody asks"
    );
}

/// A page that takes the place of another keeps the window fullscreen, whichever
/// of them is first to take or to let go.
#[test]
fn a_page_after_another_keeps_the_window_fullscreen() {
    let window = Moded::new(WindowMode::Maximized);
    let first = window.enter();
    window.is(WindowMode::Fullscreen);
    drop(first);
    let second = window.enter();
    assert_eq!(window.asked(), [FULL, MAXIMIZED, FULL]);
    window.is(WindowMode::Fullscreen);
    drop(second);
    assert_eq!(window.asked(), [MAXIMIZED]);
    window.is(WindowMode::Maximized);
    drop(window.enter());
    assert_eq!(window.asked(), [FULL, MAXIMIZED]);
}

/// A minimized window is not brought up by the hold that goes: it is asked out
/// of fullscreen as it comes back, unless a new hold came before.
#[test]
fn a_minimized_window_leaves_fullscreen_as_it_comes_back() {
    let window = Moded::new(WindowMode::Normal);
    let film = window.enter();
    window.is(WindowMode::Fullscreen);
    window.is(WindowMode::Minimized);
    window.asked();
    drop(film);
    assert_eq!(window.asked(), []);
    window.is(WindowMode::Fullscreen);
    assert_eq!(window.asked(), [NORMAL]);
    window.is(WindowMode::Fullscreen);
    assert_eq!(window.asked(), [], "asked once");
    window.is(WindowMode::Normal);

    let film = window.enter();
    window.is(WindowMode::Fullscreen);
    window.is(WindowMode::Minimized);
    drop(film);
    let next = window.enter();
    window.is(WindowMode::Fullscreen);
    assert_eq!(window.asked(), [FULL]);
    drop(next);
    assert_eq!(window.asked(), [NORMAL]);
}

/// A window minimized on its way in was never fullscreen: the next hold asks it
/// in again, and its coming back as it was is no leave.
#[test]
fn a_window_minimized_on_its_way_in_is_asked_again() {
    let window = Moded::new(WindowMode::Normal);
    let film = window.enter();
    window.is(WindowMode::Minimized);
    drop(film);
    let next = window.enter();
    assert_eq!(window.asked(), [FULL, FULL]);
    window.is(WindowMode::Normal);
    assert!(!next.has_left(), "it is on its way");
    window.is(WindowMode::Fullscreen);
    drop(next);
    assert_eq!(window.asked(), [NORMAL]);
}

/// The mode stays the application's after the user or a split screen took the
/// window out and it came back.
#[test]
fn a_mode_the_application_set_stays_its_own_through_a_leave() {
    let set_full = |window: &Moded| {
        let set = window.handle.set_mode(WindowMode::Fullscreen);
        set.expect("accepted");
    };
    for back_again in [true, false] {
        let window = Moded::new(WindowMode::Normal);
        let film = window.enter();
        window.is(WindowMode::Fullscreen);
        window.is(WindowMode::Normal);
        set_full(&window);
        if back_again {
            window.is(WindowMode::Fullscreen);
        }
        window.asked();
        drop(film);
        assert_eq!(window.asked(), [], "set after the user left");

        let window = Moded::new(WindowMode::Normal);
        let film = window.enter();
        window.is(WindowMode::Fullscreen);
        set_full(&window);
        window.is(WindowMode::Normal);
        if back_again {
            window.is(WindowMode::Fullscreen);
        }
        window.asked();
        drop(film);
        assert_eq!(window.asked(), [], "set before the split screen");
    }

    let window = Moded::new(WindowMode::Maximized);
    let film = window.enter();
    for mode in [
        WindowMode::Fullscreen,
        WindowMode::Maximized,
        WindowMode::Fullscreen,
    ] {
        window.is(mode);
    }
    window.asked();
    drop(film);
    assert_eq!(window.asked(), [MAXIMIZED], "the mode it had");
}

/// A mode the application set as the window was on its way in, or there, ends
/// what the holds asked, and a hold taken after it has the window to itself.
#[test]
fn a_hold_after_a_mode_the_application_set_gives_the_window_back() {
    for arrived in [false, true] {
        let window = Moded::new(WindowMode::Normal);
        let film = window.enter();
        if arrived {
            window.is(WindowMode::Fullscreen);
        }
        window
            .handle
            .set_mode(WindowMode::Normal)
            .expect("accepted");
        assert!(film.has_left(), "arrived: {arrived}");
        assert_eq!(window.asked(), [FULL, NORMAL]);
        let next = window.enter();
        assert_eq!(window.asked(), [FULL], "arrived: {arrived}");
        window.is(WindowMode::Fullscreen);
        drop(film);
        assert_eq!(window.asked(), []);
        drop(next);
        assert_eq!(window.asked(), [NORMAL], "arrived: {arrived}");
    }
}

/// A fullscreen state after the application set another mode answers what was
/// asked before: it is no return, and a new hold asks all the same.
#[test]
fn a_late_answer_is_not_taken_for_the_users_return() {
    let window = Moded::new(WindowMode::Normal);
    let film = window.enter();
    let set = |mode| window.handle.set_mode(mode).expect("accepted");
    set(WindowMode::Normal);
    window.is(WindowMode::Fullscreen);
    assert!(film.has_left(), "granted late");
    window.asked();
    let next = window.enter();
    assert_eq!(window.asked(), [FULL], "though it still is fullscreen");
    window.is(WindowMode::Normal);
    assert!(!next.has_left(), "it is on its way");
    drop(next);

    set(WindowMode::Normal);
    set(WindowMode::Fullscreen);
    window.is(WindowMode::Fullscreen);
    assert!(!film.has_left(), "the application brought it back");
    window.asked();
    drop(film);
    assert_eq!(window.asked(), [], "and it is the application's");
}

/// A mode the application set is not set back; a window it minimized is no such
/// one.
#[test]
fn a_mode_the_application_set_is_not_set_back() {
    let window = Moded::new(WindowMode::Normal);
    let film = window.enter();
    window.is(WindowMode::Fullscreen);
    window
        .handle
        .set_mode(WindowMode::Fullscreen)
        .expect("accepted");
    window.asked();
    drop(film);
    assert_eq!(window.asked(), []);

    let window = Moded::new(WindowMode::Normal);
    let film = window.enter();
    window.is(WindowMode::Fullscreen);
    window
        .handle
        .set_mode(WindowMode::Minimized)
        .expect("accepted");
    window.is(WindowMode::Minimized);
    window.is(WindowMode::Fullscreen);
    window.asked();
    drop(film);
    assert_eq!(window.asked(), [NORMAL]);
}

/// The newest hold decides, one that is changed keeps its place, and the last
/// one gone lets the screen turn.
#[test]
fn the_newest_hold_decides_the_orientation() {
    use flui_platform::ScreenOrientation::{Current, Landscape, Portrait};
    let hold = |orientation| WindowCommand::HoldOrientation(orientation);

    let window = Moded::new(WindowMode::Normal);
    let take = |orientation| {
        window
            .handle
            .hold_orientation(orientation)
            .expect("accepted")
    };
    let app = take(Portrait);
    let film = take(Landscape);
    assert_eq!(
        window.asked(),
        [hold(Some(Portrait)), hold(Some(Landscape))]
    );
    app.set(Current).expect("accepted");
    assert_eq!(window.asked(), [], "the film is newer");
    drop(film);
    assert_eq!(
        window.asked(),
        [hold(Some(Portrait))],
        "as the page had it, not as the film left it"
    );
    app.set(Current).expect("accepted");
    assert_eq!(
        window.asked(),
        [],
        "asked again before the screen turned back"
    );
    drop(app);
    assert_eq!(window.asked(), [hold(None)]);
    let app = take(Current);
    drop(take(Current));
    assert_eq!(
        window.asked(),
        [hold(Some(Current))],
        "nothing turned the screen"
    );
    drop(app);
    window.asked();

    for (width, height, stood) in [(400.0, 800.0, Portrait), (800.0, 400.0, Landscape)] {
        let content = Size::new(width, height);
        let mut state = window.control.state();
        state.content_size = flui_platform::WindowExtent::try_new(content).expect("an extent");
        *window.control.stands.borrow_mut() = Some(state);
        let game = take(Current);
        let film = take(if stood == Portrait {
            Landscape
        } else {
            Portrait
        });
        let caption = take(Current);
        window.asked();
        drop(film);
        assert_eq!(window.asked(), [], "the caption is newer");
        drop(caption);
        assert_eq!(window.asked(), [hold(Some(stood))], "in either order");
        drop(game);
        window.asked();
    }

    let late = take(Landscape);
    window.source.close();
    window.asked();
    assert_eq!(late.set(Portrait), Err(SubmitError::Closed));
    drop(late);
    assert_eq!(window.asked(), []);
}

/// A covered hold asks for nothing and keeps the way up its page had, which it
/// asks for where another one turned the screen; it comes back as the newest.
#[test]
fn a_covered_hold_keeps_the_way_up_its_page_had() {
    use flui_platform::ScreenOrientation::{Current, Landscape, Portrait};
    let hold = |orientation| WindowCommand::HoldOrientation(orientation);
    let window = Moded::new(WindowMode::Normal);
    let content = |width, height| {
        let mut state = window.control.state();
        let content = Size::new(width, height);
        state.content_size = flui_platform::WindowExtent::try_new(content).expect("an extent");
        *window.control.stands.borrow_mut() = Some(state);
    };
    let take = |orientation| {
        let held = window.handle.hold_orientation(orientation);
        held.expect("accepted")
    };

    for covered_first in [true, false] {
        content(400.0, 800.0);
        let game = take(Current);
        if covered_first {
            game.cover();
            game.cover();
            assert_eq!(window.asked(), [hold(Some(Current)), hold(None)]);
        }
        let film = take(Landscape);
        game.cover();
        content(800.0, 400.0);
        window.asked();
        drop(film);
        assert_eq!(window.asked(), [hold(None)], "a covered page holds nothing");
        game.set(Current).expect("accepted");
        game.uncover().expect("accepted");
        assert_eq!(window.asked(), [hold(Some(Portrait))]);
        game.uncover().expect("accepted");
        assert_eq!(window.asked(), []);
        drop(game);
        window.asked();
    }

    content(400.0, 800.0);
    let game = take(Current);
    game.cover();
    content(800.0, 400.0);
    window.asked();
    game.uncover().expect("accepted");
    assert_eq!(window.asked(), [hold(Some(Current))], "the user turned it");
    let film = take(Portrait);
    window.asked();
    drop(film);
    assert_eq!(
        window.asked(),
        [hold(Some(Landscape))],
        "as it stands since"
    );
    drop(game);
    window.asked();

    content(400.0, 800.0);
    let page = take(Portrait);
    page.cover();
    let film = take(Landscape);
    content(800.0, 400.0);
    drop(film);
    window.asked();
    page.set(Current).expect("accepted");
    page.uncover().expect("accepted");
    assert_eq!(
        window.asked(),
        [hold(Some(Portrait))],
        "changed behind the film, before the screen turned back"
    );
    drop(page);
    window.asked();

    content(400.0, 800.0);
    let page = take(Current);
    page.cover();
    drop(take(Current));
    content(800.0, 400.0);
    window.asked();
    page.uncover().expect("accepted");
    assert_eq!(
        window.asked(),
        [hold(Some(Current))],
        "a page that holds the screen as it is turns nobody over"
    );
    drop(page);
    window.asked();

    let first = take(Portrait);
    let second = take(Landscape);
    first.cover();
    first.set(Current).expect("accepted");
    assert_eq!(window.asked().len(), 2, "covered, it stays so");
    first.uncover().expect("accepted");
    assert_eq!(window.asked(), [hold(Some(Portrait))], "it is the newest");
    drop(second);
    assert_eq!(window.asked(), []);

    window.source.close();
    assert_eq!(first.uncover(), Err(SubmitError::Closed));
}

/// What the window cannot do is refused to the caller and leaves what stands.
#[test]
fn an_orientation_the_window_cannot_hold_is_refused() {
    use flui_platform::ScreenOrientation::{Current, Landscape};
    let mut parts = WindowCapabilities::ALL.into_parts();
    parts.turns_screen = flui_platform::WindowCapability::NOT_ON_THIS_PLATFORM;
    parts.enters_fullscreen = flui_platform::WindowCapability::NOT_ON_THIS_PLATFORM;
    let control = StubControl {
        capabilities: parts
            .into_capabilities()
            .publish()
            .expect("the process has publications left"),
        ..StubControl::default()
    };
    let submitted = Rc::clone(&control.submitted);
    let source = WindowSource::new(control);
    let handle = source.handle();
    let held = handle.hold_orientation(Current).expect("accepted");
    assert!(handle.hold_orientation(Landscape).is_err());
    assert!(held.set(Landscape).is_err());
    assert!(handle.enter_fullscreen().is_err());
    assert_eq!(
        *submitted.borrow(),
        [WindowCommand::HoldOrientation(Some(Current))]
    );
}

/// A hold the window refuses to uncover stays covered: it decides nothing when a
/// newer one goes.
#[test]
fn a_refused_uncover_leaves_the_hold_covered() {
    use flui_platform::ScreenOrientation::{Landscape, Portrait};
    let hold = |orientation| WindowCommand::HoldOrientation(orientation);
    let window = Moded::new(WindowMode::Normal);
    let page = window.handle.hold_orientation(Landscape).expect("accepted");
    page.cover();
    assert_eq!(window.asked(), [hold(Some(Landscape)), hold(None)]);

    let able = window.control.state();
    let mut parts = WindowCapabilities::ALL.into_parts();
    parts.turns_screen = flui_platform::WindowCapability::NOT_ON_THIS_PLATFORM;
    let unable = parts.into_capabilities().publish().expect("room for one");
    *window.control.stands.borrow_mut() = Some(able.clone().with_capabilities(unable));
    assert!(page.uncover().is_err());
    *window.control.stands.borrow_mut() = Some(able);

    drop(window.handle.hold_orientation(Portrait).expect("accepted"));
    assert_eq!(window.asked(), [hold(Some(Portrait)), hold(None)]);
    page.uncover().expect("accepted");
    assert_eq!(window.asked(), [hold(Some(Landscape))]);
}

/// A page of 120 by 80 under an anchor.
fn page() -> PopupPage {
    PopupPage::new(
        flui_platform::WindowExtent::try_new(Size::new(120.0, 80.0)).expect("an extent"),
        Rect::from_ltrb(10.0, 10.0, 60.0, 30.0),
        PopupPlacement::new(PlacementSide::Below),
    )
}

fn placed(generation: PopupGeneration) -> PopupEvent {
    PopupEvent::Placed {
        generation,
        rect: Rect::from_ltrb(10.0, 30.0, 130.0, 110.0),
        side: PlacementSide::Below,
    }
}

/// What a popup of `handle` hears, and the popup.
fn listened(handle: &WindowHandle) -> (WindowPopup, Rc<RefCell<Vec<PopupEvent>>>) {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&heard);
    let popup = handle
        .open_popup(move |event| log.borrow_mut().push(event))
        .expect("the window shows popups");
    (popup, heard)
}

/// The id and generation of every popup shown, and the id of every one closed.
fn popup_commands(
    submitted: &RefCell<Vec<WindowCommand>>,
) -> Vec<(flui_foundation::PopupId, Option<PopupGeneration>)> {
    submitted
        .borrow()
        .iter()
        .map(|command| match command {
            WindowCommand::Popup(PopupCommand::Show(show)) => (show.id, Some(show.generation)),
            WindowCommand::Popup(PopupCommand::Close(id)) => (*id, None),
            other => panic!("no command of a popup: {other:?}"),
        })
        .collect()
}

/// Red-check: send the generation `show` carries, or drop the close.
/// ```diff
/// src/window_handle/popup.rs
/// -        let mut show = PopupShow::new(entry.id, page).generation(generation);
/// +        let mut show = PopupShow::new(entry.id, page);
/// ```
/// ```diff
/// src/window_handle/popup.rs
/// -                shared.close_popup(self.entry.id);
/// ```
#[test]
fn a_popup_is_shown_under_its_own_id_until_it_is_dropped() {
    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (_source, handle) = mount(Some(control));
    let handle = handle.expect("window");
    let (first, _) = listened(&handle);
    let (second, _) = listened(&handle);
    let (never, _) = listened(&handle);
    assert_ne!(first.id(), second.id());
    assert_eq!(popup_commands(&submitted), [], "opened, and not shown yet");

    first.show(page()).expect("shown");
    second.show(page()).expect("shown");
    first.show(page()).expect("moved");
    let (one, two) = (first.id(), second.id());
    drop(never);
    drop(first);
    let newest = PopupGeneration::FIRST;
    assert_eq!(
        popup_commands(&submitted),
        [
            (one, Some(newest)),
            (two, Some(newest)),
            (one, Some(newest.next())),
            (one, None),
        ],
        "a popup never shown is not closed"
    );
}

/// Red-check: hear a placement of any generation, of any popup, or with no area.
/// ```diff
/// src/window_handle/popup.rs
/// -            } if generation != last || !has_area(rect) => {}
/// +            } if generation != generation || !has_area(rect) => {}
/// ```
/// ```diff
/// src/window_handle/popup.rs
/// -            } if generation != last || !has_area(rect) => {}
/// +            } if generation != last => {}
/// ```
#[test]
fn a_placed_answer_of_an_older_generation_is_dropped() {
    let (source, handle) = mount(Some(StubControl::default()));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let (popup, heard) = listened(&handle);
    let (other, unheard) = listened(&handle);
    let first = PopupGeneration::FIRST;
    source.popup(popup.id(), placed(first));
    assert_eq!(*heard.borrow(), [], "nothing was asked");
    popup.show(page()).expect("shown");
    other.show(page()).expect("shown");
    popup.show(page()).expect("moved");
    source.popup(popup.id(), placed(first));
    assert_eq!(*heard.borrow(), [], "the first request's");
    source.popup(popup.id(), placed(first.next()));
    assert_eq!(*heard.borrow(), [placed(first.next())]);
    assert_eq!(*unheard.borrow(), []);
    for (width, height) in [
        (0.0, 80.0),
        (120.0, -1.0),
        (f64::NAN, 80.0),
        (120.0, f64::INFINITY),
    ] {
        let nowhere = PopupEvent::Placed {
            generation: first.next(),
            rect: Rect::from_ltwh(10.0, 30.0, width, height),
            side: PlacementSide::Below,
        };
        source.popup(popup.id(), nowhere);
        assert_eq!(heard.borrow().len(), 1, "{width} by {height}");
    }
    let id = popup.id();
    drop(popup);
    source.popup(id, placed(first.next()));
    assert_eq!(heard.borrow().len(), 1, "nobody holds it any more");
}

/// The close follows a request the window may not have carried out yet, which
/// would open the popup again.
///
/// Red-check: leave the stage as it was on a dismissal, or send no close.
/// ```diff
/// src/window_handle/popup.rs
/// -        let before = entry.stage.replace(Stage::Dismissed);
/// +        let before = entry.stage.get();
/// ```
/// ```diff
/// src/window_handle/popup.rs
///  // popup again.
/// -            first.contain(|| self.close_popup(entry.id));
/// ```
#[test]
fn a_dismissed_popup_is_told_once_and_stays_closed() {
    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let (popup, heard) = listened(&handle);
    popup.show(page()).expect("shown");
    let gone = PopupEvent::Dismissed(PopupDismissal::PressOutside);
    source.popup(popup.id(), gone);
    source.popup(popup.id(), gone);
    assert_eq!(*heard.borrow(), [gone]);
    assert_eq!(popup.show(page()), Err(ShowPopupError::Dismissed));
    let id = popup.id();
    drop(popup);
    assert_eq!(
        popup_commands(&submitted),
        [(id, Some(PopupGeneration::FIRST)), (id, None)]
    );
}

/// Red-check: leave the generation of the refused request as the last one.
/// ```diff
/// src/window_handle/popup.rs
/// -                    entry.stage.set(before);
/// ```
#[test]
fn a_refused_request_leaves_the_popup_as_it_was_asked_for_last() {
    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let nowhere = || page().at(flui_foundation::geometry::Point::new(f64::NAN, 0.0));
    let refused = |answer| matches!(answer, Err(ShowPopupError::Submit(_)));

    let (never, _) = listened(&handle);
    assert!(refused(never.show(nowhere())));
    drop(never);
    assert_eq!(popup_commands(&submitted), [], "it was never asked for");

    let (popup, heard) = listened(&handle);
    popup.show(page()).expect("shown");
    assert!(refused(popup.show(nowhere())));
    source.popup(popup.id(), placed(PopupGeneration::FIRST));
    assert_eq!(*heard.borrow(), [placed(PopupGeneration::FIRST)]);
}

/// Red-check: note the request after the window took it.
/// ```diff
/// src/window_handle/popup.rs
/// -        entry.stage.set(Stage::Asked(generation));
///  let asked_before = entry.asked.replace(Some(show.page.size));
///  self.control
///  .submit(WindowCommand::Popup(PopupCommand::Show(Box::new(show))))
/// +            .inspect(|_| entry.stage.set(Stage::Asked(generation)))
/// ```
#[test]
fn a_window_may_answer_inside_the_request() {
    let control = StubControl::default();
    let answers = Rc::clone(&control.answers);
    let (source, handle) = mount(Some(control));
    let source = Rc::new(source.expect("source"));
    let window = Rc::downgrade(&source);
    *answers.borrow_mut() = Some(Box::new(move |command| {
        if let WindowCommand::Popup(PopupCommand::Show(show)) = command {
            let window = window.upgrade().expect("the window is open");
            window.popup(show.id, placed(show.generation));
        }
    }));
    let (popup, heard) = listened(&handle.expect("window"));
    popup.show(page()).expect("shown");
    popup.show(page()).expect("moved");
    let first = PopupGeneration::FIRST;
    assert_eq!(*heard.borrow(), [placed(first), placed(first.next())]);
}

/// An owner that what hears of its popup holds, and which holds the popup, is
/// let go of as the window closes or goes.
///
/// Red-check: keep `heard` past the close.
/// ```diff
/// src/window_handle/popup.rs
/// -            let heard = entry.heard.take();
/// +            let heard = entry.heard.borrow().clone();
///  first.contain(|| drop(heard));
/// -            first.contain(|| drop(entry));
/// +            std::mem::forget(entry);
/// ```
#[test]
fn a_closed_window_lets_go_of_what_hears_of_its_popups() {
    for drops_the_source in [false, true] {
        let (source, handle) = mount(Some(StubControl::default()));
        let (source, handle) = (source.expect("source"), handle.expect("window"));
        let owner = Rc::new(RefCell::new(None::<WindowPopup>));
        let holds = Rc::clone(&owner);
        let popup = handle
            .open_popup(move |_| drop(holds.take()))
            .expect("the window shows popups");
        popup.show(page()).expect("shown");
        *owner.borrow_mut() = Some(popup);
        if drops_the_source {
            drop(source);
        } else {
            source.close();
        }
        assert_eq!(Rc::strong_count(&owner), 1, "{drops_the_source}");
    }
}

/// An owner lets go of its popup as it hears of it, as a route that pops does.
#[test]
fn a_popup_may_be_dropped_by_what_hears_of_it() {
    let (source, handle) = mount(Some(StubControl::default()));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let held = Rc::new(RefCell::new(None::<WindowPopup>));
    let owner = Rc::clone(&held);
    let popup = handle
        .open_popup(move |_| drop(owner.take()))
        .expect("the window shows popups");
    popup.show(page()).expect("shown");
    let id = popup.id();
    *held.borrow_mut() = Some(popup);
    source.popup(id, PopupEvent::Dismissed(PopupDismissal::System));
    assert!(held.borrow().is_none());
}

#[test]
fn a_window_without_popups_or_closed_opens_none() {
    let mut without = WindowCapabilities::ALL.into_parts();
    without.popups = flui_platform::WindowCapability::NOT_ON_THIS_PLATFORM;
    let (_source, handle) = mount(Some(StubControl {
        capabilities: without.into_capabilities().publish().expect("published"),
        ..StubControl::default()
    }));
    let refused = handle.expect("window").open_popup(|_| {}).map(drop);
    assert!(refused.is_err_and(|error| error.unsupported().is_some()));

    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control));
    let handle = handle.expect("window");
    let (popup, _) = listened(&handle);
    popup.show(page()).expect("shown");
    source.expect("source").close();
    assert_eq!(
        popup.show(page()),
        Err(ShowPopupError::Submit(SubmitError::Closed))
    );
    assert_eq!(
        handle.open_popup(|_| {}).map(drop),
        Err(SubmitError::Closed)
    );
    drop(popup);
    assert_eq!(
        submitted.borrow().len(),
        1,
        "a closed window is asked nothing"
    );
}

/// The page of [`page`] laid out at (10, 30) of what lays it out.
fn laid_out() -> PopupPage {
    page().at(Point::new(10.0, 30.0))
}

/// The window of `control` on a display, with a work area around it.
fn on_a_screen(control: &StubControl, display: DisplayId, at: Point<f64>) -> WindowState {
    let mut state = control.state();
    let position = WindowPosition::try_new(display, at).expect("a finite point");
    state.outer = state.outer.at(Some(position));
    state.popup_area = screen(Rect::from_ltrb(-100.0, -100.0, 900.0, 700.0));
    state
}

fn screen(area: Rect) -> PopupArea {
    PopupArea::Screen(WorkAreas::try_new([area]).expect("an area"))
}

/// The page and the generation of every request to show a popup.
fn shows(submitted: &RefCell<Vec<WindowCommand>>) -> Vec<(PopupPage, PopupGeneration)> {
    let submitted = submitted.borrow();
    let shows = submitted.iter().filter_map(|command| match command {
        WindowCommand::Popup(PopupCommand::Show(show)) => {
            Some((show.page.clone(), show.generation))
        }
        _ => None,
    });
    shows.collect()
}

/// A laid-out page is asked for at the window point the tree puts it at, its anchor along with it,
/// and again only as the page or that point changes; a window off the screen is asked once it is
/// back.
///
/// Red-check: compare neither the page nor its corner, translate no anchor, or ask a hidden window.
/// ```diff
/// src/window_handle/popup.rs
/// -        if entry.followed.borrow().as_ref() == Some(&page) {
/// +        if entry.followed.borrow().is_some() {
/// ```
/// ```diff
/// src/window_handle/popup.rs
/// -        page.anchor = page.anchor.translate(moved + (Point::ZERO - parent));
/// ```
/// ```diff
/// src/window_handle/popup.rs
/// -        if !on_screen(&state) {
/// +        if false {
/// ```
#[test]
fn a_laid_out_popup_is_asked_for_as_it_changes() {
    let control = StubControl::default();
    let (submitted, stands) = (Rc::clone(&control.submitted), Rc::clone(&control.stands));
    let display = DisplayRegistry::new()
        .mint(&DisplayKey::Injected(1))
        .expect("a display");
    let seen = on_a_screen(&control, display, Point::new(5.0, 5.0));
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    stands.replace(Some(seen.clone().with_visible(false)));
    let (popup, _) = listened(&handle);
    let id = popup.id();
    let at = |x: f64, y: f64| {
        source.show_laid_out(|asked| (asked == id).then_some(Point::new(x, y)));
        let asked = shows(&submitted);
        submitted.borrow_mut().clear();
        asked
    };

    assert_eq!(at(50.0, 60.0), [], "nothing is laid out");
    popup.follow_layout(laid_out());
    assert_eq!(at(50.0, 60.0), [], "the window is hidden");
    stands.replace(Some(seen));
    let moved = PopupPage::new(
        page().size,
        Rect::from_ltrb(50.0, 40.0, 100.0, 60.0),
        PopupPlacement::new(PlacementSide::Below),
    );
    let first = PopupGeneration::FIRST;
    assert_eq!(at(50.0, 60.0), [(moved.at(Point::new(50.0, 60.0)), first)]);
    popup.follow_layout(laid_out());
    assert_eq!(at(50.0, 60.0), [], "laid out the same, at the same place");
    assert_eq!(
        at(10.0, 30.0),
        [(laid_out(), first.next())],
        "the page moved"
    );
    let grown = laid_out().direction(TextDirection::Rtl);
    popup.follow_layout(grown.clone());
    assert_eq!(at(10.0, 30.0), [(grown, first.next().next())]);
    source.show_laid_out(|_| None);
    assert_eq!(shows(&submitted), [], "the tree holds no page of it");
}

/// A popup of a popup names it, and its anchor counts from that one's page. It waits for a page its
/// parent does not have yet, and goes before its parent, whose owner hears last.
///
/// Red-check: leave the parent's corner out, ask for the child first, or close the parent first.
/// ```diff
/// src/window_handle/popup.rs
/// -        page.anchor = page.anchor.translate(moved + (Point::ZERO - parent));
/// +        page.anchor = page.anchor.translate(moved);
/// ```
/// ```diff
/// src/window_handle/popup.rs
/// -                    .filter(|parent| matches!(parent.stage.get(), Stage::Asked(_)))
/// ```
#[test]
fn a_popup_of_a_popup_stands_by_its_page() {
    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let heard = Rc::new(RefCell::new(Vec::new()));
    let open = |name: &'static str| {
        let heard = Rc::clone(&heard);
        let popup = handle.open_popup(move |_| heard.borrow_mut().push(name));
        popup.expect("the window shows popups")
    };
    let menu = open("menu");
    let submenu = open("submenu").child_of(menu.id());
    let (one, two) = (menu.id(), submenu.id());
    let corners = |popup| {
        let menu = popup == one;
        Some(if menu {
            Point::new(10.0, 30.0)
        } else {
            Point::new(130.0, 50.0)
        })
    };
    submenu.follow_layout(page().at(Point::new(130.0, 50.0)));
    source.show_laid_out(corners);
    assert_eq!(popup_commands(&submitted), [], "its menu has no page");

    menu.follow_layout(laid_out());
    source.show_laid_out(corners);
    let first = Some(PopupGeneration::FIRST);
    assert_eq!(popup_commands(&submitted), [(one, first), (two, first)]);
    let shown = submitted.borrow().last().cloned();
    let Some(WindowCommand::Popup(PopupCommand::Show(shown))) = shown else {
        panic!("the submenu was shown last");
    };
    assert_eq!(shown.parent, Some(one));
    assert_eq!(shown.page.anchor, Rect::from_ltrb(0.0, -20.0, 50.0, 0.0));

    submitted.borrow_mut().clear();
    source.dismiss_popup(one, PopupDismissal::PressOutside);
    assert_eq!(popup_commands(&submitted), [(two, None), (one, None)]);
    assert_eq!(*heard.borrow(), ["submenu", "menu"]);

    let (menu, submenu) = (open("menu"), open("submenu"));
    let submenu = submenu.child_of(menu.id());
    let (one, two) = (menu.id(), submenu.id());
    menu.show(page()).expect("shown");
    submenu.show(page()).expect("shown");
    submitted.borrow_mut().clear();
    drop(menu);
    drop(submenu);
    assert_eq!(popup_commands(&submitted), [(two, None), (one, None)]);

    // One the window places says no place of its own, and counts from its menu too.
    let (menu, submenu) = (open("menu"), open("submenu"));
    let submenu = submenu.child_of(menu.id());
    menu.follow_layout(laid_out());
    submenu.follow_layout(page());
    let one = menu.id();
    source.show_laid_out(|popup| {
        let (x, y) = if popup == one {
            (10.0, 30.0)
        } else {
            (130.0, 50.0)
        };
        Some(Point::new(x, y))
    });
    let shown = submitted.borrow().last().cloned();
    let Some(WindowCommand::Popup(PopupCommand::Show(shown))) = shown else {
        panic!("the submenu was shown last");
    };
    assert_eq!(shown.page.anchor, Rect::from_ltrb(0.0, -20.0, 50.0, 0.0));
}

/// A popup stands on one opened before it, so none stands on itself, whatever
/// is between.
#[test]
fn a_popup_stands_on_an_older_one() {
    let (source, handle) = mount(Some(StubControl::default()));
    let (_source, handle) = (source.expect("source"), handle.expect("window"));
    let open = || handle.open_popup(|_| {}).expect("the window shows popups");
    let refused = |popup: WindowPopup, parent| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| popup.child_of(parent))).is_err()
    };
    let (older, newer) = (open(), open());
    let itself = older.id();
    assert!(refused(older, newer.id()));
    let older = open();
    assert_ne!(older.id(), itself);
    let own = older.id();
    assert!(refused(older, own));
}

/// The press a popup was opened by is named for as long as that popup stands. One shown again after
/// its page had no area is a new one to the window system, which refuses a press it answered.
///
/// Red-check: name the press for each request, or for the first alone.
/// ```diff
/// src/window_handle/popup.rs
/// -                entry.opened_by.set(None);
/// ```
#[test]
fn a_popup_shown_again_names_no_press() {
    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let display = DisplayRegistry::new()
        .mint(&DisplayKey::Injected(1))
        .expect("a display");
    let seen = on_a_screen(&control, display, Point::new(5.0, 5.0));
    control.stands.replace(Some(seen));
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let press = IdMint::<PressId>::new().next().expect("a fresh mint");
    let popup = handle.open_popup(|_| {}).expect("a popup").opened_by(press);
    let named = |page: PopupPage, x: f64| {
        popup.follow_layout(page);
        source.show_laid_out(|_| Some(Point::new(x, 30.0)));
        let asked = std::mem::take(&mut *submitted.borrow_mut());
        let shows = asked.into_iter().filter_map(|command| match command {
            WindowCommand::Popup(PopupCommand::Show(show)) => Some(show.opened_by),
            _ => None,
        });
        shows.collect::<Vec<_>>()
    };
    let mut empty = laid_out();
    empty.size = flui_platform::WindowExtent::try_new(Size::ZERO).expect("an extent");

    assert_eq!(named(laid_out(), 10.0), [Some(press)]);
    assert_eq!(named(laid_out(), 20.0), [Some(press)], "the page moved");
    assert_eq!(named(empty, 20.0), []);
    assert_eq!(named(laid_out(), 20.0), [None], "another popup");
}

/// A page the window refuses to show leaves no popup that is open and shown nowhere.
///
/// Red-check: log the refusal alone.
/// ```diff
/// src/window_handle/popup.rs
/// -                first.contain(|| self.dismiss_popup(entry, PopupDismissal::System));
/// ```
#[test]
fn a_laid_out_popup_the_window_refuses_is_dismissed() {
    let (source, handle) = mount(Some(StubControl::default()));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let (popup, heard) = listened(&handle);
    let mut nowhere = laid_out();
    nowhere.anchor = Rect::from_ltrb(f64::NAN, 0.0, 1.0, 1.0);
    popup.follow_layout(nowhere);
    source.show_laid_out(|_| Some(Point::ZERO));
    source.show_laid_out(|_| Some(Point::ZERO));
    assert_eq!(
        *heard.borrow(),
        [PopupEvent::Dismissed(PopupDismissal::System)]
    );
}

/// A window that moved, was resized or left the screen takes its popups away, as does a monitor
/// that goes from under one; a position measured on another display is no move.
///
/// Red-check: drop any one comparison of the window with what it was, or compare positions across
/// displays.
/// ```diff
/// src/window_handle/popup.rs
/// -        self.size == state.content_size
/// +        true
/// ```
/// ```diff
/// src/window_handle/popup.rs
/// -            && on_screen(state) == self.on_screen
/// ```
/// ```diff
/// src/window_handle/popup.rs
/// -            && !self.moved_to(state)
/// ```
/// ```diff
/// src/window_handle/popup.rs
/// -            && self.has_its_monitor_in(&state.popup_area)
/// ```
#[test]
fn a_window_that_changed_under_its_popup_takes_it_away() {
    let displays = DisplayRegistry::new();
    let display = |key| {
        displays
            .mint(&DisplayKey::Injected(key))
            .expect("a display")
    };
    let (one, two) = (display(1), display(2));
    let at = Point::new(5.0, 5.0);
    type Change = fn(&mut WindowState);
    let rows: [(&str, DisplayId, Point<f64>, Change, bool); 9] = [
        ("a title", one, at, |state| state.title = None, true),
        ("a move", one, Point::new(6.0, 5.0), |_| {}, false),
        (
            "a remeasured position",
            two,
            Point::new(6.0, 5.0),
            |_| {},
            true,
        ),
        (
            "a move to another display",
            two,
            at,
            |state| state.popup_area = screen(Rect::from_ltrb(-99.0, -100.0, 901.0, 700.0)),
            false,
        ),
        (
            "a resize",
            one,
            at,
            |state| state.content_size = page().size,
            false,
        ),
        ("hidden", one, at, |state| state.visible = false, false),
        (
            "minimized",
            one,
            at,
            |state| state.mode = WindowMode::Minimized,
            false,
        ),
        (
            "its monitor gone",
            one,
            at,
            |state| state.popup_area = screen(Rect::from_ltrb(900.0, 0.0, 1900.0, 700.0)),
            false,
        ),
        (
            "no room for popups",
            one,
            at,
            |state| state.popup_area = PopupArea::Inside,
            false,
        ),
    ];
    for (change, display, at_now, alter, stays) in rows {
        let control = StubControl::default();
        let (submitted, stands) = (Rc::clone(&control.submitted), Rc::clone(&control.stands));
        let before = on_a_screen(&control, one, at);
        let mut after = on_a_screen(&control, display, at_now);
        alter(&mut after);
        let (source, handle) = mount(Some(control));
        let (source, handle) = (source.expect("source"), handle.expect("window"));
        stands.replace(Some(before));
        let (popup, heard) = listened(&handle);
        popup.show(laid_out()).expect("shown");
        source.publish(after.clone());
        assert_eq!(*heard.borrow(), [], "{change}: not inside the publication");
        source.drain();
        source.publish(after);
        source.drain();
        let gone = PopupEvent::Dismissed(PopupDismissal::WindowChanged);
        let told = if stays { vec![] } else { vec![gone] };
        assert_eq!(*heard.borrow(), told, "{change}");
        let closes = popup_commands(&submitted)
            .iter()
            .filter(|(_, show)| show.is_none())
            .count();
        assert_eq!(closes, usize::from(!stays), "{change}: the window is told");
    }
}

/// A popup displaced by a state the window published is told nothing once the window closed, before
/// the turn that would tell it or by what hears of another.
///
/// Red-check: take the displaced popups away whether the window closed or not.
/// ```diff
/// src/window_handle/popup.rs
/// -                if !self.closed.get() {
/// +                if true {
/// ```
#[test]
fn a_closed_window_tells_no_popup_it_displaced() {
    let displays = DisplayRegistry::new();
    let display = displays.mint(&DisplayKey::Injected(1)).expect("a display");
    for by_a_listener in [false, true] {
        let control = StubControl::default();
        let (submitted, stands) = (Rc::clone(&control.submitted), Rc::clone(&control.stands));
        let before = on_a_screen(&control, display, Point::new(5.0, 5.0));
        let after = on_a_screen(&control, display, Point::new(6.0, 5.0));
        let (source, handle) = mount(Some(control));
        let (source, handle) = (Rc::new(source.expect("source")), handle.expect("window"));
        stands.replace(Some(before));
        let window = Rc::downgrade(&source);
        let closer = handle.open_popup(move |_| window.upgrade().expect("held").close());
        let closer = closer.expect("the window shows popups");
        if by_a_listener {
            closer.show(laid_out()).expect("shown");
        }
        let (popup, heard) = listened(&handle);
        popup.show(laid_out()).expect("shown");
        source.publish(after);
        if by_a_listener {
            source.drain();
        } else {
            source.close();
        }
        assert_eq!(*heard.borrow(), [], "{by_a_listener}");
        let closed = (popup.id(), None);
        assert!(
            !popup_commands(&submitted).contains(&closed),
            "{by_a_listener}"
        );
    }
}

/// A popup shown again inside a request, or inside the close of its emptied page, stands by the
/// window as it was then: that window keeps it, and one that changes after takes it away.
///
/// Red-check: note how the window stood after any request it took, or forget it after any close.
/// ```diff
/// src/window_handle/popup.rs
/// -        if entry.stage.get() == Stage::Asked(generation) {
/// +        if true {
///  entry.window.replace(Some(standing));
/// ```
/// ```diff
/// src/window_handle/popup.rs
/// -        if entry.stage.get() == Stage::Emptied(last) {
/// +        if true {
/// ```
#[test]
fn a_popup_shown_again_inside_a_request_stands_by_the_newer_window() {
    let displays = DisplayRegistry::new();
    let display = displays.mint(&DisplayKey::Injected(1)).expect("a display");
    for emptied in [false, true] {
        let control = StubControl::default();
        let (stands, answers) = (Rc::clone(&control.stands), Rc::clone(&control.answers));
        let [before, moved, later] =
            [5.0, 6.0, 7.0].map(|x| on_a_screen(&control, display, Point::new(x, 5.0)));
        let (source, handle) = mount(Some(control));
        let (source, handle) = (source.expect("source"), handle.expect("window"));
        stands.replace(Some(before));
        let (popup, heard) = listened(&handle);
        let popup = Rc::new(popup);
        if emptied {
            popup.follow_layout(laid_out());
            source.show_laid_out(|_| Some(Point::ZERO));
        }
        let (again, now) = (Rc::clone(&popup), RefCell::new(Some(moved.clone())));
        answers.replace(Some(Box::new(move |_| {
            let now = now.take();
            if now.is_some() {
                stands.replace(now);
                again.show(laid_out()).expect("shown again");
            }
        })));
        if emptied {
            let mut empty = laid_out();
            empty.size = flui_platform::WindowExtent::try_new(Size::ZERO).expect("an extent");
            popup.follow_layout(empty);
            source.show_laid_out(|_| Some(Point::ZERO));
        } else {
            popup.show(laid_out()).expect("shown");
        }
        source.publish(moved);
        source.drain();
        assert_eq!(*heard.borrow(), [], "{emptied}: it was shown there");
        source.publish(later);
        source.drain();
        let gone = PopupEvent::Dismissed(PopupDismissal::WindowChanged);
        assert_eq!(*heard.borrow(), [gone], "{emptied}: moved under it");
        answers.replace(None);
    }
}

/// Red-check: ask for every popup of the frame, though the window closed at one.
/// ```diff
/// src/window_handle/popup.rs
/// -            if self.shared.closed.get() {
/// +            if false {
///  break;
/// ```
#[test]
fn a_window_closed_as_a_popup_is_refused_is_asked_for_no_other() {
    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control));
    let (source, handle) = (Rc::new(source.expect("source")), handle.expect("window"));
    let window = Rc::downgrade(&source);
    let refused = handle.open_popup(move |_| window.upgrade().expect("held").close());
    let refused = refused.expect("the window shows popups");
    let (other, _) = listened(&handle);
    let mut nowhere = laid_out();
    nowhere.anchor = Rect::from_ltrb(f64::NAN, 0.0, 1.0, 1.0);
    refused.follow_layout(nowhere);
    other.follow_layout(laid_out());
    source.show_laid_out(|_| Some(Point::ZERO));
    assert_eq!(popup_commands(&submitted), []);
}

/// A position learnt late or measured on another display, and a dock that takes room, are no move,
/// one after another as each alone; a move after them is one.
///
/// Red-check: compare each state with the one the popup was asked for in, or call a late position a
/// move.
/// ```diff
/// src/window_handle/popup.rs
/// -                window.went_on_to(state);
/// ```
/// ```diff
/// src/window_handle/popup.rs
/// -            _ => before != now && self.area != state.popup_area,
/// +            _ => before != now,
/// ```
#[test]
fn a_window_measured_again_and_again_keeps_its_popup() {
    let displays = DisplayRegistry::new();
    let display = |key| {
        displays
            .mint(&DisplayKey::Injected(key))
            .expect("a display")
    };
    let (one, two) = (display(1), display(2));
    let control = StubControl::default();
    let stands = Rc::clone(&control.stands);
    let on = |display, x| on_a_screen(&control, display, Point::new(x, 5.0));
    let docked = |mut state: WindowState| {
        state.popup_area = screen(Rect::from_ltrb(-100.0, -100.0, 900.0, 650.0));
        state
    };
    let mut unplaced = on(one, 5.0);
    unplaced.outer = unplaced.outer.at(None);
    let states = [
        ("placed late", on(one, 5.0)),
        ("measured on the other display", on(two, 6.0)),
        ("a dock", docked(on(two, 6.0))),
        ("measured on the first again", docked(on(one, 5.0))),
    ];
    let moved = docked(on(one, 6.0));
    let (source, handle) = mount(Some(control.clone()));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    stands.replace(Some(unplaced));
    let (popup, heard) = listened(&handle);
    popup.show(laid_out()).expect("shown");
    for (change, state) in states {
        source.publish(state);
        source.drain();
        assert_eq!(*heard.borrow(), [], "{change}");
    }
    source.publish(moved);
    source.drain();
    let gone = PopupEvent::Dismissed(PopupDismissal::WindowChanged);
    assert_eq!(*heard.borrow(), [gone], "a move");
}

/// A popup whose page has no area, and that the window failed to close, is closed as it is
/// dropped.
///
/// Red-check: note the popup as closed before the window took the request.
/// ```diff
/// src/window_handle/popup.rs
/// -                entry.stage.set(Stage::Asked(last));
/// ```
#[test]
fn an_emptied_popup_the_window_failed_to_close_is_closed_later() {
    let control = StubControl::default();
    let (submitted, answers) = (Rc::clone(&control.submitted), Rc::clone(&control.answers));
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let (popup, _) = listened(&handle);
    popup.follow_layout(laid_out());
    source.show_laid_out(|_| Some(Point::ZERO));
    answers.replace(Some(Box::new(|_| panic!("no luck"))));
    let mut empty = laid_out();
    empty.size = flui_platform::WindowExtent::try_new(Size::ZERO).expect("an extent");
    popup.follow_layout(empty);
    let frame = std::panic::AssertUnwindSafe(|| source.show_laid_out(|_| Some(Point::ZERO)));
    assert!(std::panic::catch_unwind(frame).is_err());
    answers.replace(None);
    submitted.borrow_mut().clear();
    let id = popup.id();
    drop(popup);
    assert_eq!(popup_commands(&submitted), [(id, None)]);
}

/// Red-check: leave a dropped popup's stage as it was.
/// ```diff
/// src/window_handle/popup.rs
/// -        let before = self.entry.stage.replace(Stage::Dismissed);
/// +        let before = self.entry.stage.get();
/// ```
#[test]
fn a_popup_dropped_by_what_hears_of_another_stays_closed() {
    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let other = Rc::new(RefCell::new(None::<WindowPopup>));
    let held = Rc::clone(&other);
    let refused = handle
        .open_popup(move |_| drop(held.take()))
        .expect("the window shows popups");
    let (second, heard) = listened(&handle);
    let id = second.id();
    second.follow_layout(laid_out());
    other.replace(Some(second));
    let mut nowhere = laid_out();
    nowhere.anchor = Rect::from_ltrb(f64::NAN, 0.0, 1.0, 1.0);
    refused.follow_layout(nowhere);
    source.show_laid_out(|_| Some(Point::ZERO));
    assert_eq!(popup_commands(&submitted), [], "neither is shown");

    // Dropped as another popup hears that the window changed.
    let last = Rc::new(RefCell::new(None::<WindowPopup>));
    let held = Rc::clone(&last);
    let first = handle
        .open_popup(move |_| drop(held.take()))
        .expect("the window shows popups");
    first.show(page()).expect("shown");
    let (third, _) = listened(&handle);
    third.show(page()).expect("shown");
    last.replace(Some(third));
    assert_ne!(first.id(), id);
    source.publish(source_state(&handle).with_visible(false));
    source.drain();
    let commands = popup_commands(&submitted);
    let closes = commands.iter().filter(|(_, show)| show.is_none()).count();
    assert_eq!(closes, 2, "each closed once: {commands:?}");
    assert_eq!(*heard.borrow(), []);
}

fn source_state(handle: &WindowHandle) -> WindowState {
    handle.state().expect("the window is open")
}

/// A window that fails inside a request keeps the rest of the frame's popups, and the one it
/// failed on is asked for again; one that fails inside a close still tells what showed the popup.
///
/// Red-check: note the page as asked for before the window took it, or close before the listener
/// is taken.
/// ```diff
/// src/window_handle/popup.rs
/// +        entry.followed.replace(Some(page.clone()));
///  match self.show_popup(entry, page.clone(), state) {
/// ```
#[test]
fn a_failed_request_is_made_again_and_costs_no_other_popup() {
    let control = StubControl::default();
    let (submitted, answers) = (Rc::clone(&control.submitted), Rc::clone(&control.answers));
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let ((first, heard), (second, _)) = (listened(&handle), listened(&handle));
    for popup in [&first, &second] {
        popup.follow_layout(laid_out());
    }
    let failing = first.id();
    let fails = move |command: &WindowCommand| match command {
        WindowCommand::Popup(PopupCommand::Show(show)) => assert_ne!(show.id, failing, "no luck"),
        WindowCommand::Popup(PopupCommand::Close(_)) => panic!("no luck"),
        _ => {}
    };
    answers.replace(Some(Box::new(fails)));
    let frame = || {
        let run = std::panic::AssertUnwindSafe(|| source.show_laid_out(|_| Some(Point::ZERO)));
        std::panic::catch_unwind(run).is_ok()
    };
    assert!(!frame(), "the failure is raised");
    let asked = |id| {
        let commands = popup_commands(&submitted);
        commands.iter().filter(|(shown, _)| *shown == id).count()
    };
    assert_eq!((asked(first.id()), asked(second.id())), (1, 1));
    answers.replace(None);
    assert!(frame());
    assert_eq!((asked(first.id()), asked(second.id())), (2, 1));

    answers.replace(Some(Box::new(fails)));
    let gone = PopupEvent::Dismissed(PopupDismissal::PressOutside);
    let report = std::panic::AssertUnwindSafe(|| source.popup(first.id(), gone));
    assert!(std::panic::catch_unwind(report).is_err());
    assert_eq!(*heard.borrow(), [gone]);
    answers.replace(None);
}

/// A picture of one menu whose one command says `label`.
fn menus(label: &str) -> MenuBarPicture {
    let entry = MenuCommand::new(label, label.to_owned()).into();
    let bar = MenuBarMenus::try_new(None, None, [(BarPlace::File, "File".into(), vec![entry])]);
    let bar = bar.expect("a well formed menu");
    MenuTable::new().draw_bar(&bar).expect("ids left")
}

/// The window is given a picture once for as long as it stays the same, that of
/// the claim made last, the one before when that goes, and at last none.
#[test]
fn the_menu_bar_shows_the_claim_made_last() {
    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("window"), handle.expect("window"));
    let sent = || {
        let sent = submitted.take().into_iter().map(|command| match command {
            WindowCommand::MenuBar(picture) => picture.map(|picture| *picture),
            other => panic!("only menus are asked for, not {other:?}"),
        });
        sent.collect::<Vec<_>>()
    };
    let heard: Rc<RefCell<Vec<&str>>> = Rc::default();
    let claim = |name: &'static str, offers: bool| {
        let heard = Rc::clone(&heard);
        let claim = handle.claim_menu_bar(move |_| heard.borrow_mut().push(name), move |_| offers);
        claim.expect("the window has a bar")
    };
    let (first, second) = (menus("first"), menus("second"));

    let page = claim("page", true);
    assert_eq!(sent(), [], "nothing to show yet");
    page.show(first.clone()).expect("accepted");
    page.show(first.clone()).expect("accepted");
    assert_eq!(sent(), [Some(first.clone())]);

    let id = first.menus[0].menu.entries()[0].id;
    let next = claim("next page", false);
    next.show(second.clone()).expect("accepted");
    page.show(menus("behind")).expect("accepted");
    assert_eq!(sent(), [Some(second)], "one that is behind waits");
    source.menu_bar(MenuBarEvent::Opened);
    assert!(!source.is_menu_entry_enabled(id));
    page.show(first.clone()).expect("accepted");
    drop(next);
    assert_eq!(sent(), [Some(first)]);
    source.menu_bar(MenuBarEvent::Opened);
    assert!(source.is_menu_entry_enabled(id));
    assert_eq!(*heard.borrow(), ["next page", "page"]);

    drop(page);
    assert_eq!(sent(), [None]);
    source.menu_bar(MenuBarEvent::Opened);
    assert!(!source.is_menu_entry_enabled(id));
    assert_eq!(heard.borrow().len(), 2);
}

/// A window without such a bar refuses the claim, and one that closed lets go
/// of what heard of it and is asked for nothing more.
#[test]
fn the_menu_bar_ends_with_its_window() {
    let control = StubControl {
        capabilities: WindowCapabilities::NONE
            .publish()
            .expect("the process has publications left"),
        ..StubControl::default()
    };
    let (_source, handle) = mount(Some(control));
    let refused = handle.expect("window").claim_menu_bar(|_| {}, |_| true);
    assert!(matches!(refused, Err(SubmitError::Admission(_))));

    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("window"), handle.expect("window"));
    let held = Rc::new(());
    let kept = Rc::downgrade(&held);
    let heard = move |_| {
        let _ = &held;
    };
    let bar = handle.claim_menu_bar(heard, |_| true);
    let bar = bar.expect("the window has a bar");
    bar.show(menus("Save")).expect("accepted");
    submitted.take();
    source.close();
    let id = menus("Save").menus[0].menu.entries()[0].id;
    assert!(!source.is_menu_entry_enabled(id));
    assert_eq!(bar.show(menus("Open")), Err(SubmitError::Closed));
    drop(bar);
    assert_eq!(kept.strong_count(), 0);
    assert_eq!(*submitted.borrow(), []);
}

/// A source that makes nothing: the window's stub control never calls it.
fn map() -> NativeViewSource {
    NativeViewSource::new(|_| Err(NativeViewError::Panicked))
}

/// The commands of native views asked since the last call, each as its name and its view's id.
fn view_commands(submitted: &RefCell<Vec<WindowCommand>>) -> Vec<(&'static str, NativeViewId)> {
    let taken = submitted.take();
    let named = taken.into_iter().map(|command| match command {
        WindowCommand::NativeView(NativeViewCommand::Mount(mount)) => ("mount", mount.view),
        WindowCommand::NativeView(NativeViewCommand::Focus(id, _)) => ("focus", id),
        WindowCommand::NativeView(NativeViewCommand::Unmount(id)) => ("unmount", id),
        other => panic!("no command of a native view: {other:?}"),
    });
    named.collect()
}

/// A window is asked for a view once, with the first area its node has, and hears of its end only
/// where it was asked for it.
#[test]
fn a_native_view_is_asked_for_with_its_first_area_and_taken_down_with_its_handle() {
    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let stands = SubtreeAnchor::new();
    let open = || handle.open_native_view(map(), stands.clone(), |_| {});
    let view = open().expect("the window shows native views");
    let node = RenderId::new(7);
    let size = Size::new(120.0, 80.0);

    source.mount_laid_out(|_| Some(size));
    stands.publish(node);
    for no_area in [
        None,
        Some(Size::new(120.0, 0.0)),
        Some(Size::new(f64::INFINITY, 80.0)),
    ] {
        source.mount_laid_out(|_| no_area);
    }
    view.focus(FocusSide::Start).expect("nothing to ask yet");
    assert_eq!(view_commands(&submitted), []);
    assert!(source.awaits_native_views());

    source.mount_laid_out(|asked| (asked == node).then_some(size));
    source.mount_laid_out(|_| Some(size));
    view.focus(FocusSide::Start).expect("asked");
    assert!(!source.awaits_native_views());
    let id = view.id();
    drop(view);
    assert_eq!(
        view_commands(&submitted),
        [("mount", id), ("focus", id), ("unmount", id)]
    );

    drop(open().expect("another"));
    assert_eq!(
        view_commands(&submitted),
        [],
        "one never made is not taken down"
    );
}

/// The owner of a view hears of it until it is gone, and of no other; what it hears may drop it.
///
/// Red-check: keep what hears of a view that is gone.
/// ```diff
/// src/window_handle/native_view.rs
/// -        self.stage.set(Stage::Gone);
/// -        let heard = self.heard.take();
/// +        let heard = self.heard.borrow().clone();
/// ```
#[test]
fn a_native_view_is_heard_of_until_it_is_gone() {
    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let stands = SubtreeAnchor::new();
    stands.publish(RenderId::new(7));
    let heard = Rc::new(RefCell::new(Vec::new()));
    let open = || {
        let heard = Rc::clone(&heard);
        handle
            .open_native_view(map(), stands.clone(), move |event| {
                heard.borrow_mut().push(event);
            })
            .expect("the window shows native views")
    };
    let (view, other) = (open(), open());
    source.native_view(view.id(), NativeViewEvent::Ready);
    assert_eq!(heard.take(), [], "nobody asked for it yet");
    source.mount_laid_out(|_| Some(Size::new(120.0, 80.0)));
    drop(other);
    let gone = NativeViewEvent::Gone(NativeViewError::Panicked);
    for event in [
        NativeViewEvent::Ready,
        gone.clone(),
        NativeViewEvent::Placed,
        gone.clone(),
    ] {
        source.native_view(view.id(), event);
    }
    assert_eq!(heard.take(), [NativeViewEvent::Ready, gone]);
    assert_eq!(Rc::strong_count(&heard), 1, "nothing hears any more");
    submitted.take();
    drop(view);
    assert_eq!(view_commands(&submitted), [], "it went by itself");

    let held = Rc::new(RefCell::new(None));
    let owner = Rc::clone(&held);
    let view = handle
        .open_native_view(map(), stands.clone(), move |_| drop(owner.take()))
        .expect("the window shows native views");
    source.mount_laid_out(|_| Some(Size::new(120.0, 80.0)));
    let id = view.id();
    *held.borrow_mut() = Some(view);
    source.native_view(id, NativeViewEvent::Ready);
    assert!(held.borrow().is_none());
}

#[test]
fn a_window_without_native_views_or_closed_opens_none() {
    let mut without = WindowCapabilities::ALL.into_parts();
    without.native_views = flui_platform::WindowCapability::NOT_ON_THIS_PLATFORM;
    let (_source, handle) = mount(Some(StubControl {
        capabilities: without.into_capabilities().publish().expect("published"),
        ..StubControl::default()
    }));
    let open = |handle: &WindowHandle, token: &Rc<()>| {
        let token = Rc::clone(token);
        handle.open_native_view(map(), SubtreeAnchor::new(), move |_| {
            let _ = Rc::strong_count(&token);
        })
    };
    let token = Rc::new(());
    let refused = open(&handle.expect("window"), &token);
    assert!(refused.is_err_and(|error| error.unsupported().is_some()));

    let control = StubControl::default();
    let submitted = Rc::clone(&control.submitted);
    let (source, handle) = mount(Some(control));
    let (source, handle) = (source.expect("source"), handle.expect("window"));
    let view = open(&handle, &token).expect("the window shows native views");
    source.close();
    assert_eq!(Rc::strong_count(&token), 1, "a closed window lets go of it");
    assert_eq!(view.focus(FocusSide::End), Err(SubmitError::Closed));
    assert!(matches!(open(&handle, &token), Err(SubmitError::Closed)));
    drop(view);
    assert_eq!(
        view_commands(&submitted),
        [],
        "a closed window is asked nothing"
    );
}
