//! Every name a catalog root exports is shown by a gallery page or classified in
//! `coverage.toml` (ADR-0409 §3).
//!
//! The reader of a root takes the forms the three roots are written in: an item at column 0,
//! `pub use` of a tree of names and `pub mod`, each ending its line. A root written in a form it does not read (a
//! glob, an item defined in the root, an exported macro) fails the test and does not pass
//! unread.

use std::collections::{BTreeMap, BTreeSet};

use flui_gallery::{Catalog, SECTIONS};

/// A catalog, its key in `coverage.toml`, its path in the facade and its root's source.
const ROOTS: [(Catalog, &str, &str, &str); 3] = [
    (
        Catalog::Widgets,
        "widgets",
        "flui::widgets",
        include_str!("../../../crates/flui-widgets/src/lib.rs"),
    ),
    (
        Catalog::Material,
        "material",
        "flui::material",
        include_str!("../../../packages/flui-material/src/lib.rs"),
    ),
    (
        Catalog::Cupertino,
        "cupertino",
        "flui::cupertino",
        include_str!("../../../packages/flui-cupertino/src/lib.rs"),
    ),
];

const COVERAGE: &str = include_str!("../coverage.toml");

const PENDING_CEILING: &str = include_str!("pending_ceiling.txt");

/// The names a `pub use` tree brings into scope: `a::{B, c::D as E}` gives `B` and `E`.
fn use_tree_names(tree: &str, names: &mut BTreeSet<String>) -> Result<(), String> {
    let tree = tree.trim();
    if let Some(open) = tree.find('{') {
        let inner = tree[open + 1..]
            .strip_suffix('}')
            .ok_or_else(|| format!("unbalanced braces in `{tree}`"))?;
        let (mut depth, mut start) = (0_usize, 0_usize);
        for (at, c) in inner.char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth = depth
                        .checked_sub(1)
                        .ok_or_else(|| format!("unbalanced braces in `{tree}`"))?;
                }
                ',' if depth == 0 => {
                    use_tree_names(&inner[start..at], names)?;
                    start = at + 1;
                }
                _ => {}
            }
        }
        return use_tree_names(&inner[start..], names);
    }
    if tree.is_empty() {
        // The trailing comma of a list.
        return Ok(());
    }
    let name = match tree.rsplit_once(" as ") {
        Some((_, alias)) => alias.trim(),
        None => tree.rsplit("::").next().unwrap_or(tree).trim(),
    };
    if name == "*" || name == "self" || name == "_" {
        return Err(format!(
            "`{tree}`: the reader takes named items only, not a glob, `self` or `as _`"
        ));
    }
    if !is_name(name) {
        return Err(format!("`{tree}`: not a name the reader understands"));
    }
    names.insert(name.to_owned());
    Ok(())
}

/// Whether `name` is one Rust identifier.
fn is_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// The public names of a catalog root: what its column-0 `pub use` and `pub mod` items bring,
/// without the items under `#[doc(hidden)]` and without the prelude, which names again what
/// the root already exports.
///
/// An attribute has its line to itself and an item ends its line: a comment after an item, a
/// second item on its line or an item after an attribute is refused, since the reader would
/// take the line for something else and lose a name.
fn root_exports(source: &str) -> Result<BTreeSet<String>, String> {
    let mut names = BTreeSet::new();
    let mut hidden = false;
    let mut exported_macro = false;
    let mut pending_use: Option<(String, bool)> = None;
    for line in source.lines() {
        if let Some((mut text, skip)) = pending_use.take() {
            let part = line.trim();
            text.push(' ');
            text.push_str(part);
            if let Some(tree) = text.strip_suffix(';') {
                if tree.contains(';') {
                    return Err(format!("`{part}`: two items on one line"));
                }
                if !skip {
                    use_tree_names(tree, &mut names)?;
                }
            } else if part.contains(';') || part.contains("//") {
                return Err(format!(
                    "`{part}`: a `pub use` ends its line, with no comment after it"
                ));
            } else {
                pending_use = Some((text, skip));
            }
            continue;
        }
        // Only an item at column 0 is the root's own.
        if line.is_empty() || line.starts_with(char::is_whitespace) || line.starts_with("//") {
            continue;
        }
        let line = line.trim_end();
        if line.starts_with('#') {
            // An attribute closes on its line or goes on to the next: `#[cfg(any(`.
            if !line.ends_with([']', '(', ',']) {
                return Err(format!(
                    "`{line}`: an attribute has its line to itself, and its item the next"
                ));
            }
            hidden |= line.starts_with("#[doc(hidden)]");
            exported_macro |= line.starts_with("#[macro_export]");
            continue;
        }
        if !line.starts_with(char::is_alphabetic) {
            // The closing line of an attribute that spans several: `)]`.
            continue;
        }
        let was_hidden = std::mem::take(&mut hidden);
        if std::mem::take(&mut exported_macro) {
            return Err(format!(
                "`{line}`: the reader does not take an exported macro"
            ));
        }
        let Some(item) = line.strip_prefix("pub ") else {
            continue;
        };
        if let Some(tree) = item.strip_prefix("use ") {
            if let Some(tree) = tree.strip_suffix(';') {
                if tree.contains(';') {
                    return Err(format!("`{line}`: two items on one line"));
                }
                if !was_hidden {
                    use_tree_names(tree, &mut names)?;
                }
            } else if tree.contains(';') || tree.contains("//") {
                return Err(format!(
                    "`{line}`: a `pub use` ends its line, with no comment after it"
                ));
            } else {
                pending_use = Some((tree.to_owned(), was_hidden));
            }
        } else if let Some(module) = item.strip_prefix("mod ") {
            let name = module
                .strip_suffix(';')
                .or_else(|| module.strip_suffix('{'))
                .map(str::trim_end)
                .filter(|name| is_name(name))
                .ok_or_else(|| format!("`{line}`: a `pub mod` is `pub mod name;` or opens `{{`"))?;
            if !was_hidden && name != "prelude" {
                names.insert(name.to_owned());
            }
        } else {
            return Err(format!(
                "`{line}`: the reader takes `pub use` and `pub mod` only, and this root defines an item itself"
            ));
        }
    }
    if pending_use.is_some() {
        return Err("a `pub use` that never ends in `;`".to_owned());
    }
    Ok(names)
}

/// The names of one array of `coverage.toml`, which is kept sorted and without repeats so
/// that two changes to it merge.
fn names_of(value: &toml::Value, list: &str) -> Result<Vec<String>, String> {
    let values = value
        .as_array()
        .ok_or_else(|| format!("{list} is not an array"))?;
    let mut names = Vec::new();
    for value in values {
        names.push(
            value
                .as_str()
                .ok_or_else(|| format!("{list} holds {value}, not a name"))?
                .to_owned(),
        );
    }
    if !names.is_sorted_by(|a, b| a < b) {
        return Err(format!("{list} is not sorted, or names something twice"));
    }
    Ok(names)
}

/// A catalog's `support` list.
fn support(table: &toml::Table, catalog: &str) -> Result<BTreeSet<String>, String> {
    let list = format!("[{catalog}] support");
    let value = table
        .get(catalog)
        .and_then(|c| c.get("support"))
        .ok_or_else(|| format!("{list} is missing"))?;
    Ok(names_of(value, &list)?
        .into_iter()
        .collect::<BTreeSet<String>>())
}

/// A catalog's `pending` names, from every list of its `pending` table. The table is deleted
/// once its last list is.
fn pending(table: &toml::Table, catalog: &str) -> Result<BTreeSet<String>, String> {
    let mut names = BTreeSet::new();
    let Some(groups) = table.get(catalog).and_then(|c| c.get("pending")) else {
        return Ok(names);
    };
    let groups = groups
        .as_table()
        .ok_or_else(|| format!("[{catalog}.pending] is not a table of lists"))?;
    for (group, value) in groups {
        let list = format!("[{catalog}.pending] {group}");
        let listed = names_of(value, &list)?;
        if listed.is_empty() {
            return Err(format!("{list} is empty: delete the line"));
        }
        for name in listed {
            if let Some(twice) = names.replace(name) {
                return Err(format!("[{catalog}.pending] names {twice} in two lists"));
            }
        }
    }
    Ok(names)
}

/// The names of a catalog that had no page when the rule was accepted: `pending` only loses
/// names, so a name outside this set is a new view listed in place of its page.
fn pending_ceiling(catalog: &str) -> BTreeSet<String> {
    PENDING_CEILING
        .lines()
        .filter_map(|line| line.strip_prefix(catalog)?.strip_prefix("::"))
        .map(str::to_owned)
        .collect::<BTreeSet<String>>()
}

/// The names a catalog's pages show, with every page that shows each.
fn shown(catalog: Catalog) -> BTreeMap<&'static str, Vec<&'static str>> {
    let mut names = BTreeMap::<&str, Vec<&str>>::new();
    let sections = SECTIONS.iter().filter(|section| section.catalog == catalog);
    for page in sections
        .flat_map(|section| section.families)
        .flat_map(|family| family.pages)
    {
        for &name in page.shows {
            names.entry(name).or_default().push(page.slug);
        }
    }
    names
}

/// One catalog's names and where each is accounted for.
struct Accounts<'a> {
    /// The catalog's key in `coverage.toml`.
    key: &'a str,
    /// Its path in the facade.
    path: &'a str,
    exports: &'a BTreeSet<String>,
    pages: &'a BTreeMap<&'a str, Vec<&'a str>>,
    pending: &'a BTreeSet<String>,
    support: &'a BTreeSet<String>,
    /// The names `pending` may hold.
    ceiling: &'a BTreeSet<String>,
}

impl Accounts<'_> {
    /// What breaks the rule: an exported name in no place or in several, two pages included,
    /// and a listed or shown name the root does not export.
    fn failures(&self) -> Vec<String> {
        let Self {
            key,
            path,
            exports,
            pages,
            pending,
            support,
            ceiling,
        } = self;
        let mut failures = Vec::new();
        for name in *exports {
            let mut places = pages
                .get(name.as_str())
                .into_iter()
                .flatten()
                .map(|slug| format!("page `{slug}`"))
                .collect::<Vec<String>>();
            places.extend(pending.contains(name).then(|| "`pending`".to_owned()));
            places.extend(support.contains(name).then(|| "`support`".to_owned()));
            match places.as_slice() {
                [_] => {}
                [] => failures.push(format!(
                    "{path}::{name} has no gallery page. A view gets a page under \
                     examples/gallery/src/pages/{key}/ whose `shows!` names it; a name that \
                     is not a view goes to [{key}] support in examples/gallery/coverage.toml."
                )),
                several => failures.push(format!(
                    "{path}::{name} is accounted for {} times ({}): keep one page, or the \
                     one list that fits.",
                    several.len(),
                    several.join(", ")
                )),
            }
        }
        for name in pending.difference(ceiling) {
            failures.push(format!(
                "[{key}.pending] of coverage.toml gained {name}: nothing is added to `pending`. \
                 A new view comes with its page under examples/gallery/src/pages/{key}/."
            ));
        }
        for name in pending.iter().chain(*support) {
            if !exports.contains(name) {
                failures.push(format!(
                    "[{key}] of coverage.toml lists {name}, which {path} does not export: \
                     remove the line."
                ));
            }
        }
        for (name, slugs) in *pages {
            // `shows!` resolved the name, so it exists; it is only not a root export the
            // reader counts (a hidden item).
            if !exports.contains(*name) {
                failures.push(format!(
                    "page `{}` shows {path}::{name}, which is not a public name of the root.",
                    slugs.join("`, `")
                ));
            }
        }
        failures
    }
}

#[test]
fn every_catalog_export_is_shown_or_classified() {
    let table = COVERAGE
        .parse::<toml::Table>()
        .expect("coverage.toml is a TOML table");
    let mut failures = Vec::new();
    for (catalog, key, path, source) in ROOTS {
        let exports = root_exports(source).unwrap_or_else(|why| panic!("{path}: {why}"));
        let pending = pending(&table, key).unwrap_or_else(|why| panic!("{why}"));
        let support = support(&table, key).unwrap_or_else(|why| panic!("{why}"));
        let accounts = Accounts {
            key,
            path,
            exports: &exports,
            pages: &shown(catalog),
            pending: &pending,
            support: &support,
            ceiling: &pending_ceiling(key),
        };
        failures.extend(accounts.failures());
    }
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

/// A row of `a_name_is_accounted_for_exactly_once`.
type Case = (&'static [&'static str], bool, bool, bool, bool, usize);

/// A name passes in exactly one place. Each row is the pages that show `A`, whether `pending`
/// and `support` list it, whether the root exports it, whether the ceiling of `pending` holds
/// it, and how many failures that gives.
#[test]
fn a_name_is_accounted_for_exactly_once() {
    let cases: [Case; 10] = [
        (&["a"], false, false, true, true, 0),
        (&[], true, false, true, true, 0),
        (&[], false, true, true, true, 0),
        (&[], false, false, true, true, 1),
        (&["a", "b"], false, false, true, true, 1),
        (&["a"], true, false, true, true, 1),
        (&[], true, true, true, true, 1),
        (&[], true, false, false, true, 1),
        (&["a"], false, false, false, true, 1),
        (&[], true, false, true, false, 1),
    ];
    for (slugs, pending, support, exported, may_pend, expected) in cases {
        let names = |listed: bool| {
            listed
                .then(|| "A".to_owned())
                .into_iter()
                .collect::<BTreeSet<String>>()
        };
        let mut pages = BTreeMap::new();
        if !slugs.is_empty() {
            pages.insert("A", slugs.to_vec());
        }
        let accounts = Accounts {
            key: "widgets",
            path: "flui::widgets",
            exports: &names(exported),
            pages: &pages,
            pending: &names(pending),
            support: &names(support),
            ceiling: &names(may_pend),
        };
        let failures = accounts.failures();
        assert_eq!(
            failures.len(),
            expected,
            "pages {slugs:?}, pending {pending}, support {support}, exported {exported}, may pend {may_pend}: {failures:?}"
        );
    }
}

/// The reader on each form it takes, and its refusal of each form it does not.
#[test]
fn the_root_reader_reads_named_items_and_refuses_the_rest() {
    let read = |source: &str| {
        root_exports(source).map(|names| names.into_iter().collect::<Vec<String>>().join(" "))
    };
    let cases: [(&str, Result<&str, ()>); 26] = [
        ("pub use a::B;", Ok("B")),
        ("pub use a::{B, c::D, E as F};", Ok("B D F")),
        ("pub use a::{\n    B, C,\n};\npub use d::E;", Ok("B C E")),
        ("pub use a::{B, c::{D, E}};", Ok("B D E")),
        ("#[cfg(feature = \"x\")]\npub use a::B;", Ok("B")),
        ("#[doc(hidden)]\npub use a::B;\npub use a::C;", Ok("C")),
        ("#[cfg(x)]\n#[doc(hidden)]\npub mod a;\npub mod b;", Ok("b")),
        (
            "pub mod prelude {\n    pub use a::B;\n}\nmod c;\nuse d::E;",
            Ok(""),
        ),
        ("pub(crate) use a::B;\npub mod particles;", Ok("particles")),
        ("pub use a::*;", Err(())),
        ("pub fn build() {}", Err(())),
        ("#[macro_export]\nmacro_rules! m { () => {} }", Err(())),
        ("#[cfg(any(\n    a,\n    b,\n))]\npub use a::B;", Ok("B")),
        (
            "#[doc(hidden)]\n#[cfg(any(\n    a,\n))]\npub use a::B;\npub use a::C;",
            Ok("C"),
        ),
        ("pub use a::B; // why\npub use c::D;", Err(())),
        ("pub use a::{\n    B, // why\n    C,\n};", Err(())),
        ("pub use a::{\n    B,\n}; // why\npub use c::D;", Err(())),
        ("pub use a::B; pub use c::D;", Err(())),
        ("#[cfg(x)] pub use a::B;", Err(())),
        ("#[doc(hidden)] pub use a::B;\npub use a::C;", Err(())),
        ("pub mod a; // why", Err(())),
        ("pub use a::{self, B};", Err(())),
        ("pub use a::B as _;", Err(())),
        ("pub use a::{B, C}};", Err(())),
        ("pub use a::{B, C;", Err(())),
        ("pub use a::{\n    B,", Err(())),
    ];
    for (source, expected) in cases {
        assert_eq!(
            read(source).as_deref().map_err(|_| ()),
            expected,
            "{source}"
        );
    }
}

#[test]
fn every_page_has_a_unique_slug_and_something_to_show() {
    let mut slugs = BTreeSet::new();
    let mut count = 0_usize;
    for page in flui_gallery::pages() {
        count += 1;
        assert!(
            !page.slug.is_empty()
                && page.slug.split('-').all(|word| !word.is_empty()
                    && word
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())),
            "`{}` is not lower-case words joined by `-`",
            page.slug
        );
        assert!(
            slugs.insert(page.slug),
            "two pages have the slug `{}`",
            page.slug
        );
        assert!(
            !page.shows.is_empty(),
            "page `{}` shows no catalog name",
            page.slug
        );
        assert!(
            !page.stories.is_empty(),
            "page `{}` has no story",
            page.slug
        );
        assert!(
            flui_gallery::page(page.slug).is_some_and(|found| std::ptr::eq(found, page)),
            "the slug `{}` does not find its page",
            page.slug
        );
    }
    assert!(count > 0, "the gallery has no page");
    assert!(flui_gallery::page("no-such-page").is_none());
}
