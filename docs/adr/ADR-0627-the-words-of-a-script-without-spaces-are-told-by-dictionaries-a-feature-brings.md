# ADR-0627: The words of a script without spaces are told by dictionaries a feature brings

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-31
- **Supersedes:** [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md)
  §6 only (its last sentence: no dictionary is built, and a word of Chinese or Thai is a character);
  [ADR-0491](ADR-0491-the-lines-of-a-paragraph-at-a-width-are-added-up-from-its-shaping-and-placed-when-something-reads-them.md)
  §1 only (no table of line ends for such a script)
- **Related:** [ADR-0618](ADR-0618-the-meshes-draco-packed-are-read-by-a-library-a-feature-brings.md) (what an
  application pays for a decoder it does not use)
- **Sources:** `parley_engine` 0.14.0 `src/analysis.rs`; `icu_segmenter` 2.4.0 and `icu_segmenter_data` 2.4.0

## Context and problem statement

Thai, Lao, Khmer and Burmese set no space between words, and a line of them may end between two words alone. Where
those are is in no rule of Unicode: a dictionary says. FLUI had none, so a phrase of Thai was one word: it wrapped
only where it was cut, inside a word, and its narrowest width was all of it. Lines of Chinese and Japanese end
between any two ideographs by rule, and there a dictionary tells the word a double tap selects.

ICU4X, which Parley and FLUI segment with, has the dictionaries, and they are megabytes. Without one it gives a run
of such characters as one word, so a double tap on a sentence of Chinese selected the sentence. How does an
application get the dictionaries, and what does one pay that needs none?

## Decision drivers

- An application pays in its binary for what it uses.
- The line Parley breaks and the line FLUI adds up agree, and so do the word selected and the step of a caret.
- The same text breaks alike on every host.
- The words are asked for in plain functions over a text (`text_boundaries`), far from any context.

## Considered options

1. The dictionaries compiled in, behind two features of `flui-painting`, off by default.
2. The feature `complex-scripts` of Parley, which compiles all of them in.
3. A dictionary the application loads at run time and hands to the `FontCollection`.
4. The word breakers of each host: `CFStringTokenizer`, `icu.dll` on Windows, `Intl.Segmenter` in a browser.
5. The neural models (LSTM) ICU4X has for Thai, Lao, Khmer and Burmese.

## Decision

Chosen: option 1.

### §1. Two features

| Feature | Scripts | What it changes | Added to a release binary, x86-64 Linux |
|---|---|---|---|
| `southeast-asian-words` | Thai, Lao, Khmer, Burmese | where a line ends, a word selected, a step by word | 1.05 MB, 0.64 MB packed by gzip |
| `chinese-japanese-words` | Chinese, Japanese | a word selected, a step by word | 2.01 MB, 1.56 MB packed |

`flui` and `flui-sdk` have them under the same names. They are apart because an application in Thai has no use for the
larger one.

### §2. One source of dictionaries

`text_boundaries::Dictionaries` answers ICU4X for the dictionaries it is told to give and refuses the others as
unknown. The word segmenter of `text_boundaries` has all of this build. Parley and the line segmenter have those that
say where a line may end, so not the one of Chinese and Japanese: it changes no line, and Parley would use it only
for the word flags of its clusters, which FLUI does not read, at twice the time of its analysis (29 µs to 53 µs for
400 ideographs). Those flags tell no word of a script whose dictionary Parley was not given.

Parley is given them for every text with a character of Thai, Lao, Khmer, Burmese or another script whose lines a
dictionary tells, in place of its own, which any
crate of an application may turn on. So FLUI knows where its lines may end, and a paragraph of Thai has a table of
its line ends as any other (ADR-0491).

### §3. Without a dictionary a word is a character

A character whose words this build has no dictionary for is a word segment with its marks, as UAX #29 says (WB999).
That holds for the scripts ICU4X has no dictionary for at all, as Lanna. With a dictionary or without, a word segment
ends at no place inside a grapheme: ICU4X ends one between a kana and its voiced sound mark, or between an ideograph
and its variation selector, and that end is left out.

### Consequences

- Good, because an application without the features has none of the data, and one with them writes no line of code.
- Good, because a feature reaches every place that asks for a word, where a value would have to be handed to each.
- Bad, because an application has to know of the feature: without it only ICU4X says so, by a line on the error stream
  of a debug build.
- Bad, because a web page carries the dictionary in its module and cannot fetch it when Thai first appears.
- Bad, because ICU4X 2.4.0 leaves the Lao letter RO (U+0EA3) out of its table of scripts, so a line may end on each
  side of it, and it is a word of its own.
- Bad, because the constructors a dictionary is given through may change in a minor version of ICU4X. The version is
  held to `~2.4.0`, as Parley holds it.

### Confirmation

- `text_boundaries`: `a_dictionary_tells_the_words_of_a_script_without_spaces`,
  `a_script_with_no_dictionary_has_a_word_for_each_character`.
- `dictionary_lines`: `a_line_of_thai_ends_where_a_word_does` and `the_lines_of_thai_are_added_up`, at 61 widths each.
- `text_boundaries::words`: `without_a_dictionary_each_character_is_a_word`, which holds what an application without
  the features gets, since the tests of `flui-painting` turn them on.

## Pros and cons of the options

### Option 2: `complex-scripts`

- Good, because it is one line, which Parley recommends.
- Bad, because it is all 3.1 MB for an application that needs a third of it, and any crate of the graph turns it on
  for Parley alone, so that FLUI's own segmenters disagree with the lines they add up.

### Option 3: loaded at run time

- Good, because a web page would pay for Thai when it shows Thai.
- Bad, because each text laid out before the dictionary came is laid out again, and the functions of
  `text_boundaries` would take the dictionary as an argument through every field, selection and semantics node.
  `Dictionaries` is the one place that would change if the web asks for it.

### Option 4: the host's word breaker

- Good, because it costs no bytes.
- Bad, because a text breaks differently on each host, and Linux has none every system carries.
- Bad, because Parley takes dictionaries, not words, so its lines would need another way in.

### Option 5: the neural models

- Good, because their data is smaller: 0.9 MB of generated source for 2.9 MB of the dictionaries of the same scripts.
- Bad, because Parley 0.14 takes dictionaries alone from its caller, so its lines would end elsewhere than FLUI's
  words, and there is none for Chinese and Japanese.
