//! Which way a language is written, from Unicode's CLDR 49: the scripts its
//! `scriptMetadata.txt` marks as right to left, and the languages and
//! regions whose script by `likelySubtags` is one of them.

/// Whether `script`, or without one the script `language` is usually
/// written in where `region` is, runs right to left. The three are as a
/// parsed tag has them: `Arab`, `ur`, `PK`.
pub(super) fn is_right_to_left(language: &str, script: Option<&str>, region: Option<&str>) -> bool {
    if let Some(script) = script {
        return SCRIPTS.binary_search(&script).is_ok();
    }
    let here = |table: &[(&str, &str)]| {
        region.is_some_and(|region| table.binary_search(&(language, region)).is_ok())
    };
    if LANGUAGES.binary_search(&language).is_ok() {
        !here(LEFT_TO_RIGHT_IN)
    } else {
        here(RIGHT_TO_LEFT_IN)
    }
}

/// The scripts written right to left, and `Aran`, the Nastaliq hand of
/// `Arab`, which CLDR leaves to it. In byte order, as each table here.
const SCRIPTS: &[&str] = &[
    "Adlm", "Arab", "Aran", "Armi", "Avst", "Chrs", "Cprt", "Elym", "Gara", "Hatr", "Hebr", "Hung",
    "Khar", "Lydi", "Mand", "Mani", "Mend", "Merc", "Mero", "Narb", "Nbat", "Nkoo", "Orkh", "Ougr",
    "Palm", "Phli", "Phlp", "Phnx", "Prti", "Rohg", "Samr", "Sarb", "Sidt", "Sogd", "Sogo", "Syrc",
    "Thaa", "Yezi",
];

/// The languages usually written right to left.
const LANGUAGES: &[&str] = &[
    "aao", "abh", "abv", "acm", "acq", "acw", "acx", "adf", "ae", "aeb", "aec", "aee", "aeq",
    "afb", "aib", "aii", "aij", "aiq", "amw", "apc", "apd", "ar", "arc", "arq", "ars", "ary",
    "arz", "ask", "atn", "auj", "auz", "avd", "avl", "ayh", "ayl", "ayn", "ayp", "azb", "bal",
    "bdz", "bej", "bft", "bgn", "bgp", "bhe", "bhm", "bhn", "bjf", "bjm", "bqi", "brh", "brk",
    "bsh", "bsk", "chg", "cja", "ckb", "clh", "czk", "dcc", "def", "deh", "dgl", "dmk", "dml",
    "dv", "ecy", "esh", "fa", "fay", "faz", "fia", "fub", "gbz", "ggg", "gha", "ghr", "gig", "gjk",
    "gju", "glh", "glk", "grr", "gwc", "gwf", "gwt", "gzi", "hac", "haz", "hbo", "he", "hkh",
    "hnd", "hno", "hoh", "hrt", "hrz", "hss", "huy", "isk", "itk", "jad", "jat", "jbe", "jbn",
    "jdg", "jnd", "jog", "jpa", "jpr", "jrb", "jye", "kbu", "kby", "kcy", "kfm", "khw", "klj",
    "kmz", "kqd", "ks", "ktl", "kvx", "kxp", "lad", "lah", "lhs", "lki", "lrc", "lrk", "lrl",
    "lsa", "lsd", "lss", "luv", "luz", "mby", "mde", "mey", "mfa", "mfi", "mhj", "mid", "mki",
    "mnj", "mve", "mvy", "myz", "mzb", "mzn", "nli", "nlm", "nqo", "ntz", "nyq", "oar", "obm",
    "odk", "omy", "oru", "ota", "otk", "oui", "pal", "pbt", "pgd", "phl", "phn", "phr", "phv",
    "plk", "prc", "prd", "prx", "ps", "psh", "psi", "pst", "qxq", "rdb", "rhg", "rmt", "sam",
    "sbn", "scl", "sd", "sdb", "sdf", "sdg", "sdh", "sds", "sgr", "sgy", "shd", "shm", "shu",
    "shv", "siy", "siz", "skr", "smp", "smy", "sog", "sqo", "sqt", "srh", "srz", "ssh", "sts",
    "swb", "syc", "syn", "syr", "tjo", "tks", "tmr", "tov", "tra", "trg", "trm", "trw", "ug", "ur",
    "ush", "uzs", "vaf", "vgr", "vmh", "wbk", "wne", "wni", "wsv", "xco", "xhe", "xka", "xkc",
    "xkj", "xkp", "xld", "xly", "xmn", "xmr", "xna", "xpr", "xsa", "xsd", "xvi", "ydg", "yhd",
    "yi", "yih", "yud", "zba", "zdj", "zrp", "zum",
];

/// The regions where one of [`LANGUAGES`] is written left to right.
const LEFT_TO_RIGHT_IN: &[(&str, &str)] =
    &[("mey", "SN"), ("sd", "IN"), ("ug", "KZ"), ("ug", "MN")];

/// The regions where any other language is written right to left.
const RIGHT_TO_LEFT_IN: &[(&str, &str)] = &[
    ("az", "IQ"),
    ("az", "IR"),
    ("ha", "CM"),
    ("ha", "SD"),
    ("kk", "AF"),
    ("kk", "CN"),
    ("kk", "IR"),
    ("kk", "MN"),
    ("ku", "IQ"),
    ("ku", "IR"),
    ("ku", "LB"),
    ("ky", "CN"),
    ("ms", "CC"),
    ("pa", "PK"),
    ("tg", "PK"),
    ("uz", "AF"),
];

#[cfg(test)]
mod tests {
    use super::{LANGUAGES, LEFT_TO_RIGHT_IN, RIGHT_TO_LEFT_IN, SCRIPTS};

    #[test]
    fn the_tables_are_in_the_order_they_are_searched_in() {
        assert!(SCRIPTS.is_sorted());
        assert!(LANGUAGES.is_sorted());
        assert!(LEFT_TO_RIGHT_IN.is_sorted());
        assert!(RIGHT_TO_LEFT_IN.is_sorted());
    }
}
