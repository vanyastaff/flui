//! Every name a catalog root exports is shown by a gallery page or classified in
//! `coverage.toml` (ADR-0409 §3).
//!
//! The reader of a root takes the forms the three roots are written in: an item at column 0,
//! `pub use` of a tree of names and `pub mod`, each ending its line. A root written in a form it does not read (a
//! glob, an item defined in the root, a macro an attribute exports) fails the test and does not pass
//! unread.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use flui_gallery::{Catalog, SECTIONS};

/// A catalog, its key in `coverage.toml`, its path in the facade, its root's source and the
/// directory of its sources from the gallery's manifest.
const ROOTS: [(Catalog, &str, &str, &str, &str); 3] = [
    (
        Catalog::Widgets,
        "widgets",
        "flui::widgets",
        include_str!("../../../crates/flui-widgets/src/lib.rs"),
        "../../crates/flui-widgets/src",
    ),
    (
        Catalog::Material,
        "material",
        "flui::material",
        include_str!("../../../packages/flui-material/src/lib.rs"),
        "../../packages/flui-material/src",
    ),
    (
        Catalog::Cupertino,
        "cupertino",
        "flui::cupertino",
        include_str!("../../../packages/flui-cupertino/src/lib.rs"),
        "../../packages/flui-cupertino/src",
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
/// without the items under `#[doc(hidden)]` and without the prelude: a catalog's names are those
/// of its root, and the prelude names some of them again beside names of other crates.
///
/// An attribute has its line to itself and an item ends its line: a comment after an item, a
/// second item on its line or an item after an attribute is refused, since the reader would
/// take the line for something else and lose a name.
fn root_exports(source: &str) -> Result<BTreeSet<String>, String> {
    let mut names = BTreeSet::new();
    let mut hidden = false;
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
        // `#[macro_export]`, alone or inside a `cfg_attr` on one line or several.
        if line.contains("macro_export") && !line.trim_start().starts_with("//") {
            return Err(format!(
                "`{}`: the reader does not take an exported macro",
                line.trim()
            ));
        }
        // Only an item at column 0 is the root's own.
        if line.is_empty() || line.starts_with(char::is_whitespace) || line.starts_with("//") {
            continue;
        }
        let line = line.trim_end();
        if line.starts_with('#') {
            // An attribute closes on its line or goes on to the next: `#[cfg_attr(`.
            if !line.ends_with([']', '(', ',']) {
                return Err(format!(
                    "`{line}`: an attribute has its line to itself, and its item the next"
                ));
            }
            // A name is counted on every target, so only a feature may gate it (ADR-0409 §1).
            if line.starts_with("#[cfg(") && !line.starts_with("#[cfg(feature = ") {
                return Err(format!(
                    "`{line}`: a root item may be gated by one feature, and by nothing else"
                ));
            }
            hidden |= line.starts_with("#[doc(hidden)]");
            continue;
        }
        if !line.starts_with(char::is_alphabetic) {
            // The closing line of an attribute that spans several: `)]`.
            continue;
        }
        let was_hidden = std::mem::take(&mut hidden);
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

/// The views one source file declares, as their text says.
fn views_in(source: &str, views: &mut BTreeSet<String>) {
    let mut derived = false;
    for line in source.lines() {
        let line = line.trim();
        let name_at = |rest: &str| {
            rest.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .next()
                .filter(|name| is_name(name))
                .map(str::to_owned)
        };
        if let Some((head, rest)) = line.split_once(" for ")
            && head.starts_with("impl")
            && head.ends_with("View")
        {
            views.extend(name_at(rest));
        }
        if line.starts_with("#[derive(") {
            // `ViewValue` compares a value; it declares no view.
            derived = line
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|name| name.ends_with("View"));
        } else if let Some(rest) = line
            .strip_prefix("pub struct ")
            .or_else(|| line.strip_prefix("struct "))
        {
            if std::mem::take(&mut derived) {
                views.extend(name_at(rest));
            }
        } else if !line.starts_with('#') && !line.starts_with("//") {
            derived = false;
        }
    }
}

/// The types one source file gives a place in the code where they were made: a struct with a
/// `CreationSite` field, or an impl that writes `creation_site`. The compiler reports such a
/// field that nothing reads, as one is whose view does not answer it.
fn sited_in(source: &str, sited: &mut BTreeSet<String>) {
    let mut item = None;
    for line in source.lines() {
        let rest = line.strip_prefix("pub struct ").or_else(|| {
            let (_, rest) = line.strip_prefix("impl")?.split_once(" for ")?;
            Some(rest)
        });
        if let Some(rest) = rest {
            item = rest
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .next()
                .filter(|name| is_name(name));
        }
        let line = line.trim();
        if line.ends_with(": CreationSite,") || line.starts_with("fn creation_site(") {
            sited.extend(item.map(str::to_owned));
        }
    }
}

/// The constructors one source file writes without `#[track_caller]`, each as its type and its
/// name: a function of a type at column 0 that takes no `self` and answers `Self`, or an `Option`
/// or a `Result` of it. The site such
/// a one records is its own line, or the line of another constructor it calls.
fn untracked_in(source: &str, untracked: &mut Vec<(String, String)>) {
    let mut lines = source.lines();
    let (mut item, mut tracked) = (None, false);
    while let Some(line) = lines.next() {
        if let Some(head) = line.strip_prefix("impl") {
            // `impl<C: Seq> Row<C> {` and `impl Default for Row {` are both of `Row`.
            let mut depth = 0_usize;
            let of = head.split_once(" for ").map_or_else(
                || {
                    head.trim_start_matches(|c| {
                        match c {
                            '<' => depth += 1,
                            '>' => depth = depth.saturating_sub(1),
                            _ => return depth > 0,
                        }
                        true
                    })
                },
                |(_, name)| name,
            );
            item = of
                .trim_start()
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .next();
        }
        let Some(inner) = line
            .strip_prefix("    ")
            .filter(|line| !line.starts_with(' '))
        else {
            continue;
        };
        if inner.starts_with('#') || inner.starts_with("//") {
            tracked |= inner == "#[track_caller]";
            continue;
        }
        let was_tracked = std::mem::take(&mut tracked);
        let Some((_, rest)) = inner.split_once("fn ") else {
            continue;
        };
        let mut signature = rest.to_owned();
        while !signature.contains(['{', ';']) {
            let Some(more) = lines.next() else { break };
            signature.push_str(more.trim());
        }
        let name = signature.split(['(', '<']).next().unwrap_or_default();
        let takes_self = signature
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|word| word == "self");
        if let Some(item) = item
            && !was_tracked
            && !takes_self
            && ["-> Self", "-> Option<Self", "-> Result<Self"]
                .iter()
                .any(|answer| signature.contains(answer))
        {
            untracked.push((item.to_owned(), name.to_owned()));
        }
    }
}

/// What the sources of the catalog at `sources`, from the gallery's manifest, declare.
fn declared(sources: &str) -> Declared {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(sources);
    let mut declared = Declared::default();
    declared
        .read(&dir)
        .unwrap_or_else(|why| panic!("{}: {why}", dir.display()));
    declared
}

/// What the sources of a catalog say about its types, as far as their text does.
#[derive(Default)]
struct Declared {
    /// The type of an `impl … View for Name` and the struct under a derive of a view trait. The
    /// text misses views (a generic impl over a parameter, an alias), so the set only ever refuses
    /// a name.
    views: BTreeSet<String>,
    /// The types that say where they were made ([`sited_in`]).
    sited: BTreeSet<String>,
    /// The constructors that do not record their caller ([`untracked_in`]).
    untracked: Vec<(String, String)>,
}

impl Declared {
    /// Reads every source file under `dir`.
    fn read(&mut self, dir: &Path) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                self.read(&path)?;
                continue;
            }
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path)?;
            views_in(&source, &mut self.views);
            sited_in(&source, &mut self.sited);
            if source.contains(": CreationSite,") {
                untracked_in(&source, &mut self.untracked);
            }
        }
        Ok(())
    }
}

/// The names a catalog's pages show, with every page that shows each.
fn shown(catalog: Catalog) -> BTreeMap<&'static str, Vec<&'static str>> {
    let mut names = BTreeMap::<&str, Vec<&str>>::new();
    let sections = SECTIONS.iter().filter(|section| section.catalog == catalog);
    for page in sections
        .flat_map(|section| section.families)
        .flat_map(|family| family.pages)
    {
        for &name in page.shows.names() {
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
    for (catalog, key, path, source, sources) in ROOTS {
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
        };
        failures.extend(accounts.failures());
        let declared = declared(sources);
        for name in support.intersection(&declared.views) {
            failures.push(format!(
                "[{key}] support of coverage.toml lists {name}, which the sources of {path} \
                 declare as a view: a view has a page."
            ));
        }
    }
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

/// Every view a catalog exports has a field for the place it was made at, and every constructor
/// of it records its caller there, so that an inspector, a rebuild profile and an error lead to
/// the line that made it. `every_page_opens_at_its_route_and_settles` reads the places of the
/// views the pages build.
#[test]
fn every_exported_view_says_where_it_was_made() {
    let mut failures = Vec::new();
    for (_, _, path, source, sources) in ROOTS {
        let exports = root_exports(source).unwrap_or_else(|why| panic!("{path}: {why}"));
        let declared = declared(sources);
        for name in exports.intersection(&declared.views) {
            if !declared.sited.contains(name) {
                failures.push(format!(
                    "{path}::{name} needs a field `site: CreationSite` that its constructors fill \
                     with `CreationSite::here()`"
                ));
            }
            let untracked = declared.untracked.iter().filter(|(of, _)| of == name);
            failures.extend(untracked.map(|(_, constructor)| {
                format!("{path}::{name}::{constructor} needs `#[track_caller]`")
            }));
        }
    }
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

/// A row of `a_name_is_accounted_for_exactly_once`.
type Case = (&'static [&'static str], bool, bool, bool, usize);

/// A name passes in exactly one place. Each row is the pages that show `A`, whether `pending`
/// and `support` list it, whether the root exports it, and how many failures that gives.
#[test]
fn a_name_is_accounted_for_exactly_once() {
    let cases: [Case; 9] = [
        (&["a"], false, false, true, 0),
        (&[], true, false, true, 0),
        (&[], false, true, true, 0),
        (&[], false, false, true, 1),
        (&["a", "b"], false, false, true, 1),
        (&["a"], true, false, true, 1),
        (&[], true, true, true, 1),
        (&[], true, false, false, 1),
        (&["a"], false, false, false, 1),
    ];
    for (slugs, pending, support, exported, expected) in cases {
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
        };
        let failures = accounts.failures();
        assert_eq!(
            failures.len(),
            expected,
            "pages {slugs:?}, pending {pending}, support {support}, exported {exported}: {failures:?}"
        );
    }
}

/// The reader on each form it takes, and its refusal of each form it does not.
#[test]
fn the_root_reader_reads_named_items_and_refuses_the_rest() {
    let read = |source: &str| {
        root_exports(source).map(|names| names.into_iter().collect::<Vec<String>>().join(" "))
    };
    let cases: [(&str, Result<&str, ()>); 32] = [
        ("pub use a::B;", Ok("B")),
        ("pub use a::B; ", Ok("B")),
        ("#[cfg_attr(a,\n    b)]\npub use a::B;", Ok("B")),
        ("pub use a::{B, c::D, E as F};", Ok("B D F")),
        ("pub use a::{\n    B, C,\n};\npub use d::E;", Ok("B C E")),
        ("pub use a::{B, c::{D, E}};", Ok("B D E")),
        ("#[cfg(feature = \"x\")]\npub use a::B;", Ok("B")),
        ("#[doc(hidden)]\npub use a::B;\npub use a::C;", Ok("C")),
        (
            "#[cfg(feature = \"x\")]\n#[doc(hidden)]\npub mod a;\npub mod b;",
            Ok("b"),
        ),
        (
            "pub mod prelude {\n    pub use a::B;\n}\nmod c;\nuse d::E;",
            Ok(""),
        ),
        ("pub(crate) use a::B;\npub mod particles;", Ok("particles")),
        ("pub use a::*;", Err(())),
        ("pub fn build() {}", Err(())),
        ("#[macro_export]\nmacro_rules! m { () => {} }", Err(())),
        (
            "#[cfg_attr(feature = \"x\", macro_export)]\nmacro_rules! m { () => {} }",
            Err(()),
        ),
        (
            "#[cfg_attr(\n    feature = \"x\",\n    macro_export\n)]\nmacro_rules! m { () => {} }",
            Err(()),
        ),
        ("#[cfg_attr(\n    a,\n    b,\n)]\npub use a::B;", Ok("B")),
        ("#[cfg(target_arch = \"wasm32\")]\npub use a::B;", Err(())),
        ("#[cfg(any(feature = \"x\", unix))]\npub use a::B;", Err(())),
        (
            "#[doc(hidden)]\n#[cfg_attr(\n    a,\n)]\npub use a::B;\npub use a::C;",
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
            !page.shows.names().is_empty(),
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

/// The text forms a view is declared in, and the forms that declare none.
#[test]
fn the_view_reader_finds_impls_and_derives() {
    let cases = [
        ("impl View for Opacity {", "Opacity"),
        ("impl<C: Children> StatelessView for Row<C> {", "Row"),
        ("    impl RenderView for Inner {", "Inner"),
        (
            "#[derive(Clone, StatelessView)]\n#[must_use]\npub struct Card {",
            "Card",
        ),
        ("#[derive(Debug, StatefulView)]\nstruct Menu;", "Menu"),
        ("#[derive(Clone, Debug)]\npub struct MenuController {", ""),
        (
            "#[derive(Clone, PartialEq, ViewValue)]\npub struct Speed(f64);",
            "",
        ),
        ("impl From<BoxedView> for Slot {", ""),
        ("impl ViewState<Menu> for MenuState {", ""),
        (
            "#[derive(Clone, StatelessView)]\nconst A: u8 = 0;\npub struct B;",
            "",
        ),
    ];
    for (source, expected) in cases {
        let mut views = BTreeSet::new();
        views_in(source, &mut views);
        let found = views.into_iter().collect::<Vec<String>>().join(" ");
        assert_eq!(found, expected, "{source}");
    }
}

/// The forms that give a type the place it was made at, and a neighbour that has none.
#[test]
fn the_site_reader_finds_fields_and_impls() {
    let cases = [
        (
            "pub struct Card {\n    #[view(site)]\n    site: CreationSite,\n}\npub struct Bare;",
            "Card",
        ),
        (
            "impl View for LinkedText {\n    fn creation_site(&self) -> CreationSite {",
            "LinkedText",
        ),
        (
            "impl<T: Clone> View for Field<T> {\n    fn creation_site(&self) -> CreationSite {",
            "Field",
        ),
        ("pub struct Bare {\n    child: BoxedView,\n}", ""),
        (
            "pub struct Bare;\nimpl Card {\n    fn at(site: CreationSite) {}",
            "",
        ),
    ];
    for (source, expected) in cases {
        let mut sited = BTreeSet::new();
        sited_in(source, &mut sited);
        let found = sited.into_iter().collect::<Vec<String>>().join(" ");
        assert_eq!(found, expected, "{source}");
    }
}

/// The constructors the reader takes, and the functions beside them that make no view.
#[test]
fn the_constructor_reader_finds_what_records_no_caller() {
    let cases = [
        ("impl Card {\n    pub fn new() -> Self {", "Card::new"),
        (
            "impl Card {\n    pub(crate) const fn of(a: u8) -> Self {",
            "Card::of",
        ),
        (
            "impl<C: Seq> Row<C> {\n    pub fn new(children: C) -> Self {",
            "Row::new",
        ),
        (
            "impl Default for Card {\n    fn default() -> Self {",
            "Card::default",
        ),
        (
            "impl Card {\n    pub fn try_of(\n        a: u8,\n    ) -> Result<Self, Refused> {",
            "Card::try_of",
        ),
        (
            "impl Card {\n    fn long<V>(\n        child: V,\n    ) -> Self {",
            "Card::long",
        ),
        (
            "impl Card {\n    #[track_caller]\n    #[must_use]\n    pub fn new() -> Self {",
            "",
        ),
        (
            "impl Card {\n    pub fn child(mut self, a: u8) -> Self {",
            "",
        ),
        ("impl Card {\n    pub fn color() -> Color {", ""),
    ];
    for (source, expected) in cases {
        let mut untracked = Vec::new();
        untracked_in(source, &mut untracked);
        let found = untracked
            .into_iter()
            .map(|(of, name)| format!("{of}::{name}"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(found, expected, "{source}");
    }
}

/// A row of `the_lists_are_sorted_whole_and_named_once`: a `coverage.toml`, then the names
/// its `pending` and its `support` give for the catalog `w`, or a refusal.
type Lists = (
    &'static str,
    Result<&'static str, ()>,
    Result<&'static str, ()>,
);

/// The lists of `coverage.toml` on the forms they take and on each form they refuse.
#[test]
fn the_lists_are_sorted_whole_and_named_once() {
    let cases: [Lists; 11] = [
        (
            "[w]\nsupport = [\"A\", \"B\"]\n[w.pending]\nx = [\"C\"]\ny = [\"D\", \"E\"]",
            Ok("C D E"),
            Ok("A B"),
        ),
        ("[w]\nsupport = []", Ok(""), Ok("")),
        ("[w]\nsupport = [\"B\", \"A\"]", Ok(""), Err(())),
        ("[w]\nsupport = [\"A\", \"A\"]", Ok(""), Err(())),
        ("[w]\nsupport = [1]", Ok(""), Err(())),
        ("[w]\nsupport = \"A\"", Ok(""), Err(())),
        ("[w.pending]\nx = [\"C\"]", Ok("C"), Err(())),
        ("[w]\nsupport = []\n[w.pending]\nx = []", Err(()), Ok("")),
        (
            "[w]\nsupport = []\n[w.pending]\nx = [\"C\"]\ny = [\"C\"]",
            Err(()),
            Ok(""),
        ),
        (
            "[w]\nsupport = []\n[w.pending]\nx = [\"D\", \"C\"]",
            Err(()),
            Ok(""),
        ),
        ("[w]\nsupport = []\npending = [\"C\"]", Err(()), Ok("")),
    ];
    let joined = |names: Result<BTreeSet<String>, String>| {
        names
            .map(|names| names.into_iter().collect::<Vec<String>>().join(" "))
            .map_err(|_| ())
    };
    for (source, pending_names, support_names) in cases {
        let table = source.parse::<toml::Table>().expect("the case is TOML");
        assert_eq!(
            joined(pending(&table, "w")).as_deref(),
            pending_names.as_ref().copied(),
            "pending of {source}"
        );
        assert_eq!(
            joined(support(&table, "w")).as_deref(),
            support_names.as_ref().copied(),
            "support of {source}"
        );
    }
}
