//! What `#[derive(Routable)]` generates calls to, and the types the hidden
//! `Routable` methods name: no semver guarantee, and no caller but the
//! generated code and the `router` module.

use std::any::{Any, TypeId};
use std::fmt::Display;
use std::mem::Discriminant;
use std::rc::Rc;
use std::str::FromStr;

// The route vocabulary the generated signatures name, at the path the derive
// emits whichever facade the application reaches the crate through.
use flui_view::navigation::RouteSegment;
pub use flui_view::navigation::{RouteParseError, RoutePath, RoutePathRef};

use super::level::{LevelHost, NestedValue};
use super::nested::Nested;
use super::routable::Routable;
use super::run::{MakeLevel, RunKey, ShellRoute, ShellScope};
use crate::navigator::ResultType;

/// The first `N` segments of a location, read in place as its text spells
/// them, and whether more follow.
///
/// `N` is the longest pattern or prefix of the route type, so every candidate
/// is matched against [`exact`](Self::exact) or [`head`](Self::head) without a
/// `Vec`, its literals compared with [`RouteSegment::decodes_to`]: a nested
/// parse of a location of unit variants allocates nothing, whatever its
/// segments escape.
#[derive(Debug)]
pub struct Segments<'a, const N: usize> {
    slots: [RouteSegment<'a>; N],
    /// How many of `slots` the location filled.
    read: usize,
    /// Whether the location has a segment past the first `N`.
    more: bool,
}

impl<'a, const N: usize> Segments<'a, N> {
    /// The first `N` segments of `path`.
    #[must_use]
    pub fn new(path: RoutePathRef<'a>) -> Self {
        let mut slots: [RouteSegment<'a>; N] = [RouteSegment::default(); N];
        let mut source = path.segments();
        let mut read = 0;
        for (slot, segment) in slots.iter_mut().zip(source.by_ref()) {
            *slot = segment;
            read += 1;
        }
        Self {
            slots,
            read,
            more: source.next().is_some(),
        }
    }

    /// Every segment of the location, when it has at most `N`: what a
    /// `#[route]` pattern matches in full.
    #[must_use]
    pub fn exact(&self) -> Option<&[RouteSegment<'a>]> {
        (!self.more).then(|| &self.slots[..self.read])
    }

    /// The location's first segments, up to `N`: what a `#[nest]` prefix
    /// matches the start of.
    #[must_use]
    pub fn head(&self) -> &[RouteSegment<'a>] {
        &self.slots[..self.read]
    }
}

/// Why a location read in place named no value, before the location is
/// named: a `NoMatch` costs no allocation, so a nested child that does not
/// match lets the next candidate try for free.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParseFailure {
    /// No pattern matched.
    NoMatch,
    /// A pattern matched, but a segment or query value did not parse as the
    /// field it fills.
    Param {
        /// The field the value was meant to fill.
        field: &'static str,
        /// The decoded value that did not parse.
        segment: String,
    },
    /// A hand-written child's own error, kept as it reported it.
    Other(RouteParseError),
}

impl ParseFailure {
    /// The error for the whole location `path`.
    #[must_use]
    pub fn into_error(self, path: &RoutePath) -> RouteParseError {
        match self {
            Self::NoMatch => RouteParseError::NoMatch { path: path.clone() },
            Self::Param { field, segment } => RouteParseError::Param {
                path: path.clone(),
                field,
                segment,
            },
            Self::Other(error) => error,
        }
    }
}

impl From<RouteParseError> for ParseFailure {
    /// A child's error with its own location dropped: the parent names the
    /// whole location instead.
    fn from(error: RouteParseError) -> Self {
        match error {
            RouteParseError::NoMatch { .. } => Self::NoMatch,
            RouteParseError::Param { field, segment, .. } => Self::Param { field, segment },
            other => Self::Other(other),
        }
    }
}

/// Parses a candidate's fields and remembers the first failure that is not a
/// plain miss, so a location that no candidate matches in full reports it.
#[derive(Debug)]
pub struct Matcher<'a> {
    path: RoutePathRef<'a>,
    first_failure: Option<ParseFailure>,
}

impl<'a> Matcher<'a> {
    /// A matcher for `path`.
    #[must_use]
    pub fn new(path: RoutePathRef<'a>) -> Self {
        Self {
            path,
            first_failure: None,
        }
    }

    /// The path segment `segment`, decoded, parsed as the field `field`, or
    /// `None` after recording the failure.
    pub fn segment<T: FromStr>(
        &mut self,
        field: &'static str,
        segment: RouteSegment<'_>,
    ) -> Option<T> {
        self.field(field, &segment.decoded())
    }

    /// Every remaining path segment starting at `from_index`, decoded and
    /// parsed as `T` into a `Vec<T>` for a `:..name` catch-all parameter.
    pub fn catch_all<T: FromStr>(
        &mut self,
        field: &'static str,
        from_index: usize,
    ) -> Option<Vec<T>> {
        let mut out = Vec::new();
        for seg in self.path.segments().skip(from_index) {
            out.push(self.segment::<T>(field, seg)?);
        }
        Some(out)
    }

    /// The decoded `value` parsed as the field `field`, or `None` after
    /// recording the failure.
    fn field<T: FromStr>(&mut self, field: &'static str, value: &str) -> Option<T> {
        let parsed = value.parse::<T>().ok();
        if parsed.is_none() {
            self.first_failure
                .get_or_insert_with(|| ParseFailure::Param {
                    field,
                    segment: value.to_owned(),
                });
        }
        parsed
    }

    /// The first value of the query key `key` parsed as the field `field`:
    /// `Some(None)` without the key, `None` after recording a value that did
    /// not parse.
    pub fn query_optional<T: FromStr>(
        &mut self,
        field: &'static str,
        key: &str,
    ) -> Option<Option<T>> {
        let value = self
            .path
            .query()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, value)| value);
        match value {
            None => Some(None),
            Some(value) => self.field(field, &value).map(Some),
        }
    }

    /// Every value of the query key `key`, in order, parsed as the field
    /// `field`; `None` after recording the first that did not parse.
    pub fn query_repeated<T: FromStr>(&mut self, field: &'static str, key: &str) -> Option<Vec<T>> {
        let mut out = Vec::new();
        for (candidate, value) in self.path.query() {
            if candidate == key {
                out.push(self.field(field, &value)?);
            }
        }
        Some(out)
    }

    /// The first value of the query key `key` parsed as the field `field`,
    /// or `T::default()` without the key; `None` after recording a value that
    /// did not parse.
    pub fn query_defaulted<T: FromStr + Default>(
        &mut self,
        field: &'static str,
        key: &str,
    ) -> Option<T> {
        self.query_optional(field, key)
            .map(Option::unwrap_or_default)
    }

    /// The child of the `#[nest]` variant whose marker is `M`, read from
    /// `suffix`, for a prefix that matched: `None` when the child matches
    /// nothing, which lets the next candidate try, or after recording the
    /// child's first failure that is not a miss.
    pub fn nested<R: Nest<M>, M>(&mut self, suffix: RoutePathRef<'_>) -> Option<Nested<R::Child>> {
        match <R::Child as Routable>::__from_ref(suffix) {
            Ok(child) => Some(Nested::new(child)),
            Err(ParseFailure::NoMatch) => None,
            Err(failure) => {
                self.first_failure.get_or_insert(failure);
                None
            }
        }
    }

    /// Why no candidate matched: the first failure recorded in a candidate
    /// whose literals matched, else `NoMatch`.
    #[must_use]
    pub fn finish(self) -> ParseFailure {
        self.first_failure.unwrap_or(ParseFailure::NoMatch)
    }
}

/// The child of one `#[nest]` variant of a route type, keyed by the
/// variant's marker `M`, a zero-sized type the derive declares per variant
/// (ADR-0443 §1).
///
/// The key is the variant, not the child type: two variants that nest one
/// child type under two prefixes give two impls for two markers, where an
/// impl keyed by the child would be written twice.
pub trait Nest<M>: Routable {
    /// The child route type.
    type Child: Routable;

    /// The child, when `self` is this variant.
    fn child(&self) -> Option<&Self::Child>;

    /// This variant with `child` in place of its child and the same prefix
    /// parameters, when `self` is this variant.
    fn with_child(&self, child: Self::Child) -> Option<Self>;

    /// Whether `self` and `other` are both this variant with equal prefix
    /// parameters, by their `==`.
    fn same_prefix(&self, other: &Self) -> bool;

    /// The branch the child is of, for a `#[nest("/prefix", branches)]` variant
    /// when `self` is this one.
    fn branch(&self) -> Option<usize> {
        None
    }
}

/// A child route type whose variants are all `#[nest]`: what
/// `#[nest("/prefix", branches)]` over it keeps a stack per variant of
/// (ADR-0443 §4). The derive implements it for such a type and for no other.
#[diagnostic::on_unimplemented(
    message = "`{Self}` has a branch that is not a `#[nest]` variant",
    label = "every variant of the child of `#[nest(\"/prefix\", branches)]` is a `#[nest]`"
)]
pub trait Branched: Routable {
    /// Which variant this value is, in declaration order.
    fn branch(&self) -> usize;
}

/// The `#[nest]` variant a route value is, for code that holds the value
/// and not the variant's marker: `Routable::__nest_site`.
pub struct NestSite<R: Routable> {
    variant: Discriminant<R>,
    name: &'static str,
    child: TypeId,
    child_name: &'static str,
    /// The child, for the runs below this one.
    child_value: fn(&R) -> Option<&dyn NestedValue>,
    /// The branch the child is of, for a variant that keeps a stack per
    /// branch.
    branch: fn(&R) -> Option<usize>,
    same_prefix: fn(&R, &R) -> bool,
    /// Builds the level an `Outlet` of the child type reaches a run of this
    /// variant through (ADR-0443 §2).
    level: MakeLevel<R>,
    /// Builds a shell under the scopes its `Outlet` and a `Router::<C>::of`
    /// below it read, `C` being the child type.
    scope: ShellScope,
}

impl<R: Routable> NestSite<R> {
    /// The site of `route`, the variant named `name` whose marker is `M`.
    #[must_use]
    pub fn of<M: 'static>(route: &R, name: &'static str) -> Self
    where
        R: Nest<M>,
    {
        Self {
            variant: std::mem::discriminant(route),
            name,
            child: TypeId::of::<<R as Nest<M>>::Child>(),
            child_name: std::any::type_name::<<R as Nest<M>>::Child>(),
            child_value: |route| {
                <R as Nest<M>>::child(route).map(|child| child as &dyn NestedValue)
            },
            branch: <R as Nest<M>>::branch,
            same_prefix: <R as Nest<M>>::same_prefix,
            level: super::run::nest_level::<R, M>,
            scope: super::run::scope_shell::<<R as Nest<M>>::Child>,
        }
    }

    /// The variant, compared by its discriminant.
    #[must_use]
    pub fn variant(&self) -> Discriminant<R> {
        self.variant
    }

    /// The variant's name, for a report.
    #[must_use]
    pub fn variant_name(&self) -> &'static str {
        self.name
    }

    /// The child route type.
    #[must_use]
    pub fn child_type(&self) -> TypeId {
        self.child
    }

    /// The child route type's name, for a report.
    #[must_use]
    pub fn child_type_name(&self) -> &'static str {
        self.child_name
    }

    /// Whether `a` and `b` are both this site's variant with equal prefix
    /// parameters, by their `==`.
    #[must_use]
    pub fn same_prefix(&self, a: &R, b: &R) -> bool {
        (self.same_prefix)(a, b)
    }

    /// The child of `route`, when `route` is this site's variant.
    pub(super) fn child<'a>(&self, route: &'a R) -> Option<&'a dyn NestedValue> {
        (self.child_value)(route)
    }

    /// The branch the child of `route` is of, when this variant keeps a stack
    /// per branch and `route` is it.
    pub(super) fn branch(&self, route: &R) -> Option<usize> {
        (self.branch)(route)
    }

    /// The level a run of this variant, whose own level is `host`, is read,
    /// edited and placed through, its shell being built from `shell`.
    pub(super) fn level(
        &self,
        host: Rc<dyn LevelHost<R>>,
        run: RunKey,
        shell: Rc<ShellRoute>,
    ) -> Rc<dyn Any> {
        (self.level)(host, run, shell)
    }

    /// What builds a shell of this variant under its scopes.
    pub(super) fn scope(&self) -> ShellScope {
        self.scope
    }
}

impl<R: Routable> std::fmt::Debug for NestSite<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NestSite")
            .field("variant", &self.name)
            .field("child", &self.child_name)
            .finish_non_exhaustive()
    }
}

/// Compiles only when `T` can fill a route segment; the derive calls it with
/// each field's span, so a missing bound is reported on the field.
#[inline]
pub fn assert_segment<T: FromStr + Display>() {}

/// Compiles only when `T` can fill a `#[query]` field that is neither
/// `Option` nor `Vec`, which takes its default without the key.
#[inline]
pub fn assert_query_defaulted<T: FromStr + Display + Default>() {}

/// `child` as the field of the `#[nest]` variant whose marker is `M`.
///
/// The derive reaches the child type through `R: Nest<M>` here and in
/// [`child_path`] and [`Matcher::nested`], never by its spelling, so a child
/// type that is not `Routable` is reported once, by the bound of
/// [`Nest::Child`] on the variant's field.
#[inline]
#[must_use]
pub fn nested<R: Nest<M>, M>(child: R::Child) -> Nested<R::Child> {
    Nested::new(child)
}

/// The path of the child of the `#[nest]` variant whose marker is `M`.
#[inline]
#[must_use]
pub fn child_path<R: Nest<M>, M>(child: &R::Child) -> RoutePath {
    child.to_path()
}

/// What the page of the child of the `#[nest]` variant whose marker is `M`
/// returns.
#[inline]
#[must_use]
pub fn child_result_type<R: Nest<M>, M>(child: &R::Child) -> ResultType {
    child.result_type()
}

/// Whether two values of a `#[nest]` prefix's parameter are one, so that their
/// locations are in one run.
///
/// `Eq`, since a run is an equivalence class: a value that is not equal to
/// itself would leave the run it is in.
///
/// ```compile_fail,E0277
/// use flui_widgets::{Nested, Routable};
///
/// #[derive(Routable, Clone, PartialEq)]
/// enum MapRoute {
///     #[nest("/zoom/:zoom")]
///     At { zoom: f64, route: Nested<PlaceRoute> },
/// }
///
/// #[derive(Routable, Clone, PartialEq)]
/// enum PlaceRoute {
///     #[route("/")]
///     Index,
/// }
/// ```
#[inline]
#[must_use]
pub fn same_param<P: Eq>(own: &P, theirs: &P) -> bool {
    own == theirs
}

/// Whether the child of the `#[nest]` variant whose marker is `M` is a root route.
#[inline]
#[must_use]
pub fn child_is_root<R: Nest<M>, M>(child: &R::Child) -> bool {
    child.__is_root_route()
}

/// Whether two values of the child of the `#[nest]` variant whose marker is `M`
/// address the same page.
#[inline]
#[must_use]
pub fn child_same_page<R: Nest<M>, M>(a: &R::Child, b: &R::Child) -> bool {
    a.__same_page(b)
}

/// Whether the child of the `#[nest]` variant whose marker is `M` walks
/// canonical paths in [`Routable::back_stack`].
#[inline]
#[must_use]
pub fn child_back_stack_canonical<R: Nest<M>, M>() -> bool {
    R::Child::__back_stack_canonical()
}

/// Whether the child of the `#[nest]` variant whose marker is `M` matched a
/// `:..name` catch-all route.
#[inline]
#[must_use]
pub fn child_is_catch_all<R: Nest<M>, M>(child: &R::Child) -> bool {
    child.__is_catch_all()
}
