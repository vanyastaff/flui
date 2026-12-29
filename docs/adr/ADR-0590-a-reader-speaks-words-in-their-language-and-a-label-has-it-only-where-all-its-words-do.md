# ADR-0590: A reader speaks words in their language, and a label has one only where all its words do

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0574](ADR-0574-a-text-names-its-language-and-the-language-picks-its-glyph-forms-and-its-han-faces.md)
  §4 (which left this open), [ADR-0282](ADR-0282-links-in-selectable-text-hold-their-own-runs.md) (a
  paragraph read through regions), [ADR-0332](ADR-0332-a-control-takes-the-content-roles-beneath-it.md)
  (a control is named by what is beneath it),
  [ADR-0407](ADR-0407-an-annotation-names-the-control-it-holds.md) §2
- **Sources:** `flutter/flutter@3.50.1`; accesskit_consumer 0.39.3, accesskit_windows 0.35.3,
  accesskit_atspi_common 0.21.2, accesskit_macos 0.27.3, accesskit_ios 0.3.0, accesskit_android 0.10.0;
  WCAG 2.2, success criteria 3.1.1 and 3.1.2

## Context and problem statement

A screen reader picks its voice and its rules of pronunciation by the language it is told. FLUI told it
none: an application in Russian on an English system was read by an English voice, and so was a French
phrase in it. The text knows its language since ADR-0574, and stated on the semantics node it was wrong:
a node takes the words of several texts, and the first language stated was then that of its neighbours.

What states the language, and what becomes of it where words of several languages meet in one node?

## Decision drivers

- An application whose locale is set is spoken in it with no line written.
- No word is told to be in the language of another.
- A control keeps one name, whatever its words are in.
- A text in the application's language pays nothing: a page holds a node for every text.
- It works for the names of nodes, which is what a reader moves over, and not only for selectable text.

## Considered options

1. The language of each run of text, as AccessKit's text runs can state it
2. Every text states its language on its node
3. The subtree of a `Localizations` states it once, a text only where its own differs, and a label in
   several languages is read in parts where it has a node of its own
4. As 3, with ranges of a label and their languages in the node (`AttributedString`)

## Decision

Chosen option: 3. AccessKit inherits the language: a node that states none is in that of the nearest node
above that does (`accesskit_consumer`), so what is stated once holds for all beneath.

### §1. A node keeps its author's language apart from that of its words

```rust
// flui_semantics
impl SemanticsConfiguration {
    /// All of the node, and what is beneath it that states no other.
    pub fn set_language(&mut self, language: impl AsRef<str>);
    /// The language the label, hint and value are written in, where they name one.
    pub fn set_words_language(&mut self, language: impl AsRef<str>);
    /// The author's, else that of the words.
    pub fn language(&self) -> Option<&str>;
}
```

Where nodes are merged:

- The author's language of the node that takes the others holds for all it takes. Where the node has no
  role, it is there to say that language: words in another do not go into it and are a node of their own,
  unless they name a control or a `MergeSemantics` takes them. A heading keeps its name whole.
- Otherwise the words of both must be in one language, or the node states none and is spoken in the one
  around it. A label that states none is in the one around it, so it differs from one that states French.
- Words an author gave a language are words in that language to the node that takes them.
- Tags are compared whole but for their case: `fr` and `fr-CA` are two languages, with a voice each.
- Text without a letter or a digit is in no language: a bullet beside a phrase changes nothing, whatever
  style it is in.
- A node that says no words lends no language. One whose author states a language over nodes formed
  beneath it is formed as well, so they inherit it and nothing beside them does. Inside a merge, or where
  its words name a control, it is merged as before, and what is formed beneath inherits from above.
- An annotation that names a control (ADR-0407 §2) states a language for the control's words too, unless
  they have one.

### §2. A label in several languages is read in parts where it has a node

```rust
pub struct SemanticsRegions {
    // before_children, among_children, after_children
    /// Read in place of the object's label where the object is a node of its own.
    pub label_parts: Vec<SemanticsRegion>,
}
```

Whether a label forms a node is known only to the assembly: the same `Text` is a stop of its own on a page
and the name of a button inside one. So the paragraph gives both, its label and the parts of it, and the
assembly takes the label where another node takes the words, and the parts, as nodes beneath, where the
paragraph's own node is formed. The label then leaves that node, so nothing is read twice.

A paragraph cuts its text where the language changes:

- A span in the ambient language is no change, whether it states it or not. A text whose words all state
  the ambient language does say it, as an author's `Semantics` between the two may be in another.
- Signs alone go with the words before them, or after where none are. The full stop behind a phrase is no
  stop of its own.
- A link that has a route is not cut. It has a language where all its words are in one. One without a
  route is read as the text it is.
- Words of a label that are left out of the layout are read, as they are where it is read whole.
- A text already read in parts, for its links, its inline children or, selectable, its accessibility
  overrides, is cut at a change of language too, and such a cut leaves out no word that was read.
  Selectable, a text in several languages is read so always, and each part holds its runs, which inherit
  its language.
- A row of a list that is such a label has its place ("3 of 10") on its first part: a reader passes over the
  paragraph's own node, which says nothing.

### §3. `Localizations` states the locale for what is beneath

`Localizations` puts its subtree under one semantics node with the locale's tag. The node merges nothing
of what is beneath it, as the window's own does not. A `Localizations` inside another states its own, so
fields, labels written by an author and icons' names in it are spoken in it as well as its texts.

It is a box for that, so it goes around a scroll view and not among its slivers, and inside an `Expanded`
or a `Positioned` and not around it. A `BlockSemantics` in it hides nothing outside it.

### Consequences

- Good, because an application is spoken in its language on every platform whose adapter asks for one.
- Good, because a text with no language of its own allocates nothing and states nothing.
- Good, because a name that mixes languages is spoken as before, in the one around it, and not in the
  wrong one of the two.
- Bad, because a phrase makes three stops of one. WCAG 3.1.2 asks for the phrase to be told apart, and no
  platform reads a language for a part of a name through AccessKit.
- Bad, because a phrase inside a button, a heading or a merged row is spoken in the language around it.
- Bad, because every application has one semantics node more, and a control around a `Localizations` is
  not named by what is inside.
- Neutral, because only the adapters for Windows and iOS pass on the language of a node: accesskit_macos
  and accesskit_atspi_common pass on that of text runs, which selectable text and fields have, and
  accesskit_android none
  ([gaps](../gaps.md#locale-edge-layout-direction-per-app-language-system-fonts-and-fallback)).

### Confirmation

- `a_node_has_the_language_all_its_words_are_in`, `an_authors_language_holds_for_all_a_node_takes`,
  `words_in_another_language_stay_out_of_an_authors` and
  `an_annotation_gives_the_control_it_names_its_language` (`crates/flui-semantics/tests/language.rs`) hold
  §1, by an ordinary merge and a forced one.
- `a_label_is_read_in_parts_only_where_it_has_a_node` and
  `the_first_part_has_the_place_of_the_whole_in_its_set` (`crates/flui-rendering/tests/label_parts.rs`) hold
  the choice of §2.
- `crates/flui-widgets/tests/spoken_language.rs` reads the published tree as an adapter does.
  `each_word_is_spoken_in_its_language` and `a_change_of_language_is_told` hold §2 and §3;
  `signs_in_a_language_give_it_to_no_word` and `an_authors_language_holds_for_what_is_beneath` hold §1 on a
  page; `a_selectable_text_is_spoken_in_its_languages`, `a_link_with_a_phrase_in_it_stays_one_link`,
  `a_link_is_apart_only_where_it_leads_somewhere`, `a_text_cut_short_is_spoken_whole`,
  `words_on_a_line_left_out_are_spoken` and `a_row_in_several_languages_keeps_its_place` hold the cuts of §2.

## Pros and cons of the options

### 1. The language of each run of text

- Good, because it cuts no node: a label stays one stop and its runs differ.
- Bad, because only selectable text has runs, and a reader that moves by node reads the node's name.

### 2. Every text states its language on its node

- Good, because no node is added.
- Bad, because every text allocates its rare attributes and its tag, and the names an author writes and
  the values of fields still have none.

### 3. A subtree states it once, a text only its own, a label in parts

- Good, because the common text pays nothing and nothing is told wrong.
- Bad, because the assembly has one more kind of region to know.

### 4. Ranges of a label with their languages

- Good, because the label stays one stop with the phrase in its own voice.
- Bad, because AccessKit has no such ranges, so no adapter could pass them on. Were they to come, a node
  would carry them in place of the parts, and §1 and §3 would stay.

## More information

- Flutter states the locale of a `Localizations` below the application's by a `Semantics` container, and of
  the application's own not at all (`packages/flutter/lib/src/widgets/localizations.dart:727`). A span's
  locale is a `LocaleStringAttribute` over a range of the label
  (`packages/flutter/lib/src/painting/text_span.dart:420`), so option 4 is what an author from there
  expects.
