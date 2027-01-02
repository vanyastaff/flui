//! [`Theme`] — publishes [`ThemeData`] to a subtree via FLUI's
//! inherited-data mechanism.
//!
//! Implements `flui-widgets`' [`InheritedTheme`] trait and records itself
//! through [`InheritedThemeCapture`] so popups opened via
//! [`PageHandle::push_popup`](flui_sdk::widgets::PageHandle::push_popup)
//! inherit local `Theme` overrides across overlay boundaries.

use std::rc::Rc;

use flui_sdk::foundation::CreationSite;
use flui_sdk::view::prelude::*;
use flui_sdk::view::{
    BoxedView, FieldMask, Fields, InheritedView, Observable, impl_inherited_view,
};
use flui_sdk::widgets::{
    DefaultFocusRingStyle, DefaultSelectionStyle, InheritedTheme, InheritedThemeCapture,
};

use crate::theme_data::ThemeData;

/// Provides [`ThemeData`] to its subtree via FLUI's inherited-data mechanism.
///
/// Place a `Theme` near the root of the application subtree to supply a
/// consistent Material visual identity. Any descendant reads the current
/// theme with [`Theme::of`] / [`Theme::maybe_of`].
///
/// # Example
///
/// ```rust
/// use flui_material::{Theme, ThemeData};
/// use flui_sdk::widgets::SizedBox;
///
/// let _themed = Theme::new(ThemeData::dark(), SizedBox::shrink());
/// ```
#[derive(Clone)]
pub struct Theme {
    /// The style data this node provides to descendants, shared: a
    /// `ThemeData` holds every component theme, and every [`Theme::of`] hands out this
    /// allocation instead of a copy.
    data: Rc<ThemeData>,
    /// The single child subtree this node wraps.
    child: BoxedView,
    site: CreationSite,
}

impl Theme {
    /// Wrap `child` in a `Theme` that provides `data` to all descendants,
    /// `data.focus_ring` to their focus rings as the inherited
    /// [`DefaultFocusRingStyle`], and `data.selection` to selection areas and
    /// text fields as the inherited [`DefaultSelectionStyle`].
    ///
    /// `data` is a `ThemeData` or an `Rc<ThemeData>` already shared, such as
    /// one [`Theme::of`] returned.
    #[must_use]
    #[track_caller]
    pub fn new(data: impl Into<Rc<ThemeData>>, child: impl IntoView) -> Self {
        let data: Rc<ThemeData> = data.into();
        let (focus_ring, selection) = (data.focus_ring, data.selection);
        let captured = InheritedThemeCapture::new::<Self, ThemeData>(
            Rc::clone(&data),
            |data, _ctx, child| Theme::new(Rc::clone(data), child).boxed(),
            DefaultFocusRingStyle::new(focus_ring, DefaultSelectionStyle::new(selection, child)),
        );
        Self {
            data,
            child: captured.boxed(),
            site: CreationSite::here(),
        }
    }

    /// Access the [`ThemeData`] from the nearest ancestor [`Theme`],
    /// registering a dependency so this element rebuilds when the theme
    /// changes.
    ///
    /// The data comes back shared, not copied; its fields read through the
    /// `Rc` (`Theme::of(ctx).color_scheme.primary`).
    ///
    /// # Panics
    ///
    /// Panics if there is no [`Theme`] ancestor. Use
    /// [`maybe_of`](Self::maybe_of) for a non-panicking variant.
    ///
    /// This crate has no `ThemeData::fallback` (every FLUI app is expected to
    /// wrap its tree in a `Theme`, so a themeless default has no consumer
    /// yet), so the missing-ancestor case panics — surfacing the mistake
    /// loudly during development.
    #[must_use]
    pub fn of(ctx: &dyn BuildContext) -> Rc<ThemeData> {
        Self::maybe_of(ctx).expect(
            "Theme::of called with no Theme ancestor in the tree — wrap the subtree in a \
             Theme, or use Theme::maybe_of with a caller-chosen default",
        )
    }

    /// Look up the nearest ancestor [`Theme`]'s data, registering a
    /// dependency. Returns `None` if there is no [`Theme`] ancestor.
    ///
    /// Flutter's `Theme` has no `maybeOf` — its `Theme.of` never returns
    /// `null` (see [`of`](Self::of)'s doc comment on the fallback it uses
    /// instead), so there is no method to port here. `maybe_of` is this
    /// crate's own non-panicking counterpart to [`of`](Self::of)'s panicking
    /// behavior, not a parity port.
    #[must_use]
    pub fn maybe_of(ctx: &dyn BuildContext) -> Option<Rc<ThemeData>> {
        ctx.depend_on::<Self, _>(|t| Rc::clone(&t.data))
    }

    /// Depend on the `ThemeData` fields that `f` reads (issue #1090): each
    /// [`Fields::get`] with a `ThemeData::FIELD_*` constant (one per field,
    /// from `#[derive(Observable)]`) names its field, and this element
    /// rebuilds only when one of those changes. `Theme::of` stays the
    /// whole-theme dependency. `None` without a `Theme` ancestor.
    pub fn depend_on_fields<R>(
        ctx: &dyn BuildContext,
        f: impl FnOnce(&Fields<'_, ThemeData>) -> R,
    ) -> Option<R> {
        ctx.depend_on_fields::<Self, _>(f)
    }

    /// [`Self::depend_on_fields`], panicking with [`Self::of`]'s message when no [`Theme`]
    /// ancestor wraps the subtree.
    pub(crate) fn of_fields<R>(
        ctx: &dyn BuildContext,
        f: impl FnOnce(&Fields<'_, ThemeData>) -> R,
    ) -> R {
        Self::depend_on_fields(ctx, f).expect(
            "Theme::of called with no Theme ancestor in the tree — wrap the subtree in a \
             Theme, or use Theme::maybe_of with a caller-chosen default",
        )
    }

    /// The color scheme, depending on `color_scheme` only.
    #[must_use]
    pub fn color_scheme_of(ctx: &dyn BuildContext) -> Option<crate::color_scheme::ColorScheme> {
        ctx.depend_on_field::<Self, _, _>(ThemeData::FIELD_COLOR_SCHEME, |scheme| *scheme)
    }

    /// The text theme, depending on `text_theme` only.
    #[must_use]
    pub fn text_theme_of(ctx: &dyn BuildContext) -> Option<crate::text_theme::TextTheme> {
        ctx.depend_on_field::<Self, _, _>(ThemeData::FIELD_TEXT_THEME, Clone::clone)
    }
}

impl std::fmt::Debug for Theme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Theme")
            .field("data", &self.data)
            .finish_non_exhaustive()
    }
}

impl InheritedView for Theme {
    type Data = ThemeData;

    fn data(&self) -> &Self::Data {
        &self.data
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        // Rebuild descendants whenever any style field changes. The same
        // shared data handed down again changed nothing.
        !Rc::ptr_eq(&self.data, &old.data) && *self.data != *old.data
    }

    fn changed_fields(&self, old: &Self) -> FieldMask<ThemeData> {
        if Rc::ptr_eq(&self.data, &old.data) {
            return FieldMask::NONE;
        }
        self.data.changed_fields(&old.data)
    }
}

impl_inherited_view!(Theme, site = site);

impl InheritedTheme for Theme {
    fn wrap(&self, _ctx: &dyn BuildContext, child: BoxedView) -> BoxedView {
        Theme::new(Rc::clone(&self.data), child).boxed()
    }
}

/// A [`Theme`] that animates to each new [`ThemeData`].
///
/// The colour scheme and text theme interpolate; component themes switch
/// half way. A change mid-flight starts from the theme shown. Under reduced
/// motion the new theme applies on the next frame.
///
/// ```
/// use flui_material::{AnimatedTheme, ThemeData};
/// use flui_sdk::widgets::{MotionBuilder, SizedBox};
/// use std::time::Duration;
///
/// let themed = AnimatedTheme::new(ThemeData::dark(), SizedBox::shrink())
///     .duration(Duration::from_millis(300));
/// # let _ = themed;
/// ```
#[derive(Clone, StatelessView)]
pub struct AnimatedTheme {
    data: Rc<ThemeData>,
    motion: flui_sdk::animation::MotionSpec,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl AnimatedTheme {
    /// Publish `data` to `child`, animating later changes with the default
    /// motion.
    ///
    /// `data` is a `ThemeData` or an `Rc<ThemeData>` already shared: the
    /// theme at rest reaches the [`Theme`] below by reference count.
    #[track_caller]
    pub fn new(data: impl Into<Rc<ThemeData>>, child: impl IntoView) -> Self {
        Self {
            data: data.into(),
            motion: flui_sdk::animation::MotionSpec::default(),
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }
}

impl flui_sdk::widgets::MotionBuilder for AnimatedTheme {
    fn motion_mut(&mut self) -> &mut flui_sdk::animation::MotionSpec {
        &mut self.motion
    }
}

impl std::fmt::Debug for AnimatedTheme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimatedTheme")
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

impl StatelessView for AnimatedTheme {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        use flui_sdk::widgets::MotionBuilder;
        let child = self.child.clone();
        flui_sdk::widgets::AnimatedLerp::new(Rc::clone(&self.data), move |data: &Rc<ThemeData>| {
            Theme::new(Rc::clone(data), child.clone())
        })
        .motion(self.motion.clone())
    }
}
