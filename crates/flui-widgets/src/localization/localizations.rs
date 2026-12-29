//! [`Localizations`] — resolves a [`Locale`] into localized resources and
//! publishes both to the subtree.
//!
//! ## Sync-only v1 (current limits)
//!
//! - **No async delegate loading.** FLUI's [`LocalizationsDelegate::load`] is
//!   synchronous, so resources are always available the instant
//!   `Localizations` is mounted — there is no "not yet loaded" state to
//!   model, and no first-frame deferral. A one-shot async delegate seam
//!   (following the `RebuildHandle`/image-bridge precedent, ADR-0018) is a
//!   named follow-up, not implemented here.
//! - **Coarse, locale-keyed rebuild.** Every dependent rebuilds whenever the
//!   resources are reloaded — not a per-resource diff. Resources are a pure
//!   synchronous function of `locale` alone (delegates are fixed at
//!   construction, no reload hook — see [`LocalizationsDelegate`]), so
//!   `update_should_notify` compares `locale`, which is exactly the reload
//!   signal for this simplified model. Do not "optimize" this into a per-key
//!   diff; it would change observable rebuild behavior.

use std::any::{Any, TypeId};
use std::fmt;
use std::rc::Rc;

use rustc_hash::FxHashMap;

use flui_foundation::CreationSite;
use flui_painting::typography::TextLanguage;
use flui_platform::Locale;
use flui_view::prelude::*;
use flui_view::{BoxedView, InheritedView, impl_inherited_view};

use super::directionality::Directionality;
use super::widgets_localizations::{DefaultWidgetsLocalizations, WidgetsLocalizations};
use crate::Semantics;

/// A factory for a set of localized resources of type
/// [`Resources`](Self::Resources), loaded synchronously by a
/// [`Localizations`] widget.
///
/// Loading is synchronous — see the module docs for the full list of
/// sync-only-v1 limits.
pub trait LocalizationsDelegate: fmt::Debug {
    /// The localized-resource type this delegate produces. Retrieved later
    /// with `Localizations::of::<Self::Resources>`.
    type Resources: 'static;

    /// Whether this delegate can produce resources for `locale`.
    fn is_supported(&self, locale: &Locale) -> bool;

    /// Produce the resources for `locale`. Only called when
    /// [`is_supported`](Self::is_supported) returned `true`.
    fn load(&self, locale: &Locale) -> Self::Resources;
}

/// Object-safe erasure of [`LocalizationsDelegate`], implemented for every
/// delegate via the blanket impl below. Confines the delegate's associated
/// `Resources` type behind a `TypeId` + `Rc<dyn Any>` pair so
/// heterogeneous delegates can share one `Vec` — see
/// [`BoxedLocalizationsDelegate`].
trait ErasedLocalizationsDelegate: fmt::Debug {
    fn resource_type_id(&self) -> TypeId;
    fn is_supported(&self, locale: &Locale) -> bool;
    fn load(&self, locale: &Locale) -> Rc<dyn Any>;
}

impl<D> ErasedLocalizationsDelegate for D
where
    D: LocalizationsDelegate + 'static,
{
    fn resource_type_id(&self) -> TypeId {
        TypeId::of::<D::Resources>()
    }

    fn is_supported(&self, locale: &Locale) -> bool {
        LocalizationsDelegate::is_supported(self, locale)
    }

    fn load(&self, locale: &Locale) -> Rc<dyn Any> {
        Rc::new(LocalizationsDelegate::load(self, locale))
    }
}

/// A type-erased, cheaply-`Clone`-able [`LocalizationsDelegate`], ready to
/// sit in a [`Localizations::new`] delegate list alongside delegates that
/// produce unrelated resource types.
#[derive(Clone)]
pub struct BoxedLocalizationsDelegate(Rc<dyn ErasedLocalizationsDelegate>);

impl BoxedLocalizationsDelegate {
    /// Erase `delegate` for storage in a [`Localizations`] delegate list.
    #[must_use]
    pub fn new<D>(delegate: D) -> Self
    where
        D: LocalizationsDelegate + 'static,
    {
        Self(Rc::new(delegate))
    }
}

impl<D> From<D> for BoxedLocalizationsDelegate
where
    D: LocalizationsDelegate + 'static,
{
    fn from(delegate: D) -> Self {
        Self::new(delegate)
    }
}

impl fmt::Debug for BoxedLocalizationsDelegate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

/// A boxed [`WidgetsLocalizations`] trait object, `Sized` so it can be a
/// [`LocalizationsDelegate::Resources`] and stored in the `Localizations`
/// resource map. `Deref`s to the trait, so callers read it like the
/// underlying resource (`BoxedWidgetsLocalizations::of(ctx).text_direction()`).
#[derive(Debug)]
pub struct BoxedWidgetsLocalizations(Box<dyn WidgetsLocalizations>);

impl BoxedWidgetsLocalizations {
    /// Box `resources` for storage in a [`Localizations`] resource map.
    #[must_use]
    pub fn new(resources: impl WidgetsLocalizations + 'static) -> Self {
        Self(Box::new(resources))
    }

    /// The [`WidgetsLocalizations`] resource from the nearest ancestor
    /// [`Localizations`], registering a dependency.
    ///
    /// # Panics
    ///
    /// Panics if there is no `Localizations` ancestor providing this
    /// resource — impossible after mount once an app roots itself under a
    /// `Localizations` with a widgets-localizations delegate (see
    /// [`Localizations::new`]'s invariant). Use
    /// [`maybe_of`](Self::maybe_of) for a non-panicking variant.
    #[must_use]
    pub fn of(ctx: &dyn BuildContext) -> Rc<Self> {
        Localizations::of::<Self>(ctx)
    }

    /// Look up the [`WidgetsLocalizations`] resource from the nearest
    /// ancestor [`Localizations`], registering a dependency. Returns `None`
    /// if there is no `Localizations` ancestor, or none of its delegates
    /// produce this resource type.
    #[must_use]
    pub fn maybe_of(ctx: &dyn BuildContext) -> Option<Rc<Self>> {
        Localizations::maybe_of::<Self>(ctx)
    }
}

impl std::ops::Deref for BoxedWidgetsLocalizations {
    type Target = dyn WidgetsLocalizations;

    fn deref(&self) -> &Self::Target {
        &*self.0
    }
}

/// A [`LocalizationsDelegate`] that always resolves to
/// [`DefaultWidgetsLocalizations`] (US English, LTR), regardless of the
/// requested locale.
#[derive(Debug, Clone, Copy, Default)]
pub struct DefaultWidgetsLocalizationsDelegate;

impl LocalizationsDelegate for DefaultWidgetsLocalizationsDelegate {
    type Resources = BoxedWidgetsLocalizations;

    fn is_supported(&self, _locale: &Locale) -> bool {
        true
    }

    fn load(&self, _locale: &Locale) -> Self::Resources {
        BoxedWidgetsLocalizations::new(DefaultWidgetsLocalizations)
    }
}

/// The resolved, immutable snapshot a [`LocalizationsScope`] publishes:
/// the locale it was resolved for, and every delegate's loaded resources
/// keyed by resource type. Cheap to `Clone` (two `Rc`/`String` clones).
#[derive(Clone)]
struct LocalizationsSnapshot {
    locale: Locale,
    /// The locale as a text names it, parsed here once for every text below.
    language: Option<TextLanguage>,
    resources: Rc<FxHashMap<TypeId, Rc<dyn Any>>>,
}

/// Private inherited scope publishing the resolved [`LocalizationsSnapshot`]
/// to descendants. Never constructed directly — [`Localizations::build`]
/// is the sole producer.
#[derive(Clone)]
struct LocalizationsScope {
    snapshot: LocalizationsSnapshot,
    child: BoxedView,
}

impl InheritedView for LocalizationsScope {
    type Data = LocalizationsSnapshot;

    fn data(&self) -> &Self::Data {
        &self.snapshot
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.snapshot.locale != old.snapshot.locale
    }
}

impl_inherited_view!(LocalizationsScope);

/// Defines the [`Locale`] for its `child` and the localized resources the
/// child depends on, resolving them synchronously at build time.
///
/// Descendants read the resolved locale with [`Localizations::locale_of`],
/// and a delegate's resources with [`Localizations::of`] (typically via a
/// resource-specific convenience wrapper, e.g.
/// [`BoxedWidgetsLocalizations::of`]).
///
/// Every text and field below is drawn in the locale's language, which picks the forms of its glyphs and
/// the faces of its Han characters (ADR-0574); a locale the text cannot be told, such as a private-use
/// tag, picks none.
///
/// A screen reader is told the locale too, and speaks all below in it but for the words that name a
/// language of their own (ADR-0590). The subtree is under a semantics node that says so, which
/// keeps it apart from what is around.
///
/// See the module docs for the sync-only-v1 limits (no async loading).
#[derive(Clone, StatelessView)]
pub struct Localizations {
    locale: Locale,
    delegates: Rc<[BoxedLocalizationsDelegate]>,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl fmt::Debug for Localizations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Localizations")
            .field("locale", &self.locale)
            .field("delegates", &self.delegates.len())
            .finish_non_exhaustive()
    }
}

impl Localizations {
    /// Create a `Localizations` that resolves `locale` through `delegates`
    /// for `child`'s subtree.
    ///
    /// # Panics
    ///
    /// In debug builds, panics here if no delegate produces
    /// [`BoxedWidgetsLocalizations`].
    /// [`text_direction`](WidgetsLocalizations::text_direction) has nothing
    /// to resolve without it. A release build panics when the view builds
    /// instead. The view's build also panics, in debug and release alike, when
    /// no delegate that produces it supports `locale`.
    #[must_use]
    #[track_caller]
    pub fn new(
        locale: Locale,
        delegates: Vec<BoxedLocalizationsDelegate>,
        child: impl IntoView,
    ) -> Self {
        debug_assert!(
            delegates
                .iter()
                .any(|d| d.0.resource_type_id() == TypeId::of::<BoxedWidgetsLocalizations>()),
            "BUG: Localizations::new requires at least one delegate producing \
             BoxedWidgetsLocalizations (add DefaultWidgetsLocalizationsDelegate or \
             GlobalWidgetsLocalizationsDelegate)"
        );
        Self {
            locale,
            delegates: delegates.into(),
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// The [`Locale`] of the [`Localizations`] ancestor for `ctx`,
    /// registering a dependency.
    ///
    /// # Panics
    ///
    /// Panics if there is no `Localizations` ancestor. Use
    /// [`maybe_locale_of`](Self::maybe_locale_of) for a non-panicking
    /// variant.
    #[must_use]
    pub fn locale_of(ctx: &dyn BuildContext) -> Locale {
        Self::maybe_locale_of(ctx).expect(
            "BUG: Localizations::locale_of called with no Localizations ancestor in the tree",
        )
    }

    /// The [`Locale`] of the [`Localizations`] ancestor for `ctx`,
    /// registering a dependency. Returns `None` if there is no
    /// `Localizations` ancestor.
    #[must_use]
    pub fn maybe_locale_of(ctx: &dyn BuildContext) -> Option<Locale> {
        ctx.depend_on::<LocalizationsScope, _>(|scope| scope.snapshot.locale.clone())
    }

    /// The language of the nearest `Localizations` as a text names it, for a render view's
    /// configuration.
    pub(super) fn language_of_render_object(
        ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Option<TextLanguage> {
        ctx.depend_on::<LocalizationsScope, _>(|scope| scope.snapshot.language)
            .flatten()
    }

    /// Retrieve the resource of type `R` produced by some delegate on the
    /// nearest ancestor [`Localizations`], registering a dependency.
    ///
    /// Two distinct absences collapse into `None` here: no `Localizations`
    /// ancestor at all, or an ancestor whose delegates never produce `R`.
    /// Both are permanently-reachable "no provider" states in this
    /// sync-only model (there is no "not yet loaded" state once mounted —
    /// see the module docs).
    ///
    /// # Panics
    ///
    /// Never panics; see [`of`](Self::of) for the panicking variant.
    #[must_use]
    pub fn maybe_of<R: 'static>(ctx: &dyn BuildContext) -> Option<Rc<R>> {
        let erased = ctx
            .depend_on::<LocalizationsScope, _>(|scope| {
                scope.snapshot.resources.get(&TypeId::of::<R>()).cloned()
            })
            .flatten()?;
        // Retrieves the delegate-declared `R` from the type-erased
        // `Rc<dyn Any>` resource map by the caller's
        // requested resource type — the sole sanctioned resource-map
        // downcast site for the localizations substrate, mirroring
        // ADR-0019's `RouteRecord::did_complete` boundary.
        erased.downcast::<R>().ok() // localizations resource-map lookup by caller-requested type, see this fn's doc
    }

    /// Retrieve the resource of type `R` produced by some delegate on the
    /// nearest ancestor [`Localizations`], registering a dependency.
    ///
    /// # Panics
    ///
    /// Panics naming `R` if there is no `Localizations` ancestor, or none of
    /// its delegates produce `R`. Use [`maybe_of`](Self::maybe_of) for a
    /// non-panicking variant.
    #[must_use]
    pub fn of<R: 'static>(ctx: &dyn BuildContext) -> Rc<R> {
        Self::maybe_of::<R>(ctx).unwrap_or_else(|| {
            panic!(
                "BUG: Localizations::of::<{0}> found no {0} on the tree — either there is no \
                 Localizations ancestor at all, or its delegates never produce {0}; add a \
                 LocalizationsDelegate<Resources = {0}> to the ancestor Localizations, or use \
                 Localizations::maybe_of for a non-panicking lookup",
                std::any::type_name::<R>()
            )
        })
    }
}

impl StatelessView for Localizations {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        // Sync-only v1: no deferred-first-frame gap — see module docs.
        let mut resources: FxHashMap<TypeId, Rc<dyn Any>> =
            FxHashMap::with_capacity_and_hasher(self.delegates.len(), rustc_hash::FxBuildHasher);
        for delegate in self.delegates.iter() {
            // Only the first delegate of a given resource type loads.
            let type_id = delegate.0.resource_type_id();
            if resources.contains_key(&type_id) || !delegate.0.is_supported(&self.locale) {
                continue;
            }
            resources.insert(type_id, delegate.0.load(&self.locale));
        }

        // Same sanctioned site as `Localizations::maybe_of` (this fn's own
        // doc marks the reason) — resolves the text direction `build` wraps
        // its child in.
        let widgets_localizations = resources
            .get(&TypeId::of::<BoxedWidgetsLocalizations>())
            .cloned()
            .and_then(|erased| erased.downcast::<BoxedWidgetsLocalizations>().ok()) // localizations resource-map lookup, see Localizations::maybe_of's doc
            .expect(
                "BUG: Localizations::new's debug_assert should have caught a missing \
                 BoxedWidgetsLocalizations delegate before this build ran",
            );
        let text_direction = widgets_localizations.text_direction();
        // A private-use tag, or one with an extended language (`zh-yue`), names none.
        let language = self.locale.to_language_tag().parse::<TextLanguage>().ok();

        LocalizationsScope {
            snapshot: LocalizationsSnapshot {
                locale: self.locale.clone(),
                language,
                resources: Rc::new(resources),
            },
            child: Semantics::new()
                .container(true)
                .explicit_child_nodes(true)
                .language(self.locale.to_language_tag())
                .child(
                    Directionality::new(text_direction, self.child.clone()).with_language(language),
                )
                .boxed(),
        }
    }
}

// The mounted lookups live in `crates/flui-widgets/tests/localizations.rs`.
