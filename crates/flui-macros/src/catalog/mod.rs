//! `catalog!`, `pack!` and the callback `pack_tables` (ADR-0550 §1 to §4,
//! §7): MessageFormat 2 sources in TOML files, checked at compile time and
//! written as typed tables `flui-widgets` reads.

mod build;
mod files;
mod hash;
pub(crate) mod plural;
mod profile;
mod syntax;
mod tables;

#[cfg(test)]
mod bounds;
#[cfg(test)]
mod conformance;
#[cfg(test)]
mod directory;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

use proc_macro2::{Span, TokenStream};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::{Attribute, Ident, LitStr, Path, Token, Visibility};

use crate::runtime_path::Runtime;
use build::{BuiltPack, ReadFile, Shape};
use hash::Fnv;
use profile::Kind;
use tables::FORMAT;

/// `catalog!($(#[attr])* $vis Name, "directory", source = "en" $(, languages = "en,de")?)`.
pub(crate) struct CatalogInput {
    attributes: Vec<Attribute>,
    visibility: Visibility,
    name: Ident,
    directory: LitStr,
    source: LitStr,
    languages: Option<LitStr>,
}

impl Parse for CatalogInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let attributes = input.call(Attribute::parse_outer)?;
        let visibility = input.parse()?;
        let name: Ident = input.parse()?;
        input.parse::<Token![,]>()?;
        let directory = input.parse()?;
        let mut source = None;
        let mut languages = None;
        while input.parse::<Option<Token![,]>>()?.is_some() {
            if input.is_empty() {
                break;
            }
            let key: Ident = input.parse()?;
            input.parse::<Token![=]>()?;
            let value: LitStr = input.parse()?;
            match key.to_string().as_str() {
                "source" if source.is_none() => source = Some(value),
                "languages" if languages.is_none() => languages = Some(value),
                _ => {
                    return Err(syn::Error::new(
                        key.span(),
                        "`catalog!` takes `source = \"…\"` and, for a test's fixture, `languages = \"…\"`, each once",
                    ));
                }
            }
        }
        let source = source.ok_or_else(|| {
            syn::Error::new(
                name.span(),
                "`catalog!` names its source locale: `source = \"en\"`",
            )
        })?;
        Ok(Self {
            attributes,
            visibility,
            name,
            directory,
            source,
            languages,
        })
    }
}

/// The file a span lies in, where the compiler gives one.
fn file_of(span: Span) -> Option<PathBuf> {
    span.unwrap().local_file()
}

/// Read every `*.toml` of `directory`.
fn read_directory(directory: &std::path::Path, written: &str) -> Result<Vec<ReadFile>, String> {
    let mut read = Vec::new();
    for path in files::locale_files(directory)? {
        let bytes = std::fs::read(&path)
            .map_err(|error| format!("the file `{}`: {error}", path.display()))?;
        let name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let shown = format!("{}/{name}", written.trim_end_matches('/'));
        read.push(ReadFile { path, shown, bytes });
    }
    Ok(read)
}

/// `include_bytes!` of each file read, so that an edit rebuilds the crate.
fn includes(paths: impl Iterator<Item = PathBuf>) -> TokenStream {
    let paths = paths.map(|path| path.display().to_string());
    quote! { #( const _: &[u8] = ::core::include_bytes!(#paths); )* }
}

fn kind_tokens(rt: &Path, kind: Kind) -> TokenStream {
    match kind {
        Kind::Integer => quote! { #rt::__catalog::ArgKind::Integer },
        Kind::String => quote! { #rt::__catalog::ArgKind::String },
    }
}

fn shape_tokens(rt: &Path, shape: &Shape) -> TokenStream {
    let messages = shape.parameters.iter().map(|parameters| {
        let kinds = parameters.iter().map(|(_, kind)| kind_tokens(rt, *kind));
        quote! { &[#(#kinds),*] }
    });
    quote! { &[#(#messages),*] }
}

fn tables_tokens(rt: &Path, pack: &BuiltPack, shape: &TokenStream) -> TokenStream {
    let tag = &pack.tag;
    let plural_locale = &pack.plural_locale;
    let inherits = if let Some(parent) = &pack.inherits {
        quote! { ::core::option::Option::Some(#parent) }
    } else {
        quote! { ::core::option::Option::None }
    };
    let text = &pack.tables.text;
    let entries = pack.tables.entries.iter().map(|entry| {
        let (head, tail) = entry.words();
        quote! { #rt::__catalog::Entry { head: #head, tail: #tail } }
    });
    let program = &pack.tables.program;
    let pending = u32::try_from(pack.pending).unwrap_or(u32::MAX);
    let file_bytes = pack.file_bytes;
    quote! {
        #rt::__catalog::PackTables {
            format: #FORMAT,
            tag: #tag,
            inherits: #inherits,
            plural_locale: #plural_locale,
            text: #text,
            entries: &[#(#entries),*],
            program: &[#(#program),*],
            pending: #pending,
            file_bytes: #file_bytes,
        }
        .checked(#shape)
    }
}

/// The name of the exported macro: unique in the crate, since a
/// `#[macro_export]` macro lives at the crate's root (ADR-0550 §7).
fn root_name(name: &Ident) -> Ident {
    let span = name.span().unwrap();
    let mut hash = Fnv::new();
    hash.write(
        format!(
            "{}:{}:{}",
            span.file(),
            span.start().line(),
            span.start().column()
        )
        .as_bytes(),
    );
    format_ident!("__flui_catalog_{}_{:08x}", name, hash.finish() as u32)
}

pub(crate) fn catalog(input: CatalogInput) -> syn::Result<TokenStream> {
    let CatalogInput {
        attributes,
        visibility,
        name,
        directory,
        source,
        languages,
    } = input;
    let rt = Runtime::Widgets.resolve(directory.span())?;
    let refuse = |span: Span, message: String| syn::Error::new(span, message);
    let path = files::beside(file_of(directory.span()), &directory.value())
        .map_err(|message| refuse(directory.span(), message))?;
    let read = read_directory(&path, &directory.value())
        .map_err(|message| refuse(directory.span(), message))?;
    let catalog = build::catalog(&name.to_string(), &read, &source.value())
        .map_err(|message| refuse(directory.span(), message))?;
    let includes = includes(read.iter().map(|file| file.path.clone()));

    let shape = shape_tokens(&rt, &catalog.shape);
    let pack_names: Vec<Ident> = (0..catalog.packs.len())
        .map(|at| format_ident!("PACK_{}", at))
        .collect();
    let packs = catalog.packs.iter().zip(&pack_names).map(|(pack, ident)| {
        let tables = tables_tokens(&rt, pack, &quote! { SHAPE });
        quote! { const #ident: #rt::__catalog::PackTables = #tables; }
    });
    let count = catalog.packs.len();
    let locales = catalog.packs.iter().map(|pack| {
        let tag = &pack.tag;
        let pending = pack.pending;
        quote! { #rt::__catalog::LocaleDef { tag: #tag, pending: #pending } }
    });
    let source_tag = &catalog.packs[catalog.source].tag;
    let list = if let Some(languages) = &languages {
        quote! { ::core::option::Option::Some(#languages) }
    } else {
        quote! { ::core::option_env!("FLUI_APP_LANGUAGES") }
    };
    let name_text = name.to_string();
    let hash = catalog.hash;

    let accessors = catalog
        .shape
        .keys
        .iter()
        .zip(&catalog.shape.parameters)
        .enumerate()
        .map(|(index, (key, parameters))| {
            let index = u32::try_from(index).expect("BUG: 4 096 messages at most");
            if parameters.is_empty() {
                let constant = format_ident!("{}", key.to_uppercase());
                let doc = format!("The message `{key}`.");
                return quote! {
                    #[doc = #doc]
                    pub const #constant: #rt::__catalog::Message =
                        #rt::__catalog::Message::__new(&DEF, #index, ());
                };
            }
            let function = format_ident!("{}", key);
            let borrows = parameters.iter().any(|(_, kind)| *kind == Kind::String);
            let lifetime = borrows.then(|| quote! { <'a> });
            let arguments = parameters.iter().map(|(parameter, kind)| {
                let parameter = format_ident!("{}", parameter);
                match kind {
                    Kind::Integer => quote! { #parameter: impl ::core::convert::Into<#rt::__catalog::Integer> },
                    Kind::String => quote! { #parameter: &'a str },
                }
            });
            let types = parameters.iter().map(|(_, kind)| match kind {
                Kind::Integer => quote! { #rt::__catalog::Integer },
                Kind::String => quote! { &'a str },
            });
            let values = parameters.iter().map(|(parameter, kind)| {
                let parameter = format_ident!("{}", parameter);
                match kind {
                    Kind::Integer => quote! { ::core::convert::Into::<#rt::__catalog::Integer>::into(#parameter) },
                    Kind::String => quote! { #parameter },
                }
            });
            let names: Vec<&str> = parameters.iter().map(|(parameter, _)| parameter.as_str()).collect();
            let doc = format!("The message `{key}`, of `{}`.", names.join("`, `"));
            quote! {
                #[doc = #doc]
                #[must_use]
                pub fn #function #lifetime (#(#arguments),*) -> #rt::__catalog::Message<(#(#types,)*)> {
                    #rt::__catalog::Message::__new(&DEF, #index, (#(#values,)*))
                }
            }
        });

    let exported = root_name(&name);
    // Only a `pub` catalog is named from another crate, so only its shape is exported: a
    // `#[macro_export]` macro inside a body is refused, and one of a private catalog would put a
    // public macro at the crate's root (ADR-0550 §7). The others stay a local macro beside the
    // type, which the `use` below names in the same places.
    let export = matches!(visibility, Visibility::Public(_)).then(|| quote! { #[macro_export] });
    let shape_items = catalog
        .shape
        .keys
        .iter()
        .zip(&catalog.shape.parameters)
        .map(|(key, parameters)| {
            let key = format_ident!("{}", key);
            let parameters = parameters.iter().map(|(parameter, kind)| {
                let parameter = format_ident!("{}", parameter);
                let kind = format_ident!("{}", kind.word());
                quote! { #parameter: #kind }
            });
            quote! { #key(#(#parameters),*) }
        });

    Ok(quote! {
        #(#attributes)*
        #[non_exhaustive]
        #visibility enum #name {}

        #[doc(hidden)]
        #export
        macro_rules! #exported {
            (:: $($callback:ident)::+ ; $($pack:tt)*) => {
                :: $($callback)::+ ! { [ #(#shape_items),* ]; $($pack)* }
            };
        }
        #[doc(hidden)]
        #[allow(unused_imports)]
        #visibility use #exported as #name;

        const _: () = {
            #includes
            const SHAPE: &[&[#rt::__catalog::ArgKind]] = #shape;
            #(#packs)*
            const ALL: [&#rt::__catalog::PackTables; #count] = [#(&#pack_names),*];
            static LINKED: [&#rt::__catalog::PackTables;
                #rt::__catalog::linked_len(&ALL, #source_tag, #list)] =
                #rt::__catalog::linked(&ALL, #source_tag, #list);
            static LOCALES: [#rt::__catalog::LocaleDef; #count] = [#(#locales),*];
            static DEF: #rt::__catalog::CatalogDef = #rt::__catalog::CatalogDef::__new(
                #name_text,
                #source_tag,
                ::core::any::TypeId::of::<#name>(),
                #hash,
                SHAPE,
                &LOCALES,
                &LINKED,
            );
            impl #rt::__catalog::Catalog for #name {
                const DEF: &'static #rt::__catalog::CatalogDef = &DEF;
            }
            impl #name {
                #(#accessors)*
            }
        };
    })
}

/// `pack!(path, "tag", "file" $(, complete)?)`.
pub(crate) struct PackInput {
    catalog: Path,
    tag: LitStr,
    file: LitStr,
    complete: bool,
}

impl Parse for PackInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let catalog = input.parse()?;
        input.parse::<Token![,]>()?;
        let tag = input.parse()?;
        input.parse::<Token![,]>()?;
        let file = input.parse()?;
        let mut complete = false;
        if input.parse::<Option<Token![,]>>()?.is_some() && !input.is_empty() {
            let word: Ident = input.parse()?;
            if word != "complete" {
                return Err(syn::Error::new(
                    word.span(),
                    "`pack!` takes `complete` after its file, or nothing",
                ));
            }
            complete = true;
            input.parse::<Option<Token![,]>>()?;
        }
        Ok(Self {
            catalog,
            tag,
            file,
            complete,
        })
    }
}

/// `pack!` hands its arguments to the macro its catalog exports, naming the
/// callback where the invoking crate finds `flui-widgets`.
pub(crate) fn pack(input: PackInput) -> syn::Result<TokenStream> {
    let rt = Runtime::Widgets.resolve(input.tag.span())?;
    let callback = rt.segments.iter().map(|segment| &segment.ident);
    let PackInput {
        catalog,
        tag,
        file,
        complete,
    } = input;
    let complete = complete.then(|| quote! { , complete });
    Ok(quote! {
        #catalog! { :: #(#callback)::* :: __pack_tables; #catalog, #tag, #file #complete }
    })
}

/// The callback's input: the shape the catalog's macro passes, then the
/// arguments of `pack!`.
pub(crate) struct PackTablesInput {
    shape: Vec<(Ident, Vec<(Ident, Ident)>)>,
    pack: PackInput,
}

impl Parse for PackTablesInput {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let content;
        syn::bracketed!(content in input);
        let mut shape = Vec::new();
        while !content.is_empty() {
            let key: Ident = content.parse()?;
            let parameters_content;
            syn::parenthesized!(parameters_content in content);
            let mut parameters = Vec::new();
            while !parameters_content.is_empty() {
                let parameter: Ident = parameters_content.parse()?;
                parameters_content.parse::<Token![:]>()?;
                let kind: Ident = parameters_content.parse()?;
                parameters.push((parameter, kind));
                if parameters_content.parse::<Option<Token![,]>>()?.is_none() {
                    break;
                }
            }
            shape.push((key, parameters));
            if content.parse::<Option<Token![,]>>()?.is_none() {
                break;
            }
        }
        input.parse::<Token![;]>()?;
        let pack = input.parse()?;
        Ok(Self { shape, pack })
    }
}

pub(crate) fn pack_tables(input: PackTablesInput) -> syn::Result<TokenStream> {
    let PackTablesInput { shape, pack } = input;
    let rt = Runtime::Widgets.resolve(pack.file.span())?;
    let mut keys = Vec::new();
    let mut parameters = Vec::new();
    for (key, list) in &shape {
        keys.push(key.to_string());
        let mut entry = Vec::new();
        for (parameter, kind) in list {
            let kind = match kind.to_string().as_str() {
                "integer" => Kind::Integer,
                "string" => Kind::String,
                _ => {
                    return Err(syn::Error::new(
                        kind.span(),
                        "BUG: a catalog's macro passes `integer` or `string`",
                    ));
                }
            };
            entry.push((parameter.to_string(), kind));
        }
        parameters.push(entry);
    }
    let shape = Shape { keys, parameters };
    let refuse = |message: String| syn::Error::new(pack.file.span(), message);
    let path = files::beside(file_of(pack.file.span()), &pack.file.value()).map_err(refuse)?;
    let bytes = std::fs::read(&path)
        .map_err(|error| refuse(format!("the file `{}`: {error}", path.display())))?;
    let file = ReadFile {
        path,
        shown: pack.file.value(),
        bytes,
    };
    let catalog_name = pack
        .catalog
        .segments
        .last()
        .map_or_else(String::new, |segment| segment.ident.to_string());
    let (built, hash) = build::bound_pack(
        &catalog_name,
        &shape,
        &file,
        &pack.tag.value(),
        pack.complete,
    )
    .map_err(refuse)?;
    let includes = includes(std::iter::once(file.path));
    let shape_tokens = shape_tokens(&rt, &shape);
    let tables = tables_tokens(&rt, &built, &quote! { SHAPE });
    let catalog = &pack.catalog;
    Ok(quote! {
        {
            #includes
            const SHAPE: &[&[#rt::__catalog::ArgKind]] = #shape_tokens;
            const TABLES: #rt::__catalog::PackTables = #tables;
            #rt::__catalog::Pack::<#catalog>::__new(&TABLES, #hash)
        }
    })
}
