//! Top-level modules of `flui-engine` form layers and import only downward
//! (ADR-0458 §1, §2, §4).
//!
//! Files are discovered by walking `mod` declarations from `src/lib.rs`, never
//! from a raw directory listing of `src/`. Test-only code (`cfg(test)`,
//! `cfg(all(test, ...))`) is skipped; production code and `feature = "testing"`
//! or `cfg(any(test, ...))` code are checked.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use proc_macro2::TokenTree;
use syn::visit::Visit;

/// The 16 ordered rows of ADR-0458 §1 (lowest first).
///
/// A module may import only modules on a strictly lower row; modules on the
/// same row do not import each other.
const ROWS: &[(&str, usize)] = &[
    ("error", 0),
    ("pixel_space", 0),
    ("pulse", 0),
    ("shaders", 1),
    ("device", 1),
    ("resources", 2),
    ("record", 3),
    ("pipelines", 4),
    ("graph", 5),
    ("filters", 6),
    ("replay", 7),
    ("painter", 8),
    ("layers", 9),
    ("frame", 10),
    ("blit", 10),
    ("surface", 11),
    ("executor", 12),
    ("gpu_context", 13),
    ("headless", 14),
    ("testing", 15),
];

/// Public modules whose root `pub use` re-exports form public paths rather than
/// module dependencies (ADR-0458 §2).
const PUBLIC_REEXPORT_MODULES: &[&str] = &["device", "executor", "surface"];

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Violation {
    from: String,
    to: String,
    item: String,
    kind: ViolationKind,
    site: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ViolationKind {
    Import,
    InherentImpl,
}

/// A parsed module node in the crate's `mod` tree.
struct ModuleNode {
    /// Module path from crate root (`[]` for `lib.rs`, `["layers", "walk"]` for `layers/walk.rs`).
    path: Vec<String>,
    /// Display label for diagnostics (relative file path or inline mod path).
    label: String,
    /// Items declared directly in this module (excluding inline `mod` bodies,
    /// which are represented as separate `ModuleNode`s).
    items: Vec<syn::Item>,
}

/// Re-exports and type definitions indexed across the entire crate.
#[derive(Default)]
struct CrateIndex {
    /// Known top-level module names declared in `lib.rs`.
    top_modules: BTreeSet<String>,
    /// Explicit re-exports: `(module_path, exported_name) -> target_absolute_path`.
    reexports: BTreeMap<(Vec<String>, String), Vec<String>>,
    /// Glob re-exports: `module_path -> list of target_absolute_paths`.
    glob_reexports: BTreeMap<Vec<String>, Vec<Vec<String>>>,
    /// Types defined in each module: `(module_path, type_name) -> top_level_module`.
    defined_types: BTreeMap<(Vec<String>, String), String>,
}

/// Returns true iff every `cfg` on `attrs` can hold only under `test`
/// (`cfg(test)`, `cfg(all(test, ...))`). `cfg(any(test, feature = "testing"))`
/// and `cfg(feature = "testing")` return false and are checked as production.
fn is_test_only_cfg(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("cfg") {
            return false;
        }
        attr.parse_args_with(parse_cfg_test_only).unwrap_or(false)
    })
}

fn parse_cfg_test_only(input: syn::parse::ParseStream<'_>) -> syn::Result<bool> {
    let meta: syn::Meta = input.parse()?;
    Ok(meta_is_test_only(&meta))
}

fn meta_is_test_only(meta: &syn::Meta) -> bool {
    match meta {
        syn::Meta::Path(path) => path.is_ident("test"),
        syn::Meta::NameValue(_) => false,
        syn::Meta::List(list) => {
            let Ok(nested) = list.parse_args_with(
                syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated,
            ) else {
                return false;
            };
            if list.path.is_ident("all") {
                nested.iter().any(meta_is_test_only)
            } else if list.path.is_ident("any") {
                !nested.is_empty() && nested.iter().all(meta_is_test_only)
            } else {
                // `not(...)` or unknown predicate: not test-only.
                false
            }
        }
    }
}

/// Extracts an explicit `#[path = "..."]` attribute if present.
fn path_attr(attrs: &[syn::Attribute]) -> Option<String> {
    for attr in attrs {
        if attr.path().is_ident("path")
            && let syn::Meta::NameValue(nv) = &attr.meta
            && let syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(s),
                ..
            }) = &nv.value
        {
            return Some(s.value());
        }
    }
    None
}

/// Resolves an external `mod name;` declaration relative to its containing file
/// and inline-mod nesting.
fn resolve_mod_file(
    parent_file: &Path,
    inline_prefix: &[String],
    mod_name: &str,
    attrs: &[syn::Attribute],
) -> PathBuf {
    let file_stem = parent_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let base_dir = if file_stem == "lib" || file_stem == "mod" {
        parent_file.parent().unwrap_or(Path::new("")).to_path_buf()
    } else {
        parent_file.with_extension("")
    };

    let mut dir = base_dir;
    for seg in inline_prefix {
        dir.push(seg);
    }

    if let Some(explicit) = path_attr(attrs) {
        return dir.join(explicit);
    }

    let direct = dir.join(format!("{mod_name}.rs"));
    if direct.exists() {
        return direct;
    }
    let nested = dir.join(mod_name).join("mod.rs");
    if nested.exists() {
        return nested;
    }
    panic!(
        "could not resolve `mod {mod_name};` from {} (tried {} and {})",
        parent_file.display(),
        direct.display(),
        nested.display()
    );
}

/// Walks `mod` declarations starting from `src_root/lib.rs` (or a parsed root
/// file for inline fixture tests).
fn collect_modules_from_disk(src_dir: &Path) -> (Vec<String>, Vec<ModuleNode>) {
    let lib_path = src_dir.join("lib.rs");
    let source = std::fs::read_to_string(&lib_path).expect("src/lib.rs reads");
    let parsed = syn::parse_file(&source).expect("src/lib.rs parses");

    let mut top_mods = Vec::new();
    let mut nodes = Vec::new();
    collect_file_items(
        src_dir,
        &lib_path,
        &[],
        &[],
        parsed.items,
        &mut top_mods,
        &mut nodes,
    );
    (top_mods, nodes)
}

fn collect_file_items(
    src_dir: &Path,
    file_path: &Path,
    mod_path: &[String],
    inline_prefix: &[String],
    items: Vec<syn::Item>,
    top_mods: &mut Vec<String>,
    nodes: &mut Vec<ModuleNode>,
) {
    let mut own_items = Vec::new();
    for item in items {
        if let syn::Item::Mod(item_mod) = item {
            if is_test_only_cfg(&item_mod.attrs) {
                continue;
            }
            let name = item_mod.ident.to_string();
            if mod_path.is_empty() {
                top_mods.push(name.clone());
            }
            let mut child_mod_path = mod_path.to_vec();
            child_mod_path.push(name.clone());

            if let Some((_, inner_items)) = item_mod.content {
                let mut next_inline = inline_prefix.to_vec();
                next_inline.push(name);
                collect_file_items(
                    src_dir,
                    file_path,
                    &child_mod_path,
                    &next_inline,
                    inner_items,
                    top_mods,
                    nodes,
                );
            } else {
                let child_file = resolve_mod_file(file_path, inline_prefix, &name, &item_mod.attrs);
                let source = std::fs::read_to_string(&child_file)
                    .unwrap_or_else(|e| panic!("failed to read {}: {e}", child_file.display()));
                let parsed = syn::parse_file(&source)
                    .unwrap_or_else(|e| panic!("failed to parse {}: {e}", child_file.display()));
                collect_file_items(
                    src_dir,
                    &child_file,
                    &child_mod_path,
                    &[],
                    parsed.items,
                    top_mods,
                    nodes,
                );
            }
        } else {
            own_items.push(item);
        }
    }

    let rel = file_path
        .strip_prefix(src_dir)
        .unwrap_or(file_path)
        .to_string_lossy()
        .replace('\\', "/");
    let label = if inline_prefix.is_empty() {
        rel
    } else {
        format!("{rel}::{}", inline_prefix.join("::"))
    };

    nodes.push(ModuleNode {
        path: mod_path.to_vec(),
        label,
        items: own_items,
    });
}

/// Flattens a `syn::UseTree` into `(target_segments, Option<local_alias_or_name>, is_glob)`.
fn flatten_use_tree(
    prefix: &mut Vec<String>,
    tree: &syn::UseTree,
    out: &mut Vec<(Vec<String>, Option<String>, bool)>,
) {
    match tree {
        syn::UseTree::Path(p) => {
            prefix.push(p.ident.to_string());
            flatten_use_tree(prefix, &p.tree, out);
            prefix.pop();
        }
        syn::UseTree::Name(n) => {
            let name = n.ident.to_string();
            if name == "self" {
                let alias = prefix.last().cloned();
                out.push((prefix.clone(), alias, false));
            } else {
                let mut target = prefix.clone();
                target.push(name.clone());
                out.push((target, Some(name), false));
            }
        }
        syn::UseTree::Rename(r) => {
            let orig = r.ident.to_string();
            let alias = r.rename.to_string();
            let target = if orig == "self" {
                prefix.clone()
            } else {
                let mut t = prefix.clone();
                t.push(orig);
                t
            };
            let alias_opt = (alias != "_").then_some(alias);
            out.push((target, alias_opt, false));
        }
        syn::UseTree::Glob(_) => {
            out.push((prefix.clone(), None, true));
        }
        syn::UseTree::Group(g) => {
            for item in &g.items {
                flatten_use_tree(prefix, item, out);
            }
        }
    }
}

/// Resolves a path relative to `mod_path` into a crate-absolute path if it
/// refers to this crate (`crate::`, `self::`, `super::`, `flui_engine::`, or
/// a bare sibling/root path inside a `use` in Rust 2021+).
fn to_crate_absolute(
    mod_path: &[String],
    segments: &[String],
    is_use_tree: bool,
    top_modules: &BTreeSet<String>,
) -> Option<Vec<String>> {
    let first = segments.first()?.as_str();
    match first {
        "crate" | "flui_engine" => Some(segments[1..].to_vec()),
        "self" | "super" => {
            let mut cur = mod_path.to_vec();
            let mut idx = 0;
            while idx < segments.len() {
                match segments[idx].as_str() {
                    "self" => idx += 1,
                    "super" => {
                        if cur.is_empty() {
                            return None;
                        }
                        cur.pop();
                        idx += 1;
                    }
                    _ => break,
                }
            }
            cur.extend_from_slice(&segments[idx..]);
            Some(cur)
        }
        other => {
            // In `lib.rs` (root), `pub use device::GpuInit;` is relative to the
            // crate root without `crate::` or `self::`.
            if is_use_tree && mod_path.is_empty() && top_modules.contains(other) {
                Some(segments.to_vec())
            } else {
                None
            }
        }
    }
}

/// Builds the crate-wide index of re-exports and defined types.
fn build_index(top_mods: &[String], nodes: &[ModuleNode]) -> CrateIndex {
    let mut index = CrateIndex {
        top_modules: top_mods.iter().cloned().collect(),
        ..CrateIndex::default()
    };

    for node in nodes {
        let top = node.path.first().cloned().unwrap_or_default();
        for item in &node.items {
            if item_is_test_only(item) {
                continue;
            }
            match item {
                syn::Item::Use(item_use) => {
                    // Index every visible `use` (`pub`, `pub(crate)`, `pub(super)`, `pub(in ...)`)
                    // so re-exports through any module resolve to the defining module.
                    if matches!(item_use.vis, syn::Visibility::Inherited) {
                        continue;
                    }
                    let mut entries = Vec::new();
                    flatten_use_tree(&mut Vec::new(), &item_use.tree, &mut entries);
                    for (target_segs, alias, is_glob) in entries {
                        let Some(abs) =
                            to_crate_absolute(&node.path, &target_segs, true, &index.top_modules)
                        else {
                            continue;
                        };
                        if is_glob {
                            index
                                .glob_reexports
                                .entry(node.path.clone())
                                .or_default()
                                .push(abs);
                        } else if let Some(exported) = alias {
                            index.reexports.insert((node.path.clone(), exported), abs);
                        }
                    }
                }
                syn::Item::Struct(s) if !top.is_empty() => {
                    index
                        .defined_types
                        .insert((node.path.clone(), s.ident.to_string()), top.clone());
                }
                syn::Item::Enum(e) if !top.is_empty() => {
                    index
                        .defined_types
                        .insert((node.path.clone(), e.ident.to_string()), top.clone());
                }
                syn::Item::Union(u) if !top.is_empty() => {
                    index
                        .defined_types
                        .insert((node.path.clone(), u.ident.to_string()), top.clone());
                }
                syn::Item::Type(t) if !top.is_empty() => {
                    index
                        .defined_types
                        .insert((node.path.clone(), t.ident.to_string()), top.clone());
                }
                syn::Item::Trait(t) if !top.is_empty() => {
                    index
                        .defined_types
                        .insert((node.path.clone(), t.ident.to_string()), top.clone());
                }
                _ => {}
            }
        }
    }

    index
}

fn item_attrs(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Const(i) => &i.attrs,
        syn::Item::Enum(i) => &i.attrs,
        syn::Item::ExternCrate(i) => &i.attrs,
        syn::Item::Fn(i) => &i.attrs,
        syn::Item::ForeignMod(i) => &i.attrs,
        syn::Item::Impl(i) => &i.attrs,
        syn::Item::Macro(i) => &i.attrs,
        syn::Item::Mod(i) => &i.attrs,
        syn::Item::Static(i) => &i.attrs,
        syn::Item::Struct(i) => &i.attrs,
        syn::Item::Trait(i) => &i.attrs,
        syn::Item::TraitAlias(i) => &i.attrs,
        syn::Item::Type(i) => &i.attrs,
        syn::Item::Union(i) => &i.attrs,
        syn::Item::Use(i) => &i.attrs,
        _ => &[],
    }
}

fn item_is_test_only(item: &syn::Item) -> bool {
    is_test_only_cfg(item_attrs(item))
}

impl CrateIndex {
    /// Follows re-exports (exact and glob) from a crate-absolute path until it
    /// reaches the defining path or stops changing.
    fn resolve_reexports(&self, mut abs: Vec<String>) -> Vec<String> {
        for _ in 0..16 {
            if abs.is_empty() {
                break;
            }
            let mut rewritten = None;
            // Try longest prefix `(mod_path, name)` down to root `([], name)`.
            for split in (0..abs.len()).rev() {
                let mod_path = abs[..split].to_vec();
                let name = &abs[split];
                if let Some(target) = self.reexports.get(&(mod_path.clone(), name.clone())) {
                    let mut next = target.clone();
                    next.extend_from_slice(&abs[split + 1..]);
                    if next != abs {
                        rewritten = Some(next);
                        break;
                    }
                }
                if let Some(globs) = self.glob_reexports.get(&mod_path) {
                    for glob_target in globs {
                        // Prefer a glob target that defines or re-exports `name`.
                        let candidate_mod = glob_target.clone();
                        let defines = self
                            .defined_types
                            .contains_key(&(candidate_mod.clone(), name.clone()))
                            || self
                                .reexports
                                .contains_key(&(candidate_mod.clone(), name.clone()));
                        if defines {
                            let mut next = candidate_mod;
                            next.extend_from_slice(&abs[split..]);
                            if next != abs {
                                rewritten = Some(next);
                                break;
                            }
                        }
                    }
                    if rewritten.is_some() {
                        break;
                    }
                }
            }
            match rewritten {
                Some(next) => abs = next,
                None => break,
            }
        }
        abs
    }

    /// Resolves a crate-absolute path to `(target_top_module, item_name)` if it
    /// points into a top-level module of this crate.
    fn resolve_target(&self, abs: Vec<String>) -> Option<(String, String)> {
        let resolved = self.resolve_reexports(abs);
        let top = resolved.first()?;
        if !self.top_modules.contains(top) {
            return None;
        }
        let item = resolved.last().cloned().unwrap_or_else(|| top.clone());
        Some((top.clone(), item))
    }
}

/// Visitor that collects every cross-module reference and inherent impl in a
/// single module node.
struct ModuleChecker<'a> {
    index: &'a CrateIndex,
    mod_path: &'a [String],
    from_top: &'a str,
    label: &'a str,
    /// Local `use` bindings in this module: `local_ident -> crate_absolute_path`.
    local_uses: BTreeMap<String, Vec<String>>,
    /// Local glob `use` prefixes in this module (`use crate::foo::*;`).
    local_globs: Vec<Vec<String>>,
    /// Collected edges: `(to_top, item_name, kind)`.
    edges: BTreeSet<(String, String, ViolationKind)>,
}

impl<'a> ModuleChecker<'a> {
    fn new(index: &'a CrateIndex, node: &'a ModuleNode) -> Self {
        let from_top = node.path.first().map_or("", String::as_str);
        let mut local_uses = BTreeMap::new();
        let mut local_globs = Vec::new();
        for item in &node.items {
            if item_is_test_only(item) {
                continue;
            }
            if let syn::Item::Use(item_use) = item {
                let mut entries = Vec::new();
                flatten_use_tree(&mut Vec::new(), &item_use.tree, &mut entries);
                for (segs, alias, is_glob) in entries {
                    let Some(abs) = to_crate_absolute(&node.path, &segs, true, &index.top_modules)
                    else {
                        continue;
                    };
                    if is_glob {
                        local_globs.push(abs);
                    } else if let Some(name) = alias {
                        local_uses.insert(name, abs);
                    }
                }
            }
        }
        Self {
            index,
            mod_path: &node.path,
            from_top,
            label: &node.label,
            local_uses,
            local_globs,
            edges: BTreeSet::new(),
        }
    }

    fn record_abs(&mut self, abs: Vec<String>, kind: ViolationKind) {
        if kind == ViolationKind::Import
            && let Some(hop_top) = abs.first()
            && self.index.top_modules.contains(hop_top)
            && hop_top != self.from_top
        {
            let hop_item = abs.last().cloned().unwrap_or_else(|| hop_top.clone());
            self.edges.insert((hop_top.clone(), hop_item, kind));
        }
        if let Some((to_top, item)) = self.index.resolve_target(abs)
            && to_top != self.from_top
        {
            self.edges.insert((to_top, item, kind));
        }
    }

    fn check_path_segments(&mut self, segs: &[String], is_use_tree: bool, kind: ViolationKind) {
        if segs.is_empty() {
            return;
        }
        if let Some(abs) =
            to_crate_absolute(self.mod_path, segs, is_use_tree, &self.index.top_modules)
        {
            self.record_abs(abs, kind);
            return;
        }
        // Check local `use` aliases (e.g., `use crate::device as dev; dev::GpuInit`).
        if let Some(base) = self.local_uses.get(&segs[0]) {
            let mut abs = base.clone();
            abs.extend_from_slice(&segs[1..]);
            self.record_abs(abs, kind);
            return;
        }
        // Check local glob imports (`use crate::foo::*;`) for unqualified
        // references to re-exported or defined items in the glob target.
        for glob_base in self.local_globs.clone() {
            let key = (glob_base.clone(), segs[0].clone());
            if self.index.reexports.contains_key(&key)
                || self.index.defined_types.contains_key(&key)
                || self.index.glob_reexports.contains_key(&glob_base)
            {
                let mut candidate = glob_base;
                candidate.extend_from_slice(segs);
                let resolved = self.index.resolve_reexports(candidate.clone());
                if resolved != candidate || self.index.defined_types.contains_key(&key) {
                    self.record_abs(candidate, kind);
                }
            }
        }
    }

    /// Scans a macro `TokenStream` recursively for `crate::...`, `super::...`,
    /// `self::...`, `flui_engine::...`, and locally aliased paths.
    fn scan_tokens(&mut self, stream: proc_macro2::TokenStream) {
        let tokens: Vec<TokenTree> = stream.into_iter().collect();
        let mut i = 0;
        while i < tokens.len() {
            match &tokens[i] {
                TokenTree::Group(g) => {
                    self.scan_tokens(g.stream());
                    i += 1;
                }
                TokenTree::Ident(id) => {
                    let first = id.to_string();
                    let starts_rooted =
                        matches!(first.as_str(), "crate" | "super" | "self" | "flui_engine")
                            || self.local_uses.contains_key(&first);
                    if starts_rooted {
                        let mut segs = vec![first];
                        let mut j = i + 1;
                        while j + 2 < tokens.len() {
                            let is_colons = matches!(
                                (&tokens[j], &tokens[j + 1]),
                                (TokenTree::Punct(p1), TokenTree::Punct(p2))
                                    if p1.as_char() == ':' && p2.as_char() == ':'
                            );
                            if !is_colons {
                                break;
                            }
                            match &tokens[j + 2] {
                                TokenTree::Ident(next_id) => {
                                    segs.push(next_id.to_string());
                                    j += 3;
                                }
                                _ => break,
                            }
                        }
                        if segs.len() > 1 {
                            self.check_path_segments(&segs, false, ViolationKind::Import);
                            i = j;
                            continue;
                        }
                    }
                    i += 1;
                }
                _ => i += 1,
            }
        }
    }
}

impl<'ast> Visit<'ast> for ModuleChecker<'_> {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        if item_is_test_only(item) {
            return;
        }
        syn::visit::visit_item(self, item);
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        let attrs: &[syn::Attribute] = match item {
            syn::ImplItem::Const(i) => &i.attrs,
            syn::ImplItem::Fn(i) => &i.attrs,
            syn::ImplItem::Type(i) => &i.attrs,
            syn::ImplItem::Macro(i) => &i.attrs,
            _ => &[],
        };
        if is_test_only_cfg(attrs) {
            return;
        }
        syn::visit::visit_impl_item(self, item);
    }

    fn visit_item_use(&mut self, item_use: &'ast syn::ItemUse) {
        if is_test_only_cfg(&item_use.attrs) {
            return;
        }
        // ADR-0458 §2: A `pub use` at the root of a public module (`device`,
        // `executor`, `surface`) forms a public path and is not an edge of
        // that module.
        if matches!(item_use.vis, syn::Visibility::Public(_))
            && self.mod_path.len() == 1
            && PUBLIC_REEXPORT_MODULES.contains(&self.from_top)
        {
            return;
        }
        let mut entries = Vec::new();
        flatten_use_tree(&mut Vec::new(), &item_use.tree, &mut entries);
        for (segs, _, _) in entries {
            self.check_path_segments(&segs, true, ViolationKind::Import);
        }
    }

    fn visit_item_impl(&mut self, item_impl: &'ast syn::ItemImpl) {
        if is_test_only_cfg(&item_impl.attrs) {
            return;
        }
        if item_impl.trait_.is_none()
            && let syn::Type::Path(type_path) = item_impl.self_ty.as_ref()
        {
            let segs: Vec<String> = type_path
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect();
            self.check_path_segments(&segs, false, ViolationKind::InherentImpl);
        }
        syn::visit::visit_item_impl(self, item_impl);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segs: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        self.check_path_segments(&segs, false, ViolationKind::Import);
        syn::visit::visit_path(self, path);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.scan_tokens(mac.tokens.clone());
        syn::visit::visit_macro(self, mac);
    }
}

fn row_of(module: &str, rows: &[(&str, usize)]) -> Option<usize> {
    rows.iter()
        .find_map(|&(name, row)| (name == module).then_some(row))
}

fn check_crate(
    top_mods: &[String],
    nodes: &[ModuleNode],
    rows: &[(&str, usize)],
) -> (Vec<String>, Vec<Violation>) {
    let missing_rows: Vec<String> = top_mods
        .iter()
        .filter(|m| row_of(m, rows).is_none())
        .cloned()
        .collect();

    let index = build_index(top_mods, nodes);
    let mut violations = Vec::new();

    for node in nodes {
        if node.path.is_empty() {
            // Crate root (`lib.rs`) sits above every row (ADR-0458 §1).
            continue;
        }
        let from_top = node.path[0].as_str();
        let Some(from_row) = row_of(from_top, rows) else {
            continue;
        };
        let mut checker = ModuleChecker::new(&index, node);
        for item in &node.items {
            checker.visit_item(item);
        }
        for (to_top, item, kind) in checker.edges {
            let Some(to_row) = row_of(&to_top, rows) else {
                continue;
            };
            let is_violation = match kind {
                // Inherent impl outside the defining module is forbidden regardless of row.
                ViolationKind::InherentImpl => true,
                // Import must go strictly downward.
                ViolationKind::Import => to_row >= from_row,
            };
            if is_violation {
                violations.push(Violation {
                    from: from_top.to_owned(),
                    to: to_top,
                    item,
                    kind,
                    site: checker.label.to_owned(),
                });
            }
        }
    }

    violations.sort();
    violations.dedup();
    (missing_rows, violations)
}

#[test]
fn top_level_modules_import_downward() {
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (top_mods, nodes) = collect_modules_from_disk(&src_dir);
    assert!(
        top_mods.iter().any(|m| m == "device") && top_mods.iter().any(|m| m == "replay"),
        "the walk reaches flui-engine's top-level modules"
    );

    let (missing_rows, violations) = check_crate(&top_mods, &nodes, ROWS);

    assert!(
        missing_rows.is_empty(),
        "top-level `mod` in src/lib.rs has no row in ADR-0458 §1: {missing_rows:?}"
    );

    assert!(
        violations.is_empty(),
        "ADR-0458 module hierarchy check failed:\n\
         Violations ({}):\n{}",
        violations.len(),
        violations
            .iter()
            .map(|v| format!(
                "  {:?}: {} -> {} :: {} (in {})",
                v.kind, v.from, v.to, v.item, v.site
            ))
            .collect::<Vec<_>>()
            .join("\n"),
    );
}

#[test]
fn import_walk_reads_every_form_of_a_path() {
    let rows: &[(&str, usize)] = &[
        ("device", 1),
        ("resources", 2),
        ("replay", 7),
        ("layers", 9),
        ("gpu_context", 13),
    ];

    let lib: syn::File = syn::parse_quote! {
        pub mod device;
        mod resources;
        mod replay;
        mod layers;
        mod gpu_context;
        pub use gpu_context::GpuContext;
    };

    let device: syn::File = syn::parse_quote! {
        // Public re-export in a public module is NOT an edge of `device`.
        pub use crate::gpu_context::GpuInit;
        pub use crate::gpu_context::GlobUpward;
        pub struct DeviceType;
    };

    let gpu_context: syn::File = syn::parse_quote! {
        pub struct GpuContext;
        pub struct GpuInit;
        pub struct GlobUpward;
    };

    let replay: syn::File = syn::parse_quote! {
        pub struct GpuReplay;
    };

    // `resources` (row 2) imports from `gpu_context` (row 13) and `replay` (row 7)
    // using every path form named in ADR-0458 §2:
    let resources: syn::File = syn::parse_quote! {
        // 1. Crate-root `pub use` without module name (`crate::GpuContext` -> `gpu_context`).
        use crate::GpuContext;
        // 2. Public module re-export (`crate::device::GpuInit` -> `gpu_context`).
        use crate::device::GpuInit;
        // 3. `cfg(all(test, feature = "testing"))` is test-only and MUST be skipped.
        #[cfg(all(test, feature = "testing"))]
        use crate::replay::SkippedInAllTest;
        // 4. `cfg(any(test, feature = "testing"))` is NOT test-only and MUST be checked.
        #[cfg(any(test, feature = "testing"))]
        use crate::replay::CheckedInAnyTest;
        // 5. `cfg(test)` is test-only and MUST be skipped.
        #[cfg(test)]
        fn test_only() {
            let _ = crate::replay::SkippedInTest;
        }
        // 6. `cfg(feature = "testing")` is production and MUST be checked.
        #[cfg(feature = "testing")]
        fn feature_testing() {
            let _ = crate::replay::CheckedInFeatureTesting;
        }
        // 7. Macro token stream (`crate :: replay :: FromMacro`).
        fn in_macro() {
            let _ = stringify!(crate::replay::FromMacro);
        }
        // 8. `use` alias to a public module followed by a re-exported item.
        use crate::device as dev;
        fn via_alias(_: dev::GpuInit) {}
        // 9. Upward hop through a higher-row `pub(crate) use` shim (`layers` re-exports `device::DeviceType`).
        use crate::layers::DeviceType;
        // 10. Glob import of a lower module that re-exports an upward item (`device::GlobUpward` -> `gpu_context`).
        use crate::device::*;
        fn via_glob(_: GlobUpward) {}
    };

    // Nested submodule `resources::sub` using `super::super::replay::ViaSuperSuper`.
    let resources_sub: syn::File = syn::parse_quote! {
        fn via_super_super() {
            let _ = super::super::replay::ViaSuperSuper;
        }
    };

    // `layers` (row 9) has an inherent `impl` of `replay::GpuReplay` (row 7),
    // which is downward in row order but forbidden as a foreign inherent impl.
    let layers: syn::File = syn::parse_quote! {
        pub(crate) use crate::device::DeviceType;
        use crate::replay::GpuReplay;
        impl GpuReplay {
            fn foreign(&self) {}
        }
    };

    let top_mods = vec![
        "device".to_owned(),
        "resources".to_owned(),
        "replay".to_owned(),
        "layers".to_owned(),
        "gpu_context".to_owned(),
    ];
    let nodes = vec![
        ModuleNode {
            path: vec![],
            label: "lib.rs".to_owned(),
            items: lib.items,
        },
        ModuleNode {
            path: vec!["device".to_owned()],
            label: "device.rs".to_owned(),
            items: device.items,
        },
        ModuleNode {
            path: vec!["gpu_context".to_owned()],
            label: "gpu_context.rs".to_owned(),
            items: gpu_context.items,
        },
        ModuleNode {
            path: vec!["replay".to_owned()],
            label: "replay.rs".to_owned(),
            items: replay.items,
        },
        ModuleNode {
            path: vec!["resources".to_owned()],
            label: "resources.rs".to_owned(),
            items: resources.items,
        },
        ModuleNode {
            path: vec!["resources".to_owned(), "sub".to_owned()],
            label: "resources/sub.rs".to_owned(),
            items: resources_sub.items,
        },
        ModuleNode {
            path: vec!["layers".to_owned()],
            label: "layers.rs".to_owned(),
            items: layers.items,
        },
    ];

    let (missing_rows, violations) = check_crate(&top_mods, &nodes, rows);
    assert_eq!(missing_rows, Vec::<String>::new());

    let summary: Vec<(String, String, String, ViolationKind)> = violations
        .into_iter()
        .map(|v| (v.from, v.to, v.item, v.kind))
        .collect();

    assert_eq!(
        summary,
        vec![
            (
                "layers".to_owned(),
                "replay".to_owned(),
                "GpuReplay".to_owned(),
                ViolationKind::InherentImpl,
            ),
            (
                "resources".to_owned(),
                "gpu_context".to_owned(),
                "GlobUpward".to_owned(),
                ViolationKind::Import,
            ),
            (
                "resources".to_owned(),
                "gpu_context".to_owned(),
                "GpuContext".to_owned(),
                ViolationKind::Import,
            ),
            (
                "resources".to_owned(),
                "gpu_context".to_owned(),
                "GpuInit".to_owned(),
                ViolationKind::Import,
            ),
            (
                "resources".to_owned(),
                "layers".to_owned(),
                "DeviceType".to_owned(),
                ViolationKind::Import,
            ),
            (
                "resources".to_owned(),
                "replay".to_owned(),
                "CheckedInAnyTest".to_owned(),
                ViolationKind::Import,
            ),
            (
                "resources".to_owned(),
                "replay".to_owned(),
                "CheckedInFeatureTesting".to_owned(),
                ViolationKind::Import,
            ),
            (
                "resources".to_owned(),
                "replay".to_owned(),
                "FromMacro".to_owned(),
                ViolationKind::Import,
            ),
            (
                "resources".to_owned(),
                "replay".to_owned(),
                "ViaSuperSuper".to_owned(),
                ViolationKind::Import,
            ),
        ]
    );
}
