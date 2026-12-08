//! The window area names nothing of the capability area (ADR-0081 §5): the
//! capability seam builds on windows (`WindowRef` holds the window it names),
//! so the window contract answers a portal through its own
//! `PortalParentAnswer` and never names the seam.

use std::path::{Path, PathBuf};

use syn::visit::Visit;

/// Every path of one file that names a module, as its segments.
#[derive(Default)]
struct Paths(Vec<Vec<String>>);

impl Paths {
    fn use_tree(&mut self, prefix: &mut Vec<String>, tree: &syn::UseTree) {
        match tree {
            syn::UseTree::Path(path) => {
                prefix.push(path.ident.to_string());
                self.use_tree(prefix, &path.tree);
                prefix.pop();
            }
            syn::UseTree::Name(name) => self.push(prefix, &name.ident),
            syn::UseTree::Rename(rename) => self.push(prefix, &rename.ident),
            syn::UseTree::Glob(_) => self.0.push(prefix.clone()),
            syn::UseTree::Group(group) => {
                for item in &group.items {
                    self.use_tree(prefix, item);
                }
            }
        }
    }

    fn push(&mut self, prefix: &[String], last: &syn::Ident) {
        let mut path = prefix.to_vec();
        path.push(last.to_string());
        self.0.push(path);
    }
}

impl<'ast> Visit<'ast> for Paths {
    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.use_tree(&mut Vec::new(), &item.tree);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        self.0
            .push(path.segments.iter().map(|s| s.ident.to_string()).collect());
        syn::visit::visit_path(self, path);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if macro_names_capability(&mac.tokens.to_string()) {
            let name: Vec<String> = mac
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect();
            self.0.push(vec![
                "capability".to_owned(),
                format!("{}!", name.join("::")),
            ]);
        }
        syn::visit::visit_macro(self, mac);
    }
}

/// Whether `path` reaches into the capability area: `capability` as the
/// first module after the crate's root or the parent modules that lead to
/// it, or, unrooted, as the first of several segments (a glob of the crate
/// root brings the module in by its bare name).
fn names_capability(path: &[String]) -> bool {
    let roots = path
        .iter()
        .take_while(|segment| {
            matches!(
                segment.as_str(),
                "crate" | "super" | "self" | "flui_platform"
            )
        })
        .count();
    match path.get(roots) {
        Some(module) if module == "capability" => roots > 0 || path.len() > 1,
        _ => false,
    }
}

/// Whether the tokens of a macro call name the capability area.
fn macro_names_capability(tokens: &str) -> bool {
    [
        "crate :: capability",
        "super :: capability",
        "self :: capability",
        "flui_platform :: capability",
    ]
    .iter()
    .any(|rooted| tokens.contains(rooted))
}

fn rust_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("the window area's directory reads") {
        let path = entry.expect("a directory entry reads").path();
        if path.is_dir() {
            rust_files(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
}

#[test]
fn the_window_area_names_nothing_of_the_capability_area() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/window");
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    assert!(
        files.iter().any(|f| f.ends_with("platform_window.rs")),
        "the walk reaches the window contract"
    );

    let mut found = Vec::new();
    for file in &files {
        let source = std::fs::read_to_string(file).expect("a source file reads");
        let parsed = syn::parse_file(&source).expect("a source file parses");
        let mut paths = Paths::default();
        paths.visit_file(&parsed);
        found.extend(
            paths
                .0
                .iter()
                .filter(|path| names_capability(path))
                .map(|path| format!("{}: {}", file.display(), path.join("::"))),
        );
    }
    assert!(
        found.is_empty(),
        "the window area names the capability area:\n{}",
        found.join("\n")
    );
}

#[test]
fn every_form_of_a_path_into_the_capability_area_is_found_and_no_other() {
    let parsed: syn::File = syn::parse_quote! {
        use crate::{capability::{Resolver, WindowRef as Seam}, WindowId};
        use self::super::capability::*;
        fn f(_: super::super::capability::Completion<u32>) {
            let _ = flui_platform::capability::PortalParent::none();
            let _ = capability::Abandoned;
            let _ = matches!(x, crate::capability::Abandoned);
            let capability = crate::WindowCapabilities::capability(&caps);
            let _ = capability;
        }
    };
    let mut paths = Paths::default();
    paths.visit_file(&parsed);
    let named: Vec<String> = paths
        .0
        .iter()
        .filter(|path| names_capability(path))
        .map(|path| path.join("::"))
        .collect();
    assert_eq!(
        named,
        [
            "crate::capability::Resolver",
            "crate::capability::WindowRef",
            "self::super::capability",
            "super::super::capability::Completion",
            "flui_platform::capability::PortalParent::none",
            "capability::Abandoned",
            "capability::matches!",
        ]
    );
}
