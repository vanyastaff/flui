# ADR-0631: A word is parted by the patterns of its language, and Korean breaks between words, where a text asks

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-31
- **Related:** [ADR-0627](ADR-0627-the-words-of-a-script-without-spaces-are-told-by-dictionaries-a-feature-brings.md)
  (data of a language behind a feature); [ADR-0491](ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md)
  (the table of line ends, which reads the same places);
  [ADR-0574](ADR-0574-a-text-names-its-language-and-the-language-picks-its-glyph-forms-and-its-han-faces.md)
  (the language of a text)
- **Sources:** `parley_engine` 0.14.0; `icu_segmenter` 2.4.0; `hypher` 0.1.8; UAX #14 (LB27, LB30); CSS Text 3
  (`word-break`, `hyphens`)

## Context and problem statement

A line of FLUI ends where UAX #14 lets it. Two kinds of text need another rule. A long word of German or Finnish in a
narrow column leaves the line before it half empty, or is cut between two letters with nothing to show it; only a soft
hyphen its author had written helped. A line of Korean ends between any two syllables, while its words are parted by
spaces, and headings, buttons and labels in Korean are mostly set so that a word stays whole.

Which rules does FLUI offer, who holds the data they need, and how do the text, its offsets and its carets stay what
they are?

## Decision drivers

- An offset into the text is a caret, a selection, a link and a semantics range. A rule for line ends changes none.
- Parley breaks a line, and FLUI adds the same line up without it (ADR-0491): both read one list of places.
- An application in Korean, Japanese and Chinese asks once, for all of its texts.
- The same text breaks alike on every host.
- A text that asks for nothing pays nothing.

## Considered options

1. A list of the places that differ from UAX #14, found at shaping from patterns compiled in, and told to Parley.
2. Soft hyphens (U+00AD) written into the text at those places, with a map between its offsets and the ones of the author.
3. The hyphenator of each host: `CFStringGetHyphenationLocationBeforeIndex` on Apple's systems, `minikin` on Android,
   the browser's on the web.
4. For Korean, `word-break: keep-all` of CSS alone.

## Decision

Chosen: option 1.

### §1. One list of places

`parley_text::breaks::Breaks` is found once where a text is shaped and kept with the shaping. It holds the places
where a line may end though UAX #14 forbids it, with a hyphen (`Hyphen`) or with nothing (`Unmarked`), and those where it may not though UAX #14
allows it (`Kept`). The text itself is not changed, so no offset is.

Parley has `set_line_break_override`, a function of the two characters beside a place and not of where it is. It is
called once for each pair of neighbours, in order, but for those a hard break is one of, so `BreakHints` counts the pairs.
The table of line ends, the hyphen a line shows and the least width of a text read `Breaks::places`.

### §2. `WordBreak`

| Value | A line may end |
|---|---|
| `Normal`, the default | as UAX #14 says, between any two syllables of Korean too |
| `KeepHangul` | not inside a word of Korean; Chinese and Japanese as under `Normal` |
| `KeepAll` | not between two letters of any script: `word-break: keep-all` of CSS |

CSS has the first and the last. Chinese and Japanese have no spaces, so under the last a sentence of them is one word,
and an application in the three languages would have to choose by language for each text. `KeepHangul` can stand around
all of it. Apple's text system has the same rule as `NSLineBreakStrategyHangulWordPriority`.

Hangul is taken for the letters of an alphabet, as LB27 of UAX #14 has it for Korean broken at its spaces. So a bracket
and a particle stay with their word, those of East Asian width too: `K팝(대중음악)을` and `《기생충》은` are one word each,
where the `keep-all` of ICU4X lets a line end before and after the brackets. After `!` and `?` a line may end: the next
sentence often follows without a space.

A word wider than its line is cut under each of them.

### §3. `Hyphens::Auto`

A word is parted by the patterns of its language, that of its span, else of the text's style, else of the text. Under
`Manual` a line ends at a soft hyphen alone, and under `Hidden` it shows none.

The patterns are Liang's, those of TeX, which `hypher` holds as automata a word is looked up in without loading
anything. They are compiled in by a feature, both off by default:

| Feature | Languages | Added to a release binary, x86-64 Linux |
|---|---|---|
| `english-hyphenation` | English | 36 KB, 27 KB packed by gzip |
| `hyphenation` | 48, English among them | 1.18 MB, 0.85 MB packed |

An application of a few languages takes the first and turns on their features of `hypher` in its own manifest. Without a
feature, or for a language without patterns, `Auto` is `Manual`.

A word stays whole where parting it misleads or its author had a say: one under five letters, in a camel-case name,
beside a digit, with a soft hyphen, U+200B or U+2060 of its own, with an accent written apart from its letter
(U+0301; no pattern has one), and each part of an address (`https://…`, `a.b@c`,
`path/to/file`, `snake_case`).

A word is letters of one script, and where UAX #14 lets a line end already, as in `한국company`, no hyphen is shown. The scripts of
India part a word with nothing to show it, as `hypher` says of its language, and so does a line of them.

### §4. The hyphen

It is the one of the face at the end of the line, U+2010 or else `-`, drawn past the last letter without a glyph of its
own in the shaping. The line is as wide as with it, for the break, the alignment and the least width, and a break whose
hyphen leaves the box is not taken. A caret after the last letter stands past the hyphen, as past a written one, and a
point on the hyphen is past the letter. It is no part of the text: it is neither copied nor read out.

### §5. Said once

`DefaultTextBreaks` gives both to every `Text` below that names none. It is apart from `DefaultTextStyle` and
`DefaultTextLimits`, which the components of a catalog insert for their own texts: either would end the rule at the first
card.

### Consequences

- Good, because selection, links, search and semantics know nothing of a parted word.
- Good, because a text that asks for neither holds one empty pointer more (8 bytes) and does no work.
- Bad, because a text parted by `Auto` is broken by Parley at each width that moves its lines: the table of line ends
  leaves out a line that shows a hyphen, as it did for a soft one ([gaps](../gaps.md)). A paragraph of 2 900 letters takes
  0.62 ms a width in place of 0.04, and 1.5 ms to lay out first in place of 0.55 (x86-64, optimized tests).
- Bad, because the letters beside a break stay as they were shaped: a spelling that changes there (Hungarian `ssz`, old
  German `ck`) is not made, and the hyphen Czech and Polish repeat on the next line is not either.
- Bad, because nothing limits how many lines in a row end with a hyphen, and a balanced text may part a word to even its
  lines.
- Neutral, because the order Parley asks in is what its source does and no promise: the tests over hard breaks, boxes
  and CR LF fail if a version asks otherwise.

### Confirmation

- `hyphenation`: `a_parted_word_shows_the_hyphen_it_would_have_written` holds a parted text to the one with its hyphens
  written, glyph for glyph, over widths and alignments; `a_dragged_text_is_parted_as_a_fresh_one`;
  `a_word_is_parted_by_its_language`; `a_word_is_parted_beside_a_box`;
  `a_word_beside_another_script_is_parted_alone`; `a_word_of_an_indian_script_is_parted_without_a_hyphen`.
- `word_break`: `a_line_of_korean_ends_between_words`,
  `chinese_and_japanese_break_between_ideographs_where_hangul_is_kept`, `korean_is_kept_past_hard_breaks_and_a_box`.
- `parley_text::breaks::hyphenation`: `an_address_a_name_and_a_word_its_author_parted_stay_whole`.
- flui-widgets: `a_text_breaks_its_words_as_the_breaks_around_it_say`.

## Pros and cons of the options

### 1. A list of places

- Good, because it is one structure for hyphens, for Korean and for a rule to come.
- Bad, because it stands on the order of Parley's calls.

### 2. Soft hyphens written in

- Good, because Parley and FLUI knew already what a soft hyphen is.
- Bad, because every offset in and out of a paragraph goes through a map, and a ligature or a kerned pair across each
  possible break is lost on every line, also where no line ends.

### 3. The host's hyphenator

- Good, because it costs no bytes.
- Bad, because Windows and Linux have none every system carries, a browser gives a page no access to its own, and a
  text breaks differently on each host.

### 4. `keep-all` alone

- Good, because it is the one name CSS has.
- Bad, because it asks an application to tell Korean from Japanese for every text.
