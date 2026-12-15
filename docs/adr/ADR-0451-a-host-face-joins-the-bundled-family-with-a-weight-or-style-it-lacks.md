# ADR-0451: A host face joins the bundled family with a weight or style it lacks

- **Status:** Accepted (2026-12-15)
- **Date:** 2026-12-15
- **Supersedes:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  §7's bullet "No host copy of a held family, and no host icon face" for the family FLUI bundles;
  a family the application registers and the icon families keep it (ADR-0397 §2)
- **Related:** painting `ARCHITECTURE.md` mapping decisions 10 (synthetic bold) and 16 (the
  bundled Roboto keeps every generic)
- **Sources:** fontique 0.14 `font.rs` (`FontInfo::synthesis`, emboldens past 200 above the
  face) and `collection/query.rs` (CSS font matching over a family's faces); CSS Fonts 4 §5.2
  (font matching picks the nearest real weight before synthesis); fontconfig `90-synthetic.conf`
  (emboldens only a face of Medium or lighter asked for Bold)

## Context and problem statement

With `bundled-fonts` FLUI holds only Roboto Regular, and the host feed left out every host face of
a family the collection held, so a host "Roboto" never joined the bundled one. Text in the default
family, in "Roboto" or in a generic asked for SemiBold or heavier therefore always painted the
bundled Regular emboldened, even on a host that has Roboto's own Bold installed.

| Fact | Evidence |
|:--|:--|
| W600 on the default family painted Regular before synthetic bold, and emboldened Regular after | gui-bench WSL2 CPU run of 2026-12-15; painting `ARCHITECTURE.md` decision 10 |
| A designed Bold face has its own stems, counters and advances; an emboldened Regular only grows the outline | `Synthesis::embolden_width`, decision 10 |
| Bundling Roboto Medium and Bold adds about 300 KB per face to every application | size audit; no bundled weights for now (2026-12-15) |
| Linux distributions ship Roboto as static files per weight or as one variable file | distribution font packages |

Does a host face join the family FLUI bundles?

## Decision drivers

- A real face before a synthetic one, as CSS font matching and fontconfig choose.
- Text the bundle covers measures the same on every host: the bundled Regular is never replaced.
- No growth in application size.
- A family the application registers keeps the faces it chose, and the embedded icon faces are
  not displaced.

## Considered options

1. **Keep the feed's rule**: no host face of a held family.
2. **A host face joins the bundled family with a width, style or weight it lacks.**
3. **A host family replaces the bundled one** whenever the host has it.
4. **Bundle Roboto Medium and Bold.**

## Decision

Chosen option: 2, because it is the only one that paints a designed Bold where the host has one
without changing what the bundle already draws or the size of an application.

A host font feed reads each source that names a family the collection holds when the feed starts
on a scratch collection, under either registration, and registers it only when every face it
holds joins. A face of a family the collection does not hold joins as before. A face of a held
family joins when every face of that family holds the bytes of a text face this build embeds
(the bundled Roboto) and none has the face's width, style and weight (fontique's `Attributes`, a
variable face read at its default instance). A family with a face the application registered is
closed, and so are the embedded icon families, held or not (ADR-0397 §2). A face that joins adds
its attributes to its family's, so a second host copy of the same weight is left out. Font
matching then picks the host face over the bundled one by CSS rules, and synthetic bold
(decision 10) fires only when the nearest face is still lighter.

### Consequences

- Good, because bold Roboto paints in Roboto's own Bold on a host that has it, with its own
  advances, and the bundled Regular still serves 400 and 500 on every host.
- Good, because an application's own family is untouched.
- Bad, because bold text in the default family measures differently on a host with Roboto Bold (a
  Linux desktop with Roboto installed) and one without (Windows and macOS by default), where it
  is synthetic. A layout whose width matters across hosts registers its own weights.
- Neutral, because a source of a held family is read once more, on the scratch collection; such
  sources are a handful per host.

### Confirmation

- `a_host_face_joins_a_bundled_family_with_a_weight_it_lacks`
  (`crates/flui-painting/src/text_layout/context.rs`) feeds a host "Roboto" at 400, at 700 and as
  a variable face under both registrations, and fails when 400 or 500 measures in a host face or
  when 700 is not shaped on the host's Bold without emboldening.
- `only_a_family_this_build_embeds_takes_a_host_face` (same file) fails when a "Roboto" the
  application registered takes a host face.
- `a_family_held_before_the_feed_is_not_fed_again` (`crates/flui-painting/tests/font_registration.rs`)
  and `a_host_never_supplies_an_icon_family_flui_embeds` (`context.rs`) keep a registered family
  and the icon families closed.

## Pros and cons of the options

### 1. Keep the feed's rule

- Good, because bold text measures the same on every host.
- Bad, because a host's designed Bold is ignored for an outline grown from Regular.

### 2. Join the bundled family with what it lacks

- Good, because it adds faces and replaces none.
- Bad, because bold text varies by host, as it does in every browser.

### 3. A host family replaces the bundled one

- Good, because the whole family is the host's designed one where present.
- Bad, because Regular text then measures differently per host too, which decision 16 rules out.

### 4. Bundle Medium and Bold

- Good, because bold text is designed and identical on every host.
- Bad, because each face adds about 300 KB to every application, which the size budget does not
  take now.

## More information

Revisit when the size budget admits bundled weights, which would make bold text identical on
every host again.
