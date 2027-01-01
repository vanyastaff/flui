//! A catalog and a bound pack, checked and written as tables (ADR-0550 §2,
//! §3, §7), from files already read: the macros read the files, and the
//! tests hand these functions files of their own.

use std::path::PathBuf;

use super::files::{self, LocaleToml};
use super::hash::Fnv;
use super::plural::{self, Category, Rule};
use super::profile::{self, CompiledKey, CompiledMessage, Kind, Select};
use super::syntax;
use super::tables::{self, FORMAT, Tables};

/// The most messages of one catalog.
pub(crate) const MAX_MESSAGES: usize = 4096;

/// A locale file as read.
pub(crate) struct ReadFile {
    pub(crate) path: PathBuf,
    /// The file as its catalog or pack names it: the path written in the
    /// source, then the file's name, so that a refusal reads the same on
    /// every machine.
    pub(crate) shown: String,
    pub(crate) bytes: Vec<u8>,
}

impl ReadFile {
    fn display(&self) -> String {
        self.shown.clone()
    }

    /// The tag its name gives.
    pub(crate) fn tag(&self) -> String {
        self.path
            .file_stem()
            .map_or_else(String::new, |stem| stem.to_string_lossy().into_owned())
    }
}

/// A catalog's messages: each key, in the order of its bytes, with its
/// parameters in declaration order.
pub(crate) struct Shape {
    pub(crate) keys: Vec<String>,
    pub(crate) parameters: Vec<Vec<(String, Kind)>>,
}

/// A pack written for one file.
pub(crate) struct BuiltPack {
    pub(crate) tag: String,
    pub(crate) inherits: Option<String>,
    pub(crate) plural_locale: String,
    pub(crate) pending: usize,
    pub(crate) file_bytes: usize,
    pub(crate) tables: Tables,
}

/// A checked catalog.
pub(crate) struct Catalog {
    pub(crate) shape: Shape,
    /// Every file's pack, by tag.
    pub(crate) packs: Vec<BuiltPack>,
    pub(crate) source: usize,
    pub(crate) hash: u64,
}

fn at_file(file: &ReadFile, tag: &str, reason: impl std::fmt::Display) -> String {
    format!("{}: locale `{tag}`: {reason}", file.display())
}

fn at_message(file: &ReadFile, tag: &str, key: &str, reason: impl std::fmt::Display) -> String {
    format!(
        "{}: locale `{tag}`, message `{key}`: {reason}",
        file.display()
    )
}

fn text_of(file: &ReadFile, tag: &str) -> Result<String, String> {
    String::from_utf8(file.bytes.clone()).map_err(|_| at_file(file, tag, "the file is not UTF-8"))
}

fn compile_message(
    file: &ReadFile,
    tag: &str,
    key: &str,
    text: &str,
) -> Result<CompiledMessage, String> {
    let parsed = syntax::parse(text).map_err(|refusal| at_message(file, tag, key, refusal))?;
    profile::compile(&parsed).map_err(|reason| at_message(file, tag, key, reason))
}

/// The coverage of `message`'s plural and ordinal selectors by `tag`'s row.
fn check_plural(
    file: &ReadFile,
    tag: &str,
    key: &str,
    message: &CompiledMessage,
) -> Result<(), String> {
    let row = plural::row(tag);
    for (position, selector) in message.selectors.iter().enumerate() {
        let rule = match selector.select {
            Select::Plural => Rule::Cardinal,
            Select::Ordinal => Rule::Ordinal,
            Select::Exact => continue,
        };
        let mut categories: Vec<Category> = Vec::new();
        let mut star = false;
        for (keys, _) in &message.variants {
            match keys[position] {
                CompiledKey::Category(category) => categories.push(category),
                CompiledKey::Star => star = true,
                CompiledKey::Exact(_) => {}
            }
        }
        plural::check_coverage(row, rule, &categories, star).map_err(|reason| {
            at_message(
                file,
                tag,
                key,
                format!(
                    "{reason}, by the rules of `{}` (selector `${}`)",
                    plural::plural_locale(tag),
                    selector.argument
                ),
            )
        })?;
    }
    Ok(())
}

/// The parameters of a source message (ADR-0550 §2): its `.input`
/// declarations in order where it has two or more arguments, else its one.
fn parameters(
    file: &ReadFile,
    tag: &str,
    key: &str,
    message: &CompiledMessage,
) -> Result<Vec<(String, Kind)>, String> {
    let kind_of = |name: &str| {
        message
            .arguments
            .iter()
            .find(|(argument, _)| argument == name)
            .and_then(|(_, kind)| *kind)
            .unwrap_or(Kind::String)
    };
    if message.arguments.len() < 2 {
        return Ok(message
            .arguments
            .iter()
            .map(|(name, _)| (name.clone(), kind_of(name)))
            .collect());
    }
    if let Some((undeclared, _)) = message
        .arguments
        .iter()
        .find(|(name, _)| !message.inputs.contains(name))
    {
        return Err(at_message(
            file,
            tag,
            key,
            format!(
                "`${undeclared}` is not declared with `.input`: a source message of {} variables declares each, and the declarations' order is its accessor's parameters",
                message.arguments.len()
            ),
        ));
    }
    Ok(message
        .inputs
        .iter()
        .map(|name| (name.clone(), kind_of(name)))
        .collect())
}

/// What a translation's message reads, against the source's parameters.
fn check_arguments(
    file: &ReadFile,
    tag: &str,
    key: &str,
    message: &CompiledMessage,
    parameters: &[(String, Kind)],
) -> Result<(), String> {
    for (name, kind) in &message.arguments {
        let Some((_, declared)) = parameters.iter().find(|(parameter, _)| parameter == name) else {
            return Err(at_message(
                file,
                tag,
                key,
                format!("`${name}` is no variable the source message declares"),
            ));
        };
        if let Some(kind) = kind
            && kind != declared
        {
            return Err(at_message(
                file,
                tag,
                key,
                format!(
                    "`${name}` is annotated as {} where the source message declares {}",
                    kind.named(),
                    declared.named()
                ),
            ));
        }
    }
    Ok(())
}

fn check_key(file: &ReadFile, tag: &str, key: &str) -> Result<(), String> {
    if !profile::is_identifier(key) {
        return Err(at_message(
            file,
            tag,
            key,
            "a key is a name of `[a-z][a-z0-9_]*`, since it becomes an item's name",
        ));
    }
    if profile::is_keyword(key) {
        return Err(at_message(
            file,
            tag,
            key,
            "a key is no Rust keyword, since it becomes an item's name",
        ));
    }
    Ok(())
}

fn tables_bounded(name: &str, tag: &str, tables: &Tables) -> Result<(), String> {
    if tables.text.len() > tables::MAX_TEXT {
        return Err(format!(
            "the catalog `{name}`: the pack `{tag}` holds {} bytes of text, and the bound is {} (1 MiB)",
            tables.text.len(),
            tables::MAX_TEXT
        ));
    }
    if tables.program.len() > tables::MAX_PROGRAM {
        return Err(format!(
            "the catalog `{name}`: the pack `{tag}` holds {} program words, and the bound is {}",
            tables.program.len(),
            tables::MAX_PROGRAM
        ));
    }
    Ok(())
}

/// Check a catalog's files, the source's among them, and write their packs.
pub(crate) fn catalog(name: &str, read: &[ReadFile], source: &str) -> Result<Catalog, String> {
    let source_at = read
        .iter()
        .position(|file| file.tag() == source)
        .ok_or_else(|| {
            format!("the catalog `{name}` has no file `{source}.toml` of its source locale")
        })?;
    let mut parsed: Vec<(String, LocaleToml)> = Vec::new();
    for file in read {
        let tag = file.tag();
        files::check_tag(&tag).map_err(|reason| at_file(file, &tag, reason))?;
        let toml = files::parse_toml(&text_of(file, &tag)?)
            .map_err(|reason| at_file(file, &tag, reason))?;
        parsed.push((tag, toml));
    }

    // The source: what every other file is checked against.
    let source_file = &read[source_at];
    let (_, source_toml) = &parsed[source_at];
    if source_toml.inherits.is_some() {
        return Err(at_file(
            source_file,
            source,
            "the source file inherits from nothing: it is what every other file falls back to",
        ));
    }
    if !source_toml.pending.is_empty() {
        return Err(at_file(
            source_file,
            source,
            "the source file lists nothing under `pending`: it is what a pending message is read from",
        ));
    }
    let mut source_messages: Vec<&(String, String)> = source_toml.messages.iter().collect();
    source_messages.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
    if source_messages.len() > MAX_MESSAGES {
        return Err(format!(
            "the catalog `{name}` has {} messages, and the bound is {MAX_MESSAGES}",
            source_messages.len()
        ));
    }
    let mut shape = Shape {
        keys: Vec::new(),
        parameters: Vec::new(),
    };
    let mut compiled_source = Vec::new();
    for (key, text) in &source_messages {
        check_key(source_file, source, key)?;
        let message = compile_message(source_file, source, key, text)?;
        check_plural(source_file, source, key, &message)?;
        shape
            .parameters
            .push(parameters(source_file, source, key, &message)?);
        shape.keys.push(key.clone());
        compiled_source.push(message);
    }

    let index_of = |tag: &str| parsed.iter().position(|(other, _)| other == tag);
    let mut packs = Vec::new();
    for (at, file) in read.iter().enumerate() {
        let (tag, toml) = &parsed[at];
        let mut tables = Tables::default();
        if at == source_at {
            for message in &compiled_source {
                let index = tables.entries.len();
                tables.message(message, &shape.parameters[index]);
            }
        } else {
            // The files this one inherits from, nearest first.
            let mut ancestors: Vec<usize> = Vec::new();
            let mut next = toml.inherits.clone();
            while let Some(parent) = next.take() {
                let Some(parent_at) = index_of(&parent) else {
                    return Err(at_file(
                        file,
                        tag,
                        format!("`inherits = \"{parent}\"` names no file of the catalog"),
                    ));
                };
                if parent_at == at || ancestors.contains(&parent_at) {
                    return Err(at_file(
                        file,
                        tag,
                        format!(
                            "`inherits = \"{parent}\"` leads back to a file that inherits from it"
                        ),
                    ));
                }
                if files::language(&parent) != files::language(tag) {
                    return Err(at_file(
                        file,
                        tag,
                        format!(
                            "`inherits = \"{parent}\"` names a file of another language: a file inherits within its language"
                        ),
                    ));
                }
                if parent_at == source_at {
                    // The source is every file's last place anyway.
                    ancestors.push(parent_at);
                    break;
                }
                ancestors.push(parent_at);
                next.clone_from(&parsed[parent_at].1.inherits);
            }
            let has = |file_at: usize, key: &str| {
                parsed[file_at].1.messages.iter().any(|(own, _)| own == key)
            };
            let lists =
                |file_at: usize, key: &str| parsed[file_at].1.pending.iter().any(|own| own == key);
            for (key, _) in &toml.messages {
                if !shape.keys.contains(key) {
                    return Err(at_message(file, tag, key, "the source has no such message"));
                }
            }
            for key in &toml.pending {
                if !shape.keys.contains(key) {
                    return Err(at_message(
                        file,
                        tag,
                        key,
                        "`pending` names a message the source does not have",
                    ));
                }
                if has(at, key) || ancestors.iter().any(|ancestor| has(*ancestor, key)) {
                    return Err(at_message(
                        file,
                        tag,
                        key,
                        "`pending` names a message this file or one it inherits from translates",
                    ));
                }
            }
            for key in &shape.keys {
                let present = has(at, key)
                    || lists(at, key)
                    || ancestors
                        .iter()
                        .any(|ancestor| has(*ancestor, key) || lists(*ancestor, key));
                if !present {
                    let reason = if toml.inherits.is_none() {
                        "missing: a file without `inherits` stands alone and translates every message of the source, or lists it under `pending`"
                    } else {
                        "missing from this file and the files it inherits from; translate it or list it under `pending`"
                    };
                    return Err(at_message(file, tag, key, reason));
                }
            }
            for (index, key) in shape.keys.iter().enumerate() {
                match toml.messages.iter().find(|(own, _)| own == key) {
                    Some((_, text)) => {
                        let message = compile_message(file, tag, key, text)?;
                        check_arguments(file, tag, key, &message, &shape.parameters[index])?;
                        check_plural(file, tag, key, &message)?;
                        tables.message(&message, &shape.parameters[index]);
                    }
                    None => tables.missing(),
                }
            }
        }
        tables_bounded(name, tag, &tables)?;
        packs.push(BuiltPack {
            tag: tag.clone(),
            inherits: toml.inherits.clone(),
            plural_locale: plural::plural_locale(tag),
            pending: toml.pending.len(),
            file_bytes: file.bytes.len(),
            tables,
        });
    }

    // The content hash: the format, each message's key and parameter kinds,
    // then each file by its tag's bytes.
    let mut hash = Fnv::new();
    hash.write(&FORMAT.to_le_bytes());
    for (key, parameters) in shape.keys.iter().zip(&shape.parameters) {
        hash.write(key.as_bytes());
        hash.write(&[0]);
        for (_, kind) in parameters {
            hash.write(&[kind_byte(*kind)]);
        }
        hash.write(&[0]);
    }
    let mut by_tag: Vec<usize> = (0..read.len()).collect();
    by_tag.sort_by(|left, right| parsed[*left].0.as_bytes().cmp(parsed[*right].0.as_bytes()));
    for at in by_tag {
        write_file(&mut hash, &parsed[at].0, &read[at].bytes);
    }
    let order = {
        let mut order: Vec<usize> = (0..packs.len()).collect();
        order.sort_by(|left, right| {
            packs[*left]
                .tag
                .as_bytes()
                .cmp(packs[*right].tag.as_bytes())
        });
        order
    };
    let source_tag = packs[source_at].tag.clone();
    let mut sorted: Vec<BuiltPack> = Vec::new();
    let mut taken: Vec<Option<BuiltPack>> = packs.into_iter().map(Some).collect();
    for at in order {
        sorted.push(taken[at].take().expect("BUG: each pack is taken once"));
    }
    let source = sorted
        .iter()
        .position(|pack| pack.tag == source_tag)
        .expect("BUG: the source's pack is among the packs");
    Ok(Catalog {
        shape,
        packs: sorted,
        source,
        hash: hash.finish(),
    })
}

fn kind_byte(kind: Kind) -> u8 {
    match kind {
        Kind::Integer => 1,
        Kind::String => 2,
    }
}

fn write_file(hash: &mut Fnv, tag: &str, bytes: &[u8]) {
    hash.write(tag.as_bytes());
    hash.write(&[0]);
    hash.write(&(bytes.len() as u64).to_le_bytes());
    hash.write(bytes);
}

/// Check the file of a `pack!` against the catalog's shape (ADR-0550 §7)
/// and write its pack; with `complete`, every message is in it.
pub(crate) fn bound_pack(
    name: &str,
    shape: &Shape,
    file: &ReadFile,
    tag: &str,
    complete: bool,
) -> Result<(BuiltPack, u64), String> {
    files::check_tag(tag).map_err(|reason| at_file(file, tag, reason))?;
    let toml =
        files::parse_toml(&text_of(file, tag)?).map_err(|reason| at_file(file, tag, reason))?;
    if toml.inherits.is_some() {
        return Err(at_file(
            file,
            tag,
            "the file of a `pack!` has no `inherits`: a bound pack has no parent, and the order goes on past it",
        ));
    }
    if !toml.pending.is_empty() {
        return Err(at_file(
            file,
            tag,
            "the file of a `pack!` has no `pending`: a bound pack may hold any subset of the messages",
        ));
    }
    for (key, _) in &toml.messages {
        if !shape.keys.contains(key) {
            return Err(at_message(
                file,
                tag,
                key,
                format!("the catalog `{name}` has no such message"),
            ));
        }
    }
    let mut tables = Tables::default();
    for (index, key) in shape.keys.iter().enumerate() {
        match toml.messages.iter().find(|(own, _)| own == key) {
            Some((_, text)) => {
                let message = compile_message(file, tag, key, text)?;
                check_arguments(file, tag, key, &message, &shape.parameters[index])?;
                check_plural(file, tag, key, &message)?;
                tables.message(&message, &shape.parameters[index]);
            }
            None if complete => {
                return Err(at_message(
                    file,
                    tag,
                    key,
                    "missing: `pack!(…, complete)` holds every message of its catalog",
                ));
            }
            None => tables.missing(),
        }
    }
    tables_bounded(name, tag, &tables)?;
    let mut hash = Fnv::new();
    hash.write(&FORMAT.to_le_bytes());
    write_file(&mut hash, tag, &file.bytes);
    Ok((
        BuiltPack {
            tag: tag.to_owned(),
            inherits: None,
            plural_locale: plural::plural_locale(tag),
            pending: 0,
            file_bytes: file.bytes.len(),
            tables,
        },
        hash.finish(),
    ))
}
