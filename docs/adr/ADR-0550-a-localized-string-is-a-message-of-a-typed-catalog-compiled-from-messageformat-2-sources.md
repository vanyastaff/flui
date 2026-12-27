# ADR-0550: A localized string is a message of a typed catalog compiled from MessageFormat 2 sources

- **Status:** Proposed (2026-12-27)
- **Date:** 2026-12-27
- **Related:** [ADR-0028](ADR-0028-design-system-decoupling-contract.md) (the localizations
  substrate lives below both design systems),
  [ADR-0173](ADR-0173-complete-locale-identity-and-resource-selection.md) (the locale a
  `Localizations` resolves),
  [ADR-0278](ADR-0278-regional-formats-are-the-unicode-locale-extension-keys.md) (the user's
  digits reach a formatter as `-u-nu-`),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (a resource loaded off the owner thread is a worker result),
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (no process-global locale),
  [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  (a rule is held by the compiler first)
- **Sources:** `unicode-org/message-format-wg@7f142fb4f1f5ea6ab1eb34ce2b87e918ca9fd331` (tag
  `LDML48.2`), `flutter/flutter@3.50.1`,
  `flutter/website@f8b51edf2d20a1b9601f1f47747a9dc9b7acc3cc`,
  `forest-rs/message-format@26d3eadc27f001a1979c13d48efce24b1c540078` (tag
  `message-format-0.2.0`), cited inline

## Context and problem statement

The strings FLUI's own widgets show or say (a tooltip, a semantics label, a menu item) come from
one trait in `flui-widgets`. The facts below are read at `ef77dfebb`.

| Fact | Evidence |
|---|---|
| `WidgetsLocalizations` has 33 required methods: the text direction, 28 strings returned as `&'static str` and 4 built with `format!` | `crates/flui-widgets/src/localization/widgets_localizations.rs:24`, `:195`, `:201`, `:214`, `:248` |
| No language but English has a string. `GlobalWidgetsLocalizations` forwards every method to the English default and differs only in direction | `crates/flui-widgets/src/localization/global_widgets_localizations.rs:16`, `:43` |
| A string is `&'static str`, so a set of strings loaded while the application runs cannot implement the trait without leaking | `widgets_localizations.rs:29` |
| "Page 2 of 4" is `format!("Page {page} of {page_count}")`: ASCII digits and English word order in every locale, and no plural form anywhere | `widgets_localizations.rs:201` |
| 20 production sites read the trait: 13 in `flui-widgets`, 7 in `flui-material`. Four panic when no `Localizations` is above them; the others each write their own English fallback, and the editing commands repeat four English literals beside the default | `crates/flui-widgets/src/popup_menu.rs:743`, `text/selection_menu/toolbar_items.rs:305`, `toolbar_pages.rs:191`, `packages/flui-material/src/selection_toolbar.rs:214`; `crates/flui-widgets/src/text/selection_menu/mod.rs:532` |
| Five types implement the trait. The three in tests each write all 33 methods to change at most five strings | `crates/flui-widgets/tests/modal_barrier.rs:338`, `tests/page_view.rs:905`, `packages/flui-material/tests/common/mod.rs:111` |
| "Loading" is a literal in seven places. Six are constructors that have no build context, so no trait method can reach them, and each allocates the `String` on every construction | `crates/flui-widgets/src/controls/activity_indicator.rs:92`, `motion/shimmer.rs:95`, `packages/flui-material/src/progress_indicator/circular.rs:61`, `linear.rs:94`, `loading.rs:167`, `wavy.rs:131`, `packages/flui-cupertino/src/activity_indicator.rs:298` |
| A percentage is `format!("{percent}%")` in three places | `crates/flui-widgets/src/scroll/interactive_viewer/semantics_node.rs:42`, `packages/flui-material/src/progress_indicator/mod.rs:89`, `packages/flui-cupertino/src/activity_indicator.rs:303` |
| The design systems name their missing strings as deferrals: a dialog without a title has no name, and a tab has no "Tab 2 of 4" | `packages/flui-material/src/dialog.rs:351`, `navigation_bar.rs:250`, `tabs.rs:294`, `app.rs:152`, `packages/flui-cupertino/src/app.rs:123` |
| `Localizations::new` asserts that a delegate produces the widgets resource, and its build panics without one | `crates/flui-widgets/src/localization/localizations.rs:266`, `:375` |
| The user's digits are carried as `-u-nu-`, and ADR-0278 names `icu_decimal` as the formatter that takes them; nothing formats a number for a locale yet | ADR-0278 §2 and its Consequences |
| The ICU4X 2.4.0 cohort is in the graph through Parley and `icu_segmenter` (`icu_locale_core`, `icu_provider`, `icu_locale_fallback`, `zerovec`); `icu_plurals` and `icu_decimal` are not | `Cargo.lock`, `Cargo.toml:579` |
| An application's languages are a compile-time fact of every crate in its build: `flui` writes `[app] languages` of `flui.toml` into the project's `[env]` as `FLUI_APP_LANGUAGES` | `crates/flui-runtime/src/ui_runtime/application_locales.rs:16`, `crates/flui-cli/src/config.rs:593` |

After 0.2.0 the trait is published API: a method added to it breaks every implementation outside
the workspace, and a string kept out of it is hard-coded English.

Which shape holds the strings of `flui-widgets`, `flui-material` and `flui-cupertino`, so that a
language is data, a number and a plural follow the locale, a constructor without a context can
name a string, and a string added after 0.2.0 breaks nobody?

## Decision drivers

- A string added after 0.2.0 is not a breaking change, for an application and for a translation
  made outside the workspace.
- A translation that lacks a message, names another argument or leaves out a plural form its
  language has fails the build that includes it, not a user's screen.
- A language is bytes. It adds no code, and a language an application does not ship adds nothing.
- Plural forms, ordinals and digits come from CLDR through the ICU4X cohort the text stack already
  links: one locale stack in the binary.
- The fallback when no `Localizations` is above a widget, or a language lacks a string, is decided
  once where a message is resolved, not at each reader.
- Resolving a string in a build runs no user code, takes no lock and allocates nothing but its
  output (the frame path is synchronous).
- No process-global locale (ADR-0097): two windows of one process may show two languages.
- The strings both design systems share have one copy below them (ADR-0028).

## Considered options

1. **Typed catalogs compiled from MessageFormat 2 sources.** A `catalog!` macro compiles source
   files into packs of bytes and a type whose items name the messages; a message is a `Copy`
   value resolved in the build.
2. **A resource trait for each design system**, as Flutter has `MaterialLocalizations` and
   `CupertinoLocalizations` beside `WidgetsLocalizations`. The conventional option.
3. **One trait that grows**: every new string is a method of `WidgetsLocalizations`.
4. **Fluent at run time** (`fluent-bundle`), with `i18n-embed-fl` for checked keys.
5. **`rust-i18n`**: `t!("key")` over YAML, JSON or TOML files.
6. **A MessageFormat 2 interpreter at run time**: `message-format`, `mf2` or `mf2-rs`.

## Decision

Chosen option: 1, because it is the one option where a new string is additive, a broken
translation fails to compile, and a language is data read by a fixed walk with no parser, no
string key and no interpreter in the application. The shape is the one Xcode 26 generates from a
String Catalog: a static item for a string, a function with named arguments for a string with
placeholders, resolved later against the user's language (More information).

### §1 A source file is TOML whose values are MessageFormat 2 messages

MessageFormat 2 defines a message, not a file of messages: the specification's parts are syntax,
formatting, errors, functions, the `u:` namespace and the data model
(`unicode-org/message-format-wg@7f142fb4 spec/intro.md`). A catalog's directory holds one TOML
file for each locale, named by its BCP 47 tag:

```toml
# crates/flui-widgets/l10n/en.toml
[messages]
back = 'Back'
loading = 'Loading'
# The 1-based place of a tab among its bar's tabs.
tab_position = 'Tab {$index :integer} of {$count :integer}'
rows_selected = '''
.input {$count :integer}
.match $count
one {{{$count} row selected}}
*   {{{$count} rows selected}}'''
```

A key is `[a-z][a-z0-9_]*` and no Rust keyword. A TOML literal string does no escaping, so a
message is written as the specification writes it; a comment is a note to the translator. `taplo`
formats the files in the `checks` job as it does every other TOML file.

The compiler accepts a stated profile of the LDML 48.2 syntax: simple and complex messages,
`.input`, `.local`, `.match` over at most four selectors and 64 variants, at most eight
arguments, and the functions `:string` and `:integer` with the options `select` (`plural`,
`ordinal`, `exact`) and `useGrouping`. A variable with no annotation is a string. Markup, the
`u:` options and every other function are refused with an error that names the construct: a
message outside the profile never compiles to something else. Widening the profile is additive,
since the specification's stability policy keeps a valid message valid and its meaning unchanged
(`spec/intro.md`, "Stability Policy"). A percentage is the message
`percent = '{$value :integer}%'`, whose translation places the sign; `:percent` joins the profile
when ICU4X formats one outside `icu_experimental`.

### §2 `catalog!` generates a type whose items are the messages

```rust
// crates/flui-widgets/src/localization/widgets_messages.rs
catalog!(pub WidgetsMessages, "l10n", source = "en", gate = "l10n-");

// Outline of what it generates. `WidgetsMessages` has no value.
impl WidgetsMessages {
    pub const BACK: Message = /* … */;
    pub const LOADING: Message = /* … */;
    pub fn tab_position(index: impl Into<Integer>, count: impl Into<Integer>)
        -> Message<(Integer, Integer)>;
    pub fn actions_for<'a>(target: &'a str) -> Message<(&'a str,)>;
    pub fn bind(pack: &Pack) -> BoundPack;                       // §7
}
impl Catalog for WidgetsMessages { const DEF: &'static CatalogDef = /* … */; }
```

```rust
// flui_widgets::localization
#[derive(Clone, Copy, PartialEq)]
pub struct Message<A = ()> { /* &'static CatalogDef, the message's index, its arguments */ }
pub struct Integer { /* a sign and a u64: every i64 and u64, and usize */ }
```

A message without arguments is a `const`; one with arguments is a function whose parameters are
the source message's variables in the order they first appear: `Integer` for `:integer`, `&str`
for a string. `Message<A>` is `Copy` for every argument list. `catalog!` lives in `flui-macros`
and is exported by `flui-widgets`, `flui-sdk` and the facade, so an application's own strings use
the same catalog and the same scope with no registration.

The macro reads the files under `CARGO_MANIFEST_DIR`, as `#[flui::main]` reads the manifest
(`crates/flui-macros/src/entry/declares.rs:184`), and emits an `include_bytes!` of each so that an
edit rebuilds the crate.

### §3 A translation is complete or it does not compile

For each locale file, against the source locale, each of these is a compile error that names the
file, the key and the locale:

- a message the source has and the file lacks, unless the file lists it under `pending`, and a
  message the file has and the source lacks;
- a variable the source message does not declare, or one declared with another function;
- a `.match` on a plural or ordinal selector that has no variant for a category the locale's
  CLDR rules select (`one`, `few` and `many` in Russian), or has one for a category they never
  select (`few` in English);
- a message outside the profile of §1, and a message the specification makes a syntax or data
  model error.

The source file is held to the last two.

```toml
# l10n/de.toml
pending = ["rows_selected"]      # read from the source until translated
[messages]
back = 'Zurück'
```

`pending` is the exception written at its site: a listed message resolves from the source locale,
a key both listed and translated is an error, and `CatalogDef` counts the pending messages of
each locale. The macro reads the categories from `icu_plurals` with its compiled data, the crate
and version the application formats with, so the check and the run time cannot disagree about a
language's rules.

### §4 A language is a pack of bytes, validated by one `const fn`

```rust
#[derive(Clone)]
pub struct Pack { /* &'static [u8] or Arc<[u8]>, validated */ }
impl Pack {
    pub const MAX_BYTES: usize = 1 << 20;
    pub const fn try_from_static(bytes: &'static [u8]) -> Result<Self, PackError>;
    pub fn try_from_bytes(bytes: Vec<u8>) -> Result<Self, PackError>;
    pub fn locale(&self) -> &str;
}
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PackError { TooLarge { len: usize }, Truncated, Magic, Format(u8), Offsets,
                     Program { message: u16 }, Text { message: u16 } }
```

A pack is little-endian: a header (magic, format version, the message count), the locale tag, a
table of `u32` offsets, the messages' names (in a pack made by `pack!`, §7) and the programs. A
program is the message as a walk: its argument kinds, an optional selection table whose rows
stand in the order the specification prefers them (an exact key, a category, `*`) and whose last
row is all wildcards, then runs of text and argument slots. It has no jump backwards, so
formatting is linear in its bytes and needs no fuel.

`try_from_static` and `try_from_bytes` run the same validator before any message is read, in this
order: the length against `MAX_BYTES`; the header, magic and format version; the tables' extents
from the counts, in checked arithmetic; offsets ascending and ending at the programs' end; then
each program once: known operations, lengths inside the program, UTF-8 text, argument indexes
below the arity, a selection table that ends in the wildcard row. A `Pack` therefore formats
without `unsafe`, and a slice it takes cannot leave its bytes. `Pack` is `Send + Sync` and is the
worker result of ADR-0323 §2 when an application reads one from a file or the network.

`catalog!` emits each pack as a byte string and a `static` of type `Pack` initialized through
`try_from_static`, whose `Err` arm is a `panic!`. The compiler evaluates the initializer, so the
writer in `flui-macros` and the reader in `flui-widgets` agree or the crate that invokes the macro
does not compile.

The source locale's pack is always linked. With `gate = "l10n-"`, the pack of locale `de-AT` is
linked under the feature `l10n-de` of its crate (the language subtag), and the facade's `l10n-de`
enables the feature of each catalog crate it builds. For each gated language the macro also emits

```rust
#[cfg(not(feature = "l10n-de"))]
const _: () = assert!(!declares(option_env!("FLUI_APP_LANGUAGES"), "de"),
    "`[app] languages` of flui.toml names `de`: enable the `l10n-de` feature of flui");
```

so an application that declares a language FLUI has a pack for, with the feature off, does not
compile. A declared language FLUI has no pack for passes: the application supplies it (§7) or
shows the source locale.

### §5 A message is resolved against the `Localizations` above its reader

```rust
impl<A: Arguments> Message<A> {
    pub fn resolve(self, ctx: &dyn BuildContext) -> MessageText;   // registers the dependency
}
#[derive(Clone)]
pub struct Messages { /* the scope's shared state, or none */ }
impl Messages {
    pub fn of(ctx: &dyn BuildContext) -> Self;                     // registers the dependency
    pub fn text<A: Arguments>(&self, message: Message<A>) -> MessageText;
    pub fn write<A: Arguments>(&self, message: Message<A>, out: &mut String);
}
pub struct MessageText { /* a str of a pack, or the formatted String */ }   // Deref<Target = str>

#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum Localized { Literal(Rc<str>), Message(Message) }
impl Localized { pub fn resolve(&self, ctx: &dyn BuildContext) -> MessageText; }
// From<&str>, From<String>, From<Rc<str>>, From<Message>
```

`Localizations` computes, once for a locale, the CLDR fallback chain of that locale
(`icu_locale_fallback::LocaleFallbacker`: `de-AT`, `de`) and keeps it with the formatters of §6
in the state its scope publishes. It replaces that state when the locale, the numbering system or
the list of bound packs changes, and only then do its readers rebuild.

The first read of a catalog in a scope builds that catalog's table, one entry for each message:
for each locale of the chain, the bound packs in their order and then the catalog's linked pack,
then the source locale; the first that holds the message. Later reads index the table. Fallback is
by message, so a pack that holds three strings supplies three. The table is keyed by the
catalog's `CatalogKey`, a value the macro computes from the package, the catalog's name and its
messages' signatures, compared by value: a catalog linked twice (a hot-reloaded library) is one
catalog.

With no `Localizations` above the reader, every message resolves from its catalog's source pack
with the root locale's digits. This is the one fallback, and it cannot fail, so no reader writes
its own and none panics.

A value that outlives the build (an announcement made from a gesture callback) clones the
`Messages` it read in the build and calls `text` later. A widget whose constructor has no context
holds a `Localized` and resolves it where it builds:

```rust
pub fn new() -> Self { Self { value: None, label: WidgetsMessages::LOADING.into(), /* … */ } }
pub fn label(mut self, label: impl Into<Localized>) -> Self;
```

`resolve`, `text` and `write` go through one function that is not generic, which takes the
arguments as a slice.

### §6 Numbers and plural forms are ICU4X's, built for the scope

`icu_plurals` and `icu_decimal` join the workspace at the cohort's version, with
`default-features = false` and `compiled_data`.

- **Digits and grouping** follow the reader's scope: one `DecimalFormatter` for
  `RegionalFormats::apply_to(&locale)` (ADR-0278 §2), so `ar-EG` with `-u-nu-latn` writes Latin
  digits and with `-u-nu-arab` Arabic-Indic ones.
- **Plural and ordinal categories** follow the translation: a message resolved from the `en` pack
  under a Japanese scope selects with English rules. The scope builds `PluralRules` for a
  translation language on its first use and keeps it. `message-format` shipped the other rule and
  corrected it in 0.2.0, where "an English fallback for a Japanese request now says `1 item`
  instead of `1 items`" (its `CHANGELOG.md`).
- **Direction** follows the specification's default strategy (`spec/formatting.md`, "Handling
  Bidirectional Text"). A message's direction is its pack's locale's. A value whose direction is
  left to right is written bare in a left-to-right message and between U+2066 and U+2069 in a
  right-to-left one. An integer is such a value, and so is a string argument that holds no code
  point of the ranges UAX #9 gives a right-to-left default class and no bidi control. Any other
  string argument has no known direction and is written between U+2068 and U+2069. "Actions for
  Alice" in English therefore holds no control character.
- `Localizations` no longer asks a resource for the text direction: it is `Locale::is_rtl` of the
  resolved locale, and an application that needs another wraps its content in `Directionality`.

### §7 An application binds packs of its own

```rust
static RU: Pack = pack!(flui::widgets::WidgetsMessages, "ru", "l10n/flui-widgets.ru.toml");

WidgetsApp::new(home).message_packs([WidgetsMessages::bind(&RU)])
```

```rust
pub struct BoundPack { /* a pack, its catalog's key, the messages it supplies */ }
impl BoundPack { pub fn refused(&self) -> &[Refusal]; }
#[non_exhaustive] pub struct Refusal { pub message: Box<str>, pub reason: RefusalReason }
#[non_exhaustive] pub enum RefusalReason { UnknownMessage, Arguments }
```

A bound pack is the one way to change a string, add a language FLUI has no pack for, or load a
language while the application runs. It may hold any subset of the catalog's messages and carries
their names. `pack!` checks the file against the catalog at compile time with the rules of §3,
without the missing-message rule: `catalog!` exports the catalog's messages and their argument
kinds as a macro, which `pack!` expands through. `bind` matches the pack's names to the catalog's
messages once. A name the catalog does not have, or a message whose argument kinds differ, is
left out and listed in `refused`; the other messages of the pack still bind, so a pack built
before a message was added, or after one was removed, keeps supplying the rest. A pack made for
another catalog binds nothing, and each of its names is refused. `MaterialApp` and `CupertinoApp`
pass `message_packs` on.

### §8 A string lives in the catalog of the lowest crate that has its reader

`WidgetsMessages` in `flui-widgets` holds every string a widget of that crate reads and every
string both design systems read: back, delete, dismiss, loading, `tab_position`, the name of a
dialog without a title. `MaterialMessages` and `CupertinoMessages` hold only the strings of
widgets that exist in one design system. Flutter keeps "Alert" and the tab's position twice
(`flutter/flutter@3.50.1 packages/flutter/lib/src/material/material_localizations.dart:116`,
`:203`; `packages/flutter/lib/src/cupertino/localizations.dart:185`, `:193`).

A catalog type has no value and nobody implements anything for it, so a message added to it is a
new item. A changed argument list is a breaking change of that one accessor. The trait `Catalog`
is implemented only by the macro's output.

### §9 The trait and its forms go

`WidgetsLocalizations`, `BoxedWidgetsLocalizations`, `DefaultWidgetsLocalizations`,
`DefaultWidgetsLocalizationsDelegate`, `GlobalWidgetsLocalizations`,
`GlobalWidgetsLocalizationsDelegate` and `flui-material`'s `ambient_strings::localized` are
deleted in the change that brings the catalog, with every reader moved. `Localizations::new`
takes no required delegate. `LocalizationsDelegate` and `Localizations::of::<R>` stay for an
application's resources that are not messages.

### Failure paths

- **No user code.** Resolving and formatting call no callback, no `Display`, no `Into` and emit no
  `tracing` event: the arguments are integers and string slices, converted by the caller before
  the call. The scope's table and rules are in `RefCell`s borrowed only inside the module, around
  code that is FLUI's or ICU4X's, so no re-entry finds them borrowed.
- **A locale ICU4X cannot parse** (a private-use or grandfathered tag) formats with the root
  locale. The compiled data holds the root, so building a formatter for it is
  `expect("BUG: the compiled CLDR data holds the root locale")`.
- **Arithmetic.** `Integer` holds every `i64` and `u64`; `i64::MIN` keeps its magnitude. A value
  below 10^8 formats with no heap use (`fixed_decimal::Decimal` keeps eight digits inline). Pack
  offsets are `u32` under a length already bounded by `MAX_BYTES`, and every extent is a checked
  sum.
- **Bounds.** A pack: 1 MiB, 65 535 messages, eight arguments, four selectors, 64 variants. A
  scope: one table for each catalog read in it and one rule set for each translation language,
  both bounded by what the binary links and what the application bound.
- **A damaged pack** is refused whole by `try_from_bytes` with a `PackError`, which is
  `Send + Sync + 'static`. Nothing of it is formatted.
- **A scope replaced** while a callback holds an older `Messages`: the callback formats in the
  language it was built under, and the rebuild its reader got gives the next callback the new one.

### Targets

| Target | Bar | Held by |
|---|---|---|
| Resolve a message without arguments, after the first read of its catalog in the scope | 0 allocations, 1 `depend_on`, no hash lookup (at `ef77dfebb`: a `TypeId` hash lookup, an `Rc` clone and a downcast, `localizations.rs:318`) | `messages::a_message_resolves_without_the_heap` |
| First read of a catalog in a scope | 1 allocation, 8 bytes a message | the same test |
| Format `tab_position(2, 4)` | 1 allocation, the output | `messages::a_formatted_message_allocates_its_output_alone` |
| Construct an indicator with its default label | 0 allocations for the label (at `ef77dfebb`: 1) | `messages::a_default_label_asks_nothing_of_the_heap` |
| A broken translation | each case of §3 refuses to compile, naming file, key and locale | trybuild `crates/flui-widgets/tests/compile_fail/catalog_*.rs` |
| Plural forms and digits | Russian 1, 2, 5, 21 select `one`, `few`, `many`, `one`; `-u-nu-arab` and `-u-nu-latn` write different digits; an English fallback under `ja` selects `one` for 1 | `messages::a_message_selects_by_its_translation_and_writes_its_scopes_digits` |
| A pack of text-only messages | its text plus at most 12 bytes a message plus 64; no code | `messages::a_pack_costs_its_text_and_a_fixed_part` |
| A language whose feature is off | not linked, and `CatalogDef` does not list it | `messages::a_gated_language_is_absent_without_its_feature` |
| Binary size with `en` alone | `counter_release_bytes` and `counter_wasm_bytes` each grow by at most 96 KiB, 0.4% of 24 546 728. The CLDR plural and decimal data of every locale is 66 638 bytes of source literals in `icu_plurals_data` and `icu_decimal_data` 2.4.0 | the `size` job on the branch, its delta stated beside the moved lines of `perf/size.toml` |
| Packages added to the default graph | 5: `icu_plurals`, `icu_plurals_data`, `icu_decimal`, `icu_decimal_data`, `fixed_decimal` | `crates_*` of `perf/size.toml`, the `deps` job |
| A damaged pack | every prefix of a valid pack and every change of one byte of its header and tables is refused, or yields a pack every message of which formats; a pack over `MAX_BYTES` is refused from its length | `messages::a_damaged_pack_is_refused_or_formats_within_its_bytes` |
| A message added to a catalog | a pack bound before it existed still binds, and that message resolves from the source | `messages::a_pack_older_than_a_message_supplies_the_rest` |

### Consequences

- Good, because a new string is one line of TOML and one generated item, and breaks no
  application and no translation.
- Good, because the six constructors stop allocating their default label, the readers' own
  English fallbacks and the four panics go, and one function decides what a missing language
  shows.
- Good, because the first number FLUI formats takes the user's digits from ADR-0278 as that
  record intended.
- Good, because an application's own strings use the same macro, check and scope.
- Bad, because `flui-macros` gains a MessageFormat 2 parser of its own and, on the build host,
  `icu_plurals`. The parser is held by the working group's test suite (Confirmation).
- Bad, because a message outside the profile of §1 is refused until the profile grows:
  dates, currencies and fractions are not formatted by a message yet.
- Bad, because an application names a language twice, in `flui.toml` and as a feature. §4 turns
  the disagreement that loses strings into a compile error.
- Bad, because a label with a right-to-left argument carries isolate characters, and a test or an
  agent that matches such a label matches them too.
- Neutral, because this decides the mechanism. Which languages FLUI ships, and where their
  translations come from, is a separate decision; each language is one file and one feature.
- Neutral, because no tool writes a pack to a file yet. Until one does, `try_from_bytes` is
  reached by an application that carries the bytes of a `pack!` over its own channel.

### Confirmation

- The compiler: the items of a catalog type (a message that does not exist, a wrong argument
  count or kind, does not compile); the `const` evaluation of every linked pack through
  `Pack::try_from_static` (§4); the `FLUI_APP_LANGUAGES` assertion (§4); `#[non_exhaustive]` on
  `Localized`, `PackError`, `Refusal` and `RefusalReason`.
- trybuild, `crates/flui-widgets/tests/compile_fail/`: `catalog_missing_message`,
  `catalog_extra_message`, `catalog_undeclared_argument`, `catalog_retyped_argument`,
  `catalog_uncovered_plural_category`, `catalog_unselected_plural_category`,
  `catalog_function_outside_the_profile`, `catalog_pending_and_translated`,
  `pack_unknown_message`, `declared_language_without_its_feature`. The suites run on `main`, so
  the change runs them before its pull request.
- `flui-macros`, `catalog::conformance::the_working_groups_cases_parse_select_and_refuse_as_stated`
  runs `test/tests/syntax.json`, `syntax-errors.json`, `data-model-errors.json`,
  `pattern-selection.json`, `functions/integer.json`, `functions/string.json` and `bidi.json` of
  `unicode-org/message-format-wg@7f142fb4`, vendored beside the test. A case that uses a construct
  outside the profile must be refused as outside the profile, not parsed otherwise.
- `flui-widgets`, module `messages` of `tests/main.rs`: the tests the Targets table names, and
  `a_message_resolves_from_its_source_with_no_localizations_above`,
  `a_bound_pack_supplies_its_messages_and_the_linked_pack_the_rest`,
  `a_pack_refuses_a_name_and_an_argument_kind_its_catalog_lacks`,
  `a_string_argument_is_isolated_only_where_directions_can_mix`,
  `a_callback_formats_with_the_messages_its_build_read`.
- `flui-widgets`, `every_locale_file_is_a_locale_of_its_catalog` compares the files under `l10n/`
  with `CatalogDef`, since the macro cannot see a file added beside the ones it read.
- `flui-material` and `flui-cupertino`: `a_tab_says_its_place_among_the_tabs`,
  `a_dialog_without_a_title_is_named`, `an_indicator_is_labelled_in_the_scopes_language`.
- CI: `taplo` over the source files, the `deps` and `size` jobs for the graph and the sizes, and
  `cargo deny` for the packages added (`Unicode-3.0`, already allowed).

### Migration

Each string method of the trait becomes a message of `WidgetsMessages` with the same English
text. The four formatted methods become six messages, since a message has no optional argument:
`actions_for(target)` and `more_actions`, `page_position(page, count)`, `select_row(row)`,
`moved_item_to(item, position, count)` and `moved_to(position, count)`. `loading`,
`tab_position`, `alert_dialog` and `percent` are new. The 20 read sites become `resolve` calls,
the `label` those six constructors fill becomes `Localized`, and the three `German` test types
become bound packs.

The change rewrites the records that teach the trait: `crates/flui-widgets/ARCHITECTURE.md`,
`crates/flui-sdk/ARCHITECTURE.md`, `docs/crates.md`, `examples/gallery/coverage.toml`,
`crates/flui-sdk/tests/surface.rs` and the deferral notes of both design systems.

On acceptance this record supersedes:

- ADR-0323 §3, in the table "Go, with what replaces them", the item `WidgetsLocalizations` of the
  row that begins with `LocalizationsDelegate::Resources`. The rest of the row stands.
- ADR-0020 §6, the clause that names a barrier by "a string of the `WidgetsLocalizations` above
  the navigator": the barrier resolves `WidgetsMessages::DISMISS` or `DISMISS_MENU` where it is
  built.

It supersedes no decision of ADR-0278, ADR-0028 or ADR-0081. Their statements of fact are
rewritten in the same change: ADR-0278's consequence that nothing formats a number, and
ADR-0081's account of where `GlobalWidgetsLocalizationsDelegate` lives.

## Pros and cons of the options

### 1. Typed catalogs compiled from MessageFormat 2 sources

- Good, because the drivers on growth, completeness, data-only languages and one locale stack are
  each held by a shape of §2 to §6.
- Good, because the source syntax is a Unicode standard with a stability policy and a test suite,
  and translation tools that read it need no FLUI adapter.
- Bad, because the parser and the pack format are FLUI's to maintain.
- Bad, because the standard has no file container yet, so §1 chooses one.

### 2. A resource trait for each design system

- Good, because it is the shape Flutter authors know, and each design system owns its vocabulary.
- Bad, because every method added after 0.2.0 breaks each implementation outside the workspace.
  Flutter's `MaterialLocalizations` declares 157 abstract members
  (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/material_localizations.dart:55`),
  and an application's own locale implements all of them.
- Bad, because a language is code: one type for each locale and design system.
- Bad, because a plural form is a family of keys the caller picks from
  (`selectedRowCountTitleZero`, `One`, `Other` in
  `packages/flutter_localizations/lib/src/l10n/material_en.arb`), and nothing checks that a
  language has the forms it needs.
- Bad, because the strings both systems need exist twice (§8), and a constructor without a
  context still cannot name one.
- Bad, because where the translations live moved once already: Flutter 3.47 to 3.50 moved the
  delegates and strings out of `flutter_localizations` into `material_ui` and `cupertino_ui`
  (`flutter/website@f8b51edf sites/docs/src/content/release/breaking-changes/material-ui-and-cupertino-ui.md`,
  "Decoupled localizations").

### 3. One trait that grows

- Good, because it is the smallest change: the trait and its 20 readers exist.
- Bad, for every reason of option 2 but the duplicate strings, and the design systems' strings
  land in `flui-widgets`.

### 4. Fluent at run time

- Good, because Fluent is mature and translators know it; `fluent-bundle` 0.16.0 formats plurals
  and selectors.
- Bad, because the parser and resolver are in the application, a message is found by a string key
  and a call builds a `FluentArgs`.
- Bad, because it brings a second locale stack beside ICU4X: `unic-langid`, `intl-memoizer` and
  `intl_pluralrules` 7.0.2, last published on 2022-10-19 (its dependencies on crates.io).
- Bad, because `i18n-embed-fl` 0.10.1 checks a key and its arguments against the fallback
  language only, so a translation that lacks a message compiles.
- This is the safe default that newer work has passed: MessageFormat 2 is the successor its own
  specification names to ICU MessageFormat, with typed functions and a stability policy.

### 5. `rust-i18n`

- Good, because it is one macro and a directory of files.
- Bad, because the locale is process-global: `static CURRENT_LOCALE` (`rust-i18n` 4.2.4,
  `src/lib.rs:22`), which ADR-0097 forbids and two windows cannot share.
- Bad, because it has no plural selection and no number formatting.

### 6. A MessageFormat 2 interpreter at run time

- Good, because the whole specification is there, with dates and currencies, and three crates
  appeared in 2026: `mf2` 3.0.0 (first published 2026-09-26), `mf2-rs` 1.0.1 (2026-12-14, whose
  README states all 462 cases of the working group's suite pass) and `message-format` 0.2.0
  (2026-12-17), which compiles catalogs to a binary form, formats with ICU4X 2.4 and generates
  typed methods from a build script.
- Bad, because each has one owner and under four months of releases, and `message-format`
  changed which language's plural rules a fallback uses between 0.1 and 0.2.
- Bad, because a message is found by its string id at run time and a call returns a `Result`
  (`message-format` 0.2.0, `src/formatter.rs:229`, `:274`), so the reader, not the compiler,
  meets a missing message; the typed methods need a formatter value, so a constructor without a
  context still cannot name a string.
- Bad, because the interpreter is general: `message-format`'s `src/runtime/vm.rs` is 4 830 lines
  with fuel for its backward jumps, where §4's walk has none to bound.
- ICU4X has no MessageFormat 2 formatter: `icu_experimental` 0.7.0 holds `dimension`,
  `displaynames`, `duration`, `measure`, `personnames`, `relativetime`, `transliterate` and
  `units`.

## More information

- Unicode MessageFormat, LDML 48.2: `unicode-org/message-format-wg@7f142fb4` `spec/intro.md`
  (parts, "Stability Policy"), `spec/message.abnf`, `spec/functions/number.md` (`:integer`,
  "Number Selection", "Rule Selection"; `:percent` and `:currency` lose their Draft mark between
  the tags `LDML48` and `LDML48.2`), `spec/formatting.md` ("Handling Bidirectional Text"),
  `test/tests/`.
- Xcode 26 String Catalog symbols: "Strings with no placeholder can be accessed like any other
  static property. If a string contains a placeholder, Xcode generates a function instead, and
  uses the placeholder name as the argument label", on `LocalizedStringResource`. WWDC 2025,
  session 225, <https://developer.apple.com/videos/play/wwdc2025/225/>.
- crates.io, read on 2026-12-27: `icu_plurals` 2.4.0, `icu_decimal` 2.4.0 and `icu_experimental`
  0.7.0 (2026-10-22), `icu_locale_fallback` 2.4.0, `fixed_decimal` 0.7.3, `fluent-bundle` 0.16.0
  (2025-05-22), `intl_pluralrules` 7.0.2 (2022-10-19), `i18n-embed-fl` 0.10.1, `rust-i18n` 4.2.4,
  `mf2` 3.0.0, `mf2-rs` 1.0.1, `message-format` 0.2.0. The sizes and line counts above are from
  the published archives of those versions.
- Revisit the parser when ICU4X publishes a MessageFormat 2 parser or `message-format` reaches
  1.0: the parser is behind the macro, so replacing it changes no pack and no API. Revisit §1's
  container when LDML defines a resource format. Revisit the features of §4 if the languages of
  `FLUI_APP_LANGUAGES` alone should choose the linked packs.
