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
}

/// Whether `path` reaches into the capability area from inside the crate.
fn names_capability(path: &[String]) -> bool {
    let rooted = matches!(
        path.first().map(String::as_str),
        Some("crate" | "super" | "flui_platform")
    );
    rooted && path.iter().any(|segment| segment == "capability")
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
fn a_rooted_path_into_the_capability_area_is_found() {
    let parsed: syn::File = syn::parse_quote! {
        use crate::{capability::{Resolver, WindowRef}, WindowId};
        fn f(_: super::super::capability::Completion<u32>) {}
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
            "super::super::capability::Completion",
        ]
    );
}
