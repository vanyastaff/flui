//! Message catalogs resolved against a mounted tree (ADR-0550 §4 to §7): the
//! scope's tables and what a read asks of the heap, the CLDR chain a pack is
//! read at, plural forms and digits, the region a number is written for, and
//! the packs a build links or an application binds. Each fixture catalog
//! reads the directory of the same name under `tests/messages/`.

use std::cell::RefCell;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use flui_foundation::testing::heap::HeapCounts;
use flui_platform::{Locale, NumberingSystem, RegionOverride, RegionalFormats};
use flui_view::prelude::*;

use flui_widgets::{
    ActivityIndicator, BoundPack, Catalog, Localizations, LocalizedLabel, Messages, Pack, SizedBox,
    WidgetsMessages,
};

use flui_testing::scenario::Tester;

mod scripts {
    flui_widgets::catalog!(pub Scripts, "messages/scripts", source = "en");
}
mod chain {
    flui_widgets::catalog!(pub Chain, "messages/chain", source = "de");
}
mod pending {
    flui_widgets::catalog!(pub Pending, "messages/pending", source = "en");
}
mod plural {
    flui_widgets::catalog!(pub Plural, "messages/plural", source = "en");
}
mod order {
    flui_widgets::catalog!(pub Order, "messages/order", source = "en");
}
mod reworded {
    flui_widgets::catalog!(pub Reworded, "messages/reworded", source = "en");
}
mod numbers {
    flui_widgets::catalog!(pub Numbers, "messages/numbers", source = "en");
}
mod declared {
    flui_widgets::catalog!(pub Declared, "messages/declared", source = "en", languages = "de,iw");
    flui_widgets::catalog!(pub Respelled, "messages/declared", source = "en", languages = "DE");
    flui_widgets::catalog!(pub Undeclared, "messages/declared", source = "en", languages = "");
}
mod bound {
    flui_widgets::catalog!(pub Bound, "messages/bound", source = "en");
    flui_widgets::catalog!(pub Other, "messages/bound", source = "en");
}
mod first {
    flui_widgets::catalog!(pub Messages, "messages/twins_a", source = "en");
}
mod second {
    flui_widgets::catalog!(pub Messages, "messages/twins_b", source = "en");
}

use bound::{Bound, Other};
use chain::Chain;
use declared::{Declared, Respelled, Undeclared};
use numbers::Numbers;
use order::Order;
use pending::Pending;
use plural::Plural;
use reworded::Reworded;
use scripts::Scripts;

const RUSSIAN: Pack<Bound> = flui_widgets::pack!(Bound, "ru", "messages/bound_ru.toml");
const ENGLISH: Pack<Bound> = flui_widgets::pack!(Bound, "en", "messages/bound_en.toml");
const ENGLISH_OF_ANOTHER: Pack<Other> = flui_widgets::pack!(Other, "en", "messages/bound_en.toml");

const MILLION: u32 = 1_234_567;

type ReadFn<T> = Rc<dyn Fn(&dyn BuildContext) -> T>;

/// Runs a read against its live `BuildContext` during `build()`, once.
#[derive(Clone, StatelessView)]
struct Probe<T: Clone + 'static> {
    read: ReadFn<T>,
    captured: Rc<RefCell<Option<T>>>,
}

impl<T: Clone + 'static> fmt::Debug for Probe<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Probe").finish_non_exhaustive()
    }
}

impl<T: Clone + 'static> StatelessView for Probe<T> {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        *self.captured.borrow_mut() = Some((self.read)(ctx));
        SizedBox::shrink()
    }
}

fn probe<T: Clone + 'static>(
    read: impl Fn(&dyn BuildContext) -> T + 'static,
) -> (Probe<T>, Rc<RefCell<Option<T>>>) {
    let captured = Rc::new(RefCell::new(None));
    (
        Probe {
            read: Rc::new(read),
            captured: Rc::clone(&captured),
        },
        captured,
    )
}

fn locale(tag: &str) -> Locale {
    Locale::from_language_tag(tag).unwrap_or_else(|| panic!("{tag} is a valid tag"))
}

/// The user's settings a scope reads its numbers under.
#[derive(Clone, Default)]
struct User {
    preferred: &'static [&'static str],
    formats: RegionalFormats,
}

impl User {
    fn preferring(preferred: &'static [&'static str]) -> Self {
        Self {
            preferred,
            formats: RegionalFormats::default(),
        }
    }

    fn region(mut self, region: &str) -> Self {
        self.formats = self.formats.with_region(
            RegionOverride::try_new(region).unwrap_or_else(|_| panic!("{region} is a region")),
        );
        self
    }

    fn numeric_region(mut self, region: &str) -> Self {
        self.formats = self.formats.with_numeric_region(
            RegionOverride::try_new(region).unwrap_or_else(|_| panic!("{region} is a region")),
        );
        self
    }

    fn numbering(mut self, numbering: &str) -> Self {
        self.formats = self.formats.with_numbering(
            NumberingSystem::try_new(numbering)
                .unwrap_or_else(|_| panic!("{numbering} is a numbering system")),
        );
        self
    }

    fn data(&self) -> MediaQueryData {
        MediaQueryData {
            preferred_locales: Some(self.preferred.iter().map(|tag| locale(tag)).collect()),
            regional_formats: self.formats,
            ..MediaQueryData::default()
        }
    }
}

/// What `read` gives under a `Localizations` of `scope` with `packs`, under
/// the `MediaQuery` of `user`. `scope` `None`: no `Localizations` above.
fn read_in<T: Clone + 'static>(
    scope: Option<&str>,
    user: &User,
    packs: &[BoundPack],
    read: impl Fn(&dyn BuildContext) -> T + 'static,
) -> T {
    let (reader, captured) = probe(read);
    let root = match scope {
        Some(tag) => MediaQuery::new(
            user.data(),
            Localizations::new(locale(tag), reader).message_packs(packs.iter().copied()),
        ),
        None => MediaQuery::new(user.data(), reader),
    };
    let t = Tester::mount(root);
    let read = captured.borrow_mut().take().expect("the reader built once");
    t.finish();
    read
}

fn read<T: Clone + 'static>(scope: &str, read: impl Fn(&dyn BuildContext) -> T + 'static) -> T {
    read_in(Some(scope), &User::preferring(&["en-US"]), &[], read)
}

/// A message without arguments asks nothing of the heap once its catalog's
/// table is in the scope; the first read allocates that table alone.
#[test]
fn a_message_resolves_without_the_heap() {
    let (first, again, text) = read("en", |ctx| {
        let (first, _) = HeapCounts::during(|| WidgetsMessages::BACK.resolve(ctx));
        let (again, text) = HeapCounts::during(|| WidgetsMessages::BACK.resolve(ctx));
        (first.allocations, again.allocations, text.to_string())
    });
    assert_eq!(text, "Back");
    assert_eq!(first, 1, "the first read of a catalog makes its table");
    assert_eq!(
        again, 0,
        "a later read finds the table and borrows its text"
    );
}

/// Two catalogs of one name in two modules are two types, so each has its
/// own table in the scope.
#[test]
fn two_catalogs_of_one_name_have_a_table_each() {
    let reads = read("en", |ctx| {
        let mut reads = Vec::new();
        for _ in 0..2 {
            let (a, text_a) = HeapCounts::during(|| first::Messages::NAME.resolve(ctx));
            let (b, text_b) = HeapCounts::during(|| second::Messages::NAME.resolve(ctx));
            reads.push((
                text_a.to_string(),
                a.allocations,
                text_b.to_string(),
                b.allocations,
            ));
        }
        reads
    });
    assert_eq!(
        reads,
        vec![
            ("a".to_owned(), 1, "b".to_owned(), 1),
            ("a".to_owned(), 0, "b".to_owned(), 0),
        ]
    );
}

/// After the scope's first number, a formatted message allocates its output
/// alone: the formatter is the scope's.
#[test]
fn a_formatted_message_allocates_its_output_alone() {
    let user = User::preferring(&["en-IN"]).numbering("arab");
    let (allocations, text) = read_in(Some("en"), &user, &[], |ctx| {
        let _ = WidgetsMessages::tab_position(1, 4).resolve(ctx);
        let (counts, text) =
            HeapCounts::during(|| WidgetsMessages::tab_position(2, 4).resolve(ctx));
        (counts.allocations, text.to_string())
    });
    assert_eq!(text, "Tab \u{2068}٢\u{2069} of \u{2068}٤\u{2069}");
    assert_eq!(allocations, 1, "the output alone");
}

/// With no `Localizations` above, a message resolves from its source, its
/// formatter built from parts for the call.
#[test]
fn a_message_resolves_from_its_source_with_no_localizations_above() {
    let user = User::preferring(&["en-IN"]);
    let (allocations, text) = read_in(None, &user, &[], |ctx| {
        let _ = WidgetsMessages::tab_position(1, 4).resolve(ctx);
        let (counts, text) = HeapCounts::during(|| Numbers::number(MILLION).resolve(ctx));
        (counts.allocations, text.to_string())
    });
    assert_eq!(text, "12,34,567");
    assert_eq!(
        allocations, 1,
        "the output: the formatter and the rules are built from parts for the call"
    );
    let (allocations, back) = read_in(None, &user, &[], |ctx| {
        // The build's first lookup may grow the ledger of reads (ADR-0549), whoever makes it.
        let _ = Localizations::maybe_locale_of(ctx);
        let (counts, text) = HeapCounts::during(|| WidgetsMessages::BACK.resolve(ctx));
        (counts.allocations, text.to_string())
    });
    assert_eq!(back, "Back");
    assert_eq!(
        allocations, 0,
        "a message without arguments borrows its text"
    );
}

fn number_in(scope: Option<&str>, user: &User, fallback: bool) -> String {
    read_in(scope, user, &[], move |ctx| {
        if fallback {
            Numbers::fallback(MILLION).resolve(ctx).to_string()
        } else {
            Numbers::number(MILLION).resolve(ctx).to_string()
        }
    })
}

/// A number is written for the user's region: the numeric region, the
/// override, the first preferred locale's region, then the first preferred
/// locale of the message's language that names one.
#[test]
fn a_number_is_written_for_the_users_region_through_the_application() {
    let apostrophe = "1'234'567";
    // An Arabic-Indic number is of unknown direction, and a left-to-right
    // one in a right-to-left message is isolated as such (§6).
    const ARABIC: &str = "\u{2068}١٬٢٣٤٬٥٦٧\u{2069}";
    const LATIN_IN_ARABIC: &str = "\u{2066}1,234,567\u{2069}";
    let rows: Vec<(&str, User, bool, &str)> = vec![
        ("ar", User::preferring(&["ar-EG"]), false, ARABIC),
        ("en", User::preferring(&["en-IN"]), false, "12,34,567"),
        ("en-US", User::preferring(&["en-IN"]), false, "12,34,567"),
        ("de", User::preferring(&["de-CH"]), false, apostrophe),
        ("es", User::preferring(&["es-MX"]), false, "1,234,567"),
        (
            "en",
            User::preferring(&["en-US"]).region("IN"),
            false,
            "12,34,567",
        ),
        ("en-US", User::preferring(&["de-DE"]), false, "1.234.567"),
        (
            "en-US",
            User::preferring(&["de", "en"]).region("DE"),
            false,
            "1.234.567",
        ),
        (
            "de",
            User::preferring(&["de-CH", "en-US"]),
            true,
            apostrophe,
        ),
        (
            "de",
            User::preferring(&["de", "en-US"]).region("CH"),
            true,
            apostrophe,
        ),
        (
            "en-US",
            User::preferring(&["de", "en-IN"]),
            false,
            "12,34,567",
        ),
        (
            "en",
            User::preferring(&["en-US"])
                .region("DK")
                .numeric_region("US"),
            false,
            "1,234,567",
        ),
        (
            "ar-EG",
            User::preferring(&["en-US"]),
            false,
            LATIN_IN_ARABIC,
        ),
        (
            "ar-EG-u-rg-egzzzz",
            User::preferring(&["en-US"]),
            false,
            ARABIC,
        ),
        ("de-CH", User::preferring(&["de-DE"]), false, "1.234.567"),
        (
            "de-CH-u-rg-chzzzz",
            User::preferring(&["de-DE"]),
            false,
            apostrophe,
        ),
    ];
    for (scope, user, fallback, expected) in rows {
        assert_eq!(
            number_in(Some(scope), &user, fallback),
            expected,
            "{scope} under {:?}, fallback {fallback}",
            user.preferred
        );
    }
}

/// A pack is read where the CLDR chain of the scope's locale reaches its
/// tag, a script included.
#[test]
fn a_pack_is_read_at_its_place_in_the_cldr_chain() {
    for (scope, pack) in [
        ("zh-CN", "zh-Hans"),
        ("zh-Hans", "zh-Hans"),
        ("zh-TW", "zh-Hant"),
        ("zh-Hant-HK", "zh-Hant-HK"),
        ("sr-RS", "sr-Cyrl"),
        ("sr-Latn-RS", "en"),
    ] {
        let which = read(scope, |ctx| Scripts::WHICH.resolve(ctx).to_string());
        assert_eq!(which, pack, "under {scope}");
    }
}

/// A chain that leaves the scope's language is cut there: `hi-Latn` goes on
/// to `en-IN` in CLDR, and the source is read before it.
#[test]
fn a_chain_stops_at_another_language() {
    assert_eq!(
        read("hi-Latn", |ctx| Chain::GREETING.resolve(ctx).to_string()),
        "Hallo"
    );
    assert_eq!(
        read("en-GB", |ctx| Chain::GREETING.resolve(ctx).to_string()),
        "Hello"
    );
}

/// A pending message resolves from the source, in the file that lists it
/// and in one that inherits from it, and is counted for its file alone.
#[test]
fn a_pending_message_resolves_from_the_source_and_is_counted() {
    for (scope, back) in [("de", "Zurück"), ("de-AT", "Retour")] {
        let (back_text, rows) = read(scope, |ctx| {
            (
                Pending::BACK.resolve(ctx).to_string(),
                Pending::rows_selected(3).resolve(ctx).to_string(),
            )
        });
        assert_eq!(back_text, back, "under {scope}");
        assert_eq!(rows, "3 rows selected", "under {scope}");
    }
    let pending: Vec<(&str, usize)> = Pending::DEF
        .locales()
        .map(|locale| (locale.tag, locale.pending))
        .collect();
    assert!(pending.contains(&("de", 1)), "{pending:?}");
    assert!(pending.contains(&("de-AT", 0)), "{pending:?}");
    assert!(pending.contains(&("en", 0)), "{pending:?}");
}

/// Rebuilding the root with the same locale and packs keeps the scope's
/// state, so the next read of a catalog finds its table.
#[test]
fn a_root_rebuild_keeps_the_scopes_tables() {
    let counted = || {
        probe(|ctx| {
            let (counts, _) = HeapCounts::during(|| WidgetsMessages::BACK.resolve(ctx));
            counts.allocations
        })
    };
    let (reader, captured) = counted();
    let mut t =
        Tester::mount(Localizations::new(locale("en"), reader).message_packs([RUSSIAN.bound()]));
    assert_eq!(captured.borrow_mut().take(), Some(1), "the first read");
    let (reader, captured) = counted();
    t.replace_root(Localizations::new(locale("en"), reader).message_packs([RUSSIAN.bound()]));
    t.pump();
    assert_eq!(
        captured.borrow_mut().take(),
        Some(0),
        "the scope's state and its tables are the ones made before"
    );
}

/// An indicator's default label is a message, which holds no heap.
#[test]
fn a_default_label_asks_nothing_of_the_heap() {
    let (label, _) = HeapCounts::during(|| LocalizedLabel::from(WidgetsMessages::LOADING));
    assert_eq!(label.allocations, 0);
    let (default, _) = HeapCounts::during(ActivityIndicator::new);
    let (labelled, _) = HeapCounts::during(|| ActivityIndicator::new().label("Loading"));
    assert!(
        default.allocations < labelled.allocations,
        "the default label allocates nothing a literal one does: {} and {}",
        default.allocations,
        labelled.allocations
    );
}

/// The parameters are the declarations in their order, wherever the pattern
/// names them.
#[test]
fn a_reworded_pattern_puts_each_argument_where_it_is_named() {
    assert_eq!(
        read("en", |ctx| Reworded::moved_item("Inbox", 3)
            .resolve(ctx)
            .to_string()),
        "3: Inbox"
    );
}

fn files(scope: &str, user: &User, count: i64) -> String {
    read_in(Some(scope), user, &[], move |ctx| {
        Plural::files(count).resolve(ctx).to_string()
    })
}

/// A message selects by its translation's language and writes its reader's
/// digits.
#[test]
fn a_message_selects_by_its_translation_and_writes_its_readers_digits() {
    let russian = User::preferring(&["ru-RU"]);
    for (count, expected) in [(1, "1 one"), (2, "2 few"), (5, "5 many"), (21, "21 one")] {
        assert_eq!(files("ru", &russian, count), expected);
    }
    let arab = files("ru", &User::preferring(&["ru-RU"]).numbering("arab"), 5);
    let latn = files("ru", &User::preferring(&["ru-RU"]).numbering("latn"), 5);
    let unknown = files("ru", &User::preferring(&["ru-RU"]).numbering("zzzz"), 5);
    assert_eq!(
        arab, "\u{2068}٥\u{2069} many",
        "Arabic-Indic digits are of unknown direction"
    );
    assert_eq!(latn, "5 many");
    assert_eq!(
        unknown, latn,
        "a numbering system the data lacks is the locale's own"
    );

    let number = |scope: &str, user: User| {
        read_in(Some(scope), &user, &[], |ctx| {
            Plural::number(MILLION).resolve(ctx).to_string()
        })
    };
    assert_eq!(number("en", User::preferring(&["en-IN"])), "12,34,567");
    assert_eq!(
        number("en", User::preferring(&["en-US"]).region("DE")),
        "1.234.567"
    );
    assert_eq!(
        number("en", User::preferring(&["en-US"]).region("EG")),
        "1,234,567"
    );
    assert_eq!(number("pa", User::preferring(&["pa"])), "12,34,567");
    assert_eq!(
        number("pa", User::preferring(&["pa"]).region("PK")),
        "12,34,567"
    );
    assert_eq!(
        files("ja", &User::preferring(&["ja-JP"]), 1),
        "1 file",
        "an English fallback selects with English rules"
    );
}

/// A pack selects with the rules of the plural row the macro wrote, not with
/// its tag's.
#[test]
fn a_pack_selects_with_the_rules_of_its_plural_row() {
    for scope in ["sr-Latn-RS", "sr-ME"] {
        let user = User::preferring(&["sr-Latn-RS"]);
        let forms: Vec<String> = [1, 2, 3, 5]
            .into_iter()
            .map(|count| files(scope, &user, count))
            .collect();
        assert_eq!(forms, ["one", "few", "few", "other"], "under {scope}");
    }
    let user = User::preferring(&["pt-AO"]);
    assert_eq!(files("pt-AO", &user, 0), "other");
    assert_eq!(files("pt-AO", &user, 1), "one");
}

/// Variants are chosen in the specification's order: an exact key before a
/// category, a category before `*`, and by the first selector first.
#[test]
fn a_variant_is_chosen_in_the_specifications_order() {
    let user = User::preferring(&["ru-RU"]);
    for (count, expected) in [(1, "exactly 1"), (21, "one"), (2, "few"), (5, "many")] {
        let text = read_in(Some("ru"), &user, &[], move |ctx| {
            Order::order(count).resolve(ctx).to_string()
        });
        assert_eq!(text, expected, "{count}");
    }
    for scope in ["ru", "en"] {
        let text = read_in(Some(scope), &user, &[], |ctx| {
            Order::pair(1, 1).resolve(ctx).to_string()
        });
        assert_eq!(text, "one *", "under {scope}");
    }
}

/// A message from a left-to-right source in a right-to-left scope is one
/// isolate, its numbers in the reader's digits.
#[test]
fn a_message_that_falls_back_keeps_its_own_digits_and_direction() {
    let user = User::preferring(&["ar-EG"]);
    let latin = read_in(Some("ar-EG"), &user, &[], |ctx| {
        WidgetsMessages::page_position(2, 4)
            .resolve(ctx)
            .to_string()
    });
    assert_eq!(latin, "\u{2066}Page 2 of 4\u{2069}");
    let arabic = read_in(Some("ar-EG-u-nu-arab"), &user, &[], |ctx| {
        WidgetsMessages::page_position(2, 4)
            .resolve(ctx)
            .to_string()
    });
    assert_eq!(
        arabic,
        "\u{2066}Page \u{2068}٢\u{2069} of \u{2068}٤\u{2069}\u{2069}"
    );
}

/// A linked pack is its text, eight bytes a message and its program words.
#[test]
fn a_linked_pack_is_its_text_and_eight_bytes_a_message() {
    let def = WidgetsMessages::DEF;
    let mut linked = 0;
    for locale in def.locales() {
        let Some(size) = locale.linked else { continue };
        linked += 1;
        assert!(
            size.bytes <= size.text_bytes + 8 * def.messages() + 4 * size.program_words + 128,
            "{}: {size:?} for {} messages",
            locale.tag,
            def.messages()
        );
        assert!(
            size.text_bytes <= size.file_bytes,
            "{}: {size:?}",
            locale.tag
        );
    }
    assert!(linked >= 1, "the source is linked");
}

fn linked<C: Catalog>() -> Vec<&'static str> {
    let mut tags: Vec<&'static str> = C::DEF
        .locales()
        .filter(|locale| locale.linked.is_some())
        .map(|locale| locale.tag)
        .collect();
    tags.sort_unstable();
    tags
}

/// A build links the source and the packs of the languages it declares; a
/// list in another spelling declares nothing.
#[test]
fn a_catalog_links_the_packs_of_the_declared_languages() {
    assert_eq!(linked::<Declared>(), ["de", "en", "he"]);
    assert_eq!(linked::<Respelled>(), ["de", "en", "fr", "he"]);
    assert_eq!(linked::<Undeclared>(), ["de", "en", "fr", "he"]);
    assert_eq!(Declared::DEF.locales().count(), 4, "linked or not");
}

/// A bound pack supplies the messages it holds; the chain supplies the rest
/// in its order, down to the source.
#[test]
fn a_bound_pack_supplies_its_messages_and_the_order_the_rest() {
    let (first_text, second_text) = read_in(
        Some("ru"),
        &User::preferring(&["ru-RU"]),
        &[RUSSIAN.bound()],
        |ctx| {
            (
                Bound::FIRST.resolve(ctx).to_string(),
                Bound::SECOND.resolve(ctx).to_string(),
            )
        },
    );
    assert_eq!(first_text, "Первый");
    assert_eq!(second_text, "Second");
}

/// A bound pack of the source's language stands in for the source under
/// every locale whose chain reaches it.
#[test]
fn a_bound_pack_of_the_source_language_is_read_under_every_locale() {
    for (scope, expected) in [
        ("en", "Second, bound"),
        ("ru", "Second, bound"),
        ("de", "Zweite"),
    ] {
        let text = read_in(
            Some(scope),
            &User::preferring(&["en-US"]),
            &[ENGLISH.bound()],
            |ctx| Bound::SECOND.resolve(ctx).to_string(),
        );
        assert_eq!(text, expected, "under {scope}");
    }
}

/// A bound pack is read by its own catalog alone.
#[test]
fn a_bound_pack_is_read_by_its_own_catalog_alone() {
    let (own, other) = read_in(
        Some("en"),
        &User::preferring(&["en-US"]),
        &[ENGLISH_OF_ANOTHER.bound()],
        |ctx| {
            (
                Bound::SECOND.resolve(ctx).to_string(),
                Other::SECOND.resolve(ctx).to_string(),
            )
        },
    );
    assert_eq!(own, "Second");
    assert_eq!(other, "Second, bound");
}

/// A nested `Localizations` keeps the packs bound above it.
#[test]
fn a_nested_localizations_keeps_the_packs_above_it() {
    let (reader, captured) = probe(|ctx| Bound::FIRST.resolve(ctx).to_string());
    let t = Tester::mount(MediaQuery::new(
        User::preferring(&["ru-RU"]).data(),
        Localizations::new(locale("en"), Localizations::new(locale("ru"), reader))
            .message_packs([RUSSIAN.bound()]),
    ));
    assert_eq!(captured.borrow_mut().take().as_deref(), Some("Первый"));
    t.finish();
}

/// `Messages::of` formats with the scope its build read, also later, from a
/// callback.
#[test]
fn a_callback_formats_with_the_messages_its_build_read() {
    let messages = read("de", Messages::of);
    assert_eq!(messages.text(Pending::BACK).as_str(), "Zurück");
    assert_eq!(
        messages.text(Pending::rows_selected(2)).as_str(),
        "2 rows selected"
    );
}

/// The directory this file lies in, in the workspace and in a crate that
/// includes it by path alike.
fn tests_dir() -> PathBuf {
    let here = Path::new(file!());
    let here = if here.is_absolute() {
        here.to_path_buf()
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(here)
    };
    here.parent()
        .expect("BUG: a file lies in a directory")
        .to_path_buf()
}

fn file_tags(dir: &Path) -> Vec<String> {
    let mut tags: Vec<String> = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("{}: {error}", dir.display()))
        .filter_map(|entry| {
            let path = entry.expect("a directory entry").path();
            (path.extension()? == "toml")
                .then(|| path.file_stem()?.to_str().map(str::to_owned))
                .flatten()
        })
        .collect();
    tags.sort_unstable();
    tags
}

/// Every file of the catalog's directory is a locale the macro read: a file
/// added beside them rebuilds nothing, so this test sees it.
#[test]
fn every_locale_file_is_a_locale_of_its_catalog() {
    let dir = tests_dir().join("../l10n");
    let mut tags: Vec<String> = WidgetsMessages::DEF
        .locales()
        .map(|locale| locale.tag.to_owned())
        .collect();
    tags.sort_unstable();
    assert_eq!(file_tags(&dir), tags);
}

mod isolation {
    flui_widgets::catalog!(pub Isolation, "messages/isolation", source = "en");
}

/// A value is isolated only where directions can mix: a left-to-right value
/// stays bare in a left-to-right message and is a left-to-right isolate in a
/// right-to-left one; a value that holds a right-to-left code point is a
/// first-strong isolate; every value of a marked message is one.
#[test]
fn a_value_is_isolated_only_where_directions_can_mix() {
    use isolation::Isolation;
    let named = |scope: &str, name: &'static str| {
        read(scope, move |ctx| {
            Isolation::named(name).resolve(ctx).to_string()
        })
    };
    assert_eq!(named("en", "Alice"), "Hello, Alice");
    assert_eq!(named("en", "אליס"), "Hello, \u{2068}אליס\u{2069}");
    assert_eq!(named("ar", "Alice"), "مرحبا \u{2066}Alice\u{2069}");
    assert_eq!(named("ar", "אליס"), "مرحبا \u{2068}אליס\u{2069}");
    assert_eq!(
        read("en", |ctx| Isolation::marked("Alice")
            .resolve(ctx)
            .to_string()),
        "שלום \u{2068}Alice\u{2069}"
    );
    // A number is left to right: in a marked message it is a left-to-right isolate, or the
    // bidi algorithm would draw it to the left of the right-to-left text before it.
    assert_eq!(
        read("en", |ctx| Isolation::counted(5).resolve(ctx).to_string()),
        "שלום \u{2066}5\u{2069}"
    );
}

/// Two readers of one scope under two `MediaQuery`s write each its own
/// user's formats.
#[test]
fn a_reader_under_another_media_query_writes_its_own_formats() {
    let (indian, indian_read) = probe(|ctx| Numbers::number(MILLION).resolve(ctx).to_string());
    let (german, german_read) = probe(|ctx| Numbers::number(MILLION).resolve(ctx).to_string());
    let t = Tester::mount(MediaQuery::new(
        User::preferring(&["en-IN"]).data(),
        Localizations::new(
            locale("en"),
            flui_widgets::Column::new(vec![
                indian.boxed(),
                MediaQuery::new(User::preferring(&["de-DE"]).data(), german).boxed(),
            ]),
        ),
    ));
    assert_eq!(
        indian_read.borrow_mut().take().as_deref(),
        Some("12,34,567")
    );
    assert_eq!(
        german_read.borrow_mut().take().as_deref(),
        Some("1.234.567")
    );
    t.finish();
}

/// What a delegate loads, named by the delegate that loaded it.
#[derive(Debug)]
struct Greeting(&'static str);

#[derive(Debug)]
struct GreetingDelegate(&'static str);

impl flui_widgets::LocalizationsDelegate for GreetingDelegate {
    type Resources = Greeting;

    fn is_supported(&self, _: &Locale) -> bool {
        true
    }

    fn load(&self, _: &Locale) -> Greeting {
        Greeting(self.0)
    }
}

/// A scope of one locale whose delegate list a signal picks.
#[derive(Clone, StatefulView)]
struct Delegated {
    second: flui_testing::fixture::SharedSignal<bool>,
    delegates: [flui_widgets::BoxedLocalizationsDelegate; 2],
    seen: Rc<RefCell<Option<&'static str>>>,
}

struct DelegatedState {
    second: Signal<bool>,
}

impl StatefulView for Delegated {
    type State = DelegatedState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        DelegatedState {
            second: self.second.bind(ctx),
        }
    }
}

impl ViewState<Delegated> for DelegatedState {
    fn build(&self, view: &Delegated, ctx: &dyn BuildContext) -> impl IntoView {
        let delegate = view.delegates[usize::from(self.second.get(ctx))].clone();
        let reader = Probe {
            read: Rc::new(|ctx: &dyn BuildContext| {
                Localizations::maybe_of::<Greeting>(ctx)
                    .map_or("no greeting", |greeting| greeting.0)
            }),
            captured: Rc::clone(&view.seen),
        };
        Localizations::new(locale("en"), reader).delegates([delegate])
    }
}

/// A scope that keeps its locale and packs but gets another delegate list loads that list's
/// resources: the subtree reads the new delegate's, not the old one's.
///
/// Fails if the scope keeps the resources it loaded while its locale and packs stay.
#[test]
fn a_new_delegate_list_in_the_same_locale_loads_its_resources() {
    let view = Delegated {
        second: flui_testing::fixture::SharedSignal::new(false),
        delegates: [
            flui_widgets::BoxedLocalizationsDelegate::new(GreetingDelegate("first")),
            flui_widgets::BoxedLocalizationsDelegate::new(GreetingDelegate("second")),
        ],
        seen: Rc::default(),
    };
    let mut t = flui_testing::scenario::Tester::mount_unobserved(
        view.clone(),
        flui_testing::scenario::TestWindow::default(),
    );
    t.pump();
    assert_eq!(view.seen.borrow_mut().take(), Some("first"));
    view.second.set(true);
    t.pump();
    assert_eq!(
        view.seen.borrow_mut().take(),
        Some("second"),
        "the scope loaded the new delegate"
    );
    t.finish();
}
