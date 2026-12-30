//! [`Localizations`]: the locale of a subtree, the message packs it binds,
//! and the resources of its delegates, published to the subtree.
//!
//! A message of a catalog (ADR-0550) is resolved against the scope's state:
//! the locale's CLDR chain, the packs bound here and above, and the tables,
//! plural rules and formatters built as messages are read. The state is
//! replaced, and the scope's readers rebuild, when the locale, the packs
//! given to this `Localizations` or those of the one above change; a rebuild
//! with the same locale and packs keeps it.
//!
//! A delegate's resources ([`LocalizationsDelegate`]) are loaded
//! synchronously when the locale changes, for an application's resources
//! that are not messages.

use std::any::{Any, TypeId};
use std::fmt;
use std::rc::Rc;

use rustc_hash::FxHashMap;

use flui_foundation::{CreationSite, TextDirection};
use flui_painting::typography::TextLanguage;
use flui_platform::Locale;
use flui_view::prelude::*;
use flui_view::{BoxedView, InheritedView, impl_inherited_view};

use super::directionality::Directionality;
use super::messages::BoundPack;
use super::messages::scope::ScopeState;
use crate::Semantics;

/// A factory for a set of localized resources of type
/// [`Resources`](Self::Resources), loaded synchronously by a
/// [`Localizations`] widget.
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

/// Object-safe erasure of [`LocalizationsDelegate`], so that delegates of
/// unrelated resource types share one list.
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
/// sit in a [`Localizations::delegates`] list alongside delegates that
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

/// What a [`LocalizationsScope`] publishes: the locale, the message state
/// and every delegate's loaded resources by resource type.
#[derive(Clone)]
struct LocalizationsSnapshot {
    state: Rc<ScopeState>,
    /// The locale as a text names it, parsed here once for every text below.
    language: Option<TextLanguage>,
    resources: Rc<FxHashMap<TypeId, Rc<dyn Any>>>,
    /// The delegates `resources` were loaded from.
    delegates: Rc<[BoxedLocalizationsDelegate]>,
}

/// Private inherited scope publishing the [`LocalizationsSnapshot`].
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
        !Rc::ptr_eq(&self.snapshot.state, &old.snapshot.state)
            || !Rc::ptr_eq(&self.snapshot.resources, &old.snapshot.resources)
    }
}

impl_inherited_view!(LocalizationsScope);

/// The message state of the [`Localizations`] above `ctx`, registering the
/// dependency.
pub(crate) fn scope_state_of(ctx: &dyn BuildContext) -> Option<Rc<ScopeState>> {
    ctx.depend_on::<LocalizationsScope, _>(|scope| Rc::clone(&scope.snapshot.state))
}

/// Defines the [`Locale`] of its `child`'s subtree, the message packs it
/// binds and the resources of its delegates.
///
/// Descendants read the locale with [`Localizations::locale_of`], a message
/// with `Message::resolve` or `Messages::of`, and a delegate's resources
/// with [`Localizations::of`]. The subtree's [`Directionality`] is the
/// locale's (`Locale::is_rtl`).
///
/// Every text and field below is drawn in the locale's language, which picks the forms of its glyphs and
/// the faces of its Han characters (ADR-0574); a locale the text cannot be told, such as a private-use
/// tag, picks none.
///
/// A screen reader is told the locale too, and speaks all below in it but for the words that name a
/// language of their own (ADR-0590). The subtree is under a semantics node that says so, which
/// keeps it apart from what is around.
#[derive(Clone, StatefulView)]
pub struct Localizations {
    locale: Locale,
    delegates: Rc<[BoxedLocalizationsDelegate]>,
    packs: Rc<[BoundPack]>,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl fmt::Debug for Localizations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Localizations")
            .field("locale", &self.locale)
            .field("delegates", &self.delegates.len())
            .field("packs", &self.packs.len())
            .finish_non_exhaustive()
    }
}

impl Localizations {
    /// A `Localizations` of `locale` for `child`'s subtree, its messages
    /// read from the catalogs' packs and those the `Localizations` above
    /// binds.
    #[must_use]
    #[track_caller]
    pub fn new(locale: Locale, child: impl IntoView) -> Self {
        Self {
            locale,
            delegates: Rc::from([]),
            packs: Rc::from([]),
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// The delegates whose resources the subtree reads with
    /// [`Localizations::of`]: an application's resources that are not
    /// messages. Of two delegates of one resource type, the first that
    /// supports the locale loads.
    #[must_use]
    pub fn delegates(
        mut self,
        delegates: impl IntoIterator<Item = BoxedLocalizationsDelegate>,
    ) -> Self {
        self.delegates = delegates.into_iter().collect();
        self
    }

    /// The message packs this subtree binds (ADR-0550 §7), read before those
    /// of the `Localizations` above.
    #[must_use]
    pub fn message_packs(mut self, packs: impl IntoIterator<Item = BoundPack>) -> Self {
        self.packs = packs.into_iter().collect();
        self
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
            "Localizations::locale_of called with no Localizations ancestor; use maybe_locale_of",
        )
    }

    /// The [`Locale`] of the [`Localizations`] ancestor for `ctx`,
    /// registering a dependency. Returns `None` if there is no
    /// `Localizations` ancestor.
    #[must_use]
    pub fn maybe_locale_of(ctx: &dyn BuildContext) -> Option<Locale> {
        ctx.depend_on::<LocalizationsScope, _>(|scope| scope.snapshot.state.locale().clone())
    }

    /// The language of the nearest `Localizations` as a text names it, for a render view's
    /// configuration.
    pub(super) fn language_of_render_object(
        ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Option<TextLanguage> {
        ctx.depend_on::<LocalizationsScope, _>(|scope| scope.snapshot.language)
            .flatten()
    }

    /// The resource of type `R` a delegate of the nearest ancestor
    /// [`Localizations`] produced, registering a dependency; `None` with no
    /// ancestor or no delegate of `R`.
    #[must_use]
    pub fn maybe_of<R: 'static>(ctx: &dyn BuildContext) -> Option<Rc<R>> {
        let erased = ctx
            .depend_on::<LocalizationsScope, _>(|scope| {
                scope.snapshot.resources.get(&TypeId::of::<R>()).cloned()
            })
            .flatten()?;
        // The map is keyed by the resource's `TypeId`, so the value under
        // `R`'s key is an `R`.
        erased.downcast::<R>().ok()
    }

    /// The resource of type `R` a delegate of the nearest ancestor
    /// [`Localizations`] produced, registering a dependency.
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
                "Localizations::of::<{0}> found no {0}: there is no Localizations ancestor, or \
                 its delegates never produce {0}; add a LocalizationsDelegate<Resources = {0}>, \
                 or use Localizations::maybe_of",
                std::any::type_name::<R>()
            )
        })
    }
}

/// What a mounted [`Localizations`] keeps: the message state and the
/// resources, replaced only when what they are made of changes.
pub struct LocalizationsState {
    snapshot: Option<LocalizationsSnapshot>,
}

impl fmt::Debug for LocalizationsState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalizationsState")
            .field(
                "locale",
                &self
                    .snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.state.locale()),
            )
            .finish()
    }
}

impl StatefulView for Localizations {
    type State = LocalizationsState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        LocalizationsState { snapshot: None }
    }
}

/// Whether two delegate lists are the same delegates in the same order: a list rebuilt from new
/// delegates loads again.
fn same_delegates(a: &[BoxedLocalizationsDelegate], b: &[BoxedLocalizationsDelegate]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Rc::ptr_eq(&a.0, &b.0))
}

fn load_resources(
    locale: &Locale,
    delegates: &[BoxedLocalizationsDelegate],
) -> Rc<FxHashMap<TypeId, Rc<dyn Any>>> {
    let mut resources: FxHashMap<TypeId, Rc<dyn Any>> =
        FxHashMap::with_capacity_and_hasher(delegates.len(), rustc_hash::FxBuildHasher);
    for delegate in delegates {
        // Only the first delegate of a given resource type loads.
        let type_id = delegate.0.resource_type_id();
        if resources.contains_key(&type_id) || !delegate.0.is_supported(locale) {
            continue;
        }
        resources.insert(type_id, delegate.0.load(locale));
    }
    Rc::new(resources)
}

impl ViewState<Localizations> for LocalizationsState {
    fn apply_view(&mut self, view: &Localizations, ctx: &dyn BuildContext) {
        // The packs bound here, then those of the scope above.
        let above =
            ctx.depend_on::<LocalizationsScope, _>(|scope| Rc::clone(scope.snapshot.state.packs()));
        let packs: Rc<[BoundPack]> = match above {
            Some(above) if !above.is_empty() => {
                view.packs.iter().chain(above.iter()).copied().collect()
            }
            _ => Rc::clone(&view.packs),
        };
        let delegates_kept = self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.state.locale() == &view.locale
                && same_delegates(&snapshot.delegates, &view.delegates)
        });
        if delegates_kept
            && self
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| **snapshot.state.packs() == *packs)
        {
            return;
        }
        let resources = match &self.snapshot {
            // The same delegates in the same locale load the same resources.
            Some(snapshot) if delegates_kept => Rc::clone(&snapshot.resources),
            _ => load_resources(&view.locale, &view.delegates),
        };
        // A private-use tag, or one with an extended language (`zh-yue`), names none.
        let language = view.locale.to_language_tag().parse::<TextLanguage>().ok();
        self.snapshot = Some(LocalizationsSnapshot {
            state: Rc::new(ScopeState::new(view.locale.clone(), packs)),
            language,
            resources,
            delegates: Rc::clone(&view.delegates),
        });
    }

    fn build(&self, view: &Localizations, _ctx: &dyn BuildContext) -> impl IntoView {
        let snapshot = self
            .snapshot
            .clone()
            .expect("BUG: apply_view runs before the first build");
        let language = snapshot.language;
        let direction = if snapshot.state.is_rtl() {
            TextDirection::Rtl
        } else {
            TextDirection::Ltr
        };
        LocalizationsScope {
            snapshot,
            child: Semantics::new()
                .container(true)
                .explicit_child_nodes(true)
                .language(view.locale.to_language_tag())
                .child(Directionality::new(direction, view.child.clone()).with_language(language))
                .boxed(),
        }
    }
}
