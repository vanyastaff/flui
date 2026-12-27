# ADR-0550: A localized string is a message of a typed catalog compiled from MessageFormat 2 sources

- **Status:** Proposed (2026-12-27)
- **Date:** 2026-12-27
- **Related:** [ADR-0028](ADR-0028-design-system-decoupling-contract.md) (the localizations
  substrate lives below both design systems),
  [ADR-0173](ADR-0173-complete-locale-identity-and-resource-selection.md) (the locale a
  `Localizations` resolves, and the `in`/`iw`/`ji` equivalences),
  [ADR-0278](ADR-0278-regional-formats-are-the-unicode-locale-extension-keys.md) (the user's
  formats reach a reader through `MediaQuery` and a formatter as `-u-` keys),
  [ADR-0394](ADR-0394-application-code-reloads-as-an-image-the-element-tree-adopts.md) (a reloaded
  image brings its own catalogs),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  (the scope's state is owner-local; its §4 names the trait),
  [ADR-0020](ADR-0020-transition-modal-route-seam.md) and
  [ADR-0216](ADR-0216-gesture-alternatives.md) (each names a string of the trait),
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (no process-global locale),
  [ADR-0081](ADR-0081-workspace-tiers-and-reach-facts.md) (what a crate's graph may reach),
  [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  (a rule is held by the compiler first)
- **Sources:** `unicode-org/message-format-wg@7f142fb4f1f5ea6ab1eb34ce2b87e918ca9fd331` (tag
  `LDML48.2`), `flutter/flutter@ae9b586f34` (tag `3.50.1`),
  `flutter/website@f8b51edf2d20a1b9601f1f47747a9dc9b7acc3cc`,
  `forest-rs/message-format@26d3eadc27f001a1979c13d48efce24b1c540078` (tag
  `message-format-0.2.0`), issues of `flutter/flutter` and `slint-ui/slint`, cited inline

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
| `Localizations` is a `StatelessView`: it builds its resources again on every build, its scope notifies on the locale alone, and its build panics without a delegate for the widgets resource | `crates/flui-widgets/src/localization/localizations.rs:229`, `:213`, `:354`, `:266`, `:375` |
| The user's digits and formats region are carried as `-u-nu-` and `-u-rg-`. They reach a reader as a field of `MediaQuery` that the reader depends on alone, not through `Localizations`; nothing formats a number for a locale yet | ADR-0278 §2 and its Consequences, `crates/flui-platform/src/preferences/regional.rs:366` |
| The ICU4X 2.4.0 cohort is in the graph through Parley and `icu_segmenter` (`icu_locale_core`, `icu_provider`, `icu_locale_fallback`, `zerovec`); `icu_plurals` and `icu_decimal` are not | `Cargo.lock`, `Cargo.toml:579` |
| An application's languages are a compile-time fact of every crate in its build: `flui` writes `[app] languages` of `flui.toml` into the project's `[env]` as `FLUI_APP_LANGUAGES`, and `flui-runtime`, a dependency of the application, already reads it with `option_env!` | `crates/flui-runtime/src/ui_runtime/application_locales.rs:16`, `crates/flui-cli/src/config.rs:593`, `:634` |
| An application that declares languages supports those; one that declares none supports US English alone unless it gives `supported_locales` | `crates/flui-widgets/src/app/widgets_app.rs:255`, `:290`, `:313` |
| `flui-macros` is built for the host before every crate that derives a view. Its dependencies are `proc-macro2`, `quote`, `syn`, `proc-macro-crate` and `toml_edit` | `crates/flui-macros/Cargo.toml` |

After 0.2.0 the trait is published API: a method added to it breaks every implementation outside
the workspace, and a string kept out of it is hard-coded English.

Which shape holds the strings of `flui-widgets`, `flui-material` and `flui-cupertino`, so that a
language is data, a number and a plural follow the locale, a constructor without a context can
name a string, and a string added after 0.2.0 breaks nobody?

## Decision drivers

- A string or a language added after 0.2.0 is not a breaking change, for an application and for a
  translation made outside the workspace.
- A translation that lacks a message, names another argument or leaves out a plural form its
  language has fails the build that includes it, not a user's screen.
- A language is data. It adds no code, and a language an application does not declare adds
  nothing to its binary.
- Plural forms, ordinals and digits come from CLDR through the ICU4X cohort the text stack already
  links: one locale stack in the binary.
- The fallback when no `Localizations` is above a widget, or a language lacks a string, is decided
  once where a message is resolved, not at each reader.
- Resolving a string in a build runs no user code, takes no lock and allocates nothing but its
  output (the frame path is synchronous).
- No process-global locale (ADR-0097): two windows of one process may show two languages.
- The strings both design systems share have one copy below them (ADR-0028).
- What `flui-macros` depends on is compiled for the host, and runs in the compiler, in every build
  of every application, ahead of every crate that derives a view.

## Considered options

1. **Typed catalogs compiled from MessageFormat 2 sources.** A `catalog!` macro compiles source
   files into packs of typed tables and a type whose items name the messages; a message is a
   `Copy` value resolved in the build.
2. **A resource trait for each design system**, as Flutter has `MaterialLocalizations` and
   `CupertinoLocalizations` beside `WidgetsLocalizations`. The conventional option.
3. **One trait that grows**: every new string is a method of `WidgetsLocalizations`.
4. **Fluent at run time** (`fluent-bundle`), with `i18n-embed-fl` for checked keys.
5. **`rust-i18n`**: `t!("key")` over YAML, JSON or TOML files.
6. **A MessageFormat 2 interpreter at run time**: `message-format`, `mf2` or `mf2-rs`.
7. **Option 1 with its parser taken from a crate at build time**: `mf2-syntax`, or the `compiler`
   module of `message-format`, as a dependency of `flui-macros`.
8. **Option 1 with each language behind a cargo feature** (`l10n-de`) of every catalog crate and
   of the facade.
9. **Option 1 with a pack as bytes**, read by one validator at compile time and from a file.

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
file for each locale, named by its tag in the form `flui.toml` accepts for a language (a
language, then a script, then a region; `crates/flui-cli/src/languages.rs:42`):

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
`ordinal`, `exact`) and `useGrouping`. A variable with no annotation is a string. Two limits keep
Unicode normalization out of the build and out of the walk:

- A selector is an `:integer`. The specification compares a `:string` selector with its keys in
  Normalization Form C (`spec/functions/string.md`; `test/tests/functions/string.json`, ":string
  normalizes the comparison value"), which would put a normalizer and a buffer in the walk.
- A variable's name is `[a-z][a-z0-9_]*`, the form of the parameter it becomes, and a key of a
  `.match` is a category name or an integer. The specification compares names and keys as if
  normalized (`spec/syntax.md`); on these forms the comparison is of bytes.

Markup, the `u:` options, a `.match` over a string and every other function are refused with an
error that names the construct: a message outside the profile never compiles to something else.
Widening the profile is additive, since the specification's stability policy keeps a valid
message valid and its meaning unchanged (`spec/intro.md`, "Stability Policy"). A percentage is
the message `percent = '{$value :integer}%'`, whose translation places the sign; `:percent` joins
the profile when ICU4X formats one outside `icu_experimental`.

### §2 `catalog!` generates a type whose items are the messages

```rust
// crates/flui-widgets/src/localization/widgets_messages.rs
catalog!(pub WidgetsMessages, "../../l10n", source = "en");

// Outline of what it generates. `WidgetsMessages` has no value.
impl WidgetsMessages {
    pub const BACK: Message = /* … */;
    pub const LOADING: Message = /* … */;
    pub fn tab_position(index: impl Into<Integer>, count: impl Into<Integer>)
        -> Message<(Integer, Integer)>;
    pub fn actions_for<'a>(target: &'a str) -> Message<(&'a str,)>;
}
impl Catalog for WidgetsMessages { const DEF: &'static CatalogDef = /* … */; }
```

```rust
// flui_widgets::localization
#[derive(Clone, Copy, PartialEq)]
pub struct Message<A = ()> { /* its catalog, the message's index, its arguments */ }
pub struct Integer { /* a sign and a u64: every i64 and u64, and usize */ }
```

A message without arguments is a `const`; one with arguments is a function whose parameters are
the source message's variables in the order they first appear: `Integer` for `:integer`, `&str`
for a string. `Message<A>` is `Copy` for every argument list. `catalog!` lives in `flui-macros`
and is exported by `flui-widgets`, `flui-sdk` and the facade, so an application's own strings use
the same catalog and the same scope with no registration, one catalog for each area of the
application if it likes.

The directory is named relative to the file that invokes the macro, as `include_bytes!` names a
file: the macro reads it through `proc_macro::Span::local_file`, refuses an invocation whose span
has no file or whose directory lacks the source locale's file, and emits an `include_bytes!` of
each file it read so that an edit rebuilds the crate. `CARGO_MANIFEST_DIR` is not the root,
because a trybuild case is compiled inside a scratch project whose manifest directory holds no
source. Every `*.toml` of the directory is a locale file. `CatalogDef` lists every locale the
macro read, the ones that are linked (§4) and the pending messages of each (§3).

`flui-macros` gains no dependency for this. The parser is its own (option 7), and the plural
categories of §3 are a table it carries.

### §3 A translation is complete over what it inherits, or it does not compile

A regional file may state the file it inherits from, in the same catalog and the same language:

```toml
# l10n/de-AT.toml
inherits = "de"
[messages]
tab_position = 'Reiter {$index :integer} von {$count :integer}'
```

```toml
# l10n/de.toml
pending = ["rows_selected"]      # read from the source until translated
[messages]
back = 'Zurück'
```

For each locale file, each of these is a compile error that names the file, the key and the
locale:

- a message the source has and neither the file nor a file it inherits from has, unless the file
  or one it inherits from lists it under `pending`; and a message the file has and the source
  lacks;
- an `inherits` that names no file of the catalog, a file of another language, or a file that
  inherits from this one;
- a variable the source message does not declare, or one declared with another function;
- a `.match` on a plural or ordinal selector that has no variant for a category an integer
  selects in the file's language (`one`, `few` and `many` in Russian), or has one for a category
  no integer selects there (`few` in English, and `many` in Czech, which holds for fractions
  alone);
- a message outside the profile of §1, and a message the specification makes a syntax or data
  model error.

The source file is held to the last two. A file without `inherits` stands alone, so `de-AT.toml`
without the line must translate every message, and one with it holds only what Austria writes
differently. The same list is the order §5 walks, so the check and the run time agree about where
a message comes from; nothing is inferred from the tag, because the parent CLDR gives a locale
(`zh-Hant` is not under `zh`) is not what truncating its tag gives.

`pending` is the exception written at its site: a listed message resolves from the source locale,
a key both listed and translated (in the file or one it inherits from) is an error, and
`CatalogDef` counts the pending messages of each locale.

The categories an integer selects are a table in `flui-macros`, one row for each locale CLDR
gives a rule of its own: the cardinal and the ordinal categories whose rule holds for some
integer. A file's row is its tag's or else its language's, and a language without a row selects
`other` alone, as in CLDR. `flui-macros` does not link `icu_plurals` for it, since that would
put the ICU4X cohort and its data on the host's path of every crate (the last driver); a test
compares the table with `icu_plurals`, the crate and version the application formats with
(Confirmation), so the check and the run time cannot disagree about a language's rules without
a red test.

### §4 A language is a pack of typed tables, linked when the build declares its language

```rust
#[derive(Clone)]
pub struct Pack<C: Catalog> { /* the tables of one locale of `C` */ }
impl<C: Catalog> Pack<C> {
    pub fn locale(&self) -> &str;
    pub fn bound(&self) -> BoundPack;                              // §7
}
```

A pack is four `'static` slices the macro writes as literals: its locale tag (beside it the tag
it inherits from, §3), the text of its messages as one `str`, one 8-byte entry for each message
of the catalog, and the programs as `u32` words. An entry is a range of the text (a message
without arguments or selection needs nothing more), the place of a program, or the mark of a
message this pack does not hold. A program is the message as a walk: an optional selection table
whose rows stand in the order the specification prefers them (an exact key, a category, `*`) and
whose last row is all wildcards, then runs of text ranges and argument slots. It has no jump
backwards, so formatting is linear in its words and needs no fuel.

The text is a `str` literal, so the compiler holds its UTF-8 and the walk slices it with
`str::get`: no `unsafe`, and no byte is read as UTF-8 again when a message resolves. What a
literal cannot state, one `const fn` of `flui-widgets` checks before a pack can be named:

```rust
const DE: PackTables = PackTables { /* literals */ }.checked(&SHAPE);   // #[doc(hidden)]
```

`checked` panics, which stops the build of the crate that invoked the macro, unless all of these
hold: the format number the macro wrote is the reader's; every entry and every text run is a
range of the text on character boundaries; every program holds known operations whose extents
stay inside the programs; every argument slot is below its message's arity, and its operation
agrees with the kind the catalog (`SHAPE`) gives that argument; every selection table ends in the
wildcard row. So the writer in `flui-macros` and the reader in `flui-widgets` agree or the crate
does not compile, and the walk meets no state it has to refuse. The check costs the compiler in
proportion to the entries and the program words, never to the text (More information has the
run). `checked` returns the tables, not a `Result`, so the `static` of §7 compiles whatever a
`Pack` holds later.

The catalog's pack list is one `static` whose initializer chooses among the packs:

```rust
const ALL: [&PackTables; 3] = [&EN, &DE, &DE_AT];
static LINKED: [&PackTables; linked_len(&ALL, SOURCE, option_env!("FLUI_APP_LANGUAGES"))] =
    linked(&ALL, SOURCE, option_env!("FLUI_APP_LANGUAGES"));
```

- The source locale's pack is always linked.
- With no declaration (a library's own tests, an application without `[app] languages`), every
  pack is linked: such an application may support any locale through `supported_locales`.
- With a declaration, a pack is linked when its language is the language of a declared tag. Two
  tags have one language by `Locale::same_language`, a `const fn` of `flui-platform` over the
  alias table `Locale`'s parsing uses (`crates/flui-platform/src/preferences/locale.rs:23`), so
  an application that declares `iw` links `he`. `inherits` stays inside a language (§3), so a
  linked pack's parents are linked.

A pack that is not chosen is a `const` no `static` refers to, and the compiler emits none of it:
this does not wait for the linker (More information has the probe). `option_env!` enters the
variable in the crate's dependency file, so a changed list rebuilds the catalog crates as it
rebuilds `flui-runtime` today. An application therefore names its languages once, in
`flui.toml`, and a language FLUI gains reaches the applications that declare it with no change
of theirs.

An application can still show a locale its build did not declare, through `supported_locales`,
`UiRuntime::set_application_locales` or a nested `Localizations`. `CatalogDef` lists the locales
the macro read beside the ones linked, so the first read of a catalog in a scope sees the case
exactly: a locale of its order (§5) that the catalog has and the build left out. That read is a
debug assertion that names the locale and `[app] languages`; a release build shows the next
pack of the order.

This record defines no byte form of a pack. A pack read from a file or the network needs a
writer, names to match messages by and a validator of bytes nobody checked, and comes with the
record that brings the writer. `Pack`, `BoundPack` and `MessageText` are opaque, and the walk
reads a pack through one borrowed view, so an owned pack is an addition.

### §5 A message is resolved against the `Localizations` above its reader

```rust
impl<A: Arguments> Message<A> {
    pub fn resolve(self, ctx: &dyn BuildContext) -> MessageText;   // registers the dependencies
}
#[derive(Clone)]
pub struct Messages { /* the scope's state, or none, and the reader's regional formats */ }
impl Messages {
    pub fn of(ctx: &dyn BuildContext) -> Self;                     // registers the dependencies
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

**The owner.** `Localizations` becomes a `StatefulView`. Its `ViewState` owns the scope's state,
one `Rc` the scope publishes: the locale, the bound packs (§7), the order of locales below, and
behind `RefCell`s the tables, the plural rules and the formatters of §6. The state is replaced,
and only then do the scope's readers rebuild, when the locale, the packs given to this
`Localizations` or the packs of the `Localizations` above it change. A rebuild of the
application's root with the same locale and packs keeps the state and every table in it.

**The dependencies.** A reader depends on the scope. A reader of a message with an integer
argument also depends on the regional formats of the `MediaQuery` above it, the one field
ADR-0278 §2 names, so a change of the user's digits or formats region rebuilds the readers that
write a number and no others. `Messages::of` reads both.

**The order.** `Localizations` computes, once for a locale, the CLDR fallback chain of that
locale (`icu_locale_fallback::LocaleFallbacker`: `de-AT`, `de`), cut at the first locale of
another language: CLDR gives some locales a parent of another language (`hi-Latn` has `en-IN`),
and §4 links by language. A catalog's order is the chain, with the locales that catalog's pack
of a chain locale inherits from (§3) after that locale, and the catalog's source locale last; a
locale stands once, at its first place. The first read of a catalog in a scope builds that
catalog's table, one entry for each message: for each locale of the order, the bound packs of
that locale in the order they were given and then the catalog's linked pack of that locale; the
first that holds the message. The source locale is a step like the others, so an application's
bound `en` pack supplies an English string under `ja` as it does under `en`. Later reads index
the table. Fallback is by message, so a pack that holds three strings supplies three.

**The key.** A table is found by its catalog's `CatalogKey`, a value the macro computes: an
identity (a hash of the package and the catalog's name) and a content hash over the messages'
signatures and the bytes of every locale file. The scope keeps one table for an identity. A
catalog whose identity it has under another content hash is a reloaded image's (ADR-0394): its
first read replaces the table, so an edited string shows at the reassemble that follows the
reload, and the same crate linked into two images with the same content is one catalog.

**No scope.** With no `Localizations` above the reader, every message resolves from its
catalog's source pack. This is the one fallback, and it cannot fail, so no reader writes its own
and none panics.

A value that outlives the build (an announcement made from a gesture callback) clones the
`Messages` it read in the build and calls `text` later. A widget whose constructor has no context
holds a `Localized` and resolves it where it builds:

```rust
pub fn new() -> Self { Self { value: None, label: WidgetsMessages::LOADING.into(), /* … */ } }
pub fn label(mut self, label: impl Into<Localized>) -> Self;
```

`resolve`, `text` and `write` go through one function that is not generic, which takes the
arguments as a slice.

### §6 Numbers and plural forms are ICU4X's, and a fallback keeps its own language

`icu_plurals` and `icu_decimal` join the workspace at the cohort's version, with
`default-features = false` and `compiled_data`.

- **The formatting locale** is the scope's locale for a message found before the source step of
  the order, and the source locale for a message found at that step or read with no scope. A
  number is written by a `DecimalFormatter` for `formats.apply_to(&formatting_locale)` (ADR-0278
  §2), where `formats` are the reader's. So a message from the `ar` pack takes Egypt's digits
  under `ar-EG` and Morocco's under `ar-MA`, `ar-EG` with `-u-nu-latn` writes Latin digits and
  with `-u-nu-arab` Arabic-Indic ones, and an English sentence shown under `ar-EG` because
  Arabic lacks it keeps ASCII digits unless the user set `nu`: English words around
  Arabic-Indic digits are neither language's.
- **The formatters** are kept in the scope's state under the formatting locale, the reader's
  `RegionalFormats` and the grouping strategy: every input of `apply_to` and of the formatter's
  options, compared by value, so a hit builds no tag and a change of `rg` or `nu` is another
  key. `icu_decimal` takes the grouping strategy at construction, so each strategy a message
  names has its formatter. A scope keeps at most eight; a ninth replaces the one built first.
  With no scope, a message with a number builds its formatter and its rules for the call, two
  lookups in the compiled data and nothing kept.
- **Plural and ordinal categories** follow the translation: a message resolved from the `en` pack
  under a Japanese scope selects with English rules. The scope builds `PluralRules` for a pack's
  locale on its first use and keeps it. `message-format` shipped the other rule and corrected it
  in 0.2.0, where "an English fallback for a Japanese request now says `1 item` instead of
  `1 items`" (its `CHANGELOG.md`); Flutter's generator had the same defect
  (`flutter/flutter#53759`).
- **Direction inside a message.** A message's direction is its pack's locale's
  (`Locale::is_rtl`). A formatted value, a number or a string, is left to right when it holds no
  bidi control (U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069) and no code point of U+0590
  to U+08FF, U+FB1D to U+FDFF, U+FE70 to U+FEFF, U+10800 to U+10FFF or U+1E800 to U+1EFFF: the
  ranges UAX #9 gives a right-to-left default class, which hold every code point of class R, AL
  and AN, so the test needs no table. Any other value has an unknown direction. A left-to-right
  value is written bare in a left-to-right message and between U+2066 and U+2069 in a
  right-to-left one. A value of unknown direction is written between U+2068 and U+2069. "Actions
  for Alice" in English therefore holds no control character.
- **Direction of a message in its scope.** A message whose direction is not the scope's locale's
  is written whole between U+2066 (or U+2067 for a right-to-left message) and U+2069, so an
  English fallback in a right-to-left paragraph stays one left-to-right run whatever digits it
  holds. It is the one case in which a message without arguments is copied. With no scope a
  message is written bare.
- `Localizations` no longer asks a resource for the text direction: it is `Locale::is_rtl` of the
  resolved locale, and an application that needs another wraps its content in `Directionality`.

The rule inside a message is the specification's Default Bidi Strategy (`spec/formatting.md`,
"Handling Bidirectional Text") with one difference, and FLUI does not offer the strategy itself.
The strategy gives a string value an unknown direction whatever it holds, so it writes U+2068,
"Alice", U+2069, and the suite expects that (`test/tests/bidi.json`, `{$x}` formats as
`"\u20681\u2069"`). FLUI reads the direction from the value, as Android's
`BidiFormatter.unicodeWrap` wraps a string only when its direction is not its context's
(<https://developer.android.com/reference/android/text/BidiFormatter>), because a label is
matched by tests and agents and read by assistive technology, and an isolate around every name is
noise there. The two rules give one visual order when the message's own text holds no code point
of those ranges: everything outside the isolates is then left to right. `catalog!` marks a
left-to-right message whose text holds one, and the walk isolates every value of a marked message
as the strategy does.

### §7 An application binds packs of its own

```rust
static RU: Pack<WidgetsMessages> =
    pack!(flui::widgets::WidgetsMessages, "ru", "l10n/flui-widgets.ru.toml");

WidgetsApp::new(home).message_packs([RU.bound()])
```

```rust
#[derive(Clone, PartialEq)]
pub struct BoundPack { /* a pack with its catalog erased */ }
```

A bound pack is the one way to change a string or to add a language FLUI has no pack for. It may
hold any subset of the catalog's messages. `pack!` reads its file relative to the invoking file
and checks it against the catalog at compile time with the rules of §3, without the
missing-message rule: `catalog!` exports the catalog's messages and their argument kinds as a
macro, which `pack!` expands through, and the tables pass the `checked` of §4 against that
catalog's shape. A pack is typed by its catalog, so nothing binds a pack of `MaterialMessages`
to `WidgetsMessages` though both have a `back`; a key the catalog lacks is a compile error,
and a message the catalog gained since the file was written resolves from the next pack of the
order. `pack!(…, complete)` keeps the missing-message rule for an application that wants a
message added to the catalog to stop its build until the language has it.

`BoundPack` is compared by its key: the catalog's key, the locale and the hash of the file's
bytes the macro computed. `message_packs` exists on the three applications and on
`Localizations`; a nested `Localizations` walks its own packs first and then those of the one
above it, so a subtree shown in another language keeps the application's strings.

### §8 A string lives in the catalog of the lowest crate that has its reader

`WidgetsMessages` in `flui-widgets` holds every string a widget of that crate reads and every
string both design systems read: back, delete, dismiss, loading, `tab_position`, the name of a
dialog without a title. `MaterialMessages` and `CupertinoMessages` hold only the strings of
widgets that exist in one design system. Flutter keeps "Alert" and the tab's position twice
(`flutter/flutter@ae9b586f34 packages/flutter/lib/src/material/material_localizations.dart:116`,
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
  the call. The scope's tables, rules and formatters are in `RefCell`s borrowed only inside the
  module, around code that is FLUI's or ICU4X's, so no re-entry finds them borrowed.
- **A pack the reader would refuse** does not exist at run time: `checked` (§4) stops the build.
  Its panics say `BUG:` and the invariant, since only the macro can break one.
- **A locale the build left out** (§4) is asserted before the table is built and before any
  `RefCell` of the scope is borrowed, so the panic of a debug build leaves no borrow and no
  half-built table, and the next read asserts again.
- **A locale ICU4X cannot parse** (a private-use or grandfathered tag) formats with the root
  locale. The compiled data holds the root, so building a formatter for it is
  `expect("BUG: the compiled CLDR data holds the root locale")`.
- **Arithmetic.** `Integer` holds every `i64` and `u64`; `i64::MIN` keeps its magnitude. A value
  below 10^8 formats with no heap use (`fixed_decimal::Decimal` keeps eight digits inline). A
  pack's ranges are `u32` over a text the macro bounds, and `checked` sums each extent in `usize`
  before it compares.
- **Bounds.** A catalog: 4 096 messages. A pack: 1 MiB of text and 65 536 program words. A
  message: eight arguments, four selectors, 64 variants. The macro counts what it writes and
  refuses a catalog over a bound with an error that names the catalog and the bound, so the
  compile-time check never reaches the compiler's own limit on a long evaluation. A scope: one
  table for each catalog read in it, one rule set for each pack's locale it selected with, eight
  formatters, and the packs the application bound.
- **A reloaded image.** Its catalogs replace the tables of the images before it (§5). A callback
  of an older image that formats after the reload reads its own image's catalog, which stays
  mapped (ADR-0394), and replaces the table again; each replacement is one pass over the
  catalog's messages.
- **A scope replaced** while a callback holds an older `Messages`: the callback formats in the
  language it was built under, and the rebuild its reader got gives the next callback the new one.

### Targets

| Target | Bar | Held by |
|---|---|---|
| Resolve a message without arguments whose direction is its scope's, after the first read of its catalog in the scope | 0 allocations, 1 `depend_on`, no hash lookup (at `ef77dfebb`: a `TypeId` hash lookup, an `Rc` clone and a downcast, `localizations.rs:318`) | `messages::a_message_resolves_without_the_heap` |
| First read of a catalog in a scope | 1 allocation, 8 bytes a message | the same test |
| Format `tab_position(2, 4)`, after the scope's first number | 1 allocation, the output; 2 `depend_on` | `messages::a_formatted_message_allocates_its_output_alone` |
| Rebuild the application's root with the same locale and packs | the scope's state is the same `Rc`, no table is built again and no reader of a message rebuilds | `messages::a_root_rebuild_keeps_the_scopes_tables` |
| Construct an indicator with its default label | 0 allocations for the label (at `ef77dfebb`: 1) | `messages::a_default_label_asks_nothing_of_the_heap` |
| A broken translation | each case of §3 refuses to compile, naming file, key and locale | trybuild `crates/flui-widgets/tests/catalog_ui/fail/*.rs` |
| Plural forms and digits | Russian 1, 2, 5, 21 select `one`, `few`, `many`, `one`; `-u-nu-arab` and `-u-nu-latn` write different digits; a change of `rg` changes the grouping separator; an English fallback under `ja` selects `one` for 1 | `messages::a_message_selects_by_its_translation_and_writes_its_readers_digits` |
| A fallback across directions | under `ar-EG`, `page_position(2, 4)` from the English source is U+2066, "Page 2 of 4", U+2069; with `-u-nu-arab` each number is Arabic-Indic between U+2068 and U+2069 and the words keep their order inside the same isolate | `messages::a_message_that_falls_back_keeps_its_own_digits_and_direction` |
| A linked pack | its text, 8 bytes for each message of its catalog, its program words and at most 128 bytes; no code | `messages::a_linked_pack_is_its_text_and_eight_bytes_a_message` |
| The packs a build links | the source always; every pack with no declaration; with one, the packs whose language a declared tag names, `iw` naming `he` | `messages::a_catalog_links_the_packs_of_the_declared_languages`, which evaluates the choice in a `const` for stated lists, and `flui-macros` `catalog::expansion::the_pack_list_is_chosen_by_the_declared_languages` |
| A catalog over a bound | refused by the macro with the catalog's name and the bound | `flui-macros` `catalog::bounds::a_catalog_over_a_bound_is_refused_by_name` |
| Binary size with `en` alone | `counter_release_bytes` and `counter_wasm_bytes` each grow by at most 96 KiB, 0.4% of 24 546 728. The CLDR plural and decimal data of every locale is 66 638 bytes of source literals in `icu_plurals_data` and `icu_decimal_data` 2.4.0 | the `size` job on the branch, its delta stated beside the moved lines of `perf/size.toml` |
| Packages added to the default graph | 5: `icu_plurals`, `icu_plurals_data`, `icu_decimal`, `icu_decimal_data`, `fixed_decimal` | `crates_*` of `perf/size.toml`, the `deps` job |
| The host's path of every crate | `flui-macros` reaches none of `icu_provider`, `icu_normalizer`, `unicode-normalization`, `mf2-syntax` and `message-format` | `reach-forbid` in its manifest, read by the reach check (ADR-0081 §2) |
| A message added to a catalog | a pack written before it existed still compiles, and that message resolves from the source | trybuild `catalog_ui/pass/pack_without_a_message.rs`, `messages::a_bound_pack_supplies_its_messages_and_the_order_the_rest` |

### Consequences

- Good, because a new string is one line of TOML and one generated item, and breaks no
  application and no translation.
- Good, because an application names its languages once, in `flui.toml`. No feature mirrors the
  list, and a language FLUI gains is a file: the applications that declare it link it at their
  next build.
- Good, because the six constructors stop allocating their default label, the readers' own
  English fallbacks and the four panics go, and one function decides what a missing language
  shows.
- Good, because the first number FLUI formats takes the user's digits and formats region from
  ADR-0278 as that record intended, through the field it named.
- Good, because an application's own strings use the same macro, check and scope.
- Good, because `flui-macros` gains no dependency: nothing new is compiled or run on the host
  ahead of every crate.
- Bad, because `flui-macros` gains a MessageFormat 2 parser of its own (`mf2-syntax` 3.0.0 has
  992 lines in its `parser.rs`) and a table of plural categories. Each is held by a test against
  its source: the working group's suite, and `icu_plurals`.
- Bad, because a message outside the profile of §1 is refused until the profile grows: dates,
  currencies and fractions are not formatted by a message yet, and a message cannot select on a
  string.
- Bad, because a build that declares no language links every pack FLUI has. Declaring the
  languages is what trims it.
- Bad, because a locale file added to a directory is read at the next rebuild of its crate: cargo
  watches the files a macro included, not the directory. A test holds it for FLUI's catalogs
  (`every_locale_file_is_a_locale_of_its_catalog`).
- Bad, because a label with a right-to-left argument, and a message that fell back across
  directions, carry isolate characters, and a test or an agent that matches such a label matches
  them too.
- Bad, because the output is not the specification's for a left-to-right string argument, which
  its Default Bidi Strategy isolates and §6 writes bare. A tool that compares FLUI's strings with
  another MessageFormat 2 formatter's sees the isolates differ.
- Bad, because a language cannot be loaded while the application runs yet: this record has no
  byte form of a pack (§4).
- Neutral, because this decides the mechanism. Which languages FLUI ships, and where their
  translations come from, is a separate decision; each language is one file.
- Neutral, because `pack!(…, complete)` makes a message FLUI adds stop that application's build.
  It is the application's own choice of the second driver over the first.

### Confirmation

- The compiler: the items of a catalog type (a message that does not exist, a wrong argument
  count or kind, does not compile); `checked` over every pack a crate names (§4); `Pack<C>` (a
  pack of another catalog does not bind); `#[non_exhaustive]` on `Localized`.
- trybuild, `crates/flui-widgets/tests/catalog_ui/`, a test binary of its own in the `trybuild`
  group as `routable_ui` is, each case with its locale files in a directory beside it (§2).
  `fail/`: `missing_message`, `missing_message_of_a_file_without_inherits`, `extra_message`,
  `inherits_another_language`, `undeclared_argument`, `retyped_argument`,
  `uncovered_plural_category`, `unselected_plural_category`, `function_outside_the_profile`,
  `string_selector`, `pending_and_translated`, `pack_unknown_message`, `pack_incomplete`.
  `pass/`: `inherited_messages_are_complete`, `pack_without_a_message`. The suites run on `main`,
  so the change runs them before its pull request.
- `flui-macros`, `catalog::conformance::the_working_groups_sources_parse_or_are_refused_as_stated`
  runs the parser over every `src` of `test/tests/syntax.json`, `syntax-errors.json`,
  `data-model-errors.json`, `pattern-selection.json`, `functions/integer.json`,
  `functions/string.json` and `bidi.json` of `unicode-org/message-format-wg@7f142fb4`, vendored
  beside the test. It compares the `type` of `expErrors` where a case states one. A case that
  states none parses, or is refused as outside the profile with the construct named, never parsed
  otherwise.
- `flui-widgets`, `messages::the_working_groups_cases_format_as_stated` formats the cases of
  those files that are inside the profile and state an `exp`, from a fixture catalog whose
  messages the `flui-macros` test compares with the suite's `src`. It compares `exp` with U+2066
  to U+2069 removed from both sides, since §6 isolates fewer values than the Default Bidi
  Strategy; `a_value_is_isolated_only_where_directions_can_mix` holds the isolation, a marked
  message included.
- `flui-macros`, `catalog::plural::the_integer_categories_are_those_icu_plurals_selects`, with
  `icu_plurals` as a development dependency: for every two- and three-letter language subtag,
  and every tag the table has a row for, the cardinal and ordinal categories `icu_plurals` gives
  the integers 0 to 10 000 and m × 10^k for m from 1 to 99 and k from 4 to 7 are the table's
  row, or `other` alone where it has none.
- `flui-widgets`, module `messages` of `tests/main.rs`: the tests the Targets table names, and
  `a_message_resolves_from_its_source_with_no_localizations_above`,
  `a_bound_pack_of_the_source_language_is_read_under_every_locale`,
  `a_nested_localizations_keeps_the_packs_above_it`,
  `a_reader_under_another_media_query_writes_its_own_formats`,
  `a_reloaded_catalog_replaces_its_table`,
  `a_locale_the_build_left_out_is_a_debug_assertion` (over a catalog whose pack list the test
  chooses with a stated declaration),
  `a_value_is_isolated_only_where_directions_can_mix`,
  `a_callback_formats_with_the_messages_its_build_read`.
- `flui-widgets`, `every_locale_file_is_a_locale_of_its_catalog` compares the files of each
  catalog's directory with the locales its `CatalogDef` lists, linked or not, since the macro
  cannot see a file added beside the ones it read.
- `flui-platform`, `preferences_contract`: `two_tags_have_one_language_through_the_aliases`
  compares `Locale::same_language` with `Locale`'s parsing for `in`, `iw` and `ji`.
- `flui-material` and `flui-cupertino`: `a_tab_says_its_place_among_the_tabs`,
  `a_dialog_without_a_title_is_named`, `an_indicator_is_labelled_in_the_scopes_language`.
- CI: `taplo` over the source files, the `deps` and `size` jobs for the graph and the sizes, the
  reach check for `flui-macros`, and `cargo deny` for the packages added (`Unicode-3.0`, already
  allowed).

### Migration

Each string method of the trait becomes a message of `WidgetsMessages` with the same English
text. The four formatted methods become six messages, since a message has no optional argument:
`actions_for(target)` and `more_actions`, `page_position(page, count)`, `select_row(row)`,
`moved_item_to(item, position, count)` and `moved_to(position, count)`. `loading`,
`tab_position`, `alert_dialog` and `percent` are new. The 20 read sites become `resolve` calls,
the `label` those six constructors fill becomes `Localized`, and the three `German` test types
become bound packs.

The change rewrites every record that teaches the trait, so that a search of the repository for
`WidgetsLocalizations` finds this record, the clauses below and ADR-0081's account alone:

- documents: `crates/flui-widgets/ARCHITECTURE.md`, `crates/flui-sdk/ARCHITECTURE.md`,
  `docs/crates.md`, `docs/extending.md` (the behavioural widget's row),
  `crates/flui-interaction/docs/GESTURES.md` ("Localization"),
  `docs/plans/specs/flui-interaction/completeness/tasks.md` (the reorderable task),
  `examples/gallery/coverage.toml`, the deferral notes of both design systems, and the
  unreleased fragments of `changelog.d/` that announce a method of the trait;
- tests and API documentation: `crates/flui-sdk/tests/surface.rs`,
  `crates/flui-runtime/tests/contracts/owner_metrics.rs` (three delegates), and the
  documentation of `WidgetsApp::localizations_delegates`, which promises that a caller's
  `WidgetsLocalizations` delegate decides the direction.

Clauses of accepted records that state the old rule, each of which this decision replaces:

- ADR-0323 §4, in the table "Go, with what replaces them", the item `WidgetsLocalizations` of the
  row that begins with `LocalizationsDelegate::Resources`. The rest of the row stands.
- ADR-0020 §6, the clause that names a barrier by "a string of the `WidgetsLocalizations` above
  the navigator": the barrier resolves `WidgetsMessages::DISMISS` or `DISMISS_MENU` where it is
  built.
- ADR-0216 §4, the clause that labels the revealed control
  `WidgetsLocalizations::context_menu_button_label(target)`: it resolves
  `WidgetsMessages::actions_for(target)`.

No decision of ADR-0278, ADR-0028 or ADR-0081 is replaced. ADR-0278 §2 stands as written: a
reader of a number depends on the `MediaQuery` field, and the scope of `Localizations` keeps
formatters under the formats, not a copy of them. Their statements of fact are rewritten in the
same change: ADR-0278's consequence that nothing formats a number, and ADR-0081's account of
where `GlobalWidgetsLocalizationsDelegate` lives.

## Pros and cons of the options

### 1. Typed catalogs compiled from MessageFormat 2 sources

- Good, because the drivers on growth, completeness, data-only languages and one locale stack are
  each held by a shape of §2 to §6.
- Good, because the source syntax is a Unicode standard with a stability policy and a test suite,
  and translation tools that read it need no FLUI adapter.
- Bad, because the parser, the profile and the pack tables are FLUI's to maintain.
- Bad, because the standard has no file container yet, so §1 chooses one.

### 2. A resource trait for each design system

- Good, because it is the shape Flutter authors know, and each design system owns its vocabulary.
- Bad, because every method added after 0.2.0 breaks each implementation outside the workspace.
  Flutter's `MaterialLocalizations` declares 157 abstract members
  (`flutter/flutter@ae9b586f34 packages/flutter/lib/src/material/material_localizations.dart:55`),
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
- Flutter's own answer for an application's strings is a generator, `gen-l10n`, which is the
  shape of option 1 over ARB files. More information lists what its tracker records.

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

### 7. Option 1 with its parser taken from a crate at build time

- Good, because the objections to option 6 are about the run time, and none applies to a
  dependency of `flui-macros`: no interpreter, no string key and no second locale stack reaches
  the application.
- Good, because `mf2-syntax` 3.0.0 is the parser alone: a lossless tree with spans and error
  recovery, the six data model errors, `no_std`, under the MIT license: 3 535 lines of `src`
  beside the 2 280 of `mf2-model`. FLUI would write the profile, the checks of §3 and the
  tables, not the grammar.
- Bad, because of the last driver. `mf2-syntax` brings `mf2-model`, `thiserror` and
  `unicode-normalization` to the host's path of every crate; `message-format` 0.2.0 has five
  dependencies that are not optional, among them `bitvec`, `fixed_decimal`, `icu_locale_core`
  and `icu_normalizer` with its compiled data.
- Bad, because `mf2-syntax` published 1.0.0, 2.0.0 and 3.0.0 between 2026-09-26 and 2026-10-08
  and pins `mf2-model` to `=3.0.0`; it has one owner. Code of that age would run in the compiler
  of every application.
- Bad, because the part it replaces is the small one and the one an outside suite already holds:
  the grammar is fixed by the specification's stability policy and checked case by case
  (Confirmation).
- The choice is cheap to reverse: the parser is behind the macro, so replacing it changes no
  pack and no API. More information says when to look again.

### 8. Option 1 with each language behind a cargo feature

- Good, because a feature is the mechanism cargo users know for optional data, and an unused
  language is certainly not compiled.
- Bad, because an application names each language twice, in `flui.toml` and as a feature, and
  the two lists can disagree. A compile-time assertion can close the case that loses strings
  (a declared language whose feature is off), and that assertion is the defect: when FLUI gains
  a pack for a language, every application that already declares that language and supplies its
  own strings stops compiling until it adds the feature. A language added to FLUI becomes a
  breaking change for the applications that speak it, against the first driver.
- Bad, because each language is a feature of five manifests (three catalog crates, `flui-sdk`,
  the facade) that nothing compares with the files, and a feature forwarded wrongly links
  nothing without an error.
- Bad, because a third-party crate with a catalog needs the same features and forwarding from
  every crate above it.

### 9. Option 1 with a pack as bytes

- Good, because one form serves a linked language and one read from a file, and one validator
  reads both.
- Bad, because the compiler is a slow validator of bytes. On rustc 1.101.0 a validator of one
  byte walk and `core::str::from_utf8` is refused by the deny-by-default
  `long_running_const_eval` lint at 700 000 bytes, below a 1 MiB bound, with an error that names
  no pack, and every release build pays the evaluation for every linked pack.
- Bad, because text kept as bytes is read as UTF-8 again at each resolve, or turned into a `str`
  with `unsafe`.
- Bad, because the form that justifies it has no producer: no tool writes a pack to a file, so
  the reader of untrusted bytes would be public API with no caller, and its checks (argument
  kinds, names, the catalog a pack was made for) would be designed before their first input.
- The typed tables of §4 take the UTF-8 and the shapes from the compiler and leave the byte form
  to the record that has a writer for it.

## More information

- Unicode MessageFormat, LDML 48.2: `unicode-org/message-format-wg@7f142fb4` `spec/intro.md`
  (parts, "Stability Policy"), `spec/message.abnf`, `spec/syntax.md` (names and keys compared as
  if normalized), `spec/functions/number.md` (`:integer`, "Number Selection", "Rule Selection";
  `:percent` and `:currency` lose their Draft mark between the tags `LDML48` and `LDML48.2`),
  `spec/functions/string.md`, `spec/formatting.md` ("Handling Bidirectional Text": the Default
  Bidi Strategy "MUST be the default" of an implementation that formats to one string, and other
  strategies are allowed beside it), `test/tests/`.
- Xcode 26 String Catalog symbols: "Strings with no placeholder can be accessed like any other
  static property. If a string contains a placeholder, Xcode generates a function instead, and
  uses the placeholder name as the argument label", on `LocalizedStringResource`. WWDC 2025,
  session 225, <https://developer.apple.com/videos/play/wwdc2025/225/>.
- Defects other toolkits record for this shape, read by title on 2026-12-27, and what holds each
  here:

  | Recorded | Where | Held by |
  |---|---|---|
  | A generated plural message selects with the template language's rules | `flutter/flutter#53759` | §6, the translation's rules |
  | The untranslated list names messages a regional file inherits on purpose | `flutter/flutter#176020` | §3, `inherits` |
  | A missing message has no fallback to a base language (open proposals) | `flutter/flutter#142621`, `#184535` | §5, fallback by message |
  | A string resolved once and kept does not follow a change of locale | `flutter/flutter#143729` (open) | §5, a `Localized` or a `Message` is kept and resolved where it is built |
  | One file for all of an application's strings in a language | `flutter/flutter#107157` (open) | §2, a catalog for each area |
  | A missing bundled translation is not a compile error | `slint-ui/slint#9001` (open) | §3 |
  | Bundled translations do not reach strings in Rust code | `slint-ui/slint#7949` (open) | §2, the catalog is Rust |
  | "In English, a string for zero is ignored even if the quantity is 0" | Android, <https://developer.android.com/guide/topics/resources/string-resource> | §3 refuses a variant for a category the language never selects; the exact key `0` says it |

- crates.io, read on 2026-12-27: `icu_plurals` 2.4.0, `icu_decimal` 2.4.0 and `icu_experimental`
  0.7.0 (2026-10-22), `icu_locale_fallback` 2.4.0, `fixed_decimal` 0.7.3, `fluent-bundle` 0.16.0
  (2025-05-22), `intl_pluralrules` 7.0.2 (2022-10-19), `i18n-embed-fl` 0.10.1, `rust-i18n` 4.2.4,
  `mf2` 3.0.0, `mf2-syntax` 3.0.0 and `mf2-model` 3.0.0, `mf2-rs` 1.0.1, `message-format` 0.2.0.
  The dependencies, dates, sizes and line counts above are from the registry and the published
  archives of those versions.
- Runs on rustc 1.101.0, 2026-12-27, outside the repository:
  - a `static` list chosen in a `const` from four packs by `FLUI_APP_LANGUAGES`: the text of a
    pack that is not chosen is absent from the binary at `opt-level` 0 and 3, and `iw` links
    `he`;
  - `checked` over typed tables: 4 096 entries with 65 536 program words compile in 0.95 s, and
    twice both in 1.8 s, with no `long_running_const_eval`; 65 535 text-only entries add 1.6 s;
  - `static P: Pack = match Pack::try_from_static(…) { Ok(p) => p, Err(_) => panic!() }`, with a
    `Pack` that can hold an `Arc`, is refused with E0493, and a `const fn` that returns the pack
    is not;
  - `Span::local_file` names the invoking file, and an emitted `include_bytes!` of a relative
    path resolves beside it and enters the crate's dependency file.
- CLDR and Unicode data, read on 2026-12-27: `unicode-org/cldr-json` `parentLocales.json`
  (`hi-Latn` under `en-IN`, `zh-Hant` under the root) and `plurals.json` (the `@integer` samples:
  none for `other` in Russian or `many` in Czech, 1 000 000 for `many` in French);
  `DerivedBidiClass.txt` of Unicode 19.0.0, in which each of the 205 ranges of class R, AL and
  AN lies inside the ranges §6 names.
- Revisit the parser when ICU4X publishes a MessageFormat 2 parser, or when `mf2-syntax` or
  another parser crate has a year of releases without a breaking one. Revisit §1's container
  when LDML defines a resource format. The byte form of a pack, and with it a language loaded
  while the application runs, belongs to the record that brings a tool that writes one. Admit a
  `:string` selector when a message of FLUI's own needs one, with the normalizer the walk then
  takes.
