# ADR-0505: A glyph is looked for in every family its style lists

- **Status:** Implemented (2026-12-23)
- **Date:** 2026-12-23
- **Revised:** 2026-12-30: a registered face no style names ends the order, where it was in none
- **Supersedes:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  §7's "One family rule" only: Parley is handed every held family of a style, not one
- **Related:** [ADR-0270](ADR-0270-the-emoji-generic-starts-with-the-platforms-colour-face.md) (the emoji
  generic, walked after the style's families), [ADR-0271](ADR-0271-the-host-feed-asks-the-platform-which-faces-fall-back.md)
  (the order walked after both), [ADR-0397](ADR-0397-an-icon-face-is-in-a-binary-only-where-a-package-or-the-application-asks-for-it.md)
  (icon faces, whose `IconData` lists fallback families)

## Context and problem statement

A `TextStyle` names a family and a list of families to fall back to. ADR-0416 §7 shapes the style with one of
them: the first the collection holds. A character that family lacks goes to the collection's own order, which is
the platform's and FLUI's, and never to the families the style lists next. So `Inter` with a fallback of
`Noto Sans SC`, both registered by the application, draws Chinese in whatever face the host has for it, and on the
web, where the browser gives no answer and no host face, as `.notdef`. An icon whose `IconData` lists a second icon
family draws `.notdef` for a glyph only the second has. Naming the families in the style was then the one means an
application had to decide which face draws what its first one lacks, and it did nothing.

Which face draws each character of a text whose style lists several families?

## Decision drivers

- A text looks alike on every host where the application ships its faces: they come before the host's.
- Issue #927 stays closed: a family the collection lacks never gives a word's spaces to an emoji face.
- Text that its first family covers is shaped once and the same with a list behind that family as without one.
- What the rule promises is known to authors: the web's `font-family`, Flutter's `fontFamilyFallback`.
- FLUI carries no fork of Parley's shaper.

## Considered options

1. The style's held families go to the shaper in order, and each cluster is set in the first that maps it.
2. One family per style, as ADR-0416 §7 has it.
3. A family name stands for a chain the collection holds: the application declares it once, and a style names one
   family.
4. A run is shaped in its first family whole, and what comes out as `.notdef` is shaped again in the next.

## Decision

Chosen option: 1, because it is the only one that does what the field says and shapes each text once: Parley asks the
first family's character map for every cluster today, and the maps behind it are read only where that one has no
answer. A list costs a text that needs none of it a lookup of each name in the collection and, where a name brings
another face, one small list from the heap at each shaping; another paint shapes nothing, nor does another width
but the first that breaks a text held as its glyphs (ADR-0533).

**The families of a text**, in order, are its `font_family` and then its `font_family_fallback`, each its span's own or,
where the span sets none, the one it inherits (`TextStyle::merge`; `resolve_families`, `font_resolve.rs`):

- a family the collection does not hold, spelled exactly, is left out. It is never handed to the shaper: past an
  absent family the collection's order is walked for every cluster, and an emoji face in it that maps the space
  would set the spaces of ordinary words (#927);
- a generic (`sans-serif`, `monospace`, …) stands for the families the collection binds it to, and the families
  behind it follow it. It no longer ends the list;
- a text that names no family starts with sans-serif, so a style that sets only a fallback adds to the default face
  and does not replace it;
- a text of whose names none is held has sans-serif alone.

**Each grapheme cluster is set in the first of them that maps all of it**, as CSS matches clusters (CSS Fonts 4,
§5.3), its spaces and digits as its letters. An emoji cluster goes on to the emoji generic (ADR-0270), and any
cluster to the order of its script (ADR-0271). A list is what its author wrote: an emoji face listed ahead of a
text face sets that text's digits and spaces, as it does on the web.

**What a family adds is a face.** One that adds none (a name given twice, a generic bound to a family listed before
it) is dropped, so a style whose list ends in the face it starts with is shaped with one family and allocates no
list.

**The first of the families is the text's own**, as the first available font is in CSS where the line height is a
number (Inline 3, §5.3): its ascent and descent give the box and the baseline of every line of its span, whichever
faces draw the characters, and it is the one a snapshot names. A line does not grow or move where a character of
another face comes into it.

**A symbol shown alone stands by its own face.** An `Icon` centres the line of its glyph in a square, and a line of
another family would put the glyph as far off as the two faces' baselines are apart: Material's glyph stands an eighth
of an em too high on a line of CupertinoIcons. `RenderIcon` moves it by that distance
(`TextPainter::first_glyph_drop`), so the glyph is where an icon of that face alone has it, whether its style lists
the face or the platform's order brings it. Its alphabetic baseline goes with the glyph; the ideographic one is the
foot of the line and stays.

**A face an application registers and no style names is walked last** (`RegisteredFaces`): after the host's answer,
FLUI's tables and the sans-serif family, in the order of registration and, within a file, of its faces. So a face
shipped for a script draws it in every text, and a cluster of characters another face has all of keeps that face. A
family FLUI's tables name is the exception: it takes its place there when the order is next written
(`docs/gaps.md`, "A registered family the tables name moves with the next order").

A face with colour glyph tables leads the emoji generic, behind the host's colour faces and ahead of the common
list. It also ends the text order, after the other registered faces: ❤ and ✈ are text without a selector, and a
colour face may have the digits.

A registered face is not chosen for a private character of a text that does not name its family. Such a character
means something in the face that defines it alone, and icon faces keep their icons there: an icon whose face is
absent stays `.notdef` (ADR-0397) and does not turn into another font's picture. So a registration adds the faces
twice, under their family and under one no style names, whose `unicode_range` leaves the private areas out. Telling
icon fonts from text fonts instead was tried: Material Symbols and Font Awesome have the Latin letters, and a music
font has more private characters than others. The limits:

- The range chooses a face and does not hold back what the chosen one draws. A private character joined by a mark
  only a registered face has, or a text where no other face exists at all (no bundled one, none of a host), is drawn
  with whatever that face has for it.
- A few icon fonts (Cupertino Icons, Tabler) run past U+F8FF into characters Unicode names, and there an icon can
  stand for a rare Han or Arabic form no other face has.
- A family FLUI's tables name is walked there under its own name, private characters too.
- So is a file of several families: under one name, a family without the weight a text asks for would give way to one
  that has it.

The collection's lists are one a script, some 170, and only that of Han characters is written: fontique walks it
after the list of any other script. That is its workaround for punctuation (`linebender/parley#597`) and no promise,
so a test holds it. A lock joins a registration and an install of the order; no text takes it.

### Consequences

- Good, because an application that ships a face for a script or for its icons gets it on every host, the web
  included, by naming it once in its theme.
- Good, because a style can put its own emoji face behind its text face and ahead of the platform's.
- Good, because the code points covered by listed faces an application ships no longer wait for the host feed: they
  are set in their final face in the first frame.
- Bad, because a listed text face that maps an emoji in one colour takes it from the platform's colour face, where
  before only the first family could.
- Bad, because a run is split where its face changes, so letters on the two sides of the split are not kerned and
  do not join.
- Bad, because a listed face taller than the first one reaches past its line, as a face of the platform's order
  does: the line keeps the first family's height. A text that needs more sets `TextStyle::height`.

### Confirmation

- `flui-painting` table `family_resolution`, rows `a_style_resolves_by_the_family_rule` (the list for held, absent,
  generic and unnamed families) and `a_missing_family_never_takes_its_space_from_an_emoji_face` (#927).
- `a_listed_family_supplies_the_letters_those_before_it_lack` (`crates/flui-painting/tests/font_registration.rs`):
  the faces a mixed text is painted in, with a family of its own, an inherited list, and a list alone.
- `the_first_family_gives_the_line_of_a_listed_face` (the same file): the line's height and baseline, and the drop.
- `families_that_add_no_face_ask_the_heap_for_nothing` (the same file): repeated families and a generic bound to a
  listed one.
- `harness_icon_of_a_listed_family_stands_as_one_of_its_own` (`crates/flui-objects/tests/harness/icon.rs`).
- `a_registered_face_draws_what_no_other_has` (`crates/flui-painting/src/text_layout/collection/tests.rs`): Han, Thai,
  Arabic and two emoji in a text that names no family, in four languages, before and after a feed and a change of
  locale, and a private character only for a text that names its face. In the same file: `a_registered_face_is_walked_after_the_hosts`,
  `a_registered_colour_face_leads_for_emoji_alone`, `a_registered_colour_face_is_walked_between_the_hosts_lists` and
  `a_file_of_several_families_is_walked_in_its_order`.

## Pros and cons of the options

### 1. The list goes to the shaper, and each cluster finds its family

- Good, because the choice is made from character maps before a glyph is shaped: a run is shaped once, in the face
  it is drawn in.
- Good, because it is Parley's own model (`FontFamily::List`): FLUI adds the rule that no absent name is in it.
- Bad, because a character map does not say what a font's substitutions make of a cluster: a face that maps each
  letter of a sequence but has no ligature for it is taken.

### 2. One family per style

- Good, because a run is one family and the platform's order, so the platform's choice is never second-guessed.
- Bad, because the field that says otherwise is ignored whenever its first family is held, and the application has
  no other means.

### 3. A chain is declared with the collection

egui's `FontDefinitions::families` maps a family to the fonts tried for it in turn, and Android's
`Typeface.CustomFallbackBuilder` builds a typeface from a family and its custom fallbacks, which come before the
system's.

- Good, because a style carries one name, and the chain is resolved once, not for each span.
- Good, because a chain is changed in one place, for every style that names it.
- Bad, because the chains are state of the collection, beside its generics and its fallback orders: a package that
  wants one of its own (Cupertino's two system families, an icon set) has to register it under a name nobody else
  takes, before the first text is laid out.
- Bad, because the field stays or a style can no longer be moved between applications.

It can still be added over option 1: a declared name would expand into the list this record defines.

### 4. Shape first, then shape the holes

Blink shapes a run in the primary font, collects the clusters that came out `.notdef`, and shapes those in the next
font until none is left.

- Good, because the font itself answers, its substitutions included.
- Bad, because a text in a script its first family lacks is shaped once for each family tried, where a character map
  answers with a lookup.
- Bad, because the loop belongs inside the shaper: Parley selects fonts by cluster, and FLUI would carry the
  difference.

## More information

- CSS Fonts Module Level 4, <https://www.w3.org/TR/css-fonts-4/#cluster-matching> (§5.3, "Cluster matching") and
  §5.2 (step "If no matching face exists or the matched face does not contain a glyph for the character to be
  rendered, the next family name is selected"), read 2026-12-23.
- CSS Inline Layout Module Level 3, <https://www.w3.org/TR/css-inline-3/#inline-height>, §5.3 ("Metrics from fonts
  other than the first available font only impact the layout bounds of an inline box with line-height: normal" is the
  note of §5.1), read 2026-12-23.
- Blink, `third_party/blink/renderer/platform/fonts/README.md`, "Text Shaping" and "Font Fallback",
  <https://chromium.googlesource.com/chromium/src/+/refs/heads/main/third_party/blink/renderer/platform/fonts/README.md>,
  read 2026-12-23.
- egui, `FontDefinitions`, <https://docs.rs/egui/latest/egui/struct.FontDefinitions.html>, and Android,
  `Typeface.CustomFallbackBuilder`,
  <https://developer.android.com/reference/android/graphics/Typeface.CustomFallbackBuilder>, read 2026-12-23.
- Parley 0.14, `src/shape/mod.rs`, `FontSelector::select_font`: the families of the style, then the emoji generic
  for an emoji cluster, then the collection's order for the script.
