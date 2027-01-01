# ADR-0550: A localized string is a message of a typed catalog compiled from MessageFormat 2 sources

- **Status:** Accepted (2026-12-28)
- **Date:** 2026-12-27
- **Revised:** 2027-01-01: Targets and Confirmation name `crates/flui-platform/tests/preferences.rs` directly.
- **Supersedes:** [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  §4 only for the item `WidgetsLocalizations` of the row of "Go, with what replaces them" that
  begins with `LocalizationsDelegate::Resources` (the rest of the row stands)
- **Supersedes:** [ADR-0020](ADR-0020-transition-modal-route-seam.md) §6 only for the clause that
  names a barrier by a string of the `WidgetsLocalizations` above the navigator (the barrier
  resolves `WidgetsMessages::DISMISS` or `DISMISS_MENU` where it is built)
- **Supersedes:** [ADR-0216](ADR-0216-gesture-alternatives.md) §4 only for the clause that labels
  the revealed control `WidgetsLocalizations::context_menu_button_label(target)` (it resolves
  `WidgetsMessages::actions_for(target)`)
- **Supersedes:** [ADR-0393](ADR-0393-a-development-reload-applies-one-of-three-tiers-chosen-from-the-shape-of-the-edit.md)
  §2 only for a locale file: the Restart row's clause on a file the build read and the tool does
  not parse, and the Process restart row's "Anything else the build's dependency information
  names" (a locale file is placed at Reassemble; both clauses stand for every other file)
- **Supersedes:** [ADR-0278](ADR-0278-regional-formats-are-the-unicode-locale-extension-keys.md)
  §1 only for "`apply_to` adds the formats to `locale` as `u` keywords" (every field but the
  numeric region); §2 only for its second and fourth sentences, for a number's reader and
  formatter (a reader of a number depends on `preferred_locales` too, and its formatter is built
  from parts); and §3 only for the cell "the region of `LC_TIME`" of the Linux row under
  "Numbering, region" (the Linux host also reports `LC_NUMERIC`'s region as the numeric region)
- **Supersedes:** [ADR-0557](ADR-0557-an-applications-menus-are-one-widget-and-an-entry-is-the-command-a-key-performs.md)
  §10 only for "The words of these entries are in `WidgetsLocalizations`" (they are messages of
  `WidgetsMessages`, and so are the titles of the standard menus, `MENU_FILE` to `MENU_WINDOW`)
- **Related:** [ADR-0028](ADR-0028-design-system-decoupling-contract.md) (the localizations
  substrate lives below both design systems),
  [ADR-0173](ADR-0173-complete-locale-identity-and-resource-selection.md) (the locale a
  `Localizations` resolves is a supported resource locale, and the `in`/`iw`/`ji` equivalences),
  [ADR-0278](ADR-0278-regional-formats-are-the-unicode-locale-extension-keys.md) (the user's
  formats reach a reader through `MediaQuery`; its §2 gives a formatter `apply_to`, and its §3
  says what each host reports),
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
one trait in `flui-widgets`. The facts below are read at `c2a068059`.

| Fact | Evidence |
|---|---|
| `WidgetsLocalizations` has 33 required methods: the text direction, 28 strings returned as `&'static str` and 4 built with `format!` | `crates/flui-widgets/src/localization/widgets_localizations.rs:24`, `:195`, `:201`, `:214`, `:248` |
| No language but English has a string. `GlobalWidgetsLocalizations` forwards every method to the English default and differs only in direction | `crates/flui-widgets/src/localization/global_widgets_localizations.rs:16`, `:43` |
| A string is `&'static str`, so a set of strings loaded while the application runs cannot implement the trait without leaking | `widgets_localizations.rs:29` |
| "Page 2 of 4" is `format!("Page {page} of {page_count}")`: ASCII digits and English word order in every locale, and no plural form anywhere | `widgets_localizations.rs:201` |
| 20 production sites read the trait: 13 in `flui-widgets`, 7 in `flui-material`. Four panic when no `Localizations` is above them; the others each write their own English fallback, and the editing commands repeat four English literals beside the default | `crates/flui-widgets/src/popup_menu.rs:743`, `text/selection_menu/toolbar_items.rs:305`, `toolbar_pages.rs:191`, `crates/flui-material/src/selection_toolbar.rs:214`; `crates/flui-widgets/src/text/selection_menu/mod.rs:532` |
| Five types implement the trait. The three in tests each write all 33 methods to change at most five strings | `crates/flui-widgets/tests/modal_barrier.rs:338`, `tests/page_view.rs:905`, `crates/flui-material/tests/common/mod.rs:111` |
| "Loading" is a literal in seven places. Six are constructors that have no build context, so no trait method can reach them, and each allocates the `String` on every construction | `crates/flui-widgets/src/controls/activity_indicator.rs:92`, `motion/shimmer.rs:95`, `crates/flui-material/src/progress_indicator/circular.rs:61`, `linear.rs:94`, `loading.rs:167`, `wavy.rs:131`, `crates/flui-cupertino/src/activity_indicator.rs:298` |
| A percentage is `format!("{percent}%")` in three places | `crates/flui-widgets/src/scroll/interactive_viewer/semantics_node.rs:42`, `crates/flui-material/src/progress_indicator/mod.rs:89`, `crates/flui-cupertino/src/activity_indicator.rs:303` |
| The design systems name their missing strings as deferrals: a dialog without a title has no name, and a tab has no "Tab 2 of 4" | `crates/flui-material/src/dialog.rs:351`, `navigation_bar.rs:250`, `tabs.rs:294`, `app.rs:152`, `crates/flui-cupertino/src/app.rs:123` |
| `Localizations` is a `StatelessView`: it builds its resources again on every build, its scope notifies on the locale alone, and its build panics without a delegate for the widgets resource | `crates/flui-widgets/src/localization/localizations.rs:229`, `:213`, `:354`, `:266`, `:375` |
| The user's digits and formats region are carried as `-u-nu-` and `-u-rg-`. They reach a reader as a field of `MediaQuery` that the reader depends on alone, not through `Localizations`; nothing formats a number for a locale yet | ADR-0278 §2 and its Consequences, `crates/flui-platform/src/preferences/regional.rs:366` |
| The ICU4X 2.4.0 cohort is in the graph through Parley and `icu_segmenter` (`icu_locale_core`, `icu_provider`, `icu_locale_fallback`, `zerovec`); `icu_plurals` and `icu_decimal` are not. The workspace requires the cohort by caret, so an application's lock file may hold a later 2.x and its CLDR data | `Cargo.lock`, `Cargo.toml:579`, `:581`, `:588` |
| `LocaleFallbacker` normalizes the locale it is given before the first step: it drops a script the language and region imply. The chain of `zh-Hans-CN` is `zh-CN`, `zh` and that of `zh-Hant-HK` is `zh-HK`, `zh-Hant`; no chain has the step `zh-Hans` | `icu_locale_fallback` 2.4.0 `src/lib.rs:255`, `src/algorithms.rs:45`; the run in More information |
| `DecimalFormatter` does not read `-u-rg-`: its symbols are data of language priority, whose locale leaves the region override out. `en-US-u-rg-dezzzz` writes 1,234,567 and `en-DE` writes 1.234.567 | `icu_decimal` 2.4.0 `src/decimal_formatter.rs:84`, `icu_provider` 2.4.0 `src/marker.rs:526`, `icu_locale_core` 2.4.0 `src/preferences/locale.rs:49`; the same run |
| An application's languages are a compile-time fact of every crate in its build: `flui` writes `[app] languages` of `flui.toml` into the project's `[env]` as `FLUI_APP_LANGUAGES`, each tag in one spelling (`zh-Hant-HK`), and `flui-runtime`, a dependency of the application, already reads it with `option_env!`. The runtime parses the list with `Locale`'s parser, which also takes another case and `_`, and ignores the whole list when one entry fails | `crates/flui-runtime/src/ui_runtime/application_locales.rs:16`, `:21`, `crates/flui-cli/src/config.rs:593`, `:634`, `crates/flui-cli/src/languages.rs:42` |
| `Locale` respells three deprecated language codes and six region codes when it parses a tag, through two private functions that are not `const` | `crates/flui-platform/src/preferences/locale.rs:23`, `:32` |
| `flui run` watches the library's sources, the manifest, the build script, `.cargo` and the lock file, so a directory `l10n/` beside `src/` is not watched. Once watched, a changed file the build read that the tool does not parse takes a restart, which retires the application, where it lies under the library's sources or beside the manifest (ADR-0393 §2's row), and a process restart where it lies elsewhere in the package: `changes` tests `outside` first, and `l10n/en.toml` is outside. A `static` a reloadable crate spells is warned of once | `crates/flui-cli/src/commands/run/image_session.rs:758`, `:418`, `:436`, `crates/flui-cli/src/commands/run/placement.rs:246`, ADR-0393 §2, ADR-0394 §5, `crates/flui-cli/src/commands/run/statics.rs:4` |
| The locale `Localizations` is given does not carry the user's region. Resolution returns the preferred locale only on an exact match and the supported entry on a language match: `ar` for a user of `ar-EG` where the application declares `ar`, `en-US` for a user of `en-IN` or `de-DE` where it declares nothing. No `rg` arrives in its place: each host drops a formats region equal to the first preferred locale's region (Windows, Apple and Linux all through `region_override`), and Android and the web report none. So the user's formats region is the override or the first preferred locale's region (Linux's numbers aside, next row), and a host that spells the first language without a region (`LANGUAGE=de:en`) sends it as the override | `crates/flui-widgets/src/localization/locale_resolution.rs:122`, `:153`, `crates/flui-widgets/src/app/widgets_app.rs:290`, `crates/flui-native/src/preferences/regional.rs:144`, `:183`, `windows/regional.rs:47`, `apple/regional.rs:58`, `locales.rs:45`, ADR-0173 ("Resolution returns a supported resource locale"), ADR-0278 §3 |
| Linux sets formats by category. The host takes the override from `LC_TIME` (`LC_ALL`, then `LC_TIME`, then `LANG`), as ADR-0278 §3 decides for the week and the clock, and reads no `LC_NUMERIC`. So under `LANG=en_US.UTF-8 LC_TIME=en_DK.UTF-8`, a common way to get ISO dates, or KDE Plasma's formats "Numbers: United States" beside "Time: Denmark", the override is `DK`, and `en-DK` writes 1.234.567 where glibc and every other program of that user write `LC_NUMERIC`'s 1,234,567. Windows and Apple report one formats region for dates and numbers alike | `crates/flui-native/src/preferences/regional.rs:171`, `:182`, `linux.rs:195`, ADR-0278 §3 (its Linux row); the run in More information |
| `RegionalFormats::apply_to` allocates on every call: a `Vec` and a `String` for each key, then the tag's subtags collected and the tag cloned or written again. Parsing a tag with two keywords into ICU4X's locale allocates once more | `crates/flui-platform/src/preferences/regional.rs:340`, `crates/flui-platform/src/preferences/locale.rs:197`; the run in More information |
| "Catalog" already names the widget catalog in `flui-widgets`, and two test modules carry it | `crates/flui-widgets/src/lib.rs:3`, `crates/flui-widgets/tests/main.rs:24` |
| `RegionalFormats` is `Clone` and not `Copy`, since `NumberingSystem` is a `Box<str>` of three to eight bytes; `MediaQuery::regional_formats_of` clones it | `crates/flui-platform/src/preferences/regional.rs:163`, `:253`, `crates/flui-view/src/environment/media_query.rs:387` |
| An application that declares languages supports those; one that declares none supports US English alone unless it gives `supported_locales` | `crates/flui-widgets/src/app/widgets_app.rs:255`, `:290`, `:297` |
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
- A number is written for the region whose formats the user reads, on every host and whichever
  locales the application declares.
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
three digits, with `-` between them, and nothing after: no variant (`de-1996`), no extension
(`en-US-u-nu-latn`), no private use. The macros refuse any other spelling, and refuse a
deprecated code `Locale` respells (`iw`, `in`, `ji` and the six regions of `locale.rs:32`) with
the preferred one in the error. `Locale::is_preferred_tag` (§4) is this grammar and this
refusal, nothing wider: every tag it accepts is one `Locale` parses to itself, and a tag
`Locale` parses to itself with a variant or an extension is not a pack's tag. Two pack tags
name one language exactly when their first subtags are equal bytes: `flui-macros` decides "the
same language" (§3) and a file's plural row by that comparison. The nine codes are the only
language data the macro repeats from `flui-platform`, and it repeats them for the wording of
its error alone: `checked` (§4) asks `Locale::is_preferred_tag` the same question in the
`const`, so a tag the macro let through against `Locale` still stops the build.

A key is `[a-z][a-z0-9_]*` and no Rust keyword of any edition, strict or reserved (`gen`
included), since it becomes an item's name. A TOML literal string does no escaping, so a
message is written as the specification writes it; a comment is a note to the translator.
`taplo` formats the files in the `checks` job as it does every other TOML file.

The compiler accepts a stated profile of the LDML 48.2 syntax: simple and complex messages,
`.input`, `.local`, `.match` over at most four selectors and 64 variants, at most eight
arguments, and two functions. `:string` takes no option. `:integer` takes `select` (`plural`,
which is its default, `ordinal`, `exact`) and `useGrouping` (`auto`, `always`, `never`, `min2`:
the four grouping strategies of `icu_decimal`). A variable with no annotation and no
declaration is a string. Three limits narrow it. The first two keep Unicode normalization out of
the build and out of the walk, and the third ties every number to an argument:

- A selector is an `:integer`. The specification compares a `:string` selector with its keys in
  Normalization Form C (`spec/functions/string.md`; `test/tests/functions/string.json`, ":string
  normalizes the comparison value"), which would put a normalizer and a buffer in the walk.
- A variable's name is `[a-z][a-z0-9_]*` and, as a key, no Rust keyword of any edition, strict
  or reserved: it becomes a parameter of the accessor (§2) and a name in the shape of §7, and
  `$type` or `$self` would fail inside the expansion, `self` even as a raw identifier. A key of
  a `.match` is a category name or an integer. The specification compares names and keys as if
  normalized (`spec/syntax.md`); on these forms the comparison is of bytes.
- The operand of `:integer` is a variable: an argument, which the annotation makes an `Integer`
  (§2), or a `.local` whose own operand is one. A literal operand (`{|5| :integer}`,
  `.local $n = {|1| :integer}`) is refused, so a message writes a number exactly where its
  argument list holds an `Integer`, which is what `Arguments::HAS_INTEGER` (§5) states.

Markup, the `u:` options, every other option of the two functions (`signDisplay`,
`minimumIntegerDigits` and `maximumSignificantDigits` of `:integer` among them), another value
of `select` or `useGrouping`, a `.match` over a string and every other function are refused
with an error that names the construct, the option or the value: a message outside the profile
never compiles to something else.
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

The macro keeps the field's word. A message catalog is what gettext, ICU and Xcode's String
Catalog call a set of messages in its languages, and it is the word of this record's title.
`flui-widgets` also calls its widgets a catalog (Context), so only the macro and the types of
the mechanism (`Catalog`, `CatalogDef`, `CatalogLocale`, `CatalogKey`) carry the bare word: a
catalog type is named for its messages (`WidgetsMessages`), the tests are the module `messages`
of `tests/main.rs`, and the compile-fail suite is `tests/message_catalog_ui/`. `messages!` was
the other name, and it reads as the accessor of a scope's `Messages`, which is another thing.

The directory is named relative to the file in which its path is written, as `include_bytes!`
names a file: the macro takes that file from the span of the path literal
(`proc_macro::Span::local_file`) and emits an `include_bytes!` of each file it read so that an
edit rebuilds the crate. The literal's span is used and not the call site's: `pack!` reaches its
procedural macro through a macro the catalog's crate exports (§7), and there the call site is a
file of that crate (More information has the run). `CARGO_MANIFEST_DIR` is not the root, because
a trybuild case is compiled inside a scratch project whose manifest directory holds no source.
Two refusals name their cause: a directory that lacks the source locale's file, and a path whose
span has no file. The second is not guessed around, since any other root would read another
directory without saying so. rustc always answers; rust-analyzer's expansion server asks its
client for the file (More information), and one that gets no answer shows that error in the
editor while the build is unchanged.

Every `*.toml` of the directory is a locale file. `CatalogDef` says what the macro read:

```rust
// flui_widgets::localization
impl CatalogDef {
    pub fn messages(&self) -> usize;
    pub fn locales(&self) -> impl Iterator<Item = CatalogLocale> + '_;   // linked or not
}
#[non_exhaustive]
pub struct CatalogLocale {
    pub tag: &'static str,
    pub pending: usize,              // the messages the file lists under `pending` (§3)
    pub linked: Option<PackSize>,    // `None`: the build left this pack out (§4)
}
#[non_exhaustive]
#[derive(Clone, Copy)]
pub struct PackSize {
    pub text_bytes: usize,
    pub program_words: usize,
    pub bytes: usize,                // the whole pack: its tables and what they point at
}
```

None of these is a `const fn`, and `CatalogDef`, `Pack` and `Message` have none that answers a
number, so no type's layout is computed from a catalog's content (§10).

`catalog!(…, languages = "en,de")` states the declaration of §4 in place of the build's. It is
the seam a test's fixture catalog uses; FLUI's catalogs and an application's do not write it.
The macro's documentation names it as that, since a crate outside the workspace that has a
catalog tests the same cases.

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
- a `.match` on a plural or ordinal selector that leaves a category the file's language must
  cover without a key (`one`, `few` and `many` in Russian), or has a key for a category the
  language may not name (`few` in English, and `many` in Czech, which holds for fractions
  alone), by the rule of coverage below;
- a message outside the profile of §1, and a message the specification makes a syntax or data
  model error;
- a `pending` entry that names a key the source lacks, or one the file or a file it inherits
  from translates;
- `inherits` or `pending` in the source file.

The source file is held to the rule of its name, to the plural rule, to the profile and to the
declarations of §2, and it stands alone: it is what every other file falls back to, so it
inherits from nothing and waits for nothing. A translation annotates its variables where they
stand or declares them, as it likes. A file without `inherits` stands alone, so `de-AT.toml`
without the line must translate every message, and one with it holds only what Austria writes
differently. `inherits` names a file, and §5 reads the pack of that file, so the check and the
run time agree about where a message comes from; nothing is inferred from the tag, because the
parent CLDR gives a locale (`zh-Hant` is not under `zh`) is not what truncating its tag gives.

`pending` is the exception written at its site: a listed message resolves from the source
locale, and `CatalogLocale::pending` (§2) counts the entries of each file. A message a file
inherits as pending is pending for it too and is counted where it is listed.

**Coverage is by selector, and `*` stands for `other` alone.** For each selector of a `.match`
whose `select` is `plural` or `ordinal`, take the keys the variants write at that selector's
position:

- every category the language must cover is among them, where the key `*` counts as `other` and
  as nothing else. Russian `one`, `few`, `*` is refused for `many`, since 5, 11 and 100 would
  read a catch-all nobody wrote for them;
- a category key is one the language may name, or `other`, which every language may name
  whether or not an integer selects it. Russian `one`, `few`, `many`, `other`, `*` compiles: it
  is the form a translator of ICU MessageFormat writes, and `other` serves the fractions a later
  profile brings;
- an exact key (`0`, `1`) covers no category. English `1`, `*` is refused for `one`, because
  "exactly 1" and `one` are the same integers in English and not in French;
- the combinations are not counted. Two Russian selectors need `one`, `few` and `many` at each
  position, seven variants with the catch-all, not the sixteen combinations: a combination no
  variant names is served by the variants that hold `*`, down to the all-wildcard variant the
  specification requires.

A selector with `select=exact` has integer keys and `*`, and no category.

**The plural categories** are a table in `flui-macros`, one row for each locale CLDR gives a rule
of its own: a language, or one of the two locales of ICU4X 2.4.0's data that are more than a
language, `pt-PT` (cardinals) and `kok-Latn` (cardinals and ordinals). A file's row is the row of
its plural locale (below), and a language without a row has `other` alone, as in CLDR.
`flui-macros` does not link `icu_plurals` for it, since that would put the ICU4X cohort and its
data on the host's path of every crate (the last driver).

**A pack selects with the rules of its row.** One function of `flui-macros`, `plural_locale(tag)`,
gives the locale of a file's row. It is the first of these that has a row: the tag; its language
and script, where the tag has both a script and a region; its language and region; the parent
CLDR gives its language and region, where the table lists one; its language. The table lists the
`parentLocales` of CLDR that reach a row, as ICU4X's fallback data holds them; in the data FLUI
takes (2.4.0) they are the eleven children of `pt-PT`: `pt-AO`, `pt-CH`, `pt-CV`, `pt-FR`,
`pt-GQ`, `pt-GW`, `pt-LU`, `pt-MO`, `pt-MZ`, `pt-ST` and `pt-TL`. So `plural_locale` gives
`pt-PT` for `pt-PT.toml`, `pt-Latn-PT.toml`, `pt-AO.toml` and `pt-Latn-AO.toml`, `kok-Latn` for
`kok-Latn-IN.toml`, `pt` for `pt-BR.toml`, `sr` for `sr-Latn.toml` and `sr-ME.toml`, and `hi`
for `hi-Latn.toml`. The order is ICU4X's: the chain of `pt-AO` is `pt-AO`, `pt-PT`, `pt`, and
`pt-PT` selects `other` for 0 where `pt` selects `one`, so a `pt-AO` pack that took its
language's row would write "0 ficheiro" beside a `pt-PT` pack that writes "0 ficheiros".

The macro writes that locale into the pack beside its tag (§4), and the run time builds the
pack's `PluralRules` from that locale's language, script and region and from nothing else (§6):
`kok-Latn` keeps its script, which ICU4X's data keys its row by. So the rules that select are the
rules the file was checked against. The pack's own tag would not always give them: ICU4X's chain
does not fall back from a script that is not the language's default to the language, so
`sr-Latn`, `bs-Cyrl`, `uz-Cyrl`, `az-Cyrl` and `pa-Arab` get the root's rule, which selects
`other` for every integer; a region can do the same (`sr-ME`, `pa-PK`, `uz-AF`, `kk-CN`); and
`hi-Latn`'s chain passes `en-IN`, whose ordinals are English. For these the record decides the
language's row on both sides. For every other tag, the rules ICU4X builds from the tag select
as the rules of the row `plural_locale` gives, integer by integer, and a test holds that
(`a_tag_selects_with_the_row_its_own_chain_reaches`, Confirmation; More information has the
run).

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
changed it. The second step of such a row is owed work, and it has a record: the change that
makes a row's two sets differ adds an entry to `docs/gaps.md` that names the language, the
category and the step owed, and the release that takes the step deletes the entry and the row
from the test's list. `the_lagging_rows_are_the_gaps_entries` (Confirmation) compares the two.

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
it inherits from and its plural locale, §3), the text of its messages as one `str`, one 8-byte
entry for each message of the catalog, and the programs as `u32` words. An entry is a range of
the text (a message without arguments or selection needs nothing more), the place of a program,
or the mark of a message this pack does not hold. A program is the message as a walk: an
optional selection table whose rows stand in the order the specification prefers them (an exact
key, a category, `*`) and whose last row is all wildcards, then runs of text ranges and argument
slots. It has no jump backwards, so formatting is linear in its words and needs no fuel.

The text is a `str` literal, so the compiler holds its UTF-8 and the walk slices it with
`str::get`: no `unsafe`, and no byte is read as UTF-8 again when a message resolves. What a
literal cannot state, one `const fn` of `flui-widgets` checks before a pack can be named:

```rust
const DE: PackTables = PackTables { /* literals */ }.checked(&SHAPE);   // #[doc(hidden)]
```

`checked` panics, which stops the build of the crate that invoked the macro, unless all of these
hold: the format number the macro wrote is the reader's; the tag is in the grammar of §1
(`Locale::is_preferred_tag`); the plural locale is a tag of that grammar whose first subtag is
the tag's (`pt-PT` for `pt-AO`, `kok-Latn` for `kok-Latn-IN`, `sr` for `sr-Latn`); every
entry and every text run is a range of the text on character boundaries; every program holds
known operations whose extents stay inside the programs; every argument slot is below its
message's arity, and its operation agrees with the kind the catalog (`SHAPE`) gives that
argument; every selection table ends in the wildcard row. So the writer in `flui-macros` and the
reader in `flui-widgets` agree or the crate does not compile, and the walk meets no state it has
to refuse. The check costs the compiler in proportion to the entries and the program words,
never to the text (More information has the run). `checked` returns the tables, not a `Result`,
so the `const` of §7 compiles whatever a `Pack` holds later.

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
    pub const fn is_preferred_tag(tag: &str) -> bool;    // §1's grammar, no deprecated code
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
the macro read beside the ones linked (§2), so the first read of a catalog in a scope sees the
case exactly: a place of its order (§5) that a pack the catalog has would fill and the build
left out. That read is a debug assertion that names the locale and `[app] languages`, not a
logged warning: the strings a user would miss are missing from the binary, and a developer who
sees the panic adds one tag to `flui.toml`. A release build shows the next pack of the order.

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
pub struct Messages { /* the scope's state, or none; the reader's formats and languages */ }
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
argument also depends on two fields of the `MediaQuery` above it, in one
`MediaQuery::depend_on_fields` call: `regional_formats`, the field ADR-0278 §2 names, and
`preferred_locales`, which carries the user's region where the host reported no override (§6).
`Messages::of` registers the scope and both fields whatever it later formats, because `text`
and `write` take no context and so cannot register a dependency when they meet a number. A
change of the user's digits, formats region or languages therefore rebuilds the readers of a
message with an integer argument through `resolve`, and every reader that called
`Messages::of`, and no others. A reader that only shows strings without numbers and wants none
of those rebuilds resolves each message with `Message::resolve` or `Localized::resolve`, which
register the two fields only where the argument list holds an `Integer`: `Arguments` has the
associated `const HAS_INTEGER: bool`, which the implementation for each tuple of `Integer` and
`&str` states, and a `Localized` holds a message without arguments. The two agree because §1
refuses a literal operand of `:integer`: a message writes a number only through an `Integer`
argument, so a message whose arguments hold none, `()` included, writes no digit a change of
the formats could alter. `Messages::of` keeps what
it read: the formats by value, since `RegionalFormats` becomes `Copy` (`NumberingSystem` keeps
its three to eight bytes inline, Migration), and the preferred locales as the `Arc` the field
holds. The read allocates nothing whatever the user set. With no `MediaQuery` above the reader
the formats are empty and the list is none.

**The chain.** `Localizations` computes, once for a locale, the CLDR fallback chain of that
locale (`icu_locale_fallback::LocaleFallbacker`: `de-AT`, `de`), cut at the first locale of
another language by `Locale::same_language`: CLDR gives some locales a parent of another
language (`hi-Latn` has `en-IN`), and §4 links by language. ICU4X is given the locale as its
parts (`Locale::language`, `script` and `country`), never as a tag to parse: a variant or an
extension is no step of a pack's place anyway. A locale whose language ICU4X's subtag type
refuses (a private-use or grandfathered tag) has an empty chain, so its order is the source's
place alone and every message resolves from the bound and linked packs of that place.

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
`TypeId` and a content hash the macro computes. The scope keeps its tables in an `FxHashMap` by
key, made with room for eight keys when the state is made, so the first read of each of a
scope's first eight catalogs allocates its table and nothing else. A table reads only the
bound packs whose catalog key equals its own, type and content both, because a pack is indexed
by message.

The content hash is equal for two compilations of one content and depends on nothing else. It
is 64-bit FNV-1a, written out in `flui-macros`: no hasher of `std`, whose algorithm a release
may change, and no path, time, pointer width or byte order of the host. Its input is the pack
format's number, then each message of the source in the order of its keys' bytes, which is the
order of the catalog's indexes (the key, a zero byte, one byte for each parameter's kind in
declaration order, a zero byte), then each locale file in the order of its tag's bytes (the
tag, a zero byte, the file's length as eight little-endian bytes, the file's bytes as they are
on disk). `pack!` hashes its one file the same way for `BoundPack`'s key (§7). Two contents of
one catalog type that met in one hash would share a table, so the walk indexes a table, a pack
and its arguments with `get` and writes the source's text, or nothing for an argument, where
one is missing: wrong words for that one in 2^64, never a panic.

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
- **Its region is the user's, decided once for every host.** The locale a `Localizations` is
  given is a resource locale (ADR-0173): `ar` for a user of `ar-EG` where the application
  declares `ar`, and `en-US` for a user of `en-IN` or `de-DE` where it declares nothing. Its
  region says which resources matched. The user's region is not in the formats either, where it
  is the first preferred locale's region (Context). One function of `flui-platform` gives it
  back, and the formats gain the one field a host needs to say where numbers differ from the
  rest:

  ```rust
  impl RegionalFormats {
      /// The region whose numbers the user reads, where the host sets numbers apart from the
      /// region override (Linux's `LC_NUMERIC`). No `u` key carries it, so `apply_to` leaves
      /// it out; `is_empty`, the parts and both recordings carry it.
      pub const fn numeric_region(&self) -> Option<RegionOverride>;
      pub const fn with_numeric_region(self, value: RegionOverride) -> Self;
      /// The region whose number formats the user reads, in any language: the numeric
      /// region where the host reported one, else the override, else the region of the
      /// first of `preferred`. Only where none of these names a region, the region of the
      /// first of `preferred` that is of `language` (`Locale::same_language`) and names one.
      pub fn number_region(&self, language: &str, preferred: &[Locale])
          -> Option<RegionOverride>;
  }
  impl Locale {
      /// The value of a keyword of the `u` extension: `latn` for `nu` in `ar-u-nu-latn`.
      pub fn unicode_keyword(&self, key: &str) -> Option<&str>;
  }
  ```

  **What the Linux host reports.** POSIX sets numbers apart from dates (Context), and the
  override keeps ADR-0278 §3's meaning there: `LC_TIME`'s region, for the week and the clock.
  `from_posix_environment` (`crates/flui-native/src/preferences/regional.rs:171`) also reads the
  region of `LC_NUMERIC` (`LC_ALL`, then `LC_NUMERIC`, then `LANG`, as the other categories) and
  reports it as the numeric region where it differs from the region the override and the first
  preferred locale give: `LC_TIME`'s region where that names one, else the first preferred
  locale's. `LANG=de_DE.UTF-8` alone reports neither. `LANG=en_US.UTF-8 LC_TIME=en_DK.UTF-8`
  reports the override `DK` and the numeric region `US`, so an English number writes 1,234,567
  as the user's other programs do, and the week stays Denmark's. `LC_NUMERIC=de_DE.UTF-8` under
  `LANG=en_US.UTF-8` reports the numeric region `DE` and writes 1.234.567. A `LC_NUMERIC`
  without a region (`C`, `POSIX`) reports none. Windows, Apple, Android and the web report no
  numeric region: their one formats region is the region of numbers too.

  The second and third steps rebuild the host's formats region before any language is
  compared: a host drops the formats region only where it equals the first preferred locale's
  region (`region_override`, `crates/flui-native/src/preferences/regional.rs:144`), so the region is
  in the override or in the first preferred locale, whatever language a message is in. A reader
  of English with India's formats gets `IN` where the host reports `en-US` and the override
  (Windows) and where it reports `en-IN` and none (macOS, Android, a browser). A reader of
  German in Germany gets `DE` in an application written in English alone: from `de-DE` first and
  no override (macOS, Windows, Android, `LANG=de_DE.UTF-8`), and from `de` first and the override
  `DE` (`LANGUAGE=de:en`, macOS with `de` first). Both write `en-DE`, 1.234.567, so how a host
  spells the first language does not change the number. A fallback in another language and a
  nested scope read the same region: with `de-CH, en-US` preferred, and with `de, en-US` and the
  override `CH`, an English fallback writes `en-CH`. The last step serves a user whose setting
  names no region, as a browser's list `de, en-IN` does: an English message takes `IN` from the
  list's English entry and a German one keeps its locale's own region.

  The region subtag of a locale an application gives chooses resources, not formats, here as in
  the next rule. A nested `Localizations` of `ar-EG` on a device whose user reads the United
  States' formats is formatted as `ar-US`, 1,234,567 in Latin digits; one that shows Egypt's
  formats whatever the user reads writes `ar-EG-u-rg-egzzzz` (below).

  That region replaces the formatting locale's own where CLDR keeps the pair in the locale's
  script: where the last step before the root of the fallback chain of the locale with that
  region is the last step of the locale's own chain. `en-US` with `IN` is formatted as `en-IN`
  and writes 12,34,567, `ar` with `EG` as `ar-EG`, `de` with `CH` as `de-CH`, `es` with `MX` as
  `es-MX`, `en-US` with `DE` as `en-DE`, `en-US` with `CH` as `en-CH` (1'234'567), and `ru` with
  `US` as `ru-US`, which has no data of its own and writes as `ru`. `pa` with `PK` is not
  replaced: the chain of `pa-PK` ends in `pa-Arab`, the `pa` pack is written in Gurmukhi, and its
  number keeps the symbols of `pa`, 12,34,567 (`uz` with `AF`, `az` with `IR`, `sd` with `IN` and
  `zh` with `TW` likewise). Where the rule does not replace it, and where the function gives none, the
  locale's own region stays.
- **The digits** are the reader's numbering system (`formats.numbering()`), which ICU4X reads:
  `ar-EG` with `latn` writes Latin digits and with `arab` Arabic-Indic ones. A system the
  compiled data lacks writes the locale's own digits.
- **An application's keywords win.** A `-u-nu-` or `-u-rg-` keyword on the locale an
  application gives a `Localizations` stands in place of the reader's numbering system or of
  `number_region`'s answer in that scope, as ADR-0278 §1 has it for `apply_to` ("A key the
  locale already carries keeps its value"). The scope reads the two with
  `Locale::unicode_keyword` when its state is made. An application that fixes the formats of a
  locale it shows therefore writes them, `de-CH-u-rg-chzzzz`: the region subtag alone does not,
  because resolution hands over a supported entry's region and a chosen one alike, and a user
  of `de-DE` reads a `de-CH` scope with Germany's grouping.
- **The formatter is built from parts, not from a tag.** A number is written by a
  `DecimalFormatter` whose preferences are made from a `LanguageIdentifier` of the three
  subtags decided above, with `numbering_system` set where there is one; ICU4X does not read
  `rg` for a number (Context), which is why the region is a subtag by then. No tag is written
  or parsed and `RegionalFormats::apply_to` is not called: it allocates on every call
  (Context) and cannot carry a region the host dropped. A subtag ICU4X's type refuses is left
  out, and a refused language gives the root locale. `PluralRules` are built from parts too,
  from the plural locale's language, script and region (below).
- **The formatters** are kept in the scope's state under every input of the rules above,
  compared by value: the formatting locale's language, script and own region, the region
  and the numbering system in force (the application's keyword, or else `number_region`'s
  answer and the reader's system), and the grouping strategy. A hit builds nothing. A miss
  walks the two chains of the region rule and builds the formatter; `icu_decimal` takes the
  grouping strategy at construction, so each strategy a message names has its formatter. A
  scope keeps at most eight and a ninth replaces the one used longest ago. The walks and the
  construction read compiled data and allocate nothing (More information has the run), so a
  scope that goes through more than eight in a frame pays those reads and no heap. With no
  scope, a message with a number decides its locale by the same rule from the source pack's
  locale and the reader's `MediaQuery`, builds its formatter and its rules for the call, and
  keeps nothing: the output is its one allocation.
- **Plural and ordinal categories** follow the translation: a message resolved from the `en` pack
  under a Japanese scope selects with English rules. The rules are those of the pack's plural
  locale (§3), never of its tag or of the scope's locale: the scope builds `PluralRules` from a
  `LanguageIdentifier` of that locale's language, script and region on its first use and keeps
  it, so an `sr-Latn` pack selects with Serbian's `one`, `few` and `other` where its tag would
  give the root's `other` alone, and a `pt-AO` pack selects `other` for 0 with `pt-PT`'s rule.
  `message-format` shipped the other rule and corrected it in 0.2.0, where "an English fallback
  for a Japanese request now says `1 item` instead of `1 items`" (its `CHANGELOG.md`); Flutter's
  generator had the same defect (`flutter/flutter#53759`).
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
missing-message rule, and the tables pass the `checked` of §4 against that catalog's shape. A
pack is typed by its catalog, so nothing binds a pack of `MaterialMessages` to
`WidgetsMessages` though both have a `back`; a key the catalog lacks is a compile error, and a
message the catalog gained since the file was written resolves from the next pack of the order.

**The file of a `pack!`** has the table `[messages]` and nothing else. `inherits` and `pending`
are keys of a catalog's directory (§3) and a compile error here: a bound pack has no parent,
since the order of §5 already continues past it, and nothing to wait for, since it may hold any
subset. `pack!(…, complete)` keeps the missing-message rule over that one file: every message
of the catalog is in it. It is for an application that wants a message added to the catalog to
stop its build until the language has it, so a regional pack that holds a few strings beside a
complete one (`ru-UA` beside `ru`) is written without it.

**How `pack!` reaches the catalog.** A procedural macro sees the catalog's path as tokens and
cannot read the type behind it, so `catalog!` exports what `pack!` needs as a macro, in two
items:

```rust
// Written by `catalog!(pub WidgetsMessages, …)`, beside the type.
#[doc(hidden)]
#[macro_export]
macro_rules! __flui_catalog_WidgetsMessages_9f3a61c2 {
    (:: $($callback:ident)::+ ; $($pack:tt)*) => {
        :: $($callback)::+ ! {
            [ back(), tab_position(index: integer, count: integer), /* … */ ];
            $($pack)*
        }
    };
}
#[doc(hidden)]
pub use __flui_catalog_WidgetsMessages_9f3a61c2 as WidgetsMessages;
```

The shape it carries is each message of the catalog in index order: its key, and its
parameters as name and kind (`integer` or `string`) in declaration order. `pack!` needs the
names, not only the kinds: it compiles `{$count}` of a translation into the slot of the
parameter named `count` and refuses a variable the source message does not declare (§3).

- Only a `pub` catalog's macro carries `#[macro_export]`, since only it is named from another
  crate. A catalog of any other visibility, one inside a body among them, writes the same
  `macro_rules!` without it and the same `use`, which names it in the same places: a
  `#[macro_export]` macro inside a body is refused by the lint on non-local definitions, and a
  private catalog's would be a public macro at its crate's root
  (`a_catalog_that_is_not_pub_exports_no_macro`).
- A `#[macro_export]` macro lives at its crate's root whatever module writes it, so its name
  is unique in the crate: the catalog's name and eight hexadecimal digits of FNV-1a (§5) over
  the file, line and column of that name's span. Two catalogs named `Messages` in two modules
  have two root names, where one name made from the catalog's name alone is E0428.
- The `use` names the macro without a path, as the module that wrote it may, and gives it the
  type's own path in the macro namespace with the type's visibility. A re-export of the type's
  name carries both, so the path an application writes in `pack!` finds the macro wherever a
  facade re-exports the type, and inside the catalog's own crate.
- `pack!(path, tag, file)` expands to `path! { ::<callback>; path, tag, file }`, its own
  arguments passed on, and the exported macro expands to a call of the callback with the shape
  in front of them. The callback is the procedural macro that reads the file, which
  `flui-widgets` re-exports at its root as `#[doc(hidden)] pub use flui_macros::pack_tables as
  __pack_tables`. `pack!` names it where it runs: `Runtime::Widgets.resolve` of `flui-macros`'
  `runtime_path` module, which every macro of the crate already uses, finds `flui-sdk`,
  `flui-widgets` or the facade in the invoking crate's manifest through `proc-macro-crate` and
  gives `::flui_sdk::widgets`, `::flui_widgets` or `::flui::widgets`, and `pack!` appends
  `__pack_tables`. The exported macro does not name the callback itself: `$crate` there is the
  catalog's crate, so `$crate::…::pack_tables` fails with E0433 for an application's own
  catalog, whose crate re-exports no procedural macro. The callback is matched as identifiers
  with a leading `::`, since a `$callback:path` followed by `!` does not parse. The file's path
  keeps the span of the literal the application wrote, which is why §2 reads the file from that
  span. The catalog's key is not passed: a `Pack<C>` takes it from `C::DEF`, with `C` the path
  `pack!` passed on.

A `macro_rules!` that writes a whole `catalog!`, name included, and is invoked twice in one
crate gives both the same span and so one root name, and fails with E0428: it takes the
catalog's name as a parameter, as `message_catalog_ui/pass/catalog_written_by_a_macro_rules`
does.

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

A locale file is a `.toml` file directly in a directory a `catalog!` names (§2), or the file a
`pack!` names, where a source of a reloadable crate spells the invocation. The tool reads the
invocations by the macro's name from the tokens it already parses for the shape (ADR-0393 §2), as
it reads `thread_local!` for ADR-0394 §5, resolves each path against the file that writes it, and
counts a file as a locale file only if the staged build read it.

- `flui run` watches each of those directories and files as it watches the library's sources:
  `ImageSession::watch_paths` adds what the sources name when the run starts. Without the watch
  an edit is not seen until an edit of a source follows it, and that stays so for a `catalog!`
  or `pack!` an edit adds during the run, until the next run: a watch is of what exists at the
  start, as for a build script the package gains.
- A changed locale file is placed at Reassemble. `Shapes` keeps the paths each source names
  beside its statics; `placement::Changed` gains `Locale { path }`, the placer gives it
  `Tier::Reassemble` with `Reason::Locale { file }`, and `ImageSession::changes` asks its
  questions in this order. `read_by_cargo` comes first and stays a dependency, so a `Cargo.toml`,
  a lock file, a build script or a `.cargo` file in a directory a `catalog!` names (one that
  names the package's root) takes the process restart it takes today. Then it asks whether the
  path is a locale file: a `.toml` file directly in such a directory, or the file a `pack!`
  names. If it is, it is `Changed::Locale` where the staged build read it and no change where it
  did not (a locale file just added), and no later question is asked of it. Any other file of
  that directory, a `README.md`, an editor's scratch file or a file an `include_str!` reads,
  goes on to the questions of today. The second place is the decision: today the next question
  is `outside`, which every file of `l10n/` beside `src/` answers yes to, and the answer is a
  process restart (Context). A locale file under the sources would take ADR-0393 §2's Restart,
  which retires the application. Either way the price of one corrected word would be the state
  of the screen it is on.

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
- **A user's region with no data** for the language formats as the language does, and one
  whose pair CLDR writes in another script is not applied (§6). Neither can fail: the rule
  compares two chains and falls back to the locale's own region.
- **No preferred locale and no override** (no `MediaQuery` above the reader, a host that
  reported nothing, a first locale without a region and no locale of the message's language
  with one, and no numeric region): `number_region` gives none and the formatting locale keeps
  its own region.
- **A numbering system the data lacks** (`formats.numbering()` is any three to eight letters or
  digits) writes the locale's own digits.
- **A locale ICU4X cannot take** (a private-use or grandfathered tag, whose language its subtag
  type refuses) has an empty chain, so the source serves (§5). Its language is no pack's, so it
  is never the formatting locale, and no tag is parsed, so nothing fails to parse. A subtag
  ICU4X refuses elsewhere is left out (§6). Building a formatter fails for no locale, since the
  compiled data holds the root every chain ends in: it is
  `expect("BUG: the compiled CLDR data holds the root locale")`.
- **A path whose span has no file** (§2) is a compile error that says so. No other directory is
  tried.
- **Two contents of one catalog under one hash** (§5) read a shared table with `get`: wrong
  words, no panic.
- **Arithmetic.** `Integer` holds every `i64` and `u64`; `i64::MIN` keeps its magnitude. A value
  below 10^8 formats with no heap use (`fixed_decimal::Decimal` keeps eight digits inline). A
  pack's ranges are `u32` over a text the macro bounds, and `checked` sums each extent in `usize`
  before it compares.
- **Bounds.** A catalog: 4 096 messages. A pack: 1 MiB of text and 65 536 program words. A
  message: eight arguments, four selectors, 64 variants. The macro counts what it writes and
  refuses a catalog over a bound with an error that names the catalog and the bound, so the
  compile-time check never reaches the compiler's own limit on a long evaluation. A scope: one
  table for each catalog key read in it, one rule set for each plural locale it selected with,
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
| Resolve a message without arguments whose direction is its scope's, after the first read of its catalog in the scope | 0 allocations, 1 `depend_on`; the table is found by one lookup of its key (at `c2a068059`: a lookup by `TypeId`, an `Rc` clone and a downcast, `localizations.rs:318`) | `messages::a_message_resolves_without_the_heap` |
| First read of a catalog in a scope | 1 allocation, the table at 8 bytes a message, for each of the scope's first eight catalogs: the map of tables has room for eight keys from the start (§5) | the same test |
| Two catalogs named `Messages` in two modules of one crate, read in turn | each has its table, and the second read of each allocates nothing | `messages::two_catalogs_of_one_name_have_a_table_each` |
| Format `tab_position(2, 4)`, after the scope's first number, under a `MediaQuery` whose formats set `nu` and whose preferred locales name a region | 1 allocation, the output; 2 `depend_on` | `messages::a_formatted_message_allocates_its_output_alone` |
| What a reader depends on, by how it resolves | `actions_for("Alice")` through `Message::resolve`: 1 `depend_on`, the scope; `Messages::of` in a reader that then shows `BACK` alone: 2, the scope and the one `depend_on_fields` call; `tab_position(2, 4)` through `resolve`: 2 | `messages::a_reader_depends_on_the_formats_only_where_it_can_write_a_number` |
| A change of the user's numbering system (`nu`) under one scope | a reader of `tab_position` through `resolve` and a reader that called `Messages::of` build again; a reader of `actions_for` through `resolve` and one of `BACK` through `resolve` do not | `messages::a_numbering_change_rebuilds_the_readers_of_numbers_alone` |
| Format the same message with no `Localizations` above the reader, under the same `MediaQuery` | 1 allocation, the output: the formatter and the rules are built from parts for the call | `messages::a_message_resolves_from_its_source_with_no_localizations_above` |
| A number for the user's region, through `WidgetsApp` and a `MediaQuery` with empty formats | 1234567 is ١٬٢٣٤٬٥٦٧ with supported `ar` and preferred `ar-EG`; 12,34,567 with supported `en` and preferred `en-IN`, and with nothing supported or declared (the scope is `en-US`) and preferred `en-IN`; 1'234'567 with supported `de` and preferred `de-CH`; 1,234,567 with supported `es` and preferred `es-MX`. With preferred `en-US` and the override `IN` it is 12,34,567 again: the two forms a host reports give one answer. With nothing supported or declared (the scope is `en-US`) it is 1.234.567 with preferred `de-DE` and no override, and with preferred `de, en` and the override `DE`. Under a `de` scope an English fallback writes 1'234'567 with preferred `de-CH, en-US`, and with preferred `de, en-US` and the override `CH`. With the browser list `de, en-IN` and no override, a message of the `en` source under the `en-US` scope writes 12,34,567, where a rule without the last step writes 1,234,567. With the formats of `LANG=en_US.UTF-8 LC_TIME=en_DK.UTF-8` (the override `DK` and the numeric region `US`) and preferred `en-US`, a message of the `en` source writes 1,234,567, where the override alone gives `en-DK`, 1.234.567. A nested `Localizations` of `ar-EG` under preferred `en-US` writes 1,234,567 and one of `ar-EG-u-rg-egzzzz` ١٬٢٣٤٬٥٦٧; one of `de-CH` under preferred `de-DE` writes 1.234.567, and of `de-CH-u-rg-chzzzz` 1'234'567 | `messages::a_number_is_written_for_the_users_region_through_the_application`; `crates/flui-platform/tests/preferences.rs`: `the_number_region_is_the_numeric_region_the_override_or_the_first_preferred_locales`; `flui-native` `the_number_region_is_the_hosts_in_every_language` (for each formats region, each first language and a second language, `region_override` and then `number_region` give the formats region back) and `the_numeric_region_is_lc_numeric_where_it_differs` (the POSIX environments of §6, `LC_TIME` and `LC_NUMERIC` apart, give `LC_NUMERIC`'s region back through `number_region` and keep `LC_TIME`'s as the override) |
| A pack whose tag writes a script | `zh-Hans`, `zh-Hant`, `zh-Hant-HK` and `sr-Cyrl` packs: `zh-CN` and `zh-Hans` read the first, `zh-TW` the second, `zh-Hant-HK` the third and then the second, `sr-RS` the fourth, and `sr-Latn-RS` none of them | `messages::a_pack_is_read_at_its_place_in_the_cldr_chain` |
| A chain that leaves its language | under `hi-Latn`, whose CLDR chain goes on to `en-IN`, a fixture catalog with the source `de` and an `en` pack reads the German text: the chain is cut before `en-IN` | `messages::a_chain_stops_at_another_language` |
| A pending message | a fixture `de` file that lists `rows_selected` under `pending` resolves it from the source under `de` and under a `de-AT` that inherits from it, and `CatalogLocale::pending` is 1 for `de` and 0 for `de-AT` | `messages::a_pending_message_resolves_from_the_source_and_is_counted` |
| The formatters of a scope | eight are kept; a ninth key replaces the one used longest ago, and the one used just before it is still there | `flui-widgets`, a unit test beside the slots, which no reader can see: `a_ninth_formatter_replaces_the_one_used_longest_ago` |
| Rebuild the application's root with the same locale and packs | no reader of a message builds again, and the next read of each catalog allocates nothing: the scope's state and its tables are the ones made before | `messages::a_root_rebuild_keeps_the_scopes_tables` |
| Construct an indicator with its default label | 0 allocations for the label (at `c2a068059`: 1) | `messages::a_default_label_asks_nothing_of_the_heap` |
| A broken translation | each rule of §1 to §3 and §7, a source message of two variables without its declarations (§2) among them, refuses to compile, naming file, key and locale | trybuild `crates/flui-widgets/tests/message_catalog_ui/fail/*.rs`, one case for each rule (Confirmation lists them) |
| A reworded source | a fixture message that declares `$item :string` and then `$position :integer`, and whose pattern names `$position` first, has the accessor `moved_item(item: &str, position: impl Into<Integer>)`: `moved_item("Inbox", 3)` compiles, which an order by first appearance refuses for its types, and reads "3: Inbox" | trybuild `message_catalog_ui/pass/a_reworded_pattern_keeps_its_parameters.rs`; `messages::a_reworded_pattern_puts_each_argument_where_it_is_named` |
| Plural forms and digits | Russian 1, 2, 5, 21 select `one`, `few`, `many`, `one`; the numbering systems `arab` and `latn` write different digits, and one the data lacks writes the locale's own; 1234567 from the `en` source is 12,34,567 under `en-IN`, 1.234.567 under `en-US` with the override `DE`, and 1,234,567 with the override `EG`; from a `pa` pack it is 12,34,567 with and without the override `PK`; an English fallback under `ja` selects `one` for 1; fixture `sr-Latn` and `sr-ME` packs select `one`, `few`, `few` and `other` (their `*` variant) for 1, 2, 3 and 5, under `sr-Latn-RS` and `sr-ME`; a fixture `pt-AO` pack, under `pt-AO`, selects its `*` variant for 0 and `one` for 1, where its language's rule would select `one` for 0 | `messages::a_message_selects_by_its_translation_and_writes_its_readers_digits`; `messages::a_pack_selects_with_the_rules_of_its_plural_row` |
| The order of the variants | a Russian fixture message whose variants are written `*`, `many`, `few`, `one`, `1` reads the `1` variant for 1, `one` for 21, `few` for 2 and `many` for 5; over two selectors, 1 and 1 read `one *` before `* one` and `* *` | `messages::a_variant_is_chosen_in_the_specifications_order` |
| A fallback across directions | under `ar-EG`, `page_position(2, 4)` from the English source is U+2066, "Page 2 of 4", U+2069; with `-u-nu-arab` each number is Arabic-Indic between U+2068 and U+2069 and the words keep their order inside the same isolate | `messages::a_message_that_falls_back_keeps_its_own_digits_and_direction` |
| A fallback laid out | in a right-to-left paragraph, "3 rows selected" from the English source has the box of "3" left of the box of "rows", and the same text without its isolate has it right; "Actions for Alice" with the name bare and with the name between U+2068 and U+2069 place their letters in one order | `messages::a_fallback_is_one_left_to_right_run_in_a_right_to_left_paragraph`, over `TextPainter::boxes_for_selection` |
| A linked pack | for every linked locale of FLUI's three catalogs, `CatalogLocale::linked` gives `bytes` of at most `text_bytes` + 8 × `CatalogDef::messages` + 4 × `program_words` + 128, and `text_bytes` of at most the length of its file | `messages::a_linked_pack_is_its_text_and_eight_bytes_a_message` in `flui-widgets`, `flui-material` and `flui-cupertino` |
| The packs a build links | the source always; every pack with no declaration; with one, the packs whose language a declared tag names, `iw` naming `he`; a list in another spelling (`DE`, `de_AT`, `en, de`) is no declaration for the catalogs and for the runtime alike | `messages::a_catalog_links_the_packs_of_the_declared_languages`, over fixture catalogs that state `languages`; `crates/flui-platform/tests/preferences.rs`: `a_declaration_is_read_by_one_parser`; `flui-runtime` `a_declaration_in_another_spelling_declares_nothing`; `flui-cli` `the_languages_flui_writes_are_a_list_the_build_reads` |
| A catalog over a bound | refused by the macro with the catalog's name and the bound | `flui-macros` `catalog::bounds::a_catalog_over_a_bound_is_refused_by_name` |
| Binary size with `en` alone | `counter_release_bytes` and `counter_wasm_bytes` each grow by at most 98 304 bytes (96 KiB): 0.40% of 24 546 728 and 0.62% of 15 830 656. The CLDR plural and decimal data of every locale is 66 638 bytes of source literals in `icu_plurals_data` and `icu_decimal_data` 2.4.0 | the two lines of `perf/size.toml`, which the change rewrites from the `size` job's log: the difference of each is the measured growth. The job itself fails only past 2%, so it holds the lines and not the bar |
| An edited locale file under `flui run` | placed at Reassemble; the edited string shows and a `State` beside it keeps its value | `flui-cli`, in the unit tests a pull request runs: `a_locale_file_the_image_read_is_a_locale_change` over a project directory and `ImageSession::changes` (a file of `l10n/` beside `src/` and one of a directory under `src/`, each read by the build, and the file of a `pack!`, are `Changed::Locale`; a file of `l10n/` the build did not read is no change; a file of another directory beside `src/` is still a dependency change; a file under `src/` that another macro read is still a read change; a `Cargo.toml` and a `build.rs` in a directory a `catalog!` names at the package's root are dependency changes; a file an `include_str!` reads in a catalog's directory under `src/`, and a `.toml` file in a directory under it, are read changes), `the_run_watches_the_locale_files_its_sources_name` over `watch_paths`, and the row `Changed::Locale` of `an_edit_is_placed_by_its_shape` (Reassemble alone, and the higher tier beside a changed shape). On the nightly legs that run `an_edited_counter_keeps_its_count_across_two_images`: `an_edited_locale_file_is_reassembled_with_state_kept` |
| A CLDR release that changes a language's integer categories | every file that compiled still compiles, and a file that names the new category compiles | `flui-macros` `catalog::plural::a_row_admits_a_category_before_it_requires_it` |
| Packages added to the default graph | 5: `icu_plurals`, `icu_plurals_data`, `icu_decimal`, `icu_decimal_data`, `fixed_decimal` | `crates_*` of `perf/size.toml`, the `deps` job |
| The host's path of every crate | `flui-macros` reaches none of `icu_provider`, `icu_normalizer`, `unicode-normalization`, `mf2-syntax` and `message-format` | `reach-forbid` in its manifest, read by the reach check (ADR-0081 §2) |
| A message added to a catalog | a pack written before it existed still compiles, and that message resolves from the source | trybuild `message_catalog_ui/pass/pack_without_a_message.rs`, `messages::a_bound_pack_supplies_its_messages_and_the_order_the_rest` |

### Consequences

- Good, because a new string is one line of TOML and one generated item, and breaks no
  application and no translation; neither does a CLDR release FLUI takes (§3).
- Good, because an application names its languages once, in `flui.toml`. No feature mirrors the
  list, and a language FLUI gains is a file: the applications that declare it link it at their
  next build.
- Good, because the six constructors stop allocating their default label, the readers' own
  English fallbacks and the four panics go, and one function decides what a missing language
  shows.
- Good, because the first number FLUI formats is written for the user's digits and region on
  every host, by one function and not by what each host happens to report (§6). A user of
  English in India, of German in Switzerland or of Arabic in Egypt gets that region's number
  from the one `en`, `de` or `ar` pack, whether the application declares `en-IN` or `en` or
  nothing, and whether the host sends an override or a regional language. A user of German in
  Germany gets Germany's number in an application written in English alone, and in a fallback
  to another language. On Linux the number follows `LC_NUMERIC`, as glibc's does, while the
  week follows `LC_TIME`.
- Bad, because `RegionalFormats` gains a field no `u` key carries, the numeric region, which
  only Linux reports. `apply_to` leaves it out, the recordings and the protocol schema carry it,
  and a formatter that takes `apply_to` and not `number_region` misses it (§6, Migration).
- Bad, because the region subtag of a locale an application gives does not fix the formats: a
  user of `de-DE` reads a `de-CH` scope with Germany's grouping, and a user of `en-US` reads an
  `ar-EG` scope as `ar-US`, in Latin digits, until the application writes `-u-rg-chzzzz` or
  `-u-rg-egzzzz` (§6).
- Bad, because a reader of a number depends on two fields of `MediaQuery` where ADR-0278 §2
  names one, and a number's formatter is built from parts where it gives `apply_to`: accepting
  this record replaces two sentences of that one (Migration).
- Good, because an application's own strings use the same macro, check and scope.
- Good, because a string edited under `flui run` shows at a reassemble with the `State` kept
  (§10).
- Good, because a reworded sentence cannot swap two numbers: the parameters are the
  declarations (§2).
- Good, because `flui-macros` gains no dependency: nothing new is compiled or run on the host
  ahead of every crate.
- Bad, because `flui-macros` gains a MessageFormat 2 parser of its own (`mf2-syntax` 3.0.0 has
  992 lines in its `parser.rs`) and a table of plural categories. The working group's suite
  holds the syntax, the data model errors and the formatted text of the cases inside the
  profile, and `icu_plurals` holds the table. The suite does not hold the order in which a
  variant is chosen: every case of its `pattern-selection.json` selects with the suite's own
  `:test:` functions, which are outside the profile, so that order is held by FLUI's own rows
  (`a_variant_is_chosen_in_the_specifications_order`).
- Bad, because the plural rule is stricter than the specification where it helps a translator:
  `*` covers `other` alone and an exact key covers no category (§3), so a message another
  MessageFormat 2 tool accepts can be refused here, with the missing category named.
- Bad, because a message outside the profile of §1 is refused until the profile grows: dates,
  currencies and fractions are not formatted by a message yet, and a message cannot select on a
  string.
- Bad, because a source message with two variables takes a line for each declaration where one
  line would read.
- Bad, because a language's row can ask for less than its CLDR rule until the next release that
  may break (§3): a file that leaves the new category out compiles meanwhile, and shows its `*`
  variant for the numbers of that category. Each such row has its entry in `docs/gaps.md`.
- Bad, because two files of one place (`zh.toml` beside `zh-Hans.toml`) are found by a debug
  build's first read of the catalog and not by the compiler: the data that says so is ICU4X's,
  which `flui-macros` does not link.
- Bad, because §10 places a file by the name of the macro that reads it, and accepting this
  record replaces two clauses of ADR-0393 §2 for it (Migration). A crate's own macro named
  `catalog!` or `pack!` whose file changed a layout would be placed too low; the tool reads
  `thread_local!` by name on the same terms.
- Bad, because a `FLUI_APP_LANGUAGES` set by hand in another case or with `_` declares nothing,
  where the runtime accepted it before. `flui` writes the one spelling.
- Bad, because a subtree under a `Directionality` against its locale gets its messages bare
  (§6).
- Bad, because a build that declares no language links every pack FLUI has. Declaring the
  languages is what trims it.
- Bad, because a locale file added to a directory is read at the next rebuild of its crate: cargo
  watches the files a macro included, not the directory. A test holds it for FLUI's catalogs
  (`every_locale_file_is_a_locale_of_its_catalog`).
- Bad, because a `catalog!` or `pack!` added while `flui run` is running is watched from the
  next run (§10), and an expansion server that gives a span no file shows `catalog!` as an
  error in the editor (§2).
- Bad, because the word "catalog" has two senses in `flui-widgets`, the widgets and a set of
  messages. §2 keeps the bare word to the macro and three types.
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
- trybuild, `crates/flui-widgets/tests/message_catalog_ui/`, a test binary of its own in the
  `trybuild` group as `routable_ui` is, each case with its locale files in a directory beside
  it (§2).
  `fail/`, one case for each rule, by section:
  - §1: `file_name_not_a_tag`, `deprecated_language_code`, `deprecated_region_code`,
    `key_not_an_identifier`, `key_is_a_keyword`, `variable_is_a_keyword` (`.input {$type
    :integer}`), `integer_literal` (`{|5| :integer}`), `integer_literal_of_a_local`
    (`.local $n = {|1| :integer}`), `markup`, `u_option`,
    `option_outside_the_profile` (`signDisplay`), `function_outside_the_profile`,
    `string_selector`, `key_neither_category_nor_integer` (the key `foo` at a plural selector,
    valid MessageFormat 2 syntax), `too_many_selectors`, `too_many_variants`,
    `too_many_arguments`, `syntax_error`, `data_model_error`;
  - §2: `directory_without_its_source`, `arguments_without_declarations`;
  - §3: `missing_message`, `missing_message_of_a_file_without_inherits`, `extra_message`,
    `inherits_no_file`, `inherits_another_language`, `inherits_cycle`, `inherits_in_the_source`,
    `undeclared_argument`, `retyped_argument`, `pending_and_translated`,
    `pending_unknown_message`, `pending_in_the_source`, `uncovered_plural_category` (Russian
    `one`, `few`, `*`), `unselected_plural_category` (`few` in English),
    `exact_key_covers_no_category` (English `1`, `*`), `exact_selector_with_a_category` (`one`
    under `select=exact`), `uncovered_plural_category_of_a_script_tag` (an `sr-Latn.toml`
    with `one`, `*`, refused for `few` by the row of `sr`);
  - §7: `pack_unknown_message`, `pack_incomplete`, `pack_tag_not_a_tag`,
    `pack_file_with_inherits`, `pack_file_with_pending`.

  `pass/`: `inherited_messages_are_complete`, `other_is_named_beside_the_wildcard` (Russian
  `one`, `few`, `many`, `other`, `*`), `categories_are_covered_by_selector` (two Russian
  selectors in seven variants), `pack_without_a_message` (its file lies beside the case, so a
  `pack!` that took the call site's file, which is `flui-widgets`' own, would not find it),
  `pack_through_a_reexport` (the case re-exports the catalog type under another name and names
  that), `two_catalogs_of_one_name` (in two modules of the case, each with a `pack!`),
  `catalog_written_by_a_macro_rules` (the directory is beside the file that writes the path,
  and the `macro_rules!` takes the catalog's name), `a_reworded_pattern_keeps_its_parameters`
  (it calls `moved_item("Inbox", 3)`, whose types an order by first appearance refuses). A
  catalog over the bound of 4 096 messages or of a pack's size is a test of `flui-macros`
  (Targets), since a case of that size would cost every run its parse. A path whose span has
  no file is one too, `catalog::directory::a_span_without_a_file_is_refused_by_name`, since
  rustc gives every span of a case its file. The suites run on `main`, so the change runs them
  before its pull request.
- `flui-macros`, `catalog::conformance::the_working_groups_sources_parse_or_are_refused_as_stated`
  runs the parser over every `src` of `test/tests/syntax.json`, `syntax-errors.json`,
  `data-model-errors.json`, `pattern-selection.json`, `functions/integer.json`,
  `functions/string.json` and `bidi.json` of `unicode-org/message-format-wg@7f142fb4`, vendored
  beside the test. It compares the `type` of `expErrors` where a case states one. Which of the
  other cases lie outside the profile is not the parser's own verdict: a list vendored beside
  the suite names each such case and the construct it is refused for. A case on the list is
  refused with that construct named, a case off it parses, and the test fails on either the
  other way round, so a parser that refuses a message of the profile is red. A case whose
  `:integer` has a literal operand (`hello {4.2 :integer}`, `literal select {1 :integer
  select=exact}`; eleven of the 13 of `functions/integer.json` in the copy `mf2-rs` 1.0.1
  vendors) is on the list, for that operand or for a construct the parser refuses before it. Every case of
  `pattern-selection.json` is on the list for its `:test:select` or `:test:format` (so in the
  copy `mf2-rs` 1.0.1 vendors, all 22; the vendored list states it for the pin): the suite
  holds how a selection is parsed, and `messages::a_variant_is_chosen_in_the_specifications_order`
  holds which variant is chosen.
- `flui-widgets`, `messages::the_working_groups_cases_format_as_stated` formats the cases of
  those files that are inside the profile and state an `exp`, from a fixture catalog whose
  messages the `flui-macros` test compares with the suite's `src`. It compares `exp` with U+2066
  to U+2069 removed from both sides, since §6 isolates fewer values than the Default Bidi
  Strategy; `a_value_is_isolated_only_where_directions_can_mix` holds the isolation, a marked
  message included.
- `flui-macros`, `catalog::plural::the_integer_categories_are_those_icu_plurals_selects`, with
  `icu_plurals` as a development dependency: for every two- and three-letter language subtag
  alone, with each of the scripts `Latn`, `Cyrl`, `Arab`, `Deva`, `Hans`, `Hant` and `Adlm`, and
  with each region of CLDR's territory list, and for every tag the table has a row for, take
  the row `plural_locale` (§3) gives the tag, and the cardinal and ordinal categories
  `icu_plurals` gives the integers 0 to 10 000 and m × 10^k for m from 1 to 99 and k from 4 to
  7, with rules built as the run time builds them (§6): from a `LanguageIdentifier` of the
  language, script and region of the locale `plural_locale` gives, never from the tag. What the
  row must cover is within them and they are within what it may name; the two sets of a row are
  equal unless the test lists the row with the CLDR release that changed it; a language without
  a row gets `other` alone. Equal category sets do not show that `plural_locale` chose the right
  row (`pt` and `pt-PT` both give `one`, `many`, `other`), so
  `catalog::plural::a_tag_selects_with_the_row_its_own_chain_reaches`, with
  `icu_locale_fallback` beside `icu_plurals`, compares rules integer by integer. For every
  language the table has a row for, alone, with each of the seven scripts, with each region of
  the territory list, and with `Latn` and each region, it walks the tag's chain (language
  priority) to the root and asks one of three things. A chain that passes a locale of another
  language is the decided exception, and the test's list of such tags is exactly `hi-Latn`. A
  chain that passes `plural_locale(tag)` gives one category for each integer from 0 to 1 000
  and each m × 10^k above, cardinal and ordinal, with rules built from the tag and with rules
  built from `plural_locale(tag)`: `pt-AO` with `pt` would fail at 0. Any other chain passes
  no locale the table has a row for before the root, so the tag's own rules are the root's and
  the language's row is the decision of §3 (`sr-Latn`, `sr-ME`). A `parentLocales` entry CLDR
  adds to a row turns the second case red until the table lists it. The run time's side, that a
  pack selects with the locale the macro wrote and not with its tag, is
  `messages::a_pack_selects_with_the_rules_of_its_plural_row` (Targets): `sr-Latn` and `sr-ME`
  packs, whose tags give the root's rule, and a `pt-AO` pack, whose language gives another.
  `a_row_admits_a_category_before_it_requires_it` holds the two steps of §3 over a row written
  for the test. `the_lagging_rows_are_the_gaps_entries` reads
  `docs/gaps.md`: each row on that list has its entry there, by the heading the list gives, and
  the test is green with an empty list.
- `flui-widgets`, module `messages` of `tests/main.rs`: the tests the Targets table names, and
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
- `every_locale_file_is_a_locale_of_its_catalog`, one in each crate that has a catalog
  (`flui-widgets`, `flui-material`, `flui-cupertino`, each naming its own catalog type),
  compares the files of the catalog's directory with the tags `CatalogDef::locales` gives,
  linked or not, since the macro cannot see a file added beside the ones it read, and checks
  that their places (§5) are distinct.
- `crates/flui-platform/tests/preferences.rs`: `two_tags_have_one_language_through_the_aliases`
  compares `Locale::same_language` with the language `Locale` parses, for every pair of two- and
  three-letter subtags of which one is a deprecated code or its replacement, and for a sample of
  the rest; `a_preferred_tag_is_one_the_parser_gives_back` asks, for every two- and
  three-letter language alone, with `Latn` and with `Hant-HK`, and for every two-letter and
  three-digit region under `en` and under `zh-Hant` (each part varied on its own, about 58 000
  tags), that `Locale::is_preferred_tag` is true exactly where `Locale` parses the tag to
  itself, and that it is false for another case, another separator, a variant (`de-1996`) and
  an extension (`en-US-u-nu-latn`), which `Locale` parses to themselves;
  `a_declaration_is_read_by_one_parser` is a table of lists `LanguageList::parse` reads and
  refuses; `the_number_region_is_the_numeric_region_the_override_or_the_first_preferred_locales`
  is a table over `RegionalFormats::number_region` (a numeric region over an override and any
  list; an override whatever the list and the language; the first preferred locale's region
  for its own language and for every other, `de-DE, en-US` giving `DE` for `en`; with a first
  locale without a region, the first locale of the language that names one, a deprecated code
  of the language included; none for a list without a region and for an empty list), and a
  row that `apply_to` writes no keyword for a numeric region;
  `a_locale_gives_its_unicode_keywords` reads `nu` and `rg` back from
  `Locale::unicode_keyword`. `preferences_round_trip_through_their_parts` and the recording
  tests of ADR-0278's Confirmation gain a numeric region in the values they carry.
  The compiler holds the macro to the same answer through `checked` (§4).
- `flui-native`, beside `region_override`: `the_number_region_is_the_hosts_in_every_language`,
  for each formats region and first preferred locale, with and without a region, gives back
  through `number_region` what the host dropped, asked for the first locale's language and for
  another; `the_numeric_region_is_lc_numeric_where_it_differs` runs `from_posix_environment`
  over `LANG=de_DE.UTF-8` (no numeric region), `LANG=en_US.UTF-8 LC_TIME=en_DK.UTF-8` (the
  override `DK`, the numeric region `US`, and `number_region` `US`), `LANG=en_US.UTF-8
  LC_NUMERIC=de_DE.UTF-8` (`DE`), `LC_ALL=en_DK.UTF-8` over both (neither: the first
  preferred locale is `en-DK`), `LANGUAGE=de:en` with `LANG=de_DE.UTF-8`
  (the override `DE`, no numeric region) and `LC_NUMERIC=C` (none).
- `flui-cli`: the three tests the Targets table names for §10.
- `flui-widgets`, a unit test beside the formatter slots:
  `a_ninth_formatter_replaces_the_one_used_longest_ago`.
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

Below `flui-widgets` the change touches five crates:

- `flui-platform`: `Locale::same_language`, `Locale::is_preferred_tag` and `LanguageList` (§4);
  the deprecated language and region codes become two `const` tables that those functions and
  `Locale`'s parser read, in place of the parser's two `match`es; `NumberingSystem` keeps its
  bytes inline, and `RegionalFormats` derives `Copy`; `RegionalFormats::numeric_region`,
  `with_numeric_region` and `number_region`, `RegionalParts::numeric_region`, and
  `Locale::unicode_keyword` (§6). `is_empty` counts the new field and `keywords` leaves it out.
- `flui-native`: the Linux host reports the numeric region from `LC_NUMERIC` in
  `from_posix_environment` (§6), the journal codec (`journal/codec/preferences.rs`) mirrors the
  field, and the two tests beside `region_override` (Confirmation). No other host changes what
  it reports.
- `flui-protocol`: the recording object `Regional` gains the optional field `numeric_region`,
  a region code as `region` is written. It is an additive change in ADR-0080's sense, so
  `PROTOCOL_VERSION`'s minor steps and its golden schema is published beside the others
  (`version` module); a recording made before reads with no numeric region.
- `flui-runtime`: `declared` reads `LanguageList` in place of `locales_of`'s split (§4), and
  `recording_wire.rs` mirrors the field.
- `flui-cli`: the run watches the locale files and places an edit of one at Reassemble (§10):
  `Shapes` keeps the paths, `Changed::Locale` and `Reason::Locale` in
  `commands/run/placement.rs`, the first question of `changes` and the paths of `watch_paths`
  in `image_session.rs`, with their tests; `docs/hot-reload.md` says so. The nightly test joins
  the legs of `an_edited_counter_keeps_its_count_across_two_images`: both filters of
  `nightly-platforms.yml` that name that test (`DESKTOP_SCENARIOS`, which the Windows, macOS
  and Linux X11 legs run, and the `RELOAD` filter of the Wayland compositor step), the two
  overrides of `.config/nextest.toml` that name that test, and a row
  `development-locale-file-reassembles` of `crates/flui-native/platform-parity.toml` beside
  `development-reload-keeps-state`, the row of a reassemble that keeps `State`, whose `nightly`
  names it on the same four desktops.
- `flui-macros`' test of the lagging plural rows reads `docs/gaps.md`, so `AGENTS.md`'s list of
  the crates whose tests a change of that file runs gains `flui-macros`.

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

The clauses this record supersedes, each with its pair of header links, `Supersedes` here and
`Superseded-by` there, for the one clause named:

- ADR-0323 §4, in the table "Go, with what replaces them", the item `WidgetsLocalizations` of the
  row that begins with `LocalizationsDelegate::Resources`. The rest of the row stands.
- ADR-0020 §6, the clause that names a barrier by "a string of the `WidgetsLocalizations` above
  the navigator": the barrier resolves `WidgetsMessages::DISMISS` or `DISMISS_MENU` where it is
  built.
- ADR-0216 §4, the clause that labels the revealed control
  `WidgetsLocalizations::context_menu_button_label(target)`: it resolves
  `WidgetsMessages::actions_for(target)`.
- ADR-0393 §2, in the table of tiers, for a locale file alone: the clause "a file of one that
  the build read and the tool does not parse changed" of the Restart row, which a locale file
  under the sources meets, and "Anything else the build's dependency information names" of
  the Process restart row, which a file of `l10n/` beside `src/` meets and `changes` reaches
  first today. Both are placed at Reassemble (§10), and both clauses stand for every other
  file.
- ADR-0278 §2, its second and fourth sentences. "A reader depends on that field alone": a
  reader of a number depends on `preferred_locales` too (§5). "A formatter is given
  `formats.apply_to(&locale)`": a number's formatter is built from parts, its region decided
  by `number_region` and its digits by `numbering` (§6). Both sentences stand for a formatter
  that reads the keys `apply_to` writes, a date's or a time's, when one exists. The rest of §2
  and the field stand.
- ADR-0278 §3, in the table, the cell "the region of `LC_TIME`" of the Linux row under
  "Numbering, region": the Linux host also reports `LC_NUMERIC`'s region as the numeric region
  where it differs from the region the override and the first preferred locale give (§6).
  `LC_TIME`'s region stays the override, and the paragraph under the table, which carries it
  for the week and the clock, stands, as do the other rows.
- ADR-0278 §1, the sentence "`apply_to` adds the formats to `locale` as `u` keywords": it adds
  every field but the numeric region, which no `u` key carries and a number's formatter reads
  through `number_region` (§6). The rest of §1 stands.

No decision of ADR-0028, ADR-0081, ADR-0173 or ADR-0394 is replaced. ADR-0278 §3 keeps every
other cell: Windows, Apple, Android and the web report what they report today, and the region a
host drops is read back at the seam (§6). The scope of `Localizations` keeps formatters under
the values that change a number, not a copy of the formats. Three statements are rewritten in
the same change with their decisions standing, under the `Revised:` line the rule for a
rewritten record asks for: ADR-0278 §1's outline of `RegionalFormats` and `RegionalParts`,
which gain the numeric region, `number_region` and `Copy`; ADR-0278's consequence that nothing
formats a number; and ADR-0081's account of where `GlobalWidgetsLocalizationsDelegate` lives.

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
- Runs on rustc 1.101.0, 2026-12-27 and 2026-12-28, outside the repository:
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
  - the two items of §7 in the same three crates: two catalogs named `Messages` in two modules
    of the library fail with E0428 when the exported macro is named from the catalog's name,
    and compile with a unique root name and a `pub use … as Messages` beside each type; a
    `pack!` that names either type's path, a re-export of one under another name, and one
    inside the library each reach their catalog's macro;
  - the callback of §7 in the same three crates, the library standing as the facade that
    re-exports the procedural macros: an exported macro whose body names
    `$crate::__private::pack_impl!` fails with E0433 for a catalog the application declares,
    since `$crate` is the application there. One that matches `:: $($callback:ident)::+ ;` and
    expands to `:: $($callback)::+ ! { <shape>; … }` reaches the procedural macro for a
    catalog of the library, for two catalogs named `Messages` in the application, through a
    re-export under another name, and inside the library (`extern crate self`), with the
    parameters' names and kinds passed through;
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
    and `ca`, and of none in `cs`;
  - the region rule of §6, same data. `ar` writes 1,234,567 and `ar-EG` ١٬٢٣٤٬٥٦٧; `de` 1.234.567
    and `de-CH` 1'234'567; `es` 1.234.567 and `es-MX` 1,234,567. Chains: `en-DE` gives `en-DE`,
    `en-150`, `en-001`, `en`; `ru-US` gives `ru-US`, `ru`; `ar-EG` gives `ar-EG`, `ar`; `pa`
    gives `pa` and `pa-PK` gives `pa-PK`, `pa-Arab`; `uz-AF` ends in `uz-Arab`, `az-IR` in
    `az-Arab`, `sd-IN` in `sd-Deva`, `zh-TW` in `zh-Hant`, `sr-ME` in `sr-Latn`. `pa` writes
    12,34,567 and `pa-PK` 1,234,567, so the rule keeps 12,34,567. Comparing the last steps of
    two chains allocates nothing. With the user's region read for every language: `en-ES`,
    `en-IT` and `en-DE` write 1.234.567 and end in `en`; `en-CH` writes 1'234'567; `en-RU`
    has no data of its own and writes 1,234,567; `ar-US` writes 1,234,567 and ends in `ar`.
    For the Linux case of Context, `en-DK` writes 1.234.567 and `en-US` 1,234,567 (2026-12-28);
  - plural rules, same data, over the sample of Confirmation, for every two- and three-letter
    language with a rule beside the root's (121), with 25 scripts and 29 regions. Every tag
    with a script whose rules differ from its language's gets the root's `other` alone
    (`sr-Latn`, `bs-Cyrl`, `uz-Cyrl`, `az-Cyrl`, `pa-Arab` among them), but `hi-Latn`, which
    gives the ordinals `one`, `two`, `few`, `other` where `hi` adds `many`. Of the regions, 14
    pairs give the root's rule (`sr-ME`, `pa-PK`, `uz-AF`, `kk-CN`, `az-IR` among them). Those
    counts compare category sets. `sr` selects `one`, `few`, `few`, `other`, `one` for 1, 2, 3, 5
    and 21, and `sr-Latn` and `sr-ME` `other` for each;
  - `plural_locale` against the chains, same data (2026-12-28). The keys of `icu_plurals_data`'s
    cardinal and ordinal tries that are more than a language are `pt-PT` and `kok-Latn`. Over
    every language with a row and every pair of letters as a region, with `001`, `150` and
    `419`, the only tags whose chain meets a row other than their language before it are the
    eleven children of `pt-PT` (§3): each chain is the tag, `pt-PT`, `pt`, and each selects as
    `pt-PT` and not as `pt` (`pt` gives `one` for 0, `pt-PT` and `pt-AO` `other`).
    `kok-Latn-IN` gives `kok-Latn-IN`, `kok-Latn`; `pt-Latn-AO` gives `pt-AO`, `pt-PT`, `pt`;
    `pt-Latn-PT` gives `pt-PT`, `pt`. With `plural_locale` as §3 states it, the three cases of
    `a_tag_selects_with_the_row_its_own_chain_reaches` hold for all 83 111 tags of the run's
    sample (each language with a row alone, with the seven scripts and with each region, and
    `pt-Latn` and `kok-Latn` with each region), over 0 to 10 000 and every m × 10^k: `hi-Latn`
    alone leaves its language, 763 tags reach the root alone, and the rest agree with their row.
    With a parent list that holds `pt-AO` alone, the run names the other ten children and their
    `pt-Latn-` forms. `kok-Latn` and `kok` select alike for every sampled integer today;
  - a formatter from parts, same data: `DecimalFormatterPreferences` from a
    `LanguageIdentifier` of language and region, with `numbering_system` set, and the
    `DecimalFormatter` and `PluralRules` built from it, allocate nothing; `ar` and `EG` with
    `latn` writes 1,234,567 and with `arab` ١٬٢٣٤٬٥٦٧; `en` and `IN` with a numbering system
    the data lacks writes 12,34,567; a language the subtag type refuses gives the root, which
    writes 1,234,567. Parsing `ar-EG-u-nu-latn-rg-dezzzz` into ICU4X's locale allocates once.
- rust-analyzer, read on 2026-12-28 at
  <https://rust-lang.github.io/rust-analyzer/src/proc_macro_api/bidirectional_protocol/msg.rs.html>:
  its expansion server asks the client for a span's file (`SubRequest::LocalFilePath`) and the
  answer is an `Option` (`SubResponse::LocalFilePathResult`). What an editor shows for
  `catalog!` was not run.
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
  takes. Give a number's formatter the region as `rg` when ICU4X reads it for a number's
  symbols: the rule of §6 that decides the region stays, and its comparison of chains goes.
  Let the region subtag of a locale an application states fix its formats if applications show
  a subtree in a region's formats, and not in the user's, more often than they write `rg` for
  it (§6, Consequences). Read the nearest
  `Directionality` in §6 if applications turn out to set one against their locale. Give
  `catalog!` a root for a span without a file if an editor's expansion server turns out to
  give none (§2).
