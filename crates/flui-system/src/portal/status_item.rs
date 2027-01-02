//! A status icon as `org.kde.StatusNotifierItem`, with its menu as
//! `com.canonical.dbusmenu`: KDE Plasma's, and GNOME's with the AppIndicator
//! extension.
//!
//! The application serves both, and a watcher the desktop runs
//! (`org.kde.StatusNotifierWatcher`) tells the panels of it. Each icon has a
//! connection of its own: a watcher takes an icon away as the connection that
//! registered it ends, and has no other way to be told.
//!
//! The icon is registered again with each watcher that comes, and answers every
//! call from the drawing it holds, so no panel waits for the application.

mod tree;

use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::IconImage;
use flui_platform::capability::ForwardToken;
use flui_platform::menu::MenuEntryId;
use futures_util::StreamExt as _;
use futures_util::future::{Either, select};
use zbus::message::{Flags, Type};
use zbus::{MatchRule, MessageStream, ObjectPath, OwnedVariant, Variant};

use super::{AppName, Bus, DismissOnDrop, Dismissal, Portal, Vardict, lock};
use crate::status_icon::{
    Presence, StatusArea, StatusDrawing, StatusError, StatusFeed, StatusHold, StatusIconId,
};
use tree::Change;

const ITEM: &str = "org.kde.StatusNotifierItem";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const MENU_PATH: &str = "/StatusNotifierItem/Menu";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const PEER: &str = "org.freedesktop.DBus.Peer";

/// The sides a panel is offered, in pixels: a small one at one, one and a half and
/// two times the scale, and what a large one shows.
const SIDES: [u16; 5] = [22, 24, 32, 44, 64];

/// [`StatusArea`] over the session bus.
pub(crate) struct StatusNotifier {
    portal: Rc<Portal>,
    app: Option<AppName>,
}

impl StatusNotifier {
    pub(crate) fn new(portal: Rc<Portal>, app: Option<AppName>) -> Self {
        Self { portal, app }
    }
}

impl StatusArea for StatusNotifier {
    fn show(
        &self,
        id: &StatusIconId,
        drawing: StatusDrawing,
        feed: StatusFeed,
    ) -> Result<Box<dyn StatusHold>, StatusError> {
        if self.portal.start().is_err() {
            // No thread to reach a bus from, so no area either.
            feed.presence(Presence::Absent);
            return Ok(Box::new(Nowhere));
        }
        let pending_drawing = Arc::new(PendingDrawing {
            next: CrossThreadMutex::new(None),
            changed: zruntime::sync::Event::new(),
        });
        let (gone, dismissal) = Dismissal::pair();
        let name = match &self.app {
            Some(app) => format!("{}.{}", app.as_str(), id.as_str()),
            None => id.as_str().to_owned(),
        };
        let item = Item {
            name,
            drawing,
            revision: 1,
            shade: Shade::for_desktop(std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref()),
            token: None,
            feed,
        };
        let next = Arc::clone(&pending_drawing);
        self.portal.spawn(move |bus| async move {
            let serving = std::pin::pin!(item.serve(&bus, &next));
            let retired = std::pin::pin!(select(
                Box::pin(dismissal.dismissed()),
                Box::pin(bus.retired())
            ));
            // The connection ends with either, and the icon with it.
            select(serving, retired).await;
        });
        Ok(Box::new(Hold {
            pending_drawing,
            _gone: gone,
        }))
    }
}

/// An icon of a process that has no thread for one.
struct Nowhere;

impl StatusHold for Nowhere {
    fn update(&self, _drawing: StatusDrawing) {}
}

/// The newest drawing the item's task has not taken yet.
struct PendingDrawing {
    next: CrossThreadMutex<Option<StatusDrawing>>,
    changed: zruntime::sync::Event,
}

struct Hold {
    pending_drawing: Arc<PendingDrawing>,
    /// Ends the item's task.
    _gone: DismissOnDrop,
}

impl StatusHold for Hold {
    fn update(&self, drawing: StatusDrawing) {
        let before = lock(&self.pending_drawing.next).replace(drawing);
        drop(before);
        self.pending_drawing.changed.notify(1);
    }
}

/// The colour a stencil is filled with, which stands out from the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shade {
    /// The panel is dark whatever the scheme, as GNOME's is.
    is_fixed: bool,
    is_light: bool,
}

impl Shade {
    fn for_desktop(desktop: Option<&str>) -> Self {
        let is_gnome = desktop.is_some_and(|names| names.split(':').any(|name| name == "GNOME"));
        Self {
            is_fixed: is_gnome,
            is_light: is_gnome,
        }
    }

    fn rgb(self) -> [u8; 3] {
        if self.is_light {
            [0xff; 3]
        } else {
            // Breeze's text on a light panel.
            [0x23, 0x26, 0x29]
        }
    }
}

/// The icon as the bus sees it.
struct Item {
    name: String,
    drawing: StatusDrawing,
    /// The layout's number: a panel drops what it read of an older one.
    revision: u32,
    shade: Shade,
    /// What the panel gave for the press it tells of next.
    token: Option<String>,
    feed: StatusFeed,
}

/// What the item's task wakes up to.
enum TaskWake {
    Message(Option<zbus::Result<zbus::Message>>),
    Answered(BusReply),
    Changed,
}

/// What somebody else on the bus was asked. The task answers calls meanwhile: a
/// watcher may look at the icon before it says that it took it.
enum BusReply {
    /// Whether a panel shows the icon, by the watcher with this name.
    Watcher(Option<String>, Presence),
    /// Whether the user prefers dark colours.
    PrefersDark(bool),
}

/// Who keeps the icons of the desktop, and what the item's task waits to hear.
struct Desktop {
    connection: zbus::Connection,
    /// The watcher that took the icon last.
    watcher: Option<String>,
    icon: Question<Ask>,
    scheme: Question<()>,
}

/// What a watcher is asked. Telling it of the icon asks for its panel as well.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Ask {
    /// Whether a panel shows its icons.
    Presence,
    /// To take the icon.
    Register,
}

/// A question to somebody else on the bus, one at a time: any program can send the
/// signal that raises one, as often as it likes.
struct Question<T> {
    out: Option<Pin<Box<dyn Future<Output = BusReply> + Send>>>,
    /// What to ask once the answer is there.
    next: Option<T>,
}

impl<T: Ord> Question<T> {
    fn new() -> Self {
        Self {
            out: None,
            next: None,
        }
    }

    /// Ask `what` with `send`, or once the question that is out is answered.
    fn ask<F>(&mut self, what: T, send: impl FnOnce(T) -> F)
    where
        F: Future<Output = BusReply> + Send + 'static,
    {
        if self.out.is_some() {
            self.next = self.next.take().max(Some(what));
        } else {
            self.out = Some(Box::pin(send(what)));
        }
    }

    /// The answer to the question that is out; never, where none is. Nothing is
    /// lost where this is dropped before.
    async fn answer(&mut self) -> BusReply {
        let Some(out) = &mut self.out else {
            return std::future::pending().await;
        };
        let bus_reply = out.await;
        self.out = None;
        bus_reply
    }
}

impl Desktop {
    fn new(connection: zbus::Connection) -> Self {
        Self {
            connection,
            watcher: None,
            icon: Question::new(),
            scheme: Question::new(),
        }
    }

    fn ask(&mut self, what: Ask) {
        let connection = self.connection.clone();
        let watcher = self.watcher.clone();
        self.icon.ask(what, |what| async move {
            match what {
                Ask::Presence => read_presence(connection, watcher).await,
                Ask::Register => register(connection).await,
            }
        });
    }

    fn ask_scheme(&mut self) {
        let connection = self.connection.clone();
        self.scheme.ask((), |()| read_scheme(connection));
    }

    /// The watcher went, or gave way to another. What it was asked is not waited for:
    /// one that hangs would keep the icon from the next.
    fn lost(&mut self) {
        self.watcher = None;
        self.icon = Question::new();
    }

    /// The answer to one of the questions that are out. What came up meanwhile is
    /// asked next.
    async fn answer(&mut self) -> BusReply {
        let bus_reply = {
            let icon = std::pin::pin!(self.icon.answer());
            let scheme = std::pin::pin!(self.scheme.answer());
            select(icon, scheme).await.factor_first().0
        };
        match &bus_reply {
            BusReply::Watcher(watcher, _) => {
                self.watcher.clone_from(watcher);
                if let Some(what) = self.icon.next.take() {
                    self.ask(what);
                }
            }
            BusReply::PrefersDark(_) => {
                if self.scheme.next.take().is_some() {
                    self.ask_scheme();
                }
            }
        }
        bus_reply
    }
}

impl Item {
    /// Serve the icon until its connection ends.
    async fn serve(mut self, bus: &Bus, pending_drawing: &PendingDrawing) {
        if let Err(error) = self.serve_on(bus, pending_drawing).await {
            tracing::debug!(%error, "a status icon has no session bus");
        }
        self.feed.presence(Presence::Absent);
    }

    async fn serve_on(&mut self, bus: &Bus, pending_drawing: &PendingDrawing) -> zbus::Result<()> {
        let connection = bus.connect_alone().await?;
        // Listening before the watcher is asked: a panel calls the moment it hears
        // of the icon.
        let mut messages = MessageStream::from(&connection);
        let bus_proxy = zbus::fdo::DBusProxy::new(&connection).await?;
        for rule in [
            MatchRule::builder()
                .msg_type(Type::Signal)
                .sender("org.freedesktop.DBus")
                .member("NameOwnerChanged")
                .arg(0, WATCHER)
                .build()?,
            MatchRule::builder()
                .msg_type(Type::Signal)
                .interface(WATCHER)
                .path(WATCHER_PATH)
                .build()?,
            MatchRule::builder()
                .msg_type(Type::Signal)
                .interface("org.freedesktop.portal.Settings")
                .member("SettingChanged")
                .arg(0, "org.freedesktop.appearance")
                .build()?,
        ] {
            bus_proxy.add_match_rule(rule).await?;
        }
        let mut desktop = Desktop::new(connection.clone());
        if !self.shade.is_fixed {
            desktop.ask_scheme();
        }
        desktop.ask(Ask::Register);
        loop {
            let changed = pending_drawing.changed.listen();
            let next = lock(&pending_drawing.next).take();
            if let Some(drawing) = next {
                self.redraw(&connection, drawing).await?;
            }
            let task_wake = {
                let message = std::pin::pin!(messages.next());
                let bus_reply = std::pin::pin!(desktop.answer());
                match select(message, select(bus_reply, changed)).await {
                    Either::Left((message, _)) => TaskWake::Message(message),
                    Either::Right((Either::Left((bus_reply, _)), _)) => {
                        TaskWake::Answered(bus_reply)
                    }
                    Either::Right((Either::Right(_), _)) => TaskWake::Changed,
                }
            };
            match task_wake {
                TaskWake::Changed => {}
                TaskWake::Answered(BusReply::Watcher(_, presence)) => self.feed.presence(presence),
                TaskWake::Answered(BusReply::PrefersDark(is_dark)) => {
                    let before = std::mem::replace(&mut self.shade.is_light, is_dark);
                    if before != is_dark && self.drawing.picture.is_stencil() {
                        self.tell(&connection, "NewIcon").await?;
                    }
                }
                TaskWake::Message(None) => return Ok(()),
                TaskWake::Message(Some(Err(error))) => {
                    tracing::debug!(%error, "an unreadable message to a status icon");
                }
                TaskWake::Message(Some(Ok(message))) => match message.message_type() {
                    Type::MethodCall => self.answer(&connection, &message).await,
                    Type::Signal => self.hear(&message, &mut desktop),
                    Type::MethodReturn | Type::Error => {}
                },
            }
        }
    }

    /// A signal: the watcher came or went, a panel did, or the user turned the
    /// colours round.
    fn hear(&self, message: &zbus::Message, desktop: &mut Desktop) {
        let header = message.header();
        let sender = header.sender().map(zbus::names::UniqueName::as_str);
        match header.member().map_or("", |member| member.as_str()) {
            "NameOwnerChanged" if sender == Some("org.freedesktop.DBus") => {
                let body = message.body();
                match body.deserialize::<(&str, &str, &str)>() {
                    Ok((WATCHER, _, "")) => {
                        desktop.lost();
                        self.feed.presence(Presence::Absent);
                    }
                    Ok((WATCHER, _, owner)) if desktop.watcher.as_deref() != Some(owner) => {
                        desktop.lost();
                        desktop.ask(Ask::Register);
                    }
                    _ => {}
                }
            }
            "StatusNotifierHostRegistered" | "StatusNotifierHostUnregistered"
                if desktop.watcher.is_none() =>
            {
                // The icon is on its way to the watcher, whose answer about its
                // panel may be older than this. A watcher takes an icon it has.
                desktop.ask(Ask::Register);
            }
            "StatusNotifierHostRegistered" | "StatusNotifierHostUnregistered"
                if sender == desktop.watcher.as_deref() =>
            {
                desktop.ask(Ask::Presence);
            }
            "SettingChanged" if !self.shade.is_fixed => {
                desktop.ask_scheme();
            }
            _ => {}
        }
    }

    /// Take `drawing`, and tell the panels what is another now.
    async fn redraw(
        &mut self,
        connection: &zbus::Connection,
        drawing: StatusDrawing,
    ) -> zbus::Result<()> {
        let before = std::mem::replace(&mut self.drawing, drawing);
        match Change::between(&before.menu, &self.drawing.menu) {
            Change::None => {}
            Change::Properties(changed) => {
                let gone: Vec<(i32, Vec<&str>)> = Vec::new();
                connection
                    .emit_signal(
                        None::<&str>,
                        MENU_PATH,
                        MENU,
                        "ItemsPropertiesUpdated",
                        &(changed, gone),
                    )
                    .await?;
            }
            Change::Layout => {
                self.revision = self.revision.checked_add(1).unwrap_or(1);
                connection
                    .emit_signal(
                        None::<&str>,
                        MENU_PATH,
                        MENU,
                        "LayoutUpdated",
                        &(self.revision, tree::ROOT),
                    )
                    .await?;
            }
        }
        if before.picture != self.drawing.picture {
            self.tell(connection, "NewIcon").await?;
        }
        let has_press = |drawing: &StatusDrawing| drawing.menu.default_command().is_some();
        if before.text != self.drawing.text || has_press(&before) != has_press(&self.drawing) {
            self.tell(connection, "NewTitle").await?;
            self.tell(connection, "NewToolTip").await?;
        }
        Ok(())
    }

    async fn tell(&self, connection: &zbus::Connection, signal: &str) -> zbus::Result<()> {
        connection
            .emit_signal(None::<&str>, ITEM_PATH, ITEM, signal, &())
            .await
    }

    /// Answer `call`, whoever on the bus made it.
    async fn answer(&mut self, connection: &zbus::Connection, call: &zbus::Message) {
        let header = call.header();
        let answered = self.answered(call);
        if header.primary().flags().contains(Flags::NO_REPLY_EXPECTED) {
            return;
        }
        let sent = match answered {
            Ok(answer) => answer.reply(connection, &header).await,
            Err(refused) => connection.reply_dbus_error(&header, refused).await,
        };
        if let Err(error) = sent {
            tracing::debug!(%error, "a panel was not answered: it left");
        }
    }

    fn answered(&mut self, call: &zbus::Message) -> zbus::fdo::Result<Answer> {
        use zbus::fdo::Error;

        let header = call.header();
        let path = header.path().map_or("", ObjectPath::as_str);
        let member = header.member().map_or("", |member| member.as_str());
        let interface = header.interface().map(zbus::names::InterfaceName::as_str);
        if interface == Some(PEER) && member == "Ping" {
            return Ok(Answer::Nothing);
        }
        let served = match path {
            ITEM_PATH => ITEM,
            MENU_PATH => MENU,
            _ => return Err(Error::UnknownObject(format!("no object at {path:?}"))),
        };
        match interface {
            Some(PROPERTIES) => self.answered_property(served, member, call),
            Some(interface) if interface != served => Err(Error::UnknownInterface(format!(
                "{interface:?} is not served at {path}"
            ))),
            _ if served == ITEM => self.answered_item(member, call),
            _ => self.answered_menu(member, call),
        }
    }

    fn answered_property(
        &self,
        served: &str,
        member: &str,
        call: &zbus::Message,
    ) -> zbus::fdo::Result<Answer> {
        use zbus::fdo::Error;

        let every = |interface: &str| {
            if interface == served {
                Ok(self.properties(served))
            } else {
                Err(Error::UnknownInterface(format!(
                    "{interface:?} is not served here"
                )))
            }
        };
        let body = call.body();
        match member {
            "Get" => {
                let (interface, name) = body.deserialize::<(&str, &str)>().map_err(invalid)?;
                let property = every(interface)?.remove(name);
                property.map(Answer::Variant).ok_or_else(|| {
                    Error::UnknownProperty(format!("{interface} has no property {name:?}"))
                })
            }
            "GetAll" => {
                let interface = body.deserialize::<&str>().map_err(invalid)?;
                every(interface).map(Answer::Properties)
            }
            "Set" => Err(Error::PropertyReadOnly(format!(
                "{served} has no property that is written"
            ))),
            _ => Err(unknown(PROPERTIES, member)),
        }
    }

    fn properties(&self, served: &str) -> Vardict<&'static str, Variant<'static>> {
        if served == MENU {
            return Vardict::from([
                ("Version", Variant::from(3_u32)),
                ("Status", Variant::from("normal")),
                ("TextDirection", Variant::from("ltr")),
                ("IconThemePath", Variant::from(Vec::<String>::new())),
            ]);
        }
        let text = &*self.drawing.text;
        let no_pixmap = Vec::<Pixmap>::new();
        Vardict::from([
            ("Category", Variant::from("ApplicationStatus")),
            ("Id", Variant::from(self.name.clone())),
            ("Title", Variant::from(text.to_owned())),
            ("Status", Variant::from("Active")),
            ("WindowId", Variant::from(0_i32)),
            ("IconName", Variant::from("")),
            ("IconPixmap", Variant::from(self.pixmaps())),
            ("OverlayIconName", Variant::from("")),
            ("OverlayIconPixmap", Variant::from(no_pixmap.clone())),
            ("AttentionIconName", Variant::from("")),
            ("AttentionIconPixmap", Variant::from(no_pixmap.clone())),
            ("AttentionMovieName", Variant::from("")),
            (
                "ToolTip",
                Variant::from((
                    String::new(),
                    no_pixmap,
                    // Plasma reads markup in the line below it, not in this one.
                    text.to_owned(),
                    String::new(),
                )),
            ),
            (
                "ItemIsMenu",
                Variant::from(self.drawing.menu.default_command().is_none()),
            ),
            (
                "Menu",
                Variant::from(ObjectPath::from_static_str_unchecked(MENU_PATH)),
            ),
        ])
    }

    /// The picture in each of [`SIDES`] it reaches, one of each size, as the bus
    /// writes a pixel: alpha, red, green, blue.
    fn pixmaps(&self) -> Vec<Pixmap> {
        let picture = &self.drawing.picture;
        let shade = picture.is_stencil().then(|| self.shade.rgb());
        // A small picture answers for each larger side with itself.
        let mut images: Vec<_> = SIDES.map(|side| picture.icon().at_side(side)).into();
        images.dedup_by_key(|image| image.side());
        let pixmap = |image: IconImage| {
            let (pixels, _) = image.rgba().as_chunks::<4>();
            let argb = pixels.iter().flat_map(|&[red, green, blue, alpha]| {
                let [red, green, blue] = shade.unwrap_or([red, green, blue]);
                [alpha, red, green, blue]
            });
            let side = i32::from(image.side());
            (side, side, argb.collect())
        };
        images.into_iter().map(pixmap).collect()
    }

    fn answered_item(&mut self, member: &str, call: &zbus::Message) -> zbus::fdo::Result<Answer> {
        match member {
            "Activate" => {
                if let Some(id) = self.drawing.menu.default_command() {
                    let token = self.token.take().map(ForwardToken::Activation);
                    self.feed.chosen(id, token);
                }
                Ok(Answer::Nothing)
            }
            "ProvideXdgActivationToken" => {
                let token = call.body().deserialize::<String>().map_err(invalid)?;
                self.token = (!token.is_empty() && token.len() <= MAX_TOKEN).then_some(token);
                Ok(Answer::Nothing)
            }
            // The panel draws the menu itself, and the others ask for what the
            // icon does not offer.
            "ContextMenu" | "SecondaryActivate" | "Scroll" => Ok(Answer::Nothing),
            _ => Err(unknown(ITEM, member)),
        }
    }

    fn answered_menu(&mut self, member: &str, call: &zbus::Message) -> zbus::fdo::Result<Answer> {
        use zbus::fdo::Error;

        let menu = &self.drawing.menu;
        let body = call.body();
        match member {
            "GetLayout" => {
                let (parent, depth, names) = body
                    .deserialize::<(i32, i32, Vec<String>)>()
                    .map_err(invalid)?;
                tree::layout(menu, parent, depth, &names)
                    .map(|layout| Answer::Layout(self.revision, layout))
                    .ok_or_else(|| Error::InvalidArgs(format!("no entry {parent}")))
            }
            "GetGroupProperties" => {
                let (ids, names) = body
                    .deserialize::<(Vec<i32>, Vec<String>)>()
                    .map_err(invalid)?;
                Ok(Answer::Group(tree::group(menu, &ids, &names)))
            }
            "GetProperty" => {
                let (id, name) = body.deserialize::<(i32, String)>().map_err(invalid)?;
                let entry = tree::layout(menu, id, 0, std::slice::from_ref(&name));
                entry
                    .and_then(|(_, mut says, _)| says.remove(name.as_str()))
                    .map(Answer::Variant)
                    .ok_or_else(|| Error::InvalidArgs(format!("entry {id} has no {name:?}")))
            }
            "Event" => {
                let (id, event, _, time) = body
                    .deserialize::<(i32, &str, Variant<'_>, u32)>()
                    .map_err(invalid)?;
                self.event(id, event, time);
                Ok(Answer::Nothing)
            }
            "EventGroup" => {
                let events = body
                    .deserialize::<Vec<(i32, &str, Variant<'_>, u32)>>()
                    .map_err(invalid)?;
                for (id, event, _, time) in events {
                    self.event(id, event, time);
                }
                Ok(Answer::Ids(Vec::new()))
            }
            // Nothing waits to be shown: a change is told as it is made.
            "AboutToShow" => Ok(Answer::Bool(false)),
            "AboutToShowGroup" => Ok(Answer::IdPair(Vec::new(), Vec::new())),
            _ => Err(unknown(MENU, member)),
        }
    }

    /// What the user did to the entry `id`, which the panel may show in a layout
    /// older than the newest. Only `clicked` is a choice: several panels say
    /// `closed` before it.
    fn event(&mut self, id: i32, event: &str, time: u32) {
        if event != "clicked" {
            return;
        }
        let Some(id) = MenuEntryId::from_system(id.into()) else {
            return;
        };
        let token = match self.token.take() {
            Some(token) => Some(ForwardToken::Activation(token)),
            // A panel that knows no time says 0.
            None => (time != 0).then_some(ForwardToken::X11Time(time)),
        };
        self.feed.chosen(id, token);
    }
}

/// The longest activation token taken; compositors make them of some thirty bytes.
const MAX_TOKEN: usize = 1024;

/// One picture of an icon: its width, its height and its pixels.
type Pixmap = (i32, i32, Vec<u8>);

/// What a call is answered with.
enum Answer {
    Nothing,
    Bool(bool),
    Ids(Vec<i32>),
    IdPair(Vec<i32>, Vec<i32>),
    Variant(Variant<'static>),
    Properties(Vardict<&'static str, Variant<'static>>),
    Group(Vec<(i32, tree::Properties)>),
    Layout(u32, tree::Layout),
}

impl Answer {
    async fn reply(
        &self,
        connection: &zbus::Connection,
        call: &zbus::message::Header<'_>,
    ) -> zbus::Result<()> {
        match self {
            Self::Nothing => connection.reply(call, &()).await,
            Self::Bool(answer) => connection.reply(call, answer).await,
            Self::Ids(ids) => connection.reply(call, ids).await,
            Self::IdPair(first, second) => connection.reply(call, &(first, second)).await,
            Self::Variant(value) => connection.reply(call, value).await,
            Self::Properties(properties) => connection.reply(call, properties).await,
            Self::Group(group) => connection.reply(call, group).await,
            Self::Layout(revision, layout) => connection.reply(call, &(revision, layout)).await,
        }
    }
}

/// Tell the watcher of the icon.
async fn register(connection: zbus::Connection) -> BusReply {
    let registered = connection
        .call_method(
            Some(WATCHER),
            WATCHER_PATH,
            Some(WATCHER),
            "RegisterStatusNotifierItem",
            &ITEM_PATH,
        )
        .await;
    match registered {
        Ok(answer) => {
            let watcher = answer.header().sender().map(ToString::to_string);
            read_presence(connection, watcher).await
        }
        Err(error) => {
            tracing::debug!(%error, "no watcher took the status icon");
            BusReply::Watcher(None, Presence::Absent)
        }
    }
}

/// Whether a panel shows the icons of `watcher`.
async fn read_presence(connection: zbus::Connection, watcher: Option<String>) -> BusReply {
    let shown = property(
        &connection,
        WATCHER,
        WATCHER_PATH,
        WATCHER,
        "IsStatusNotifierHostRegistered",
    )
    .await;
    let presence = if is_shown(shown) {
        Presence::Shown
    } else {
        Presence::Absent
    };
    BusReply::Watcher(watcher, presence)
}

/// Whether a panel shows icons, by what the watcher answered. A watcher without the
/// property says nothing against it; one that is gone or silent shows nothing.
fn is_shown(answer: zbus::Result<OwnedVariant>) -> bool {
    match answer {
        Ok(shown) => bool::try_from(shown).unwrap_or(true),
        Err(zbus::Error::MethodError(name, ..)) => !matches!(
            name.as_str(),
            "org.freedesktop.DBus.Error.ServiceUnknown"
                | "org.freedesktop.DBus.Error.NameHasNoOwner"
                | "org.freedesktop.DBus.Error.NoReply"
        ),
        Err(_) => false,
    }
}

/// Whether the user prefers dark colours, read from the portal: the panel of a
/// desktop follows that as its windows do.
async fn read_scheme(connection: zbus::Connection) -> BusReply {
    let read = connection
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "ReadOne",
            &("org.freedesktop.appearance", "color-scheme"),
        )
        .await;
    let scheme = read
        .ok()
        .and_then(|answer| answer.body().deserialize::<OwnedVariant>().ok())
        .and_then(|scheme| u32::try_from(scheme).ok());
    BusReply::PrefersDark(scheme == Some(1))
}

fn invalid(error: zbus::Error) -> zbus::fdo::Error {
    zbus::fdo::Error::InvalidArgs(error.to_string())
}

fn unknown(interface: &str, member: &str) -> zbus::fdo::Error {
    zbus::fdo::Error::UnknownMethod(format!("{member:?} is not a method of {interface}"))
}

/// The property `name`.
async fn property(
    connection: &zbus::Connection,
    owner: &str,
    path: &str,
    interface: &str,
    name: &str,
) -> zbus::Result<OwnedVariant> {
    let answer = connection
        .call_method(
            Some(owner),
            path,
            Some(PROPERTIES),
            "Get",
            &(interface, name),
        )
        .await?;
    answer.body().deserialize::<OwnedVariant>()
}

#[cfg(test)]
mod tests {
    use super::{Ask, BusReply, OwnedVariant, Question, Shade, is_shown};

    /// An application that hides its window counts on its icon: only a watcher that is
    /// there and says nothing against it is taken for one that shows it.
    #[test]
    fn a_watcher_gone_or_silent_shows_no_icon() {
        let refused = |name: &str| {
            let call = zbus::Message::method_call("/", "Get")
                .build(&())
                .expect("a message");
            let name = format!("org.freedesktop.DBus.Error.{name}");
            let name = name.try_into().expect("the name of an error");
            Err(zbus::Error::MethodError(name, None, call))
        };
        assert!(is_shown(Ok(OwnedVariant::from(true))));
        assert!(!is_shown(Ok(OwnedVariant::from(false))));
        assert!(!is_shown(Err(zbus::Error::InterfaceNotFound)));
        assert!(is_shown(refused("UnknownProperty")));
        assert!(!is_shown(refused("NoReply")));
        assert!(!is_shown(refused("ServiceUnknown")));
    }

    /// Signals that raise a question come as fast as any program likes.
    #[test]
    fn one_question_is_out_and_one_waits() {
        let sent = std::cell::RefCell::new(Vec::new());
        let mut question = Question::new();
        for what in [Ask::Presence, Ask::Presence, Ask::Register, Ask::Presence] {
            question.ask(what, |what| {
                sent.borrow_mut().push(what);
                std::future::ready(BusReply::PrefersDark(true))
            });
        }
        assert_eq!(sent.take(), [Ask::Presence]);
        assert_eq!(question.next, Some(Ask::Register), "it asks for both");
    }

    #[test]
    fn a_stencil_is_light_on_gnomes_panel_whatever_the_scheme() {
        for (desktop, is_gnome) in [
            (Some("GNOME"), true),
            (Some("ubuntu:GNOME"), true),
            (Some("KDE"), false),
            (None, false),
        ] {
            let shade = Shade::for_desktop(desktop);
            assert_eq!((shade.is_fixed, shade.is_light), (is_gnome, is_gnome));
        }
    }
}
