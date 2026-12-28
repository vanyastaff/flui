//! The plural categories a file must cover and may name (ADR-0550 §3): one
//! row for each locale CLDR gives a rule of its own, and `plural_locale`,
//! which gives a file's row from its tag.
//!
//! `flui-macros` carries the table and does not link `icu_plurals`, which
//! would put the ICU4X cohort and its data on the host's path of every crate.
//! The test `the_integer_categories_are_those_icu_plurals_selects` compares
//! the table with `icu_plurals`, whose data the run time selects with.

use std::fmt;

/// A plural category of CLDR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
    Zero = 0,
    One = 1,
    Two = 2,
    Few = 3,
    Many = 4,
    Other = 5,
}

impl Category {
    pub(crate) const ALL: [Self; 6] = [
        Self::Zero,
        Self::One,
        Self::Two,
        Self::Few,
        Self::Many,
        Self::Other,
    ];

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|category| category.name() == name)
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Zero => "zero",
            Self::One => "one",
            Self::Two => "two",
            Self::Few => "few",
            Self::Many => "many",
            Self::Other => "other",
        }
    }

    const fn bit(self) -> u8 {
        1 << self as u8
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A set of categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Categories(u8);

impl Categories {
    pub(crate) const fn contains(self, category: Category) -> bool {
        self.0 & category.bit() != 0
    }

    pub(crate) fn iter(self) -> impl Iterator<Item = Category> {
        Category::ALL
            .into_iter()
            .filter(move |category| self.contains(*category))
    }
}

const ZERO: u8 = 1;
const ONE: u8 = 2;
const TWO: u8 = 4;
const FEW: u8 = 8;
const MANY: u8 = 16;
const OTHER: u8 = 32;

/// What a file of one locale must cover and may name, for cardinals and for
/// ordinals. The two sets of a kind are the categories ICU4X's rule gives
/// some integer, and differ only while a change of CLDR waits (ADR-0550 §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub(crate) cardinal_must: Categories,
    pub(crate) cardinal_may: Categories,
    pub(crate) ordinal_must: Categories,
    pub(crate) ordinal_may: Categories,
}

impl Row {
    /// A row whose sets agree with the data FLUI takes.
    const fn settled(cardinal: u8, ordinal: u8) -> Self {
        let cardinal = Categories(cardinal);
        let ordinal = Categories(ordinal);
        Self {
            cardinal_must: cardinal,
            cardinal_may: cardinal,
            ordinal_must: ordinal,
            ordinal_may: ordinal,
        }
    }

    /// The row of a locale CLDR gives no rule of its own: `other` alone.
    pub(crate) const ROOT: Self = Self::settled(OTHER, OTHER);
}

/// The rows of ICU4X 2.4.0's data (`icu_plurals_data`), by locale.
pub(crate) const ROWS: &[(&str, Row)] = &[
    ("af", Row::settled(ONE | OTHER, FEW | OTHER)),
    ("ak", Row::settled(ONE | OTHER, OTHER)),
    ("am", Row::settled(ONE | OTHER, OTHER)),
    (
        "ar",
        Row::settled(ZERO | ONE | TWO | FEW | MANY | OTHER, OTHER),
    ),
    (
        "as",
        Row::settled(ONE | OTHER, ONE | TWO | FEW | MANY | OTHER),
    ),
    ("ast", Row::settled(ONE | OTHER, OTHER)),
    ("az", Row::settled(ONE | OTHER, ONE | FEW | MANY | OTHER)),
    ("be", Row::settled(ONE | FEW | MANY, FEW | OTHER)),
    ("bg", Row::settled(ONE | OTHER, ONE | TWO | FEW | OTHER)),
    ("bho", Row::settled(ONE | OTHER, OTHER)),
    (
        "blo",
        Row::settled(ZERO | ONE | OTHER, ZERO | ONE | FEW | OTHER),
    ),
    (
        "bn",
        Row::settled(ONE | OTHER, ONE | TWO | FEW | MANY | OTHER),
    ),
    ("br", Row::settled(ONE | TWO | FEW | MANY | OTHER, OTHER)),
    ("brx", Row::settled(ONE | OTHER, OTHER)),
    ("bs", Row::settled(ONE | FEW | OTHER, OTHER)),
    (
        "ca",
        Row::settled(ONE | MANY | OTHER, ONE | TWO | FEW | OTHER),
    ),
    ("ceb", Row::settled(ONE | OTHER, OTHER)),
    ("chr", Row::settled(ONE | OTHER, OTHER)),
    ("ckb", Row::settled(ONE | OTHER, OTHER)),
    ("cs", Row::settled(ONE | FEW | OTHER, OTHER)),
    ("csw", Row::settled(ONE | OTHER, OTHER)),
    ("cv", Row::settled(ZERO | ONE | OTHER, OTHER)),
    (
        "cy",
        Row::settled(
            ZERO | ONE | TWO | FEW | MANY | OTHER,
            ZERO | ONE | TWO | FEW | MANY | OTHER,
        ),
    ),
    ("da", Row::settled(ONE | OTHER, OTHER)),
    ("de", Row::settled(ONE | OTHER, OTHER)),
    ("doi", Row::settled(ONE | OTHER, OTHER)),
    ("dsb", Row::settled(ONE | TWO | FEW | OTHER, OTHER)),
    ("ee", Row::settled(ONE | OTHER, OTHER)),
    ("el", Row::settled(ONE | OTHER, OTHER)),
    ("en", Row::settled(ONE | OTHER, ONE | TWO | FEW | OTHER)),
    ("eo", Row::settled(ONE | OTHER, OTHER)),
    ("es", Row::settled(ONE | MANY | OTHER, ONE | OTHER)),
    ("et", Row::settled(ONE | OTHER, OTHER)),
    ("eu", Row::settled(ONE | OTHER, OTHER)),
    ("fa", Row::settled(ONE | OTHER, OTHER)),
    ("fi", Row::settled(ONE | OTHER, OTHER)),
    ("fil", Row::settled(ONE | OTHER, ONE | OTHER)),
    ("fo", Row::settled(ONE | OTHER, OTHER)),
    ("fr", Row::settled(ONE | MANY | OTHER, ONE | OTHER)),
    ("fy", Row::settled(ONE | OTHER, OTHER)),
    (
        "ga",
        Row::settled(ONE | TWO | FEW | MANY | OTHER, ONE | OTHER),
    ),
    (
        "gd",
        Row::settled(ONE | TWO | FEW | OTHER, ONE | TWO | FEW | OTHER),
    ),
    ("gl", Row::settled(ONE | MANY | OTHER, OTHER)),
    (
        "gu",
        Row::settled(ONE | OTHER, ONE | TWO | FEW | MANY | OTHER),
    ),
    ("ha", Row::settled(ONE | OTHER, OTHER)),
    ("he", Row::settled(ONE | TWO | OTHER, OTHER)),
    (
        "hi",
        Row::settled(ONE | OTHER, ONE | TWO | FEW | MANY | OTHER),
    ),
    ("hr", Row::settled(ONE | FEW | OTHER, OTHER)),
    ("hsb", Row::settled(ONE | TWO | FEW | OTHER, OTHER)),
    ("hu", Row::settled(ONE | OTHER, ONE | OTHER)),
    ("hy", Row::settled(ONE | OTHER, ONE | OTHER)),
    ("ia", Row::settled(ONE | OTHER, OTHER)),
    ("ie", Row::settled(ONE | OTHER, OTHER)),
    ("is", Row::settled(ONE | OTHER, OTHER)),
    ("it", Row::settled(ONE | MANY | OTHER, MANY | OTHER)),
    ("ka", Row::settled(ONE | OTHER, ONE | MANY | OTHER)),
    ("kk", Row::settled(ONE | OTHER, MANY | OTHER)),
    ("kn", Row::settled(ONE | OTHER, OTHER)),
    ("kok", Row::settled(ONE | OTHER, ONE | TWO | FEW | OTHER)),
    ("ks", Row::settled(ONE | OTHER, OTHER)),
    ("ksh", Row::settled(ZERO | ONE | OTHER, OTHER)),
    ("ku", Row::settled(ONE | OTHER, OTHER)),
    ("ky", Row::settled(ONE | OTHER, OTHER)),
    ("lb", Row::settled(ONE | OTHER, OTHER)),
    ("lij", Row::settled(ONE | OTHER, MANY | OTHER)),
    ("lld", Row::settled(ONE | MANY | OTHER, MANY | OTHER)),
    ("lo", Row::settled(OTHER, ONE | OTHER)),
    ("lt", Row::settled(ONE | FEW | OTHER, OTHER)),
    ("lv", Row::settled(ZERO | ONE | OTHER, OTHER)),
    ("mk", Row::settled(ONE | OTHER, ONE | TWO | MANY | OTHER)),
    ("ml", Row::settled(ONE | OTHER, OTHER)),
    ("mn", Row::settled(ONE | OTHER, OTHER)),
    ("mr", Row::settled(ONE | OTHER, ONE | TWO | FEW | OTHER)),
    ("ms", Row::settled(OTHER, ONE | OTHER)),
    ("mt", Row::settled(ONE | TWO | FEW | MANY | OTHER, OTHER)),
    ("nb", Row::settled(ONE | OTHER, OTHER)),
    ("ne", Row::settled(ONE | OTHER, ONE | OTHER)),
    ("nl", Row::settled(ONE | OTHER, OTHER)),
    ("nn", Row::settled(ONE | OTHER, OTHER)),
    ("no", Row::settled(ONE | OTHER, OTHER)),
    ("nso", Row::settled(ONE | OTHER, OTHER)),
    ("om", Row::settled(ONE | OTHER, OTHER)),
    (
        "or",
        Row::settled(ONE | OTHER, ONE | TWO | FEW | MANY | OTHER),
    ),
    ("pa", Row::settled(ONE | OTHER, OTHER)),
    ("pcm", Row::settled(ONE | OTHER, OTHER)),
    ("pl", Row::settled(ONE | FEW | MANY, OTHER)),
    ("prg", Row::settled(ZERO | ONE | OTHER, OTHER)),
    ("ps", Row::settled(ONE | OTHER, OTHER)),
    ("pt", Row::settled(ONE | MANY | OTHER, OTHER)),
    ("rm", Row::settled(ONE | OTHER, OTHER)),
    ("ro", Row::settled(ONE | FEW | OTHER, ONE | OTHER)),
    ("ru", Row::settled(ONE | FEW | MANY, OTHER)),
    ("sat", Row::settled(ONE | TWO | OTHER, OTHER)),
    ("sc", Row::settled(ONE | OTHER, MANY | OTHER)),
    ("scn", Row::settled(ONE | MANY | OTHER, MANY | OTHER)),
    ("sd", Row::settled(ONE | OTHER, OTHER)),
    ("si", Row::settled(ONE | OTHER, OTHER)),
    ("sk", Row::settled(ONE | FEW | OTHER, OTHER)),
    ("sl", Row::settled(ONE | TWO | FEW | OTHER, OTHER)),
    ("so", Row::settled(ONE | OTHER, OTHER)),
    ("sq", Row::settled(ONE | OTHER, ONE | MANY | OTHER)),
    ("sr", Row::settled(ONE | FEW | OTHER, OTHER)),
    ("st", Row::settled(ONE | OTHER, OTHER)),
    ("sv", Row::settled(ONE | OTHER, ONE | OTHER)),
    ("sw", Row::settled(ONE | OTHER, OTHER)),
    ("syr", Row::settled(ONE | OTHER, OTHER)),
    ("ta", Row::settled(ONE | OTHER, OTHER)),
    ("te", Row::settled(ONE | OTHER, OTHER)),
    ("tg", Row::settled(ONE | OTHER, OTHER)),
    ("ti", Row::settled(ONE | OTHER, OTHER)),
    ("tk", Row::settled(ONE | OTHER, FEW | OTHER)),
    ("tn", Row::settled(ONE | OTHER, OTHER)),
    ("tr", Row::settled(ONE | OTHER, OTHER)),
    ("ug", Row::settled(ONE | OTHER, OTHER)),
    ("uk", Row::settled(ONE | FEW | MANY, FEW | OTHER)),
    ("ur", Row::settled(ONE | OTHER, OTHER)),
    ("uz", Row::settled(ONE | OTHER, OTHER)),
    ("vec", Row::settled(ONE | MANY | OTHER, MANY | OTHER)),
    ("vi", Row::settled(ONE | OTHER, ONE | OTHER)),
    ("xh", Row::settled(ONE | OTHER, OTHER)),
    ("zu", Row::settled(ONE | OTHER, OTHER)),
    ("pt-PT", Row::settled(ONE | MANY | OTHER, OTHER)),
    (
        "kok-Latn",
        Row::settled(ONE | OTHER, ONE | TWO | FEW | OTHER),
    ),
];

/// The `parentLocales` of CLDR that reach a row, as ICU4X's fallback data
/// holds them: each child beside the row's locale.
pub(crate) const PARENTS: &[(&str, &str)] = &[
    ("pt-AO", "pt-PT"),
    ("pt-CH", "pt-PT"),
    ("pt-CV", "pt-PT"),
    ("pt-FR", "pt-PT"),
    ("pt-GQ", "pt-PT"),
    ("pt-GW", "pt-PT"),
    ("pt-LU", "pt-PT"),
    ("pt-MO", "pt-PT"),
    ("pt-MZ", "pt-PT"),
    ("pt-ST", "pt-PT"),
    ("pt-TL", "pt-PT"),
];

fn row_of(locale: &str) -> Option<Row> {
    ROWS.iter()
        .find(|(tag, _)| *tag == locale)
        .map(|(_, row)| *row)
}

/// The locale of a file's row: the first of the tag; its language and
/// script, where it has both a script and a region; its language and region;
/// the parent CLDR gives its language and region; its language, that has a
/// row. A language without a row has the root's row, and its own language is
/// its plural locale.
pub(crate) fn plural_locale(tag: &str) -> String {
    let mut subtags = tag.split('-');
    let language = subtags.next().unwrap_or_default();
    let mut script = None;
    let mut region = None;
    for subtag in subtags {
        if subtag.len() == 4 {
            script = Some(subtag);
        } else {
            region = Some(subtag);
        }
    }
    let mut candidates = vec![tag.to_owned()];
    if let (Some(script), Some(_)) = (script, region) {
        candidates.push(format!("{language}-{script}"));
    }
    if let Some(region) = region {
        let pair = format!("{language}-{region}");
        if let Some((_, parent)) = PARENTS.iter().find(|(child, _)| *child == pair) {
            candidates.push(pair);
            candidates.push((*parent).to_owned());
        } else {
            candidates.push(pair);
        }
    }
    candidates
        .into_iter()
        .find(|candidate| row_of(candidate).is_some())
        .unwrap_or_else(|| language.to_owned())
}

/// The row of a file of `tag`.
pub(crate) fn row(tag: &str) -> Row {
    row_of(&plural_locale(tag)).unwrap_or(Row::ROOT)
}

/// Whether a selector selects with cardinals or ordinals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Rule {
    Cardinal,
    Ordinal,
}

/// The rule of coverage: the keys a `.match` writes at one selector, against
/// `row`. `*` counts as `other` alone, an exact key covers nothing, and
/// `other` may always be named.
pub(crate) fn check_coverage(
    row: Row,
    rule: Rule,
    categories: &[Category],
    star: bool,
) -> Result<(), String> {
    let (must, may) = match rule {
        Rule::Cardinal => (row.cardinal_must, row.cardinal_may),
        Rule::Ordinal => (row.ordinal_must, row.ordinal_may),
    };
    let kind = match rule {
        Rule::Cardinal => "plural",
        Rule::Ordinal => "ordinal",
    };
    for category in categories {
        if *category != Category::Other && !may.contains(*category) {
            return Err(format!(
                "the key `{category}` names a {kind} category this language never selects"
            ));
        }
    }
    for category in must.iter() {
        let covered = categories.contains(&category) || (category == Category::Other && star);
        if !covered {
            return Err(format!(
                "the {kind} category `{category}` has no key (`*` stands for `other` alone, and an exact key covers no category)"
            ));
        }
    }
    Ok(())
}
