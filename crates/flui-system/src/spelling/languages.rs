//! What several languages say together, where each has a checker of its own.

#[cfg(any(windows, target_os = "ios", test))]
use std::ops::Range;

/// The words that a language which has their letters refuses, and that no other such language
/// takes. `refused` has what each language refuses of one text, in order; `speaks` tells
/// whether a language, by its place there, has the letters of a word.
#[cfg(any(windows, target_os = "ios", test))]
pub(super) fn refused_by_all(
    refused: &[Vec<Range<usize>>],
    speaks: impl Fn(usize, &Range<usize>) -> bool,
) -> Vec<Range<usize>> {
    // Languages part a text alike but for an apostrophe or a hyphen: a word that another finds
    // a mistake in is refused by it.
    let refuses = |language: usize, word: &Range<usize>| {
        let words: &[Range<usize>] = &refused[language];
        let next = words.partition_point(|other| other.end <= word.start);
        words.get(next).is_some_and(|other| other.start < word.end)
    };
    let mut wrong: Vec<Range<usize>> = Vec::new();
    for (language, words) in refused.iter().enumerate() {
        for word in words.iter().filter(|word| speaks(language, word)) {
            let taken = (0..refused.len())
                .any(|other| other != language && !refuses(other, word) && speaks(other, word));
            if !taken {
                wrong.push(word.clone());
            }
        }
    }
    wrong
}

/// The first of each of `lists`, then the second of each, and so on.
pub(super) fn in_turn(lists: Vec<Vec<String>>) -> Vec<String> {
    let mut lists: Vec<_> = lists.into_iter().map(Vec::into_iter).collect();
    let mut all = Vec::new();
    loop {
        let before = all.len();
        all.extend(lists.iter_mut().filter_map(Iterator::next));
        if all.len() == before {
            return all;
        }
    }
}

/// Which of the `known` languages the user's `preferred` ones are, in the user's order and each
/// once. A language of another country is taken where the user's own is not there.
#[cfg(any(target_os = "ios", test))]
pub(super) fn the_users<'a>(preferred: &[String], known: &'a [String]) -> Vec<&'a str> {
    let parts =
        |tag: &str| -> Vec<String> { tag.split(['-', '_']).map(str::to_ascii_lowercase).collect() };
    let mut found: Vec<&str> = Vec::new();
    for wanted in preferred {
        let wanted = parts(wanted);
        let alike = |tag: &str| {
            let tag = parts(tag);
            (tag[0] == wanted[0])
                .then(|| tag[1..].iter().filter(|part| wanted.contains(part)).count())
        };
        // The first of the nearest: `max_by_key` would take the last.
        let nearest = known
            .iter()
            .rev()
            .filter_map(|tag| Some((alike(tag)?, tag)))
            .max_by_key(|&(alike, _)| alike);
        if let Some((_, tag)) = nearest
            && !found.contains(&tag.as_str())
        {
            found.push(tag);
        }
    }
    found
}

#[cfg(test)]
#[expect(
    clippy::single_range_in_vec_init,
    reason = "a list of one word is one range"
)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_wrong_where_no_language_that_has_its_letters_takes_it() {
        // "hello" "привет" "hallo" "превет", a letter a place.
        let text = [0..5, 6..12, 13..18, 19..25];
        let latin = |word: &Range<usize>| *word == text[0] || *word == text[2];
        let [_, right_russian, wrong_english, wrong_russian] = text.clone();
        // An English checker that refuses every Cyrillic word, and one of Russian that takes
        // every Latin one.
        let english = vec![right_russian, wrong_english.clone(), wrong_russian.clone()];
        let russian = vec![wrong_russian.clone()];
        let speaks = |language: usize, word: &Range<usize>| (language == 0) == latin(word);
        assert_eq!(
            refused_by_all(&[english, russian], speaks),
            [wrong_english, wrong_russian]
        );
    }

    #[test]
    fn languages_of_one_alphabet_vouch_for_each_other() {
        // The second parts the word at its apostrophe and refuses the end.
        let first = vec![0..3, 4..10];
        assert_eq!(
            refused_by_all(&[first.clone(), vec![8..10]], |_, _| true),
            [4..10, 8..10]
        );
        assert_eq!(refused_by_all(&[first, vec![]], |_, _| true), []);
        assert_eq!(refused_by_all(&[], |_, _| true), []);
    }

    #[test]
    fn the_users_languages_are_the_nearest_the_system_has() {
        let tags = |tags: &[&str]| -> Vec<String> { tags.iter().map(|&t| t.into()).collect() };
        let known = tags(&["de_DE", "en_US", "en_GB", "pt_BR", "ru_RU"]);
        let users = tags(&["ru-US", "en-GB", "en-AU", "ja-JP", "pt-Latn-BR", "en-GB"]);
        assert_eq!(
            the_users(&users, &known),
            ["ru_RU", "en_GB", "en_US", "pt_BR"]
        );
    }

    #[test]
    fn lists_are_joined_in_turn() {
        let lists = vec![
            vec!["a".into(), "b".into(), "c".into()],
            vec![],
            vec!["x".into()],
        ];
        assert_eq!(in_turn(lists), ["a", "x", "b", "c"]);
    }
}
