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
  image brings its own catalogs; its §5 warns of a `static` in a reloadable crate),
  [ADR-0393](ADR-0393-a-development-reload-applies-one-of-three-tiers-chosen-from-the-shape-of-the-edit.md)
  (the tier of an edit; its §2 places a file the tool does not parse),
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
| The ICU4X 2.4.0 cohort is in the graph through Parley and `icu_segmenter` (`icu_locale_core`, `icu_provider`, `icu_locale_fallback`, `zerovec`); `icu_plurals` and `icu_decimal` are not. The workspace requires the cohort by caret, so an application's lock file may hold a later 2.x and its CLDR data | `Cargo.lock`, `Cargo.toml:579`, `:581`, `:588` |
| `LocaleFallbacker` normalizes the locale it is given before the first step: it drops a script the language and region imply. The chain of `zh-Hans-CN` is `zh-CN`, `zh` and that of `zh-Hant-HK` is `zh-HK`, `zh-Hant`; no chain has the step `zh-Hans` | `icu_locale_fallback` 2.4.0 `src/lib.rs:255`, `src/algorithms.rs:45`; the run in More information |
| `DecimalFormatter` does not read `-u-rg-`: its symbols are data of language priority, whose locale leaves the region override out. `en-US-u-rg-dezzzz` writes 1,234,567 and `en-DE` writes 1.234.567 | `icu_decimal` 2.4.0 `src/decimal_formatter.rs:84`, `icu_provider` 2.4.0 `src/marker.rs:526`, `icu_locale_core` 2.4.0 `src/preferences/locale.rs:49`; the same run |
| An application's languages are a compile-time fact of every crate in its build: `flui` writes `[app] languages` of `flui.toml` into the project's `[env]` as `FLUI_APP_LANGUAGES`, each tag in one spelling (`zh-Hant-HK`), and `flui-runtime`, a dependency of the application, already reads it with `option_env!`. The runtime parses the list with `Locale`'s parser, which also takes another case and `_`, and ignores the whole list when one entry fails | `crates/flui-runtime/src/ui_runtime/application_locales.rs:16`, `:21`, `crates/flui-cli/src/config.rs:593`, `:634`, `crates/flui-cli/src/languages.rs:42` |
| `Locale` respells three deprecated language codes and six region codes when it parses a tag, through two private functions that are not `const` | `crates/flui-platform/src/preferences/locale.rs:23`, `:32` |
| `flui run` watches the library's sources, the manifest, the build script, `.cargo` and the lock file. A changed file that the build read and the tool does not parse takes a restart, which retires the application; a `static` a reloadable crate spells is warned of once | `crates/flui-cli/src/commands/run/image_session.rs:758`, `:418`, ADR-0393 §2, ADR-0394 §5, `crates/flui-cli/src/commands/run/statics.rs:4` |
| `RegionalFormats` is `Clone` and not `Copy`, since `NumberingSystem` is a `Box<str>` of three to eight bytes; `MediaQuery::regional_formats_of` clones it | `crates/flui-platform/src/preferences/regional.rs:163`, `:253`, `crates/flui-view/src/environment/media_query.rs:387` |
| An application that declares languages supports those; one that declares none supports US English alone unless it gives `supported_locales` | `crates/flui-widgets/src/app/widgets_app.rs:255`, `:290`, `:313` |
| `flui-macros` is built for the host before every crate that derives a view. Its dependencies are `proc-macro2`, `quote`, `syn`, `proc-macro-crate` and `toml_edit` | `crates/flui-macros/Cargo.toml` |

After 0.2.0 the trait is published API: a method added to it breaks every implementation outside
the workspace, and a string kept out of it is hard-coded English.

Which shape holds the strings of `flui-widgets`, `flui-material` and `flui-cupertino`, so that a
language is data, a number and a plural follow the locale, a constructor without a context can
name a string, and a string added after 0.2.0 breaks nobody?

## Decision drivers

- A string or a language added after 0.2.0, and a CLDR release FLUI takes, is not a breaking
  change, for an application and for a translation made outside the workspace.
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
String Catalog: a static item for a string, a function for a string with placeholders, resolved
later against the user's language (More information).

### §1 A source file is TOML whose values are MessageFormat 2 messages

MessageFormat 2 defines a message, not a file of messages: the specification's parts are syntax,
formatting, errors, functions, the `u:` namespace and the data model
(`unicode-org/message-format-wg@7f142fb4 spec/intro.md`). A catalog's directory holds one TOML
file for each locale, named by its tag:

```toml
# crates/flui-widgets/l10n/en.toml
[messages]
back = 'Back'
loading = 'Loading'
actions_for = 'Actions for {$target}'
# The 1-based place of a tab among its bar's tabs.
tab_position = '''
.input {$index :integer}
.input {$count :integer}
{{Tab {$index} of {$count}}}'''
rows_selected = '''
.input {$count :integer}
.match $count
one {{{$count} row selected}}
*   {{{$count} rows selected}}'''
```

**A pack's tag has one spelling.** A file's name and the tag `pack!` takes (§7) are written as
`flui` writes a language (`crates/flui-cli/src/languages.rs:42`): a language of two or three
lower-case letters, then a script in title case, then a region of two upper-case letters or
three digits, with `-` between them. The macros refuse any other spelling, and refuse a
deprecated code `Locale` respells (`iw`, `in`, `ji` and the six regions of `locale.rs:32`) with
the preferred one in the error. So `Locale` parses every pack's tag to itself, and two of them
name one language exactly when their first subtags are equal bytes: `flui-macros` decides "the
same language" (§3) and a file's plural row by that comparison. The nine codes are the only
language data the macro repeats from `flui-platform`, and it repeats them for the wording of
its error alone: `checked` (§4) asks `Locale::is_preferred_tag` the same question in the
`const`, so a tag the macro let through against `Locale` still stops the build.

A key is `[a-z][a-z0-9_]*` and no Rust keyword. A TOML literal string does no escaping, so a
message is written as the specification writes it; a comment is a note to the translator. `taplo`
formats the files in the `checks` job as it does every other TOML file.

The compiler accepts a stated profile of the LDML 48.2 syntax: simple and complex messages,
`.input`, `.local`, `.match` over at most four selectors and 64 variants, at most eight
arguments, and the functions `:string` and `:integer` with the options `select` (`plural`,
`ordinal`, `exact`) and `useGrouping`. A variable with no annotation and no declaration is a
string. Two limits keep Unicode normalization out of the build and out of the walk:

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

A message without arguments is a `const`; one with arguments is a function: `Integer` for an
`:integer` variable, `&str` for a string. `Message<A>` is `Copy` for every argument list.

**The parameters are declared, not read off the words.** A source message with one variable may
annotate it where it stands (`actions_for`). One with two or more declares each with `.input`,
and the declarations in their order are the accessor's parameters (`tab_position`); the macro
refuses such a message that leaves a variable undeclared. Rust has no argument labels, so two
`Integer` parameters in the order the words name them would swap, with every caller still
compiling, when an editor rewords the English to "{$count} tabs, this is {$index}". With the
declarations the pattern is free in every language and a signature changes only where its
`.input` lines do. A struct of named fields for each such message carries the labels over, and
costs a generated type for each message and a literal at each call, for a mistake the
declaration order already confines to an edit of the declarations.

`catalog!` lives in `flui-macros` and is exported by `flui-widgets`, `flui-sdk` and the facade,
so an application's own strings use the same catalog and the same scope with no registration,
one catalog for each area of the application if it likes.

The directory is named relative to the file in which its path is written, as `include_bytes!`
names a file: the macro takes that file from the span of the path literal
(`proc_macro::Span::local_file`), refuses a path whose span has no file or whose directory lacks
the source locale's file, and emits an `include_bytes!` of each file it read so that an edit
rebuilds the crate. The literal's span is used and not the call site's: `pack!` reaches its
procedural macro through a macro the catalog's crate exports (§7), and there the call site is a
file of that crate (More information has the run). `CARGO_MANIFEST_DIR` is not the root, because
a trybuild case is compiled inside a scratch project whose manifest directory holds no source.
Every `*.toml` of the directory is a locale file. `CatalogDef` lists every locale the macro read,
the ones that are linked (§4) and the pending messages of each (§3); it has no `const fn`, so no
type's layout is computed from a catalog's content (§10).

`catalog!(…, languages = "en,de")` states the declaration of §4 in place of the build's. It is
the seam a test's fixture catalog uses; FLUI's catalogs and an application's do not write it.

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
- a file whose name is not a tag in the spelling of §1;
- an `inherits` that names no file of the catalog, a file of another language, or a file that
  inherits from this one;
- a variable the source message does not declare, or one declared with another function;
- a `.match` on a plural or ordinal selector that has no variant for a category the file's
  language must cover (`one`, `few` and `many` in Russian), or has one for a category it may not
  name (`few` in English, and `many` in Czech, which holds for fractions alone);
- a message outside the profile of §1, and a message the specification makes a syntax or data
  model error.

The source file is held to the rule of its name, to the last two and to the declarations of §2;
a translation annotates its variables where they stand or declares them, as it likes. A file
without `inherits` stands alone, so `de-AT.toml` without the line must translate every message,
and one with it holds only what Austria writes differently. `inherits` names a file, and §5 reads
the pack of that file, so the check and the run time agree about where a message comes from;
nothing is inferred from the tag, because the parent CLDR gives a locale (`zh-Hant` is not under
`zh`) is not what truncating its tag gives.

`pending` is the exception written at its site: a listed message resolves from the source locale,
a key both listed and translated (in the file or one it inherits from) is an error, and
`CatalogDef` counts the pending messages of each locale.

**The plural categories** are a table in `flui-macros`, one row for each locale CLDR gives a rule
of its own. A file's row is its tag's or else its language's, and a language without a row has
`other` alone, as in CLDR. `flui-macros` does not link `icu_plurals` for it, since that would put
the ICU4X cohort and its data on the host's path of every crate (the last driver).

A row holds two sets for cardinals and two for ordinals: the categories a file must cover and the
categories it may name. Both are the categories ICU4X's rule gives some integer, and they differ
only while a change of CLDR waits. A category CLDR adds to a language may be named from the
release of FLUI that takes that data, and must be covered from the next release that may break
its users (a minor before 1.0, a major after). A category CLDR takes away need not be covered
from the first of those releases and may not be named from the second. So taking a CLDR release
turns no file that compiled into an error, in an application's catalogs as in a pack made outside
the workspace, and a file that follows the new rule compiles at once. A test compares the table
with `icu_plurals` (Confirmation): what must be covered is within what ICU4X selects, which is
within what may be named, and a row whose sets differ is listed there with the CLDR release that
changed it.

The walk does not need the table to agree with the data it runs on, which an application's lock
file can move ahead of FLUI's (the cohort is required by caret): a category the rules select and
the message has no row for takes the `*` row, which every selection ends in (§4), and a row for
a category the rules never select is never chosen.

### §4 A language is a pack of typed tables, linked when the build declares its language

```rust
#[derive(Clone)]
pub struct Pack<C: Catalog> { /* the tables of one locale of `C` */ }
impl<C: Catalog> Pack<C> {
    pub fn locale(&self) -> &str;
    pub fn bound(&self) -> BoundPack;                              // §7
}
```

A pack is four `'static` slices the macro writes as literals: its locale tag (beside it the pack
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
hold: the format number the macro wrote is the reader's; the tag is one `Locale` parses to
itself (`Locale::is_preferred_tag`, §1); every entry and every text run is a range of the text
on character boundaries; every program holds known operations whose extents stay inside the
programs; every argument slot is below its message's arity, and its operation
agrees with the kind the catalog (`SHAPE`) gives that argument; every selection table ends in the
wildcard row. So the writer in `flui-macros` and the reader in `flui-widgets` agree or the crate
does not compile, and the walk meets no state it has to refuse. The check costs the compiler in
proportion to the entries and the program words, never to the text (More information has the
run). `checked` returns the tables, not a `Result`, so the `const` of §7 compiles whatever a
`Pack` holds later.

The catalog's pack list is one `static` whose initializer chooses among the packs. It is
immutable data the macro writes, so a reloadable crate loses nothing when each of its images has
its own (ADR-0394 §5):

```rust
const ALL: [&PackTables; 3] = [&EN, &DE, &DE_AT];
static LINKED: [&PackTables; linked_len(&ALL, SOURCE, option_env!("FLUI_APP_LANGUAGES"))] =
    linked(&ALL, SOURCE, option_env!("FLUI_APP_LANGUAGES"));
```

```rust
// flui_platform
pub struct LanguageList<'a> { /* a declaration, checked */ }
impl<'a> LanguageList<'a> {
    pub const fn parse(list: &'a str) -> Option<Self>;   // None: an entry in another spelling
    pub const fn names(&self, tag: &str) -> bool;        // an entry has `tag`'s language
    pub fn locales(&self) -> impl Iterator<Item = Locale> + '_;
}
impl Locale {
    pub const fn same_language(left: &str, right: &str) -> bool;
    pub const fn is_preferred_tag(tag: &str) -> bool;    // §1: `Locale` parses it to itself
}
```

- The source locale's pack is always linked.
- With no declaration (a library's own tests, an application without `[app] languages`), every
  pack is linked: such an application may support any locale through `supported_locales`.
- With a declaration, a pack is linked when the list names its language. `same_language`
  compares the first subtags through one `const` table of the deprecated language codes, which
  `Locale`'s parser reads too in place of its `match` (`locale.rs:23`), so an application that
  declares `iw` links `he`. `inherits` stays inside a language (§3), so a linked pack's parents
  are linked.

**One reader of the declaration.** `LanguageList::parse` is the only code that splits
`FLUI_APP_LANGUAGES`: `linked` calls it in the `const`, and `flui-runtime`'s `declared` calls it
in place of its own split and takes `locales`. Its entries are separated by commas and spelled as
§1 says, deprecated codes allowed, which is what `flui` writes. A value set by hand in another
form (`DE`, `de_AT`, a space after a comma) names no list for both readers: the runtime warns and
declares nothing, as it does today for a tag that does not parse, and the catalogs link every
pack. The two cannot read one value as two lists.

A pack that is not chosen is a `const` no `static` refers to, and the compiler emits none of it:
this does not wait for the linker (More information has the probe). `option_env!` enters the
variable in the crate's dependency file, so a changed list rebuilds the catalog crates as it
rebuilds `flui-runtime` today. An application therefore names its languages once, in
`flui.toml`, and a language FLUI gains reaches the applications that declare it with no change
of theirs.

An application can still show a locale its build did not declare, through `supported_locales`,
`UiRuntime::set_application_locales` or a nested `Localizations`. `CatalogDef` lists the locales
the macro read beside the ones linked, so the first read of a catalog in a scope sees the case
exactly: a place of its order (§5) that a pack the catalog has would fill and the build left
out. That read is a debug assertion that names the locale and `[app] languages`; a release build
shows the next pack of the order.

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
one `Rc` the scope publishes: the locale, the bound packs (§7), the chain below, and behind
`RefCell`s the tables, the plural rules and the formatters of §6. The state is replaced,
and only then do the scope's readers rebuild, when the locale, the packs given to this
`Localizations` or the packs of the `Localizations` above it change. A rebuild of the
application's root with the same locale and packs keeps the state and every table in it.

**The dependencies.** A reader depends on the scope. A reader of a message with an integer
argument also depends on the regional formats of the `MediaQuery` above it, the one field
ADR-0278 §2 names, so a change of the user's digits or formats region rebuilds the readers that
write a number and no others. `Messages::of` reads both. `RegionalFormats` becomes `Copy`
(`NumberingSystem` keeps its three to eight bytes inline, Migration), so the read allocates
nothing whatever the user set.

**The chain.** `Localizations` computes, once for a locale, the CLDR fallback chain of that
locale (`icu_locale_fallback::LocaleFallbacker`: `de-AT`, `de`), cut at the first locale of
another language by `Locale::same_language`: CLDR gives some locales a parent of another
language (`hi-Latn` has `en-IN`), and §4 links by language.

**A pack's place.** The fallbacker normalizes the locale it is given before its first step and
drops a script the language and region imply, so a tag as a file spells it may be no step of any
chain: `zh-Hans`, `zh-Hant-HK` and `sr-Cyrl` are none. A pack is therefore never compared by its
tag. Its place is the first locale of the chain of its own tag, taken from the same fallbacker
when the scope builds a table: `zh-Hans.toml` is the pack of `zh`, `zh-Hant-HK.toml` of `zh-HK`,
`sr-Cyrl.toml` of `sr`, and `zh-Hant.toml` keeps `zh-Hant`, a step under `zh-TW` and `zh-HK` and
never under `zh-CN`. The scope's locale, a linked pack, a bound pack and the locales `CatalogDef`
lists all go through that one function, after `Locale` has parsed the tag, and nothing else
compares a locale with a pack.

Two files of one catalog can have one place (`zh.toml` and `zh-Hans.toml`), which the macro
cannot see: the data that implies a script is ICU4X's. The first read of a catalog in a scope
asserts in a debug build that the locales its `CatalogDef` lists have distinct places and names
the two files; a release build reads them in the order of their tags.

**The order.** A catalog's order is a list of places: the chain, with the place of each pack
that the catalog's pack at a chain place inherits from (§3) after that place, and the place of
the catalog's source pack last; a place stands once, at its first position. The first read of a
catalog in a scope builds that catalog's table, one entry for each message: for each place of
the order, the bound packs of that place in the order they were given and then the catalog's
linked pack of that place; the first that holds the message. The source is a place like the
others, so an application's bound `en` pack supplies an English string under `ja` as it does
under `en`. Later reads index the table. Fallback is by message, so a pack that holds three
strings supplies three.

**The key.** A catalog is a type, so its identity is the type's: `CatalogDef` holds the `TypeId`
of the catalog type, which the compiler keeps apart for two catalogs of one name in two modules,
for two versions of one crate and for a type declared inside a body. A `CatalogKey` is that
`TypeId` and a content hash the macro computes over the messages' signatures and the bytes of
every locale file. The scope keeps its tables in an `FxHashMap` by key. A table reads only the
bound packs whose catalog key equals its own, type and content both, because a pack is indexed
by message.

A reloaded image's catalog with other content (§10) has another key and builds its own table at
its first read. A value an older image made names the older catalog, whose table is still there
under its own key, so nothing is replaced and no two catalogs take turns at one table. The same
crate in two images with the same content is one key, and one table serves both.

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

- **The formatting locale** is decided by language, not by where the order found the message:
  the scope's locale when the pack's language is the scope's (`Locale::same_language`), and the
  pack's locale otherwise or with no scope. So under `en-IN` a message from the `en` source
  writes 12,34,567 as India does, under `de-CH` one from the `de` pack writes 1'234'567, a
  message from the `ar` pack takes Egypt's digits under `ar-EG` and Morocco's under `ar-MA`, and
  an English sentence shown under `ar-EG` because Arabic lacks it keeps ASCII digits unless the
  user set `nu`: English words around Arabic-Indic digits are neither language's.
- **The user's digits and region.** A number is written by a `DecimalFormatter` built from
  `formats.apply_to(&formatting_locale)` (ADR-0278 §2), where `formats` are the reader's.
  ICU4X reads `nu` from that tag: `ar-EG` with `-u-nu-latn` writes Latin digits and with
  `-u-nu-arab` Arabic-Indic ones. It does not read `rg` for a number (Context), so the scope
  applies it: where the tag carries `rg`, its region subtag is replaced by the override's region
  before the formatter is built. `en-US` with the formats of Germany is formatted as `en-DE`
  and writes 1.234.567, and `de` with those of Switzerland as `de-CH`. A language CLDR has no
  data for in that region is formatted as CLDR's chain for the pair gives, which ends in the
  language: `ru-US` writes as `ru`. The override is the user's and holds for every message,
  a fallback in another language included.
- **The formatters** are kept in the scope's state under the formatting locale, the reader's
  numbering system and region override (the two of its formats that change a number) and the
  grouping strategy: every input of the tag above and of the formatter's options, compared by
  value, so a hit builds no tag and a change of `rg` or `nu` is another key. `icu_decimal`
  takes the grouping strategy at construction, so each strategy a message names has its
  formatter. A scope keeps at most eight and a ninth replaces the one used longest ago.
  Building one reads the compiled data and allocates nothing (More information has the run), so
  a scope that goes through more than eight in a frame pays those reads and no heap. With no
  scope, a message with a number builds its formatter and its rules for the call from the same
  data and keeps nothing.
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
- **Direction of a message in its scope.** `Localizations` no longer asks a resource for the
  text direction: it gives its subtree `Directionality` from `Locale::is_rtl` of the resolved
  locale. A message whose direction is not that one is written whole between U+2066 (or U+2067
  for a right-to-left message) and U+2069, so an English fallback in a right-to-left paragraph
  stays one left-to-right run whatever digits it holds. It is the one case in which a message
  without arguments is copied.
- **The limit of that rule.** The direction compared is the scope's, not that of the
  `Directionality` nearest the reader. Reading the nearest one would give every reader of every
  message a second dependency, for the sake of a subtree that contradicts its own locale. A
  subtree shown in another direction is shown in another language and nests a `Localizations`
  (§7), which gives it the direction, the packs and the isolation together. A subtree that
  wraps itself in a `Directionality` against its locale, and a message read with no scope, get
  the message bare, laid out as a literal of the application would be.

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
const RU: Pack<WidgetsMessages> =
    pack!(flui::widgets::WidgetsMessages, "ru", "l10n/flui-widgets.ru.toml");

WidgetsApp::new(home).message_packs([RU.bound()])
```

```rust
#[derive(Clone, PartialEq)]
pub struct BoundPack { /* a pack with its catalog erased */ }
```

A bound pack is the one way to change a string or to add a language FLUI has no pack for. It may
hold any subset of the catalog's messages. A pack is a `const`: it is four `'static` slices, and
a `static` an application spells in a reloadable crate is one `flui run` warns of (ADR-0394 §5).
`pack!` reads its file relative to the file that writes the path (§2) and checks it against the
catalog at compile time with the rules of §3, the plural rule included, without the
missing-message rule: `catalog!` exports the catalog's messages and their argument kinds as a
macro, which `pack!` expands through, and the tables pass the `checked` of §4 against that
catalog's shape. A pack is typed by its catalog, so nothing binds a pack of `MaterialMessages`
to `WidgetsMessages` though both have a `back`; a key the catalog lacks is a compile error,
and a message the catalog gained since the file was written resolves from the next pack of the
order. `pack!(…, complete)` keeps the missing-message rule for an application that wants a
message added to the catalog to stop its build until the language has it.

`BoundPack` is compared by its key: the catalog's key, the locale and the hash of the file's
bytes the macro computed. A table reads a bound pack only under its own catalog key (§5), so a
`BoundPack` that an older image made and a `State` still hands on is passed over by a newer
catalog's table, whose strings come from the rest of the order until the value is made again.
`message_packs` exists on the three applications and on `Localizations`; a nested
`Localizations` walks its own packs first and then those of the one above it, so a subtree shown
in another language keeps the application's strings.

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

### §10 Under `flui run` an edited locale file is a reassemble

A locale file is a file of a directory a `catalog!` names, or the file a `pack!` names, where a
source of a reloadable crate spells the invocation. The tool reads the invocations by the
macro's name from the tokens it already parses for the shape (ADR-0393 §2), as it reads
`thread_local!` for ADR-0394 §5, resolves each path against the file that writes it, and counts
a file as a locale file only if the staged build read it.

- `flui run` watches each of those directories and files as it watches the library's sources.
  Without the watch an edit is not seen until an edit of a source follows it.
- A changed locale file is placed at Reassemble. ADR-0393 §2 places every other file the build
  read and the tool does not parse at Restart, which retires the application: the price of one
  corrected word would be the state of the screen it is on.

Reassemble is sound for this file because the edit changes no Rust token. A type that an
unchanged source names is the same type, or that source no longer compiles and nothing is staged:
a changed declaration changes an accessor's signature, and the accessor of a removed message is
gone. No layout is computed from a catalog's content, since `CatalogDef`, `Pack` and `Message`
have no `const fn` that answers a number. A value an older image made (a `Message` in a `State`,
a callback) names its own image's catalog, which stays mapped (ADR-0394 §4), and reads that
catalog's table (§5). The new image's catalog has another content hash, so its first read after
the reassemble builds a table from the edited file, and a pack bound from an edited file is
another `BoundPack`, which replaces the scope's state (§5).

Two cases are not placed, and stay as they are today. A locale file whose invocation another
macro's expansion writes is not seen by the tool and is not watched. A file added to a directory
is read when cargo next rebuilds the crate, since cargo follows the files a macro included and
not the directory.

### Failure paths

- **No user code.** Resolving and formatting call no callback, no `Display`, no `Into` and emit no
  `tracing` event: the arguments are integers and string slices, converted by the caller before
  the call. The scope's tables, rules and formatters are in `RefCell`s borrowed only inside the
  module, around code that is FLUI's or ICU4X's, so no re-entry finds them borrowed.
- **A pack the reader would refuse** does not exist at run time: `checked` (§4) stops the build.
  Its panics say `BUG:` and the invariant, since only the macro can break one.
- **A locale the build left out** (§4) and **two files of one place** (§5) are asserted before
  the table is built and before any `RefCell` of the scope is borrowed, so the panic of a debug
  build leaves no borrow and no half-built table, and the next read asserts again.
- **A category the table and the data disagree on** (§3) takes the `*` row or is never chosen.
  No state of the plural table can make the walk fail.
- **A region override with no data** for the language (§6) formats as the language does.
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
  table for each catalog key read in it, one rule set for each pack's locale it selected with,
  eight formatters, and the packs the application bound. The keys are the catalog types of the
  program, and under `flui run` those of each image whose catalogs changed, of which the tool
  loads two hundred at most before it replaces the process (ADR-0394 §4).
- **A reloaded image.** Its catalogs have their own keys and tables (§5). A callback of an older
  image that formats after the reload reads its own image's catalog, which stays mapped
  (ADR-0394 §4), under that catalog's table: no table is rebuilt and none is shared between two
  contents.
- **A scope replaced** while a callback holds an older `Messages`: the callback formats in the
  language it was built under, and the rebuild its reader got gives the next callback the new one.

### Targets

| Target | Bar | Held by |
|---|---|---|
| Resolve a message without arguments whose direction is its scope's, after the first read of its catalog in the scope | 0 allocations, 1 `depend_on`; the table is found by one lookup of its key (at `ef77dfebb`: a lookup by `TypeId`, an `Rc` clone and a downcast, `localizations.rs:318`) | `messages::a_message_resolves_without_the_heap` |
| First read of a catalog in a scope | 1 allocation, 8 bytes a message | the same test |
| Two catalogs named `Messages` in two modules of one crate, read in turn | each has its table, and the second read of each allocates nothing | `messages::two_catalogs_of_one_name_have_a_table_each` |
| Format `tab_position(2, 4)`, after the scope's first number, under a `MediaQuery` whose formats set `nu` | 1 allocation, the output; 2 `depend_on` | `messages::a_formatted_message_allocates_its_output_alone` |
| A pack whose tag writes a script | `zh-Hans`, `zh-Hant`, `zh-Hant-HK` and `sr-Cyrl` packs: `zh-CN` and `zh-Hans` read the first, `zh-TW` the second, `zh-Hant-HK` the third and then the second, `sr-RS` the fourth, and `sr-Latn-RS` none of them | `messages::a_pack_is_read_at_its_place_in_the_cldr_chain` |
| Rebuild the application's root with the same locale and packs | the scope's state is the same `Rc`, no table is built again and no reader of a message rebuilds | `messages::a_root_rebuild_keeps_the_scopes_tables` |
| Construct an indicator with its default label | 0 allocations for the label (at `ef77dfebb`: 1) | `messages::a_default_label_asks_nothing_of_the_heap` |
| A broken translation | each case of §3, and a source message of two variables without its declarations (§2), refuses to compile, naming file, key and locale | trybuild `crates/flui-widgets/tests/catalog_ui/fail/*.rs`, one case for each rule (Confirmation lists them) |
| A reworded source | `tab_position` with its pattern reworded to name `$count` first keeps the signature `(index, count)` | trybuild `catalog_ui/pass/a_reworded_pattern_keeps_its_parameters.rs` |
| Plural forms and digits | Russian 1, 2, 5, 21 select `one`, `few`, `many`, `one`; `-u-nu-arab` and `-u-nu-latn` write different digits; 1234567 from the `en` source is 12,34,567 under `en-IN`, 1.234.567 under `en-US` with the formats region `DE`, and 1,234,567 with the region `EG`; an English fallback under `ja` selects `one` for 1 | `messages::a_message_selects_by_its_translation_and_writes_its_readers_digits` |
| A fallback across directions | under `ar-EG`, `page_position(2, 4)` from the English source is U+2066, "Page 2 of 4", U+2069; with `-u-nu-arab` each number is Arabic-Indic between U+2068 and U+2069 and the words keep their order inside the same isolate | `messages::a_message_that_falls_back_keeps_its_own_digits_and_direction` |
| A fallback laid out | in a right-to-left paragraph, "3 rows selected" from the English source has the box of "3" left of the box of "rows", and the same text without its isolate has it right; "Actions for Alice" with the name bare and with the name between U+2068 and U+2069 place their letters in one order | `messages::a_fallback_is_one_left_to_right_run_in_a_right_to_left_paragraph`, over `TextPainter::boxes_for_selection` |
| A linked pack | its text, 8 bytes for each message of its catalog, its program words and at most 128 bytes; no code | `messages::a_linked_pack_is_its_text_and_eight_bytes_a_message` |
| The packs a build links | the source always; every pack with no declaration; with one, the packs whose language a declared tag names, `iw` naming `he`; a list in another spelling (`DE`, `de_AT`, `en, de`) is no declaration for the catalogs and for the runtime alike | `messages::a_catalog_links_the_packs_of_the_declared_languages`, over fixture catalogs that state `languages`; `flui-platform` `preferences_contract`: `a_declaration_is_read_by_one_parser`; `flui-runtime` `a_declaration_in_another_spelling_declares_nothing`; `flui-cli` `the_languages_flui_writes_are_a_list_the_build_reads` |
| A catalog over a bound | refused by the macro with the catalog's name and the bound | `flui-macros` `catalog::bounds::a_catalog_over_a_bound_is_refused_by_name` |
| Binary size with `en` alone | `counter_release_bytes` and `counter_wasm_bytes` each grow by at most 98 304 bytes (96 KiB): 0.40% of 24 546 728 and 0.62% of 15 830 656. The CLDR plural and decimal data of every locale is 66 638 bytes of source literals in `icu_plurals_data` and `icu_decimal_data` 2.4.0 | the two lines of `perf/size.toml`, which the change rewrites from the `size` job's log: the difference of each is the measured growth. The job itself fails only past 2%, so it holds the lines and not the bar |
| An edited locale file under `flui run` | placed at Reassemble; the edited string shows and a `State` beside it keeps its value | `flui-cli` `an_edit_is_placed_by_its_shape` (rows: a locale file of a `catalog!` and the file of a `pack!` at Reassemble, a file of a like-named directory the build did not read at no tier, a file another macro reads at its Restart), `an_edited_locale_file_is_reassembled_with_state_kept` on the legs that run `an_edited_counter_keeps_its_count_across_two_images` |
| A CLDR release that changes a language's integer categories | every file that compiled still compiles, and a file that names the new category compiles | `flui-macros` `catalog::plural::a_row_admits_a_category_before_it_requires_it` |
| Packages added to the default graph | 5: `icu_plurals`, `icu_plurals_data`, `icu_decimal`, `icu_decimal_data`, `fixed_decimal` | `crates_*` of `perf/size.toml`, the `deps` job |
| The host's path of every crate | `flui-macros` reaches none of `icu_provider`, `icu_normalizer`, `unicode-normalization`, `mf2-syntax` and `message-format` | `reach-forbid` in its manifest, read by the reach check (ADR-0081 §2) |
| A message added to a catalog | a pack written before it existed still compiles, and that message resolves from the source | trybuild `catalog_ui/pass/pack_without_a_message.rs`, `messages::a_bound_pack_supplies_its_messages_and_the_order_the_rest` |

### Consequences

- Good, because a new string is one line of TOML and one generated item, and breaks no
  application and no translation; neither does a CLDR release FLUI takes (§3).
- Good, because an application names its languages once, in `flui.toml`. No feature mirrors the
  list, and a language FLUI gains is a file: the applications that declare it link it at their
  next build.
- Good, because the six constructors stop allocating their default label, the readers' own
  English fallbacks and the four panics go, and one function decides what a missing language
  shows.
- Good, because the first number FLUI formats takes the user's digits and formats region from
  the field ADR-0278 named: the digits through the tag that record builds, the region by the
  step §6 adds, since ICU4X does not read `rg` for a number. A user of English in India or of
  German in Switzerland gets that region's grouping from the one `en` or `de` pack.
- Good, because an application's own strings use the same macro, check and scope.
- Good, because a string edited under `flui run` shows at a reassemble with the `State` kept
  (§10).
- Good, because a reworded sentence cannot swap two numbers: the parameters are the
  declarations (§2).
- Good, because `flui-macros` gains no dependency: nothing new is compiled or run on the host
  ahead of every crate.
- Bad, because `flui-macros` gains a MessageFormat 2 parser of its own (`mf2-syntax` 3.0.0 has
  992 lines in its `parser.rs`) and a table of plural categories. Each is held by a test against
  its source: the working group's suite, and `icu_plurals`.
- Bad, because a message outside the profile of §1 is refused until the profile grows: dates,
  currencies and fractions are not formatted by a message yet, and a message cannot select on a
  string.
- Bad, because a source message with two variables takes a line for each declaration where one
  line would read.
- Bad, because a language's row can ask for less than its CLDR rule until the next release that
  may break (§3): a file that leaves the new category out compiles meanwhile, and shows its `*`
  variant for the numbers of that category.
- Bad, because two files of one place (`zh.toml` beside `zh-Hans.toml`) are found by a debug
  build's first read of the catalog and not by the compiler: the data that says so is ICU4X's,
  which `flui-macros` does not link.
- Bad, because §10 places a file by the name of the macro that reads it, and replaces a row of
  ADR-0393 §2 for it. A crate's own macro named `catalog!` or `pack!` whose file changed a layout
  would be placed too low; the tool reads `thread_local!` by name on the same terms.
- Bad, because a `FLUI_APP_LANGUAGES` set by hand in another case or with `_` declares nothing,
  where the runtime accepted it before. `flui` writes the one spelling.
- Bad, because a subtree under a `Directionality` against its locale gets its messages bare
  (§6).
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
- Neutral, because `catalog!` has one argument only fixtures write (`languages`, §2): the
  declaration is a fact of the build, and a test needs a catalog whose build left a language out.

### Confirmation

- The compiler: the items of a catalog type (a message that does not exist, a wrong argument
  count or kind, does not compile); `checked` over every pack a crate names (§4); `Pack<C>` (a
  pack of another catalog does not bind); `#[non_exhaustive]` on `Localized`.
- trybuild, `crates/flui-widgets/tests/catalog_ui/`, a test binary of its own in the `trybuild`
  group as `routable_ui` is, each case with its locale files in a directory beside it (§2).
  `fail/`, one case for each rule of §1 to §3 and §7: `file_name_not_a_tag`,
  `deprecated_language_code`, `missing_message`, `missing_message_of_a_file_without_inherits`,
  `extra_message`, `inherits_no_file`, `inherits_another_language`, `inherits_cycle`,
  `undeclared_argument`, `retyped_argument`, `arguments_without_declarations`,
  `uncovered_plural_category`, `unselected_plural_category`, `function_outside_the_profile`,
  `string_selector`, `syntax_error`, `data_model_error`, `pending_and_translated`,
  `pack_unknown_message`, `pack_incomplete`, `pack_tag_not_a_tag`.
  `pass/`: `inherited_messages_are_complete`, `pack_without_a_message` (its file lies beside the
  case, so a `pack!` that took the call site's file, which is `flui-widgets`' own, would not
  find it), `catalog_written_by_a_macro_rules` (the directory is beside the file that writes the
  path), `a_reworded_pattern_keeps_its_parameters`. The suites run on `main`, so the change runs
  them before its pull request.
- `flui-macros`, `catalog::conformance::the_working_groups_sources_parse_or_are_refused_as_stated`
  runs the parser over every `src` of `test/tests/syntax.json`, `syntax-errors.json`,
  `data-model-errors.json`, `pattern-selection.json`, `functions/integer.json`,
  `functions/string.json` and `bidi.json` of `unicode-org/message-format-wg@7f142fb4`, vendored
  beside the test. It compares the `type` of `expErrors` where a case states one. Which of the
  other cases lie outside the profile is not the parser's own verdict: a list vendored beside
  the suite names each such case and the construct it is refused for. A case on the list is
  refused with that construct named, a case off it parses, and the test fails on either the
  other way round, so a parser that refuses a message of the profile is red.
- `flui-widgets`, `messages::the_working_groups_cases_format_as_stated` formats the cases of
  those files that are inside the profile and state an `exp`, from a fixture catalog whose
  messages the `flui-macros` test compares with the suite's `src`. It compares `exp` with U+2066
  to U+2069 removed from both sides, since §6 isolates fewer values than the Default Bidi
  Strategy; `a_value_is_isolated_only_where_directions_can_mix` holds the isolation, a marked
  message included.
- `flui-macros`, `catalog::plural::the_integer_categories_are_those_icu_plurals_selects`, with
  `icu_plurals` as a development dependency: for every two- and three-letter language subtag,
  and every tag the table has a row for, take the cardinal and ordinal categories `icu_plurals`
  gives the integers 0 to 10 000 and m × 10^k for m from 1 to 99 and k from 4 to 7. What the row
  must cover is within them and they are within what it may name; the two sets of a row are
  equal unless the test lists the row with the CLDR release that changed it; a language without
  a row gets `other` alone. `a_row_admits_a_category_before_it_requires_it` holds the two steps
  of §3 over a row written for the test.
- `flui-widgets`, module `messages` of `tests/main.rs`: the tests the Targets table names, and
  `a_message_resolves_from_its_source_with_no_localizations_above`,
  `a_bound_pack_of_the_source_language_is_read_under_every_locale`,
  `a_bound_pack_is_read_by_its_own_catalog_alone`,
  `a_nested_localizations_keeps_the_packs_above_it`,
  `a_reader_under_another_media_query_writes_its_own_formats`,
  `a_locale_the_build_left_out_is_a_debug_assertion` and
  `two_files_of_one_place_are_a_debug_assertion` (each over a fixture catalog, the first one
  stating `languages`),
  `a_value_is_isolated_only_where_directions_can_mix`,
  `a_callback_formats_with_the_messages_its_build_read`. The content half of a catalog's key is
  reached only by two images of one crate, so the test that holds it is the tool's
  (`an_edited_locale_file_is_reassembled_with_state_kept`).
- `flui-widgets`, `every_locale_file_is_a_locale_of_its_catalog` compares the files of each
  catalog's directory with the locales its `CatalogDef` lists, linked or not, since the macro
  cannot see a file added beside the ones it read, and checks that their places (§5) are
  distinct.
- `flui-platform`, `preferences_contract`: `two_tags_have_one_language_through_the_aliases`
  compares `Locale::same_language` with the language `Locale` parses, for every pair of two- and
  three-letter subtags of which one is a deprecated code or its replacement, and for a sample of
  the rest; `a_preferred_tag_is_one_the_parser_gives_back` compares `Locale::is_preferred_tag`
  with `Locale`'s parsing for every two- and three-letter language, with and without a script
  and with each two-letter and three-digit region, and for other cases and separators;
  `a_declaration_is_read_by_one_parser` is a table of lists `LanguageList::parse` reads and
  refuses. The compiler holds the macro to the same answer through `checked` (§4).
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

Below `flui-widgets` the change touches three crates:

- `flui-platform`: `Locale::same_language`, `Locale::is_preferred_tag` and `LanguageList` (§4);
  the deprecated language and region codes become two `const` tables that those functions and
  `Locale`'s parser read, in place of the parser's two `match`es; `NumberingSystem` keeps its
  bytes inline, and `RegionalFormats` derives `Copy`.
- `flui-runtime`: `declared` reads `LanguageList` in place of `locales_of`'s split (§4).
- `flui-cli`: the run watches the locale files and places an edit of one at Reassemble (§10),
  in `commands/run/image_session.rs` and `placement.rs`, with the rows of
  `an_edit_is_placed_by_its_shape`; `docs/hot-reload.md` says so.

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

Sections of accepted records this record replaces, each in the one clause named:

- ADR-0323 §4, in the table "Go, with what replaces them", the item `WidgetsLocalizations` of the
  row that begins with `LocalizationsDelegate::Resources`. The rest of the row stands.
- ADR-0020 §6, the clause that names a barrier by "a string of the `WidgetsLocalizations` above
  the navigator": the barrier resolves `WidgetsMessages::DISMISS` or `DISMISS_MENU` where it is
  built.
- ADR-0216 §4, the clause that labels the revealed control
  `WidgetsLocalizations::context_menu_button_label(target)`: it resolves
  `WidgetsMessages::actions_for(target)`.
- ADR-0393 §2, in the table of tiers, the clause "a file of one that the build read and the tool
  does not parse changed" of the Restart row: a locale file is placed at Reassemble (§10), and
  the clause stands for every other file.

No decision of ADR-0278, ADR-0028, ADR-0081 or ADR-0394 is replaced. ADR-0278 §2 stands as
written: a reader of a number depends on the `MediaQuery` field, the formatter is built from
`apply_to`, and the scope of `Localizations` keeps formatters under the two formats that change
a number, not a copy of them. Two statements of fact are rewritten in the same change, each
with the `Revised:` line the rule for a rewritten record asks for: ADR-0278's consequence that
nothing formats a number, and ADR-0081's account of where `GlobalWidgetsLocalizationsDelegate`
lives.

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
  recovery, the six data model errors, `no_std`, under the MIT license: 3 599 lines of `src`
  beside the 2 341 of `mf2-model`. FLUI would write the profile, the checks of §3 and the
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
  - `Span::local_file` of a path literal names the file that writes it, and an emitted
    `include_bytes!` of a relative path resolves beside it and enters the crate's dependency
    file. Through a `macro_rules!` another crate exports, `Span::call_site().local_file()` is
    that crate's source and the literal's span is still the invoking crate's file (three
    crates: a procedural macro, a library that exports the `macro_rules!`, an application);
  - `const ID: TypeId = TypeId::of::<T>()` compiles;
  - ICU4X 2.4.0 with `compiled_data`. `LocaleFallbacker`: `zh-Hans` gives `zh`; `zh-Hans-CN`
    gives `zh-CN`, `zh`; `zh-Hant` gives `zh-Hant`; `zh-Hant-HK` gives `zh-HK`, `zh-Hant`;
    `zh-TW` gives `zh-TW`, `zh-Hant`; `sr-Cyrl-RS` gives `sr-RS`, `sr`; `sr-Latn-RS` gives
    `sr-Latn-RS`, `sr-Latn`; `en-IN` gives `en-IN`, `en-001`, `en`; `hi-Latn` gives `hi-Latn`,
    `en-IN`, `en-001`, `en`; `iw` is not respelled. `DecimalFormatter` over 1234567: `en`
    1,234,567; `en-US-u-rg-dezzzz` 1,234,567; `en-DE` 1.234.567; `en-EG` 1,234,567; `en-IN`
    12,34,567; `en-ZA` a space between groups; `de-u-rg-chzzzz` 1.234.567; `de-CH` 1'234'567; `es`
    1.234.567; `es-MX` 1,234,567; `ru-US` as `ru`. Building a `DecimalFormatter` (with and
    without `nu`, with a grouping strategy) and a `PluralRules` allocates nothing, counted by a
    global allocator. `many` is a category of some integer in `fr`, `es`, `it`, `pt`, `pt-PT`
    and `ca`, and of none in `cs`.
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
  takes. Drop the region step of §6 when ICU4X reads `rg` for a number's symbols. Read the
  nearest `Directionality` in §6 if applications turn out to set one against their locale.
