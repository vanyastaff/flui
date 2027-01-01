//! [`Directionality`] — the ambient text/layout direction for a subtree.

use flui_foundation::geometry::Axis;
use flui_foundation::{CreationSite, TextDirection};
use flui_painting::typography::TextLanguage;
use flui_rendering::constraints::AxisDirection;
use flui_view::prelude::*;
use flui_view::{BoxedView, FieldMask, InheritedView, impl_inherited_view};

use super::localizations::Localizations;

/// Provides a [`TextDirection`] to its subtree via FLUI's inherited-data
/// mechanism.
///
/// Descendants that need to mirror layout or convert a physical gesture
/// delta into a logical one (e.g. `Navigator`'s edge-swipe back gesture) read
/// the ambient direction with [`Directionality::of`]/[`Directionality::maybe_of`]
/// instead of hard-coding [`TextDirection::Ltr`].
///
/// The one a [`Localizations`] puts under itself carries the language of its locale too, for the texts
/// below to read both of one ancestor; a node an application makes names no language.
#[derive(Clone)]
pub struct Directionality {
    /// What this node provides to descendants.
    reading: Reading,
    /// The single child subtree this node wraps.
    child: BoxedView,
    site: CreationSite,
}

/// How the text under a [`Directionality`] is read: each is a field of its own, so a dependent
/// that reads the direction is not rebuilt by the language.
#[derive(Debug, Clone, Copy, PartialEq, Observable)]
pub struct Reading {
    /// The direction the node provides to descendants.
    direction: TextDirection,
    /// The language of the `Localizations` the node stands right under; any other names none.
    language: Option<TextLanguage>,
}

impl Reading {
    /// The direction the node provides to descendants.
    #[must_use]
    pub fn direction(&self) -> TextDirection {
        self.direction
    }
}

impl Directionality {
    /// Wrap `child` in a `Directionality` that provides `direction` to all
    /// descendants.
    #[must_use]
    #[track_caller]
    pub fn new(direction: TextDirection, child: impl IntoView) -> Self {
        Self {
            reading: Reading {
                direction,
                language: None,
            },
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// This node, right under the `Localizations` of a locale whose texts are in `language`.
    pub(super) fn with_language(mut self, language: Option<TextLanguage>) -> Self {
        self.reading.language = language;
        self
    }

    /// Access the [`TextDirection`] from the nearest ancestor
    /// [`Directionality`], registering a dependency so this element rebuilds
    /// when the direction changes.
    ///
    /// # Panics
    ///
    /// Panics if there is no `Directionality` ancestor. Use
    /// [`maybe_of`](Self::maybe_of) for a non-panicking variant.
    #[must_use]
    pub fn of(ctx: &dyn BuildContext) -> TextDirection {
        Self::maybe_of(ctx).expect(
            "BUG: Directionality::of called with no Directionality ancestor in the tree — \
             wrap the subtree in a Directionality (Localizations does this automatically), \
             or use Directionality::maybe_of with a caller-chosen default",
        )
    }

    /// Look up the nearest ancestor [`Directionality`]'s direction,
    /// registering a dependency. Returns `None` if there is no
    /// `Directionality` ancestor.
    #[must_use]
    pub fn maybe_of(ctx: &dyn BuildContext) -> Option<TextDirection> {
        ctx.depend_on_field::<Self, _, _>(Reading::FIELD_DIRECTION, |direction| *direction)
    }

    /// The ambient direction for a render view's configuration, read from
    /// `create_render_object`/`update_render_object` through
    /// [`RenderObjectContext::depend_on`](flui_view::RenderObjectContext::depend_on)
    /// so the render object is reconfigured when the direction changes.
    ///
    /// [`TextDirection::Ltr`] with no `Directionality` ancestor, matching
    /// [`maybe_of`](Self::maybe_of)'s callers.
    ///
    /// Both hooks have to read it: no `update_render_object` follows the
    /// creation, and a creation that does not read the direction leaves the
    /// element with no dependency on it.
    #[must_use]
    pub(crate) fn of_render_object(ctx: &flui_view::RenderObjectContext<'_>) -> TextDirection {
        ctx.depend_on_field::<Self, _, _>(Reading::FIELD_DIRECTION, |direction| *direction)
            .unwrap_or(TextDirection::Ltr)
    }

    /// The ambient language of a text, for a render view's configuration, by the rules of
    /// [`of_render_object`](Self::of_render_object): that of the nearest [`Localizations`].
    ///
    /// A text reads its direction here too, so the two are one dependency. Only under a
    /// `Directionality` an application placed does it depend on the `Localizations` as well.
    #[must_use]
    pub(crate) fn language_of_render_object(
        ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Option<TextLanguage> {
        ctx.depend_on_field::<Self, _, _>(Reading::FIELD_LANGUAGE, |language| *language)
            .flatten()
            .or_else(|| Localizations::language_of_render_object(ctx))
    }

    /// [`of_render_object`](Self::of_render_object) and
    /// [`language_of_render_object`](Self::language_of_render_object) in one lookup, for a text that
    /// takes both: every text of a page asks, and a lookup is the larger part of what it costs.
    #[must_use]
    pub(crate) fn reading_of_render_object(
        ctx: &flui_view::RenderObjectContext<'_>,
    ) -> (TextDirection, Option<TextLanguage>) {
        let (direction, language) = ctx
            .depend_on_fields::<Self, _>(|reading| {
                (
                    *reading.get(Reading::FIELD_DIRECTION),
                    *reading.get(Reading::FIELD_LANGUAGE),
                )
            })
            .unwrap_or((TextDirection::Ltr, None));
        let language = language.or_else(|| Localizations::language_of_render_object(ctx));
        (direction, language)
    }

    /// `alignment` resolved to a physical one for a render view's configuration:
    /// an absolute alignment as it is, a directional one against
    /// [`of_render_object`](Self::of_render_object), which only then takes the
    /// `Directionality` dependency.
    #[must_use]
    pub(crate) fn resolve_alignment(
        ctx: &flui_view::RenderObjectContext<'_>,
        alignment: flui_painting::AlignmentGeometry,
    ) -> flui_painting::Alignment {
        resolve_alignment(alignment, || Self::of_render_object(ctx))
    }
}

impl std::fmt::Debug for Directionality {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Directionality")
            .field("direction", &self.reading.direction())
            .finish_non_exhaustive()
    }
}

impl InheritedView for Directionality {
    type Data = Reading;

    fn data(&self) -> &Self::Data {
        &self.reading
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        !self.changed_fields(old).is_empty()
    }

    fn changed_fields(&self, old: &Self) -> FieldMask<Reading> {
        self.reading.changed_fields(&old.reading)
    }
}

impl_inherited_view!(Directionality, site = site);

/// Resolves an [`AxisDirection`] from a layout/scroll `axis`, its `reverse`
/// flag, and the ambient [`Directionality`].
/// Only `Axis::Horizontal` consults `Directionality` (defaulting to `Ltr`
/// with no ancestor, matching every other FLUI widget that reads it) — a
/// vertical caller never registers a dependency on it, so a `Directionality`
/// change never forces an unrelated rebuild. `Axis::Vertical` picks
/// `TopToBottom`/`BottomToTop` from `reverse` alone. `reverse` flips either
/// axis's base direction to its opposite.
///
/// Shared by every FLUI scroll view that needs this exact rule:
/// [`CustomScrollView`](crate::CustomScrollView), [`GridView`](crate::GridView),
/// [`ListView`](crate::ListView), [`PageView`](crate::PageView), and
/// [`SingleChildScrollView`](crate::SingleChildScrollView). [`ListBody`](crate::ListBody)
/// and the viewports' cross axis share its horizontal arm, the reading-direction
/// rule, from their render views.
#[must_use]
pub(crate) fn axis_direction_from_axis_reverse_and_directionality(
    ctx: &dyn BuildContext,
    axis: Axis,
    reverse: bool,
) -> AxisDirection {
    match axis {
        Axis::Horizontal => {
            let text_direction = Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr);
            resolve_horizontal_axis_direction(text_direction, reverse)
        }
        Axis::Vertical => AxisDirection::from_axis(Axis::Vertical, reverse),
    }
}

/// The pure `text_direction` + `reverse` -> `AxisDirection` rule for the
/// horizontal branch of [`axis_direction_from_axis_reverse_and_directionality`],
/// split out so it is unit-testable without a [`BuildContext`] and shared with
/// the render views that read the direction themselves.
#[must_use]
pub(crate) fn resolve_horizontal_axis_direction(
    text_direction: TextDirection,
    reverse: bool,
) -> AxisDirection {
    let base = if text_direction.is_rtl() {
        AxisDirection::RightToLeft
    } else {
        AxisDirection::LeftToRight
    };
    if reverse { base.opposite() } else { base }
}

/// Resolve `alignment` to a physical [`Alignment`](flui_painting::Alignment):
/// an absolute geometry is already physical and never calls `text_direction`,
/// so a caller that reads the direction through it registers no dependency for
/// an absolute alignment; a directional one mirrors under right-to-left text.
pub(crate) fn resolve_alignment(
    alignment: flui_painting::AlignmentGeometry,
    text_direction: impl FnOnce() -> TextDirection,
) -> flui_painting::Alignment {
    match alignment {
        flui_painting::AlignmentGeometry::Absolute(alignment) => alignment,
        flui_painting::AlignmentGeometry::Directional(directional) => {
            directional.resolve(text_direction())
        }
    }
}
