//! The pointers of a `WM_POINTER*` message: their packets, read from the
//! system into buffers the window keeps, and the input they assemble into.

use std::cell::RefCell;

use flui_foundation::geometry::DevicePixelRatio;
use flui_platform::{
    EventTime,
    input::keyboard::Modifiers as KeyboardModifiers,
    input::pointer::{PenTool, PointerButton, PointerButtons, PointerKind},
};
use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::ScreenToClient,
    System::SystemInformation::GetTickCount64,
    UI::{
        Input::Pointer::{
            GetPointerFrameInfoHistory, GetPointerFramePenInfoHistory,
            GetPointerFrameTouchInfoHistory, GetPointerInfo, GetPointerInfoHistory,
            GetPointerPenInfoHistory, GetPointerTouchInfoHistory, POINTER_BUTTON_CHANGE_TYPE,
            POINTER_CHANGE_FIFTHBUTTON_DOWN, POINTER_CHANGE_FIFTHBUTTON_UP,
            POINTER_CHANGE_FIRSTBUTTON_DOWN, POINTER_CHANGE_FIRSTBUTTON_UP,
            POINTER_CHANGE_FOURTHBUTTON_DOWN, POINTER_CHANGE_FOURTHBUTTON_UP,
            POINTER_CHANGE_SECONDBUTTON_DOWN, POINTER_CHANGE_SECONDBUTTON_UP,
            POINTER_CHANGE_THIRDBUTTON_DOWN, POINTER_CHANGE_THIRDBUTTON_UP, POINTER_FLAG_DOWN,
            POINTER_FLAG_UP, POINTER_FLAG_UPDATE, POINTER_INFO, POINTER_PEN_INFO,
            POINTER_TOUCH_INFO,
        },
        WindowsAndMessaging::{
            PT_PEN, PT_TOUCH, WM_POINTERCAPTURECHANGED, WM_POINTERDOWN, WM_POINTERUP,
            WM_POINTERUPDATE,
        },
    },
};

use super::super::history::History;
use super::{MOUSE_CONTACT, MessageClock, Origin, message_modifiers};
use crate::input::assembly::{
    Assembled, ContactRegistry, DecodeError, MoveBatch, NativeCancel, NativeContact, NativeDevice,
    NativeReading, NativeSurface, NativeTime, PenAngles, QpcTicks, RawSensors, ReadingAction,
    ReadingTime, framed,
};

/// The contact a `WM_POINTER` id reads as, `mouse` when it is the mouse's.
fn pointer_contact(mouse: bool, raw: u32) -> NativeContact {
    if mouse {
        MOUSE_CONTACT
    } else {
        NativeContact(u64::from(raw))
    }
}

/// What a window reads its pointer messages into, kept from one message to the
/// next: once the buffers hold its longest history, reading a message
/// allocates nothing. Every packet is copied here before a callback runs.
#[derive(Default)]
pub(in crate::input::windows) struct PointerReads {
    packets: Packets,
    batch: MoveBatch,
    /// The system id of the frame last read whole.
    delivered_frame: Option<(NativeSurface, u32)>,
}

/// The window a pointer message is for, as its packets are read against it.
#[derive(Clone, Copy)]
pub(in crate::input::windows) struct PointerWindow<'a> {
    pub(in crate::input::windows) hwnd: HWND,
    pub(in crate::input::windows) origin: Origin,
    pub(in crate::input::windows) scale: DevicePixelRatio,
    pub(in crate::input::windows) clock: &'a MessageClock,
    pub(in crate::input::windows) registry: &'a RefCell<ContactRegistry>,
    /// Every contact on the window is the page's. Otherwise each is read by its own message, which
    /// alone tells whose it is.
    pub(in crate::input::windows) takes_whole_frames: bool,
}

impl PointerReads {
    /// The input `message` for pointer `raw` makes in `window`; `mouse` is
    /// [`is_mouse_pointer`](super::is_mouse_pointer)`(raw)`.
    ///
    /// The system sends one message per pointer of a frame: the first delivers
    /// the frame whole and the others, told by its id, nothing. The others are
    /// retrieved, not skipped: `SkipPointerFrameMessages` left the system
    /// holding back the next frame of the pointers whose messages it
    /// discarded, so a lift of two touches never arrived (the first nightly
    /// run on windows-latest).
    pub(in crate::input::windows) fn input(
        &mut self,
        window: PointerWindow<'_>,
        message: u32,
        (raw, mouse): (u32, bool),
    ) -> Assembled {
        let contact = pointer_contact(mouse, raw);
        if message == WM_POINTERCAPTURECHANGED {
            return window.cancel(contact, NativeCancel::CaptureLost);
        }
        let mut info = POINTER_INFO::default();
        // SAFETY: `info` is a live, writable local. The id is the message's;
        // Windows refuses a stale or invented one.
        let known = unsafe { GetPointerInfo(raw, &raw mut info) }.is_ok();
        let framed = matches!(message, WM_POINTERDOWN | WM_POINTERUP | WM_POINTERUPDATE);
        if known && framed && !mouse {
            if self.delivered_frame == Some((window.origin.surface, info.frameId)) {
                return Assembled::new();
            }
            if window.takes_whole_frames && self.packets.read_frame(raw, &info) {
                self.delivered_frame = Some((window.origin.surface, info.frameId));
                return self.frame_input(window);
            }
        }
        if !known || !self.packets.read_pointer(raw, &info) {
            tracing::warn!(raw, "pointer history unavailable; its contact is cancelled");
            return window.cancel(contact, NativeCancel::InvalidInput);
        }
        self.assemble(window, window.moment(), 0, contact, message)
    }

    /// The input of the frame just read: its pointers in the frame's order,
    /// each doing what its own newest packet says.
    fn frame_input(&mut self, window: PointerWindow<'_>) -> Assembled {
        let moment = window.moment();
        framed((0..self.packets.pointers()).filter_map(|pointer| {
            let current = self.packets.packet(0, pointer)?.info();
            let message = frame_message(&current)?;
            let contact = pointer_contact(false, current.pointerId);
            Some(self.assemble(window, moment, pointer, contact, message))
        }))
    }

    /// The input `message` of the packets read for `pointer`, which is
    /// `contact`, at `moment`; without one the contact is cancelled.
    fn assemble(
        &mut self,
        window: PointerWindow<'_>,
        moment: Option<Moment>,
        pointer: usize,
        contact: NativeContact,
        message: u32,
    ) -> Assembled {
        let Some(moment) = moment else {
            return window.cancel(contact, NativeCancel::InvalidInput);
        };
        let assembled = assemble_history(
            &mut window.registry.borrow_mut(),
            &mut self.batch,
            self.packets.of(pointer),
            message,
            moment,
        );
        window.clock.observe(&assembled);
        assembled
    }
}

impl PointerWindow<'_> {
    /// What a message being handled now is read against; `None`, with a
    /// warning, when the window's place on the screen cannot be had.
    fn moment(&self) -> Option<Moment> {
        let mut client_offset = POINT::default();
        // SAFETY: `client_offset` is a live, writable local, and the window
        // procedure handles a message of the window, so it is not destroyed.
        let now_ms = unsafe {
            if !ScreenToClient(self.hwnd, &raw mut client_offset).as_bool() {
                tracing::warn!("client origin unavailable; the pointer is cancelled");
                return None;
            }
            GetTickCount64()
        };
        Some(Moment {
            surface: self.origin.surface,
            client_offset: POINT {
                x: client_offset.x.saturating_sub(self.origin.corner.x),
                y: client_offset.y.saturating_sub(self.origin.corner.y),
            },
            scale: self.scale,
            now_ms,
            modifiers: message_modifiers(),
        })
    }

    /// End `contact` for `reason`.
    fn cancel(&self, contact: NativeContact, reason: NativeCancel) -> Assembled {
        let time = EventTime::from_nanos(self.clock.message_time());
        self.registry
            .borrow_mut()
            .cancel_contact(self.origin.surface, contact, time, reason)
            .into_iter()
            .collect::<Assembled>()
    }
}

/// What the packets of one message are read against.
#[derive(Clone, Copy)]
pub(super) struct Moment {
    pub(super) surface: NativeSurface,
    /// Moves raw screen pixels into the content of the surface.
    pub(super) client_offset: POINT,
    pub(super) scale: DevicePixelRatio,
    /// The uptime a packet's tick is placed against.
    pub(super) now_ms: u64,
    pub(super) modifiers: KeyboardModifiers,
}

/// The message a pointer's change in a frame reads as; `None` for a packet
/// that names no change.
fn frame_message(current: &POINTER_INFO) -> Option<u32> {
    let flags = current.pointerFlags;
    if flags.contains(POINTER_FLAG_DOWN) {
        Some(WM_POINTERDOWN)
    } else if flags.contains(POINTER_FLAG_UP) {
        Some(WM_POINTERUP)
    } else if flags.contains(POINTER_FLAG_UPDATE) {
        Some(WM_POINTERUPDATE)
    } else {
        None
    }
}

/// The packets of one message, in the buffer of their kind of pointer.
#[derive(Default)]
struct Packets {
    kind: PacketKind,
    mice: History<POINTER_INFO>,
    pens: History<POINTER_PEN_INFO>,
    touches: History<POINTER_TOUCH_INFO>,
    /// Each pen's mapping, by its place in the frame: its device is the same
    /// throughout the history.
    pen_maps: Vec<Option<HimetricMap>>,
}

/// Which of [`Packets`]' buffers holds the message's.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum PacketKind {
    /// A mouse, a touchpad or a kind without sensors of its own.
    #[default]
    Plain,
    Pen,
    Touch,
}

/// Win32's read of the history of a frame of `T` packets
/// (`GetPointerFrame*InfoHistory`): the pointer, the rows and the pointers of
/// a row, which it rewrites to what it filled, and the buffer.
type FrameQuery<T> =
    unsafe fn(u32, *mut u32, *mut u32, Option<*mut T>) -> windows::core::Result<()>;

/// Win32's read of one pointer's history of `T` packets
/// (`GetPointer*InfoHistory`).
type PointerQuery<T> = unsafe fn(u32, *mut u32, Option<*mut T>) -> windows::core::Result<()>;

impl Packets {
    /// Read the frame `raw`'s message belongs to; `false` when it holds only
    /// one pointer, or cannot be read.
    ///
    /// Every packet comes from the frame's own history. The per-pointer
    /// queries (`GetPointerInfo` and its histories) answer for the message
    /// last retrieved for that pointer, which for a pointer other than `raw`
    /// is its previous frame: its press read again in place of its move.
    fn read_frame(&mut self, raw: u32, info: &POINTER_INFO) -> bool {
        let (mut rows, mut pointers) = (0_u32, 0_u32);
        // SAFETY: a null buffer asks only for the counts, into live locals.
        let counted =
            unsafe { GetPointerFrameInfoHistory(raw, &raw mut rows, &raw mut pointers, None) };
        if counted.is_err() || pointers < 2 {
            return false;
        }
        let count = (rows.max(1), pointers);
        self.kind = PacketKind::of(info);
        // SAFETY: each query is Win32's own for the packets of the buffer it fills.
        let read = unsafe {
            match self.kind {
                PacketKind::Touch => read_frame_history(
                    &mut self.touches,
                    raw,
                    count,
                    GetPointerFrameTouchInfoHistory,
                ),
                PacketKind::Pen => {
                    read_frame_history(&mut self.pens, raw, count, GetPointerFramePenInfoHistory)
                }
                PacketKind::Plain => {
                    read_frame_history(&mut self.mice, raw, count, GetPointerFrameInfoHistory)
                }
            }
        };
        self.map_pens();
        read && (0..self.pointers()).all(|pointer| {
            self.packet(0, pointer)
                .is_some_and(|packet| frame_message(&packet.info()).is_some())
        })
    }

    /// Read the history of pointer `raw`, which includes its current packet;
    /// `false` when it cannot be read.
    fn read_pointer(&mut self, raw: u32, info: &POINTER_INFO) -> bool {
        let count = info.historyCount.max(1);
        self.kind = PacketKind::of(info);
        // SAFETY: each query is Win32's own for the packets of the buffer it fills.
        let read = unsafe {
            match self.kind {
                PacketKind::Touch => {
                    read_history(&mut self.touches, raw, count, GetPointerTouchInfoHistory)
                }
                PacketKind::Pen => {
                    read_history(&mut self.pens, raw, count, GetPointerPenInfoHistory)
                }
                PacketKind::Plain => {
                    read_history(&mut self.mice, raw, count, GetPointerInfoHistory)
                }
            }
        };
        self.map_pens();
        read
    }

    /// Read the mapping of each pen of the message.
    fn map_pens(&mut self) {
        self.pen_maps.clear();
        if self.kind == PacketKind::Pen {
            let pens = &self.pens;
            self.pen_maps.extend(
                (0..pens.pointers())
                    .map(|pen| HimetricMap::of(pens.packet(0, pen)?.pointerInfo.sourceDevice)),
            );
        }
    }

    /// How many pointers were read.
    fn pointers(&self) -> usize {
        match self.kind {
            PacketKind::Plain => self.mice.pointers(),
            PacketKind::Pen => self.pens.pointers(),
            PacketKind::Touch => self.touches.pointers(),
        }
    }

    fn rows(&self) -> usize {
        match self.kind {
            PacketKind::Plain => self.mice.rows(),
            PacketKind::Pen => self.pens.rows(),
            PacketKind::Touch => self.touches.rows(),
        }
    }

    /// The packet of `pointer` in `row`, the newest row first.
    fn packet(&self, row: usize, pointer: usize) -> Option<PointerPacket> {
        match self.kind {
            PacketKind::Plain => self.mice.packet(row, pointer).map(PointerPacket::Plain),
            PacketKind::Pen => {
                let map = self.pen_maps.get(pointer).copied().flatten();
                let pen = self.pens.packet(row, pointer)?;
                Some(PointerPacket::Pen(pen, map))
            }
            PacketKind::Touch => self.touches.packet(row, pointer).map(PointerPacket::Touch),
        }
    }

    /// The packets of `pointer`, newest first. A row that holds another
    /// pointer in its place says nothing of this one.
    fn of(&self, pointer: usize) -> impl DoubleEndedIterator<Item = PointerPacket> {
        let id = self
            .packet(0, pointer)
            .map(|packet| packet.info().pointerId);
        (0..self.rows())
            .filter_map(move |row| self.packet(row, pointer))
            .filter(move |packet| Some(packet.info().pointerId) == id)
    }
}

impl PacketKind {
    fn of(info: &POINTER_INFO) -> Self {
        match info.pointerType {
            PT_PEN => Self::Pen,
            PT_TOUCH => Self::Touch,
            _ => Self::Plain,
        }
    }
}

/// Read a frame's history of up to `rows` rows of `pointers` packets.
///
/// # Safety
///
/// `query` writes at most the rows and pointers it is handed, in packets of
/// `T`.
unsafe fn read_frame_history<T: Copy + Default>(
    history: &mut History<T>,
    raw: u32,
    (rows, pointers): (u32, u32),
    query: FrameQuery<T>,
) -> bool {
    history.read(rows, pointers, |rows, pointers, buffer| {
        // SAFETY: the caller's contract; `buffer` holds `*rows * *pointers`
        // packets (`History::read`).
        unsafe { query(raw, rows, pointers, Some(buffer.as_mut_ptr())) }
    })
}

/// Read up to `rows` packets of one pointer.
///
/// # Safety
///
/// `query` writes at most the packets it is handed the count of, each a `T`.
unsafe fn read_history<T: Copy + Default>(
    history: &mut History<T>,
    raw: u32,
    rows: u32,
    query: PointerQuery<T>,
) -> bool {
    history.read(rows, 1, |rows, _, buffer| {
        // SAFETY: the caller's contract; `buffer` holds `*rows` packets
        // (`History::read`).
        unsafe { query(raw, rows, Some(buffer.as_mut_ptr())) }
    })
}

/// One native pointer packet, copied out of the OS before any callback runs.
/// A pen's carries its device's himetric mapping, when it could be read.
#[derive(Clone, Copy)]
pub(super) enum PointerPacket {
    Plain(POINTER_INFO),
    Pen(POINTER_PEN_INFO, Option<HimetricMap>),
    Touch(POINTER_TOUCH_INFO),
}

impl PointerPacket {
    fn info(self) -> POINTER_INFO {
        match self {
            Self::Plain(info) => info,
            Self::Pen(info, _) => info.pointerInfo,
            Self::Touch(info) => info.pointerInfo,
        }
    }

    /// The packet's raw screen position in device pixels. A pen reports its
    /// position in himetric units, finer than a pixel at its 120–240 Hz, and
    /// it is mapped through its device's rectangles; every other packet, or
    /// a pen whose mapping is missing or disagrees with the pixel the system
    /// reported, has the integer pixel.
    fn screen_position(self) -> (f64, f64) {
        let pixel = self.info().ptPixelLocationRaw;
        let whole = (f64::from(pixel.x), f64::from(pixel.y));
        match self {
            Self::Pen(pen, Some(map)) => map
                .to_screen(pen.pointerInfo.ptHimetricLocationRaw)
                .filter(|(x, y)| (x - whole.0).abs() <= 1.0 && (y - whole.1).abs() <= 1.0)
                .unwrap_or(whole),
            Self::Plain(_) | Self::Pen(_, None) | Self::Touch(_) => whole,
        }
    }
}

/// How a pointer device's himetric coordinates map onto the screen
/// (`GetPointerDeviceRects`): its own rectangle and the display rectangle it
/// covers, in screen pixels.
#[derive(Clone, Copy)]
pub(super) struct HimetricMap {
    pub(super) device: RECT,
    pub(super) display: RECT,
}

impl HimetricMap {
    /// `device`'s mapping now; `None` when the system cannot report it.
    fn of(device: windows::Win32::Foundation::HANDLE) -> Option<Self> {
        use windows::Win32::UI::Input::Pointer::GetPointerDeviceRects;
        let mut map = Self {
            device: RECT::default(),
            display: RECT::default(),
        };
        // SAFETY: both out pointers address fields of a live local; the
        // system refuses a stale or invented device handle.
        unsafe { GetPointerDeviceRects(device, &raw mut map.device, &raw mut map.display) }.ok()?;
        Some(map)
    }

    /// The screen pixel position of `himetric`, linearly between the two
    /// rectangles; `None` for an empty rectangle.
    fn to_screen(self, himetric: POINT) -> Option<(f64, f64)> {
        let axis =
            |value: i32, (from_start, from_end): (i32, i32), (to_start, to_end): (i32, i32)| {
                let from = f64::from(from_end) - f64::from(from_start);
                let to = f64::from(to_end) - f64::from(to_start);
                (from > 0.0 && to > 0.0).then(|| {
                    f64::from(to_start) + (f64::from(value) - f64::from(from_start)) * to / from
                })
            };
        let (device, display) = (self.device, self.display);
        Some((
            axis(
                himetric.x,
                (device.left, device.right),
                (display.left, display.right),
            )?,
            axis(
                himetric.y,
                (device.top, device.bottom),
                (display.top, display.bottom),
            )?,
        ))
    }
}

/// The plain reading a `message` packet makes at `moment`.
pub(super) fn pointer_reading(
    packet: PointerPacket,
    message: u32,
    moment: Moment,
) -> NativeReading {
    use windows::Win32::UI::{
        Input::Pointer::{
            POINTER_FLAG_CANCELED, POINTER_FLAG_FIFTHBUTTON, POINTER_FLAG_FIRSTBUTTON,
            POINTER_FLAG_FOURTHBUTTON, POINTER_FLAG_PRIMARY, POINTER_FLAG_SECONDBUTTON,
            POINTER_FLAG_THIRDBUTTON,
        },
        WindowsAndMessaging::{
            PEN_FLAG_BARREL, PEN_FLAG_ERASER, PEN_FLAG_INVERTED, PEN_MASK_PRESSURE,
            PEN_MASK_ROTATION, PEN_MASK_TILT_X, PEN_MASK_TILT_Y, PT_MOUSE, PT_TOUCHPAD,
            TOUCH_MASK_CONTACTAREA, TOUCH_MASK_PRESSURE, WM_POINTERDOWN, WM_POINTERENTER,
            WM_POINTERLEAVE, WM_POINTERUP,
        },
    };
    let native = packet.info();
    let screen = packet.screen_position();
    let flags = native.pointerFlags.0;
    let mut sensors = RawSensors::default();
    let mut pen_barrel = false;
    let kind = match packet {
        PointerPacket::Pen(pen, _) => {
            if pen.penMask & PEN_MASK_PRESSURE != 0 {
                sensors.pressure = Some(f64::from(pen.pressure) / 1024.0);
            }
            if pen.penMask & PEN_MASK_ROTATION != 0 {
                sensors.twist_degrees = Some(f64::from(pen.rotation));
            }
            if pen.penMask & (PEN_MASK_TILT_X | PEN_MASK_TILT_Y)
                == (PEN_MASK_TILT_X | PEN_MASK_TILT_Y)
            {
                sensors.angles = Some(PenAngles::TiltDegrees {
                    x: f64::from(pen.tiltX),
                    y: f64::from(pen.tiltY),
                });
            }
            pen_barrel = pen.penFlags & PEN_FLAG_BARREL != 0;
            PointerKind::Pen {
                tool: if pen.penFlags & (PEN_FLAG_ERASER | PEN_FLAG_INVERTED) != 0 {
                    PenTool::Eraser
                } else {
                    PenTool::Tip
                },
            }
        }
        PointerPacket::Touch(touch) => {
            if touch.touchMask & TOUCH_MASK_PRESSURE != 0 {
                sensors.pressure = Some(f64::from(touch.pressure) / 1024.0);
            }
            if touch.touchMask & TOUCH_MASK_CONTACTAREA != 0 {
                let contact = touch.rcContactRaw;
                sensors.contact_size = Some((
                    f64::from(contact.right) - f64::from(contact.left),
                    f64::from(contact.bottom) - f64::from(contact.top),
                ));
            }
            PointerKind::Touch
        }
        PointerPacket::Plain(info) => match info.pointerType {
            PT_MOUSE => PointerKind::Mouse,
            PT_TOUCHPAD => PointerKind::Trackpad,
            _ => PointerKind::Unknown,
        },
    };
    let sensors = sensors.normalize_driver_readings();
    let mut buttons = PointerButtons::NONE;
    for (flag, button) in [
        (POINTER_FLAG_FIRSTBUTTON, PointerButton::PRIMARY),
        (POINTER_FLAG_SECONDBUTTON, PointerButton::SECONDARY),
        (POINTER_FLAG_THIRDBUTTON, PointerButton::AUXILIARY),
        (POINTER_FLAG_FOURTHBUTTON, PointerButton::BACK),
        (POINTER_FLAG_FIFTHBUTTON, PointerButton::FORWARD),
    ] {
        if flags & flag.0 != 0 {
            buttons = buttons.with(button);
        }
    }
    if pen_barrel {
        buttons = buttons.with(PointerButton::SECONDARY);
    }
    let change = button_change(native.ButtonChangeType);
    // A DOWN or UP that names no button is the primary's.
    let changed = change.map_or(PointerButton::PRIMARY, |(button, _)| button);
    // ENTER can follow DOWN while both notifications refer to the same native
    // packet: its cached ButtonChangeType is not a second press.
    let action = if message == WM_POINTERENTER {
        ReadingAction::Enter
    } else if message == WM_POINTERLEAVE {
        ReadingAction::Leave
    } else if flags & POINTER_FLAG_CANCELED.0 != 0 {
        ReadingAction::Cancel(NativeCancel::Platform)
    } else if change.is_some_and(|(_, down)| down) || message == WM_POINTERDOWN {
        ReadingAction::Press(changed)
    } else if change.is_some_and(|(_, down)| !down) || message == WM_POINTERUP {
        ReadingAction::Release(changed)
    } else {
        ReadingAction::Move
    };
    let time = ReadingTime {
        coarse: NativeTime::TickMillis {
            tick: native.dwTime,
            observed_ms: moment.now_ms,
        },
        counter: (native.PerformanceCount != 0).then_some(QpcTicks(native.PerformanceCount)),
    };
    let mut reading = NativeReading::new(
        pointer_contact(kind == PointerKind::Mouse, native.pointerId),
        kind,
        action,
        time,
    )
    .on(moment.surface)
    .at_device(
        screen.0 + f64::from(moment.client_offset.x),
        screen.1 + f64::from(moment.client_offset.y),
        moment.scale,
    )
    .with_primary(flags & POINTER_FLAG_PRIMARY.0 != 0)
    .with_buttons(buttons)
    .with_modifiers(moment.modifiers)
    .with_sensors(sensors);
    if !native.sourceDevice.is_invalid() {
        reading = reading.from_device(NativeDevice(native.sourceDevice.0 as usize as u64));
    }
    reading
}

/// Native history is newest first and includes current. Read it before any
/// The button a pointer packet's `ButtonChangeType` names and whether it
/// went down; `None` when no button changed.
fn button_change(change: POINTER_BUTTON_CHANGE_TYPE) -> Option<(PointerButton, bool)> {
    Some(match change {
        POINTER_CHANGE_FIRSTBUTTON_DOWN => (PointerButton::PRIMARY, true),
        POINTER_CHANGE_FIRSTBUTTON_UP => (PointerButton::PRIMARY, false),
        POINTER_CHANGE_SECONDBUTTON_DOWN => (PointerButton::SECONDARY, true),
        POINTER_CHANGE_SECONDBUTTON_UP => (PointerButton::SECONDARY, false),
        POINTER_CHANGE_THIRDBUTTON_DOWN => (PointerButton::AUXILIARY, true),
        POINTER_CHANGE_THIRDBUTTON_UP => (PointerButton::AUXILIARY, false),
        POINTER_CHANGE_FOURTHBUTTON_DOWN => (PointerButton::BACK, true),
        POINTER_CHANGE_FOURTHBUTTON_UP => (PointerButton::BACK, false),
        POINTER_CHANGE_FIFTHBUTTON_DOWN => (PointerButton::FORWARD, true),
        POINTER_CHANGE_FIFTHBUTTON_UP => (PointerButton::FORWARD, false),
        _ => return None,
    })
}

/// Assemble `packets`, newest first, as `message`: an update carries the older
/// ones as its coalesced batch.
pub(super) fn assemble_history(
    registry: &mut ContactRegistry,
    batch: &mut MoveBatch,
    packets: impl IntoIterator<IntoIter: DoubleEndedIterator<Item = PointerPacket>>,
    message: u32,
    moment: Moment,
) -> Assembled {
    let mut packets = packets.into_iter();
    let Some(current) = packets.next() else {
        return Assembled::new();
    };
    let current = pointer_reading(current, message, moment);
    if message == WM_POINTERUPDATE {
        for older in packets.rev() {
            batch.push_coalesced(pointer_reading(older, message, moment));
        }
    }
    batch
        .decode(registry, &current)
        .unwrap_or_else(DecodeError::into_inputs)
}
