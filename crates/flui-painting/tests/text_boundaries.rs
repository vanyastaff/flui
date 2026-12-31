//! The grapheme and word boundaries an editor steps through
//! (`flui_painting::text_boundaries`, ADR-0416 §6).

use flui_painting::text_boundaries::{
    grapheme_floor, graphemes, is_grapheme_boundary, line_break_between, next_grapheme_boundary,
    next_lettered_word_end, next_word_start, previous_grapheme_boundary,
    previous_lettered_word_start, previous_word_start, word_segments, word_segments_from,
    word_starts,
};

/// Starting a query at its line, rather than at the text's start,
/// answers what a walk over the whole text answers: every grapheme query
/// at every byte offset, and the word segments from every line, of texts
/// whose lines hold clusters that depend on what precedes them (a CR LF
/// split across the start of a line, regional-indicator pairs, a ZWJ
/// sequence, a combining mark). Fails if a line start is taken somewhere
/// a break is not mandatory, such as between CR and LF.
#[test]
fn a_query_from_its_line_answers_as_the_whole_text_does() {
    let corpus = [
        "ab\r\ncd\n\n\u{1f1fa}\u{1f1f8}\u{1f1eb}\u{1f1f7}\r\n\u{1f468}\u{200d}\u{1f469}",
        "\n\re\u{301}\n x  y\r\n\r\n",
        "\u{915}\u{94d}\u{937}\u{93f}\nfoo bar\u{2019}s 3.14\n",
    ];
    for text in corpus {
        let boundaries: Vec<usize> = graphemes(text)
            .map(|cluster| cluster.start)
            .chain(std::iter::once(text.len()))
            .collect();
        for offset in 0..=text.len() + 1 {
            let clamped = offset.min(text.len());
            let previous = boundaries
                .iter()
                .copied()
                .take_while(|&b| b < clamped)
                .last()
                .unwrap_or(0);
            let next = boundaries
                .iter()
                .copied()
                .find(|&b| b > clamped)
                .unwrap_or(text.len());
            assert_eq!(
                previous_grapheme_boundary(text, offset),
                previous,
                "{text:?} {offset}"
            );
            assert_eq!(
                next_grapheme_boundary(text, offset),
                next,
                "{text:?} {offset}"
            );
            assert_eq!(
                is_grapheme_boundary(text, offset),
                boundaries.contains(&offset),
                "{text:?} {offset}"
            );
            let floor = boundaries
                .iter()
                .copied()
                .take_while(|&b| b <= clamped)
                .last()
                .unwrap_or(0);
            assert_eq!(grapheme_floor(text, offset), floor, "{text:?} {offset}");
        }
        let whole: Vec<_> = word_segments(text).collect();
        for at in 0..=text.len() {
            let from_line: Vec<_> = word_segments_from(text, at).collect();
            assert!(
                whole.ends_with(&from_line),
                "{text:?} from {at}: {from_line:?} is not a tail of {whole:?}"
            );
            let line = text.as_bytes()[..at]
                .iter()
                .rposition(|&byte| byte == b'\n');
            let line = line.map_or(0, |lf| lf + 1);
            assert!(
                from_line.first().is_none_or(|word| word.start == line),
                "{text:?} from {at}: {from_line:?} does not start at its line"
            );
        }
    }
}

/// A word-wise step, forward or back, lands on the nearest of the word
/// starts the text publishes, from every byte offset and across lines: the
/// caret and a screen reader share one notion of a word.
#[test]
fn a_word_step_lands_on_the_nearest_published_word_start() {
    let corpus = [
        "don't stop, café 42",
        "  lead\n\n  \u{1f468}\u{200d}\u{1f469} x\r\n(foo) bar\u{2019}s",
        "",
        "   ",
    ];
    for text in corpus {
        let starts: Vec<usize> = word_starts(text).collect();
        for offset in 0..=text.len() + 1 {
            let clamped = text.ceil_char_boundary(offset.min(text.len()));
            let next = starts
                .iter()
                .copied()
                .find(|&start| start > clamped)
                .unwrap_or(text.len());
            let previous = starts
                .iter()
                .copied()
                .take_while(|&start| start < clamped)
                .last()
                .unwrap_or(0);
            assert_eq!(next_word_start(text, offset), next, "{text:?} {offset}");
            assert_eq!(
                previous_word_start(text, offset),
                previous,
                "{text:?} {offset}"
            );
        }
    }
}

/// A word ends and starts where its letters and digits do: the space and the punctuation around it
/// are passed over, an apostrophe and a decimal point inside it are not its end, and with no word
/// left that way is the text's end.
#[test]
fn a_lettered_word_passes_over_punctuation() {
    let (quoted, russian) = ("(don't) 3.5!", "привет мир");
    for (text, offset, start, end) in [
        ("one, two", 0, 0, 3),
        ("one, two", 1, 0, 3),
        ("one, two", 3, 0, 8),
        ("one, two", 5, 0, 8),
        ("one, two", 8, 5, 8),
        (quoted, 0, 0, 6),
        (quoted, 6, 1, 11),
        (quoted, 11, 8, 12),
        (quoted, 12, 8, 12),
        ("a\n\nb", 1, 0, 4),
        ("a\n\nb", 3, 0, 4),
        (russian, 1, 0, "привет".len()),
        ("...", 2, 0, 3),
        ("ab", 9, 0, 2),
        ("", 0, 0, 0),
    ] {
        assert_eq!(
            next_lettered_word_end(text, offset),
            end,
            "{text:?} {offset}"
        );
        assert_eq!(
            previous_lettered_word_start(text, offset),
            start,
            "{text:?} {offset}"
        );
    }
}

/// A U+FFFC is a character and a word of its own whatever stands beside it. UAX #29 joins a
/// combining mark and a joiner after it to it and a prepended mark before it, so a caret would
/// pass the box it stands for together with an accent, and a backspace would take both.
#[test]
fn an_object_replacement_character_is_a_grapheme_and_a_word_of_its_own() {
    // What stands before the character and after it, with nothing that is a boundary inside.
    let cases = [
        ("a combining mark after it", "a", "\u{301}"),
        ("a joiner after it", "", "\u{200D}"),
        ("a prepended mark before it", "\u{600}", ""),
        ("marks on both sides", "\u{600}", "\u{301}"),
        ("another one after it", "", "\u{FFFC}"),
        ("letters beside it", "a", "b"),
        ("nothing beside it", "", ""),
    ];
    for (name, before, after) in cases {
        for lead in ["", "ab\n", "\u{FFFC}\u{301}x "] {
            let text = format!("{lead}{before}\u{FFFC}{after} end");
            let start = lead.len() + before.len();
            let end = start + "\u{FFFC}".len();
            for boundary in [start, end] {
                assert!(is_grapheme_boundary(&text, boundary), "{name}: {text:?}");
                assert_eq!(grapheme_floor(&text, boundary), boundary, "{name}");
            }
            assert_eq!(next_grapheme_boundary(&text, start), end, "{name}");
            assert_eq!(previous_grapheme_boundary(&text, end), start, "{name}");
            assert!(
                graphemes(&text).any(|cluster| cluster == (start..end)),
                "{name}: {text:?}"
            );
            assert!(
                word_segments(&text).any(|word| (word.start, word.end) == (start, end)),
                "{name}: {text:?}"
            );
            assert!(word_starts(&text).any(|word| word == start), "{name}");
            // What followed it in one segment is a segment of its own.
            if !after.is_empty() {
                let rest = end..end + after.len();
                assert!(
                    graphemes(&text).any(|cluster| cluster == rest),
                    "{name}: {text:?}"
                );
                assert!(
                    word_segments(&text).any(|word| (word.start..word.end) == rest),
                    "{name}: {text:?}"
                );
            }
            // The segments are cut and nothing is lost of them.
            for pieces in [
                graphemes(&text).collect::<Vec<_>>(),
                word_segments(&text)
                    .map(|word| word.start..word.end)
                    .collect(),
            ] {
                let mut at = 0;
                for piece in pieces {
                    assert_eq!(piece.start, at, "{name}: {text:?}");
                    assert!(piece.end > at, "{name}: an empty segment of {text:?}");
                    at = piece.end;
                }
                assert_eq!(at, text.len(), "{name}: {text:?}");
            }
        }
    }
}

/// A line may end on either side of a U+FFFC but where UAX #14 forbids that of an object whose
/// class is a contingent break: a chip keeps the comma after it and the bracket before it.
#[test]
fn a_line_breaks_beside_an_object_replacement_character_as_uax_14_says() {
    const OBJECT: char = '\u{FFFC}';
    for after in [
        ')', ']', '}', '?', '!', '/', ',', '.', ':', ';', ' ', '\u{301}', '"', '\u{A0}', '\u{2060}',
    ] {
        for before in [None, Some('a'), Some(' ')] {
            assert!(
                !line_break_between(before, OBJECT, after),
                "a line ends between the object and {after:?}"
            );
        }
    }
    for before in ['(', '[', '{', '"', '\u{A0}', '\u{2060}'] {
        for first in [None, Some('a'), Some(' ')] {
            assert!(
                !line_break_between(first, before, OBJECT),
                "a line ends between {before:?} and the object"
            );
        }
    }
    for bracket in ['(', '['] {
        assert!(
            !line_break_between(Some(bracket), ' ', OBJECT),
            "a line ends between {bracket:?}, a space and the object"
        );
    }
    for beside in ['a', '\u{430}', '7', '-', '\u{4E2D}', OBJECT] {
        assert!(
            line_break_between(None, OBJECT, beside),
            "no line ends between the object and {beside:?}"
        );
        assert!(
            line_break_between(Some(' '), beside, OBJECT),
            "no line ends between {beside:?} and the object"
        );
    }
    assert!(line_break_between(Some('a'), ' ', OBJECT));
    // Nothing breaks after an opening quotation mark that starts the text, space or no space.
    for quote in ['\u{AB}', '\u{201C}', '\u{2018}'] {
        assert!(
            !line_break_between(Some(quote), ' ', OBJECT),
            "a line ends between {quote:?}, a space and the object"
        );
    }
}

/// The words of a script written without spaces are its dictionary's: what a double tap selects
/// and a word step passes. Fails if the segmenter is made without the dictionary.
#[test]
fn a_dictionary_tells_the_words_of_a_script_without_spaces() {
    let cases: [(&str, &[&str]); 8] = [
        // "hello" and the polite particle, "glad", "welcome".
        ("Thai", &["สวัสดี", "ครับ", "ยินดี", "ต้อนรับ"]),
        ("Lao", &["ພາສາ", "ລາວ"]),
        ("Khmer", &["ខ្ញុំ", "ចង់ទៅ", "ផ្សារ"]),
        ("Burmese", &["မြန်မာ", "စာ"]),
        ("Chinese", &["中文", "文本", "测试"]),
        ("Japanese", &["東京", "に", "行き", "ます"]),
        // ICU4X ends a word before each of these marks.
        ("a voiced sound mark", &["か\u{3099}", "くせ", "い"]),
        ("a variation selector", &["葛\u{E0100}", "城市"]),
    ];
    for (name, words) in cases {
        let text = words.concat();
        let found: Vec<&str> = word_segments(&text)
            .map(|word| &text[word.start..word.end])
            .collect();
        assert_eq!(found, words, "{name}");
    }
}

/// A character of a script no dictionary of this build tells the words of is a word with its marks,
/// and not a part of one as long as the run (UAX #29, WB999). Fails if ICU4X's segments are taken
/// as they come.
#[test]
fn a_script_with_no_dictionary_has_a_word_for_each_character() {
    // Lanna, which ICU4X has no dictionary for: a letter with a vowel sign, and two letters.
    let run = ["\u{1A20}\u{1A6E}", "\u{1A21}", "\u{1A22}"];
    let text = format!("a {} b", run.concat());
    let found: Vec<&str> = word_segments(&text)
        .map(|word| &text[word.start..word.end])
        .collect();
    assert_eq!(found, ["a", " ", run[0], run[1], run[2], " ", "b"]);
    assert_eq!(next_word_start(&text, 2), 2 + run[0].len());
    assert_eq!(previous_word_start(&text, 2 + run[0].len()), 2);
}
