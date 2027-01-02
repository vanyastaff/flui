//! The Wayland host's text input: each seat's `zwp_text_input_v3`, which the
//! seats' input binds and records, and the windows' [`TextInputClient`]s it
//! drives.
//!
//! A dispatch only records: the event becomes a [`TextWire`] in the seats'
//! queue, in order with the keys and pointers recorded around it, so a
//! string the input method commits and a key it forwards reach the field in
//! the order the compositor sent them. On each turn the seats' input hands
//! each recorded event to [`SeatText::deliver`], with no cell of the input
//! borrowed, and the client of the window the seat's text input is in
//! applies it.
//!
//! A compositor that offers no `zwp_text_input_manager_v3` gives the windows
//! no text input: their store host is `None`
//! (`docs/gaps.md#native-linux-host-wayland-and-x11` names it), and a
//! debug warning says so once.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::geometry::Bounds;
use flui_platform::WindowId;
use flui_platform::text::store::TextStoreHost;
use wayland_client::backend::ObjectId;
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_manager_v3::{
    self, ZwpTextInputManagerV3,
};
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{
    self, ContentHint, ContentPurpose, ZwpTextInputV3,
};

use super::text_input::{ChangeCause, ContentType, LastWord, TextInputClient, TextInputWire};
use crate::host::Text;
use crate::owner::linux::wayland::{
    SeatText, SeatWindowText, TextEvent, TextRecorder, TextWire, WaylandState,
};
use crate::owner::panic_boundary::contain_owner_callback;
use crate::text::{TextInput, WindowTextInput};
#[cfg(test)]
mod tests;

/// `zwp_text_input_manager_v3` version 1: the version every compositor
/// speaks; version 2's actions and input-panel requests are not asked for.
const TEXT_INPUT_VERSION: u32 = 1;

impl Dispatch<ZwpTextInputManagerV3, ()> for WaylandState {
    fn event(
        _: &mut Self,
        _: &ZwpTextInputManagerV3,
        _: zwp_text_input_manager_v3::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // The manager has no events.
    }
}

/// A text input records into the seats' queue through the input the
/// queue's state holds, which made every text input on it.
impl Dispatch<ZwpTextInputV3, ()> for WaylandState {
    fn event(
        state: &mut Self,
        input: &ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let event = match event {
            zwp_text_input_v3::Event::Enter { surface } => TextEvent::Enter(surface),
            zwp_text_input_v3::Event::Leave { .. } => TextEvent::Leave,
            zwp_text_input_v3::Event::PreeditString {
                text,
                cursor_begin,
                cursor_end,
            } => TextEvent::Preedit {
                text,
                begin: cursor_begin,
                end: cursor_end,
            },
            zwp_text_input_v3::Event::CommitString { text } => TextEvent::Commit(text),
            zwp_text_input_v3::Event::DeleteSurroundingText {
                before_length,
                after_length,
            } => TextEvent::Delete {
                before: before_length,
                after: after_length,
            },
            zwp_text_input_v3::Event::Done { serial } => TextEvent::Done(serial),
            // Version 2's events, never asked for.
            _ => return,
        };
        state.input.record_text(TextWire {
            input: input.id(),
            event,
        });
    }
}

/// A coordinate of the protocol's rectangle: whole logical pixels, a
/// non-finite or out-of-range value pinned to the nearest an `int` holds.
fn whole(value: f64) -> i32 {
    if value.is_nan() {
        return 0;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped into i32's range first, so the cast is exact"
    )]
    let whole = value
        .round()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
    whole
}

/// The protocol's `int` for a byte offset of the surrounding text, which
/// the client caps far below `i32::MAX`.
fn offset(bytes: usize) -> i32 {
    i32::try_from(bytes).unwrap_or(i32::MAX)
}

/// Where the corner of a surface is on its window's content, in logical pixels: past it for a popup,
/// which the seats' text inputs on it follow as it moves.
type SurfaceCorner = Rc<Cell<(f64, f64)>>;

/// One seat's `zwp_text_input_v3` as a window's client reaches it.
struct SeatWire {
    object: ZwpTextInputV3,
    commits: Cell<u32>,
    last_word: RefCell<LastWord>,
    /// Where the corner of the surface it is in is on the window's content: past it for a popup.
    corner: RefCell<SurfaceCorner>,
}

impl TextInputWire for SeatWire {
    fn enable(&self) {
        self.object.enable();
    }

    /// Mutter and KWin answer an `enable` of an enabled text input with the preedit
    /// they have, though the protocol calls it a reset.
    fn enable_resets(&self) -> bool {
        false
    }

    fn disable(&self) {
        self.object.disable();
    }

    fn set_surrounding_text(&self, text: &str, cursor: usize, anchor: usize) {
        self.object
            .set_surrounding_text(text.to_owned(), offset(cursor), offset(anchor));
    }

    fn set_text_change_cause(&self, cause: ChangeCause) {
        self.object.set_text_change_cause(match cause {
            ChangeCause::InputMethod => zwp_text_input_v3::ChangeCause::InputMethod,
            ChangeCause::Other => zwp_text_input_v3::ChangeCause::Other,
        });
    }

    fn set_content_type(&self, content: ContentType) {
        let purpose = ContentPurpose::try_from(content.purpose).unwrap_or(ContentPurpose::Normal);
        self.object
            .set_content_type(ContentHint::from_bits_truncate(content.hint), purpose);
    }

    /// In the logical coordinates of the surface the text input is in, which on a window start where
    /// the content does.
    fn set_cursor_rectangle(&self, rect: Bounds<f64>) {
        let (left, top) = self.corner.borrow().get();
        let (x, y) = (rect.origin.x - left, rect.origin.y - top);
        let (width, height) = (rect.size.width, rect.size.height);
        self.object.set_cursor_rectangle(
            whole(x),
            whole(y),
            whole(width).max(0),
            whole(height).max(0),
        );
    }

    fn commit(&self) {
        self.object.commit();
        // Wraps: the protocol counts its `uint` commit serial the same way.
        self.commits.set(self.commits.get().wrapping_add(1));
    }

    /// Wrapping, as the protocol's serial is a `uint` the compositor counts
    /// the same way.
    fn commits(&self) -> u32 {
        self.commits.get()
    }

    fn last_word(&self) -> &RefCell<LastWord> {
        &self.last_word
    }
}

/// A seat's text input and the window it is in.
struct HeldInput {
    seat: WlSeat,
    wire: Rc<SeatWire>,
    window: Option<WindowId>,
    /// Where its events are recorded, which its retirement queues behind.
    recorder: Weak<dyn TextRecorder>,
    /// Its seat or manager went and the object is destroyed: what it
    /// reported before is still delivered, and its recorded retirement
    /// removes it.
    retired: bool,
}

impl HeldInput {
    /// Destroy the object and queue its retirement behind the events it
    /// recorded: what to deliver now where nothing records any more.
    fn retire(&mut self) -> Option<TextWire> {
        self.retired = true;
        self.wire.object.destroy();
        let wire = TextWire {
            input: self.wire.object.id(),
            event: TextEvent::Retired,
        };
        match self.recorder.upgrade() {
            Some(recorder) => {
                recorder.record_text(wire);
                None
            }
            None => Some(wire),
        }
    }
}

/// A window's text, as the seats' text inputs reach it.
struct AttachedText {
    id: WindowId,
    surface: WlSurface,
    text: Rc<WindowText>,
}

impl AttachedText {
    fn client(&self) -> Option<Rc<TextInputClient>> {
        self.text.client()
    }
}

/// A popup's surface, as a seat's text input enters it.
struct AttachedPopup {
    window: WindowId,
    surface: WlSurface,
    /// Where its corner is on the window's content.
    corner: SurfaceCorner,
}

#[derive(Default)]
struct TextObjects {
    manager: Option<(u32, ZwpTextInputManagerV3)>,
    inputs: Vec<HeldInput>,
    windows: Vec<AttachedText>,
    popups: Vec<AttachedPopup>,
    /// The missing manager was reported.
    warned: bool,
}

impl TextObjects {
    fn input(&self, id: &ObjectId) -> Option<&HeldInput> {
        self.inputs.iter().find(|held| held.wire.object.id() == *id)
    }

    fn input_mut(&mut self, id: &ObjectId) -> Option<&mut HeldInput> {
        self.inputs
            .iter_mut()
            .find(|held| held.wire.object.id() == *id)
    }

    fn window(&self, id: WindowId) -> Option<&AttachedText> {
        self.windows.iter().find(|window| window.id == id)
    }

    /// The window `surface` belongs to, its own or a popup's, and where the corner of `surface` is
    /// on the window's content.
    fn place_of(&self, surface: &WlSurface) -> Option<(WindowId, SurfaceCorner)> {
        let mut windows = self.windows.iter();
        if let Some(window) = windows.find(|window| window.surface == *surface) {
            return Some((window.id, SurfaceCorner::default()));
        }
        let popup = self.popups.iter().find(|held| held.surface == *surface)?;
        Some((popup.window, Rc::clone(&popup.corner)))
    }

    /// Whether `seat` has a text input that has not gone.
    fn holds_seat(&self, seat: &WlSeat) -> bool {
        self.inputs
            .iter()
            .any(|held| held.seat == *seat && !held.retired)
    }
}

/// The seats' text inputs: what the seats' input holds of text, reached on
/// the owner thread.
pub(crate) struct SeatTexts {
    objects: RefCell<TextObjects>,
}

impl SeatTexts {
    pub(crate) fn new() -> Self {
        Self {
            objects: RefCell::new(TextObjects::default()),
        }
    }
}

impl SeatText for SeatTexts {
    /// Whether `interface` is the global the text inputs come from.
    fn speaks(&self, interface: &str) -> bool {
        interface == ZwpTextInputManagerV3::interface().name
    }

    /// Whether the text inputs hold a manager.
    fn holds_manager(&self) -> bool {
        self.objects.borrow().manager.is_some()
    }

    /// Bind the manager, global `name`, and make a text input for each of
    /// `seats`.
    fn bind(
        &self,
        registry: &WlRegistry,
        name: u32,
        version: u32,
        queue: &QueueHandle<WaylandState>,
        recorder: &Weak<dyn TextRecorder>,
        seats: &[WlSeat],
    ) {
        let manager = registry.bind::<ZwpTextInputManagerV3, (), WaylandState>(
            name,
            version.min(TEXT_INPUT_VERSION),
            queue,
            (),
        );
        let windows = {
            let mut objects = self.objects.borrow_mut();
            for seat in seats {
                if !objects.holds_seat(seat) {
                    objects
                        .inputs
                        .push(make_input(&manager, seat, queue, recorder));
                }
            }
            objects.manager = Some((name, manager));
            objects
                .windows
                .iter()
                .map(|window| Rc::clone(&window.text))
                .collect::<Vec<_>>()
        };
        for text in windows {
            text.set_offered(true);
        }
    }

    /// The compositor removed global `name`: when it was the manager, every
    /// text input goes. What each reported before reaches its window first,
    /// and the window then hears it leave.
    fn global_removed(&self, name: u32) {
        let unrecorded = {
            let mut objects = self.objects.borrow_mut();
            if objects
                .manager
                .as_ref()
                .is_none_or(|(held, _)| *held != name)
            {
                Vec::new()
            } else {
                objects.manager = None;
                objects
                    .inputs
                    .iter_mut()
                    .filter(|held| !held.retired)
                    .filter_map(HeldInput::retire)
                    .collect::<Vec<TextWire>>()
            }
        };
        for wire in unrecorded {
            self.deliver(wire);
        }
    }

    /// Seat `seat` was bound: it gets a text input where the manager is held.
    fn seat_added(
        &self,
        seat: &WlSeat,
        queue: &QueueHandle<WaylandState>,
        recorder: &Weak<dyn TextRecorder>,
    ) {
        let mut objects = self.objects.borrow_mut();
        if let Some((_, manager)) = &objects.manager
            && !objects.holds_seat(seat)
        {
            let input = make_input(manager, seat, queue, recorder);
            objects.inputs.push(input);
        }
    }

    /// Seat `seat` went: its text input goes. What it reported before
    /// reaches its window first, and the window then hears it leave.
    fn seat_removed(&self, seat: &WlSeat) {
        let unrecorded = {
            let mut objects = self.objects.borrow_mut();
            objects
                .inputs
                .iter_mut()
                .find(|held| held.seat == *seat && !held.retired)
                .and_then(HeldInput::retire)
        };
        if let Some(wire) = unrecorded {
            self.deliver(wire);
        }
    }

    /// Window `id` opened on `surface`: a seat's text input that enters it
    /// reaches `text`, which takes text input where the compositor offers it.
    fn attach(&self, id: WindowId, surface: &WlSurface, text: &Rc<dyn SeatWindowText>) {
        let text: Rc<dyn Any> = Rc::<dyn SeatWindowText>::clone(text);
        let text = text
            .downcast::<WindowText>()
            .expect("BUG: a window's seat text is the WindowText this feature made");
        let offered = {
            let mut objects = self.objects.borrow_mut();
            objects.windows.retain(|held| held.id != id);
            objects.windows.push(AttachedText {
                id,
                surface: surface.clone(),
                text: Rc::clone(&text),
            });
            let offered = objects.manager.is_some();
            if !offered && !objects.warned {
                objects.warned = true;
                tracing::warn!(
                    "the Wayland compositor offers no zwp_text_input_v3: no input method \
                     reaches FLUI's text fields (docs/gaps.md#native-linux-host-wayland-and-x11)"
                );
            }
            offered
        };
        text.set_offered(offered);
    }

    /// Window `id` closed: nothing more reaches it. Its client is retired by
    /// the window.
    fn detach(&self, id: WindowId) {
        let removed = {
            let mut objects = self.objects.borrow_mut();
            objects.popups.retain(|popup| popup.window != id);
            for held in &mut objects.inputs {
                if held.window == Some(id) {
                    held.window = None;
                }
            }
            objects
                .windows
                .iter()
                .position(|held| held.id == id)
                .map(|index| objects.windows.remove(index))
        };
        contain_owner_callback(|| drop(removed));
    }

    fn attach_popup(&self, id: WindowId, surface: &WlSurface) {
        self.objects.borrow_mut().popups.push(AttachedPopup {
            window: id,
            surface: surface.clone(),
            corner: Rc::default(),
        });
    }

    fn popup_placed(&self, surface: &WlSurface, corner: (f64, f64)) {
        let inside = {
            let objects = self.objects.borrow();
            let popup = objects.popups.iter().find(|held| held.surface == *surface);
            let Some(popup) = popup else {
                return;
            };
            if popup.corner.replace(corner) == corner {
                return;
            }
            objects
                .inputs
                .iter()
                .filter(|held| Rc::ptr_eq(&held.wire.corner.borrow(), &popup.corner))
                .filter_map(|held| {
                    let client = objects.window(held.window?)?.client()?;
                    Some((client, Rc::clone(&held.wire)))
                })
                .collect::<Vec<_>>()
        };
        // The caret is read from the field's store, application code.
        for (client, wire) in inside {
            contain_owner_callback(|| client.surface_moved(&*wire));
        }
    }

    fn detach_popup(&self, surface: &WlSurface) {
        (self.objects.borrow_mut().popups).retain(|popup| popup.surface != *surface);
    }

    /// Apply one recorded event to the client of the window its text input
    /// is in, with no cell borrowed.
    fn deliver(&self, wire: TextWire) {
        let routed_event = (|| {
            let mut objects = self.objects.borrow_mut();
            let TextWire { input, event } = wire;
            let event = match event {
                TextEvent::Enter(surface) => {
                    let of = objects.place_of(&surface);
                    let held = objects.input_mut(&input)?;
                    held.window = of.as_ref().map(|(window, _)| *window);
                    let (window, corner) = of?;
                    held.wire.corner.replace(corner);
                    let wire = Rc::clone(&held.wire);
                    let client = objects.window(window)?.client()?;
                    return Some(RoutedEvent::Enter(client, wire));
                }
                TextEvent::Leave => {
                    let held = objects.input_mut(&input)?;
                    let window = held.window.take()?;
                    let wire = Rc::clone(&held.wire);
                    return objects.leaving(window, wire).map(RoutedEvent::Leave);
                }
                TextEvent::Retired => {
                    let index = objects
                        .inputs
                        .iter()
                        .position(|held| held.wire.object.id() == input)?;
                    let held = objects.inputs.remove(index);
                    return objects
                        .leaving(held.window?, held.wire)
                        .map(RoutedEvent::Leave);
                }
                event => event,
            };
            let held = objects.input(&input)?;
            let wire = Rc::clone(&held.wire);
            let client = objects.window(held.window?)?.client()?;
            Some(RoutedEvent::Event(client, wire, event))
        })();
        match routed_event {
            Some(RoutedEvent::Enter(client, wire)) => client.entered(wire),
            Some(RoutedEvent::Leave(left)) => left.deliver(),
            Some(RoutedEvent::Event(client, wire, event)) => match event {
                TextEvent::Preedit { text, begin, end } => client.preedit(&*wire, text, begin, end),
                TextEvent::Commit(text) => client.commit_string(&*wire, text),
                TextEvent::Delete { before, after } => {
                    client.delete_surrounding(&*wire, before, after);
                }
                TextEvent::Done(serial) => client.done(&*wire, serial),
                TextEvent::Enter(_) | TextEvent::Leave | TextEvent::Retired => {}
            },
            None => {}
        }
    }

    /// The loop ends: the text inputs go and no window is reached again.
    fn release(&self) {
        let windows = {
            let mut objects = self.objects.borrow_mut();
            for held in objects.inputs.drain(..) {
                held.wire.object.destroy();
            }
            if let Some((_, manager)) = objects.manager.take() {
                manager.destroy();
            }
            std::mem::take(&mut objects.windows)
        };
        contain_owner_callback(|| drop(windows));
    }
}

/// A delivered event and the client it goes to.
enum RoutedEvent {
    Enter(Rc<TextInputClient>, Rc<SeatWire>),
    Leave(DepartingTextInput),
    Event(Rc<TextInputClient>, Rc<SeatWire>, TextEvent),
}

/// A seat's text input leaving a window: the window's client, the text
/// input that left, and another seat's still in the window, which the
/// client serves next when the one that left was the one it served.
struct DepartingTextInput {
    client: Rc<TextInputClient>,
    wire: Rc<SeatWire>,
    next: Option<Rc<SeatWire>>,
}

impl DepartingTextInput {
    /// Tell the client, with no cell borrowed.
    fn deliver(self) {
        // The client reaches the field's store, application code: a panic
        // there leaves the seats' other text inputs to their own leaves.
        contain_owner_callback(|| {
            if self.client.left(&*self.wire)
                && let Some(next) = self.next
            {
                self.client.entered(next);
            }
        });
    }
}

impl TextObjects {
    /// `wire` left window `window`, no longer holding it: what the window's
    /// client hears.
    fn leaving(&self, window: WindowId, wire: Rc<SeatWire>) -> Option<DepartingTextInput> {
        let client = self.window(window)?.client()?;
        let next = self
            .inputs
            .iter()
            .find(|held| {
                held.window == Some(window) && !held.retired && !Rc::ptr_eq(&held.wire, &wire)
            })
            .map(|held| Rc::clone(&held.wire));
        Some(DepartingTextInput { client, wire, next })
    }
}

fn make_input(
    manager: &ZwpTextInputManagerV3,
    seat: &WlSeat,
    queue: &QueueHandle<WaylandState>,
    recorder: &Weak<dyn TextRecorder>,
) -> HeldInput {
    let object = manager.get_text_input(seat, queue, ());
    HeldInput {
        seat: seat.clone(),
        wire: Rc::new(SeatWire {
            object,
            commits: Cell::new(0),
            last_word: RefCell::default(),
            corner: RefCell::default(),
        }),
        window: None,
        recorder: recorder.clone(),
        retired: false,
    }
}

// ============================================================================
// The text position
// ============================================================================

/// The Wayland table's text position: each window's [`WindowText`].
#[derive(Debug)]
pub struct WaylandText;

impl<W: ?Sized> Text<W> for WaylandText {
    fn for_window(_window: &W) -> Rc<dyn TextInput> {
        Rc::new(WindowText::new())
    }
}

/// One window's text input: its client, made on the owner thread with the
/// window, and whether the compositor offers text input at all.
pub struct WindowText {
    client: RefCell<Option<Rc<TextInputClient>>>,
    offered: Cell<bool>,
}

impl WindowText {
    fn new() -> Self {
        Self {
            client: RefCell::new(Some(TextInputClient::new())),
            offered: Cell::new(false),
        }
    }

    /// The window's client, on the owner thread.
    pub(crate) fn client(&self) -> Option<Rc<TextInputClient>> {
        self.client.borrow().clone()
    }

    fn set_offered(&self, offered: bool) {
        self.offered.set(offered);
    }
}

impl TextInput for WindowText {
    fn window_text_input(&self) -> Option<WindowTextInput> {
        if !self.offered.get() {
            return None;
        }
        let client = self.client()?;
        Some(WindowTextInput::Store(client as Rc<dyn TextStoreHost>))
    }

    fn capture_sizing(
        &self,
    ) -> Result<crate::TextSizingCaptureState, crate::TextSizingCaptureError> {
        Ok(crate::TextSizingCaptureState::Unsupported)
    }

    fn invalidate_sizing(&self) {}

    fn fence_sizing(&self) {}

    fn detach(&self) {
        let client = self.client.borrow_mut().take();
        if let Some(client) = client {
            client.retire();
        }
    }

    fn seat_text(self: Rc<Self>) -> Option<Rc<dyn SeatWindowText>> {
        Some(self)
    }
}

impl SeatWindowText for WindowText {}

impl std::fmt::Debug for WindowText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowText")
            .field("offered", &self.offered.get())
            .finish_non_exhaustive()
    }
}
