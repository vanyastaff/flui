//! AT-SPI accessibility for Linux, via `accesskit_unix`.
//!
//! Implements [`PlatformAccessibility`] by wrapping [`accesskit_unix::Adapter`],
//! which exposes an AccessKit tree over AT-SPI (the D-Bus protocol Orca and
//! every other Linux screen reader speak).
//!
//! # Where it builds
//!
//! `accesskit_unix` brings ~66 crates (zbus, atspi, an async executor). AT-SPI
//! *is* D-Bus, so there is no lighter path, and every Linux host reads the
//! Settings portal and logind over D-Bus anyway. The adapter therefore builds
//! on Linux always and has no feature of its own (ADR-0151 §15).
//!
//! # Nothing async reaches the frame path
//!
//! `Adapter`'s own API is blocking; it runs an executor internally on its own
//! thread. No future is awaited on the UI thread and no runtime is imposed on
//! the embedder, which is what keeps this compatible with FLUI's synchronous
//! pipeline.
//!
//! # The activation dance
//!
//! AT-SPI is lazy: nothing exists until an assistive technology asks. That maps
//! onto FLUI's own gate rather than needing a new one — activation turns
//! semantics assembly on, deactivation turns it off, so an application with no
//! screen reader attached never pays for a tree walk.
//!
//! The first request arrives before FLUI has assembled anything, so
//! [`ActivationHandler::request_initial_tree`] answers `None` when it has no
//! tree yet. That is not a failure: AccessKit treats it as "not ready", and the
//! next [`publish`](PlatformAccessibility::publish) delivers the tree once
//! assembly has produced one.
//!
//! [`ActivationHandler::request_initial_tree`]: accesskit::ActivationHandler::request_initial_tree

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use accesskit::{NodeId, TreeUpdate};
use flui_foundation::geometry::Bounds;
use flui_foundation::sync::CrossThreadMutex;

use crate::accessibility::bridge::{Action, Activation, BridgeShared, Deactivation};
use crate::host::ScreenBounds;
use flui_semantics::{
    platform::AccessibilityActionListener, platform::AccessibilityActivationListener,
    platform::PlatformAccessibility,
};

// The state shared between the capability and the three handlers the adapter
// owns lives in `crate::accessibility::bridge`: the handlers are moved
// into `Adapter::new` and thereafter live on the adapter's own thread, so
// everything they touch has to be reachable from both sides — and the
// retention/dispatch rules are common to every OS adapter, so they are
// written and unit-tested once there rather than re-derived per OS.

/// What the bridge tells the AT-SPI adapter: `accesskit_unix::Adapter`'s
/// three calls, behind a trait so the bridge's side of each is checked
/// without a bus.
trait AtSpiAdapter: Send {
    /// Hand `update` to the adapter if an assistive technology is attached.
    fn publish(&mut self, update: TreeUpdate);

    /// Whether the window is the active one.
    fn window_focused(&mut self, focused: bool);

    /// Where the window and its content are on the screen, in device pixels:
    /// AT-SPI's screen coordinates of every node are the content's origin
    /// plus the node's place in the tree.
    fn window_bounds(&mut self, outer: accesskit::Rect, content: accesskit::Rect);
}

impl AtSpiAdapter for accesskit_unix::Adapter {
    fn publish(&mut self, update: TreeUpdate) {
        // A factory: with nobody listening the update is simply dropped.
        self.update_if_active(move || update);
    }

    fn window_focused(&mut self, focused: bool) {
        self.update_window_focus_state(focused);
    }

    fn window_bounds(&mut self, outer: accesskit::Rect, content: accesskit::Rect) {
        // Kept while no assistive technology is attached, for the tree the
        // first one asks for.
        self.set_root_window_bounds(outer, content);
    }
}

/// `bounds` as AccessKit's rectangle; the far edges are summed in `f64`, so
/// no extent overflows.
fn accesskit_rect(bounds: Bounds<i32>) -> accesskit::Rect {
    let (left, top) = (f64::from(bounds.origin.x), f64::from(bounds.origin.y));
    accesskit::Rect::new(
        left,
        top,
        left + f64::from(bounds.size.width),
        top + f64::from(bounds.size.height),
    )
}

/// What names the window to a screen reader: its title, which AT-SPI has no
/// window of its own to read from, given to the root of its tree.
#[derive(Default)]
struct WindowName {
    title: String,
    /// The root of the last whole tree published: an update of a few nodes
    /// names no root, and may carry it.
    root: Option<NodeId>,
}

impl WindowName {
    /// `update`, its root named by the title unless the application named it.
    fn given_to(&mut self, mut update: TreeUpdate) -> TreeUpdate {
        if let Some(tree) = &update.tree {
            self.root = Some(tree.root);
        }
        if !self.title.is_empty()
            && let Some((_, root)) = update
                .nodes
                .iter_mut()
                .find(|(id, _)| Some(*id) == self.root)
            && root.label().is_none()
            && root.labelled_by().is_empty()
        {
            root.set_label(self.title.as_str());
        }
        update
    }
}

/// AT-SPI accessibility for one window.
pub struct UnixAccessibility {
    shared: Arc<BridgeShared>,
    /// The adapter needs `&mut` to publish, and its AT-SPI D-Bus backend
    /// stays synchronized behind a lock (`docs/gaps.md`, ADR-0327 §1).
    adapter: CrossThreadMutex<Box<dyn AtSpiAdapter>>,
    name: RefCell<WindowName>,
}

impl UnixAccessibility {
    /// Create the adapter and announce this window on the AT-SPI bus.
    ///
    /// Constructing does not require a screen reader to be running, and does
    /// not fail when no session bus is reachable — the adapter simply never
    /// activates, which is exactly the state a headless CI machine is in.
    #[must_use]
    pub fn new() -> Self {
        Self::over(|shared| {
            Box::new(accesskit_unix::Adapter::new(
                Activation(Arc::clone(shared)),
                Action(Arc::clone(shared)),
                Deactivation(Arc::clone(shared)),
            ))
        })
    }

    /// The bridge over the adapter `adapter` makes from the state it shares
    /// with its handlers.
    fn over(adapter: impl FnOnce(&Arc<BridgeShared>) -> Box<dyn AtSpiAdapter>) -> Self {
        let shared = Arc::new(BridgeShared::new());
        let adapter = adapter(&shared);
        Self {
            shared,
            adapter: CrossThreadMutex::new(adapter),
            name: RefCell::default(),
        }
    }
}

impl Default for UnixAccessibility {
    fn default() -> Self {
        Self::new()
    }
}

/// The adapter announces the window on the bus, not on the window: it leaves
/// the bus when its last handle drops, and nothing of the window needs undoing.
impl crate::host::WindowAccessibility for UnixAccessibility {
    fn detach(&self) {}

    /// Tell the bus whether the window is the one the window manager or
    /// compositor activated: a screen reader announces the window it moves
    /// to and reads the focus only in the active one. Before an assistive
    /// technology attaches, the adapter keeps it for its first tree.
    fn focus_changed(&self, focused: bool) {
        self.adapter.lock().window_focused(focused);
    }

    /// Name the window by its title: a screen reader says it as the window
    /// becomes the active one, and lists the windows by it. The tree on the
    /// bus carries the last title, so the whole tree is asked for again.
    fn title_changed(&self, title: &str) {
        {
            let mut name = self.name.borrow_mut();
            if name.title == title {
                return;
            }
            title.clone_into(&mut name.title);
        }
        self.shared.request_whole_tree();
    }

    /// Tell the bus where the window is: a screen reader's mouse review, a
    /// magnifier that follows the focus and a tool that clicks a node all
    /// place the nodes from it, and without it every window sits at the
    /// screen's origin.
    fn bounds_changed(&self, bounds: ScreenBounds) {
        self.adapter.lock().window_bounds(
            accesskit_rect(bounds.outer()),
            accesskit_rect(bounds.content()),
        );
    }
}

/// Each window of a Linux host announces itself on the AT-SPI bus. The
/// adapter needs nothing of the window itself, so one implementation serves
/// the windows of every Linux host, whatever their reference.
impl<W: ?Sized> crate::host::Accessibility<W> for UnixAccessibility {
    fn for_window(_: &W) -> Rc<dyn crate::host::WindowAccessibility> {
        Rc::new(Self::new())
    }
}

impl std::fmt::Debug for UnixAccessibility {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnixAccessibility")
            .field("active", &self.shared.is_active())
            .finish_non_exhaustive()
    }
}

impl PlatformAccessibility for UnixAccessibility {
    fn publish(&self, update: TreeUpdate) {
        let update = self.name.borrow_mut().given_to(update);
        // Self-contained updates are retained even while inactive: a screen
        // reader started later asks for an initial tree, and answering it
        // from here shows the real interface immediately instead of an empty
        // window until something next changes. Incremental updates are not
        // retained — see `BridgeShared` for why a fragment must never answer
        // an activation. One published from inside the activation, on the
        // AT-SPI thread that holds the adapter's state, is that activation's
        // answer and goes no further (`BridgeShared::publish`).
        //
        // Exactly one clone, and it buys that retention. `update_if_active`
        // takes a factory, so the owned value moves into the adapter only when
        // something is attached; with nobody listening the closure never runs
        // and the value is simply dropped.
        let Some(update) = self.shared.publish(update) else {
            return;
        };
        self.adapter.lock().publish(update);
    }

    fn is_active(&self) -> bool {
        self.shared.is_active()
    }

    fn set_activation_listener(&self, listener: AccessibilityActivationListener) {
        self.shared.set_activation_listener(listener);
    }

    fn set_action_listener(&self, listener: AccessibilityActionListener) {
        self.shared.set_action_listener(listener);
    }

    fn assistive_focus_support(&self) -> flui_semantics::platform::AssistiveFocusSupport {
        Self::ASSISTIVE_FOCUS
    }

    fn route_change_support(&self) -> flui_semantics::platform::RouteChangeSupport {
        Self::ROUTE_CHANGE
    }
}

impl UnixAccessibility {
    /// AT-SPI tells an application nothing of the screen reader's cursor
    /// ([docs/gaps.md, "Accessibility bridge fidelity"](https://github.com/vanyastaff/flui/blob/main/docs/gaps.md#accessibility-bridge-fidelity-properties-and-announcements)).
    pub(crate) const ASSISTIVE_FOCUS: flui_semantics::platform::AssistiveFocusSupport =
        flui_semantics::platform::AssistiveFocusSupport::Unreported;

    /// AT-SPI has no notice of a new screen an application raises, so a route
    /// change is spoken as an announcement.
    pub(crate) const ROUTE_CHANGE: flui_semantics::platform::RouteChangeSupport =
        flui_semantics::platform::RouteChangeSupport::Announced;
}

#[cfg(test)]
mod tests {
    use accesskit::{
        ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, Node, NodeId, Role,
        TreeId, TreeInfo,
    };

    use super::*;

    fn tree_update(label: &str) -> TreeUpdate {
        let root = NodeId(1);
        let mut node = Node::new(Role::Button);
        node.set_label(label.to_string());
        TreeUpdate {
            nodes: vec![(root, node)],
            tree: Some(TreeInfo::new(root)),
            tree_id: TreeId::ROOT,
            focus: root,
        }
    }

    /// The activation handler answers with the retained tree, which is the
    /// path a screen reader started after the application takes.
    #[test]
    fn activation_answers_with_the_retained_tree() {
        let accessibility = UnixAccessibility::new();
        accessibility.publish(tree_update("Submit"));

        let mut activation = Activation(Arc::clone(&accessibility.shared));
        let initial = activation
            .request_initial_tree()
            .expect("a tree was published before activation");

        let (_, node) = initial.nodes.first().expect("one node");
        assert_eq!(node.label(), Some("Submit"));
        assert!(accessibility.is_active());
    }

    /// What the bridge told its adapter of the window's focus and bounds.
    #[derive(Default)]
    struct Told {
        focus: Vec<bool>,
        bounds: Vec<(accesskit::Rect, accesskit::Rect)>,
    }

    /// An adapter that records what it is told.
    struct ToldLog(Arc<CrossThreadMutex<Told>>);

    impl AtSpiAdapter for ToldLog {
        fn publish(&mut self, _: TreeUpdate) {}

        fn window_focused(&mut self, focused: bool) {
            self.0.lock().focus.push(focused);
        }

        fn window_bounds(&mut self, outer: accesskit::Rect, content: accesskit::Rect) {
            self.0.lock().bounds.push((outer, content));
        }
    }

    /// The bridge hands the adapter the window's rectangles, the far edges
    /// summed without overflow at the ends of the coordinate range.
    #[test]
    fn the_bridge_tells_the_adapter_where_the_window_is() {
        use crate::host::WindowAccessibility as _;
        use flui_foundation::geometry::{Point, Size};

        let told = Arc::new(CrossThreadMutex::new(Told::default()));
        let log = Arc::clone(&told);
        let bridge = UnixAccessibility::over(move |_| Box::new(ToldLog(log)));
        let bounds = |x, y, width, height| Bounds::new(Point::new(x, y), Size::new(width, height));
        let screen = |outer, content| {
            ScreenBounds::try_new(outer, content).expect("the content lies within the window")
        };
        bridge.bounds_changed(screen(
            bounds(195, 120, 410, 335),
            bounds(200, 150, 400, 300),
        ));
        bridge.bounds_changed(screen(
            bounds(i32::MAX, i32::MIN, i32::MAX, 1),
            bounds(i32::MAX, i32::MIN, i32::MAX, 1),
        ));
        let far = f64::from(i32::MAX) * 2.0;
        let edge = accesskit::Rect::new(
            f64::from(i32::MAX),
            f64::from(i32::MIN),
            far,
            -2_147_483_647.0,
        );
        assert_eq!(
            told.lock().bounds,
            [
                (
                    accesskit::Rect::new(195.0, 120.0, 605.0, 455.0),
                    accesskit::Rect::new(200.0, 150.0, 600.0, 450.0),
                ),
                (edge, edge),
            ]
        );
    }

    /// The window's bridge passes each focus change its window reports to the
    /// adapter, which tells the screen reader which window is active.
    #[test]
    fn the_bridge_tells_the_adapter_the_windows_focus() {
        use crate::host::WindowAccessibility as _;

        let told = Arc::new(CrossThreadMutex::new(Told::default()));
        let log = Arc::clone(&told);
        let bridge = UnixAccessibility::over(move |_| Box::new(ToldLog(log)));
        bridge.focus_changed(true);
        bridge.focus_changed(false);
        assert_eq!(told.lock().focus, [true, false]);
    }

    /// A tree published before the window has a title keeps no name, and an
    /// equal title asks for nothing: the bridge asks the composition root for
    /// the whole tree once a title, and only while a screen reader listens.
    #[test]
    fn a_title_is_asked_for_once_and_only_while_attached() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use crate::host::WindowAccessibility as _;

        let bridge = UnixAccessibility::over(|_| Box::new(ToldLog(Arc::default())));
        let asked = Arc::new(AtomicUsize::new(0));
        let listener = Arc::clone(&asked);
        bridge.set_activation_listener(Arc::new(move |_| {
            listener.fetch_add(1, Ordering::SeqCst);
        }));
        bridge.title_changed("Draft");
        assert_eq!(asked.load(Ordering::SeqCst), 0, "nobody listens");

        let _ = Activation(Arc::clone(&bridge.shared)).request_initial_tree();
        assert_eq!(asked.load(Ordering::SeqCst), 1, "the activation");
        bridge.title_changed("Draft");
        assert_eq!(asked.load(Ordering::SeqCst), 1, "the title stands");
        bridge.title_changed("Report");
        assert_eq!(asked.load(Ordering::SeqCst), 2, "a new title");
    }

    /// The title names the root alone: not another node of its update, not a
    /// root that a label or the nodes labelling it name already.
    #[test]
    fn a_title_names_only_a_root_without_a_name() {
        let update = |configure: fn(&mut Node)| {
            let mut root = Node::new(Role::Window);
            configure(&mut root);
            TreeUpdate {
                nodes: vec![(NodeId(2), Node::new(Role::Button)), (NodeId(1), root)],
                tree: Some(TreeInfo::new(NodeId(1))),
                tree_id: TreeId::ROOT,
                focus: NodeId(1),
            }
        };
        let names = |title: &str, configure: fn(&mut Node)| {
            let mut name = WindowName {
                title: title.to_owned(),
                root: None,
            };
            name.given_to(update(configure))
                .nodes
                .iter()
                .map(|(_, node)| node.label().map(str::to_owned))
                .collect::<Vec<Option<String>>>()
        };
        let named = |name: &str| Some(name.to_owned());
        assert_eq!(names("Draft", |_| {}), [None, named("Draft")]);
        assert_eq!(names("", |_| {}), [None, None]);
        assert_eq!(
            names("Draft", |root| root.set_label("Editor")),
            [None, named("Editor")]
        );
        assert_eq!(
            names("Draft", |root| root.set_labelled_by(vec![NodeId(2)])),
            [None, None]
        );
    }

    /// The listeners are the composition root's code, run inside AccessKit's
    /// AT-SPI entry: a panic in one is contained by the handler, which answers
    /// as if no listener ran, and the bridge stays usable. Red-check: call the
    /// listener outside `os_entry`.
    #[test]
    fn a_panicking_listener_stays_inside_its_handler() {
        let accessibility = UnixAccessibility::new();
        accessibility.publish(tree_update("Submit"));
        accessibility.set_activation_listener(Arc::new(|_| panic!("activation listener")));
        accessibility.set_action_listener(Arc::new(|_| panic!("action listener")));

        let contained = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let initial = Activation(Arc::clone(&accessibility.shared)).request_initial_tree();
            Action(Arc::clone(&accessibility.shared)).do_action(ActionRequest {
                action: accesskit::Action::Click,
                target_tree: TreeId::ROOT,
                target_node: NodeId(1),
                data: None,
            });
            Deactivation(Arc::clone(&accessibility.shared)).deactivate_accessibility();
            initial
        }));

        let initial = contained.expect("a listener's panic unwound out of its handler");
        assert!(initial.is_none(), "a failed activation answers no tree");
        assert!(
            !accessibility.is_active(),
            "the deactivation after the failures still reached the bridge"
        );
    }
}
