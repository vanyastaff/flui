//! What every host does with the native views of a window (ADR-0577 §5), on a host that writes
//! down what it is told.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::geometry::{Matrix4, Point, Rect, Size};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{IdMint, NativeViewId};
use flui_platform::native_view::{
    FocusSide, MountedNativeView, NativeContainer, NativeViewCommand, NativeViewError,
    NativeViewEvent, NativeViewEvents, NativeViewHost, NativeViewLayer, NativeViewMessage,
    NativeViewMount, NativeViewPlacement, NativeViewPlaces, NativeViewSource, NativeViewTransforms,
    NativeViews, NativeViewsOfFrame, NotPlaced,
};
use flui_platform::{AdmissionError, WindowCommand};

const PAGE: Size<f64> = Size::new(100.0, 50.0);

/// What happened, in order: the host's calls, the window's reports, the code of the views.
type Log = Rc<RefCell<Vec<String>>>;

struct Host {
    log: Log,
    is_on_screen: Cell<bool>,
    opened: Cell<u32>,
    refuses: Cell<bool>,
    wakes: Arc<AtomicUsize>,
    /// The container the system's keyboard is in.
    keyboard_in: Rc<Cell<Option<u32>>>,
    hears: Cell<fn(&NativeViewEvent)>,
    views: Weak<NativeViews<u32>>,
}

impl Host {
    fn note(&self, line: impl Into<String>) {
        self.log.borrow_mut().push(line.into());
    }

    /// The system tells of its focus as it moves, inside the host's own call too.
    fn keyboard_moved(&self) {
        let keyboard_in = self.keyboard_in.get();
        let views = self.views.upgrade().expect("the window is there");
        views.keyboard_moved(self, |held| Some(*held) == keyboard_in);
    }
}

impl NativeViewHost for Host {
    type Container = u32;

    fn open_container(
        &self,
        _view: NativeViewId,
        _size: Size<f64>,
    ) -> Result<u32, NativeViewError> {
        if self.refuses.get() {
            return Err(NativeViewError::Platform("no window".into()));
        }
        self.opened.set(self.opened.get() + 1);
        self.note(format!("open {}", self.opened.get()));
        Ok(self.opened.get())
    }

    fn native(&self, container: &u32) -> NativeContainer {
        NativeContainer::new(*container)
    }

    fn place(&self, container: &u32, place: Option<&NativeViewPlacement>) {
        match place {
            Some(place) => self.note(format!("place {container} at {}", place.visible.left())),
            None => self.note(format!("hide {container}")),
        }
    }

    fn close_container(&self, container: u32) {
        self.note(format!("close {container}"));
    }

    fn take_keyboard(&self, container: &u32) -> bool {
        let was_there = self.keyboard_in.get() == Some(*container);
        if was_there {
            self.keyboard_in.set(None);
            self.note(format!("keyboard back from {container}"));
            self.keyboard_moved();
        }
        was_there
    }

    fn look_for_keyboard(&self) {
        self.keyboard_moved();
    }

    fn show_to_readers(&self, container: &u32, does: bool) {
        self.note(format!("{container} is read: {does}"));
    }

    fn scale(&self) -> f64 {
        2.0
    }

    fn is_on_screen(&self) -> bool {
        self.is_on_screen.get()
    }

    fn report(&self, _view: NativeViewId, event: NativeViewEvent) {
        self.note(format!("{event:?}"));
        self.hears.get()(&event);
    }

    fn waker(&self) -> Arc<dyn Fn() + Send + Sync> {
        let wakes = Arc::clone(&self.wakes);
        Arc::new(move || {
            wakes.fetch_add(1, Ordering::Relaxed);
        })
    }
}

/// A window of the fake host.
struct Window {
    host: Host,
    ids: IdMint<NativeViewId>,
    places: Arc<NativeViewPlaces>,
    views: Rc<NativeViews<u32>>,
}

impl Window {
    fn new() -> Self {
        let layer = NativeViewLayer::new(NativeViewTransforms::Affine);
        let places = Arc::new(NativeViewPlaces::new(layer));
        let views = Rc::new(NativeViews::new(Arc::clone(&places)));
        Self {
            host: Host {
                log: Log::default(),
                is_on_screen: Cell::new(true),
                opened: Cell::new(0),
                refuses: Cell::new(false),
                wakes: Arc::default(),
                keyboard_in: Rc::default(),
                hears: Cell::new(|_| {}),
                views: Rc::downgrade(&views),
            },
            ids: IdMint::new(),
            views,
            places,
        }
    }

    fn fresh(&self) -> NativeViewId {
        self.ids.next().expect("few are made")
    }

    /// A source whose views write down what they hear and hand out their events.
    fn source(&self) -> (NativeViewSource, Rc<RefCell<Option<NativeViewEvents>>>) {
        let events = Rc::new(RefCell::new(None::<NativeViewEvents>));
        let (log, given) = (Rc::clone(&self.host.log), Rc::clone(&events));
        let source = NativeViewSource::new(move |mounting| {
            let container = mounting.container.get::<u32>().copied();
            log.borrow_mut().push(format!("mount in {container:?}"));
            given.replace(Some(mounting.events));
            Ok(Box::new(Page(Rc::clone(&log))))
        });
        (source, events)
    }

    fn mount(&self, view: NativeViewId, source: &NativeViewSource) {
        let mount = NativeViewMount::new(view, source.clone(), PAGE);
        self.ask(NativeViewCommand::Mount(mount));
    }

    /// The host saw the system's focus move.
    fn moved(&self) {
        self.host.keyboard_moved();
    }

    fn ask(&self, command: NativeViewCommand) {
        self.views.ask(&self.host, command);
    }

    /// The owner's next turn, and whether the application's code failed in it.
    fn turn(&self) -> bool {
        let mut failure = FirstPanic::new();
        self.views.follow(&self.host, &mut failure);
        failure.is_held()
    }

    fn close(&self) {
        let mut failure = FirstPanic::new();
        self.views.close(&self.host, &mut failure);
        assert!(!failure.is_held());
    }

    /// A frame that leaves holes as `placed` says is drawn, and `presented` or not.
    fn frame(&self, placed: &[NativeViewPlacement], presented: bool) {
        self.places.announce(NativeViewsOfFrame::placed(placed));
        self.views.frame_settled(&self.host, presented);
    }

    fn told(&self) -> Vec<String> {
        self.host.log.take()
    }

    fn wakes(&self) -> usize {
        self.host.wakes.swap(0, Ordering::Relaxed)
    }
}

struct Page(Log);

impl MountedNativeView for Page {
    fn resized(&mut self, size: Size<f64>, scale: f64) {
        let line = format!("resized {}x{} @{scale}", size.width, size.height);
        self.0.borrow_mut().push(line);
    }

    fn moved(&mut self, origin: Point<f64>) {
        let line = format!("moved to {},{}", origin.x, origin.y);
        self.0.borrow_mut().push(line);
    }

    fn focus(&mut self, from: FocusSide) {
        self.0.borrow_mut().push(format!("focus from {from:?}"));
    }

    fn unfocus(&mut self) {
        self.0.borrow_mut().push("unfocus".to_owned());
    }

    fn message(&mut self, message: &NativeViewMessage) -> Option<isize> {
        self.0
            .borrow_mut()
            .push(format!("message {}", message.number));
        Some(message.lparam)
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.0.borrow_mut().push("gone".into());
    }
}

fn at(view: NativeViewId, x: f64, size: Size<f64>) -> NativeViewPlacement {
    let visible = Rect::from_xywh(x, 0.0, size.width, size.height);
    NativeViewPlacement::new(view, size, Matrix4::translation(x, 0.0, 0.0), visible)
}

#[test]
fn a_view_is_made_at_the_owners_turn_and_lives_until_no_frame_shows_it() {
    let window = Window::new();
    let (page, events) = window.source();
    let id = window.fresh();
    assert_eq!(window.places.layer(), None, "no view, no alpha");

    window.mount(id, &page);
    assert_eq!(window.wakes(), 1, "the command asks for a turn");
    assert_eq!(window.told(), [""; 0], "and runs nothing");
    window.mount(id, &page);
    assert!(!window.turn());
    assert_eq!(window.told(), ["open 1", "mount in Some(1)"], "made once");
    assert!(window.places.layer().is_some());

    window.wakes();
    events.borrow().as_ref().expect("mounted").ready();
    assert_eq!(window.wakes(), 1);
    window.turn();
    assert_eq!(window.told(), ["Ready"]);

    let larger = Size::new(120.0, 50.0);
    window.frame(&[at(id, 10.0, larger)], true);
    assert_eq!(window.told(), ["place 1 at 10"], "with the frame itself");
    window.turn();
    assert_eq!(
        window.told(),
        ["resized 120x50 @2", "moved to 5,0", "Placed"]
    );

    window.wakes();
    window.frame(&[at(id, 10.0, larger)], true);
    assert_eq!(
        window.wakes(),
        0,
        "a frame that moves nothing costs no turn"
    );
    window.frame(&[at(id, 20.0, larger)], true);
    window.turn();
    assert_eq!(
        window.told(),
        ["place 1 at 20", "moved to 10,0"],
        "in logical pixels, and no news to the window"
    );
    window.wakes();
    window.views.window_moved(&window.host);
    assert_eq!(window.wakes(), 1);
    window.turn();
    assert_eq!(window.told(), ["moved to 10,0"], "elsewhere on the screen");

    window.ask(NativeViewCommand::Unmount(id));
    window.turn();
    assert_eq!(window.told(), [""; 0], "the frame on the screen shows it");
    window.frame(&[], true);
    window.turn();
    assert_eq!(window.told(), ["hide 1", "hide 1", "gone", "close 1"]);
    assert_eq!(window.places.layer(), None);
}

#[test]
fn a_view_unmounted_before_its_turn_is_not_made() {
    let window = Window::new();
    let (page, _) = window.source();
    let id = window.fresh();
    window.mount(id, &page);
    window.ask(NativeViewCommand::Unmount(id));
    window.turn();
    assert_eq!(window.told(), [""; 0]);
}

#[test]
fn a_frame_that_was_not_presented_moves_nothing_and_frees_what_waited_for_it() {
    let window = Window::new();
    let (page, _) = window.source();
    let id = window.fresh();
    window.mount(id, &page);
    window.turn();
    window
        .places
        .announce(NativeViewsOfFrame::placed(&[at(id, 10.0, PAGE)]));
    window.ask(NativeViewCommand::Unmount(id));
    window.turn();
    assert_eq!(
        window.told(),
        ["open 1", "mount in Some(1)"],
        "the frame may yet show it"
    );

    window.wakes();
    window.views.frame_settled(&window.host, false);
    assert_eq!(window.wakes(), 1);
    window.turn();
    assert_eq!(window.told(), ["gone", "close 1"]);
}

/// A closed video plays on while nothing is presented: the view goes, its container waits.
#[test]
fn a_window_off_the_screen_keeps_no_view_for_its_last_frame() {
    let window = Window::new();
    let (page, _) = window.source();
    let id = window.fresh();
    window.mount(id, &page);
    window.turn();
    window.frame(&[at(id, 0.0, PAGE)], true);
    window.turn();
    window.told();
    window.host.is_on_screen.set(false);
    window.ask(NativeViewCommand::Unmount(id));
    window.turn();
    assert_eq!(window.told(), ["gone"]);
    window.turn();
    assert_eq!(window.told(), [""; 0]);
    window.frame(&[], true);
    window.turn();
    assert_eq!(window.told(), ["hide 1", "hide 1", "close 1"]);
}

#[test]
fn the_window_hears_once_why_a_frame_shows_a_view_no_more() {
    let window = Window::new();
    let (page, _) = window.source();
    let id = window.fresh();
    window.mount(id, &page);
    window.turn();
    window.frame(&[], true);
    window.turn();
    window.told();
    assert_eq!(window.told(), [""; 0], "it was in no frame yet");

    window.frame(&[at(id, 0.0, PAGE)], true);
    window.turn();
    window.frame(&[], true);
    window.turn();
    window.turn();
    let hidden = format!("{:?}", NativeViewEvent::NotPlaced(NotPlaced::NotInTheFrame));
    assert_eq!(
        window.told(),
        [
            "place 1 at 0",
            "moved to 0,0",
            "Placed",
            "hide 1",
            "hide 1",
            &hidden
        ]
    );

    window
        .places
        .announce(NativeViewsOfFrame::ON_AN_OPAQUE_SURFACE);
    window.views.frame_settled(&window.host, true);
    window.turn();
    let opaque = format!("{:?}", NativeViewEvent::NotPlaced(NotPlaced::OpaqueSurface));
    assert_eq!(window.told(), ["hide 1", &opaque]);
}

/// A host that presents a frame in one step with its views asks which frames need it.
#[test]
fn a_frame_moves_the_views_where_it_shows_them_elsewhere() {
    let window = Window::new();
    let id = window.fresh();
    let is_moving = |placed: &[NativeViewPlacement], presented| {
        window.places.announce(NativeViewsOfFrame::placed(placed));
        let is_moving = window.places.is_moving();
        window.views.frame_settled(&window.host, presented);
        (is_moving, window.places.is_moving())
    };
    assert_eq!(is_moving(&[], true), (false, false));
    assert_eq!(is_moving(&[at(id, 0.0, PAGE)], false), (true, false));
    assert_eq!(
        is_moving(&[at(id, 0.0, PAGE)], true),
        (true, false),
        "it was not seen"
    );
    assert_eq!(is_moving(&[at(id, 0.0, PAGE)], true), (false, false));
    assert_eq!(is_moving(&[at(id, 4.0, PAGE)], true), (true, false));
    assert_eq!(is_moving(&[], true), (true, false));
}

#[test]
fn the_keyboard_goes_to_the_view_and_comes_back() {
    let window = Window::new();
    let (page, events) = window.source();
    let id = window.fresh();
    window.mount(id, &page);
    window.ask(NativeViewCommand::Focus(id, FocusSide::End));
    window.turn();
    window.told();
    window.ask(NativeViewCommand::Focus(id, FocusSide::End));
    let heard = events.borrow().clone().expect("mounted");
    heard.focused();
    heard.leaves(FocusSide::Start);
    window.turn();
    assert_eq!(
        window.told(),
        ["focus from End", "Focused", "Leaves(Start)"]
    );

    window.frame(&[at(id, 0.0, PAGE)], true);
    window.turn();
    window.told();
    window.ask(NativeViewCommand::Unmount(id));
    window.ask(NativeViewCommand::Focus(id, FocusSide::Start));
    heard.focused();
    window.turn();
    assert_eq!(window.told(), [""; 0], "an unmounted view has no keyboard");
}

/// A source need not say that the user went into its view: the host sees where the keyboard is, and
/// the window hears once for each time it comes and goes.
#[test]
fn the_host_tells_of_a_view_the_keyboard_came_to() {
    let window = Window::new();
    let (page, _events) = window.source();
    let id = window.fresh();
    window.mount(id, &page);
    window.turn();
    window.told();
    let moved = |to: Option<u32>| {
        window.host.keyboard_in.set(to);
        window.moved();
        window.turn();
        window.told()
    };
    assert_eq!(moved(Some(1)), ["Focused"]);
    assert_eq!(moved(Some(1)), [""; 0]);
    assert_eq!(moved(None), ["Unfocused"]);
    assert_eq!(moved(None), [""; 0]);
    assert_eq!(moved(Some(1)), ["Focused"]);
    let (second, _events) = window.source();
    window.mount(window.fresh(), &second);
    window.turn();
    window.told();
    assert_eq!(
        moved(Some(2)),
        ["Unfocused", "Focused"],
        "from one to another"
    );
    assert_eq!(moved(Some(1)), ["Unfocused", "Focused"], "and back");

    // The user goes into the second as the page's focus, which knows nothing of it yet, is on its
    // way to the first: the page's is the newer word, and the second is told nothing.
    window.host.keyboard_in.set(Some(2));
    window.moved();
    window.ask(NativeViewCommand::Focus(id, FocusSide::Start));
    window.turn();
    assert_eq!(window.told(), ["focus from Start"]);
    window.host.keyboard_in.set(Some(1));
    window.moved();
    window.turn();
    window.told();

    window.host.keyboard_in.set(None);
    window.moved();
    window.ask(NativeViewCommand::Focus(id, FocusSide::Start));
    window.turn();
    let brought_back = ["focus from Start"];
    assert_eq!(window.told(), brought_back, "its going is old news then");
}

/// A frame without the view that has the keyboard hides it and calls nothing of its source. The
/// keyboard comes back at the owner's turn, and `NotPlaced` tells the window.
#[test]
fn a_view_out_of_the_frame_gives_the_keyboard_back_at_the_next_turn() {
    let window = Window::new();
    let (page, _events) = window.source();
    let id = window.fresh();
    window.mount(id, &page);
    window.turn();
    window.host.keyboard_in.set(Some(1));
    window.moved();
    window.turn();
    assert!(window.told().contains(&"Focused".into()));
    window.turn();
    assert_eq!(window.told(), [""; 0], "it waits for its first frame");

    window.frame(&[at(id, 0.0, PAGE)], true);
    window.turn();
    window.told();
    window.frame(&[], true);
    assert_eq!(window.told(), ["hide 1"]);
    assert_eq!(window.host.keyboard_in.get(), Some(1));
    window.turn();
    let back = ["keyboard back from 1", "hide 1", "NotPlaced(NotInTheFrame)"];
    assert_eq!(window.told(), back);
    window.turn();
    assert_eq!(window.told(), [""; 0]);

    // A source may take it by no way a host sees.
    window.frame(&[at(id, 0.0, PAGE)], true);
    window.turn();
    window.host.keyboard_in.set(Some(1));
    window.told();
    window.frame(&[], true);
    window.turn();
    assert_eq!(window.told()[1..], back);

    // The user took it from the view before that turn.
    window.frame(&[at(id, 0.0, PAGE)], true);
    window.turn();
    window.host.keyboard_in.set(Some(1));
    window.told();
    window.frame(&[], true);
    window.host.keyboard_in.set(None);
    window.turn();
    assert_eq!(
        window.told(),
        ["hide 1", "hide 1", "NotPlaced(NotInTheFrame)"]
    );
}

#[test]
fn a_view_is_shown_to_readers_or_not() {
    let window = Window::new();
    let (page, _events) = window.source();
    let id = window.fresh();
    window.mount(id, &page);
    window.ask(NativeViewCommand::ShowToReaders(id, false));
    window.ask(NativeViewCommand::ShowToReaders(window.fresh(), false));
    window.turn();
    window.ask(NativeViewCommand::ShowToReaders(id, true));
    window.turn();
    let mut told = window.told();
    told.retain(|line| line.contains("read"));
    assert_eq!(told, ["1 is read: false", "1 is read: true"]);
}

/// The window knows of a view once its source has made it, and the source may take the keyboard
/// before that.
#[test]
fn a_view_that_takes_the_keyboard_as_it_is_made_is_told_of() {
    let window = Window::new();
    let keyboard_in = Rc::clone(&window.host.keyboard_in);
    let page = NativeViewSource::new(move |mounting| {
        keyboard_in.set(mounting.container.get::<u32>().copied());
        Ok(Box::new(Page(Log::default())))
    });
    window.mount(window.fresh(), &page);
    window.turn();
    assert!(window.places.layer().is_some());
    assert_eq!(window.told(), ["open 1", "Focused"]);
}

#[test]
fn the_window_takes_the_keyboard_back_from_a_view() {
    let window = Window::new();
    let (page, given) = window.source();
    let id = window.fresh();
    window.mount(id, &page);
    window.turn();
    window.told();
    let events = given.borrow().clone().expect("mounted");
    let comes = || {
        window.host.keyboard_in.set(Some(1));
        window.moved();
    };

    comes();
    window.ask(NativeViewCommand::Unfocus(id));
    window.turn();
    assert_eq!(
        window.told(),
        ["keyboard back from 1", "unfocus"],
        "its coming is old news once it was taken back"
    );
    comes();
    window.turn();
    assert_eq!(window.told(), ["Focused"], "it may come again");

    events.leaves(FocusSide::End);
    window.turn();
    assert_eq!(window.told(), ["keyboard back from 1", "Leaves(End)"]);

    window.host.keyboard_in.set(Some(1));
    window.ask(NativeViewCommand::Unmount(id));
    window.turn();
    assert_eq!(
        window.told(),
        ["keyboard back from 1", "gone", "close 1"],
        "before the view would take it along"
    );

    let second = window.fresh();
    window.mount(second, &page);
    window.turn();
    window.told();
    window.host.keyboard_in.set(Some(2));
    let events = given.borrow().clone().expect("mounted");
    events.failed(NativeViewError::Panicked);
    window.turn();
    assert_eq!(window.told()[..2], ["keyboard back from 2", "gone"]);
}

#[test]
fn a_view_that_is_not_made_or_goes_down_is_reported_once() {
    let window = Window::new();
    let (page, events) = window.source();
    let id = window.fresh();
    window.host.refuses.set(true);
    window.mount(id, &page);
    assert!(!window.turn());
    let refused = NativeViewEvent::Gone(NativeViewError::Platform("no window".into()));
    assert_eq!(window.told(), [format!("{refused:?}")]);

    window.host.refuses.set(false);
    let panics = NativeViewSource::new(|_| panic!("the source"));
    window.mount(window.fresh(), &panics);
    assert!(window.turn(), "the panic reaches the application");
    let panicked = format!("{:?}", NativeViewEvent::Gone(NativeViewError::Panicked));
    assert_eq!(window.told(), ["open 1", "close 1", &panicked]);

    window.mount(id, &page);
    window.turn();
    window.told();
    let heard = events.borrow().clone().expect("mounted");
    heard.failed(NativeViewError::Platform("the page crashed".into()));
    heard.failed(NativeViewError::Platform("again".into()));
    window.turn();
    let crashed = NativeViewEvent::Gone(NativeViewError::Platform("the page crashed".into()));
    assert_eq!(window.told(), ["gone", &format!("{crashed:?}"), "close 2"]);
}

/// Every one of them panics, in its call and as it goes.
struct Broken;

impl MountedNativeView for Broken {
    fn focus(&mut self, _from: FocusSide) {
        panic!("in the call");
    }
}

impl Drop for Broken {
    fn drop(&mut self) {
        panic!("as it goes");
    }
}

/// Has nothing to say to a message.
struct Silent;

impl MountedNativeView for Silent {}

#[test]
fn a_message_of_the_systems_reaches_a_view_until_it_is_unmounted() {
    let window = Window::new();
    let (page, _events) = window.source();
    let (id, silent) = (window.fresh(), window.fresh());
    window.mount(id, &page);
    window.mount(silent, &NativeViewSource::new(|_| Ok(Box::new(Silent))));
    window.turn();
    window.frame(&[at(id, 0.0, PAGE)], true);
    window.turn();
    window.told();
    let message = NativeViewMessage::new(512, 0, 7, Some(Point::new(1.0, 2.0)));
    let send = |view| {
        let mut failure = FirstPanic::new();
        let answer = (window.views).message(&window.host, view, &message, &mut failure);
        (answer, failure.is_held())
    };
    assert_eq!(send(id), (Some(7), false));
    assert_eq!(window.told(), ["message 512"]);
    // One that has nothing to say leaves it to the system.
    assert_eq!(send(silent), (None, false));

    window.ask(NativeViewCommand::Unmount(id));
    window.turn();
    assert_eq!(
        send(id),
        (None, false),
        "the frame on the screen shows it still"
    );
    assert_eq!(send(window.fresh()), (None, false));
    assert_eq!(window.told(), [""; 0]);
}

#[test]
fn a_view_that_panics_goes_down_alone() {
    let window = Window::new();
    let (page, _) = window.source();
    let broken = NativeViewSource::new(|_| Ok(Box::new(Broken)));
    let (first, second) = (window.fresh(), window.fresh());
    window.mount(first, &broken);
    window.mount(second, &page);
    assert!(!window.turn());
    window.told();
    window.ask(NativeViewCommand::Focus(first, FocusSide::Start));
    window.ask(NativeViewCommand::Focus(second, FocusSide::Start));
    assert!(window.turn());
    let panicked = format!("{:?}", NativeViewEvent::Gone(NativeViewError::Panicked));
    assert_eq!(window.told(), [&panicked, "focus from Start", "close 1"]);
    assert!(!window.turn(), "the next turn runs");
}

/// What hears the window is the application's code: its panic loses no other view's report.
#[test]
fn a_panic_of_what_hears_a_report_loses_none_of_the_others() {
    let window = Window::new();
    let sources = [window.source(), window.source()];
    for (page, _) in &sources {
        window.mount(window.fresh(), page);
    }
    window.turn();
    window.told();
    window.host.hears.set(|_| panic!("the application"));
    for (_, events) in &sources {
        events.borrow().as_ref().expect("mounted").ready();
    }
    assert!(window.turn());
    assert_eq!(window.told(), ["Ready", "Ready"]);
}

#[test]
fn a_closing_window_takes_its_views_down_before_their_containers() {
    let window = Window::new();
    let (page, events) = window.source();
    let id = window.fresh();
    window.mount(id, &page);
    window.turn();
    window.frame(&[at(id, 0.0, PAGE)], true);
    window.told();
    window.mount(window.fresh(), &page);
    window.close();
    assert_eq!(
        window.told(),
        ["gone", "close 1"],
        "at once, and nobody is told"
    );
    window.mount(window.fresh(), &page);
    events.borrow().as_ref().expect("mounted").ready();
    window.turn();
    assert_eq!(window.told(), [""; 0], "a closed window has no views");
}

/// A source may run the system's own loop, inside which the window closes.
#[test]
fn a_view_made_while_its_window_closes_goes_with_it() {
    let window = Rc::new(Window::new());
    let inside = Rc::downgrade(&window);
    let source = NativeViewSource::new(move |_| {
        let window = inside.upgrade().expect("the test holds it");
        window.wakes();
        window.turn();
        assert_eq!(
            window.wakes(),
            0,
            "a turn inside the call asks for no other yet"
        );
        window.close();
        Ok(Box::new(Page(Rc::clone(&window.host.log))))
    });
    window.mount(window.fresh(), &source);
    assert!(!window.turn());
    assert_eq!(window.told(), ["open 1", "gone", "close 1"]);
    assert_eq!(window.wakes(), 1, "the turn asked for inside comes after");
    assert_eq!(window.places.layer(), None);
}

/// A view is asked for with a size its container can have.
#[test]
fn a_view_of_no_size_is_refused() {
    let source = NativeViewSource::new(|_| unreachable!("BUG: only validated"));
    let of = |width, height| {
        let size = Size::new(width, height);
        let mount = NativeViewMount::new(
            IdMint::new().next().expect("one is made"),
            source.clone(),
            size,
        );
        WindowCommand::NativeView(NativeViewCommand::Mount(mount)).validate()
    };
    assert!(of(10.0, 10.0).is_ok());
    for (width, height) in [
        (0.0, 10.0),
        (10.0, -1.0),
        (f64::NAN, 10.0),
        (10.0, f64::INFINITY),
    ] {
        assert!(
            matches!(of(width, height), Err(AdmissionError::InvalidGeometry(_))),
            "{width} by {height}"
        );
    }
}

/// Runs `inside` in every message.
struct Loops<F>(F);

impl<F: FnMut() + 'static> MountedNativeView for Loops<F> {
    fn message(&mut self, _message: &NativeViewMessage) -> Option<isize> {
        self.0();
        None
    }
}

/// A view opens a menu of the system's inside its message, and the menu's loop brings the owner's
/// turns.
#[test]
fn what_a_view_says_inside_its_message_is_heard_after_it() {
    let window = Rc::new(Window::new());
    let id = window.fresh();
    let inside = Rc::downgrade(&window);
    let source = NativeViewSource::new(move |mounting| {
        let (inside, events) = (Weak::clone(&inside), mounting.events);
        Ok(Box::new(Loops(move || {
            events.ready();
            events.failed(NativeViewError::Platform("the page crashed".into()));
            inside.upgrade().expect("it is open").turn();
        })))
    });
    window.mount(id, &source);
    window.turn();
    window.told();
    window.wakes();

    let mut failure = FirstPanic::new();
    let message = NativeViewMessage::new(512, 0, 7, None);
    (window.views).message(&window.host, id, &message, &mut failure);
    assert_eq!(window.told(), [""; 0], "its own code is running");
    // Two reports, and the turn that came too early.
    assert_eq!(window.wakes(), 3);
    window.turn();
    let crashed = NativeViewEvent::Gone(NativeViewError::Platform("the page crashed".into()));
    assert_eq!(window.told(), ["Ready", &format!("{crashed:?}"), "close 1"]);
}
