//! The code a kept value runs (ADR-0394 §4): what a reassemble cannot give an edit, named from
//! the edit.
//!
//! A closure or `async` block a `State` keeps runs the code of the image that made it until a
//! restart: one written in a `create_state`, an `init_state` or the entry, and one a method hands
//! to a field of `self` (assigned to it, or passed to a method called on it, as
//! `self.listeners.push(..)`). So does a function such a body names (calls or passes as a value),
//! and what that function names in turn, and the `create_state`, `init_state` and entry
//! themselves, which a reassemble does not run again. The process cannot see which bodies those
//! are, so the run names them from the sources.
//!
//! The names are followed through the reloadable crate's own functions, without types: a path
//! (`helper()`, `Counter::step`, `.map(helper)`) reaches every function of that last name, a
//! method call every method of that name, and a call it cannot name (through a field, a local or
//! a returned closure) every function. So a common name (`new`, `get`) over-names rather than
//! misses. What it does not see: a call in macro tokens that do not parse as expressions, a call
//! the compiler writes (an operator, `?`, `for`, `Drop`, a `Display` a `format!` runs), and a
//! closure a function returns to a kept body. Test code (`#[cfg(test)]` modules, `#[test]`
//! functions) is not read. A body is told from its earlier self by its file, its label
//! (`Type::method` or `function`) and its place among the bodies of that label in the file, and
//! by the digest of its tokens, so a comment changes nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use flui_protocol::reload::KeptBody;
use proc_macro2::TokenStream;
use quote::ToTokens as _;
use sha2::{Digest as _, Sha256};
use syn::punctuated::Punctuated;
use syn::visit::Visit;

/// A name as the source spells it, which the reach follows.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Call {
    /// `name(..)`, `Path::name(..)`, or the path `name` given as a value.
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
    /// Every name its body follows.
    calls: Vec<Call>,
    /// The names the closures and `async` blocks it gives a kept value follow: each one of a
    /// kept body, and each one it hands to a field of `self`.
    kept_calls: Vec<Call>,
}

/// The bodies of one source file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FileBodies {
    bodies: Vec<Body>,
}

impl FileBodies {
    /// The bodies a parsed Rust `file` declares outside its test code.
    pub(crate) fn from_file(file: &syn::File) -> Self {
        let mut collect = Collect {
            owner: None,
            bodies: Vec::new(),
        };
        collect.visit_file(file);
        Self {
            bodies: collect.bodies,
        }
    }

    /// The bodies `source` declares outside its test code; none when it does not parse.
    #[cfg(test)]
    pub(crate) fn of(source: &str) -> Self {
        syn::parse_file(source).map_or_else(|_| Self::default(), |file| Self::from_file(&file))
    }

    /// Each body with its place among the bodies of its label in this file, from 0.
    fn placed(&self) -> impl Iterator<Item = (usize, &Body)> {
        let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
        self.bodies.iter().map(move |body| {
            let place = seen.entry(body.label.as_str()).or_default();
            let this = *place;
            *place += 1;
            (this, body)
        })
    }
}

/// A body an edit changed that runs on in a kept value until a restart.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct KeptEdit {
    pub(crate) file: PathBuf,
    pub(crate) label: String,
}

/// One body of the crate: its file, its label and its place among that label's bodies there.
type BodyKey<'a> = (&'a Path, &'a str, usize);

/// The bodies `before` and `after` both have whose code changed, that a kept value runs: a kept
/// body itself, or one the names of a kept closure reach. Sorted by file and label, each once.
pub(crate) fn kept_edits(
    before: &BTreeMap<PathBuf, FileBodies>,
    after: &BTreeMap<PathBuf, FileBodies>,
) -> Vec<KeptEdit> {
    let earlier: BTreeMap<BodyKey<'_>, [u8; 32]> = before
        .iter()
        .flat_map(|(file, bodies)| {
            bodies.placed().map(move |(place, body)| {
                ((file.as_path(), body.label.as_str(), place), body.digest)
            })
        })
        .collect();
    let all: Vec<(BodyKey<'_>, &Body)> = after
        .iter()
        .flat_map(|(file, bodies)| {
            bodies
                .placed()
                .map(move |(place, body)| ((file.as_path(), body.label.as_str(), place), body))
        })
        .collect();
    let changed: Vec<(BodyKey<'_>, &Body)> = all
        .iter()
        .filter(|(key, body)| {
            earlier
                .get(key)
                .is_some_and(|digest| *digest != body.digest)
        })
        .copied()
        .collect();
    if changed.is_empty() {
        return Vec::new();
    }
    let mut pending: Vec<&Call> = all
        .iter()
        .flat_map(|(_, body)| body.kept_calls.iter())
        .collect();
    let mut followed: BTreeSet<&Call> = BTreeSet::new();
    let mut reached: BTreeSet<BodyKey<'_>> = BTreeSet::new();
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
        for (key, body) in &all {
            if body.name == name && (body.method || !method) && reached.insert(*key) {
                pending.extend(body.calls.iter());
            }
        }
    }
    let mut kept: Vec<KeptEdit> = changed
        .into_iter()
        .filter(|(key, body)| unnamed || body.kept || reached.contains(key))
        .map(|((file, label, _), _)| KeptEdit {
            file: file.to_path_buf(),
            label: label.to_owned(),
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
        if is_test_code(attrs) {
            return;
        }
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
        let kept_calls = if kept {
            let mut expression_names = ExpressionNames(Vec::new());
            expression_names.visit_block(block);
            expression_names.0
        } else {
            let mut returned_names = ReturnedNames { calls: Vec::new() };
            returned_names.visit_block(block);
            returned_names.calls
        };
        let digest = Sha256::digest(block.to_token_stream().to_string().as_bytes()).into();
        self.bodies.push(Body {
            label,
            name,
            method,
            kept,
            digest,
            calls: calls.0,
            kept_calls,
        });
    }
}

impl<'ast> Visit<'ast> for Collect {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        let owner = self.owner.take();
        self.body(&item.sig.ident, &item.attrs, false, &item.block);
        if let Some(initial) = initial_states(item) {
            self.owner = Some(item.sig.ident.to_string());
            let create_state = syn::Ident::new("create_state", item.sig.ident.span());
            self.body(&create_state, &item.attrs, false, &initial);
            self.owner = None;
        }
        // An item inside a body is the body's own: it is visited with no owner.
        if !is_test_code(&item.attrs) {
            syn::visit::visit_block(self, &item.block);
        }
        self.owner = owner;
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if is_test_code(&item.attrs) {
            return;
        }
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
        if is_test_code(&item.attrs) {
            return;
        }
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

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if !is_test_code(&item.attrs) {
            syn::visit::visit_item_mod(self, item);
        }
    }
}

/// The `create_state` of a view written as a `#[component]` function: the expressions of its
/// `#[state(..)]` parameters, which the macro puts there.
fn initial_states(item: &syn::ItemFn) -> Option<syn::Block> {
    let named = |attr: &syn::Attribute, name: &str| {
        attr.path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == name)
    };
    if !item.attrs.iter().any(|attr| named(attr, "component")) {
        return None;
    }
    let stmts: Vec<syn::Stmt> = item
        .sig
        .inputs
        .iter()
        .filter_map(|argument| match argument {
            syn::FnArg::Typed(argument) => Some(&argument.attrs),
            syn::FnArg::Receiver(_) => None,
        })
        .flatten()
        .filter(|attr| named(attr, "state"))
        .filter_map(|attr| attr.parse_args().ok())
        .map(|initial| syn::Stmt::Expr(initial, Some(syn::token::Semi::default())))
        .collect();
    (!stmts.is_empty()).then(|| syn::Block {
        brace_token: syn::token::Brace::default(),
        stmts,
    })
}

/// `#[test]` or `#[cfg(test)]`.
fn is_test_code(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("test")
            || (attr.path().is_ident("cfg")
                && attr.meta.require_list().is_ok_and(|list| {
                    list.tokens.clone().into_iter().any(|token| {
                        matches!(token, proc_macro2::TokenTree::Ident(ident) if ident == "test")
                    })
                }))
    })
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

/// Every name a block follows: its calls, and each path it uses as a value, macro arguments
/// that parse included. An item declared inside it is not its code.
#[derive(Default)]
struct Calls(Vec<Call>);

impl<'ast> Visit<'ast> for Calls {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if !matches!(&*call.func, syn::Expr::Path(_)) {
            self.0.push(Call::Unnamed);
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        // A local's name is a path too: it reaches a function only when one shares it.
        if let Some(segment) = path.path.segments.last() {
            self.0.push(Call::Path(segment.ident.to_string()));
        }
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

/// The names a body hands a kept value: everything a kept body hands on, and what a method hands
/// a field of `self`.
struct ReturnedNames {
    calls: Vec<Call>,
}

impl ReturnedNames {
    fn handed(&mut self, expr: &syn::Expr) {
        let mut expression_names = ExpressionNames(Vec::new());
        expression_names.visit_expr(expr);
        self.calls.extend(expression_names.0);
    }
}

impl<'ast> Visit<'ast> for ReturnedNames {
    fn visit_expr_assign(&mut self, assign: &'ast syn::ExprAssign) {
        if is_rooted_at_self_field(&assign.left) {
            self.handed(&assign.right);
        }
        syn::visit::visit_expr_assign(self, assign);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if is_rooted_at_self_field(&call.receiver) {
            for argument in &call.args {
                self.handed(argument);
            }
        }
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

/// The names what an expression hands on follows: the body of each closure and `async` block in
/// it, and each path it gives as a value (`Self::tick`, `helper`). A path it calls runs now and
/// is not handed on.
struct ExpressionNames(Vec<Call>);

impl<'ast> Visit<'ast> for ExpressionNames {
    fn visit_expr_closure(&mut self, closure: &'ast syn::ExprClosure) {
        let mut calls = Calls::default();
        calls.visit_expr(&closure.body);
        self.0.extend(calls.0);
    }

    fn visit_expr_async(&mut self, block: &'ast syn::ExprAsync) {
        let mut calls = Calls::default();
        calls.visit_block(&block.block);
        self.0.extend(calls.0);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if !matches!(&*call.func, syn::Expr::Path(_)) {
            self.visit_expr(&call.func);
        }
        for argument in &call.args {
            self.visit_expr(argument);
        }
    }

    fn visit_expr_path(&mut self, path: &'ast syn::ExprPath) {
        if let Some(segment) = path.path.segments.last() {
            self.0.push(Call::Path(segment.ident.to_string()));
        }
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

/// A place reached from a field of `self`: `self.a`, `self.a.b`, `*self.a.borrow_mut()`,
/// `self.a[0]`.
fn is_rooted_at_self_field(expr: &syn::Expr) -> bool {
    match expr {
        syn::Expr::Field(field) => match &*field.base {
            syn::Expr::Path(path) => path.path.is_ident("self"),
            base => is_rooted_at_self_field(base),
        },
        syn::Expr::MethodCall(call) => is_rooted_at_self_field(&call.receiver),
        syn::Expr::Unary(unary) => is_rooted_at_self_field(&unary.expr),
        syn::Expr::Index(index) => is_rooted_at_self_field(&index.expr),
        syn::Expr::Paren(paren) => is_rooted_at_self_field(&paren.expr),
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

    use super::{FileBodies, KeptEdit, kept_edits};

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

    /// A component's `#[state(..)]` is its `create_state`: what it calls stays on the old code.
    #[test]
    fn a_function_a_components_state_keeps_is_named() {
        const COMPONENT: &str = r#"
#[component]
fn Clock(
    ctx: &dyn BuildContext,
    #[state(ctx.listen(move || on_tick()))] tick: Subscription,
) -> impl IntoView {
    Text::new(label())
}
fn on_tick() { let _ = 1; }
fn label() -> String { "one".to_owned() }
"#;
        for (edit, named) in [
            (("let _ = 1", "let _ = 2"), vec!["on_tick"]),
            (("\"one\"", "\"two\""), vec![]),
            (("Text::new(label())", "Text::new(label() + \"!\")"), vec![]),
        ] {
            let after = COMPONENT.replacen(edit.0, edit.1, 1);
            assert_ne!(after, COMPONENT, "the edit {edit:?} changes the source");
            let kept: Vec<String> = kept_edits(&crate_of(COMPONENT), &crate_of(&after))
                .into_iter()
                .map(|kept| kept.label)
                .collect();
            assert_eq!(kept, named, "{edit:?}");
        }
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

    fn labels(before: &str, after: &str) -> Vec<String> {
        kept_edits(&crate_of(before), &crate_of(after))
            .into_iter()
            .map(|kept| kept.label)
            .collect()
    }

    /// Two bodies of one label in a file are told apart by their place: an edit of the second
    /// names it once, and the first, unchanged, is not named; a body of that label in another
    /// file is not named by an edit of this one.
    #[test]
    fn bodies_of_one_label_are_told_apart_by_file_and_place() {
        let before = r"
impl ViewState<V> for S {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) { self.f = Some(Box::new(|| go())); }
}
mod a { pub fn go() { let _ = 1; } }
mod b { pub fn go() { let _ = 2; } }
fn unreached() { let _ = 5; }
";
        let after = before.replacen("let _ = 2;", "let _ = 3;", 1);
        assert_eq!(labels(before, &after), ["go"]);
        assert_eq!(
            labels(before, &before.replacen("let _ = 5;", "let _ = 6;", 1)),
            Vec::<String>::new(),
            "two unchanged bodies of one label are not each other's edit"
        );
        let other = "fn go() { let _ = 9; }";
        let files = |second: &str| {
            BTreeMap::from([
                (PathBuf::from("src/lib.rs"), FileBodies::of(before)),
                (PathBuf::from("src/other.rs"), FileBodies::of(second)),
            ])
        };
        let edited = other.replacen('9', "8", 1);
        assert_eq!(
            kept_edits(&files(other), &files(&edited)),
            [KeptEdit {
                file: PathBuf::from("src/other.rs"),
                label: "go".to_owned()
            }],
            "a name reaches its bodies in every file, each named with its own"
        );
        let first = before.replacen("let _ = 1;", "let _ = 4;", 1);
        let both = first.replacen("let _ = 2;", "let _ = 3;", 1);
        assert_eq!(labels(before, &both), ["go"], "each label once");
    }

    /// A function a kept value is handed as a value, a closure or an `async` block handed to a
    /// method of a field of `self`, and one assigned through a field's field are followed; test
    /// code is not read, and a method call does not reach a free function of its name.
    #[test]
    fn values_handed_to_kept_state_are_followed() {
        let source = r"
impl S {
    fn arm(&mut self) {
        self.listeners.push(Box::new(|| fired()));
        self.inner.slot = Some(Box::new(|| nested()));
        *self.cell.borrow_mut() = Some(Box::pin(async { awaited() }));
        let local = || not_kept();
        local();
    }
}
impl ViewState<V> for S {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) { ctx.listen(Self::tick); }
}
impl S {
    fn tick(&self) { let _ = 0; }
}
fn fired() { let _ = 1; }
fn nested() { let _ = 2; }
fn awaited() { let _ = 3; }
fn not_kept() { let _ = 4; }
fn rest() { let _ = 5; }
#[cfg(test)]
mod tests { fn fired() { let _ = 6; } }
#[test]
fn awaited_test() { let _ = 7; }
";
        for (from, to, named) in [
            ("let _ = 0;", "let _ = 10;", &["S::tick"][..]),
            ("let _ = 1;", "let _ = 11;", &["fired"]),
            ("let _ = 2;", "let _ = 12;", &["nested"]),
            ("let _ = 3;", "let _ = 13;", &["awaited"]),
            ("let _ = 4;", "let _ = 14;", &[]),
            ("let _ = 6;", "let _ = 16;", &[]),
            ("let _ = 7;", "let _ = 17;", &[]),
        ] {
            assert_eq!(
                labels(source, &source.replacen(from, to, 1)),
                named,
                "{from}"
            );
        }
        let method = r"
impl ViewState<V> for S {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) { self.f = Some(Box::new(|| self.rest())); }
}
fn rest() { let _ = 5; }
";
        assert_eq!(
            labels(method, &method.replacen("let _ = 5;", "let _ = 15;", 1)),
            Vec::<String>::new(),
            "a method call reaches methods only"
        );
    }

    #[test]
    fn the_report_names_each_body_with_its_file() {
        let kept = [KeptEdit {
            file: PathBuf::from("src/lib.rs"),
            label: "refresh".to_owned(),
        }];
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
