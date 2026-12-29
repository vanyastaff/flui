//! [`Routable`] — a typed set of locations.

use flui_view::navigation::{RouteParseError, RoutePath, RoutePathRef};

use super::__derive::{NestSite, ParseFailure};
use crate::navigator::ResultType;

/// A typed set of locations: the route type a [`Router`](super::Router) keeps
/// a stack of.
///
/// # Contract
///
/// For every value `r`, `Self::from_path(&r.to_path()) == Ok(r)`. A path no
/// value matches is [`RouteParseError::NoMatch`] — never a panic and never a
/// fallback to some default value.
///
/// `#[derive(Routable)]` writes `to_path` and `from_path` from one
/// `#[route("…")]` pattern or one `#[nest("…")]` prefix per variant, a
/// prefix composing a child route type held in a [`Nested`](super::Nested)
/// field (ADR-0443 §1). It keeps the round trip, through every level, for every
/// value whose fields print non-empty, whose `Display` output `FromStr` reads
/// back as the same value, and whose printed path no pattern tried before
/// its own also matches. Patterns are tried by specificity (a literal ranks
/// above a parameter at the first position where two differ), so a value
/// that prints a more specific pattern's literals parses as that pattern's
/// variant: beside `#[route("/s/new")]`, a `#[route("/s/:slug")]` value with
/// `slug == "new"`; and beside `#[route("/s/:b")]`, a `#[route("/:a/new")]`
/// value with `a == "s"`, whose `/s/new` fills `b` with `"new"`. A
/// hand-written impl keeps the contract itself.
///
/// # Example
///
/// ```
/// use flui_view::navigation::{RouteParseError, RoutePath};
/// use flui_widgets::Routable;
///
/// #[derive(Routable, Debug, Clone, PartialEq)]
/// enum AppRoute {
///     #[route("/")]
///     Home,
///     #[route("/note/:id")]
///     Note { id: u32 },
/// }
///
/// let note = AppRoute::Note { id: 7 };
/// assert_eq!(note.to_path().as_str(), "/note/7");
/// assert_eq!(AppRoute::parse("/note/7"), Ok(note));
/// // `/note` matches nothing, so the stack `/note/7` opens with skips it.
/// let stack = AppRoute::back_stack(&RoutePath::parse("/note/7")?)?;
/// assert_eq!(stack, [AppRoute::Home, AppRoute::Note { id: 7 }]);
/// # Ok::<(), RouteParseError>(())
/// ```
pub trait Routable: Clone + PartialEq + 'static {
    /// The location this value names. It depends on the value alone: a router tells its window what
    /// this answered until its stack changes, and asks no earlier.
    fn to_path(&self) -> RoutePath;

    /// The value `path` names.
    ///
    /// # Errors
    ///
    /// [`RouteParseError::NoMatch`] when no value matches, and
    /// [`RouteParseError::Param`] when a pattern matches but a segment does not
    /// parse as its field.
    fn from_path(path: &RoutePath) -> Result<Self, RouteParseError>;

    /// [`RoutePath::parse`], then [`from_path`](Self::from_path).
    ///
    /// # Errors
    ///
    /// Whatever either step reports.
    fn parse(location: &str) -> Result<Self, RouteParseError> {
        Self::from_path(&RoutePath::parse(location)?)
    }

    /// The stack a location opens with, bottom to top.
    ///
    /// By default, parses `path` first (returning `vec![full]` immediately when
    /// `full` is marked `#[route("...", root)]`), resolves the canonical path
    /// via `full.to_path()` when the route type declares `#[redirect]` aliases,
    /// and walks every prefix from `/` up to `full` (ADR-0548 §1):
    /// - prefixes that do not parse, match a trailing `:..catchall` variant, or
    ///   share `__same_page` identity with the preceding entry or `full` are
    ///   skipped;
    /// - an intermediate prefix marked `root` clears any earlier prefixes
    ///   collected below it.
    ///
    /// # Errors
    ///
    /// Whatever [`from_path`](Self::from_path) reports for the full path; the
    /// prefixes' errors are gaps, not failures.
    fn back_stack(path: &RoutePath) -> Result<Vec<Self>, RouteParseError> {
        let full = Self::from_path(path)?;
        if full.__is_root_route() {
            return Ok(vec![full]);
        }
        let target_path = if Self::__back_stack_canonical() {
            full.to_path()
        } else {
            path.clone()
        };
        let mut stack: Vec<Self> = Vec::new();
        for prefix in target_path
            .prefixes()
            .filter(|prefix| prefix != &target_path)
        {
            if let Ok(route) = Self::from_path(&prefix) {
                if route.__is_catch_all() {
                    continue;
                }
                if route.__same_page(&full)
                    || stack.last().is_some_and(|prev| prev.__same_page(&route))
                {
                    continue;
                }
                if route.__is_root_route() {
                    stack.clear();
                }
                stack.push(route);
            }
        }
        stack.push(full);
        Ok(stack)
    }

    /// The label assistive technology announces for this value's page. `None`
    /// (the default) leaves the page's route unnamed.
    fn semantics_label(&self) -> Option<String> {
        None
    }

    /// The type of the value this route's page returns
    /// ([`RouterHandle::push_for_result`](super::RouterHandle::push_for_result)):
    /// `#[route("/path", returns = T)]` declares `T`, and a `#[nest]` variant
    /// answers for the child it holds. `()`, the default, for a page that
    /// returns none.
    ///
    /// The answer is the same each time for one value: a push and a pop each
    /// ask it, and refuse another type.
    fn result_type(&self) -> ResultType {
        ResultType::of::<()>()
    }

    /// The value `path` names, read in place: what a parent route type calls
    /// for the part of its location below a `#[nest]` prefix (ADR-0443 §1).
    ///
    /// `#[derive(Routable)]` writes it so that a nested parse allocates only
    /// what the values hold. The default, for a hand-written impl, copies
    /// `path` and calls [`from_path`](Self::from_path).
    ///
    /// # Errors
    ///
    /// Why `path` names no value, without the location, which the caller
    /// names.
    #[doc(hidden)]
    fn __from_ref(path: RoutePathRef<'_>) -> Result<Self, ParseFailure> {
        Self::from_path(&path.to_route_path()).map_err(ParseFailure::from)
    }

    /// The `#[nest]` variant this value is, with its child type: `None` for a
    /// value of a `#[route]` variant and for every value of a hand-written
    /// impl.
    #[doc(hidden)]
    fn __nest_site(&self) -> Option<NestSite<Self>> {
        None
    }

    /// Whether this route opens alone on [`back_stack`](Self::back_stack)
    /// without synthesizing ancestor prefix pages beneath it (for example,
    /// `#[route("/login", root)]`).
    #[doc(hidden)]
    fn __is_root_route(&self) -> bool {
        false
    }

    /// Whether [`back_stack`](Self::back_stack) walks the parsed route's
    /// canonical [`to_path`](Self::to_path) instead of the raw input `path`.
    /// `#[derive(Routable)]` sets this to `true` when the type or a `#[nest]`
    /// descendant declares `#[redirect]`, so alias paths derive canonical
    /// ancestors without invoking [`to_path`](Self::to_path) on types that
    /// have no redirects; hand-written impls default to `false`.
    #[doc(hidden)]
    fn __back_stack_canonical() -> bool {
        false
    }

    /// Whether `self` is a trailing `:..name` catch-all route (or a `#[nest]`
    /// wrapping one), which [`back_stack`](Self::back_stack) skips when
    /// synthesizing ancestor prefixes.
    #[doc(hidden)]
    fn __is_catch_all(&self) -> bool {
        false
    }

    /// Whether `self` and `other` address the same page (same variant and path
    /// parameters, ignoring `#[query]` fields), so `go` can update query
    /// parameters in place without remounting the page.
    ///
    /// Hand-written implementations default to `self == other`.
    #[doc(hidden)]
    fn __same_page(&self, other: &Self) -> bool {
        self == other
    }
}
