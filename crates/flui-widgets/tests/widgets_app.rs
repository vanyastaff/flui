//! [`WidgetsApp`] against a mounted tree: the ambient scopes it installs, its
//! localization and locale resolution, the routed and builder configurations,
//! and observer bookkeeping across remounts.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use flui_view::prelude::*;
use flui_widgets::__test_access::NavigatorHandle;
use flui_widgets::SizedBox;
use flui_widgets::WidgetsApp;

use flui_testing::scenario::Tester;

/// A boxed probe closure a [`Capture`] runs against its live
/// `BuildContext` during `build()` — the same probe shape the
/// `localizations` tests use.
type ReadFn<T> = Arc<dyn Fn(&dyn BuildContext) -> T + Send + Sync>;

/// Captures whatever a probe closure computes from a live `BuildContext`
/// during `build()`.
#[derive(Clone, StatelessView)]
struct Capture<T: Clone + Send + Sync + 'static> {
    read: ReadFn<T>,
    captured: Rc<RefCell<Option<T>>>,
}

impl<T: Clone + Send + Sync + 'static> fmt::Debug for Capture<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Capture").finish_non_exhaustive()
    }
}

impl<T: Clone + Send + Sync + 'static> StatelessView for Capture<T> {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        *self.captured.borrow_mut() = Some((self.read)(ctx));
        SizedBox::shrink()
    }
}

fn capture<T: Clone + Send + Sync + 'static>(
    read: impl Fn(&dyn BuildContext) -> T + Send + Sync + 'static,
) -> (Capture<T>, Rc<RefCell<Option<T>>>) {
    let captured = Rc::new(RefCell::new(None));
    (
        Capture {
            read: Arc::new(read),
            captured: Rc::clone(&captured),
        },
        captured,
    )
}

fn captured_value<T: Clone>(cell: &Rc<RefCell<Option<T>>>) -> Option<T> {
    cell.borrow().clone()
}

/// Without a list of its own the application supports what its package
/// declares, and US English where that declares nothing; its own list wins.
/// The layout runs in the direction of the language, no delegate named.
#[test]
fn the_declared_languages_are_the_supported_ones() {
    use flui_foundation::TextDirection;
    use flui_platform::Locale;
    use flui_view::environment::{MediaQuery, MediaQueryData};
    use flui_widgets::{Directionality, Localizations};

    /// Declared by the package, the application's own, and the one in use.
    type Case = (
        Option<&'static [&'static str]>,
        Option<&'static str>,
        &'static str,
    );

    let locale = |tag: &str| tag.parse::<Locale>().expect("a tag");
    let (probe, captured) = capture(|ctx| (Localizations::locale_of(ctx), Directionality::of(ctx)));
    let cases: [Case; 5] = [
        (None, None, "en-US"),
        (Some(&[]), None, "en-US"),
        (Some(&["fr", "ar"]), None, "ar"),
        (Some(&["fr", "de"]), None, "fr"),
        (Some(&["fr", "ar"]), Some("de"), "de"),
    ];
    for (declared, own, expected) in cases {
        let app = WidgetsApp::new(probe.clone());
        let app = match own {
            Some(own) => app.supported_locales(vec![locale(own)]),
            None => app,
        };
        let data = MediaQueryData {
            preferred_locales: Some(vec![locale("ar-EG")].into()),
            application_locales: declared.map(|tags| tags.iter().map(|tag| locale(tag)).collect()),
            ..MediaQueryData::default()
        };
        let t = Tester::mount(MediaQuery::new(data, app));
        let direction = if expected == "ar" {
            TextDirection::Rtl
        } else {
            TextDirection::Ltr
        };
        assert_eq!(
            captured_value(&captured),
            Some((locale(expected), direction)),
            "{declared:?}, {own:?}"
        );
        t.finish();
    }
}

/// The application is built again for the languages it reads: the ones the user
/// prefers unless it forces one, the declared ones unless it lists its own.
#[test]
fn an_application_is_rebuilt_for_the_languages_it_reads() {
    use std::cell::Cell;

    use flui_platform::Locale;
    use flui_view::environment::{MediaQuery, MediaQueryData};

    use crate::media_query_fields::StaticChild;

    let locale = |tag: &str| tag.parse::<Locale>().expect("a tag");
    for (forced, lists_its_own) in [(false, false), (true, false), (false, true), (true, true)] {
        let builds = Rc::new(Cell::new(0));
        let counted = Rc::clone(&builds);
        let app = WidgetsApp::new(SizedBox::shrink()).builder(move |_, page| {
            counted.set(counted.get() + 1);
            page.expect("the home page")
        });
        let app = if forced {
            app.locale(locale("fr"))
        } else {
            app
        };
        let app = if lists_its_own {
            app.supported_locales(vec![locale("fr"), locale("de")])
        } else {
            app
        };
        let under = |preferred: &str, declared: &str| {
            MediaQuery::new(
                MediaQueryData {
                    preferred_locales: Some([locale(preferred)].into()),
                    application_locales: Some([locale(declared)].into()),
                    ..MediaQueryData::default()
                },
                StaticChild {
                    inner: app.clone().boxed(),
                },
            )
        };
        let mut t = Tester::mount(under("fr", "fr"));
        let mut rebuilt_by = |preferred: &str, declared: &str| {
            let before = builds.get();
            t.replace_root(under(preferred, declared));
            builds.get() > before
        };
        assert_eq!(rebuilt_by("de", "fr"), !forced, "{forced} {lists_its_own}");
        assert_eq!(
            rebuilt_by("de", "de"),
            !lists_its_own,
            "{forced} {lists_its_own}"
        );
        t.finish();
    }
}

#[test]
pub(crate) fn locale_override_removal_uses_the_nearest_current_preferences() {
    use flui_platform::Locale;
    use flui_view::environment::{MediaQuery, MediaQueryData};
    use flui_widgets::Localizations;

    let arabic = Locale::try_new("ar", None::<&str>).expect("valid Arabic locale");
    let (probe, captured) = capture(Localizations::locale_of);
    let tree = |preferred: Option<Vec<Locale>>, explicit: Option<Locale>| {
        let app =
            WidgetsApp::new(probe.clone()).supported_locales(vec![Locale::en_us(), arabic.clone()]);
        let app = match explicit {
            Some(locale) => app.locale(locale),
            None => app,
        };
        MediaQuery::new(
            MediaQueryData {
                preferred_locales: Some(vec![arabic.clone()].into()),
                ..MediaQueryData::default()
            },
            MediaQuery::new(
                MediaQueryData {
                    preferred_locales: preferred.map(Into::into),
                    ..MediaQueryData::default()
                },
                app,
            ),
        )
    };
    let mut t = Tester::mount(tree(Some(vec![arabic.clone()]), Some(Locale::en_us())));
    assert_eq!(captured_value(&captured), Some(Locale::en_us()));
    for (preferred, explicit, expected) in [
        (
            Some(vec![Locale::en_us()]),
            Some(Locale::en_us()),
            Locale::en_us(),
        ),
        (
            Some(vec![arabic.clone()]),
            Some(Locale::en_us()),
            Locale::en_us(),
        ),
        (Some(vec![arabic.clone()]), None, arabic.clone()),
        (Some(vec![Locale::en_us()]), None, Locale::en_us()),
        (None, None, Locale::en_us()),
    ] {
        t.replace_root(tree(preferred, explicit));
        assert_eq!(
            captured_value(&captured),
            Some(expected),
            "removing an override reads the latest nearest provider; unknown does not fall through to an outer provider"
        );
    }
    t.finish();
}

/// A home page that records the navigator it is built on.
#[derive(Clone, StatelessView)]
pub(crate) struct OnNavigator(pub(crate) Rc<RefCell<Option<NavigatorHandle>>>);

impl StatelessView for OnNavigator {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        *self.0.borrow_mut() = NavigatorHandle::maybe_of(ctx);
        SizedBox::shrink()
    }
}

impl OnNavigator {
    pub(crate) fn handle(&self) -> NavigatorHandle {
        self.0
            .borrow()
            .clone()
            .expect("the home page builds on the shell's navigator")
    }
}

#[test]
pub(crate) fn home_is_seeded_once_as_the_root_route() {
    let home = OnNavigator(Rc::default());
    let app = WidgetsApp::new(home.clone());
    let mut t = Tester::mount(app.clone());
    let handle = home.handle();
    assert!(handle.is_mounted(), "the navigator must be in the tree");
    assert_eq!(
        handle.route_ids().len(),
        1,
        "exactly the home route is seeded"
    );
    assert!(
        !handle.can_pop(),
        "the home route is the bottom of the stack — nothing to pop"
    );

    // A rebuild of the same app must not re-seed: seeding lives in
    // `create_state`, which runs once per element lifetime.
    t.replace_root(app);
    assert!(
        home.handle().is_same(&handle),
        "the shell kept its navigator"
    );
    assert_eq!(
        handle.route_ids().len(),
        1,
        "a rebuild must not re-seed the home route"
    );
    t.finish();
}

#[test]
pub(crate) fn builder_only_app_receives_no_routing_and_supplies_the_subtree() {
    // The oracle builds no Navigator when home/routes/onGenerateRoute/
    // onUnknownRoute are all absent; builder receives a null child. Of
    // those four, only `home` is a knob this shell has: there are no named
    // routes (ADR-0330).
    let received_none = Rc::new(RefCell::new(None::<bool>));
    let received = Rc::clone(&received_none);
    let (probe, captured) = capture(|_ctx| true);
    let t = Tester::mount(WidgetsApp::with_builder(move |_ctx, child| {
        *received.borrow_mut() = Some(child.is_none());
        probe.clone().boxed()
    }));
    assert_eq!(
        captured_value(&received_none),
        Some(true),
        "the builder-only form must receive None routing"
    );
    assert!(
        captured_value(&captured).is_some(),
        "the builder's subtree must mount"
    );
    t.finish();
}
