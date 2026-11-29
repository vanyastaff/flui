//! The statics of a reloadable crate (ADR-0394 §5): each image of the crate gets its own, so a
//! `static` or `thread_local!` starts over at every reload, and the run warns once for each.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use proc_macro2::{TokenStream, TokenTree};
use syn::visit::Visit;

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
pub(crate) struct Warned {
    warned: BTreeSet<Static>,
}

impl Warned {
    /// The statics the `.rs` files under `root` declare that the run has not warned of yet, which
    /// count as warned from now on. A file that does not parse declares none until it does.
    pub(crate) fn new_in(&mut self, root: &Path) -> Vec<Static> {
        let mut found = Vec::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs")
                    && let Ok(text) = std::fs::read_to_string(&path)
                {
                    found.extend(declared(&text).into_iter().map(|name| Static {
                        file: path.clone(),
                        name,
                    }));
                }
            }
        }
        found.sort();
        found.retain(|found| self.warned.insert(found.clone()));
        found
    }
}

/// The names of the statics `source` declares, wherever they are nested: each `static` item and
/// each `static` a `thread_local!` declares. `None` of them when it does not parse.
pub(crate) fn declared(source: &str) -> Vec<String> {
    let Ok(file) = syn::parse_file(source) else {
        return Vec::new();
    };
    let mut statics = Statics(Vec::new());
    statics.visit_file(&file);
    statics.0
}

struct Statics(Vec<String>);

impl<'ast> Visit<'ast> for Statics {
    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        self.0.push(item.ident.to_string());
        syn::visit::visit_item_static(self, item);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if mac
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "thread_local")
        {
            thread_local_names(mac.tokens.clone(), &mut self.0);
        }
        syn::visit::visit_macro(self, mac);
    }
}

/// Each name after a `static` keyword in a `thread_local!`'s tokens.
fn thread_local_names(tokens: TokenStream, names: &mut Vec<String>) {
    let mut tokens = tokens.into_iter();
    while let Some(token) = tokens.next() {
        if let TokenTree::Ident(keyword) = &token
            && keyword == "static"
            && let Some(TokenTree::Ident(name)) = tokens.next()
        {
            names.push(name.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Warned, declared};

    /// Each static a reloadable crate declares is named once: a `static` item at any depth, each
    /// one a `thread_local!` declares, and none a `const` or a local; a later run of the check
    /// names only what is new.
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
                     pub static SEEN: std::cell::Cell<bool> = std::cell::Cell::new(false);\n\
                 }\n"
            ),
            ["COUNT", "NAMES", "CACHE", "TAPS", "SEEN"]
        );
        assert!(
            declared("fn broken( {").is_empty(),
            "a file that does not parse"
        );

        let dir = tempfile::TempDir::new().expect("a temporary directory");
        std::fs::create_dir(dir.path().join("screens")).expect("a module directory");
        std::fs::write(dir.path().join("lib.rs"), "static A: u8 = 0;\n").expect("a source");
        let mut warned = Warned::default();
        let names = |found: Vec<super::Static>| -> Vec<String> {
            found.into_iter().map(|found| found.name).collect()
        };
        assert_eq!(names(warned.new_in(dir.path())), ["A"]);
        assert!(warned.new_in(dir.path()).is_empty(), "warned once");
        std::fs::write(
            dir.path().join("screens/home.rs"),
            "thread_local! { static B: u8 = 0; }\n",
        )
        .expect("a source");
        assert_eq!(names(warned.new_in(dir.path())), ["B"], "only the new one");
    }
}
