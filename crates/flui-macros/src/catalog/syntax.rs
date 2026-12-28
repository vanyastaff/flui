//! The MessageFormat 2 syntax and data model (LDML 48.2, `spec/message.abnf`
//! and `spec/errors.md`): a message's source to its tree, and the data model
//! errors that tree can hold. The profile of ADR-0550 §1 is checked over the
//! tree afterwards, in `profile`, so a message outside it is refused by what
//! it is and a malformed one as a syntax error.
//!
//! Names and keys are not normalized: the profile admits ASCII names and keys
//! alone, on which the specification's comparison "as if normalized" is one
//! of bytes.

use std::fmt;

/// A parsed message.
#[derive(Debug, PartialEq)]
pub(crate) struct Message {
    pub(crate) declarations: Vec<Declaration>,
    pub(crate) body: Body,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Body {
    Pattern(Pattern),
    Matcher(Matcher),
}

#[derive(Debug, PartialEq)]
pub(crate) enum Declaration {
    Input(Expression),
    Local {
        name: String,
        expression: Expression,
    },
}

#[derive(Debug, PartialEq)]
pub(crate) struct Matcher {
    pub(crate) selectors: Vec<String>,
    pub(crate) variants: Vec<Variant>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Variant {
    pub(crate) keys: Vec<Key>,
    pub(crate) pattern: Pattern,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Key {
    Star,
    Literal(String),
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Pattern {
    pub(crate) parts: Vec<Part>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Part {
    Text(String),
    Expression(Expression),
    /// Markup, which the profile refuses; its name is kept for the error.
    Markup(String),
}

#[derive(Debug, PartialEq)]
pub(crate) struct Expression {
    pub(crate) operand: Option<Operand>,
    pub(crate) function: Option<Function>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Operand {
    Variable(String),
    Literal(String),
}

#[derive(Debug, PartialEq)]
pub(crate) struct Function {
    pub(crate) name: String,
    pub(crate) options: Vec<(String, Operand)>,
}

/// Why a message is refused before the profile is asked.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Refusal {
    /// Not well-formed: the byte offset where parsing stopped, and why.
    Syntax { at: usize, reason: String },
    /// Well-formed but invalid: one of the data model errors, by the name the
    /// specification's test suite gives it, and the name or key concerned.
    DataModel { kind: &'static str, detail: String },
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax { at, reason } => write!(f, "syntax error at byte {at}: {reason}"),
            Self::DataModel { kind, detail } => write!(f, "data model error ({kind}): {detail}"),
        }
    }
}

/// Parse `source` and check the data model errors.
pub(crate) fn parse(source: &str) -> Result<Message, Refusal> {
    let message = Parser { source, at: 0 }.message()?;
    validate(&message)?;
    Ok(message)
}

/// Whitespace in the grammar (`ws`).
fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\r' | '\n' | '\u{3000}')
}

/// A bidirectional mark or isolate the grammar lets through (`bidi`).
fn is_bidi(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2066}'..='\u{2069}'
    )
}

/// `name-start` of the grammar.
fn is_name_start(character: char) -> bool {
    let code = u32::from(character);
    if code >= 0x1_0000 {
        // Each supplementary plane but its last two code points.
        return code & 0xFFFF <= 0xFFFD;
    }
    matches!(
        code,
        0x41..=0x5A
            | 0x61..=0x7A
            | 0x2B
            | 0x5F
            | 0xA1..=0x61B
            | 0x61D..=0x167F
            | 0x1681..=0x1FFF
            | 0x200B..=0x200D
            | 0x2010..=0x2027
            | 0x2030..=0x205E
            | 0x2060..=0x2065
            | 0x206A..=0x2FFF
            | 0x3001..=0xD7FF
            | 0xE000..=0xFDCF
            | 0xFDF0..=0xFFFD
    )
}

/// `name-char` of the grammar, which an unquoted literal is made of too.
fn is_name_char(character: char) -> bool {
    is_name_start(character) || character.is_ascii_digit() || matches!(character, '-' | '.')
}

fn starts_literal(character: char) -> bool {
    character == '|' || is_name_char(character)
}

struct Parser<'a> {
    source: &'a str,
    /// A byte offset into `source`, on a character boundary.
    at: usize,
}

impl Parser<'_> {
    fn rest(&self) -> &str {
        &self.source[self.at..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) {
        if let Some(character) = self.peek() {
            self.at += character.len_utf8();
        }
    }

    fn eat(&mut self, expected: char) -> bool {
        let found = self.peek() == Some(expected);
        if found {
            self.at += expected.len_utf8();
        }
        found
    }

    fn eat_str(&mut self, expected: &str) -> bool {
        let found = self.rest().starts_with(expected);
        if found {
            self.at += expected.len();
        }
        found
    }

    fn refuse(&self, reason: impl Into<String>) -> Refusal {
        Refusal::Syntax {
            at: self.at,
            reason: reason.into(),
        }
    }

    fn unexpected(&self, wanted: &str) -> Refusal {
        match self.peek() {
            Some(found) => self.refuse(format!("{wanted}, found `{found}`")),
            None => self.refuse(format!("{wanted}, found the end of the message")),
        }
    }

    fn expect(&mut self, expected: char) -> Result<(), Refusal> {
        if self.eat(expected) {
            Ok(())
        } else {
            Err(self.unexpected(&format!("expected `{expected}`")))
        }
    }

    /// Skip optional whitespace and bidirectional marks (`o`); whether any
    /// whitespace was among them, which required whitespace (`s`) asks.
    fn skip_space(&mut self) -> bool {
        let mut space = false;
        while let Some(character) = self.peek() {
            if is_space(character) {
                space = true;
            } else if !is_bidi(character) {
                break;
            }
            self.at += character.len_utf8();
        }
        space
    }

    fn message(&mut self) -> Result<Message, Refusal> {
        self.skip_space();
        if self.rest().starts_with('.') || self.rest().starts_with("{{") {
            return self.complex_message();
        }
        // A simple message keeps its leading whitespace as text.
        self.at = 0;
        let pattern = self.pattern()?;
        if self.peek().is_some() {
            return Err(self.unexpected("expected text or a placeholder"));
        }
        Ok(Message {
            declarations: Vec::new(),
            body: Body::Pattern(pattern),
        })
    }

    fn complex_message(&mut self) -> Result<Message, Refusal> {
        let mut declarations = Vec::new();
        loop {
            self.skip_space();
            if self.eat_str(".input") {
                declarations.push(self.input_declaration()?);
            } else if self.eat_str(".local") {
                declarations.push(self.local_declaration()?);
            } else {
                break;
            }
        }
        let body = if self.eat_str(".match") {
            Body::Matcher(self.matcher()?)
        } else if self.rest().starts_with("{{") {
            Body::Pattern(self.quoted_pattern()?)
        } else {
            return Err(self.unexpected("expected `.input`, `.local`, `.match` or `{{`"));
        };
        self.skip_space();
        if self.peek().is_some() {
            return Err(self.unexpected("expected the end of the message"));
        }
        Ok(Message { declarations, body })
    }

    fn input_declaration(&mut self) -> Result<Declaration, Refusal> {
        self.skip_space();
        if self.peek() != Some('{') {
            return Err(self.unexpected("expected `{` after `.input`"));
        }
        let start = self.at;
        if let Part::Expression(
            expression @ Expression {
                operand: Some(Operand::Variable(_)),
                ..
            },
        ) = self.placeholder()?
        {
            Ok(Declaration::Input(expression))
        } else {
            self.at = start;
            Err(self.refuse("`.input` takes a variable, as in `.input {$name}`"))
        }
    }

    fn local_declaration(&mut self) -> Result<Declaration, Refusal> {
        if !self.skip_space() {
            return Err(self.unexpected("expected whitespace after `.local`"));
        }
        let name = self.variable()?;
        self.skip_space();
        self.expect('=')?;
        self.skip_space();
        if self.peek() != Some('{') {
            return Err(self.unexpected("expected `{` after `=`"));
        }
        let start = self.at;
        if let Part::Expression(expression) = self.placeholder()? {
            Ok(Declaration::Local { name, expression })
        } else {
            self.at = start;
            Err(self.refuse("`.local` takes an expression, not markup"))
        }
    }

    fn matcher(&mut self) -> Result<Matcher, Refusal> {
        let mut selectors = Vec::new();
        let mut space;
        loop {
            space = self.skip_space();
            if self.peek() != Some('$') {
                break;
            }
            if !space {
                return Err(self.refuse("expected whitespace before a selector"));
            }
            selectors.push(self.variable()?);
        }
        if selectors.is_empty() {
            return Err(self.unexpected("expected a selector such as `$count` after `.match`"));
        }
        if !space {
            return Err(self.unexpected("expected whitespace after the selectors"));
        }
        let mut variants = vec![self.variant()?];
        loop {
            self.skip_space();
            if self.peek().is_none() {
                break;
            }
            variants.push(self.variant()?);
        }
        Ok(Matcher {
            selectors,
            variants,
        })
    }

    fn variant(&mut self) -> Result<Variant, Refusal> {
        let mut keys = vec![self.key()?];
        loop {
            let space = self.skip_space();
            if self.rest().starts_with("{{") {
                break;
            }
            if !space {
                return Err(self.unexpected("expected whitespace or `{{` after a key"));
            }
            keys.push(self.key()?);
        }
        let pattern = self.quoted_pattern()?;
        Ok(Variant { keys, pattern })
    }

    fn key(&mut self) -> Result<Key, Refusal> {
        if self.eat('*') {
            return Ok(Key::Star);
        }
        if !self.peek().is_some_and(starts_literal) {
            return Err(self.unexpected("expected a variant key"));
        }
        Ok(Key::Literal(self.literal()?))
    }

    fn quoted_pattern(&mut self) -> Result<Pattern, Refusal> {
        if !self.eat_str("{{") {
            return Err(self.unexpected("expected `{{`"));
        }
        let pattern = self.pattern()?;
        if !self.eat_str("}}") {
            return Err(self.unexpected("expected `}}`"));
        }
        Ok(pattern)
    }

    /// Text and placeholders up to the end or a `}` outside a placeholder.
    fn pattern(&mut self) -> Result<Pattern, Refusal> {
        let mut parts = Vec::new();
        let mut text = String::new();
        loop {
            match self.peek() {
                None | Some('}') => break,
                Some('{') => {
                    if !text.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut text)));
                    }
                    parts.push(self.placeholder()?);
                }
                Some('\\') => text.push(self.escape()?),
                Some('\0') => return Err(self.refuse("a message holds no null character")),
                Some(character) => {
                    text.push(character);
                    self.at += character.len_utf8();
                }
            }
        }
        if !text.is_empty() {
            parts.push(Part::Text(text));
        }
        Ok(Pattern { parts })
    }

    fn escape(&mut self) -> Result<char, Refusal> {
        self.expect('\\')?;
        match self.peek() {
            Some(character @ ('\\' | '{' | '|' | '}')) => {
                self.at += 1;
                Ok(character)
            }
            _ => Err(self.unexpected("expected `\\`, `{`, `|` or `}` after a backslash")),
        }
    }

    /// An expression or markup, from its `{` to its `}`.
    fn placeholder(&mut self) -> Result<Part, Refusal> {
        self.expect('{')?;
        self.skip_space();
        let operand = match self.peek() {
            Some('#') => {
                self.at += 1;
                return self.markup(true);
            }
            Some('/') => {
                self.at += 1;
                return self.markup(false);
            }
            Some('$') => Some(Operand::Variable(self.variable()?)),
            Some(':') => None,
            Some(character) if starts_literal(character) => Some(Operand::Literal(self.literal()?)),
            _ => return Err(self.unexpected("expected a variable, a literal or a function")),
        };
        let mut function = None;
        let mut attributes = false;
        loop {
            let space = self.skip_space();
            match self.peek() {
                Some('}') => {
                    self.at += 1;
                    break;
                }
                Some(':') if function.is_none() && !attributes => {
                    if operand.is_some() && !space {
                        return Err(self.refuse("expected whitespace before a function"));
                    }
                    function = Some(self.function()?);
                }
                Some('@') => {
                    if !space {
                        return Err(self.refuse("expected whitespace before an attribute"));
                    }
                    self.attribute()?;
                    attributes = true;
                }
                _ => return Err(self.unexpected("expected `}`")),
            }
        }
        if operand.is_none() && function.is_none() {
            return Err(self.refuse("an expression without an operand names a function"));
        }
        Ok(Part::Expression(Expression { operand, function }))
    }

    fn function(&mut self) -> Result<Function, Refusal> {
        self.expect(':')?;
        let name = self.identifier()?;
        let options = self.options()?;
        Ok(Function { name, options })
    }

    /// The options after a function's or markup's name; stops before the
    /// whitespace in front of anything that is not an option.
    fn options(&mut self) -> Result<Vec<(String, Operand)>, Refusal> {
        let mut options = Vec::new();
        loop {
            let start = self.at;
            let space = self.skip_space();
            let starts_option = self
                .peek()
                .is_some_and(|character| is_name_start(character) || is_bidi(character));
            if !space || !starts_option {
                self.at = start;
                return Ok(options);
            }
            let name = self.identifier()?;
            self.skip_space();
            self.expect('=')?;
            self.skip_space();
            let value = match self.peek() {
                Some('$') => Operand::Variable(self.variable()?),
                Some(character) if starts_literal(character) => Operand::Literal(self.literal()?),
                _ => return Err(self.unexpected("expected a literal or a variable after `=`")),
            };
            options.push((name, value));
        }
    }

    fn attribute(&mut self) -> Result<(), Refusal> {
        self.expect('@')?;
        self.identifier()?;
        let start = self.at;
        self.skip_space();
        if !self.eat('=') {
            self.at = start;
            return Ok(());
        }
        self.skip_space();
        if !self.peek().is_some_and(starts_literal) {
            return Err(self.unexpected("expected a literal after `=`"));
        }
        self.literal()?;
        Ok(())
    }

    /// Markup, from after its `#` or `/` to its `}`.
    fn markup(&mut self, open: bool) -> Result<Part, Refusal> {
        let name = self.identifier()?;
        let options = self.options()?;
        check_option_names(&options)?;
        loop {
            let space = self.skip_space();
            match self.peek() {
                Some('}') => {
                    self.at += 1;
                    break;
                }
                Some('/') if open => {
                    self.at += 1;
                    self.expect('}')?;
                    break;
                }
                Some('@') => {
                    if !space {
                        return Err(self.refuse("expected whitespace before an attribute"));
                    }
                    self.attribute()?;
                }
                _ => return Err(self.unexpected("expected `}`")),
            }
        }
        Ok(Part::Markup(name))
    }

    fn variable(&mut self) -> Result<String, Refusal> {
        self.expect('$')?;
        self.name()
    }

    /// A name with or without a namespace.
    fn identifier(&mut self) -> Result<String, Refusal> {
        let mut identifier = self.name()?;
        if self.eat(':') {
            identifier.push(':');
            identifier.push_str(&self.name()?);
        }
        Ok(identifier)
    }

    /// A name; one bidirectional mark on each side is not part of it.
    fn name(&mut self) -> Result<String, Refusal> {
        if self.peek().is_some_and(is_bidi) {
            self.bump();
        }
        let start = self.at;
        if !self.peek().is_some_and(is_name_start) {
            return Err(self.unexpected("expected a name"));
        }
        while self.peek().is_some_and(is_name_char) {
            self.bump();
        }
        let name = self.source[start..self.at].to_owned();
        if self.peek().is_some_and(is_bidi) {
            self.bump();
        }
        Ok(name)
    }

    /// A quoted or an unquoted literal's value.
    fn literal(&mut self) -> Result<String, Refusal> {
        if !self.eat('|') {
            let start = self.at;
            while self.peek().is_some_and(is_name_char) {
                self.bump();
            }
            if start == self.at {
                return Err(self.unexpected("expected a literal"));
            }
            return Ok(self.source[start..self.at].to_owned());
        }
        let mut value = String::new();
        loop {
            match self.peek() {
                Some('|') => {
                    self.at += 1;
                    return Ok(value);
                }
                Some('\\') => value.push(self.escape()?),
                Some('\0') => return Err(self.refuse("a message holds no null character")),
                Some(character) => {
                    value.push(character);
                    self.at += character.len_utf8();
                }
                None => return Err(self.refuse("a quoted literal is not closed with `|`")),
            }
        }
    }
}

fn data_model(kind: &'static str, detail: impl Into<String>) -> Refusal {
    Refusal::DataModel {
        kind,
        detail: detail.into(),
    }
}

/// The data model errors of `spec/errors.md`.
fn validate(message: &Message) -> Result<(), Refusal> {
    // Every variable an earlier declaration bound or read.
    let mut seen: Vec<&str> = Vec::new();
    for declaration in &message.declarations {
        let (bound, expression, mut read) = match declaration {
            Declaration::Input(expression) => {
                let Some(Operand::Variable(name)) = &expression.operand else {
                    continue;
                };
                (name.as_str(), expression, option_variables(expression))
            }
            Declaration::Local { name, expression } => {
                let mut read = option_variables(expression);
                if let Some(Operand::Variable(operand)) = &expression.operand {
                    read.push(operand);
                }
                (name.as_str(), expression, read)
            }
        };
        if seen.contains(&bound) || read.contains(&bound) {
            return Err(data_model("duplicate-declaration", format!("`${bound}`")));
        }
        check_expression(expression)?;
        seen.push(bound);
        seen.append(&mut read);
    }
    match &message.body {
        Body::Pattern(pattern) => check_pattern(pattern),
        Body::Matcher(matcher) => check_matcher(&message.declarations, matcher),
    }
}

fn option_variables(expression: &Expression) -> Vec<&str> {
    expression
        .function
        .iter()
        .flat_map(|function| &function.options)
        .filter_map(|(_, value)| match value {
            Operand::Variable(name) => Some(name.as_str()),
            Operand::Literal(_) => None,
        })
        .collect()
}

fn check_matcher(declarations: &[Declaration], matcher: &Matcher) -> Result<(), Refusal> {
    // Whether each declared variable leads back to a declaration with a function.
    let mut annotated: Vec<(&str, bool)> = Vec::new();
    let annotation = |annotated: &[(&str, bool)], name: &str| {
        annotated
            .iter()
            .rev()
            .find(|(bound, _)| *bound == name)
            .is_some_and(|(_, has)| *has)
    };
    for declaration in declarations {
        match declaration {
            Declaration::Input(expression) => {
                if let Some(Operand::Variable(name)) = &expression.operand {
                    annotated.push((name, expression.function.is_some()));
                }
            }
            Declaration::Local { name, expression } => {
                let through = match &expression.operand {
                    Some(Operand::Variable(operand)) => annotation(&annotated, operand),
                    _ => false,
                };
                annotated.push((name, expression.function.is_some() || through));
            }
        }
    }
    for selector in &matcher.selectors {
        if !annotation(&annotated, selector) {
            return Err(data_model(
                "missing-selector-annotation",
                format!("`${selector}`"),
            ));
        }
    }
    let mut fallback = false;
    for (index, variant) in matcher.variants.iter().enumerate() {
        if variant.keys.len() != matcher.selectors.len() {
            return Err(data_model(
                "variant-key-mismatch",
                format!(
                    "{} keys for {} selectors",
                    variant.keys.len(),
                    matcher.selectors.len()
                ),
            ));
        }
        fallback |= variant.keys.iter().all(|key| *key == Key::Star);
        if matcher.variants[..index]
            .iter()
            .any(|earlier| earlier.keys == variant.keys)
        {
            return Err(data_model(
                "duplicate-variant",
                "two variants have one key list",
            ));
        }
        check_pattern(&variant.pattern)?;
    }
    if !fallback {
        return Err(data_model(
            "missing-fallback-variant",
            "no variant has `*` for every key",
        ));
    }
    Ok(())
}

fn check_pattern(pattern: &Pattern) -> Result<(), Refusal> {
    for part in &pattern.parts {
        if let Part::Expression(expression) = part {
            check_expression(expression)?;
        }
    }
    Ok(())
}

fn check_expression(expression: &Expression) -> Result<(), Refusal> {
    match &expression.function {
        Some(function) => check_option_names(&function.options),
        None => Ok(()),
    }
}

fn check_option_names(options: &[(String, Operand)]) -> Result<(), Refusal> {
    for (index, (name, _)) in options.iter().enumerate() {
        if options[..index].iter().any(|(earlier, _)| earlier == name) {
            return Err(data_model("duplicate-option-name", format!("`{name}`")));
        }
    }
    Ok(())
}
