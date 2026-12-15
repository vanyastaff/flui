//! [`Nested`]: the field that marks a `#[nest]` variant's child route.

use std::ops::Deref;

use super::routable::Routable;

/// The child route of a `#[nest]` variant (ADR-0443 §1).
///
/// A `#[nest("/prefix")]` variant holds exactly one `Nested<C>` field, and
/// `C`'s locations sit below the prefix: the parent prints the prefix and
/// joins the child's path, and parses a location under the prefix by handing
/// the rest of it, with the query, to `C`. The field type is the mark: a
/// variant names its child by type, not by an attribute.
///
/// ```
/// use flui_widgets::{Nested, Routable};
///
/// #[derive(Routable, Debug, Clone, PartialEq)]
/// enum AppRoute {
///     #[route("/")]
///     Home,
///     #[nest("/settings")]
///     Settings(Nested<SettingsRoute>),
/// }
///
/// #[derive(Routable, Debug, Clone, PartialEq)]
/// enum SettingsRoute {
///     #[route("/")]
///     Index,
///     #[route("/privacy")]
///     Privacy,
/// }
///
/// let privacy = AppRoute::from(SettingsRoute::Privacy);
/// assert_eq!(privacy.to_path().as_str(), "/settings/privacy");
/// assert_eq!(AppRoute::parse("/settings/privacy"), Ok(privacy));
/// assert_eq!(
///     AppRoute::parse("/settings"),
///     Ok(AppRoute::Settings(Nested::new(SettingsRoute::Index)))
/// );
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Nested<C>(C);

impl<C: Routable> Nested<C> {
    /// `child` as a `#[nest]` variant's field.
    #[must_use]
    pub fn new(child: C) -> Self {
        Self(child)
    }

    /// The child route.
    #[must_use]
    pub fn into_inner(self) -> C {
        self.0
    }
}

impl<C> Deref for Nested<C> {
    type Target = C;

    fn deref(&self) -> &C {
        &self.0
    }
}
