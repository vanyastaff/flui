//! What of a source is built for its tests alone, which says nothing of how much of an app its tests
//! run.

use std::ops::RangeInclusive;
use std::path::{Component, Path, PathBuf};

use cargo_platform::{Cfg, CfgExpr};
use syn::visit::{self, Visit};

/// The parts of a source that a build without tests leaves out.
#[derive(Debug, Default)]
pub(super) struct TestOnly {
    lines: Vec<RangeInclusive<u32>>,
    /// The modules in files of their own, each by its file without the extension. The modules
    /// within one are in the directory of that name.
    modules: Vec<PathBuf>,
}

impl TestOnly {
    /// Of `source`, the text of `file`, which `is_root` of a crate; nothing of one that does not
    /// parse.
    pub(super) fn of(source: &str, file: &Path, is_root: bool) -> Self {
        let mut found = Self::default();
        let Ok(parsed) = syn::parse_file(source) else {
            return found;
        };
        if parsed.attrs.iter().any(is_for_tests) {
            found.lines.push(1..=u32::MAX);
            return found;
        }
        let beside = file.parent().unwrap_or(Path::new(""));
        let is_named_for_its_directory =
            is_root || file.file_name().is_some_and(|name| name == "mod.rs");
        let modules = match file.file_stem() {
            Some(name) if !is_named_for_its_directory => beside.join(name),
            _ => beside.to_path_buf(),
        };
        let mut search = Search {
            found: &mut found,
            beside,
            modules,
            is_in_a_module: false,
        };
        search.visit_file(&parsed);
        found
    }

    pub(super) fn holds_line(&self, line: u32) -> bool {
        self.lines.iter().any(|lines| lines.contains(&line))
    }

    /// Whether `file` is of one of the modules.
    pub(super) fn holds_file(&self, file: &Path) -> bool {
        self.modules
            .iter()
            .any(|module| file.with_extension("") == *module || file.starts_with(module))
    }
}

struct Search<'a> {
    found: &'a mut TestOnly,
    /// The directory the file is in.
    beside: &'a Path,
    /// The directory the files of the modules declared here are in.
    modules: PathBuf,
    is_in_a_module: bool,
}

impl Search<'_> {
    /// Keeps `part` where `attributes` leave it out of a build without tests; whether they do.
    fn takes(&mut self, attributes: &[syn::Attribute], part: &impl syn::spanned::Spanned) -> bool {
        let is_for_tests = attributes.iter().any(is_for_tests);
        if is_for_tests {
            let span = part.span();
            let line = |line: usize| u32::try_from(line).unwrap_or(u32::MAX);
            self.found
                .lines
                .push(line(span.start().line)..=line(span.end().line));
        }
        is_for_tests
    }
}

impl<'ast> Visit<'ast> for Search<'_> {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if !self.takes(attributes_of(item), item) {
            visit::visit_item(self, item);
        } else if let syn::Item::Mod(module) = item
            && module.content.is_none()
        {
            let named = module.attrs.iter().find_map(path_of);
            self.found.modules.push(match named {
                // Within a module it is read against the directory of that one's files.
                Some(named) if self.is_in_a_module => joined(&self.modules, &named),
                Some(named) => joined(self.beside, &named),
                None => self
                    .modules
                    .join(syn::ext::IdentExt::unraw(&module.ident).to_string()),
            });
        }
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        let within = self
            .modules
            .join(syn::ext::IdentExt::unraw(&module.ident).to_string());
        let outer = std::mem::replace(&mut self.modules, within);
        let was_in_one = std::mem::replace(&mut self.is_in_a_module, true);
        visit::visit_item_mod(self, module);
        self.modules = outer;
        self.is_in_a_module = was_in_one;
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        let attributes: &[syn::Attribute] = match item {
            syn::ImplItem::Const(item) => &item.attrs,
            syn::ImplItem::Fn(item) => &item.attrs,
            syn::ImplItem::Macro(item) => &item.attrs,
            _ => &[],
        };
        if !self.takes(attributes, item) {
            visit::visit_impl_item(self, item);
        }
    }

    fn visit_trait_item(&mut self, item: &'ast syn::TraitItem) {
        let attributes: &[syn::Attribute] = match item {
            syn::TraitItem::Const(item) => &item.attrs,
            syn::TraitItem::Fn(item) => &item.attrs,
            syn::TraitItem::Macro(item) => &item.attrs,
            _ => &[],
        };
        if !self.takes(attributes, item) {
            visit::visit_trait_item(self, item);
        }
    }

    fn visit_local(&mut self, statement: &'ast syn::Local) {
        if !self.takes(&statement.attrs, statement) {
            visit::visit_local(self, statement);
        }
    }

    fn visit_expr_block(&mut self, block: &'ast syn::ExprBlock) {
        if !self.takes(&block.attrs, block) {
            visit::visit_expr_block(self, block);
        }
    }
}

fn attributes_of(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Const(item) => &item.attrs,
        syn::Item::Enum(item) => &item.attrs,
        syn::Item::Fn(item) => &item.attrs,
        syn::Item::Impl(item) => &item.attrs,
        syn::Item::Macro(item) => &item.attrs,
        syn::Item::Mod(item) => &item.attrs,
        syn::Item::Static(item) => &item.attrs,
        syn::Item::Struct(item) => &item.attrs,
        syn::Item::Trait(item) => &item.attrs,
        // No line of another item runs.
        _ => &[],
    }
}

/// Whether what has `attribute` is left out of a build without tests: a `cfg` that then does not
/// hold, or the attribute that makes a function a test, whoever's it is (`#[tokio::test]`).
fn is_for_tests(attribute: &syn::Attribute) -> bool {
    let path = attribute.path();
    if path.is_ident("cfg") {
        let syn::Meta::List(list) = &attribute.meta else {
            return false;
        };
        let condition = list.tokens.to_string();
        return condition
            .trim_end_matches([',', ' '])
            .parse::<CfgExpr>()
            .is_ok_and(|condition| needs_tests(&condition));
    }
    path.segments
        .last()
        .is_some_and(|last| last.ident == "test")
}

/// Whether `condition` holds in a build of the tests alone.
fn needs_tests(condition: &CfgExpr) -> bool {
    match condition {
        CfgExpr::Value(Cfg::Name(name)) => name.name == "test",
        CfgExpr::All(all) => all.iter().any(needs_tests),
        CfgExpr::Any(any) => !any.is_empty() && any.iter().all(needs_tests),
        CfgExpr::Value(Cfg::KeyPair(..)) | CfgExpr::Not(_) | CfgExpr::True | CfgExpr::False => {
            false
        }
    }
}

/// The file `#[path = "…"]` names, without its extension.
fn path_of(attribute: &syn::Attribute) -> Option<PathBuf> {
    let syn::Meta::NameValue(named) = &attribute.meta else {
        return None;
    };
    match &named.value {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(path),
            ..
        }) if named.path.is_ident("path") => Some(Path::new(&path.value()).with_extension("")),
        _ => None,
    }
}

/// `path` read against `directory`, with no `..` left in it: a file is known by its canonical name.
fn joined(directory: &Path, path: &Path) -> PathBuf {
    let mut joined = directory.to_path_buf();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                joined.pop();
            }
            Component::CurDir => {}
            part => joined.push(part),
        }
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines of `source` that are built for tests alone.
    fn test_lines(source: &str) -> Vec<u32> {
        let found = TestOnly::of(source, Path::new("src/lib.rs"), true);
        let lines = u32::try_from(source.lines().count()).expect("a short source");
        (1..=lines).filter(|&line| found.holds_line(line)).collect()
    }

    #[test]
    fn a_part_is_the_tests_where_a_build_without_them_leaves_it_out() {
        for (source, expected) in [
            (
                "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn b() {}\n}\nfn c() {}",
                &[2, 3, 4, 5][..],
            ),
            ("#[cfg(all(test, unix))]\nfn a() {}\nfn b() {}", &[1, 2]),
            ("#[cfg(any(test, feature = \"testing\"))]\nfn a() {}", &[]),
            ("#[cfg(not(test))]\nfn a() {}", &[]),
            (
                "#[test]\nfn a() {}\n#[tokio::test]\nasync fn b() {}",
                &[1, 2, 3, 4],
            ),
            (
                "struct A;\nimpl A {\n    #[cfg(test)]\n    fn a() {}\n    fn b() {}\n}",
                &[3, 4],
            ),
            (
                "fn a() {\n    #[cfg(test)]\n    let b = 1;\n    #[cfg(test)]\n    {\n        c();\n    }\n    d();\n}",
                &[2, 3, 4, 5, 6, 7],
            ),
            ("mod a {\n    #[cfg(test)]\n    fn b() {}\n}", &[2, 3]),
            ("#![cfg(test)]\nfn a() {}", &[1, 2]),
            ("not rust {", &[]),
        ] {
            assert_eq!(test_lines(source), expected, "{source}");
        }
    }

    #[test]
    fn a_module_of_tests_is_found_in_the_file_it_is_in() {
        let declared = "#[cfg(test)]\nmod tests;\nmod shown;\n";
        let named = "#[cfg(test)]\n#[path = \"checks/all.rs\"]\nmod tests;\n";
        let above = "#[cfg(test)]\n#[path = \"./../checks.rs\"]\nmod tests;\n";
        let within = "mod inner {\n    #[cfg(test)]\n    mod tests;\n}\n";
        for (file, is_root, source, its, other) in [
            ("src/lib.rs", true, declared, "src/tests.rs", "src/shown.rs"),
            (
                "src/lib.rs",
                true,
                declared,
                "src/tests/deep/one.rs",
                "src/tests_of/one.rs",
            ),
            (
                "src/cart/mod.rs",
                false,
                declared,
                "src/cart/tests.rs",
                "src/tests.rs",
            ),
            (
                "src/cart.rs",
                false,
                declared,
                "src/cart/tests/mod.rs",
                "src/tests.rs",
            ),
            (
                "src/cart.rs",
                false,
                named,
                "src/checks/all.rs",
                "src/checks/other.rs",
            ),
            ("src/cart.rs", false, above, "checks.rs", "src/checks.rs"),
            (
                "src/cart.rs",
                false,
                within,
                "src/cart/inner/tests.rs",
                "src/cart/tests.rs",
            ),
        ] {
            let found = TestOnly::of(source, Path::new(file), is_root);
            assert!(found.holds_file(Path::new(its)), "{file} holds {its}");
            assert!(!found.holds_file(Path::new(other)), "{file} holds {other}");
        }
    }
}
