//! Every name a catalog root exports is shown by a gallery page or classified in
//! `coverage.toml` (ADR-0409 §3).
//!
//! The reader of a root takes the forms the three roots are written in: an item at column 0,
//! `pub use` of a tree of names and `pub mod`. A root written in a form it does not read (a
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
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Err(format!("`{tree}`: not a name the reader understands"));
    }
    names.insert(name.to_owned());
    Ok(())
}

/// The public names of a catalog root: what its column-0 `pub use` and `pub mod` items bring,
/// without the items under `#[doc(hidden)]` and without the prelude, which names again what
/// the root already exports.
fn root_exports(source: &str) -> Result<BTreeSet<String>, String> {
    let mut names = BTreeSet::new();
    let mut hidden = false;
    let mut exported_macro = false;
    let mut pending_use: Option<(String, bool)> = None;
    for line in source.lines() {
        if let Some((mut text, skip)) = pending_use.take() {
            text.push(' ');
            text.push_str(line.trim());
            if line.trim_end().ends_with(';') {
                if !skip {
                    use_tree_names(text.trim_end_matches(';'), &mut names)?;
                }
            } else {
                pending_use = Some((text, skip));
            }
            continue;
        }
        // Only an item at column 0 is the root's own.
        if line.is_empty() || line.starts_with(char::is_whitespace) || line.starts_with("//") {
            continue;
        }
        if line.starts_with('#') {
            hidden |= line.starts_with("#[doc(hidden)]");
            exported_macro |= line.starts_with("#[macro_export]");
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
            if line.trim_end().ends_with(';') {
                if !was_hidden {
                    use_tree_names(tree.trim_end().trim_end_matches(';'), &mut names)?;
                }
            } else {
                pending_use = Some((tree.to_owned(), was_hidden));
            }
        } else if let Some(module) = item.strip_prefix("mod ") {
            let name = module.trim_end_matches([' ', ';', '{']);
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

/// A list of `coverage.toml`, which is kept sorted and without repeats so that two changes
/// to it merge.
fn listed(table: &toml::Table, catalog: &str, list: &str) -> Result<BTreeSet<String>, String> {
    let Some(values) = table.get(catalog).and_then(|c| c.get(list)) else {
        // `pending` is deleted once it is empty.
        return Ok(BTreeSet::new());
    };
    let values = values
        .as_array()
        .ok_or_else(|| format!("[{catalog}] {list} is not an array"))?;
    let mut names = Vec::new();
    for value in values {
        names.push(
            value
                .as_str()
                .ok_or_else(|| format!("[{catalog}] {list} holds {value}, not a name"))?
                .to_owned(),
        );
    }
    if !names.is_sorted_by(|a, b| a < b) {
        return Err(format!(
            "[{catalog}] {list} is not sorted, or names something twice"
        ));
    }
    Ok(names.into_iter().collect::<BTreeSet<String>>())
}

/// The names a catalog's pages show, with the page that shows each.
fn shown(catalog: Catalog) -> BTreeMap<&'static str, &'static str> {
    let mut names = BTreeMap::new();
    let sections = SECTIONS.iter().filter(|section| section.catalog == catalog);
    for page in sections
        .flat_map(|section| section.families)
        .flat_map(|family| family.pages)
    {
        for &name in page.shows {
            names.insert(name, page.slug);
        }
    }
    names
}

#[test]
fn every_catalog_export_is_shown_or_classified() {
    let table = COVERAGE
        .parse::<toml::Table>()
        .expect("coverage.toml is a TOML table");
    let mut failures = Vec::new();
    for (catalog, key, path, source) in ROOTS {
        let exports = root_exports(source).unwrap_or_else(|why| panic!("{path}: {why}"));
        let pending = listed(&table, key, "pending").unwrap_or_else(|why| panic!("{why}"));
        let support = listed(&table, key, "support").unwrap_or_else(|why| panic!("{why}"));
        let pages = shown(catalog);

        for name in &exports {
            let places = [
                pages
                    .get(name.as_str())
                    .map(|slug| format!("page `{slug}`")),
                pending.contains(name).then(|| "`pending`".to_owned()),
                support.contains(name).then(|| "`support`".to_owned()),
            ];
            let places = places.into_iter().flatten().collect::<Vec<String>>();
            match places.as_slice() {
                [_] => {}
                [] => failures.push(format!(
                    "{path}::{name} has no gallery page. A view gets a page under \
                     examples/gallery/src/pages/{key}/ whose `shows!` names it; a name that \
                     is not a view goes to [{key}] support in examples/gallery/coverage.toml."
                )),
                several => failures.push(format!(
                    "{path}::{name} is accounted for {} times ({}): keep the page, or the \
                     one list that fits.",
                    several.len(),
                    several.join(", ")
                )),
            }
        }
        for name in pending.iter().chain(&support) {
            if !exports.contains(name) {
                failures.push(format!(
                    "[{key}] of coverage.toml lists {name}, which {path} does not export: \
                     remove the line."
                ));
            }
        }
        for (name, slug) in &pages {
            // `shows!` resolved the name, so it exists; it is only not a root export the
            // reader counts (a hidden item).
            if !exports.contains(*name) {
                failures.push(format!(
                    "page `{slug}` shows {path}::{name}, which is not a public name of the root."
                ));
            }
        }
    }
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

/// The reader on each form it takes, and its refusal of each form it does not.
#[test]
fn the_root_reader_reads_named_items_and_refuses_the_rest() {
    let read = |source: &str| {
        root_exports(source).map(|names| names.into_iter().collect::<Vec<String>>().join(" "))
    };
    let cases: [(&str, Result<&str, ()>); 12] = [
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
