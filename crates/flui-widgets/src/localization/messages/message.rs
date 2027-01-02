//! A message, its arguments and what resolving it gives (ADR-0550 §2, §5).

use std::fmt;
use std::ops::Deref;
use std::rc::Rc;

use flui_view::BuildContext;

use super::catalog::CatalogDef;

/// An integer argument: a sign and a magnitude, so every `i64` and `u64`
/// (and `usize`) is one, `i64::MIN` with its magnitude.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Integer {
    negative: bool,
    magnitude: u64,
}

impl Integer {
    /// Whether the integer is below zero.
    #[must_use]
    pub const fn is_negative(self) -> bool {
        self.negative
    }

    /// Its absolute value.
    #[must_use]
    pub const fn magnitude(self) -> u64 {
        self.magnitude
    }
}

macro_rules! integer_from_unsigned {
    ($($ty:ty),*) => {$(
        impl From<$ty> for Integer {
            fn from(value: $ty) -> Self {
                Self { negative: false, magnitude: value as u64 }
            }
        }
    )*};
}

macro_rules! integer_from_signed {
    ($($ty:ty),*) => {$(
        impl From<$ty> for Integer {
            fn from(value: $ty) -> Self {
                Self { negative: value < 0, magnitude: (value as i64).unsigned_abs() }
            }
        }
    )*};
}

integer_from_unsigned!(u8, u16, u32, u64, usize);
integer_from_signed!(i8, i16, i32, i64, isize);

/// One argument as the walk reads it.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub enum Value<'a> {
    Integer(Integer),
    Str(&'a str),
}

/// A value an argument list may hold: an [`Integer`] or a `&str`.
#[doc(hidden)]
pub trait Argument: Copy + sealed::Sealed {
    const IS_INTEGER: bool;
    fn value(&self) -> Value<'_>;
}

impl Argument for Integer {
    const IS_INTEGER: bool = true;
    fn value(&self) -> Value<'_> {
        Value::Integer(*self)
    }
}

impl Argument for &str {
    const IS_INTEGER: bool = false;
    fn value(&self) -> Value<'_> {
        Value::Str(self)
    }
}

/// The arguments of a message, in its accessor's order: a tuple of
/// [`Integer`] and `&str`.
pub trait Arguments: Copy + sealed::Sealed {
    /// Whether an argument is an [`Integer`]: only then can the message
    /// write a number, and only then does its reader depend on the formats.
    const HAS_INTEGER: bool;

    /// The arguments as the walk reads them.
    #[doc(hidden)]
    fn values(&self) -> ([Value<'_>; 8], usize);
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::Integer {}
    impl Sealed for &str {}
    impl Sealed for () {}
    macro_rules! tuples {
        ($($name:ident),+) => {
            impl<$($name: super::Argument),+> Sealed for ($($name,)+) {}
        };
    }
    tuples!(A);
    tuples!(A, B);
    tuples!(A, B, C);
    tuples!(A, B, C, D);
    tuples!(A, B, C, D, E);
    tuples!(A, B, C, D, E, F);
    tuples!(A, B, C, D, E, F, G);
    tuples!(A, B, C, D, E, F, G, H);
}

impl Arguments for () {
    const HAS_INTEGER: bool = false;
    fn values(&self) -> ([Value<'_>; 8], usize) {
        ([Value::Str(""); 8], 0)
    }
}

macro_rules! arguments {
    ($count:literal; $($name:ident $index:tt),+) => {
        impl<$($name: Argument),+> Arguments for ($($name,)+) {
            const HAS_INTEGER: bool = false $(|| $name::IS_INTEGER)+;
            fn values(&self) -> ([Value<'_>; 8], usize) {
                let mut values = [Value::Str(""); 8];
                $(values[$index] = self.$index.value();)+
                (values, $count)
            }
        }
    };
}

arguments!(1; A 0);
arguments!(2; A 0, B 1);
arguments!(3; A 0, B 1, C 2);
arguments!(4; A 0, B 1, C 2, D 3);
arguments!(5; A 0, B 1, C 2, D 3, E 4);
arguments!(6; A 0, B 1, C 2, D 3, E 4, F 5);
arguments!(7; A 0, B 1, C 2, D 3, E 4, F 5, G 6);
arguments!(8; A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);

/// A message of a catalog with its arguments: a `Copy` value, resolved where
/// it is built (ADR-0550 §5).
#[derive(Clone, Copy)]
pub struct Message<A = ()> {
    catalog: &'static CatalogDef,
    index: u32,
    arguments: A,
}

impl<A: PartialEq> PartialEq for Message<A> {
    fn eq(&self, other: &Self) -> bool {
        self.catalog.key() == other.catalog.key()
            && self.index == other.index
            && self.arguments == other.arguments
    }
}

impl<A> fmt::Debug for Message<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Message")
            .field("catalog", &self.catalog.name())
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

impl<A> Message<A> {
    #[doc(hidden)]
    #[must_use]
    pub const fn __new(catalog: &'static CatalogDef, index: u32, arguments: A) -> Self {
        Self {
            catalog,
            index,
            arguments,
        }
    }

    pub(crate) fn catalog(&self) -> &'static CatalogDef {
        self.catalog
    }

    pub(crate) fn index(&self) -> usize {
        self.index as usize
    }

    pub(crate) fn arguments(&self) -> &A {
        &self.arguments
    }
}

impl<A: Arguments> Message<A> {
    /// The message in the language of the `Localizations` above `ctx`,
    /// registering what it depends on: the scope, and the user's formats and
    /// languages where an argument is an [`Integer`].
    #[must_use]
    pub fn resolve(self, ctx: &dyn BuildContext) -> MessageText {
        super::scope::resolve(ctx, self)
    }
}

/// A resolved message: a text of a pack, or the text written for it.
#[derive(Clone)]
pub struct MessageText(Text);

#[derive(Clone)]
enum Text {
    Static(&'static str),
    Shared(Rc<str>),
    Owned(String),
}

impl MessageText {
    pub(crate) fn from_static(text: &'static str) -> Self {
        Self(Text::Static(text))
    }

    pub(crate) fn from_shared(text: Rc<str>) -> Self {
        Self(Text::Shared(text))
    }

    pub(crate) fn from_owned(text: String) -> Self {
        Self(Text::Owned(text))
    }

    /// The text as a `str`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match &self.0 {
            Text::Static(text) => text,
            Text::Shared(text) => text,
            Text::Owned(text) => text,
        }
    }

    /// The text as an `Rc<str>`, which a label or a semantics node keeps.
    #[must_use]
    pub fn into_shared(self) -> Rc<str> {
        match self.0 {
            Text::Shared(text) => text,
            Text::Static(text) => Rc::from(text),
            Text::Owned(text) => Rc::from(text),
        }
    }
}

impl Deref for MessageText {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for MessageText {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Debug for MessageText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for MessageText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Shares the text of a scope's table; copies a pack's own text and one written for this resolve.
impl From<MessageText> for Rc<str> {
    fn from(text: MessageText) -> Self {
        match text.0 {
            Text::Static(text) => text.into(),
            Text::Shared(text) => text,
            Text::Owned(text) => text.into(),
        }
    }
}

impl PartialEq for MessageText {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialEq<str> for MessageText {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for MessageText {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl From<MessageText> for String {
    fn from(text: MessageText) -> Self {
        match text.0 {
            Text::Owned(text) => text,
            Text::Static(text) => text.to_owned(),
            Text::Shared(text) => text.as_ref().to_owned(),
        }
    }
}

/// A label a widget holds before it builds: a literal of the application,
/// or a message without arguments resolved where the widget builds
/// (ADR-0550 §5).
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum LocalizedLabel {
    /// The application's own text, shown as it is.
    Literal(Rc<str>),
    /// A message, resolved in the language of the scope it is built in.
    Message(Message),
}

impl fmt::Debug for LocalizedLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Literal(text) => f.debug_tuple("Literal").field(text).finish(),
            Self::Message(message) => f.debug_tuple("Message").field(message).finish(),
        }
    }
}

impl LocalizedLabel {
    /// The text, registering the scope as a dependency where it is a
    /// message.
    #[must_use]
    pub fn resolve(&self, ctx: &dyn BuildContext) -> MessageText {
        match self {
            Self::Literal(text) => MessageText::from_shared(Rc::clone(text)),
            Self::Message(message) => message.resolve(ctx),
        }
    }
}

impl From<&str> for LocalizedLabel {
    fn from(text: &str) -> Self {
        Self::Literal(Rc::from(text))
    }
}

impl From<String> for LocalizedLabel {
    fn from(text: String) -> Self {
        Self::Literal(Rc::from(text))
    }
}

impl From<Rc<str>> for LocalizedLabel {
    fn from(text: Rc<str>) -> Self {
        Self::Literal(text)
    }
}

impl From<Message> for LocalizedLabel {
    fn from(message: Message) -> Self {
        Self::Message(message)
    }
}

impl flui_view::ViewValue for LocalizedLabel {
    fn same(&self, other: &Self) -> bool {
        self == other
    }
}
