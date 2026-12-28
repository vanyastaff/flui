# ADR-0451: A host face joins the bundled family at a heavier weight it lacks

- **Status:** Accepted (2026-12-15)
- **Date:** 2026-12-15
- **Revised:** 2026-12-25 (a joining face needs a face of its width and style in the family, since a host Bold Italic took Regular italic text; a weight twice in one collection file is left out)
- **Supersedes:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  §7's bullet "No host copy of a held family, and no host icon face" and
  [ADR-0397](ADR-0397-an-icon-face-is-in-a-binary-only-where-a-package-or-the-application-asks-for-it.md)
  §2's "never adds a host face of a family the collection holds", both for the family FLUI
  bundles; a family the application registers and the icon families keep them
- **Related:** painting `ARCHITECTURE.md` mapping decisions 10 (synthetic bold) and 16 (the
  bundled Roboto keeps every generic)
- **Sources:** `linebender/parley@030e8f77d21a23591412c9b77d22d2c48cf65e40`
  `fontique/src/font.rs:114` (fontique emboldens only past 200 above the face) and
  `fontique/src/matching.rs:31` (`match_font`, CSS font matching over a family's faces); CSS Fonts
  Level 4 §5.2 (font matching picks the nearest real weight before synthesis)

## Context and problem statement

With `bundled-fonts` FLUI holds only Roboto Regular, and the host feed left out every host face of
a family the collection held, so a host "Roboto" never joined the bundled one. Text in the default
family, in "Roboto" or in a generic asked for SemiBold or heavier therefore always painted the
bundled Regular emboldened (decision 10), even on a host that has Roboto's own Bold installed.

| Fact | Evidence |
|:--|:--|
| A designed Bold face has its own stems, counters and advances; an emboldened Regular only grows the outline | `Synthesis::embolden_width` in `crates/flui-painting/src/glyphs/key.rs`, decision 10 |
| Synthetic bold fires only from SemiBold (600) up; below it the bundled Regular is what text measures in on every host | `Synthesis::embolden_weight_for` |
| Bundling Roboto Medium and Bold adds about 300 KB per face to every application | the size of `crates/flui-painting/assets/fonts/Roboto-Regular.ttf` (305,608 bytes), a face of the same design |
| fontique matches the face of the exact requested weight first, so a host Medium or Light in the family would take 500 or 300 text from the bundled Regular | `fontique/src/matching.rs` at the pinned revision |

Does a host face join the family FLUI bundles?

## Decision drivers

- A real face before a synthetic one, as CSS font matching chooses.
- Text that synthetic bold does not touch measures the same on every host: the bundle keeps every
  weight below SemiBold.
- No growth in application size.
- A family the application registers keeps the faces it chose, and the embedded icon faces are
  not displaced.

## Considered options

1. **Keep the feed's rule**: no host face of a held family.
2. **A host face joins the bundled family at SemiBold or heavier, with a weight it lacks.**
3. **A host face joins the bundled family with any width, style or weight it lacks.**
4. **A host family replaces the bundled one** whenever the host has it.
5. **Bundle Roboto Medium and Bold.**

## Decision

Chosen option: 2, because it replaces exactly the text synthetic bold would draw with the host's
designed face and leaves every other weight to the bundle.

A host font feed reads each source that names a family the collection holds when the feed starts
(under `Registration::TrialRead`, every source) on a scratch collection, and registers it only
when every face it holds joins. A face of a family the collection does not hold joins as before. A
face of a held family joins when every face of that family holds the bytes of a text face this
build embeds (the bundled Roboto), the face is SemiBold (600) or heavier, a face of the family has
its width and style, and no face of the family has its width, style and weight (fontique's
`Attributes`; a variable face is read at its default instance). fontique matches width and style
before weight, so a face of a width or style the family lacks would serve every request of it: a
host Bold Italic would paint Regular italic text bold.
A family with a face the application registered is closed, and so are the embedded
icon families, held or not (ADR-0397 §2). A face that joins adds its attributes to its family's,
so a second host copy of the same weight, from another file or from the same collection file, is
left out. Font matching then picks the host face for
SemiBold and heavier, and synthetic bold fires only where no host face joined.

### Consequences

- Good, because bold Roboto paints in Roboto's own Bold on a host that has it, with its own
  advances, and every weight below SemiBold measures in the bundle on every host.
- Good, because a family the application registered before the feed is untouched.
- Bad, because bold text in the default family measures differently on a host with a static
  Roboto Bold (a Linux desktop with Roboto installed) and one without (Windows and macOS by
  default, and a host whose Roboto is one variable file, whose default instance is Regular), where
  it is synthetic. A layout whose bold width matters across hosts registers its own weights.
- Bad, because a family is judged when the feed starts: a "Roboto" the application registers after
  the feed landed, or after a development restart rebuilt the collection from the host's faces,
  joins the Bold the feed added.
- Neutral, because a source naming a held family is read once more, on the scratch collection;
  such sources are a handful per host, and comparing a held face with the 305,608 embedded bytes
  costs one memory comparison per face per feed.

### Confirmation

- `a_host_face_joins_a_bundled_family_with_a_weight_it_lacks`
  (`crates/flui-painting/src/text_layout/collection/tests.rs`) feeds a host "Roboto" at 300, 400, 500, 700
  from two files and as a variable face, under both registrations, and fails when 300, 400 or 500
  measures in a host face, when 700 is not shaped on the first host Bold without emboldening, or
  when the second Bold joins too.
- `only_a_family_this_build_embeds_takes_a_host_face` (same file) fails when a "Roboto" the
  application registered takes a host face.
- `a_family_held_before_the_feed_is_not_fed_again` (`crates/flui-painting/tests/font_registration.rs`)
  and `a_host_never_supplies_an_icon_family_flui_embeds` (`src/text_layout/collection/tests.rs`) keep a registered family
  and the icon families closed.

## Pros and cons of the options

### 1. Keep the feed's rule

- Good, because bold text measures the same on every host.
- Bad, because a host's designed Bold is ignored for an outline grown from Regular.

### 2. Join at SemiBold or heavier

- Good, because it changes only what synthetic bold would draw, and replaces no face.
- Bad, because bold text varies by host, as it does in every browser.

### 3. Join with any width, style or weight

- Good, because a host's Italic and Medium are designed faces too.
- Bad, because 300, 450, 500 and italic text then measure in host faces where a host has them,
  which takes the bundle's every-host measurement from weights that need no synthesis.

### 4. A host family replaces the bundled one

- Good, because the whole family is the host's designed one where present.
- Bad, because Regular text then measures differently per host too, which decision 16 rules out.

### 5. Bundle Medium and Bold

- Good, because bold text is designed and identical on every host.
- Bad, because each face adds about 300 KB to every application, which the size budget does not
  take now.

## More information

Revisit when the size budget admits bundled weights, which would make bold text identical on
every host again.
