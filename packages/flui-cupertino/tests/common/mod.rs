//! The crate's test support: the headless widget harness of [`flui_testing::widgets`],
//! re-exported for what the tests still take from it, a runner of table-driven cases, a read of
//! a node's children in a semantics tree, whether a ticker runs, and [`KeyedSubtree`] with the
//! two ticker modes a test moves a subtree between, each with its own frame registry.

pub use flui_testing::widgets::*;

/// Whether a running ticker keeps the window busy at this instant, through the causes the window
/// names. A controller that is registered but stopped names no cause: what an application sees
/// of a frame registry is the frames it asks for.
pub fn ticking(t: &mut flui_testing::scenario::Tester) -> bool {
    t.freeze_at(std::time::Duration::ZERO)
        .running()
        .iter()
        .any(|cause| cause.reason == flui_protocol::wait::UnsettledReason::Ticker)
}

/// Runs every `(name, scenario)` row of a table-driven test. Every row runs,
/// and the failure report names each row that failed.
pub fn run_cases(cases: &[(&str, fn())]) {
    let mut failures = Vec::new();
    for (name, case) in cases {
        if let Err(payload) = std::panic::catch_unwind(case) {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| {
                    payload
                        .downcast_ref::<&str>()
                        .map(|text| (*text).to_owned())
                })
                .unwrap_or_else(|| "non-string panic payload".to_owned());
            failures.push(format!("case `{name}` failed: {message}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The children of the node `id` in `tree`, as a read of the whole tree reports them; `None`
/// when no node of the tree is `id`. A located node carries no children, so a test that says a
/// node holds its label alone reads them here.
pub fn children_of(
    tree: &flui_protocol::tree::Tree,
    id: flui_protocol::tree::ElementId,
) -> Option<&[flui_protocol::tree::Node]> {
    fn search(
        nodes: &[flui_protocol::tree::Node],
        id: flui_protocol::tree::ElementId,
    ) -> Option<&[flui_protocol::tree::Node]> {
        nodes.iter().find_map(|node| {
            if node.id == id {
                Some(node.children.as_slice())
            } else {
                search(&node.children, id)
            }
        })
    }
    search(&tree.roots, id)
}

/// `child` under a `GlobalKey`: a rebuild that moves it to another parent keeps its elements and
/// their state, as an application reparents a subtree, and the states below it hear the
/// inherited values of the new place (a `TickerMode`'s frame registry among them).
#[derive(Clone, flui_sdk::view::StatefulView)]
pub struct KeyedSubtree {
    #[view(key)]
    key: flui_sdk::view::GlobalKey<KeyedSubtreeState>,
    child: flui_sdk::view::BoxedView,
}

impl KeyedSubtree {
    /// `child` under `key`.
    pub fn new(
        key: flui_sdk::view::GlobalKey<KeyedSubtreeState>,
        child: impl flui_sdk::view::IntoView,
    ) -> Self {
        use flui_sdk::view::ViewExt as _;
        Self {
            key,
            child: child.into_view().boxed(),
        }
    }
}

impl flui_sdk::view::StatefulView for KeyedSubtree {
    type State = KeyedSubtreeState;

    fn create_state(&self, _ctx: &dyn flui_sdk::view::LifecycleContext) -> Self::State {
        KeyedSubtreeState
    }
}

/// The state of a [`KeyedSubtree`], which holds nothing: the key is what keeps the subtree.
pub struct KeyedSubtreeState;

impl flui_sdk::view::ViewState<KeyedSubtree> for KeyedSubtreeState {
    fn build(
        &self,
        view: &KeyedSubtree,
        _ctx: &dyn flui_sdk::view::BuildContext,
    ) -> impl flui_sdk::view::IntoView {
        view.child.clone()
    }
}

/// Two ticker modes side by side, each with a frame registry of its own nested in the window's,
/// and `child` under the first (`at_first`) or the second, which alone is enabled: the other is
/// muted, so a controller left in its registry stops. A child kept under a [`KeyedSubtree`]
/// moves between them with its state.
pub fn two_registries(
    at_first: bool,
    child: impl flui_sdk::view::IntoView,
) -> impl flui_sdk::view::IntoView {
    use flui_sdk::view::ViewExt as _;
    let child = child.into_view().boxed();
    let empty = flui_sdk::widgets::SizedBox::shrink().boxed();
    if at_first {
        ticker_modes((child, true), (empty, false))
    } else {
        ticker_modes((empty, false), (child, true))
    }
}

/// The two ticker modes of [`two_registries`] with nothing under them and both enabled, so a
/// controller left in either registry keeps running.
pub fn two_empty_registries() -> impl flui_sdk::view::IntoView {
    use flui_sdk::view::ViewExt as _;
    let empty = || flui_sdk::widgets::SizedBox::shrink().boxed();
    ticker_modes((empty(), true), (empty(), true))
}

/// A row of a ticker mode around each child, enabled as each says.
fn ticker_modes(
    first: (flui_sdk::view::BoxedView, bool),
    second: (flui_sdk::view::BoxedView, bool),
) -> impl flui_sdk::view::IntoView {
    use flui_sdk::widgets::{Row, TickerMode};
    Row::new((
        TickerMode::new(first.0).enabled(first.1),
        TickerMode::new(second.0).enabled(second.1),
    ))
}
