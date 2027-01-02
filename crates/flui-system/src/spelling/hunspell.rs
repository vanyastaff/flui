//! The dictionaries of Hunspell that a Linux desktop has on its disk, and the words the user
//! taught Enchant, which GNOME's applications share (ADR-0566 §6).
//!
//! No system calls beyond files: the languages, the folders and the user's list are given.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

use flui_foundation::panic::{catch, discard_payload};
use icu_segmenter::WordSegmenter;
use icu_segmenter::options::WordBreakInvariantOptions;

use super::languages::in_turn;

/// The most bytes of a dictionary that are read: the largest of a distribution, of an
/// agglutinating language, has 20 MB.
const LARGEST: u64 = 64 << 20;

/// The most bytes of the user's own list that are read.
const LARGEST_LIST: u64 = 4 << 20;

/// Where the dictionaries and the user's own words are.
#[derive(Clone, Debug, Default)]
pub(crate) struct Places {
    /// The folders of dictionaries, the user's first.
    pub(crate) folders: Vec<PathBuf>,
    /// The folder of the user's own lists, one per language.
    pub(crate) lists: Option<PathBuf>,
}

/// The dictionaries of the user's languages, and the user's own words.
pub(crate) struct Dictionaries {
    languages: Vec<Language>,
    taught: BTreeSet<String>,
    /// The list a word the user teaches goes to.
    list: Option<PathBuf>,
}

struct LetterSet {
    /// Bitset for `U+0000..=U+00FF` (ASCII and Latin-1).
    latin1: [u64; 4],
    /// Sorted unique alphabetic codepoints above `U+00FF`.
    rest: Box<[char]>,
}

impl LetterSet {
    fn from_set(set: BTreeSet<char>) -> Self {
        let mut latin1 = [0_u64; 4];
        let mut rest = Vec::new();
        for ch in set {
            let code = u32::from(ch);
            if code < 256 {
                latin1[(code / 64) as usize] |= 1_u64 << (code % 64);
            } else {
                rest.push(ch);
            }
        }
        Self {
            latin1,
            rest: rest.into_boxed_slice(),
        }
    }

    fn contains(&self, ch: char) -> bool {
        let code = u32::from(ch);
        if code < 256 {
            (self.latin1[(code / 64) as usize] & (1_u64 << (code % 64))) != 0
        } else {
            self.rest.binary_search(&ch).is_ok()
        }
    }
}

struct Language {
    words: spellbook::Dictionary,
    /// The letters its words are written in: it says nothing of a word that has another.
    letters: LetterSet,
}

impl Dictionaries {
    /// Reads the dictionaries of `languages` (`en_US`, `ru`), the user's first one first. A
    /// language that has none of its own region takes that of another; one that has none, or
    /// one that cannot be read, is left out.
    pub(crate) fn open(languages: &[String], places: &Places) -> Self {
        let mut read: Vec<PathBuf> = Vec::new();
        let mut opened = Vec::new();
        for (at, language) in languages.iter().enumerate() {
            // `en_GB:en` is one language: the second would bring the words of any region.
            let of_a_region = |earlier: &String| {
                earlier
                    .strip_prefix(language.as_str())
                    .is_some_and(|region| region.starts_with('_'))
            };
            if languages[..at].iter().any(of_a_region) {
                continue;
            }
            let Some(path) = find(language, &places.folders) else {
                continue;
            };
            // Regions are often links to one file, whose rules may stand beside the link alone.
            let file = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if read.contains(&file) {
                continue;
            }
            read.push(file);
            // One the reader does not bear is left out alone: the others are good.
            match catch(|| Language::read(&path)) {
                Ok(Ok(language)) => opened.push(language),
                Ok(Err(error)) => {
                    tracing::warn!(dictionary = %path.display(), %error, "a dictionary is left out");
                }
                Err(panic) => {
                    let at = panic.location();
                    tracing::error!(dictionary = %path.display(), ?at, "reading a dictionary panicked");
                    discard_payload(panic.into_payload());
                }
            }
        }
        let list_of = |language: &String| {
            let folder = places.lists.as_ref()?;
            Some(folder.join(format!("{language}.dic")))
        };
        let taught = languages.iter().filter_map(list_of);
        Self {
            languages: opened,
            taught: taught.flat_map(|list| words_of(&list)).collect(),
            list: languages.first().and_then(list_of),
        }
    }

    /// The words of `text` that no language knows and one could.
    pub(crate) fn misspelled(&self, text: &str) -> Vec<Range<usize>> {
        words(text)
            .filter(|word| !self.knows(&text[word.clone()]))
            .collect()
    }

    fn knows(&self, word: &str) -> bool {
        // Dictionaries spell the apostrophe as a typewriter does, and leave out a soft hyphen.
        let word = plain(word);
        let mut concerned = self
            .languages
            .iter()
            .filter(|language| language.speaks(&word))
            .peekable();
        concerned.peek().is_none()
            || concerned.any(|language| language.words.check(&word))
            || (!self.taught.is_empty()
                && (self.taught.contains(word.as_ref())
                    || self.taught.contains(&word.to_lowercase())))
    }

    /// What else `word` may have been: the best of each language in turn.
    pub(crate) fn suggest(&self, word: &str) -> Vec<String> {
        let plain = plain(word);
        let curly = word.contains('\u{2019}');
        let concerned = self
            .languages
            .iter()
            .filter(|language| language.speaks(&plain));
        let lists = concerned.map(|language| {
            let mut found = Vec::new();
            language.words.suggest(&plain, &mut found);
            found
        });
        let mut suggested = in_turn(lists.collect());
        if curly {
            for word in &mut suggested {
                *word = word.replace('\'', "\u{2019}");
            }
        }
        suggested
    }

    /// Adds `word` to the list of the user's first language.
    pub(crate) fn learn(&mut self, word: &str) -> io::Result<()> {
        let word = plain(word).into_owned();
        // A line is a word, and one that begins with `#` is a remark.
        if word.is_empty() || word.contains(char::is_control) || word.starts_with('#') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let known = !self.taught.insert(word.clone());
        match &self.list {
            Some(list) if !known => append(list, &word),
            _ => Ok(()),
        }
    }
}

impl Language {
    fn speaks(&self, word: &str) -> bool {
        word.chars()
            .filter(|c| c.is_alphabetic())
            .all(|c| self.letters.contains(c))
    }

    fn read(dictionary: &Path) -> io::Result<Self> {
        let rules = read(&dictionary.with_extension("aff"), LARGEST)?;
        let stems = read(dictionary, LARGEST)?;
        let encoding = encoding(&rules);
        let (rules, stems) = (decoded(rules, encoding), decoded(stems, encoding));
        let words = spellbook::Dictionary::new(&rules, &stems)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))?;
        let mut letters = BTreeSet::new();
        for line in stems.lines().skip(1) {
            let stem = line.split(['/', '\t', ' ']).next().unwrap_or_default();
            letters.extend(stem.chars().filter(|c| c.is_alphabetic()));
        }
        let capitals: Vec<char> = letters.iter().flat_map(|c| c.to_uppercase()).collect();
        letters.extend(capitals);
        Ok(Self {
            words,
            letters: LetterSet::from_set(letters),
        })
    }
}

/// The dictionary of `language` in the first of `folders` that has it: the one of its region,
/// then the one of no region, then that of the first other region by name.
fn find(language: &str, folders: &[PathBuf]) -> Option<PathBuf> {
    let (bare, _) = language.split_once('_').unwrap_or((language, ""));
    let has_rules = |path: &PathBuf| path.with_extension("aff").is_file() && path.is_file();
    let named = |name: &str| {
        let mut paths = folders
            .iter()
            .map(|folder| folder.join(format!("{name}.dic")));
        paths.find(has_rules)
    };
    named(language).or_else(|| named(bare)).or_else(|| {
        folders.iter().find_map(|folder| {
            let entries = fs::read_dir(folder).ok()?;
            let of_language = |path: &PathBuf| {
                path.extension().is_some_and(|extension| extension == "dic")
                    && path
                        .file_stem()
                        .and_then(|stem| stem.to_str()?.strip_prefix(bare))
                        .is_some_and(|region| region.starts_with(['_', '-']))
            };
            entries
                .filter_map(|entry| Some(entry.ok()?.path()))
                .filter(|path| of_language(path) && has_rules(path))
                .min()
        })
    })
}

fn read(path: &Path, largest: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let file = fs::File::open(path)?;
    let read = file.take(largest + 1).read_to_end(&mut bytes)?;
    if read as u64 > largest {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

/// The encoding that `rules` name on their `SET` line, Latin-1 where they name none.
fn encoding(rules: &[u8]) -> &'static encoding_rs::Encoding {
    let named = rules.split(|&byte| byte == b'\n').find_map(|line| {
        let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        let name = line.strip_prefix(b"SET")?;
        name.first()?
            .is_ascii_whitespace()
            .then_some(name.trim_ascii())
    });
    let named = named.unwrap_or(b"ISO8859-1");
    // Hunspell's names for what others call `ISO-8859-x` and `windows-x`.
    let name = String::from_utf8_lossy(named).to_ascii_lowercase();
    let name = name.replace("iso8859", "iso-8859");
    let name = name.strip_prefix("microsoft-").unwrap_or(&name);
    encoding_rs::Encoding::for_label(name.as_bytes()).unwrap_or(encoding_rs::UTF_8)
}

fn decoded(bytes: Vec<u8>, encoding: &'static encoding_rs::Encoding) -> String {
    match String::from_utf8(bytes) {
        Ok(mut text) if encoding == encoding_rs::UTF_8 || text.is_ascii() => {
            if text.starts_with('\u{feff}') {
                let trimmed_len = text.len() - text.trim_start_matches('\u{feff}').len();
                text.drain(..trimmed_len);
            }
            text
        }
        Ok(text) => encoding.decode(text.as_bytes()).0.into_owned(),
        Err(error) => encoding.decode(error.as_bytes()).0.into_owned(),
    }
}

/// The words of `text`, as UAX #29 parts it. A name of a program, a file or a computer, with its
/// underscores, dots or colons, is no word, and a script that writes no spaces has none that
/// can be told without its dictionary.
fn words(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let segmenter =
        const { WordSegmenter::new_for_non_complex_scripts(WordBreakInvariantOptions::default()) };
    let mut start = 0;
    segmenter
        .segment_str(text)
        .iter_with_word_type()
        .filter_map(move |(end, kind)| {
            let word = std::mem::replace(&mut start, end)..end;
            let letters = &text[word.clone()];
            let is_word = kind.is_word_like()
                && !letters.contains(['_', '.', ':'])
                && !letters.contains(writes_no_spaces);
            is_word.then_some(word)
        })
}

/// Whether `c` is of Thai, Lao, Burmese or Khmer.
fn writes_no_spaces(c: char) -> bool {
    matches!(c, '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}')
}

/// `word` as a dictionary spells it, borrowing directly when no soft hyphen or curly apostrophe
/// is present.
fn plain(word: &str) -> Cow<'_, str> {
    if !word.contains(['\u{ad}', '\u{2019}']) {
        return Cow::Borrowed(word);
    }
    let kept = word.chars().filter(|&c| c != '\u{ad}');
    Cow::Owned(
        kept.map(|c| if c == '\u{2019}' { '\'' } else { c })
            .collect(),
    )
}

/// The words of a list of Enchant: one a line, `#` before a remark.
fn words_of(list: &Path) -> Vec<String> {
    // Most users have taught nothing: no file.
    let Ok(bytes) = read(list, LARGEST_LIST) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// Puts `word` on a line of its own at the end of `list`, under the lock Enchant takes.
fn append(list: &Path, word: &str) -> io::Result<()> {
    if let Some(folder) = list.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut file = fs::OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .open(list)?;
    file.lock()?;
    let mut line = String::new();
    if file.seek(SeekFrom::End(0))? > 0 {
        let mut last = [0];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            line.push('\n');
        }
    }
    line.push_str(word);
    line.push('\n');
    file.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of the test's own, removed with it.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("flui-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("a folder for the test");
            Self(path)
        }

        /// A dictionary of `words` with no rules, in `encoding`, which has every letter of its
        /// language, as a real one does.
        fn dictionary(&self, name: &str, encoding: &str, words: &[&str]) {
            let letters = match &name[..2] {
                "en" => "abcdefghijklmnopqrstuvwxyz",
                "de" => "abcdefghijklmnopqrstuvwxyzäöüß",
                "ru" => "абвгдеёжзийклмнопрстуфхцчшщъыьэюя",
                _ => "",
            };
            let stems = format!("{}\n{letters}\n{}\n", words.len() + 1, words.join("\n"));
            let label = encoding_rs::Encoding::for_label(encoding.as_bytes()).expect("a label");
            self.write(
                &format!("{name}.aff"),
                format!("SET {encoding}\n").as_bytes(),
            );
            self.write(&format!("{name}.dic"), &label.encode(&stems).0);
        }

        fn write(&self, name: &str, bytes: &[u8]) {
            fs::write(self.0.join(name), bytes).expect("a file of the test");
        }

        fn places(&self) -> Places {
            Places {
                folders: vec![self.0.clone()],
                lists: Some(self.0.join("lists")),
            }
        }

        fn open(&self, languages: &[&str]) -> Dictionaries {
            let languages: Vec<String> = languages.iter().map(|&name| name.to_owned()).collect();
            Dictionaries::open(&languages, &self.places())
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn marked<'a>(dictionaries: &Dictionaries, text: &'a str) -> Vec<&'a str> {
        let words = dictionaries.misspelled(text);
        words.into_iter().map(|word| &text[word]).collect()
    }

    #[test]
    fn a_word_is_wrong_where_every_language_that_has_its_letters_refuses_it() {
        let folder = Folder::new("two-languages");
        folder.dictionary("en_US", "UTF-8", &["one", "don't", "naïve"]);
        folder.dictionary("ru_RU", "koi8-r", &["один", "дом"]);
        let both = folder.open(&["ru_RU", "en_US"]);
        assert_eq!(marked(&both, "One один odin, адин naïve"), ["odin", "адин"]);
        let russian = folder.open(&["ru"]);
        assert_eq!(
            marked(&russian, "one odin адин 你好 ОДИН АДИН"),
            ["адин", "АДИН"]
        );
        assert_eq!(folder.open(&["fi_FI"]).misspelled("anything"), []);
    }

    #[test]
    fn a_word_has_its_apostrophes_and_accents_and_a_name_with_underscores_is_none() {
        let folder = Folder::new("words");
        folder.dictionary("en_US", "UTF-8", &["one", "don't", "co", "operate"]);
        let english = folder.open(&["en_US"]);
        assert_eq!(
            marked(
                &english,
                "'one' don’t don't co\u{ad}operate co-operate dont' one's"
            ),
            ["co\u{ad}operate", "dont", "one's"]
        );
        assert_eq!(
            marked(&english, "read_file _x_ __ e\u{301}te main.rs wd:x oneй"),
            ["e\u{301}te"]
        );
        assert_eq!(english.misspelled("a ’ a '"), [0..1, 6..7]);
    }

    #[test]
    fn a_word_of_any_script_is_whole() {
        let folder = Folder::new("scripts");
        let known = ["हिन्दी", "উচ্চারণ", "col·legi", "צה״ל", "கணினி"];
        folder.dictionary("xx", "UTF-8", &known);
        let every = folder.open(&["xx"]);
        assert_eq!(marked(&every, &known.join(" ")), [""; 0]);
        assert_eq!(marked(&every, "हिन्द"), ["हिन्द"]);
        folder.dictionary("th", "UTF-8", &["ภาษา", "ไทย"]);
        assert_eq!(marked(&folder.open(&["th"]), "ภาษาไทย"), [""; 0]);
    }

    #[cfg(unix)]
    #[test]
    fn a_dictionary_may_be_a_link_with_its_rules_beside_it() {
        let folder = Folder::new("links");
        folder.dictionary("de_DE", "UTF-8", &["jahr"]);
        fs::create_dir(folder.0.join("words")).expect("a folder");
        let words = folder.0.join("words/german");
        fs::rename(folder.0.join("de_DE.dic"), &words).expect("moves");
        std::os::unix::fs::symlink(&words, folder.0.join("de_DE.dic")).expect("a link");
        assert_eq!(marked(&folder.open(&["de"]), "jahr jaar"), ["jaar"]);
    }

    #[test]
    fn a_language_takes_its_own_region_then_none_then_another() {
        let folder = Folder::new("regions");
        folder.dictionary("de_AT", "UTF-8", &["jänner"]);
        folder.dictionary("de_DE", "iso8859-1", &["jahr", "müll"]);
        folder.dictionary("den", "UTF-8", &["x"]);
        assert_eq!(
            marked(&folder.open(&["de_DE"]), "jahr müll jänner"),
            ["jänner"]
        );
        assert_eq!(marked(&folder.open(&["de_CH"]), "jahr jänner"), ["jahr"]);
        assert_eq!(
            marked(&folder.open(&["de_AT", "de"]), "jänner jahr"),
            ["jahr"]
        );
        folder.dictionary("de", "UTF-8", &["rot"]);
        assert_eq!(marked(&folder.open(&["de_CH"]), "rot jänner"), ["jänner"]);
        let both = folder.open(&["de_CH", "de_LI"]);
        assert_eq!(both.languages.len(), 1, "one dictionary for two regions");
        // Rules without words, and words without rules, are no dictionary.
        folder.write("fr_FR.dic", b"1\nun\n");
        assert_eq!(folder.open(&["fr"]).misspelled("deux"), []);
    }

    #[test]
    fn spellings_come_from_each_language_in_turn_with_the_apostrophe_of_the_word() {
        let folder = Folder::new("spellings");
        folder.dictionary("en_US", "UTF-8", &["don't", "house"]);
        folder.dictionary("de_DE", "UTF-8", &["haus", "hausen"]);
        let both = folder.open(&["en_US", "de_DE"]);
        let suggested = both.suggest("hause");
        assert_eq!(suggested[0], "house");
        assert!(suggested[1..].contains(&"haus".to_owned()), "{suggested:?}");
        assert_eq!(both.suggest("dpn’t")[0], "don’t");
    }

    #[test]
    fn a_word_the_user_teaches_is_right_from_then_on_and_in_the_next_run() {
        let folder = Folder::new("taught");
        folder.dictionary("en_US", "UTF-8", &["one", "flow", "widget"]);
        fs::create_dir_all(folder.0.join("lists")).expect("a folder");
        folder.write("lists/en_US.dic", "# mine\nFLUI\nвьюха".as_bytes());
        let mut english = folder.open(&["en_US"]);
        assert_eq!(marked(&english, "one FLUI flui gadgex"), ["flui", "gadgex"]);
        english.learn("gadgex").expect("the list takes it");
        english.learn("gadgex").expect("and has it once");
        assert_eq!(marked(&english, "Gadgex"), [""; 0]);
        let list = fs::read_to_string(folder.0.join("lists/en_US.dic")).expect("the list");
        assert_eq!(list, "# mine\nFLUI\nвьюха\ngadgex\n");
        assert_eq!(marked(&folder.open(&["en_US"]), "gadgex"), [""; 0]);
        for wrong in ["", "# x", "two\nlines"] {
            assert!(english.learn(wrong).is_err(), "{wrong:?}");
        }
    }
}
