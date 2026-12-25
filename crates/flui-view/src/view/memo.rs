//! `Memo<V>` — a proxy-family memoization combinator.
//!
//! Wraps any `View + PartialEq` and overrides
//! [`View::should_skip_rebuild`] to bail out of a rebuild when the
//! inner view compares equal to the previous version.
//!
//! # The `PartialEq` bound is intentionally narrow
//!
//! The bound lives **only** on `Memo<V>`, not on the base `View` trait.
//! That placement avoids "the Druid
//! trap": a blanket `View: PartialEq` bound means every view type must
//! implement `PartialEq`, which is impossible for views that carry
//! callbacks or `Arc<dyn Fn>` fields (closures are not `PartialEq`).
//! Druid added this bound and it poisoned its entire ecosystem of view
//! types. A view type that derives `StatelessView` or `StatefulView` already
//! skips an equal rebuild, by its `PartialEq` (ADR-0412) or field by field
//! (ADR-0448), so `Memo<V>` is for a view type the caller does not own or one
//! that implements `View` by hand. A hand-written view that does not override
//! [`View::should_skip_rebuild`] keeps its default (`false`, always rebuild).
//! `Clone` is *not* part of the trap: the whole view universe
//! is already `Clone` (`ProxyView: Clone`, and an element's view type is),
//! so `Memo<V>` requires `V: Clone` like any other proxy wrapper.
//!
//! # Warning — unsafe for callback views
//!
//! `Memo<V>` is **unsound for views that carry a callback, `Box<dyn Fn>`,
//! or `Arc<dyn Fn>` field.** `PartialEq` cannot compare closures; two
//! views may compare *equal by data* while the handler has been silently
//! replaced. The stale handler is then kept alive because the rebuild is
//! skipped, and the UI stops responding to the new closure.
//!
//! **Rule of thumb:** only use `Memo<V>` on purely data-driven views
//! whose `PartialEq` covers every field that affects output. If in doubt,
//! do not use `Memo<V>`, and mark the view `#[view(always_rebuild)]` (the derives skip an
//! equal view the same way, ADR-0412 and ADR-0448): a view that is not compared is built
//! again whenever its parent hands it a new one, which is always safe.

use std::rc::Rc;

use flui_foundation::CreationSite;

use super::{into_view::BoxedView, view::View};

/// Memoization wrapper that skips rebuilds when the inner view is
/// [`PartialEq`]-equal to the previous version.
///
/// # Usage
///
/// ```rust,ignore
/// // Only rebuilds MyView when its data actually changes.
/// Memo::new(MyView { label: "hello".into(), count: 42 })
/// ```
///
/// # Warning — unsafe for callback-carrying views
///
/// `Memo<V>` **must not** be used with views that carry a callback,
/// `Box<dyn Fn>`, or `Arc<dyn Fn>` field. `PartialEq` cannot compare
/// closures: if the closure is replaced between builds but the data
/// fields are unchanged, `PartialEq` returns `true`, the rebuild is
/// skipped, and the **stale handler is silently kept** — the UI stops
/// responding to the new closure. This is a known, irremediable
/// limitation of `PartialEq`-based memoization. See the module
/// documentation for the full rationale.
///
/// # Element kind
///
/// `Memo<V>` is a **proxy-family** wrapper: it reuses
/// [`crate::element::ProxyElement`]/[`crate::element::ProxyBehavior`] and does
/// not introduce a new `ElementKind` variant.
///
/// # Design notes
///
/// - The `PartialEq` bound lives only here, not on `View`; the
///   default `should_skip_rebuild` is `false`.
/// - `should_skip_rebuild` carries `where Self: Sized`, keeping
///   `View` object-safe.
/// - The equality check runs with both concrete `V` values
///   coexisting; zero `dyn` at the comparison site.
#[derive(Clone, Debug)]
pub struct Memo<V> {
    /// The wrapped view, compared by `should_skip_rebuild`.
    inner: Rc<V>,
    /// `inner`'s allocation erased, the child the proxy element is given.
    child: BoxedView,
    site: CreationSite,
}

impl<V: View + PartialEq + Clone> Memo<V> {
    /// Wrap `inner` in a memoization combinator.
    ///
    /// Subsequent builds are skipped whenever the new `Memo<V>` compares
    /// equal to the one currently stored in the element — i.e. when
    /// `new_memo.inner == prev_memo.inner`.
    #[inline]
    #[must_use]
    #[track_caller]
    pub fn new(inner: V) -> Self {
        let inner = Rc::new(inner);
        let child = BoxedView::from_shared(Rc::clone(&inner) as Rc<dyn View>);
        Self {
            inner,
            child,
            site: CreationSite::here(),
        }
    }

    /// Borrow the wrapped inner view.
    #[inline]
    pub fn inner(&self) -> &V {
        &self.inner
    }
}

impl<V: View + PartialEq + Clone> View for Memo<V> {
    crate::__adopt_element!(crate::element::ProxyElement<Self>);

    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
        crate::element::ElementKind::proxy(self)
    }

    /// The inner view's key: a memo stands in for its view in a list of
    /// children, so it is matched to its element by the same key.
    fn key(&self) -> Option<&dyn flui_foundation::ViewKey> {
        self.inner.key()
    }

    /// Skip the rebuild when `self.inner == prev.inner`.
    ///
    /// The `PartialEq` bound is on `Memo<V>`, not on the base `View` trait
    /// (C1); the view derives reach the same comparison for a type that is
    /// `PartialEq` without a bound (ADR-0412). Both `self` and `prev` are
    /// concrete `Memo<V>` values, so no `dyn` dispatch occurs at the
    /// comparison (C9).
    fn should_skip_rebuild(&self, prev: &Self) -> bool
    where
        Self: Sized,
    {
        self.inner == prev.inner
    }

    fn uncompared(&self) -> Option<&'static str> {
        None
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

/// Proxy the child view: `Memo<V>` hands the inner view on shared, so
/// `ProxyBehavior` mounts the single child element with the very allocation
/// the memo holds.
impl<V: View + PartialEq + Clone> crate::ProxyView for Memo<V> {
    fn child(&self) -> &BoxedView {
        &self.child
    }
}
