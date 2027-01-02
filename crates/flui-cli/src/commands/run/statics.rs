//! The statics of a reloadable crate (ADR-0394 §5): each image of the crate gets its own, so a
//! `static` or `thread_local!` starts over at every reload, and the run warns once for each.
//!
//! What is found is what the source spells: each `static` item, and each `static` a
//! `thread_local!` or `lazy_static!` declares. A static another macro expands to (one of the
//! crate's own `macro_rules!`, `cfg_if!`) is not seen, and neither is an `extern` block's, which
//! names a static the image does not own, nor one in a nested group of a `thread_local!` body.
//! The sources are read as files, not as the build compiles them: a static under `#[cfg(test)]`
//! or in a file no `mod` reaches is named too, and a static moved to another file is named again
//! there.

use std::collections::BTreeSet;
use std::path::PathBuf;

use proc_macro2::{Spacing, TokenStream, TokenTree};
use syn::visit::Visit;

use super::placement::Shapes;

/// One static a reloadable crate declares.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Static {
    /// The source that declares it.
    pub(crate) file: PathBuf,
    /// Its name; a `thread_local!` one is named as the macro declares it.
    pub(crate) name: String,
}

/// The statics a run has warned of, so it warns of each once.
#[derive(Debug, Default)]
pub(crate) struct ReportedStatics {
    warned: BTreeSet<Static>,
}

impl ReportedStatics {
    /// The statics `sources` declare that the run has not warned of yet, which count as warned
    /// from now on. Two of one name in one source are one static to warn of; a source that does
    /// not parse declares none until it does.
    pub(crate) fn new_in(&mut self, sources: &Shapes) -> Vec<Static> {
        let mut found: Vec<Static> = sources
            .statics()
            .map(|(file, name)| Static {
                file: file.to_path_buf(),
                name: name.to_owned(),
            })
            .collect();
        found.sort();
        found.dedup();
        found.retain(|found| self.warned.insert(found.clone()));
        found
    }
}

/// The names of the statics a parsed Rust `file` declares, wherever they are nested.
pub(crate) fn declared_in_file(file: &syn::File) -> Vec<String> {
    let mut statics = Statics(Vec::new());
    statics.visit_file(file);
    statics.0
}

/// The names of the statics `source` declares, wherever they are nested. `None` of them when it
/// does not parse.
#[cfg(test)]
fn declared(source: &str) -> Vec<String> {
    syn::parse_file(source).map_or_else(|_| Vec::new(), |file| declared_in_file(&file))
}

struct Statics(Vec<String>);

impl<'ast> Visit<'ast> for Statics {
    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        self.0.push(item.ident.to_string());
        syn::visit::visit_item_static(self, item);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if mac.path.segments.last().is_some_and(|segment| {
            segment.ident == "thread_local" || segment.ident == "lazy_static"
        }) {
            macro_static_names(mac.tokens.clone(), &mut self.0);
        }
        syn::visit::visit_macro(self, mac);
    }
}

/// Each name a `static` keyword declares in a `thread_local!`'s or `lazy_static!`'s tokens: not
/// the `static` of a `'static` lifetime, and past the `ref` of `lazy_static!`'s `static ref`.
fn macro_static_names(tokens: TokenStream, names: &mut Vec<String>) {
    let mut lifetime = false;
    let mut tokens = tokens.into_iter();
    while let Some(token) = tokens.next() {
        match &token {
            TokenTree::Ident(keyword) if keyword == "static" && !lifetime => {
                let mut name = tokens.next();
                if matches!(&name, Some(TokenTree::Ident(word)) if word == "ref") {
                    name = tokens.next();
                }
                if let Some(TokenTree::Ident(name)) = name {
                    names.push(name.to_string());
                }
                lifetime = false;
            }
            TokenTree::Punct(punct) => {
                lifetime = punct.as_char() == '\'' && punct.spacing() == Spacing::Joint;
            }
            _ => lifetime = false,
        }
    }
}

/// The run's warning of the statics `found`, or `None` when there are none.
pub(crate) fn warning(
    found: &[Static],
    path: impl Fn(&std::path::Path) -> String,
) -> Option<String> {
    if found.is_empty() {
        return None;
    }
    let named = found
        .iter()
        .map(|found| format!("`{}` ({})", found.name, path(&found.file)))
        .collect::<Vec<String>>()
        .join(", ");
    Some(format!(
        "Each reload starts these statics of the reloaded library over: {named}"
    ))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{ReportedStatics, declared, warning};
    use crate::commands::run::placement::Shapes;

    /// Each static a reloadable crate declares is named once: a `static` item at any depth, each
    /// one a `thread_local!` or `lazy_static!` declares, and none a `const`, a local or a
    /// `'static` lifetime; a later check of the sources names only what is new, and a source
    /// that did not parse is checked again once it does.
    #[test]
    fn a_static_in_a_reloadable_crate_is_warned_once() {
        assert_eq!(
            declared(
                "static COUNT: u32 = 0;\n\
                 const LIMIT: u32 = 1;\n\
                 mod inner { pub static mut NAMES: Vec<String> = Vec::new(); }\n\
                 fn body() { static CACHE: u8 = 0; let local = 1; }\n\
                 thread_local! {\n\
                     static TAPS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };\n\
                     pub static SEEN: std::cell::RefCell<Vec<&'static str>> = Default::default();\n\
                     static LABEL: &'static str = \"\";\n\
                 }\n\
                 lazy_static::lazy_static! { static ref TABLE: Vec<u8> = Vec::new(); }\n"
            ),
            ["COUNT", "NAMES", "CACHE", "TAPS", "SEEN", "LABEL", "TABLE"]
        );

        let mut sources = Shapes::default();
        sources.insert(
            PathBuf::from("lib.rs"),
            "static A: u8 = 0;\nfn f() { static A: u8 = 1; }\n",
        );
        sources.insert(PathBuf::from("home.rs"), "fn broken( { static B: u8 = 0;");
        let mut reported_statics = ReportedStatics::default();
        let names = |found: Vec<super::Static>| -> Vec<String> {
            found.into_iter().map(|found| found.name).collect()
        };
        assert_eq!(
            names(reported_statics.new_in(&sources)),
            ["A"],
            "one warning for one name"
        );
        assert!(reported_statics.new_in(&sources).is_empty(), "warned once");
        sources.insert(
            PathBuf::from("home.rs"),
            "thread_local! { static B: u8 = 0; }\n",
        );
        let found = reported_statics.new_in(&sources);
        assert_eq!(
            warning(&found, |path| path.display().to_string()).as_deref(),
            Some("Each reload starts these statics of the reloaded library over: `B` (home.rs)"),
            "only the new one, once its source parses"
        );
        assert_eq!(warning(&[], |_| String::new()), None);
    }
}
