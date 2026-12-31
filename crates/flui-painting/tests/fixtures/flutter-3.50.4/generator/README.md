# Flutter's text corpus

`test/text_corpus_test.dart` lays out each text of `../texts.json` in Flutter, set in the Roboto this
crate bundles, and writes Flutter's answers to `../text_lines.json`:

- `cut`: whether lines were left out; `widest`: the width of the text on one line;
- `lines`: the left edge and the width of each line, and whether it ends at a hard break;
- `carets`: the line and the x of the caret at each UTF-16 offset;
- `points`: a line, an x on it, and the UTF-16 offset Flutter finds there.

`every_text_of_the_corpus_breaks_and_stands_as_in_flutter` holds FLUI to them. How to get the Flutter
the cases name, and what a new release of it asks for, is in the
[layout corpus](../../../../../flui-objects/tests/fixtures/flutter-3.50.4/generator/README.md). Run it
from this directory with `flutter test`.
