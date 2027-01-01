# ADR-0271: The host font feed asks the platform which faces fall back, and FLUI's tables follow

- **Status:** Implemented (2026-10-30)
- **Date:** 2026-10-30
- **Revised:** 2026-12-23 (§1: a script is asked about with its letters where its Unicode block begins with something
  else; §3: fontconfig ranks for a script the faces that draw it, not all of the host's); 2026-12-29 (§4: a text's
  language picks the faces of its Han characters ahead of the answer, ADR-0574); 2026-12-30 (§2: the application's
  faces end the order); 2027-01-01 (Confirmation names `crates/flui-painting/tests/font_registration.rs` directly); 2027-01-01: the tests are named by the module that holds them.
- **Supersedes:** [ADR-0092](ADR-0092-per-realm-text-over-parley.md) §7 only for its clause that
  FLUI's tables are the whole fallback order: the platform's answer now comes first, and the
  tables follow it.
- **Related:** [ADR-0270](ADR-0270-the-emoji-generic-starts-with-the-platforms-colour-face.md)
  (the emoji generic, whose table becomes the second source after the platform's answer),
  [ADR-0082](ADR-0082-platform-api-contract-crate.md) (OS types stay in `flui-native`),
  [ADR-0244](ADR-0244-os-version-floors-and-gates.md) (`Since<F>` for the Android API 29 matcher),
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (no process-global font state)
- **Sources:** `linebender/parley@eea3503dd6cf17130cbb07348e0ff2c918300e94` (fontique 0.11.1)

## Context and problem statement

When a style's family lacks a character, the fallback order decides which face draws it. FLUI's
order is static data: `fallback_tables` holds per-platform lists ported from cosmic-text 0.19, and
`install_into` writes them into the fontique collection under each script's key. The host feed
(`flui-app`, thread `flui-host-fonts`) scans faces with fontdb and installs those lists. Nothing
asks the host.

| Host | What the static lists miss |
|------|----------------------------|
| Linux | The user's and the distribution's fontconfig preferences (`<alias><prefer>`), and any script whose face is not on the recorded list. |
| Windows | Faces that DirectWrite's system fallback picks and the list does not name, such as Features-on-Demand fonts and newer Windows releases. |
| macOS, iOS | The system cascade list for the user's languages (`CTFontCopyDefaultCascadeListForLanguages`), which also changes Han variants by language. |
| Android | `fonts.xml`, the system's own ordered fallback with language tags, plus OEM customisation. The common list is empty today, so Android falls back to its sans-serif face alone. |

A character that no listed face covers shapes as `.notdef` (flui-painting `ARCHITECTURE.md`,
mapping decision 17), so a missing table entry shows as a box ([Locale edge](../gaps.md#locale-edge-layout-direction-per-app-language-system-fonts-and-fallback)).

fontique's own `system` feature answers this per `FallbackKey` (script and locale). It queries:
- DirectWrite with each script's sample text (`fontique/src/backend/dwrite.rs:115`);
- CoreText's `CTFontCreateForStringWithLanguage` (`fontique/src/backend/coretext.rs:68`);
- fontconfig's `FcFontMatch` with the script's charset and the locale's langset
  (`fontique/src/backend/fontconfig.rs:735`);
- Android's `fonts.xml` (`fontique/src/backend/android.rs:197`).

FLUI turns that feature off: `parley` and `fontique` are built with `default-features = false`.

How does the fallback order take the host's own answer without putting OS types into
`flui-painting` and without platform calls on the frame path?

## Decision drivers

- A character the host can draw is drawn. A box means the host has no face for it, never that
  FLUI's list lacks the face.
- The frame path is synchronous: no platform call or lock in layout or paint (AGENTS.md).
- OS types (`windows::*`, `objc2::*`, NDK, fontconfig) live in `flui-native` alone (ADR-0082).
  `flui-painting` stays free of a host edge.
- One fallback order for the collection, built off the owner thread by the existing feed. A
  change arrives as a collection generation, the same way a face registration does
  (ADR-0416 §2).
- Identity by typed key, not label. Where the platform names a file, the face is matched by its
  path, not by a family string.
- The order is deterministic in tests: headless, the Web and the testing kit get the same order on
  every host.
- No new process-global state (ADR-0097). Android's floor stays API 23 (ADR-0244).

## Considered options

1. **Keep the static tables** and add entries as boxes are reported.
2. **Turn on fontique's `system` feature** and let fontique discover faces and answer fallback.
3. **A `SystemFallback` value that `flui-native` computes on the feed thread.** `flui-painting`
   merges it ahead of its tables.
4. **Ask the platform per character on a miss**, during layout.

## Decision

Chosen option: 3, because the host's answer is the correct one, while the frame path,
`flui-painting`'s crate edge and test determinism all stay as they are.

### §1 The answer is a value, in `flui-painting`

```rust
/// The host's fallback answer for one locale. Plain data, no handles.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SystemFallback {
    pub locale: String, // BCP 47; FLUI's tables are picked for it too
    pub scripts: Vec<(ScriptCode, Vec<FaceRef>)>,
    pub emoji: Vec<FaceRef>,
    pub common: Vec<FaceRef>,
}

/// An ISO 15924 code: the key a list is kept under.
pub struct ScriptCode([u8; 4]);

/// A face the platform named: by file where it says which, else by family.
pub enum FaceRef {
    File { path: PathBuf, index: u32 },
    Family(String),
}
```

`SystemFallback::none(locale)` means the host gave no answer. `SystemFallback::queries()` lists
every script a list is kept for, with the sample text to ask the platform about: fontique's
`SCRIPT_SAMPLES`, which are the first characters of each block, or, for the scripts of its table `LETTERS`, the basic
letters of the script's main languages. Those are scripts whose block begins with signs, archaic letters or ones
Unicode added late, which many of their faces lack. `SystemFallback::EMOJI_SAMPLE` is the emoji to ask about.
`HostFonts::scan_with(ask)` calls `ask` once with the host's locale. `HostFonts::scan()` is
`scan_with(SystemFallback::none)`.

### §2 One merge order

`FallbackChain` becomes the merge of the two sources. For each script fontique names, the list is:

1. the host's list for the script;
2. FLUI's table for the script;
3. the host's common list;
4. FLUI's common list;
5. the family that the sans-serif generic names.

The faces the application registered come after all of them (ADR-0505).

The emoji generic is:

1. the host's emoji faces;
2. `fallback_tables::emoji`;
3. the colour faces the application registered;
4. the merged common list.

Each face appears once, in the first position where it occurs. Only faces the collection holds
are written. A `FaceRef::File` resolves by file and face index, with both paths canonicalised, so a
path through a symlink still matches. A `FaceRef::Family` resolves through the collection's family
names. A face of theirs with colour glyph tables (`COLR`, `SVG `, `CBDT`, `sbix`) never enters a script
list or the common list, only the emoji generic: one the host named in a text list moves to the
end of the host's emoji list (Android 6 leaves its emoji family untagged). Without that rule, a
platform that ranks an emoji face high for Latin digits reintroduces the word-gap defect that
`font_resolve` prevents.

### §3 `flui-native` computes it, off the owner thread

`flui_native::fonts::system_fallback(locale: &str) -> SystemFallback` exists on every
target. It queries each of fontique's scripts with that script's sample text, plus `😀` for the
emoji faces:

| Target | Per script | Common | Emoji |
|--------|------------|--------|-------|
| Windows | `IDWriteFontFallback::MapCharacters` over the sample, with the locale; one face per script | none | `MapCharacters("😀")` |
| macOS, iOS | `CTFontCreateForStringWithLanguage`, looked up at run time since macOS 10.13 and 10.14 lack it, else `CTFontCreateForString`; the face's file, or its family where the file is a collection, whose index CoreText does not give | `CTFontCopyDefaultCascadeListForLanguages` for the locale | the same call with `😀` |
| Linux, BSD | `FcFontSetSort` with the script's charset and the locale's langset, over the files the host's font scan reads whose charset covers the sample; the first four families in fontconfig's order | none | the same with `color=true` and the emoji charset |
| Android, API 23 to 28 | `fonts.xml` fallback families whose `lang` names the script or implies it (`ja`, `ko`, `zh`), as files, in file order; among the Han families the locale's own first | untagged fallback families | the `und-Zsye` family |
| Android, `Since<Api29>` | `AFontMatcher_match` over the sample, with the locale | none | `AFontMatcher_match("😀")` |
| wasm32, other | `SystemFallback::none(locale)` | | |

fontconfig is opened with `dlopen` (`libfontconfig.so.1`). A missing library or symbol gives
`SystemFallback::none(locale)` and one debug log, never a panic. fontconfig never becomes a
link-time dependency.

`flui-app` hands the query to the feed with `HostFontFeed::with_system_fallback(ask)`, and the
feed calls it on `flui-host-fonts` before it scans. The query runs inside the feed's existing
`catch_unwind`. A panic or an OS error in the query logs the first failure and leaves the feed
with no answer, so the static tables still install and the faces still arrive. The query never runs
on the owner thread and never during a frame.

### §4 The answer follows the app's locale

```rust
impl HostFontFeed {
    pub fn run(self) -> FallbackOrder;
}

/// The one writer of what the host and the tables put in a host-fed collection's fallback order.
/// Not `Clone`.
pub struct FallbackOrder { /* the collection */ }

impl FallbackOrder {
    pub fn set_system_fallback(&mut self, system: &SystemFallback) -> bool;
}
```

The feed hands on the collection's one `FallbackOrder` when it has run. `set_system_fallback`
resolves a new answer against the faces the collection holds now and installs it ahead of FLUI's
tables for `system.locale`, replacing the whole order. It raises the collection's generation once,
after every list is written, and does not raise it when nothing changed. A paragraph measured while
the lists were being written therefore measures again at its next frame, and one measured at the
new generation saw the whole new order. If the install unwinds part way, the generation still
rises.

Two installs never interleave their per-script writes. The type enforces this rather than a lock:
there is one feed per collection, and so one `FallbackOrder`, and `set_system_fallback` takes
`&mut self`. A registration writes two of the lists too, so those are written under a lock the two share
(ADR-0505); the text path takes no FLUI lock (ADR-0416 §3).

The feed's thread keeps the `FallbackOrder` and serves locale requests from the owner. The app
runtime takes the first locale of each preference snapshot it accepts and sends its BCP 47 tag
when it differs from the tag sent last. A tag accepted before the feed launched is sent with the
launch. Of the tags waiting, the thread asks the host for the newest only, and it skips a tag equal
to the order's `FallbackOrder::locale()`, so the first snapshot does not ask again for the host
locale the feed already asked with. After an install that changed the order, the thread wakes the
owner, whose next turn announces the generation to every UI runtime. A query that panics is
contained to its request: the lists written before the panic stay, the owner is still woken, and
the next request is served. Where the feed ran on the owner thread (wasm32, or no thread could
start), the order stays with the owner and each request is served there.

The collection is the app's one, so the order follows the host's first preferred locale, not a
locale a window or a paragraph resolves. A text in a language with Han faces of its own tries those
of FLUI's table ahead of that order
([ADR-0574](ADR-0574-a-text-names-its-language-and-the-language-picks-its-glyph-forms-and-its-han-faces.md) §3);
the host is not asked in a second language
([Locale edge](../gaps.md#locale-edge-layout-direction-per-app-language-system-fonts-and-fallback)).

### §5 Tests stay deterministic

Headless hosts, the testing kit and the Web give no answer (`SystemFallback::none`), so a test's
fallback order is FLUI's tables alone, as today. A test that needs a host answer builds a
`SystemFallback` by hand and passes it to `HostFontFeed::with_system_fallback` or
`FallbackOrder::set_system_fallback`.

### Consequences

- Good, because a script the host can draw is drawn on every desktop and mobile host, including
  scripts and faces FLUI's tables never named. Android gets a real fallback order for the first
  time.
- Good, because the user's fontconfig preferences and Apple's per-language cascade (Han variants
  among them) apply.
- Good, because `flui-painting` keeps no host edge and the frame path makes no platform call.
- Bad, because the feed does about 170 platform queries. DirectWrite and CoreText take
  microseconds each; fontconfig takes a quarter of a millisecond, most of it to apply the
  configuration's rules, which may ask for a script's characters and so run for each script. With 228
  faces of which some draw nearly every script, a locale takes 40 to 60 ms. fontconfig adds the languages
  of the process (`LANG`, `FC_LANG`) to the locale's own, as it does for every program. That cost lands on the
  feed thread, which the first frame does not wait for.
- Bad, because four platform implementations need device runs: Windows, macOS, iOS and Android
  are type-checked on CI, and only Linux runs there.
- Neutral, because FLUI's tables stay as the second source and as the whole order where the host
  gives no answer.

### Confirmation

- `the_host_answer_precedes_the_tables` (flui-painting, `fallback_chain`) covers the merge order,
  deduplication, path resolution through `..`, a face the collection lacks, and the colour-face
  exclusion; `a_colour_face_in_a_text_list_moves_to_the_emoji_generic` covers the move.
- `a_host_fallback_face_draws_a_script_the_tables_miss`
  (`crates/flui-painting/tests/font_registration.rs`) feeds a hand-built `SystemFallback` that names the Arabic probe face, which
  no table names. With the answer the Arabic text shapes in that face; without it, every letter
  is `.notdef`.
- `a_rescan_swaps_the_fallback_order_between_frames` (same module) installs a new answer through
  `FallbackOrder`. Each change raises the generation once, the text measures in the new order, and
  an equal answer changes nothing.
- `a_new_locale_asks_the_host_again_once`, `a_query_that_panics_leaves_later_locales_served` and
  `the_feed_thread_asks_only_for_the_newest_locale` (flui-app, tests of `runtime::tests`)
  cover the rescan: a locale accepted before the launch, one ask and one announcement per new
  locale, none for the feed's own, a contained panic, and only the newest of several waiting tags
  on the feed's thread. `an_accepted_locale_reaches_the_host_font_feed` (a test of
  `owner_dispatch::tests`) sends the first locale of each accepted snapshot once per change.
- `fonts_xml_orders_fallback_by_language` (flui-native, `pub(crate)`, runs on Linux) parses
  the `fonts.xml` of API 23 and API 28, recorded from AOSP.
- `the_font_matcher_answers_per_script_in_the_locale` (flui-native, `pub(crate)`, runs on Linux)
  drives the API 29 path against callable stand-ins for the seven NDK functions: the locale, one
  query per script and one for an emoji, the file and collection index, and every font released.
- `fontconfig_answers_latin` (flui-native, Linux CI) gives a non-empty Latin list of existing files
  on the CI image. Where fontconfig is absent, it gets no answer. `a_scripts_list_follows_the_users_rules`
  runs under a configuration of its own: a rule for a script's characters and one for the locale's
  language each change the order, and a file the scan passes over is in no list.
  `a_script_gets_the_first_families_ranked` covers the four families.
- `a_script_is_asked_about_with_its_letters` (flui-painting) holds the letters: each script of `LETTERS`
  is asked about without a character its block begins with and its faces lack.
- A device run on Windows, macOS, iOS and Android renders Arabic, Devanagari, Han in ja-JP and
  zh-CN, and emoji with no missing-glyph box (`docs/platform-parity.md`, [Locale edge](../gaps.md#locale-edge-layout-direction-per-app-language-system-fonts-and-fallback)).

## Pros and cons of the options

### 1. Keep the static tables

- Good, because nothing changes and tests are deterministic.
- Bad, because every box is a table edit that waits for someone to report it. User and OEM
  configuration never applies, and Android keeps no common list.

### 2. fontique's `system` feature

- Good, because the answers are already written upstream.
- Bad, because it pulls `windows`, `objc2-core-text` and fontconfig into `flui-painting`, against
  ADR-0082.
- Bad, because fontique's backend answers lazily inside `Query`, which is a platform call on the
  layout path the first time a script appears.
- Bad, because it replaces the fontdb scan and the off-thread feed that ADR-0092 §7 built.
- Bad, because it answers one family per key (`fallback` returns `Option<FamilyId>`), by family
  name. That loses fontconfig's and CoreText's ordered lists and the path identity.

### 3. `SystemFallback` from `flui-native` on the feed thread

- Good, because of the reasons under "Consequences".
- Bad, because FLUI owns four small platform adapters and their fixtures.

### 4. Ask per character on a miss

- Good, because it gives the most precise answer for rare characters.
- Bad, because it is a platform call on the frame path, which the drivers forbid. Parley also
  offers no per-character hook: fallback is per `FallbackKey`.

## More information

- fontique 0.11.1: `fontique/src/backend/dwrite.rs:115`, `fontique/src/backend/coretext.rs:68`
  and `:187`, `fontique/src/backend/fontconfig.rs:735`, `fontique/src/backend/android.rs:197`, and
  `fontique/src/script.rs:37`
  (`SCRIPT_SAMPLES`, the per-script samples this record reuses), at the commit above.
- DirectWrite `IDWriteFontFallback::MapCharacters`:
  <https://learn.microsoft.com/windows/win32/api/dwrite_2/nf-dwrite_2-idwritefontfallback-mapcharacters>.
- CoreText `CTFontCopyDefaultCascadeListForLanguages`:
  <https://developer.apple.com/documentation/coretext/1509992-ctfontcopydefaultcascadelistforla>.
- fontconfig `FcFontSetSort`: <https://www.freedesktop.org/software/fontconfig/fontconfig-devel/fcfontsetsort.html>.
- Android NDK `AFontMatcher_match` (API 29):
  <https://developer.android.com/ndk/reference/group/font#afontmatcher_match>.
- Revisit if Parley gains a per-character fallback hook that runs off the frame path.
