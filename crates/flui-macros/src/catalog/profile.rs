//! The profile of ADR-0550 §1 over a parsed message: what a message may say,
//! and the message as the walk reads it.
//!
//! Two functions, `:string` with no option and `:integer` with `select` and
//! `useGrouping`; a selector is an `:integer`; the operand of `:integer` is an
//! argument, directly or through a `.local`; a variable's name is
//! `[a-z][a-z0-9_]*` and no Rust keyword; a key is a category name or an
//! integer. Everything else is refused by what it is.

use super::plural::Category;
use super::syntax::{Body, Declaration, Expression, Key, Message, Operand, Part, Pattern};

/// The most selectors of one `.match`.
pub(crate) const MAX_SELECTORS: usize = 4;
/// The most variants of one `.match`.
pub(crate) const MAX_VARIANTS: usize = 64;
/// The most arguments of one message.
pub(crate) const MAX_ARGUMENTS: usize = 8;

/// What an argument is given as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Integer,
    String,
}

impl Kind {
    /// The kind with its article, for an error.
    pub(crate) fn named(self) -> &'static str {
        match self {
            Self::Integer => "an integer",
            Self::String => "a string",
        }
    }

    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Integer => "integer",
            Self::String => "string",
        }
    }
}

/// `useGrouping` of `:integer`: the four strategies of `icu_decimal`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Grouping {
    Auto = 0,
    Always = 1,
    Never = 2,
    Min2 = 3,
}

/// `select` of `:integer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Select {
    Plural = 0,
    Ordinal = 1,
    Exact = 2,
}

/// An integer key: its sign and magnitude, as `Integer` holds an argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Exact {
    pub(crate) negative: bool,
    pub(crate) magnitude: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompiledKey {
    Star,
    Category(Category),
    Exact(Exact),
}

/// One piece of a pattern as the walk writes it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Piece {
    Text(String),
    String(String),
    Integer(String, Grouping),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Selector {
    pub(crate) argument: String,
    pub(crate) select: Select,
}

/// A message in the profile.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CompiledMessage {
    /// The arguments in the order the `.input` declarations give them.
    pub(crate) inputs: Vec<String>,
    /// Every argument the message reads or declares, in the order it is
    /// first met, with the kind an annotation gives it (`None`: none does).
    pub(crate) arguments: Vec<(String, Option<Kind>)>,
    pub(crate) selectors: Vec<Selector>,
    /// The variants in the order written; one with no keys where the
    /// message has no `.match`.
    pub(crate) variants: Vec<(Vec<CompiledKey>, Vec<Piece>)>,
}

impl CompiledMessage {
    /// Whether the message is one text with nothing to select or fill.
    pub(crate) fn text(&self) -> Option<String> {
        if !self.selectors.is_empty() {
            return None;
        }
        let mut text = String::new();
        for piece in &self.variants.first()?.1 {
            match piece {
                Piece::Text(part) => text.push_str(part),
                _ => return None,
            }
        }
        Some(text)
    }
}

/// What a variable stands for.
#[derive(Clone, Debug)]
enum Value {
    /// An argument, with the options of `:integer` where an annotation gave
    /// them, or as a string where `:string` did.
    Argument {
        name: String,
        integer: Option<(Select, Grouping)>,
        string: bool,
    },
    /// A literal.
    Literal(String),
}

/// Compile `message` within the profile, or the construct that leaves it.
pub(crate) fn compile(message: &Message) -> Result<CompiledMessage, String> {
    let mut compiler = Compiler::default();
    for declaration in &message.declarations {
        match declaration {
            Declaration::Input(expression) => {
                let Some(Operand::Variable(name)) = &expression.operand else {
                    unreachable!("the parser builds `.input` from a variable alone");
                };
                check_name(name)?;
                compiler.inputs.push(name.clone());
                let value = compiler.expression(expression, false)?;
                compiler.locals.push((name.clone(), value));
            }
            Declaration::Local { name, expression } => {
                check_name(name)?;
                let value = compiler.expression(expression, true)?;
                compiler.locals.push((name.clone(), value));
            }
        }
    }
    let mut selectors = Vec::new();
    let variants = match &message.body {
        Body::Pattern(pattern) => vec![(Vec::new(), compiler.pattern(pattern)?)],
        Body::Matcher(matcher) => {
            if matcher.selectors.len() > MAX_SELECTORS {
                return Err(format!(
                    "a `.match` has {} selectors, and the bound is {MAX_SELECTORS}",
                    matcher.selectors.len()
                ));
            }
            if matcher.variants.len() > MAX_VARIANTS {
                return Err(format!(
                    "a `.match` has {} variants, and the bound is {MAX_VARIANTS}",
                    matcher.variants.len()
                ));
            }
            for name in &matcher.selectors {
                match compiler.resolve(name) {
                    Value::Argument {
                        name,
                        integer: Some((select, _)),
                        ..
                    } => selectors.push(Selector {
                        argument: name,
                        select,
                    }),
                    _ => {
                        return Err(format!(
                            "the selector `${name}` is not an `:integer`: a `.match` over a string is outside the profile"
                        ));
                    }
                }
            }
            let mut variants = Vec::new();
            for variant in &matcher.variants {
                let mut keys = Vec::new();
                for (key, selector) in variant.keys.iter().zip(&selectors) {
                    keys.push(compile_key(key, selector)?);
                }
                variants.push((keys, compiler.pattern(&variant.pattern)?));
            }
            variants
        }
    };
    if compiler.arguments.len() > MAX_ARGUMENTS {
        return Err(format!(
            "the message has {} arguments, and the bound is {MAX_ARGUMENTS}",
            compiler.arguments.len()
        ));
    }
    Ok(CompiledMessage {
        inputs: compiler.inputs,
        arguments: compiler.arguments,
        selectors,
        variants,
    })
}

#[derive(Default)]
struct Compiler {
    inputs: Vec<String>,
    /// Declared variables, the last declaration of a name winning.
    locals: Vec<(String, Value)>,
    arguments: Vec<(String, Option<Kind>)>,
}

impl Compiler {
    fn resolve(&mut self, name: &str) -> Value {
        if let Some((_, value)) = self.locals.iter().rev().find(|(bound, _)| bound == name) {
            return value.clone();
        }
        self.argument(name, None);
        Value::Argument {
            name: name.to_owned(),
            integer: None,
            string: false,
        }
    }

    /// Note that `name` is an argument, of `kind` where an annotation says.
    fn argument(&mut self, name: &str, kind: Option<Kind>) {
        match self.arguments.iter_mut().find(|(known, _)| known == name) {
            Some((_, known)) => {
                if known.is_none() {
                    *known = kind;
                }
            }
            None => self.arguments.push((name.to_owned(), kind)),
        }
    }

    fn annotate(&mut self, name: &str, kind: Kind) -> Result<(), String> {
        if let Some((_, Some(known))) = self.arguments.iter().find(|(known, _)| known == name)
            && *known != kind
        {
            return Err(format!(
                "`${name}` is annotated as {} and as {}",
                known.named(),
                kind.named()
            ));
        }
        self.argument(name, Some(kind));
        Ok(())
    }

    /// The value of an expression; `local` where a `.local` binds it.
    fn expression(&mut self, expression: &Expression, local: bool) -> Result<Value, String> {
        let operand = match &expression.operand {
            Some(Operand::Variable(name)) => {
                check_name(name)?;
                Some(self.resolve(name))
            }
            Some(Operand::Literal(literal)) => Some(Value::Literal(literal.clone())),
            None => None,
        };
        let Some(function) = &expression.function else {
            return operand.ok_or_else(|| "an expression with no operand".to_owned());
        };
        for (option, _) in &function.options {
            if option.starts_with("u:") {
                return Err(format!(
                    "the option `{option}` of the `u:` namespace is outside the profile"
                ));
            }
        }
        match function.name.as_str() {
            "string" => {
                if let Some((option, _)) = function.options.first() {
                    return Err(format!(
                        "the option `{option}` of `:string` is outside the profile: it takes none"
                    ));
                }
                match operand {
                    Some(Value::Argument { name, .. }) => {
                        self.annotate(&name, Kind::String)?;
                        Ok(Value::Argument {
                            name,
                            integer: None,
                            string: true,
                        })
                    }
                    Some(literal @ Value::Literal(_)) => Ok(literal),
                    None => Err("`:string` without an operand is outside the profile".to_owned()),
                }
            }
            "integer" => {
                let mut select = Select::Plural;
                let mut grouping = Grouping::Auto;
                for (option, value) in &function.options {
                    let Operand::Literal(value) = value else {
                        return Err(format!(
                            "the option `{option}` of `:integer` takes a literal: a variable as its value is outside the profile"
                        ));
                    };
                    match option.as_str() {
                        "select" => {
                            select = match value.as_str() {
                                "plural" => Select::Plural,
                                "ordinal" => Select::Ordinal,
                                "exact" => Select::Exact,
                                other => {
                                    return Err(format!(
                                        "`select={other}` of `:integer` is outside the profile (plural, ordinal, exact)"
                                    ));
                                }
                            };
                        }
                        "useGrouping" => {
                            grouping = match value.as_str() {
                                "auto" => Grouping::Auto,
                                "always" => Grouping::Always,
                                "never" => Grouping::Never,
                                "min2" => Grouping::Min2,
                                other => {
                                    return Err(format!(
                                        "`useGrouping={other}` of `:integer` is outside the profile (auto, always, never, min2)"
                                    ));
                                }
                            };
                        }
                        other => {
                            return Err(format!(
                                "the option `{other}` of `:integer` is outside the profile (select, useGrouping)"
                            ));
                        }
                    }
                }
                match operand {
                    Some(Value::Argument { name, string, .. }) => {
                        if string {
                            return Err(format!(
                                "`${name}` is annotated as a string and as an integer"
                            ));
                        }
                        self.annotate(&name, Kind::Integer)?;
                        Ok(Value::Argument {
                            name,
                            integer: Some((select, grouping)),
                            string: false,
                        })
                    }
                    Some(Value::Literal(literal)) => Err(format!(
                        "`:integer` of the literal `{literal}`{}: the operand of `:integer` is an argument",
                        if local { " in a `.local`" } else { "" }
                    )),
                    None => Err("`:integer` without an operand is outside the profile".to_owned()),
                }
            }
            other => Err(format!(
                "the function `:{other}` is outside the profile (`:string`, `:integer`)"
            )),
        }
    }

    fn pattern(&mut self, pattern: &Pattern) -> Result<Vec<Piece>, String> {
        let mut pieces: Vec<Piece> = Vec::new();
        let push_text = |pieces: &mut Vec<Piece>, text: &str| {
            if let Some(Piece::Text(last)) = pieces.last_mut() {
                last.push_str(text);
            } else if !text.is_empty() {
                pieces.push(Piece::Text(text.to_owned()));
            }
        };
        for part in &pattern.parts {
            match part {
                Part::Text(text) => push_text(&mut pieces, text),
                Part::Markup(name) => {
                    return Err(format!("the markup `{name}` is outside the profile"));
                }
                Part::Expression(expression) => match self.expression(expression, false)? {
                    Value::Literal(literal) => push_text(&mut pieces, &literal),
                    Value::Argument {
                        name,
                        integer: Some((_, grouping)),
                        ..
                    } => pieces.push(Piece::Integer(name, grouping)),
                    // `:string`, or bare: a bare argument is written by its
                    // kind, which the source message decides.
                    Value::Argument { name, .. } => pieces.push(Piece::String(name)),
                },
            }
        }
        Ok(pieces)
    }
}

/// A variable's name: `[a-z][a-z0-9_]*` and no Rust keyword.
fn check_name(name: &str) -> Result<(), String> {
    if !is_identifier(name) {
        return Err(format!(
            "the variable `${name}` is not a name of `[a-z][a-z0-9_]*`"
        ));
    }
    if is_keyword(name) {
        return Err(format!(
            "the variable `${name}` is a Rust keyword, and a variable becomes a parameter"
        ));
    }
    Ok(())
}

/// `[a-z][a-z0-9_]*`.
pub(crate) fn is_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// A keyword of any edition, strict or reserved.
pub(crate) fn is_keyword(name: &str) -> bool {
    matches!(
        name,
        "as" | "break"
            | "const"
            | "continue"
            | "crate"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
            | "async"
            | "await"
            | "dyn"
            | "abstract"
            | "become"
            | "box"
            | "do"
            | "final"
            | "macro"
            | "override"
            | "priv"
            | "typeof"
            | "unsized"
            | "virtual"
            | "yield"
            | "try"
            | "gen"
    )
}

fn compile_key(key: &Key, selector: &Selector) -> Result<CompiledKey, String> {
    let Key::Literal(literal) = key else {
        return Ok(CompiledKey::Star);
    };
    if let Some(exact) = parse_integer(literal) {
        return Ok(CompiledKey::Exact(exact));
    }
    match Category::from_name(literal) {
        Some(category) if selector.select != Select::Exact => Ok(CompiledKey::Category(category)),
        Some(_) => Err(format!(
            "the key `{literal}` is a category, and `${}` selects with `select=exact`, which has integer keys and `*` alone",
            selector.argument
        )),
        None => Err(format!(
            "the key `{literal}` is neither a plural category nor an integer"
        )),
    }
}

/// An integer key: `-?[0-9]+` whose magnitude is a `u64`.
fn parse_integer(literal: &str) -> Option<Exact> {
    let (negative, digits) = match literal.strip_prefix('-') {
        Some(digits) => (true, digits),
        None => (false, literal),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let magnitude = digits.parse().ok()?;
    Some(Exact {
        negative: negative && magnitude != 0,
        magnitude,
    })
}
