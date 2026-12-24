//! Fields of an operation's intent that a call may set (ADR-0524).
//!
//! `#[derive(Intent)]` writes an intent's two sides with what is here. It describes each open field as an
//! [`OpenField`] or a [`ParsedField`], whose [`FilledArgument`]s [`arguments_of`] joins into the forms a node
//! offers, and it reads a call's values into a copy of the intent with an [`ArgumentReader`]. An intent that
//! is written by hand does the same.

use std::borrow::Borrow;
use std::fmt::Display;
use std::ops::Deref;
use std::rc::Rc;
use std::str::FromStr;

use flui_foundation::inspect::ToValue;
pub use flui_foundation::inspect::Value;
use flui_protocol::arguments::Whole;
pub use flui_protocol::arguments::{
    ArgumentForm, ArgumentKind, ArgumentValue, ArgumentValues, WrongArgument, WrongArguments,
};

/// A type that an open field of an intent may have.
///
/// Implemented for `bool`, the integers of up to 64 bits, `f32`, `f64`, `String` and an `Option` of one of
/// them, and by `#[derive(Argument)]` for an enum of variants without fields. A field of another type is
/// opened with `#[argument(parse, like = "…")]`, through its `Display` and `FromStr`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is no type of an argument",
    label = "a call cannot give a value of this type",
    note = "derive `Argument` for an enum of variants without fields, or open the field with `#[argument(parse, like = \"…\")]`, which reads it through its `FromStr` and shows it through its `Display`"
)]
pub trait Argument: ToValue + Sized {
    /// What bounds a value: the type itself for a number, a count of characters for a text, and
    /// [`NoBounds`] for a type whose values have no order.
    type Bound: Argument;

    /// What `one_of` lists: the type itself, `str` for a text, and for an `Option` what its value is one of.
    type Choice: ToValue + ?Sized;

    /// Whether `null` is a value of the type, as it is of an `Option`.
    const NULLABLE: bool = false;

    /// What a call may give, with the bounds of the type.
    fn kind() -> ArgumentKind;

    /// The value `given` stands for.
    ///
    /// # Errors
    ///
    /// [`ArgumentError`] where it is no value of the type.
    fn read(given: Value<'_>) -> Result<Self, ArgumentError>;

    /// The value as a form shows it: what an inspector shows of it.
    fn shown(&self) -> ArgumentValue {
        shown(self.to_value())
    }
}

/// The bound of a type whose values have no order: there is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "it has no value")]
pub enum NoBounds {}

impl ToValue for NoBounds {
    fn to_value(&self) -> Value<'_> {
        match *self {}
    }
}

impl Argument for NoBounds {
    type Bound = Self;
    type Choice = Self;

    fn kind() -> ArgumentKind {
        ArgumentKind::Variant { names: Vec::new() }
    }

    fn read(_: Value<'_>) -> Result<Self, ArgumentError> {
        Err(ArgumentError::default())
    }
}

/// Why a value given is not one of an argument's type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArgumentError {
    detail: Option<String>,
}

impl ArgumentError {
    /// What the type says of the value, such as the error of its `FromStr`.
    #[must_use]
    pub fn because(detail: impl Into<String>) -> Self {
        Self {
            detail: Some(detail.into()),
        }
    }
}

/// `value` as a form shows it. A value of a kind no argument has is shown by its kind's name, which no
/// argument takes.
fn shown(value: Value<'_>) -> ArgumentValue {
    match value {
        Value::None => ArgumentValue::Null,
        Value::Bool(flag) => flag.into(),
        Value::Int(number) => number.into(),
        Value::Uint(number) => number.into(),
        Value::Float(number) => number.into(),
        Value::Str(text) => text.into(),
        Value::Variant { name, .. } => name.into(),
        other => other.kind_name().into(),
    }
}

/// The value a call gave, as an argument's type reads it.
fn given(value: &ArgumentValue) -> Value<'_> {
    match value {
        ArgumentValue::Null => Value::None,
        ArgumentValue::Flag(flag) => Value::Bool(*flag),
        ArgumentValue::Integer(whole) => {
            match (i64::try_from(whole.get()), u64::try_from(whole.get())) {
                (Ok(number), _) => Value::Int(number),
                (_, Ok(number)) => Value::Uint(number),
                _ => unreachable!("BUG: a whole number is one of 64 bits"),
            }
        }
        ArgumentValue::Number(number) => Value::Float(number.get()),
        ArgumentValue::Text(text) => Value::Str(text),
    }
}

impl Argument for bool {
    type Bound = NoBounds;
    type Choice = Self;

    fn kind() -> ArgumentKind {
        ArgumentKind::Flag
    }

    fn read(given: Value<'_>) -> Result<Self, ArgumentError> {
        match given {
            Value::Bool(flag) => Ok(flag),
            _ => Err(ArgumentError::default()),
        }
    }
}

/// The whole number `given` is, a number with a point included where nothing stands behind it.
fn whole(given: Value<'_>) -> Option<i128> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a whole number past the range of i128 is past that of every integer it is read into, and the cast saturates"
    )]
    match given {
        Value::Int(number) => Some(number.into()),
        Value::Uint(number) => Some(number.into()),
        Value::Float(number) if number.fract() == 0.0 => Some(number as i128),
        _ => None,
    }
}

macro_rules! integers {
    ($($number:ty),+) => {$(
        impl Argument for $number {
            type Bound = Self;
            type Choice = Self;

            fn kind() -> ArgumentKind {
                ArgumentKind::Integer {
                    least: end(Self::MIN.shown()),
                    most: end(Self::MAX.shown()),
                }
            }

            fn read(given: Value<'_>) -> Result<Self, ArgumentError> {
                let whole = whole(given).and_then(|whole| whole.try_into().ok());
                whole.ok_or_else(ArgumentError::default)
            }
        }
    )+};
}

integers!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

/// A bound of an integer as its kind holds it.
fn end(bound: ArgumentValue) -> Whole {
    match bound {
        ArgumentValue::Integer(whole) => whole,
        other => unreachable!("BUG: an integer is shown as {other}"),
    }
}

impl Argument for f64 {
    type Bound = Self;
    type Choice = Self;

    fn kind() -> ArgumentKind {
        ArgumentKind::Number {
            least: None,
            most: None,
        }
    }

    fn read(given: Value<'_>) -> Result<Self, ArgumentError> {
        let number = match given {
            Value::Float(number) => number,
            #[expect(
                clippy::cast_precision_loss,
                reason = "an integer given for a float is the float nearest to it"
            )]
            Value::Int(number) => number as Self,
            #[expect(
                clippy::cast_precision_loss,
                reason = "an integer given for a float is the float nearest to it"
            )]
            Value::Uint(number) => number as Self,
            _ => return Err(ArgumentError::default()),
        };
        if number.is_finite() {
            Ok(number)
        } else {
            Err(ArgumentError::default())
        }
    }
}

impl Argument for f32 {
    type Bound = Self;
    type Choice = Self;

    fn kind() -> ArgumentKind {
        f64::kind()
    }

    fn read(given: Value<'_>) -> Result<Self, ArgumentError> {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the field holds the f32 nearest to what is given, by which its bounds judge it"
        )]
        let number = f64::read(given)? as Self;
        if number.is_finite() {
            Ok(number)
        } else {
            Err(ArgumentError::because("too large for a 32-bit number"))
        }
    }

    /// The shortest number that is read as this one, `0.1` and not `0.10000000149011612`. Of two numbers
    /// the greater one is shown as the greater, so a bound judges what is shown as it does what is held.
    fn shown(&self) -> ArgumentValue {
        let shortest = self.to_string().parse::<f64>();
        shortest.unwrap_or_else(|_| f64::from(*self)).into()
    }
}

impl Argument for String {
    type Bound = u32;
    type Choice = str;

    fn kind() -> ArgumentKind {
        ArgumentKind::Text {
            least_chars: 0,
            most_chars: ArgumentKind::MAX_CHARS,
        }
    }

    fn read(given: Value<'_>) -> Result<Self, ArgumentError> {
        match given {
            Value::Str(text) => Ok(text.to_owned()),
            _ => Err(ArgumentError::default()),
        }
    }
}

impl<A: Argument> Argument for Option<A> {
    type Bound = A::Bound;
    type Choice = A::Choice;

    const NULLABLE: bool = true;

    fn kind() -> ArgumentKind {
        A::kind()
    }

    fn read(given: Value<'_>) -> Result<Self, ArgumentError> {
        match given {
            Value::None => Ok(None),
            given => A::read(given).map(Some),
        }
    }

    fn shown(&self) -> ArgumentValue {
        self.as_ref().map_or(ArgumentValue::Null, A::shown)
    }
}

/// The arguments an operation is offered with, none for most: what an agent reads of the fields it may set.
/// A clone shares them, and two are equal where an agent reads the same of both.
#[derive(Debug, Clone, Default)]
pub struct ArgumentForms(Option<Rc<[ArgumentForm]>>);

impl From<Vec<ArgumentForm>> for ArgumentForms {
    fn from(forms: Vec<ArgumentForm>) -> Self {
        Self((!forms.is_empty()).then(|| forms.into()))
    }
}

impl Deref for ArgumentForms {
    type Target = [ArgumentForm];

    fn deref(&self) -> &Self::Target {
        self.0.as_deref().unwrap_or_default()
    }
}

impl PartialEq for ArgumentForms {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(one), Some(other)) => Rc::ptr_eq(one, other) || one == other,
            (None, None) => true,
            _ => false,
        }
    }
}

/// An open field as a form shows it, with whether the value it holds lies within its own bounds.
#[derive(Debug, Clone)]
pub struct FilledArgument {
    form: ArgumentForm,
    fits: bool,
}

/// The arguments of an intent whose open fields are `filled`.
///
/// # Errors
///
/// [`WrongArguments`], with every form too, where a field holds a value that is out of its own bounds: the
/// operation is then offered to nobody.
pub fn arguments_of(
    filled: impl IntoIterator<Item = FilledArgument>,
) -> Result<Vec<ArgumentForm>, WrongArguments> {
    let mut wrong = Vec::new();
    let forms = filled.into_iter().map(|FilledArgument { form, fits }| {
        if !fits {
            let (value, kind) = (form.default.clone(), form.kind.clone());
            wrong.push(WrongArgument::unfit(form.name.clone(), value, kind));
        }
        form
    });
    let forms: Vec<ArgumentForm> = forms.collect();
    if wrong.is_empty() {
        Ok(forms)
    } else {
        Err(WrongArguments::new(wrong, forms))
    }
}

/// An open field whose type is an [`Argument`].
#[derive(Debug)]
pub struct OpenField<'a, A> {
    name: &'static str,
    description: &'static str,
    value: &'a A,
    kind: ArgumentKind,
    /// Whether the value lies within what bounded it so far.
    fits: bool,
}

/// An end of a range.
#[derive(Clone, Copy)]
enum End {
    Least,
    Most,
}

impl<'a, A: Argument> OpenField<'a, A> {
    /// The field `name`, meaning `description`, which holds `value`.
    #[must_use]
    pub fn new(name: &'static str, description: &'static str, value: &'a A) -> Self {
        Self {
            name,
            description,
            value,
            kind: A::kind(),
            fits: true,
        }
    }

    /// The field, whose value is at least `bound`, or has at least so many characters.
    #[must_use]
    pub fn least(self, bound: A::Bound) -> Self {
        self.bounded(End::Least, &bound.shown())
    }

    /// The field, whose value is at most `bound`, or has at most so many characters.
    #[must_use]
    pub fn most(self, bound: A::Bound) -> Self {
        self.bounded(End::Most, &bound.shown())
    }

    /// The field, whose value is one of `choices`, told apart by how they are shown.
    #[must_use]
    pub fn one_of<C: Borrow<A::Choice>>(mut self, choices: &(impl AsRef<[C]> + ?Sized)) -> Self {
        // Only a number that is not finite is no value of its own type, and it is no choice.
        let shown = |choice: &C| Some(A::read(choice.borrow().to_value()).ok()?.shown());
        let choices: Vec<ArgumentValue> = choices.as_ref().iter().filter_map(shown).collect();
        let value = self.value.shown();
        self.fits &= value == ArgumentValue::Null || choices.contains(&value);
        self.kind = listed(choices.into_iter());
        self
    }

    /// The argument.
    #[must_use]
    pub fn filled(self) -> FilledArgument {
        let value = self.value.shown();
        // A number that is not finite is shown by its name, and lies within no range.
        let is_number = !matches!(
            (&self.kind, &value),
            (ArgumentKind::Number { .. }, ArgumentValue::Text(_))
        );
        let form = ArgumentForm::new(self.name, self.kind, value)
            .description(self.description)
            .nullable(A::NULLABLE);
        FilledArgument {
            form,
            fits: self.fits && is_number,
        }
    }

    fn bounded(mut self, end: End, bound: &ArgumentValue) -> Self {
        self.fits &= bound_kind(&mut self.kind, end, bound, &self.value.shown());
        self
    }
}

/// Bounds `kind` by `bound`; whether `value` lies on its side.
fn bound_kind(
    kind: &mut ArgumentKind,
    end: End,
    bound: &ArgumentValue,
    value: &ArgumentValue,
) -> bool {
    /// Moves the end of a range to `bound`; whether `value` lies on its side.
    fn within<T: PartialOrd + Copy>(
        end: End,
        least: &mut T,
        most: &mut T,
        bound: T,
        value: Option<T>,
    ) -> bool {
        match end {
            End::Least => *least = bound,
            End::Most => *most = bound,
        }
        value.is_none_or(|value| match end {
            End::Least => value >= bound,
            End::Most => value <= bound,
        })
    }

    match (kind, bound) {
        (ArgumentKind::Integer { least, most }, ArgumentValue::Integer(bound)) => {
            let value = match value {
                ArgumentValue::Integer(value) => Some(*value),
                _ => None,
            };
            within(end, least, most, *bound, value)
        }
        (ArgumentKind::Number { least, most }, ArgumentValue::Number(bound)) => {
            let value = match value {
                ArgumentValue::Number(value) => Some(Some(*value)),
                _ => None,
            };
            within(end, least, most, Some(*bound), value)
        }
        (
            ArgumentKind::Text {
                least_chars,
                most_chars,
            },
            ArgumentValue::Integer(bound),
        ) => {
            let bound = u32::try_from(bound.get()).unwrap_or(u32::MAX);
            let value = match value {
                ArgumentValue::Text(text) => Some(characters(text)),
                _ => None,
            };
            within(end, least_chars, most_chars, bound, value)
        }
        // A bound that is not finite is shown by its name, and holds for no number.
        _ => false,
    }
}

/// How many characters `text` has.
fn characters(text: &str) -> u32 {
    u32::try_from(text.chars().count()).unwrap_or(u32::MAX)
}

/// One of `choices`, of which a form lists the first.
fn listed(choices: impl ExactSizeIterator<Item = ArgumentValue>) -> ArgumentKind {
    ArgumentKind::Choice {
        more: choices.len().saturating_sub(ArgumentKind::MAX_LISTED),
        values: choices.take(ArgumentKind::MAX_LISTED).collect(),
    }
}

/// An open field of a type of the application's, shown through its `Display` and read through its
/// `FromStr`.
#[derive(Debug)]
pub struct ParsedField<'a, T> {
    name: &'static str,
    description: &'static str,
    /// The value, `None` for a field that is an `Option` and holds none.
    value: Option<&'a T>,
    nullable: bool,
    kind: ArgumentKind,
    fits: bool,
}

impl<'a, T: Display> ParsedField<'a, T> {
    /// The field `name`, meaning `description`, which holds `value` and reads `like`, for one.
    #[must_use]
    pub fn new(
        name: &'static str,
        description: &'static str,
        value: &'a T,
        like: &'static str,
    ) -> Self {
        Self {
            nullable: false,
            ..Self::optional(name, description, Some(value), like)
        }
    }

    /// The field `name`, an `Option`, meaning `description`, which holds `value` and reads `like`, for one.
    #[must_use]
    pub fn optional(
        name: &'static str,
        description: &'static str,
        value: Option<&'a T>,
        like: &'static str,
    ) -> Self {
        Self {
            name,
            description,
            value,
            nullable: true,
            kind: ArgumentKind::Parsed {
                like: like.into(),
                least: None,
                most: None,
            },
            fits: true,
        }
    }

    /// The field, whose value is not less than `bound`.
    #[must_use]
    pub fn least(self, bound: impl Borrow<T>) -> Self
    where
        T: PartialOrd,
    {
        let bound = bound.borrow();
        let holds = self.value.is_none_or(|value| value >= bound);
        self.bounded(End::Least, bound, holds)
    }

    /// The field, whose value is not greater than `bound`.
    #[must_use]
    pub fn most(self, bound: impl Borrow<T>) -> Self
    where
        T: PartialOrd,
    {
        let bound = bound.borrow();
        let holds = self.value.is_none_or(|value| value <= bound);
        self.bounded(End::Most, bound, holds)
    }

    /// The field, whose value is one of `choices`. A form lists the value the field holds and every other whose
    /// text reads as the same value: one that is shown with a part left out could not be given by its text.
    #[must_use]
    pub fn one_of(mut self, choices: &(impl AsRef<[T]> + ?Sized)) -> Self
    where
        T: FromStr + PartialEq,
    {
        let choices = choices.as_ref();
        self.fits &= self.value.is_none_or(|value| choices.contains(value));
        let shown = |choice: &T| {
            let shown = choice.to_string();
            let can_be_given =
                self.value == Some(choice) || shown.parse().is_ok_and(|read: T| read == *choice);
            can_be_given.then(|| shown.into())
        };
        let shown: Vec<ArgumentValue> = choices.iter().filter_map(shown).collect();
        self.kind = listed(shown.into_iter());
        self
    }

    /// The argument.
    #[must_use]
    pub fn filled(self) -> FilledArgument {
        let value = self.value.map(ToString::to_string).into();
        let form = ArgumentForm::new(self.name, self.kind, value)
            .description(self.description)
            .nullable(self.nullable);
        FilledArgument {
            form,
            fits: self.fits,
        }
    }

    fn bounded(mut self, end: End, bound: &T, holds: bool) -> Self {
        self.fits &= holds;
        if let ArgumentKind::Parsed { least, most, .. } = &mut self.kind {
            let end = match end {
                End::Least => least,
                End::Most => most,
            };
            *end = Some(bound.to_string());
        }
        self
    }
}

/// Reads the values of a call into a copy of an intent, and collects every one that is wrong.
#[derive(Debug)]
pub struct ArgumentReader<'a> {
    given: &'a ArgumentValues,
    /// The names of the open fields.
    names: Vec<&'static str>,
    /// The values that are none of their field's type, with what the type says of each.
    unread: Vec<(&'static str, ArgumentError)>,
}

impl<'a> ArgumentReader<'a> {
    /// A reader of `given`, or `None` where the call gives nothing and the intent is performed as it is.
    #[must_use]
    pub fn new(given: &'a ArgumentValues) -> Option<Self> {
        (!given.is_empty()).then_some(Self {
            given,
            names: Vec::new(),
            unread: Vec::new(),
        })
    }

    /// Reads what is given for `name` into `field`, which keeps its value where nothing is.
    pub fn read<A: Argument>(&mut self, name: &'static str, field: &mut A) {
        self.read_with(name, field, A::read);
    }

    /// Reads the text given for `name` into `field` through its `FromStr`. The text the field is shown by stands
    /// for the value it holds, also where that text leaves out a part of it.
    pub fn parse<T: Display + FromStr<Err: Display>>(&mut self, name: &'static str, field: &mut T) {
        if self.gives_back(name, field) {
            self.names.push(name);
        } else {
            self.read_with(name, field, parsed);
        }
    }

    /// Reads the text given for `name`, or `null`, into `field` as [`parse`](Self::parse) does its value.
    pub fn parse_optional<T: Display + FromStr<Err: Display>>(
        &mut self,
        name: &'static str,
        field: &mut Option<T>,
    ) {
        if field
            .as_ref()
            .is_some_and(|held| self.gives_back(name, held))
        {
            self.names.push(name);
        } else {
            self.read_with(name, field, |given| match given {
                Value::None => Ok(None),
                given => parsed(given).map(Some),
            });
        }
    }

    /// Whether the call gives for `name` the text `held` is shown by.
    fn gives_back(&self, name: &str, held: &impl Display) -> bool {
        match self.given.get(name) {
            Some(ArgumentValue::Text(given)) => held.to_string() == **given,
            _ => false,
        }
    }

    fn read_with<T>(
        &mut self,
        name: &'static str,
        field: &mut T,
        read: impl FnOnce(Value<'_>) -> Result<T, ArgumentError>,
    ) {
        self.names.push(name);
        if let Some(value) = self.given.get(name) {
            match read(given(value)) {
                Ok(value) => *field = value,
                Err(error) => self.unread.push((name, error)),
            }
        }
    }

    /// Whether the call is right, by the arguments of the intent it `made`: each name is one the intent has,
    /// each value was read, and each field lies within the bounds it has beside the others. A field whose value
    /// was not read keeps what it was filled with, and so do the bounds that follow it.
    ///
    /// # Errors
    ///
    /// [`WrongArguments`] with each that is wrong, and with the arguments the intent has `now`, as it is
    /// filled.
    pub fn finish(
        self,
        made: Result<Vec<ArgumentForm>, WrongArguments>,
        now: impl FnOnce() -> Result<Vec<ArgumentForm>, WrongArguments>,
    ) -> Result<(), WrongArguments> {
        let (forms, mut out_of_bounds) = match made {
            Ok(forms) => (forms, Vec::new()),
            Err(WrongArguments { wrong, forms, .. }) => (forms, wrong),
        };
        let mut wrong = Vec::new();
        for form in &forms {
            let given = self.given.get(&form.name);
            let unread = self.unread.iter().find(|(name, _)| *name == form.name);
            let out = out_of_bounds.iter().position(|out| out.name == form.name);
            let out = out.map(|at| out_of_bounds.swap_remove(at));
            if unread.is_none()
                && out.is_none()
                && !given.is_some_and(|given| is_too_long(given, &form.kind))
            {
                continue;
            }
            let detail = unread.and_then(|(_, error)| error.detail.clone());
            // What the call gave, or what the intent holds where another value moved the bounds.
            let value = given.unwrap_or(&form.default).clone();
            wrong.push(
                WrongArgument::unfit(form.name.clone(), value, form.kind.clone())
                    .detail(detail.or_else(|| out?.detail)),
            );
        }
        // An intent written by hand may refuse or read a name it tells nothing of, or tell of one it does not
        // read: neither is an argument it has.
        wrong.append(&mut out_of_bounds);
        let is_open = |name: &str| {
            self.names.iter().any(|open| *open == name)
                && forms.iter().any(|form| form.name == name)
        };
        let unknown = self.given.iter().filter(|(name, _)| {
            !is_open(name) && !wrong.iter().any(|told: &WrongArgument| told.name == *name)
        });
        let unknown: Vec<_> = unknown
            .map(|(name, value)| WrongArgument::unknown(name, value.clone()))
            .collect();
        wrong.extend(unknown);
        if wrong.is_empty() {
            return Ok(());
        }
        let now = now().unwrap_or_else(|filled| filled.forms);
        Err(WrongArguments::new(wrong, now))
    }
}

/// Whether `given` is a text of more characters than a form says a call may give. A text the application
/// filled in is as long as it is: no limit of a call takes an operation from a person.
fn is_too_long(given: &ArgumentValue, kind: &ArgumentKind) -> bool {
    match (given, kind) {
        (ArgumentValue::Text(text), ArgumentKind::Text { most_chars, .. }) => {
            characters(text) > *most_chars
        }
        _ => false,
    }
}

fn parsed<T: FromStr<Err: Display>>(given: Value<'_>) -> Result<T, ArgumentError> {
    match given {
        Value::Str(text) => text
            .parse()
            .map_err(|error: T::Err| ArgumentError::because(error.to_string())),
        _ => Err(ArgumentError::default()),
    }
}

/// One of the variants `names` of an enum, as `#[derive(Argument)]` says it.
#[must_use]
pub fn variants(names: &[&'static str]) -> ArgumentKind {
    ArgumentKind::Variant {
        names: names.iter().map(|&name| name.into()).collect(),
    }
}

/// The name `given` holds: the text of a call, or the variant an application lists among its choices.
#[must_use]
pub const fn name_in(given: Value<'_>) -> Option<&str> {
    match given {
        Value::Str(name) | Value::Variant { name, .. } => Some(name),
        _ => None,
    }
}
