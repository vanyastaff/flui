//! The lines of a conversation (ADR-0238 §2): what a client sends, a [`Greeting`] and then a
//! [`ClientLine`] each, and every [`ServerLine`] an app sends back.
//!
//! ```text
//! → {"hello":{"token":"…","protocol":"0.28","client":"flui-driver/0.1.0"}}   Greeting
//! ← {"hello":{"protocol":"0.28","epoch":"3k7f2m9","app":{…},…}}  ServerLine::Hello
//! → {"id":7,"epoch":"3k7f2m9","method":"element.locate","params":{…}}        Request
//! → {"cancel":7}                      the client waits for it no longer:     Cancel
//! ← {"queued":7}                      to a request that asked to be told:    ServerLine::Queued
//! ← {"id":7,"result":{…}}                                                    ServerLine::Answered
//! ← {"id":7,"error":{"code":…,"message":…,"retry":…}}                        ServerLine::Failed
//! ← {"error":{…}}                    a refusal that answers no request:      ServerLine::Failed
//! ← {"event":"window.frame","params":{…}}                                    ServerLine::Event
//! ```
//!
//! The types are generic over the parameters and the result, so each side picks its own
//! representation: a client writes a method's typed parameters, and a server reads them as its
//! JSON library's value until it knows the method. This crate names no JSON library.
//!
//! A [`ServerLine`] is told apart by its keys: `hello`, `queued`, `event`, `error` or `result`,
//! exactly one of them. A line naming none, or several, is refused with a message that says so. An
//! event line names its `event` before its `params`, as every app writes it. Keys a reader does not
//! know are ignored, so a newer app's additions read in an older client. Every line is a JSON object:
//! a line written as an array is refused, though serde's derive would read a struct from one.

use std::fmt;

use crate::error::{ErrorCode, ErrorObject, HandleKind};
use crate::events::Event;
use crate::session::{Epoch, Hello, HelloReply};

/// A request's id, chosen by the client and echoed in its answer: a number or a string.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(untagged)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[expect(
    clippy::exhaustive_enums,
    reason = "a JSON-RPC 2.0 id is a number or a string"
)]
pub enum RequestId {
    /// A number, as most clients count their requests.
    Number(u64),
    /// A string.
    Text(String),
}

impl From<u64> for RequestId {
    fn from(id: u64) -> Self {
        Self::Number(id)
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(id) => id.fmt(f),
            Self::Text(id) => id.fmt(f),
        }
    }
}

/// The first line a client sends: `{"hello": {…}}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Greeting {
    /// The client's token, protocol and name.
    pub hello: Hello,
}

impl Greeting {
    /// The line that opens a conversation with `hello`.
    #[must_use]
    pub const fn new(hello: Hello) -> Self {
        Self { hello }
    }
}

/// One request: `{"id": …, "epoch": …, "method": "group.verb", "params": …}`. Absent `params` read as
/// `P::default()`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
// The schema shows absent params read as `P::default()`.
#[cfg_attr(
    feature = "schemars",
    derive(schemars::JsonSchema),
    schemars(bound = "P: schemars::JsonSchema + Default + serde::Serialize")
)]
#[non_exhaustive]
pub struct Request<P> {
    /// Echoed in the answer.
    pub id: RequestId,
    /// The run the request is meant for, from the hello its handles came with; the app refuses a
    /// request meant for another run `stale` (ADR-0421 §5). Absent, whichever run answers; a null is no
    /// request, so a client that lost its epoch does not ask any run by mistake.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    #[cfg_attr(feature = "schemars", schemars(with = "Epoch"))]
    pub epoch: Option<Epoch>,
    /// The method's wire name.
    pub method: String,
    /// Whether the client asks to be told, by a [`ServerLine::Queued`], that the request stands in
    /// the queue of its window. A request answered at once, and one no window is asked for, is only
    /// answered; so is every request to a server that is not the app itself (`flui run`, a drive session).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub tells_queued: bool,
    /// The method's parameters. The `default` below is for the schema; the reader in
    /// `read_client` defaults absent params itself.
    #[cfg_attr(feature = "serde", serde(default))]
    pub params: P,
}

impl<P> Request<P> {
    /// Request `id`: `method` with `params`.
    #[must_use]
    pub fn new(id: impl Into<RequestId>, method: impl Into<String>, params: P) -> Self {
        Self {
            id: id.into(),
            epoch: None,
            method: method.into(),
            tells_queued: false,
            params,
        }
    }

    /// The same request, whose client asks to be [told](Self::tells_queued) that it is queued.
    #[must_use]
    pub fn telling_queued(mut self) -> Self {
        self.tells_queued = true;
        self
    }

    /// The same request, meant for run `epoch` alone.
    #[must_use]
    pub fn in_run(mut self, epoch: Epoch) -> Self {
        self.epoch = Some(epoch);
        self
    }

    /// Whether run `run` may answer the request: it names that run, or none. Every server of the
    /// conversation asks first, before it looks at the method or the parameters, since a request
    /// meant for another run holds that run's handles, which name something else here or nothing.
    ///
    /// # Errors
    ///
    /// `stale`, retry `never`, naming the run the request is meant for as a `process` handle.
    pub fn check_run(&self, run: Epoch) -> Result<(), ErrorObject> {
        match self.epoch {
            Some(meant) if meant != run => {
                let message = format!(
                    "the request is meant for run {meant} of the app, which is gone: this one's \
                     handles are its own"
                );
                let refusal = ErrorObject::new(ErrorCode::Stale, message);
                Err(refusal.handle(HandleKind::Process, meant.to_string()))
            }
            _ => Ok(()),
        }
    }
}

/// A client's withdrawal of a request it no longer waits for: `{"cancel": 7}` (ADR-0421 §4). The
/// server reads it ahead of the requests that wait, and answers the request it names, once, as one
/// that was withdrawn. An id the server does not hold, or has answered, is passed over in silence:
/// the two may have crossed.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Cancel {
    /// The request withdrawn, by the id the client gave it.
    pub cancel: RequestId,
}

impl Cancel {
    /// The withdrawal of request `id`.
    #[must_use]
    pub fn new(id: impl Into<RequestId>) -> Self {
        Self { cancel: id.into() }
    }
}

/// Every line a client sends after its [`Greeting`], told apart by its keys: one that names
/// `cancel` withdraws a request, and any other is a request. One that names both is neither.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ClientLine<P> {
    /// A request to answer.
    Request(Request<P>),
    /// A request to withdraw.
    Cancel(Cancel),
}

/// What a server reads of a line that is no [`ClientLine`]: its id, when it carries one, so the
/// refusal answers the request that broke ([`ServerLine::malformed`]). A line that is not a JSON
/// object, or whose id is neither a number nor a string, reads as no id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Unread {
    /// The id the line carries.
    pub id: Option<RequestId>,
}

/// Every line an app sends, generic over a result's representation `R`.
///
/// Read by its keys (see the [module docs](self)), not by trying each shape in turn: a result
/// whose representation would also read an error, or nothing at all, is still an answer only
/// when the line names `result`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(untagged))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum ServerLine<R> {
    /// The answer to the client's hello: `{"hello": {…}}`.
    Hello {
        /// The protocol the app speaks on this connection, the app and what it can do.
        hello: Box<HelloReply>,
    },
    /// A request that [asked to be told](Request::tells_queued) stands in its window's queue:
    /// `{"queued": 7}`. The window takes it before whatever any client asks of that window once this
    /// line was read. Nothing is said of the app's other windows, each of which has a queue of its
    /// own. The answer follows.
    Queued {
        /// The request.
        queued: RequestId,
    },
    /// An event a subscription selected: `{"event": "window.frame", "params": {…}}`.
    Event(Event),
    /// A request that failed, or a refusal that answers none: `{"id": …, "error": {…}}`.
    Failed {
        /// The request it answers; absent for a line that answers none, such as a `version`
        /// refusal of the hello or a line that was not a request.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        id: Option<RequestId>,
        /// What went wrong.
        error: ErrorObject,
    },
    /// A request's result: `{"id": …, "result": …}`.
    Answered {
        /// The request it answers.
        id: RequestId,
        /// The method's output.
        result: R,
    },
}

impl<R> ServerLine<R> {
    /// The answer to the hello.
    #[must_use]
    pub fn hello(reply: HelloReply) -> Self {
        Self::Hello {
            hello: Box::new(reply),
        }
    }

    /// The answer to request `id`: its result, or the error it failed with.
    #[must_use]
    pub fn answer(id: RequestId, outcome: Result<R, ErrorObject>) -> Self {
        match outcome {
            Ok(result) => Self::Answered { id, result },
            Err(error) => Self::Failed {
                id: Some(id),
                error,
            },
        }
    }

    /// A refusal that answers no request.
    #[must_use]
    pub fn refusal(error: ErrorObject) -> Self {
        Self::Failed { id: None, error }
    }

    /// The refusal of a line that is not a request: the answer to `id` when the line carries one
    /// ([`Unread`]), so a client that sent a broken request is not left waiting for it, and a
    /// refusal that answers no request otherwise. Every server of the conversation refuses with
    /// it.
    #[must_use]
    pub fn malformed(id: Option<RequestId>) -> Self {
        let invalid = |message: &str| ErrorObject::new(ErrorCode::InvalidArgument, message);
        match id {
            Some(id) => Self::answer(
                id,
                Err(invalid(
                    "a request is a JSON object with an id, a method, its params, and the epoch of \
                     the hello its handles came with where it names one",
                )),
            ),
            None => Self::refusal(invalid(
                "a request is a JSON object that carries an id: a number or a string",
            )),
        }
    }

    /// The request this line answers, if it answers one.
    #[must_use]
    pub fn id(&self) -> Option<&RequestId> {
        match self {
            Self::Failed { id, .. } => id.as_ref(),
            Self::Answered { id, .. } => Some(id),
            Self::Hello { .. } | Self::Queued { .. } | Self::Event(_) => None,
        }
    }
}

#[cfg(feature = "serde")]
mod read {
    //! Reading a [`ServerLine`] by its keys.

    use std::fmt;
    use std::marker::PhantomData;

    use serde::Deserialize as _;
    use serde::de::{
        self, DeserializeSeed, Deserializer, IgnoredAny, IntoDeserializer, MapAccess, Visitor,
    };

    use super::{RequestId, ServerLine};
    use crate::error::ErrorObject;
    use crate::events::Event;
    use crate::session::HelloReply;

    /// The keys a server line can carry; any other is ignored.
    #[derive(serde::Deserialize)]
    #[serde(field_identifier, rename_all = "snake_case")]
    enum Key {
        Hello,
        Queued,
        Id,
        Error,
        Result,
        Event,
        Params,
        #[serde(other)]
        Other,
    }

    impl<'de, R: serde::Deserialize<'de>> serde::Deserialize<'de> for ServerLine<R> {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            deserializer.deserialize_map(LineVisitor(PhantomData))
        }
    }

    struct LineVisitor<R>(PhantomData<R>);

    impl<'de, R: serde::Deserialize<'de>> Visitor<'de> for LineVisitor<R> {
        type Value = ServerLine<R>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(
                "a server line: an object naming `hello`, `queued`, `event`, `error` or `result`",
            )
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut hello: Option<HelloReply> = None;
            let mut queued: Option<RequestId> = None;
            let mut id: Option<Option<RequestId>> = None;
            let mut error: Option<ErrorObject> = None;
            let mut result: Option<R> = None;
            let mut kind: Option<String> = None;
            let mut event: Option<Event> = None;
            while let Some(key) = map.next_key::<Key>()? {
                match key {
                    Key::Hello => once(&mut hello, "hello", map.next_value()?)?,
                    Key::Queued => once(&mut queued, "queued", map.next_value()?)?,
                    Key::Id => once(&mut id, "id", map.next_value()?)?,
                    Key::Error => once(&mut error, "error", map.next_value()?)?,
                    Key::Result => once(&mut result, "result", map.next_value()?)?,
                    Key::Event => once(&mut kind, "event", map.next_value()?)?,
                    Key::Params => {
                        let Some(kind) = kind.as_deref() else {
                            return Err(de::Error::custom(
                                "an event line names its `event` before its `params`",
                            ));
                        };
                        let read = map.next_value_seed(EventSeed { kind })?;
                        once(&mut event, "params", read)?;
                    }
                    Key::Other => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            let named = [
                hello.is_some(),
                queued.is_some(),
                kind.is_some(),
                error.is_some(),
                result.is_some(),
            ]
            .into_iter()
            .filter(|named| *named)
            .count();
            if named > 1 {
                return Err(de::Error::custom(
                    "a server line names one of `hello`, `queued`, `event`, `error` and `result`; \
                     this one names several",
                ));
            }
            if let Some(hello) = hello {
                return Ok(ServerLine::hello(hello));
            }
            if let Some(queued) = queued {
                return Ok(ServerLine::Queued { queued });
            }
            if kind.is_some() {
                // Every event carries params.
                return event
                    .map(ServerLine::Event)
                    .ok_or_else(|| de::Error::missing_field("params"));
            }
            if let Some(error) = error {
                return Ok(ServerLine::Failed {
                    id: id.flatten(),
                    error,
                });
            }
            if let Some(result) = result {
                let id = id.flatten().ok_or_else(|| de::Error::missing_field("id"))?;
                return Ok(ServerLine::Answered { id, result });
            }
            Err(de::Error::custom(
                "a server line names one of `hello`, `queued`, `event`, `error` and `result`; \
                 this one names none",
            ))
        }
    }

    pub(super) fn once<T, E: de::Error>(
        slot: &mut Option<T>,
        key: &'static str,
        value: T,
    ) -> Result<(), E> {
        if slot.is_some() {
            return Err(E::duplicate_field(key));
        }
        *slot = Some(value);
        Ok(())
    }

    /// Reads an event's `params` once its kind is known, through [`Event`]'s own reader.
    struct EventSeed<'a> {
        kind: &'a str,
    }

    impl<'de> DeserializeSeed<'de> for EventSeed<'_> {
        type Value = Event;

        fn deserialize<D: Deserializer<'de>>(self, params: D) -> Result<Event, D::Error> {
            Event::deserialize(TaggedEvent {
                kind: self.kind,
                params,
            })
        }
    }

    /// `{"event": kind, "params": …}` rebuilt for [`Event`]'s reader, the params read straight
    /// from the line's own deserializer.
    struct TaggedEvent<'a, P> {
        kind: &'a str,
        params: P,
    }

    impl<'de, P: Deserializer<'de>> Deserializer<'de> for TaggedEvent<'_, P> {
        type Error = P::Error;

        fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            visitor.visit_map(TaggedEntries {
                kind: self.kind,
                params: Some(self.params),
                next: Entry::Kind,
            })
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
            byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map struct
            enum identifier ignored_any
        }
    }

    /// Which entry of the rebuilt map comes next.
    enum Entry {
        Kind,
        KindValue,
        Params,
        ParamsValue,
        Done,
    }

    struct TaggedEntries<'a, P> {
        kind: &'a str,
        params: Option<P>,
        next: Entry,
    }

    impl<'de, P: Deserializer<'de>> MapAccess<'de> for TaggedEntries<'_, P> {
        type Error = P::Error;

        fn next_key_seed<K: DeserializeSeed<'de>>(
            &mut self,
            seed: K,
        ) -> Result<Option<K::Value>, Self::Error> {
            let (key, next) = match self.next {
                Entry::Kind => ("event", Entry::KindValue),
                Entry::Params => ("params", Entry::ParamsValue),
                Entry::KindValue | Entry::ParamsValue | Entry::Done => return Ok(None),
            };
            self.next = next;
            seed.deserialize(key.into_deserializer()).map(Some)
        }

        fn next_value_seed<V: DeserializeSeed<'de>>(
            &mut self,
            seed: V,
        ) -> Result<V::Value, Self::Error> {
            match self.next {
                Entry::KindValue => {
                    self.next = Entry::Params;
                    seed.deserialize(self.kind.into_deserializer())
                }
                Entry::ParamsValue => {
                    self.next = Entry::Done;
                    let params = self
                        .params
                        .take()
                        .ok_or_else(|| de::Error::custom("an event's params are read once"))?;
                    seed.deserialize(params)
                }
                Entry::Kind | Entry::Params | Entry::Done => {
                    Err(de::Error::custom("a value is read after its key"))
                }
            }
        }
    }
}

#[cfg(feature = "serde")]
mod read_client {
    //! Reading a client's lines, a [`Greeting`], a [`ClientLine`] and the [`Unread`] id of a line
    //! that is neither, from a JSON object alone. serde's derive also reads a struct from an
    //! array of its fields in order, so `[6, "m"]` would read as request 6; no line of the
    //! protocol is an array, and a reader that takes one answers an id the client never named.
    //! What a line holds (a `Hello`, a request's params) is read by its own type's reader.

    use std::fmt;
    use std::marker::PhantomData;

    use serde::de::{self, Deserializer, IgnoredAny, MapAccess, Visitor};

    use super::read::once;
    use super::{Cancel, ClientLine, Greeting, Request, RequestId, Unread};
    use crate::session::{Epoch, Hello};

    /// The keys a client line can carry; any other is skipped unread.
    #[derive(serde::Deserialize)]
    #[serde(field_identifier, rename_all = "snake_case")]
    enum Key {
        Hello,
        Id,
        Epoch,
        Method,
        TellsQueued,
        Params,
        Cancel,
        #[serde(other)]
        Other,
    }

    impl<'de> serde::Deserialize<'de> for Greeting {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            deserializer.deserialize_map(GreetingVisitor)
        }
    }

    struct GreetingVisitor;

    impl<'de> Visitor<'de> for GreetingVisitor {
        type Value = Greeting;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a greeting: an object naming `hello`")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Greeting, A::Error> {
            let mut hello: Option<Hello> = None;
            while let Some(key) = map.next_key::<Key>()? {
                match key {
                    Key::Hello => once(&mut hello, "hello", map.next_value::<Hello>()?)?,
                    Key::Id
                    | Key::Epoch
                    | Key::Method
                    | Key::TellsQueued
                    | Key::Params
                    | Key::Cancel
                    | Key::Other => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            hello
                .map(Greeting::new)
                .ok_or_else(|| de::Error::missing_field("hello"))
        }
    }

    impl<'de, P: serde::Deserialize<'de> + Default> serde::Deserialize<'de> for Request<P> {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let expected = "a request: an object naming `id`, `method` and its `params`";
            deserializer
                .deserialize_map(FieldsVisitor::expecting(expected))?
                .into_request()
        }
    }

    impl<'de> serde::Deserialize<'de> for Cancel {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let expected = "the withdrawal of a request: an object naming `cancel`";
            deserializer
                .deserialize_map(FieldsVisitor::<IgnoredAny>::expecting(expected))?
                .cancel
                .map(Self::new)
                .ok_or_else(|| de::Error::missing_field("cancel"))
        }
    }

    impl<'de, P: serde::Deserialize<'de> + Default> serde::Deserialize<'de> for ClientLine<P> {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let expected = "a client line: a request, or an object naming `cancel`";
            let mut fields = deserializer.deserialize_map(FieldsVisitor::expecting(expected))?;
            match fields.cancel.take() {
                None => fields.into_request().map(Self::Request),
                Some(_) if fields.method.is_some() => Err(de::Error::custom(
                    "a client line names `method` or `cancel`; this one names both",
                )),
                Some(id) => Ok(Self::Cancel(Cancel::new(id))),
            }
        }
    }

    /// What a client line after the hello holds.
    struct Fields<P> {
        id: Option<RequestId>,
        epoch: Option<Epoch>,
        method: Option<String>,
        tells_queued: Option<bool>,
        params: Option<P>,
        cancel: Option<RequestId>,
    }

    impl<P: Default> Fields<P> {
        fn into_request<E: de::Error>(self) -> Result<Request<P>, E> {
            Ok(Request {
                id: self.id.ok_or_else(|| E::missing_field("id"))?,
                epoch: self.epoch,
                method: self.method.ok_or_else(|| E::missing_field("method"))?,
                tells_queued: self.tells_queued.unwrap_or_default(),
                params: self.params.unwrap_or_default(),
            })
        }
    }

    struct FieldsVisitor<P> {
        expected: &'static str,
        params: PhantomData<P>,
    }

    impl<P> FieldsVisitor<P> {
        fn expecting(expected: &'static str) -> Self {
            Self {
                expected,
                params: PhantomData,
            }
        }
    }

    impl<'de, P: serde::Deserialize<'de>> Visitor<'de> for FieldsVisitor<P> {
        type Value = Fields<P>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(self.expected)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Fields<P>, A::Error> {
            let mut fields = Fields {
                id: None,
                epoch: None,
                method: None,
                tells_queued: None,
                params: None,
                cancel: None,
            };
            while let Some(key) = map.next_key::<Key>()? {
                match key {
                    Key::Id => once(&mut fields.id, "id", map.next_value()?)?,
                    Key::Epoch => once(&mut fields.epoch, "epoch", map.next_value()?)?,
                    Key::Method => once(&mut fields.method, "method", map.next_value()?)?,
                    Key::TellsQueued => {
                        once(&mut fields.tells_queued, "tells_queued", map.next_value()?)?;
                    }
                    Key::Params => once(&mut fields.params, "params", map.next_value()?)?,
                    Key::Cancel => once(&mut fields.cancel, "cancel", map.next_value()?)?,
                    Key::Hello | Key::Other => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            Ok(fields)
        }
    }

    impl<'de> serde::Deserialize<'de> for Unread {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            deserializer.deserialize_map(UnreadVisitor)
        }
    }

    struct UnreadVisitor;

    impl<'de> Visitor<'de> for UnreadVisitor {
        type Value = Unread;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Unread, A::Error> {
            // A `null` id names no request, as an absent one does.
            let mut id: Option<Option<RequestId>> = None;
            while let Some(key) = map.next_key::<Key>()? {
                match key {
                    Key::Id => once(&mut id, "id", map.next_value::<Option<RequestId>>()?)?,
                    Key::Hello
                    | Key::Epoch
                    | Key::Method
                    | Key::TellsQueued
                    | Key::Params
                    | Key::Cancel
                    | Key::Other => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            Ok(Unread { id: id.flatten() })
        }
    }
}
