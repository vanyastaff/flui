//! The code a kept value runs (ADR-0394 §4): what a reassemble cannot give an edit, named from
//! the edit.
//!
//! A closure a `State` keeps runs the code of the image that made it until a restart: one written
//! in a `create_state`, an `init_state` or the entry, and one a method stores in a field of
//! `self`. So does the function a closure of those calls, and what that function calls, and the
//! `create_state`, `init_state` and entry themselves, which a reassemble does not run again. The
//! process cannot see which bodies those are, so the run names them from the sources.
//!
//! The calls are followed by name through the reloadable crate's own functions, from every such
//! closure: a path call (`helper()`, `Counter::step()`) reaches every function of that last name,
//! a method call every method of that name, and a call it cannot name (through a field, a local
//! or a returned closure) every function. Macro arguments that parse as expressions are read as
//! code, others are not. A body is told from its earlier self by its file and its label
//! (`Type::method` or `function`), and by the digest of its tokens, so a comment changes nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use flui_protocol::reload::KeptBody;
use proc_macro2::TokenStream;
use quote::ToTokens as _;
use sha2::{Digest as _, Sha256};
use syn::punctuated::Punctuated;
use syn::visit::Visit;

/// A call as the source spells it, which the reach follows by name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Call {
    /// `name(..)`, `Path::name(..)`.
    Path(String),
    /// `receiver.name(..)`.
    Method(String),
    /// A call of something that is not a path: a field, a local, a call's result.
    Unnamed,
}

/// One function or method with a body.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Body {
    /// What the report calls it: `CounterState::increment`, `helper`.
    label: String,
    /// The name a call reaches it by.
    name: String,
    /// Whether it takes `self`, so a method call reaches it.
    method: bool,
    /// A `create_state`, an `init_state` or the entry: a reassemble does not run it again.
    kept: bool,
    digest: [u8; 32],
    /// Every call its body makes.
    calls: Vec<Call>,
    /// The calls of the closures it gives a kept value: each closure of a kept body, and each one
    /// it stores in a field of `self`.
    kept_calls: Vec<Call>,
}

/// The bodies of one source file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FileBodies {
    bodies: Vec<Body>,
}

impl FileBodies {
    /// The bodies `source` declares; none when it does not parse.
    pub(crate) fn of(source: &str) -> Self {
        let Ok(file) = syn::parse_file(source) else {
            return Self::default();
        };
        let mut collect = Collect {
            owner: None,
            bodies: Vec::new(),
        };
        collect.visit_file(&file);
        Self {
            bodies: collect.bodies,
        }
    }
}

/// A body an edit changed that runs on in a kept value until a restart.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct KeptEdit {
    pub(crate) file: PathBuf,
    pub(crate) label: String,
}

/// The bodies `before` and `after` both have whose code changed, that a kept value runs: a kept
/// body itself, or one the calls of a kept closure reach. Sorted by file and label.
pub(crate) fn kept_edits(
    before: &BTreeMap<PathBuf, FileBodies>,
    after: &BTreeMap<PathBuf, FileBodies>,
) -> Vec<KeptEdit> {
    let changed: Vec<(&Path, &Body)> = after
        .iter()
        .flat_map(|(file, bodies)| bodies.bodies.iter().map(move |body| (file.as_path(), body)))
        .filter(|(file, body)| {
            before.get(*file).is_some_and(|before| {
                before
                    .bodies
                    .iter()
                    .any(|earlier| earlier.label == body.label && earlier.digest != body.digest)
            })
        })
        .collect();
    if changed.is_empty() {
        return Vec::new();
    }
    let all = || after.values().flat_map(|bodies| bodies.bodies.iter());
    let mut pending: Vec<&Call> = all().flat_map(|body| body.kept_calls.iter()).collect();
    let mut followed: BTreeSet<&Call> = BTreeSet::new();
    let mut reached: BTreeSet<(&str, bool)> = BTreeSet::new();
    let mut unnamed = false;
    while let Some(call) = pending.pop() {
        if !followed.insert(call) {
            continue;
        }
        let (name, method) = match call {
            Call::Path(name) => (name.as_str(), false),
            Call::Method(name) => (name.as_str(), true),
            Call::Unnamed => {
                unnamed = true;
                continue;
            }
        };
        for body in all().filter(|body| body.name == name && (body.method || !method)) {
            if reached.insert((body.label.as_str(), body.method)) {
                pending.extend(body.calls.iter());
            }
        }
    }
    let mut kept: Vec<KeptEdit> = changed
        .into_iter()
        .filter(|(_, body)| {
            unnamed || body.kept || reached.contains(&(body.label.as_str(), body.method))
        })
        .map(|(file, body)| KeptEdit {
            file: file.to_path_buf(),
            label: body.label.clone(),
        })
        .collect();
    kept.sort();
    kept.dedup();
    kept
}

/// The edits `kept` as the run's report names them, each file named by `path`.
pub(crate) fn reported(kept: &[KeptEdit], path: impl Fn(&Path) -> String) -> Vec<KeptBody> {
    kept.iter()
        .map(|kept| KeptBody::new(path(&kept.file), kept.label.clone()))
        .collect()
}

/// The run's warning of the edits `kept`, or `None` when there are none.
pub(crate) fn warning(kept: &[KeptEdit], path: impl Fn(&Path) -> String) -> Option<String> {
    if kept.is_empty() {
        return None;
    }
    let named = kept
        .iter()
        .map(|kept| format!("`{}` ({})", kept.label, path(&kept.file)))
        .collect::<Vec<String>>()
        .join(", ");
    Some(format!(
        "State this app keeps runs these bodies as they were until a restart (R): {named}"
    ))
}

/// Collects the bodies of a file, each with the type of the `impl` it is in.
struct Collect {
    owner: Option<String>,
    bodies: Vec<Body>,
}

impl Collect {
    fn body(
        &mut self,
        name: &syn::Ident,
        attrs: &[syn::Attribute],
        method: bool,
        block: &syn::Block,
    ) {
        let name = name.to_string();
        let label = match &self.owner {
            Some(owner) => format!("{owner}::{name}"),
            None => name.clone(),
        };
        let entry = attrs.iter().any(|attr| {
            attr.path()
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "main")
        });
        let kept =
            entry || (self.owner.is_some() && (name == "create_state" || name == "init_state"));
        let mut calls = Calls::default();
        calls.visit_block(block);
        let mut stored = Stored {
            kept,
            calls: Vec::new(),
        };
        stored.visit_block(block);
        let digest = Sha256::digest(block.to_token_stream().to_string().as_bytes()).into();
        self.bodies.push(Body {
            label,
            name,
            method,
            kept,
            digest,
            calls: calls.0,
            kept_calls: stored.calls,
        });
    }
}

impl<'ast> Visit<'ast> for Collect {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        let owner = self.owner.take();
        self.body(&item.sig.ident, &item.attrs, false, &item.block);
        // An item inside a body is the body's own: it is visited with no owner.
        syn::visit::visit_block(self, &item.block);
        self.owner = owner;
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        let owner = self.owner.replace(type_name(&item.self_ty));
        for impl_item in &item.items {
            if let syn::ImplItem::Fn(function) = impl_item {
                let method = function.sig.receiver().is_some();
                self.body(
                    &function.sig.ident,
                    &function.attrs,
                    method,
                    &function.block,
                );
                let inner = self.owner.take();
                syn::visit::visit_block(self, &function.block);
                self.owner = inner;
            }
        }
        self.owner = owner;
    }

    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        let owner = self.owner.replace(item.ident.to_string());
        for trait_item in &item.items {
            if let syn::TraitItem::Fn(function) = trait_item
                && let Some(block) = &function.default
            {
                let method = function.sig.receiver().is_some();
                self.body(&function.sig.ident, &function.attrs, method, block);
            }
        }
        self.owner = owner;
    }
}

/// The last segment of an `impl`'s type: `CounterState` for `crate::CounterState<T>`.
fn type_name(ty: &syn::Type) -> String {
    match ty {
        syn::Type::Path(path) => path.path.segments.last().map_or_else(
            || ty.to_token_stream().to_string(),
            |segment| segment.ident.to_string(),
        ),
        syn::Type::Reference(reference) => type_name(&reference.elem),
        _ => ty.to_token_stream().to_string(),
    }
}

/// Every call a block makes, macro arguments that parse included. An item declared inside it is
/// not its code.
#[derive(Default)]
struct Calls(Vec<Call>);

impl<'ast> Visit<'ast> for Calls {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        self.0.push(match &*call.func {
            syn::Expr::Path(path) => path.path.segments.last().map_or(Call::Unnamed, |segment| {
                Call::Path(segment.ident.to_string())
            }),
            _ => Call::Unnamed,
        });
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.0.push(Call::Method(call.method.to_string()));
        syn::visit::visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if let Some(arguments) = macro_arguments(&mac.tokens) {
            for argument in &arguments {
                self.visit_expr(argument);
            }
        }
    }

    fn visit_item(&mut self, _item: &'ast syn::Item) {}
}

/// The calls of the closures a body gives a kept value: each of a kept body, and each it stores
/// in a field of `self`.
struct Stored {
    kept: bool,
    calls: Vec<Call>,
}

impl Stored {
    fn closures_in(&mut self, expr: &syn::Expr) {
        let mut closures = Closures(Vec::new());
        closures.visit_expr(expr);
        self.calls.extend(closures.0);
    }
}

impl<'ast> Visit<'ast> for Stored {
    fn visit_expr_closure(&mut self, closure: &'ast syn::ExprClosure) {
        if self.kept {
            let mut calls = Calls::default();
            calls.visit_expr(&closure.body);
            self.calls.extend(calls.0);
        } else {
            syn::visit::visit_expr_closure(self, closure);
        }
    }

    fn visit_expr_assign(&mut self, assign: &'ast syn::ExprAssign) {
        if !self.kept && is_field_of_self(&assign.left) {
            self.closures_in(&assign.right);
        }
        syn::visit::visit_expr_assign(self, assign);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if let Some(arguments) = macro_arguments(&mac.tokens) {
            for argument in &arguments {
                self.visit_expr(argument);
            }
        }
    }

    fn visit_item(&mut self, _item: &'ast syn::Item) {}
}

/// The calls of every closure in an expression.
struct Closures(Vec<Call>);

impl<'ast> Visit<'ast> for Closures {
    fn visit_expr_closure(&mut self, closure: &'ast syn::ExprClosure) {
        let mut calls = Calls::default();
        calls.visit_expr(&closure.body);
        self.0.extend(calls.0);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if let Some(arguments) = macro_arguments(&mac.tokens) {
            for argument in &arguments {
                self.visit_expr(argument);
            }
        }
    }

    fn visit_item(&mut self, _item: &'ast syn::Item) {}
}

/// `self.field`, at any depth (`self.a.b`).
fn is_field_of_self(expr: &syn::Expr) -> bool {
    match expr {
        syn::Expr::Field(field) => match &*field.base {
            syn::Expr::Path(path) => path.path.is_ident("self"),
            base => is_field_of_self(base),
        },
        _ => false,
    }
}

/// A macro's tokens as comma-separated expressions, when they parse as such.
fn macro_arguments(tokens: &TokenStream) -> Option<Punctuated<syn::Expr, syn::Token![,]>> {
    syn::parse::Parser::parse2(
        Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated,
        tokens.clone(),
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::{FileBodies, KeptEdit, kept_edits, warning};

    const APP: &str = r#"
use flui::prelude::*;

#[flui::main]
pub fn run() -> Result<(), flui::LaunchError> {
    flui::run_app(CounterView)
}

pub struct CounterState {
    count: Signal<usize>,
    on_tick: Option<Box<dyn Fn()>>,
}

impl StatefulView for CounterView {
    type State = CounterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let count = ctx.signal(start());
        ctx.listen(move || log_tick(count));
        CounterState { count, on_tick: None }
    }
}

impl ViewState<CounterView> for CounterState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.on_tick = Some(Box::new(|| refresh()));
    }

    fn build(&self, _view: &CounterView, ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(label(self.count.get(ctx)))
    }
}

impl CounterState {
    pub fn rearm(&mut self) {
        self.on_tick = Some(Box::new(move || self.step()));
    }

    fn step(&self) {
        format!("{}", pad(1));
    }
}

fn start() -> usize { 0 }
fn log_tick(count: Signal<usize>) { tick_line(); }
fn tick_line() { let _ = 1; }
fn refresh() { let _ = 2; }
fn pad(n: u32) -> u32 { n }
fn label(n: usize) -> String { n.to_string() }
"#;

    fn crate_of(source: &str) -> BTreeMap<PathBuf, FileBodies> {
        BTreeMap::from([(PathBuf::from("src/lib.rs"), FileBodies::of(source))])
    }

    fn kept(edit: (&str, &str)) -> Vec<String> {
        let after = APP.replacen(edit.0, edit.1, 1);
        assert_ne!(after, APP, "the edit {edit:?} changes the source");
        kept_edits(&crate_of(APP), &crate_of(&after))
            .into_iter()
            .map(|kept| kept.label)
            .collect()
    }

    /// A changed `create_state`, `init_state` or entry is named: a reassemble does not run any
    /// of them again.
    #[test]
    fn a_changed_init_state_is_named_in_the_report() {
        for (edit, named) in [
            (
                ("flui::run_app(CounterView)", "flui::run_app(CounterView)?"),
                "run",
            ),
            (
                ("ctx.signal(start())", "ctx.signal(start() + 1)"),
                "CounterView::create_state",
            ),
            (
                ("Box::new(|| refresh())", "Box::new(|| { refresh() })"),
                "CounterState::init_state",
            ),
        ] {
            assert_eq!(kept(edit), [named], "{edit:?}");
        }
    }

    /// A changed function a kept closure reaches is named, by a path call, a method call, a call
    /// through what it calls and a macro's argument; one only `build` reaches, or no closure at
    /// all, is not, and neither is a change a comment makes.
    #[test]
    fn a_changed_helper_a_stored_closure_calls_is_named() {
        for (edit, named) in [
            (
                ("fn refresh() { let _ = 2; }", "fn refresh() { let _ = 3; }"),
                &["refresh"][..],
            ),
            (
                (
                    "fn tick_line() { let _ = 1; }",
                    "fn tick_line() { let _ = 4; }",
                ),
                &["tick_line"],
            ),
            (
                (
                    "fn pad(n: u32) -> u32 { n }",
                    "fn pad(n: u32) -> u32 { n + 1 }",
                ),
                &["pad"],
            ),
            (
                ("format!(\"{}\", pad(1));", "format!(\"{}!\", pad(1));"),
                &["CounterState::step"],
            ),
            (("n.to_string() }", "n.to_string() + \"!\" }"), &[]),
            (
                ("fn start() -> usize { 0 }", "fn start() -> usize { 1 }"),
                &[],
            ),
            (("{ let _ = 2; }", "{ let _ = 2; /* again */ }"), &[]),
        ] {
            assert_eq!(kept(edit), named, "{edit:?}");
        }
        let unnamed = APP.replacen("Box::new(|| refresh())", "Box::new(|| (self.make)())", 1);
        let later = unnamed.replacen("n.to_string() }", "n.to_string() + \"!\" }", 1);
        assert_eq!(
            kept_edits(&crate_of(&unnamed), &crate_of(&later)),
            [KeptEdit {
                file: PathBuf::from("src/lib.rs"),
                label: "label".to_owned()
            }],
            "a call it cannot name reaches every changed body"
        );
    }

    /// The run's placement carries the kept bodies of a reassemble, against the build staged
    /// last; a restart applies every body and names none.
    #[test]
    fn a_placement_names_the_kept_bodies_only_at_a_reassemble() {
        use crate::commands::run::placement::{Placer, Shapes, Tier};

        let shapes = |source: &str| {
            let mut shapes = Shapes::default();
            shapes.insert(PathBuf::from("src/lib.rs"), source);
            shapes
        };
        let placer = Placer::new(shapes(APP));
        let edited = APP.replacen(
            "fn refresh() { let _ = 2; }",
            "fn refresh() { let _ = 3; }",
            1,
        );
        let placed = placer.place(shapes(&edited), &[], None);
        assert_eq!(placed.placement.tier, Tier::Reassemble);
        assert_eq!(
            placed.kept,
            [KeptEdit {
                file: PathBuf::from("src/lib.rs"),
                label: "refresh".to_owned()
            }]
        );
        let restarted = placer.place(shapes(&edited), &[], Some(Tier::Restart));
        assert!(restarted.kept.is_empty(), "{:?}", restarted.kept);
    }

    #[test]
    fn the_warning_and_the_report_name_each_body_with_its_file() {
        let kept = [KeptEdit {
            file: PathBuf::from("src/lib.rs"),
            label: "refresh".to_owned(),
        }];
        assert_eq!(
            warning(&kept, |path| path.display().to_string()).as_deref(),
            Some(
                "State this app keeps runs these bodies as they were until a restart (R): \
                 `refresh` (src/lib.rs)"
            )
        );
        assert_eq!(warning(&[], |_| String::new()), None);
        assert_eq!(
            super::reported(&kept, |path| format!("./{}", path.display())),
            [flui_protocol::reload::KeptBody::new(
                "./src/lib.rs".to_owned(),
                "refresh".to_owned()
            )],
            "the report names each file as the run names it"
        );
    }
}
