//! The shape of a source file: what of it a type's layout can depend on
//! (ADR-0393 §2).
//!
//! The shape is the file's items with the blocks of ordinary functions,
//! methods and closures taken out. What a block keeps stays in: each item
//! declared inside it, wherever it is nested, each `async` block and `async`
//! closure, whose future's layout is what it holds across an `.await`, and
//! each macro whose tokens hold an item keyword, since it may declare one.
//! The bodies of `const fn` and `async fn` stay whole, and so do the file's
//! own attributes. Comments, doc comments (`doc = "…"`), spans and whitespace
//! are left out.
//!
//! Each top-level item is digested on its own, so a change is named by the
//! first item whose digest moved.

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens as _;
use sha2::{Digest as _, Sha256};
use syn::visit::Visit;
use syn::visit_mut::VisitMut;

/// The keywords that open an item: a macro whose tokens hold one may
/// declare an item, so its whole invocation is shape.
const ITEM_KEYWORDS: [&str; 7] = ["struct", "enum", "union", "type", "impl", "fn", "static"];

/// One parsed file's shape: its top-level items in order, each with the
/// digest of its shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileShape {
    items: Vec<ItemShape>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ItemShape {
    /// What the report calls the item: `struct Counter`, `impl View for Counter`.
    label: String,
    digest: [u8; 32],
}

impl FileShape {
    /// The shape of `source`, or `None` when it does not parse as a Rust
    /// file.
    pub(crate) fn of(source: &str) -> Option<Self> {
        let mut file = syn::parse_file(source).ok()?;
        BodyStripper.visit_file_mut(&mut file);
        // The file's own attributes (`#![…]`) come first, as an item of their
        // own that is there even when it holds none, so a first `//!` line
        // changes nothing.
        let attributes: TokenStream = file
            .attrs
            .iter()
            .map(quote::ToTokens::to_token_stream)
            .collect();
        let items = std::iter::once(ItemShape {
            label: "the file's attributes".to_owned(),
            digest: digest(attributes),
        })
        .chain(file.items.iter().map(|item| ItemShape {
            label: label(item),
            digest: digest(item.to_token_stream()),
        }))
        .collect();
        Some(Self { items })
    }

    /// The first item whose shape differs from `before`'s, named as the
    /// report names it: an item added, removed, moved or changed. `None` when
    /// the two shapes are the same.
    pub(crate) fn first_change<'a>(&'a self, before: &'a Self) -> Option<&'a str> {
        let differs = self
            .items
            .iter()
            .zip(&before.items)
            .find(|(after, before)| after != before);
        match differs {
            Some((after, _)) => Some(&after.label),
            None if self.items.len() > before.items.len() => {
                Some(&self.items[before.items.len()].label)
            }
            None if before.items.len() > self.items.len() => {
                Some(&before.items[self.items.len()].label)
            }
            None => None,
        }
    }
}

/// Replaces the block of every function, method and closure whose block is
/// not shape by the parts of it that are.
struct BodyStripper;

impl VisitMut for BodyStripper {
    fn visit_item_fn_mut(&mut self, item: &mut syn::ItemFn) {
        if !keeps_body(&item.sig) {
            keep_shape_of(&mut item.block);
        }
        syn::visit_mut::visit_item_fn_mut(self, item);
    }

    fn visit_impl_item_fn_mut(&mut self, item: &mut syn::ImplItemFn) {
        if !keeps_body(&item.sig) {
            keep_shape_of(&mut item.block);
        }
        syn::visit_mut::visit_impl_item_fn_mut(self, item);
    }

    fn visit_trait_item_fn_mut(&mut self, item: &mut syn::TraitItemFn) {
        if !keeps_body(&item.sig)
            && let Some(block) = &mut item.default
        {
            keep_shape_of(block);
        }
        syn::visit_mut::visit_trait_item_fn_mut(self, item);
    }
}

/// Whether a function's whole body is shape: a `const fn`'s may compute a
/// layout, and an `async fn`'s is its future's.
fn keeps_body(sig: &syn::Signature) -> bool {
    sig.constness.is_some() || sig.asyncness.is_some()
}

/// Keeps of `block` only what is shape, in the order it appears; the
/// visitor then strips the bodies of the items kept.
fn keep_shape_of(block: &mut syn::Block) {
    let mut kept = KeptParts::default();
    kept.visit_block(block);
    block.stmts = kept.stmts;
}

/// The parts of a block that are shape, collected from it.
#[derive(Default)]
struct KeptParts {
    stmts: Vec<syn::Stmt>,
}

impl<'ast> Visit<'ast> for KeptParts {
    fn visit_item(&mut self, item: &'ast syn::Item) {
        self.stmts.push(syn::Stmt::Item(item.clone()));
    }

    fn visit_expr_async(&mut self, expr: &'ast syn::ExprAsync) {
        self.stmts
            .push(syn::Stmt::Expr(syn::Expr::Async(expr.clone()), None));
    }

    fn visit_expr_closure(&mut self, closure: &'ast syn::ExprClosure) {
        if closure.asyncness.is_some() {
            self.stmts
                .push(syn::Stmt::Expr(syn::Expr::Closure(closure.clone()), None));
        } else {
            syn::visit::visit_expr_closure(self, closure);
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if holds_item_keyword(&mac.tokens) {
            self.stmts.push(syn::Stmt::Macro(syn::StmtMacro {
                attrs: Vec::new(),
                mac: mac.clone(),
                semi_token: None,
            }));
        }
    }
}

fn holds_item_keyword(tokens: &TokenStream) -> bool {
    tokens.clone().into_iter().any(|tree| match tree {
        TokenTree::Ident(ident) => ITEM_KEYWORDS.iter().any(|keyword| ident == keyword),
        TokenTree::Group(group) => holds_item_keyword(&group.stream()),
        TokenTree::Punct(_) | TokenTree::Literal(_) => false,
    })
}

/// The digest of `tokens` without their doc attributes, written as
/// proc-macro2 prints them, which holds no span or whitespace of the source.
fn digest(tokens: TokenStream) -> [u8; 32] {
    Sha256::digest(without_docs(tokens).to_string().as_bytes()).into()
}

/// `tokens` with every `#[doc …]` and `#![doc …]` attribute removed, at every
/// depth.
fn without_docs(tokens: TokenStream) -> TokenStream {
    let mut kept = Vec::new();
    let mut trees = tokens.into_iter().peekable();
    while let Some(tree) = trees.next() {
        match tree {
            TokenTree::Punct(pound) if pound.as_char() == '#' => {
                let inner =
                    matches!(trees.peek(), Some(TokenTree::Punct(bang)) if bang.as_char() == '!');
                let mut lookahead = trees.clone();
                if inner {
                    lookahead.next();
                }
                if let Some(TokenTree::Group(group)) = lookahead.next()
                    && group.delimiter() == Delimiter::Bracket
                    && is_doc(&group.stream())
                {
                    trees = lookahead;
                    continue;
                }
                kept.push(TokenTree::Punct(pound));
            }
            TokenTree::Group(group) => {
                let mut stripped =
                    proc_macro2::Group::new(group.delimiter(), without_docs(group.stream()));
                stripped.set_span(group.span());
                kept.push(TokenTree::Group(stripped));
            }
            other => kept.push(other),
        }
    }
    kept.into_iter().collect()
}

/// Whether `attribute`, the tokens inside `#[…]`, is a doc comment's
/// `doc = "…"`. `#[doc(hidden)]` and the like are shape.
fn is_doc(attribute: &TokenStream) -> bool {
    let mut tokens = attribute.clone().into_iter();
    matches!(tokens.next(), Some(TokenTree::Ident(ident)) if ident == "doc")
        && matches!(tokens.next(), Some(TokenTree::Punct(eq)) if eq.as_char() == '=')
}

/// What the report calls `item`.
fn label(item: &syn::Item) -> String {
    let named = |kind: &str, ident: &syn::Ident| format!("{kind} {ident}");
    match item {
        syn::Item::Const(item) => named("const", &item.ident),
        syn::Item::Enum(item) => named("enum", &item.ident),
        syn::Item::ExternCrate(item) => named("extern crate", &item.ident),
        syn::Item::Fn(item) => named("fn", &item.sig.ident),
        syn::Item::ForeignMod(_) => "extern block".to_owned(),
        syn::Item::Impl(item) => {
            let self_ty = item.self_ty.to_token_stream();
            match &item.trait_ {
                Some((path, _)) => format!("impl {} for {self_ty}", path.to_token_stream()),
                None => format!("impl {self_ty}"),
            }
        }
        syn::Item::Macro(item) => format!("{}!", item.mac.path.to_token_stream()),
        syn::Item::Mod(item) => named("mod", &item.ident),
        syn::Item::Static(item) => named("static", &item.ident),
        syn::Item::Struct(item) => named("struct", &item.ident),
        syn::Item::Trait(item) => named("trait", &item.ident),
        syn::Item::TraitAlias(item) => named("trait", &item.ident),
        syn::Item::Type(item) => named("type", &item.ident),
        syn::Item::Union(item) => named("union", &item.ident),
        syn::Item::Use(item) => format!("use {}", item.tree.to_token_stream()),
        _ => "an item".to_owned(),
    }
}
