//! The sources of an app, without what is built for its tests alone: that says nothing of how much
//! of the app its tests run.
//!
//! The modules are followed from the first source of each crate, as the compiler follows them: only
//! what declares a module tells where its file is, and whether it is there without the tests.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::{Component, Path, PathBuf};

use cargo_platform::{Cfg, CfgExpr};
use quote::ToTokens as _;
use syn::visit::{self, Visit};

/// The sources of an app's crates.
#[derive(Debug, Default)]
pub(super) struct AppSources {
    files: BTreeMap<PathBuf, (Of, ForTests)>,
    /// The files that were read, each with the directory its modules are in.
    followed: BTreeMap<(PathBuf, PathBuf), Option<Of>>,
}

/// What is known of the declaration of a file; of several the last here holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Of {
    /// None is seen: a macro may declare a module, and `include!` takes a file in without one.
    Unseen,
    /// The tests alone have the module.
    Tests,
    App,
}

/// What of a file a build without tests leaves out.
#[derive(Debug)]
enum ForTests {
    All,
    Lines(Vec<RangeInclusive<u32>>),
}

/// A file to read, with what its declaration tells.
#[derive(Debug)]
struct Source {
    file: PathBuf,
    /// Where the files of the modules it declares are.
    modules: PathBuf,
    of: Of,
}

impl AppSources {
    /// Those `sources` leads to, each with whether a crate starts in it. `read` gives the text of a
    /// file, and none where there is no such file. What does not parse holds nothing for tests.
    pub(super) fn of(
        sources: &BTreeMap<PathBuf, bool>,
        read: impl Fn(&Path) -> Option<String>,
    ) -> Self {
        let mut found = Self::default();
        for (file, _) in sources.iter().filter(|(_, is_first)| **is_first) {
            found.follow(Source::first(file, Of::App), &read);
        }
        for (file, _) in sources.iter().filter(|(_, is_first)| !**is_first) {
            found.follow(Source::alone(file), &read);
        }
        found
    }

    /// Reads `source` and the modules it leads to.
    fn follow(&mut self, source: Source, read: &impl Fn(&Path) -> Option<String>) {
        let mut waiting = vec![source];
        while let Some(source) = waiting.pop() {
            // Where two crates share a file, each may look for its modules in a place of its own.
            let followed = (source.file.clone(), source.modules.clone());
            let followed = self.followed.entry(followed).or_insert(None);
            if *followed >= Some(source.of) {
                continue;
            }
            *followed = Some(source.of);
            let Some(text) = read(&source.file) else {
                continue;
            };
            let mut search = Search::of(&source);
            if let Ok(parsed) = syn::parse_file(&text) {
                if parsed.attrs.iter().any(is_left_out) {
                    search.of = Of::Tests;
                }
                search.visit_file(&parsed);
            }
            let for_tests = match search.of {
                Of::Tests => ForTests::All,
                Of::App | Of::Unseen => ForTests::Lines(search.lines),
            };
            waiting.append(&mut search.declared);
            let known = self.files.get(&source.file).map(|(of, _)| *of);
            if known < Some(source.of) {
                self.files.insert(source.file, (source.of, for_tests));
            }
        }
    }

    /// Whether the `line` of `file` is of the app.
    pub(super) fn holds(&self, file: &Path, line: u32) -> bool {
        match self.files.get(file) {
            Some((_, ForTests::Lines(lines))) => !lines.iter().any(|lines| lines.contains(&line)),
            Some((_, ForTests::All)) | None => false,
        }
    }
}

impl Source {
    /// One whose modules are beside it: that of a crate, a `mod.rs`, or one `#[path]` names.
    fn first(file: &Path, of: Of) -> Self {
        Self {
            file: file.to_path_buf(),
            modules: file.parent().unwrap_or(Path::new("")).to_path_buf(),
            of,
        }
    }

    /// One no declaration of which is seen: its name tells where its modules are.
    fn alone(file: &Path) -> Self {
        let first = Self::first(file, Of::Unseen);
        if file.file_name().is_some_and(|name| name == "mod.rs") {
            return first;
        }
        Self {
            modules: file.with_extension(""),
            ..first
        }
    }
}

/// Reads one file.
#[derive(Debug)]
struct Search {
    lines: Vec<RangeInclusive<u32>>,
    /// The files its modules may be in.
    declared: Vec<Source>,
    /// The directory a `#[path]` is read against.
    beside: PathBuf,
    /// The directory the files of the modules declared here are in.
    modules: PathBuf,
    of: Of,
}

impl Search {
    fn of(source: &Source) -> Self {
        let beside = source.file.parent().unwrap_or(Path::new(""));
        Self {
            lines: Vec::new(),
            declared: Vec::new(),
            beside: beside.to_path_buf(),
            modules: source.modules.clone(),
            of: source.of,
        }
    }

    /// Visits `part` with `visit`, as what is for tests where one of `attributes` leaves it out of a
    /// build without them.
    fn within<'ast, P: syn::spanned::Spanned>(
        &mut self,
        attributes: &[syn::Attribute],
        part: &'ast P,
        visit: impl FnOnce(&mut Self, &'ast P),
    ) {
        let was_of = self.of;
        if was_of != Of::Tests && attributes.iter().any(is_left_out) {
            let span = part.span();
            let line = |line: usize| u32::try_from(line).unwrap_or(u32::MAX);
            let lines = line(span.start().line)..=line(span.end().line);
            self.lines.push(lines);
            self.of = Of::Tests;
        }
        visit(self, part);
        self.of = was_of;
    }

    /// Notes the files `module`, which is in another, may be in.
    fn declare(&mut self, module: &syn::ItemMod) {
        let of = self.of;
        for attribute in &module.attrs {
            paths_of(&attribute.meta, of, &mut |path, of| {
                let file = joined(&self.beside, path);
                self.declared.push(Source::first(&file, of));
            });
        }
        let modules = self.modules.join(name_of(module));
        let named = modules.with_extension("rs");
        self.declared
            .extend([named, modules.join("mod.rs")].map(|file| Source {
                file,
                modules: modules.clone(),
                of,
            }));
    }
}

fn name_of(module: &syn::ItemMod) -> String {
    syn::ext::IdentExt::unraw(&module.ident).to_string()
}

impl<'ast> Visit<'ast> for Search {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        self.within(attributes_of(item), item, visit::visit_item);
    }

    fn visit_item_mod(&mut self, module: &'ast syn::ItemMod) {
        if module.content.is_none() {
            self.declare(module);
            return;
        }
        let mut within = self.modules.join(name_of(module));
        for attribute in &module.attrs {
            paths_of(&attribute.meta, self.of, &mut |path, _| {
                within = joined(&self.beside, path);
            });
        }
        let modules = std::mem::replace(&mut self.modules, within.clone());
        let beside = std::mem::replace(&mut self.beside, within);
        visit::visit_item_mod(self, module);
        self.modules = modules;
        self.beside = beside;
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        let attributes: &[syn::Attribute] = match item {
            syn::ImplItem::Const(item) => &item.attrs,
            syn::ImplItem::Fn(item) => &item.attrs,
            syn::ImplItem::Macro(item) => &item.attrs,
            _ => &[],
        };
        self.within(attributes, item, visit::visit_impl_item);
    }

    fn visit_trait_item(&mut self, item: &'ast syn::TraitItem) {
        let attributes: &[syn::Attribute] = match item {
            syn::TraitItem::Const(item) => &item.attrs,
            syn::TraitItem::Fn(item) => &item.attrs,
            syn::TraitItem::Macro(item) => &item.attrs,
            _ => &[],
        };
        self.within(attributes, item, visit::visit_trait_item);
    }

    fn visit_stmt(&mut self, statement: &'ast syn::Stmt) {
        let attributes: &[syn::Attribute] = match statement {
            syn::Stmt::Local(statement) => &statement.attrs,
            syn::Stmt::Macro(statement) => &statement.attrs,
            syn::Stmt::Expr(expression, _) => attributes_of_expression(expression),
            syn::Stmt::Item(_) => &[],
        };
        self.within(attributes, statement, visit::visit_stmt);
    }

    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        self.within(&arm.attrs, arm, visit::visit_arm);
    }
}

/// The attributes of a statement that is `expression`.
fn attributes_of_expression(expression: &syn::Expr) -> &[syn::Attribute] {
    match expression {
        // They are those of what is most to the left.
        syn::Expr::Assign(expression) => attributes_of_expression(&expression.left),
        syn::Expr::Binary(expression) => attributes_of_expression(&expression.left),
        syn::Expr::Cast(expression) => attributes_of_expression(&expression.expr),
        syn::Expr::Await(expression) => &expression.attrs,
        syn::Expr::Block(expression) => &expression.attrs,
        syn::Expr::Call(expression) => &expression.attrs,
        syn::Expr::Field(expression) => &expression.attrs,
        syn::Expr::ForLoop(expression) => &expression.attrs,
        syn::Expr::If(expression) => &expression.attrs,
        syn::Expr::Index(expression) => &expression.attrs,
        syn::Expr::Loop(expression) => &expression.attrs,
        syn::Expr::Macro(expression) => &expression.attrs,
        syn::Expr::Match(expression) => &expression.attrs,
        syn::Expr::MethodCall(expression) => &expression.attrs,
        syn::Expr::Path(expression) => &expression.attrs,
        syn::Expr::Return(expression) => &expression.attrs,
        syn::Expr::Try(expression) => &expression.attrs,
        syn::Expr::Unary(expression) => &expression.attrs,
        syn::Expr::Unsafe(expression) => &expression.attrs,
        syn::Expr::While(expression) => &expression.attrs,
        _ => &[],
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
fn is_left_out(attribute: &syn::Attribute) -> bool {
    let path = attribute.path();
    if path.is_ident("cfg") {
        let syn::Meta::List(list) = &attribute.meta else {
            return false;
        };
        let condition = list.tokens.to_string();
        return is_of_tests(condition.trim_end_matches([',', ' ']));
    }
    path.segments
        .last()
        .is_some_and(|last| last.ident == "test")
}

/// Whether `condition`, that of a `cfg`, holds in a build of the tests alone.
fn is_of_tests(condition: &str) -> bool {
    let condition = condition.parse::<CfgExpr>();
    condition.is_ok_and(|condition| needs_tests(&condition))
}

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

/// Hands `each` the paths `attribute` names a module's file by, with what the declaration is then
/// of, where the module is `of`: that of `#[path = "…"]`, and those a `#[cfg_attr(…, path = "…")]`
/// names on one system or another, or in a build of the tests.
fn paths_of(attribute: &syn::Meta, of: Of, each: &mut impl FnMut(&Path, Of)) {
    match attribute {
        syn::Meta::NameValue(named) if named.path.is_ident("path") => {
            if let syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(path),
                ..
            }) = &named.value
            {
                each(Path::new(&path.value()), of);
            }
        }
        syn::Meta::List(list) if list.path.is_ident("cfg_attr") => {
            let parts = syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated;
            let parts = list.parse_args_with(parts).unwrap_or_default();
            let mut parts = parts.iter();
            let condition = parts.next().map(|part| part.to_token_stream().to_string());
            let of = match condition {
                Some(condition) if is_of_tests(&condition) => Of::Tests,
                _ => of,
            };
            for attribute in parts {
                paths_of(attribute, of, each);
            }
        }
        _ => {}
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

    /// Of `files`, where a crate starts in `src/lib.rs`, and one in `src/bin/tool.rs`.
    fn of(files: &[(&str, &str)]) -> AppSources {
        let is_first = |file: &str| ["src/bin/tool.rs", "src/lib.rs"].contains(&file);
        let sources = files
            .iter()
            .map(|(file, _)| (PathBuf::from(file), is_first(file)));
        AppSources::of(&sources.collect(), |asked| {
            let mut files = files.iter();
            let (_, text) = files.find(|(file, _)| Path::new(file) == asked)?;
            Some((*text).to_owned())
        })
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
            (
                "fn a() {\n    #[cfg(test)]\n    b();\n    #[cfg(test)]\n    c!();\n    #[cfg(test)]\n    d.e();\n    f();\n}",
                &[2, 3, 4, 5, 6, 7],
            ),
            (
                "fn a() {\n    #[cfg(test)]\n    b = 1;\n    #[cfg(test)]\n    self.c += 1;\n    #[cfg(test)]\n    d[0] = 1;\n    #[cfg(test)]\n    *e = 1;\n    f = 1;\n}",
                &[2, 3, 4, 5, 6, 7, 8, 9],
            ),
            (
                "fn a() {\n    match b {\n        #[cfg(test)]\n        0 => {}\n        _ => {}\n    }\n}",
                &[3, 4],
            ),
            ("mod a {\n    #[cfg(test)]\n    fn b() {}\n}", &[2, 3]),
            ("#![cfg(test)]\nfn a() {}", &[1, 2]),
            ("not rust {", &[]),
        ] {
            let found = of(&[("src/lib.rs", source)]);
            let lines = u32::try_from(source.lines().count()).expect("a short source");
            let held = (1..=lines).filter(|&line| !found.holds(Path::new("src/lib.rs"), line));
            assert_eq!(held.collect::<Vec<_>>(), expected, "{source}");
        }
    }

    /// A line no source here has: it is not the app's where nothing of the file is.
    const BEYOND: u32 = 1000;

    /// The files `files` holds for tests alone, of the crate `src/lib.rs` starts.
    fn test_files<'a>(files: &[(&'a str, &str)]) -> Vec<&'a str> {
        let found = of(files);
        let files = files.iter().map(|(file, _)| *file);
        files
            .filter(|file| !found.holds(Path::new(file), BEYOND))
            .collect()
    }

    /// Where the compiler looks for a module's file depends on what declares it.
    #[test]
    fn a_file_is_the_tests_where_the_module_it_is_was_declared_for_them() {
        const CODE: &str = "fn a() {}";
        const ITS: &str = "#[cfg(test)]\nmod tests;\nmod shown;";
        for (files, expected) in [
            // One that only declares.
            (
                &[
                    ("src/lib.rs", "pub mod cart;\n#[cfg(test)]\nmod tests;"),
                    ("src/cart.rs", ITS),
                    ("src/cart/shown.rs", CODE),
                    ("src/cart/tests.rs", "mod deep;"),
                    ("src/cart/tests/deep.rs", CODE),
                    ("src/tests/mod.rs", CODE),
                ][..],
                &[
                    "src/cart/tests.rs",
                    "src/cart/tests/deep.rs",
                    "src/tests/mod.rs",
                ][..],
            ),
            (
                &[
                    ("src/lib.rs", "mod cart;"),
                    ("src/cart/mod.rs", ITS),
                    ("src/cart/shown.rs", CODE),
                    ("src/cart/tests.rs", CODE),
                ],
                &["src/cart/tests.rs"],
            ),
            // The modules of a file that `#[path]` names are beside it, whatever its name.
            (
                &[
                    (
                        "src/lib.rs",
                        "#[path = \"imp/unix.rs\"]\nmod imp;\n#[cfg(test)]\n#[path = \"./../checks/all.rs\"]\nmod checks;",
                    ),
                    ("src/imp/unix.rs", ITS),
                    ("src/imp/tests.rs", CODE),
                    ("src/imp/shown.rs", CODE),
                    ("checks/all.rs", "mod one;"),
                    ("checks/one.rs", CODE),
                ],
                &["src/imp/tests.rs", "checks/all.rs", "checks/one.rs"],
            ),
            (
                &[
                    (
                        "src/lib.rs",
                        "#[cfg_attr(unix, path = \"unix.rs\")]\n#[cfg_attr(windows, path = \"windows.rs\")]\nmod imp;",
                    ),
                    ("src/unix.rs", ITS),
                    ("src/windows.rs", ITS),
                    ("src/tests.rs", CODE),
                ],
                &["src/tests.rs"],
            ),
            (
                &[
                    (
                        "src/lib.rs",
                        "#[cfg_attr(test, path = \"fake.rs\")]\nmod clock;",
                    ),
                    ("src/clock.rs", CODE),
                    ("src/fake.rs", CODE),
                ],
                &["src/fake.rs"],
            ),
            // A module within a file has a directory of its own.
            (
                &[
                    (
                        "src/lib.rs",
                        "mod inner {\n#[cfg(test)]\nmod tests;\n#[cfg(test)]\n#[path = \"b.rs\"]\nmod c;\n}\n#[cfg(test)]\nmod checks {\nmod one;\n}",
                    ),
                    ("src/inner/tests.rs", CODE),
                    ("src/inner/b.rs", CODE),
                    ("src/checks/one.rs", CODE),
                    ("src/tests.rs", CODE),
                ],
                &["src/inner/tests.rs", "src/inner/b.rs", "src/checks/one.rs"],
            ),
            // What a test shares with the app is the app's.
            (
                &[
                    (
                        "src/lib.rs",
                        "mod b;\n#[cfg(test)]\nmod tests {\n#[path = \"../b.rs\"]\nmod b;\n}",
                    ),
                    ("src/b.rs", CODE),
                ],
                &[],
            ),
            // Each of two crates looks for the modules of a file they share in its own place.
            (
                &[
                    ("src/bin/tool.rs", "#[path = \"../shared.rs\"]\nmod shared;"),
                    ("src/lib.rs", "mod shared;"),
                    ("src/shared.rs", ITS),
                    ("src/shared/tests.rs", CODE),
                ],
                &["src/shared/tests.rs"],
            ),
            // No declaration of it is seen.
            (
                &[
                    ("src/lib.rs", "declare! { mod made; }"),
                    ("src/made.rs", ITS),
                    ("src/made/tests.rs", CODE),
                ],
                &["src/made/tests.rs"],
            ),
        ] {
            assert_eq!(test_files(files), expected, "{files:?}");
        }
    }
}
