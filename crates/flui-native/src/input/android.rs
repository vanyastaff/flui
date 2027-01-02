//! The Android host's input: `MotionEvent`s copied into plain facts for the
//! translation in `motion`, and `KeyEvent`s into the owned keyboard
//! vocabulary.
//!
//! - [`keys`]: the decidable half of the key translation; built on every
//!   target and public, hidden from the documentation, for the backend
//!   conformance table in `tests/`;
//! - `motion`: `MotionEvent`s as plain facts, decoded into owned pointer
//!   input; `scroll`: the scroll factors' failure policy. Both are pure, built
//!   for Android and for tests on every host;
//! - the rest needs the NDK or the JVM: reading the event's fields,
//!   discovering its device's motion ranges and reading the scroll factors
//!   through Java.

#[doc(hidden)]
pub mod keys {
    //! The decidable half of the Android backend's key translation: which
    //! physical key a scan code names, the named
    //! keys the key-code table leaves unnamed, which meta state a key's
    //! character is looked up with, and which key belongs to the input method.
    //!
    //! `KEYCODE_MENU` is the Menu key of a phone's keyboard and of every PC
    //! keyboard attached to it, the key that opens the focused item's context
    //! menu on Android (`ShowContextMenuIntent`'s Android binding); the table
    //! gives it a physical code only, so it is named here.
    //!
    //! Android's `KeyCharacterMap.get` answers no character while Control or
    //! Meta is held, so Ctrl+X would reach a shortcut as an unidentified key. A
    //! key's logical value is the character it types without those modifiers,
    //! as on every other backend: Shift, Alt (the alternate characters the
    //! device's map assigns it), Caps Lock and Num Lock still choose it, and the
    //! event carries Control and Meta as modifiers beside it.
    //!
    //! Cfg-free plain values, so Linux CI pins them; the FFI half below reads
    //! the map through JNI.

    #![forbid(unsafe_code)]

    use flui_platform::input::keyboard::{Code, ImeComposition, Modifiers, NamedKey};

    use crate::input::physical_keys::code_of_evdev;

    /// A key the native queue delivers while the input method composes, and that
    /// leaves the text alone ([`edits_text`]), belongs to the input method.
    /// Android hands every key to the input method before native code
    /// (`NativePreImeInputStage` pre-dispatches it), so a key that reaches FLUI
    /// during a composition is one the input method passed on; it arrives marked
    /// [`ImeComposition::Active`] so no shortcut, focus traversal or drag
    /// cancellation takes it from the composition.
    #[must_use]
    pub const fn key_composition(composing: bool) -> ImeComposition {
        if composing {
            ImeComposition::Active
        } else {
            ImeComposition::Inactive
        }
    }

    /// Whether the key of `keycode` acts on a field's text or caret: it types,
    /// deletes, breaks the line, or moves the caret or the focus.
    ///
    /// Android offers a key to the input method first, so one that arrives
    /// while it composes is one it declined, which a `TextView` takes. Such a
    /// key ends the composition and is then the field's. Every other key keeps
    /// it: Escape belongs to the composition, and a modifier or a volume key
    /// has nothing to do with the text.
    #[must_use]
    pub const fn edits_text(keycode: i32) -> bool {
        matches!(
            keycode,
            // The digits, `*`, `#` and the arrows.
            7..=22
            // The letters, comma and period; Tab and Space.
            | 29..=56 | 61 | 62
            // Enter, Backspace, the punctuation keys and `@`; Plus.
            | 66..=77 | 81
            // Page Up and Down, Delete, Home and End.
            | 92 | 93 | 112 | 122 | 123
            // A remote's OK, Clear, Cut and Paste.
            | 23 | 28 | 277 | 279
            // The numeric keypad, and the yen and ro keys of a JIS keyboard.
            | 144..=163 | 216 | 217
        )
    }

    /// The physical key of a key event whose `KeyEvent.getScanCode` is
    /// `scan_code`: the one the kernel's code names, or `by_key_code` where it
    /// names none, as for an event an input method or a tool made (0).
    ///
    /// The key code is no position: a keyboard's layout may move it, and with a
    /// French one the key at Q reports `KEYCODE_A`. It does name the two keys
    /// whose scan code Android reads otherwise than a PC (`Generic.kl`).
    #[must_use]
    pub fn physical_key(scan_code: i32, by_key_code: impl FnOnce() -> Code) -> Code {
        if matches!(scan_code, SCAN_MEDIA_STOP | SCAN_HEADSET_HOOK) {
            return by_key_code();
        }
        match u32::try_from(scan_code).map_or(Code::Unidentified, code_of_evdev) {
            Code::Unidentified => by_key_code(),
            code => code,
        }
    }

    /// `KEY_STOP`, which a remote's Stop sends: a browser's Stop on a PC.
    const SCAN_MEDIA_STOP: i32 = 128;
    /// `KEY_MEDIA`, which a headset's button sends: the media player's key of a
    /// PC keyboard.
    const SCAN_HEADSET_HOOK: i32 = 226;

    /// `KeyEvent.KEYCODE_MENU`.
    pub const KEYCODE_MENU: i32 = 82;
    /// `KeyEvent.KEYCODE_DPAD_CENTER`, a remote's or a directional pad's OK.
    const KEYCODE_DPAD_CENTER: i32 = 23;
    /// `KeyEvent.KEYCODE_CLEAR`.
    const KEYCODE_CLEAR: i32 = 28;
    /// `KeyEvent.KEYCODE_SYM`.
    const KEYCODE_SYM: i32 = 63;
    /// `KeyEvent.KEYCODE_SYSRQ`, Print Screen.
    const KEYCODE_SYSRQ: i32 = 120;
    /// `KeyEvent.KEYCODE_BREAK`, Pause.
    const KEYCODE_BREAK: i32 = 121;
    /// `KeyEvent.KEYCODE_NUMPAD_ENTER`, to which the key map gives a newline.
    const KEYCODE_NUMPAD_ENTER: i32 = 160;
    /// `KeyEvent.KEYCODE_BOOKMARK`.
    const KEYCODE_BOOKMARK: i32 = 174;
    /// `KeyEvent.KEYCODE_HELP`.
    const KEYCODE_HELP: i32 = 259;
    /// `KeyEvent.KEYCODE_CUT`.
    const KEYCODE_CUT: i32 = 277;
    /// `KeyEvent.KEYCODE_COPY`.
    const KEYCODE_COPY: i32 = 278;
    /// `KeyEvent.KEYCODE_PASTE`.
    const KEYCODE_PASTE: i32 = 279;

    /// The named key `keycode` is where the key-code table names none, or
    /// `None` when it is a character key or unknown.
    #[must_use]
    pub const fn unnamed_key(keycode: i32) -> Option<NamedKey> {
        match keycode {
            KEYCODE_MENU => Some(NamedKey::ContextMenu),
            KEYCODE_DPAD_CENTER | KEYCODE_NUMPAD_ENTER => Some(NamedKey::Enter),
            KEYCODE_CLEAR => Some(NamedKey::Clear),
            KEYCODE_SYM => Some(NamedKey::Symbol),
            KEYCODE_SYSRQ => Some(NamedKey::PrintScreen),
            KEYCODE_BREAK => Some(NamedKey::Pause),
            KEYCODE_BOOKMARK => Some(NamedKey::BrowserFavorites),
            KEYCODE_HELP => Some(NamedKey::Help),
            KEYCODE_CUT => Some(NamedKey::Cut),
            KEYCODE_COPY => Some(NamedKey::Copy),
            KEYCODE_PASTE => Some(NamedKey::Paste),
            _ => None,
        }
    }

    /// `KeyEvent.META_CTRL_ON`, `META_CTRL_LEFT_ON` and `META_CTRL_RIGHT_ON`.
    const META_CTRL_MASK: u32 = 0x0000_7000;
    /// `KeyEvent.META_META_ON`, `META_META_LEFT_ON` and `META_META_RIGHT_ON`.
    const META_META_MASK: u32 = 0x0007_0000;

    /// The meta state to look a key's character up with, for an event whose
    /// meta state is `meta_state`: Control and Meta left out.
    #[must_use]
    pub const fn character_meta_state(meta_state: u32) -> u32 {
        meta_state & !(META_CTRL_MASK | META_META_MASK)
    }

    /// `KeyEvent.META_SHIFT_ON` and the other flags of a meta state that stand
    /// for a modifier or a lock. `KeyEvent.normalizeMetaState` sets each beside
    /// the flag of the side that is held.
    mod meta {
        pub(super) const SHIFT_ON: u32 = 0x1;
        pub(super) const ALT_ON: u32 = 0x2;
        pub(super) const SYM_ON: u32 = 0x4;
        pub(super) const FUNCTION_ON: u32 = 0x8;
        pub(super) const CTRL_ON: u32 = 0x1000;
        pub(super) const META_ON: u32 = 0x1_0000;
        pub(super) const CAPS_LOCK_ON: u32 = 0x10_0000;
        pub(super) const NUM_LOCK_ON: u32 = 0x20_0000;
        pub(super) const SCROLL_LOCK_ON: u32 = 0x40_0000;
    }

    /// The modifiers a key's or a motion's `getMetaState` states.
    ///
    /// The right Alt reads as Alt, never as [`Modifiers::ALT_GRAPH`]: the
    /// device's key map decides whether that key is AltGr, and the state does
    /// not say.
    #[must_use]
    pub fn modifiers_of_meta_state(meta_state: u32) -> Modifiers {
        [
            (meta::SHIFT_ON, Modifiers::SHIFT),
            (meta::ALT_ON, Modifiers::ALT),
            (meta::SYM_ON, Modifiers::SYMBOL),
            (meta::FUNCTION_ON, Modifiers::FN),
            (meta::CTRL_ON, Modifiers::CONTROL),
            (meta::META_ON, Modifiers::META),
            (meta::CAPS_LOCK_ON, Modifiers::CAPS_LOCK),
            (meta::NUM_LOCK_ON, Modifiers::NUM_LOCK),
            (meta::SCROLL_LOCK_ON, Modifiers::SCROLL_LOCK),
        ]
        .into_iter()
        .filter(|(flag, _)| meta_state & flag != 0)
        .fold(Modifiers::NONE, |held, (_, modifier)| held | modifier)
    }

    #[cfg(any(target_os = "android", test))]
    pub(crate) use dead::{DeadChars, DeadKeyComposer, MappedChar};

    #[cfg(any(target_os = "android", test))]
    mod dead {
        use flui_platform::input::keyboard::{Key, NamedKey};

        /// What a character key's map entry gives under the event's meta
        /// state: `KeyCharacterMap.get`'s answer, without the JNI type.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum MappedChar {
            /// The key types this character.
            Text(char),
            /// The key is a dead key for this spacing accent (`´`, `^`, `¨`):
            /// `COMBINING_ACCENT` set, the accent in the low bits.
            Accent(char),
            /// The map gives the key no character.
            Nothing,
        }

        /// The device's key map composing an accent with a base character:
        /// `KeyCharacterMap.getDeadChar`, which answers the accent itself
        /// for a space or the same accent again.
        pub(crate) trait DeadChars {
            /// The character `accent` composes with `base`, or `None` when
            /// the pair composes nothing.
            fn dead_char(&self, accent: char, base: char) -> Option<char>;
        }

        /// The accent a hardware dead key leaves pending, and what the next
        /// key types with it.
        ///
        /// Android hands a native activity the raw key events: the
        /// composition `TextView`'s key listener does for a hardware dead
        /// key is the application's to do, so without this a dead key typed
        /// nothing and the letter after it arrived bare. A dead key reports
        /// [`Key::Dead`] with its accent and leaves it pending; the next
        /// character key types the composed character, or the accent
        /// followed by the character when the pair composes nothing (as
        /// Windows and macOS type it), so no keystroke is lost. A second
        /// dead key replaces the pending accent unless the two compose. A
        /// key that types nothing (an arrow, Enter, Escape) drops the
        /// accent, and so do a Control or Meta chord (the shortcut fires as on
        /// every other host) and an input method's composition; a modifier
        /// keeps it, so Shift can choose the base letter.
        #[derive(Debug, Default)]
        pub(crate) struct DeadKeyComposer {
            pending: Option<char>,
        }

        impl DeadKeyComposer {
            /// The key a character key's first press reports, given what it
            /// maps to; the pending accent is taken or replaced.
            pub(crate) fn press(&mut self, mapped: MappedChar, map: &impl DeadChars) -> Key {
                match (self.pending.take(), mapped) {
                    (None, MappedChar::Text(character)) => Key::character(character.to_string()),
                    (_, MappedChar::Nothing) => Key::Named(NamedKey::Unidentified),
                    (None, MappedChar::Accent(accent)) => {
                        self.pending = Some(accent);
                        Key::Dead(Some(accent))
                    }
                    (Some(pending), MappedChar::Text(base)) => match map.dead_char(pending, base) {
                        Some(composed) => Key::character(composed.to_string()),
                        None => Key::character(String::from_iter([pending, base])),
                    },
                    (Some(pending), MappedChar::Accent(accent)) => {
                        if let Some(composed) = map.dead_char(pending, accent) {
                            Key::character(composed.to_string())
                        } else {
                            self.pending = Some(accent);
                            Key::Dead(Some(accent))
                        }
                    }
                }
            }

            /// The key a repeat or a release reports: what it maps to, with
            /// the pending accent left as it is.
            pub(crate) fn unchanged(mapped: MappedChar) -> Key {
                match mapped {
                    MappedChar::Text(character) => Key::character(character.to_string()),
                    MappedChar::Accent(accent) => Key::Dead(Some(accent)),
                    MappedChar::Nothing => Key::Named(NamedKey::Unidentified),
                }
            }

            /// Something that is not typing ends the pending accent: a
            /// Control or Meta chord (a shortcut, which the accent must not
            /// turn into text), or an input method's composition.
            pub(crate) fn interrupt(&mut self) {
                self.pending = None;
            }

            /// A named key went down: one that types nothing drops the
            /// pending accent, a modifier keeps it.
            pub(crate) fn named(&mut self, key: NamedKey) {
                let modifier = matches!(
                    key,
                    NamedKey::Shift
                        | NamedKey::Control
                        | NamedKey::Alt
                        | NamedKey::AltGraph
                        | NamedKey::Meta
                        | NamedKey::CapsLock
                        | NamedKey::NumLock
                        | NamedKey::Fn
                        | NamedKey::Symbol
                );
                if !modifier {
                    self.pending = None;
                }
            }
        }
    }

    #[cfg(test)]
    mod tests;
}

#[cfg(any(target_os = "android", test))]
pub(crate) mod motion {
    //! Android `MotionEvent`s as plain facts, decoded into owned pointer input.
    //!
    //! The Android backend copies each event out of the NDK into a [`Motion`]
    //! and hands it to [`AndroidMotion`], which makes the readings the shared
    //! [`ContactRegistry`] decodes. Nothing here names an Android type, so Linux
    //! CI runs the translation the device runs.
    //!
    //! Coordinates and contact axes are physical pixels; assembly divides them
    //! by the window scale once. Sensor presence comes from the device's motion
    //! ranges ([`DeviceCapabilities`]), not from whether an axis reads zero.
    //!
    //! What the translation decides, beyond copying fields:
    //!
    //! - **A hover exit before a press is not a leave.** Android ends a hover
    //!   with `ACTION_HOVER_EXIT` at the instant the pen or cursor goes down, and
    //!   starts one again with `ACTION_HOVER_ENTER` when it lifts. The exit is
    //!   held until the next event: a press from the same device at the same
    //!   time continues the hovering contact, so a pen keeps one pointer identity
    //!   from hover through contact and back; any other event delivers it as a
    //!   leave first, and so does an owner turn [`EXIT_GRACE`] after it with no
    //!   event in between ([`AndroidMotion::finish_drain`]): the press may reach
    //!   the queue a turn after its exit, and a pen leaving range sends nothing
    //!   more. An enter for a contact the registry still holds is a move.
    //! - **A touchpad is recognized by its source.** A touchpad in pointer mode
    //!   reports finger tools from [`SOURCE_MOUSE`] (Android 14's gesture
    //!   converter). Its hovering finger is a cursor, delivered as the mouse. Its
    //!   gestures arrive as fake fingers placed around the cursor, which are
    //!   not touches: a press whose first pointer carries a pinch factor opens a
    //!   pinch, delivered as `PanZoom` scale about the cursor; a press without
    //!   one opens a two-finger scroll, delivered as phased `Scroll` from the
    //!   cursor by the gesture's scroll distance; a press with a swipe finger
    //!   count is a three- or four-finger swipe, which the system navigates with
    //!   and FLUI does not translate. The classification reads the gesture axes
    //!   (`AXIS_GESTURE_*`, API 34) rather than `getClassification`, which the
    //!   NDK event wrapper does not expose.

    #![forbid(unsafe_code)]

    use rustc_hash::FxHashMap;
    use std::time::Duration;

    use flui_foundation::geometry::DevicePixelRatio;
    use flui_platform::EventTime;
    use flui_platform::input::capabilities::PointerKindSet;
    use flui_platform::input::keyboard::Modifiers;
    use flui_platform::input::pointer::{
        MotionAcceleration, MotionDelta, PenTool, PointerButton, PointerButtons, PointerEvent,
        PointerKind, ScrollDelta, ScrollInversion, ScrollPhase, ScrollPrecision, ScrollUnit,
    };
    use web_time::Instant;

    use crate::version::gate::android::{AndroidApi, TouchpadGestures};

    use crate::input::assembly::{
        Assembled, ContactRegistry, ContactScroll, DecodeError, GestureComponent, GestureDelta,
        GesturePhase, GestureReading, MoveBatch, NativeCancel, NativeContact, NativeDevice,
        NativeReading, NativeSurface, PenAngles, RawSensors, ReadingAction, ReadingTime,
        ScrollPhases, ScrollReading, decode,
    };
    use crate::input::scroll::{WheelAmount, wheel_step};
    use flui_platform::PlatformInput;

    /// `InputDevice.SOURCE_MOUSE`. A touchpad in pointer mode reports from it.
    pub const SOURCE_MOUSE: u32 = 0x0000_2002;

    /// `InputDevice.SOURCE_MOUSE_RELATIVE` (API 26): the mouse while the
    /// window holds pointer capture; its axes are motion, not a position.
    pub const SOURCE_MOUSE_RELATIVE: u32 = 0x0002_0004;

    /// `InputDevice.SOURCE_TOUCHPAD`: a touchpad while the window holds pointer
    /// capture; its axes are places on the touchpad, not in the window.
    pub const SOURCE_TOUCHPAD: u32 = 0x0010_0008;

    /// `InputDevice.SOURCE_TOUCH_NAVIGATION`: a touch pad that steers the focus,
    /// a remote's or a car's, whose events name `SOURCE_TOUCHPAD` too
    /// (`TouchInputMapper::configureInputDevice`), with a capture or without.
    const SOURCE_TOUCH_NAVIGATION: u32 = 0x0020_0000;

    /// `InputDevice.SOURCE_CLASS_POINTER`, the bit of every source whose axes
    /// are a place in the window.
    const SOURCE_CLASS_POINTER: u32 = 0x2;

    /// How long a hover exit waits for the press it may continue into before it
    /// is delivered as a leave: a few owner turns at the backend's 16 ms poll,
    /// against the microseconds between the two in the dispatcher.
    pub const EXIT_GRACE: Duration = Duration::from_millis(40);

    /// The Android activity's one input surface.
    const SURFACE: NativeSurface = NativeSurface(0);

    /// The contact label of a touchpad pinch, apart from every pointer id.
    const PINCH: NativeContact = NativeContact(u64::MAX);

    /// `MotionEvent` action codes, as the backend reads them.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum MotionAction {
        /// `ACTION_DOWN`.
        Down,
        /// `ACTION_UP`.
        Up,
        /// `ACTION_MOVE`.
        Move,
        /// `ACTION_CANCEL`.
        Cancel,
        /// `ACTION_POINTER_DOWN`.
        PointerDown,
        /// `ACTION_POINTER_UP`.
        PointerUp,
        /// `ACTION_HOVER_ENTER`.
        HoverEnter,
        /// `ACTION_HOVER_MOVE`.
        HoverMove,
        /// `ACTION_HOVER_EXIT`.
        HoverExit,
        /// `ACTION_SCROLL`.
        Scroll,
        /// `ACTION_BUTTON_PRESS`.
        ButtonPress,
        /// `ACTION_BUTTON_RELEASE`.
        ButtonRelease,
        /// Any other action, which delivers nothing.
        Other,
    }

    impl MotionAction {
        /// The action of a `MotionEvent.getActionMasked` code.
        ///
        /// Samsung's dispatcher renames the touches of an S Pen whose side
        /// button is held: 211 for down, 212 up, 213 move and 214 cancel (the
        /// values Chromium's `SPenSupport` has from Samsung). No code of
        /// Android's own is near them.
        #[must_use]
        pub fn from_code(code: u32) -> Self {
            match code {
                0 | 211 => Self::Down,
                1 | 212 => Self::Up,
                2 | 213 => Self::Move,
                3 | 214 => Self::Cancel,
                5 => Self::PointerDown,
                6 => Self::PointerUp,
                7 => Self::HoverMove,
                8 => Self::Scroll,
                9 => Self::HoverEnter,
                10 => Self::HoverExit,
                11 => Self::ButtonPress,
                12 => Self::ButtonRelease,
                _ => Self::Other,
            }
        }
    }

    /// `MotionEvent` tool types.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    #[non_exhaustive]
    pub enum Tool {
        /// `TOOL_TYPE_FINGER`.
        Finger,
        /// `TOOL_TYPE_STYLUS`.
        Stylus,
        /// `TOOL_TYPE_ERASER`.
        Eraser,
        /// `TOOL_TYPE_MOUSE`.
        Mouse,
        /// `TOOL_TYPE_UNKNOWN` and any other.
        Unknown,
    }

    /// `MotionEvent` button bits.
    pub mod button {
        /// `BUTTON_PRIMARY`.
        pub const PRIMARY: u32 = 0x01;
        /// `BUTTON_SECONDARY`.
        pub const SECONDARY: u32 = 0x02;
        /// `BUTTON_TERTIARY`.
        pub const TERTIARY: u32 = 0x04;
        /// `BUTTON_BACK`.
        pub const BACK: u32 = 0x08;
        /// `BUTTON_FORWARD`.
        pub const FORWARD: u32 = 0x10;
        /// `BUTTON_STYLUS_PRIMARY`.
        pub const STYLUS_PRIMARY: u32 = 0x20;
        /// `BUTTON_STYLUS_SECONDARY`.
        pub const STYLUS_SECONDARY: u32 = 0x40;
    }

    /// The motion axes whose ranges decide which sensors a device reports.
    pub mod axis {
        /// `AXIS_PRESSURE`.
        pub const PRESSURE: u32 = 2;
        /// `AXIS_TOUCH_MAJOR`.
        pub const TOUCH_MAJOR: u32 = 4;
        /// `AXIS_TOUCH_MINOR`.
        pub const TOUCH_MINOR: u32 = 5;
        /// `AXIS_ORIENTATION`.
        pub const ORIENTATION: u32 = 8;
        /// `AXIS_DISTANCE`.
        pub const DISTANCE: u32 = 24;
        /// `AXIS_TILT`.
        pub const TILT: u32 = 25;
        /// Every axis the decoder asks a device's motion ranges about.
        pub const SENSORS: [u32; 6] = [
            PRESSURE,
            TOUCH_MAJOR,
            TOUCH_MINOR,
            DISTANCE,
            TILT,
            ORIENTATION,
        ];
    }

    /// One pointer's axis values at one instant, as the event reports them.
    #[derive(Debug, Clone, Copy, Default, PartialEq)]
    pub struct Axes {
        /// `AXIS_X`, physical pixels.
        pub x: f32,
        /// `AXIS_Y`, physical pixels.
        pub y: f32,
        /// `AXIS_PRESSURE`.
        pub pressure: f32,
        /// `AXIS_TOUCH_MAJOR`, physical pixels.
        pub touch_major: f32,
        /// `AXIS_TOUCH_MINOR`, physical pixels.
        pub touch_minor: f32,
        /// `AXIS_TILT`, radians from the screen normal.
        pub tilt: f32,
        /// `AXIS_DISTANCE`, hover distance above the screen.
        pub distance: f32,
        /// `AXIS_ORIENTATION`, radians clockwise from up.
        pub orientation: f32,
        /// `AXIS_HSCROLL`.
        pub hscroll: f32,
        /// `AXIS_VSCROLL`.
        pub vscroll: f32,
        /// `AXIS_GESTURE_SCROLL_X_DISTANCE`, physical pixels.
        pub gesture_scroll_x: f32,
        /// `AXIS_GESTURE_SCROLL_Y_DISTANCE`, physical pixels.
        pub gesture_scroll_y: f32,
        /// `AXIS_GESTURE_PINCH_SCALE_FACTOR`, the scale since the last event.
        pub pinch_scale: f32,
        /// `AXIS_GESTURE_SWIPE_FINGER_COUNT`.
        pub swipe_fingers: f32,
    }

    /// One pointer of an event: its id, tool, current axes and the historical
    /// samples batched before them, oldest first.
    #[derive(Debug, Clone, PartialEq)]
    pub struct PointerFacts<'a> {
        /// `getPointerId`.
        pub id: i32,
        /// `getToolType`.
        pub tool: Tool,
        /// The current values.
        pub axes: Axes,
        /// `getHistorical*`, each with its time.
        pub history: &'a [(EventTime, Axes)],
    }

    /// One `MotionEvent`, copied out of the NDK.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Motion<'a> {
        /// `getDeviceId`.
        pub device: i32,
        /// `getSource`.
        pub source: u32,
        /// The action, without its pointer index.
        pub action: MotionAction,
        /// The index of the pointer the action is about.
        pub action_index: usize,
        /// `getActionButton`.
        pub action_button: u32,
        /// `getButtonState`.
        pub buttons: u32,
        /// `FLAG_CANCELED` (API 33): the pointer an `ACTION_POINTER_UP` lifts
        /// was cancelled (a rejected palm), not released.
        pub canceled: bool,
        /// `getMetaState`, as owned modifiers.
        pub modifiers: Modifiers,
        /// `getEventTime`; `None` when it is not a time.
        pub time: Option<EventTime>,
        /// Every pointer, in index order.
        pub pointers: &'a [PointerFacts<'a>],
    }

    /// The axes a device's motion ranges say it reports, for one source.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct DeviceCapabilities {
        /// The source the ranges were read for.
        pub source: u32,
        /// One bit per axis id.
        pub axes: u64,
        /// `(min, max)` motion range bits of `AXIS_DISTANCE` when reported by
        /// the device. Stored as IEEE-754 bits so `DeviceCapabilities` keeps `Eq`.
        distance_range_bits: Option<(u32, u32)>,
    }

    impl DeviceCapabilities {
        /// Ranges for `axes` of `source`.
        #[must_use]
        pub fn new(source: u32, axes: impl IntoIterator<Item = u32>) -> Self {
            Self {
                source,
                axes: axes
                    .into_iter()
                    .filter(|axis| *axis < 64)
                    .fold(0, |bits, axis| bits | (1_u64 << axis)),
                distance_range_bits: None,
            }
        }

        /// Record the `(min, max)` motion range of `AXIS_DISTANCE` so raw
        /// hover distances normalize to `[0, 1]`.
        #[must_use]
        pub const fn with_distance_range(mut self, min: f32, max: f32) -> Self {
            self.distance_range_bits = Some((min.to_bits(), max.to_bits()));
            self
        }

        /// The `(min, max)` motion range of `AXIS_DISTANCE`, if recorded.
        #[must_use]
        pub const fn distance_range(self) -> Option<(f32, f32)> {
            match self.distance_range_bits {
                Some((min, max)) => Some((f32::from_bits(min), f32::from_bits(max))),
                None => None,
            }
        }

        /// Whether the device reports `axis`.
        #[must_use]
        pub const fn has(self, axis: u32) -> bool {
            axis < 64 && self.axes & (1_u64 << axis) != 0
        }
    }

    /// Whether an event of `source` doing `action` needs its device's Java query,
    /// given the capabilities `cached` for its device id. Only moves (in contact
    /// or hovering, the events at the sample rate) use the cache; every other
    /// event queries again, so a device the OS removed or reconfigured is seen at
    /// the press that starts a sequence and at the lift, exit or cancel that ends
    /// one (a device reset cancels its open sequences). A source the cache was
    /// not read for queries.
    #[must_use]
    pub fn needs_device_query(
        cached: Option<DeviceCapabilities>,
        source: u32,
        action: MotionAction,
    ) -> bool {
        match cached {
            Some(cached) if cached.source == source => {
                !matches!(action, MotionAction::Move | MotionAction::HoverMove)
            }
            _ => true,
        }
    }

    /// What the backend's Java query found about an event's device.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum DeviceDiscovery {
        /// The device exists; `replaced` when the OS replaced its object since
        /// the last event (a reconfiguration), which ends its contacts.
        Present {
            /// Its motion ranges.
            capabilities: DeviceCapabilities,
            /// Whether it replaced the device the decoder knew by that id.
            replaced: bool,
        },
        /// No device has the id any longer.
        Removed,
        /// The query failed: the event is delivered without device or sensors.
        Unavailable,
    }

    /// An exit held until the next event shows whether it continues into a press.
    #[derive(Debug, Clone, Copy)]
    struct PendingExit {
        device: i32,
        time: EventTime,
        reading: NativeReading,
        held_at: Instant,
    }

    /// A touchpad gesture open on one device.
    #[derive(Debug, Clone, Copy)]
    enum TouchpadGesture {
        /// A pinch about `focal`, in physical pixels.
        Pinch { focal: (f64, f64) },
        /// A two-finger scroll from the cursor `cursor`.
        Scroll { cursor: NativeContact },
        /// A three- or four-finger swipe, not translated.
        Swipe,
    }

    /// The cursor, which every mouse and touchpad of the screen moves, where it
    /// last was in physical pixels.
    #[derive(Debug, Clone, Copy)]
    struct Cursor {
        contact: NativeContact,
        position: (f64, f64),
    }

    /// Input state for the Android window owner: contact and device identity
    /// from the shared pointer assembly, and what the translation holds between
    /// events.
    #[derive(Debug)]
    pub struct AndroidMotion {
        contacts: ContactRegistry,
        devices: FxHashMap<i32, DeviceCapabilities>,
        batch: MoveBatch,
        last_time: Option<EventTime>,
        pending_exit: Option<PendingExit>,
        gestures: FxHashMap<i32, TouchpadGesture>,
        cursor: Option<Cursor>,
        /// Whether the window holds the pointer capture.
        captured: bool,
        /// Where each finger of a captured touchpad is, in its own units, by
        /// device and pointer id.
        fingers: FxHashMap<(i32, i32), (f64, f64)>,
        scrolling: ScrollPhases,
        /// The system, whose release says which buttons it sends as keys.
        api: AndroidApi,
    }

    /// The label of a native device id, preserving its sign bits injectively.
    #[must_use]
    pub fn native_device(id: i32) -> NativeDevice {
        NativeDevice(u64::from(u32::from_ne_bytes(id.to_ne_bytes())))
    }

    /// Whether events from `source` with `tool` are a touchpad in pointer mode.
    #[must_use]
    pub const fn is_touchpad(source: u32, tool: Tool) -> bool {
        source & SOURCE_MOUSE == SOURCE_MOUSE && matches!(tool, Tool::Finger)
    }

    /// Whether a mouse wheel's packet is a click of the wheel.
    ///
    /// The input reader puts one detent on the axis as ±1, more where the wheel turns fast, and a
    /// high-resolution wheel's part of one as a fraction. A part is told from a click by its size
    /// alone, so one of a wheel turned fast enough to be multiplied past 1 reads as a click.
    #[must_use]
    pub fn wheel_precision(axes: &Axes) -> ScrollPrecision {
        if axes.hscroll.abs().max(axes.vscroll.abs()) >= 1.0 {
            ScrollPrecision::Notched
        } else {
            ScrollPrecision::Unknown
        }
    }

    /// `InputDevice.SOURCE_TOUCHSCREEN`.
    pub const SOURCE_TOUCHSCREEN: u32 = 0x0000_1002;

    /// The `MotionEvent` action code a touch-exploration hover hands the
    /// accessibility adapter (`ACTION_HOVER_ENTER`, `_MOVE` or `_EXIT`). A
    /// finger hovers over the touchscreen only while TalkBack's explore by
    /// touch turns touches into hovers (ADR-0255 decision 3); any other event,
    /// a pen's or a mouse's hover included, is `None` and reaches the window
    /// as input.
    #[must_use]
    pub const fn touch_exploration(action: MotionAction, tool: Tool, source: u32) -> Option<i32> {
        if source & SOURCE_TOUCHSCREEN != SOURCE_TOUCHSCREEN || !matches!(tool, Tool::Finger) {
            return None;
        }
        match action {
            MotionAction::HoverEnter => Some(9),
            MotionAction::HoverMove => Some(7),
            MotionAction::HoverExit => Some(10),
            _ => None,
        }
    }

    impl AndroidMotion {
        /// A decoder over `contacts`.
        #[must_use]
        pub(crate) fn with_registry(contacts: ContactRegistry, api: AndroidApi) -> Self {
            Self {
                contacts,
                devices: FxHashMap::default(),
                batch: MoveBatch::new(),
                last_time: None,
                pending_exit: None,
                gestures: FxHashMap::default(),
                cursor: None,
                captured: false,
                fingers: FxHashMap::default(),
                scrolling: ScrollPhases::default(),
                api,
            }
        }

        /// The event time of a stamp the OS put on an event: nanoseconds of
        /// uptime. `None` for a negative one, which no event has.
        #[must_use]
        pub fn event_time(&self, uptime_nanos: i64) -> Option<EventTime> {
            let uptime = Duration::from_nanos(u64::try_from(uptime_nanos).ok()?);
            Some(self.contacts.clock().at_uptime(uptime))
        }

        /// The kinds of the devices the events read so far came from.
        #[must_use]
        pub fn devices_present(&self) -> PointerKindSet {
            self.contacts.devices().present()
        }

        /// End every contact: the activity paused, lost focus or its window went
        /// away. A held exit is delivered first.
        pub fn cancel_contacts(&mut self, reason: NativeCancel) -> Assembled {
            let mut output = self.release_exit();
            self.gestures.clear();
            self.fingers.clear();
            self.scrolling.cancel_surface(SURFACE);
            if let Some(time) = self.last_time {
                output.extend(self.contacts.cancel_surface(SURFACE, time, reason));
            }
            output
        }

        /// The window was given the pointer capture (`held`) or lost it.
        ///
        /// The system tells no release of a button still pressed as the capture
        /// ends (`CursorInputMapper::reset`) and no cancel (the dispatcher
        /// tracks no captured event), so the cursor's contacts end here: what
        /// was pressed is cancelled.
        pub fn capture_changed(&mut self, held: bool) -> Assembled {
            let mut output = Assembled::new();
            if !std::mem::replace(&mut self.captured, held) || held {
                return output;
            }
            self.fingers.clear();
            let (Some(cursor), Some(time)) = (self.cursor, self.last_time) else {
                return output;
            };
            let devices: Vec<_> = self
                .devices
                .keys()
                .map(|id| Some(native_device(*id)))
                .collect();
            for device in devices.into_iter().chain([None]) {
                let open = self.contacts.pointer(SURFACE, device, cursor.contact);
                if !open.is_some_and(|open| open.kind == PointerKind::Mouse) {
                    continue;
                }
                let mut reading = NativeReading::new(
                    cursor.contact,
                    PointerKind::Mouse,
                    ReadingAction::Cancel(NativeCancel::CaptureLost),
                    ReadingTime::epoch(time),
                )
                .on(SURFACE);
                if let Some(device) = device {
                    reading = reading.from_device(device);
                }
                output.extend(
                    decode(&mut self.contacts, &reading).unwrap_or_else(DecodeError::into_inputs),
                );
            }
            output
        }

        /// At the end of an owner turn's input drain, `now`: deliver a held exit
        /// as a leave once no press has continued it for [`EXIT_GRACE`].
        pub fn finish_drain(&mut self, now: Instant) -> Assembled {
            match self.pending_exit {
                Some(pending) if now.saturating_duration_since(pending.held_at) >= EXIT_GRACE => {
                    self.release_exit()
                }
                _ => Assembled::new(),
            }
        }

        /// Deliver the held exit, if any, as a leave.
        fn release_exit(&mut self) -> Assembled {
            let Some(pending) = self.pending_exit.take() else {
                return Assembled::new();
            };
            decode(&mut self.contacts, &pending.reading).unwrap_or_else(DecodeError::into_inputs)
        }

        /// Track the device behind an event from its discovery. `None` when the
        /// event cannot be delivered (a removed device, or no device identity
        /// left); otherwise the device label its readings carry and its
        /// capabilities, both absent for a virtual device without an
        /// `InputDevice`.
        fn discover(
            &mut self,
            id: i32,
            discovery: DeviceDiscovery,
            time: EventTime,
            output: &mut Assembled,
        ) -> Option<(Option<NativeDevice>, Option<DeviceCapabilities>)> {
            let native = native_device(id);
            let had_device = self.devices.contains_key(&id);
            let replacement = match discovery {
                DeviceDiscovery::Present { replaced, .. } => replaced,
                DeviceDiscovery::Removed => true,
                DeviceDiscovery::Unavailable => false,
            };
            if replacement && self.devices.remove(&id).is_some() {
                self.gestures.remove(&id);
                self.forget_fingers(id);
                self.scrolling.remove_device(native);
                let (ended, removed) = self.contacts.remove_device(native, time);
                output.extend(ended.into_iter().map(|(_, input)| input));
                output.extend(
                    removed
                        .map(|change| PlatformInput::Pointer(PointerEvent::DeviceRemoved(change))),
                );
            }
            match discovery {
                DeviceDiscovery::Present { capabilities, .. } => {
                    if self.devices.insert(id, capabilities).is_none() {
                        // The registry refuses permanently after its final identity.
                        let added = self.contacts.add_device(native, PointerKind::Unknown, time);
                        if added.is_none() && self.contacts.devices().id(native).is_none() {
                            self.devices.remove(&id);
                            return None;
                        }
                        output.extend(added.map(|change| {
                            PlatformInput::Pointer(PointerEvent::DeviceAdded(change))
                        }));
                    }
                    Some((Some(native), Some(capabilities)))
                }
                DeviceDiscovery::Removed if had_device => None,
                // Android-generated and virtual events can have no InputDevice.
                // Preserve their contact and position, without device or sensors.
                DeviceDiscovery::Removed | DeviceDiscovery::Unavailable => Some((None, None)),
            }
        }

        /// Whether the system sends `KEYCODE_BACK` and `KEYCODE_FORWARD` beside
        /// the Back and Forward buttons of `motion`'s device. That key is the
        /// press: with the button too one click would go back twice.
        ///
        /// `CursorInputMapper` and `TouchInputMapper` send it for every device
        /// (`synthesizeButtonKeys`); the touchpad's own readers of Android 14
        /// (`TouchpadInputMapper`) send none.
        fn keys_side_buttons_of(&self, motion: &Motion<'_>) -> bool {
            let touchpad = motion.source & SOURCE_TOUCHPAD == SOURCE_TOUCHPAD
                || motion
                    .pointers
                    .first()
                    .is_some_and(|pointer| is_touchpad(motion.source, pointer.tool));
            !touchpad || self.api.since::<TouchpadGestures>().is_none()
        }

        /// The input `motion` delivers, at `scale` physical pixels per logical
        /// pixel, with wheel axes projected by `wheel`, received at `now`.
        pub fn decode(
            &mut self,
            motion: &Motion<'_>,
            scale: DevicePixelRatio,
            wheel: &dyn Fn(f32, f32) -> Option<ScrollDelta>,
            discovery: DeviceDiscovery,
            now: Instant,
        ) -> Assembled {
            let without_sides;
            let motion = if self.keys_side_buttons_of(motion) {
                const SIDES: u32 = button::BACK | button::FORWARD;
                without_sides = Motion {
                    action_button: motion.action_button & !SIDES,
                    buttons: motion.buttons & !SIDES,
                    ..motion.clone()
                };
                &without_sides
            } else {
                motion
            };
            if let Some(time) = motion.time {
                self.last_time = Some(time);
            }
            let Some(delivery_time) = motion.time.or(self.last_time) else {
                return Assembled::new();
            };
            let mut output = Assembled::new();
            if let Some(pending) = self.pending_exit.take() {
                let continues = pending.device == motion.device
                    && motion.action == MotionAction::Down
                    && motion.time == Some(pending.time);
                if !continues {
                    output.extend(
                        decode(&mut self.contacts, &pending.reading)
                            .unwrap_or_else(DecodeError::into_inputs),
                    );
                }
            }
            let Some((device, capabilities)) =
                self.discover(motion.device, discovery, delivery_time, &mut output)
            else {
                return output;
            };
            let event = Event {
                motion,
                device,
                capabilities,
                scale,
                time: delivery_time,
                received: now,
            };
            if motion.source & SOURCE_MOUSE_RELATIVE == SOURCE_MOUSE_RELATIVE
                || (motion.source & SOURCE_TOUCHPAD == SOURCE_TOUCHPAD
                    && motion.source & SOURCE_TOUCH_NAVIGATION != SOURCE_TOUCH_NAVIGATION)
            {
                // One read before the grant, or after the capture ended, is of
                // no lock.
                if self.captured {
                    self.captured(&event, wheel, &mut output);
                }
                return output;
            }
            // A stick, a rotary encoder, a trackball or a remote's touch pad
            // states no place in the window.
            if motion.source & SOURCE_CLASS_POINTER == 0 {
                return output;
            }
            let touchpad = motion
                .pointers
                .first()
                .is_some_and(|pointer| is_touchpad(motion.source, pointer.tool));
            if touchpad && self.touchpad_gesture(&event, &mut output) {
                return output;
            }
            let contacts_from = output.len();
            for (index, pointer) in motion.pointers.iter().enumerate() {
                if matches!(
                    motion.action,
                    MotionAction::Down
                        | MotionAction::PointerDown
                        | MotionAction::Up
                        | MotionAction::PointerUp
                ) && index != motion.action_index
                {
                    continue;
                }
                self.pointer(&event, pointer, touchpad, wheel, &mut output);
            }
            // The contacts one event reports were sampled together: one frame.
            if motion.pointers.len() > 1 {
                let contacts: Assembled = output.drain(contacts_from..).collect();
                output.extend(crate::input::assembly::framed([contacts]));
            }
            output
        }

        /// Decode an event of the captured pointer, while the window holds it
        /// locked: a mouse (`SOURCE_MOUSE_RELATIVE`) or a touchpad
        /// ([`SOURCE_TOUCHPAD`]).
        ///
        /// Each move of the mouse, its batched samples included, is one raw
        /// motion by the mouse's own counts, right and down positive, before
        /// the system's pointer speed. A touchpad says where its fingers are,
        /// in its own units: what they moved since its last event is the
        /// motion ([`Self::fingers_moved`]).
        ///
        /// The pointer rests where it last hovered. The system ends the hover
        /// and replaces the device as it gives the capture
        /// (`CursorInputMapper::configureOnPointerCapture`), so the pointer is
        /// entered there again: its motion, buttons and wheel go to what is
        /// under that place. A pointer that never hovered the window has no
        /// place, and its buttons and wheel deliver nothing.
        fn captured(
            &mut self,
            event: &Event<'_, '_>,
            wheel: &dyn Fn(f32, f32) -> Option<ScrollDelta>,
            output: &mut Assembled,
        ) {
            let motion = event.motion;
            let Some(pointer) = motion.pointers.first() else {
                return;
            };
            let contact = match self.cursor {
                Some(cursor) => {
                    output.extend(self.enter_at_rest(event, cursor));
                    cursor.contact
                }
                None => NativeContact(0),
            };
            if motion.source & SOURCE_TOUCHPAD == SOURCE_TOUCHPAD {
                let moved = self.fingers_moved(motion);
                output.extend(
                    moved.and_then(|moved| self.captured_motion(event, contact, event.time, moved)),
                );
                // A finger that lands or lifts presses nothing.
                if !matches!(
                    motion.action,
                    MotionAction::ButtonPress | MotionAction::ButtonRelease | MotionAction::Cancel
                ) {
                    return;
                }
            } else if matches!(motion.action, MotionAction::Move | MotionAction::HoverMove) {
                let samples = pointer
                    .history
                    .iter()
                    .map(|(time, axes)| (*time, axes))
                    .chain(std::iter::once((event.time, &pointer.axes)));
                for (time, axes) in samples {
                    let moved = (f64::from(axes.x), f64::from(axes.y));
                    output.extend(self.captured_motion(event, contact, time, moved));
                }
                return;
            }
            let Some((_, rest)) = self.contacts.position(SURFACE, event.device, contact) else {
                return;
            };
            let resting = [PointerFacts {
                id: i32::try_from(contact.0).expect("BUG: a cursor's contact is a pointer id"),
                tool: Tool::Mouse,
                axes: Axes {
                    x: rest.x as f32,
                    y: rest.y as f32,
                    ..pointer.axes
                },
                history: &[],
            }];
            let at_rest = Motion {
                source: SOURCE_MOUSE,
                pointers: &resting,
                ..motion.clone()
            };
            let event = Event {
                motion: &at_rest,
                device: event.device,
                capabilities: event.capabilities,
                scale: event.scale,
                time: event.time,
                received: event.received,
            };
            self.pointer(&event, &resting[0], false, wheel, output);
        }

        /// Open the contact of `cursor` where it last hovered, unless it is
        /// open.
        fn enter_at_rest(&mut self, event: &Event<'_, '_>, cursor: Cursor) -> Assembled {
            if self
                .contacts
                .pointer(SURFACE, event.device, cursor.contact)
                .is_some()
            {
                return Assembled::new();
            }
            let mut reading = NativeReading::new(
                cursor.contact,
                PointerKind::Mouse,
                ReadingAction::Move,
                ReadingTime::epoch(event.time),
            )
            .on(SURFACE)
            .at_device(cursor.position.0, cursor.position.1, event.scale)
            .with_buttons(PointerButtons::NONE)
            .with_modifiers(event.motion.modifiers);
            if let Some(device) = event.device {
                reading = reading.from_device(device);
            }
            decode(&mut self.contacts, &reading).unwrap_or_else(DecodeError::into_inputs)
        }

        /// The raw motion of the captured `contact` that moved by `moved` at
        /// `time`; `None` for one that did not move.
        fn captured_motion(
            &self,
            event: &Event<'_, '_>,
            contact: NativeContact,
            time: EventTime,
            moved: (f64, f64),
        ) -> Option<PlatformInput> {
            if moved == (0.0, 0.0) {
                return None;
            }
            let delta = MotionDelta::try_new(moved.0, moved.1).ok()?;
            self.contacts.raw_motion(
                SURFACE,
                event.device,
                contact,
                ReadingTime::epoch(time),
                delta,
                MotionAcceleration::None,
            )
        }

        /// Forget where the fingers of the touchpad `device` are.
        fn forget_fingers(&mut self, device: i32) {
            self.fingers.retain(|(of, _), _| *of != device);
        }

        /// How far a captured touchpad moved the pointer since its last event;
        /// keeps where its fingers are now.
        ///
        /// One finger moves it. While the touchpad is pressed the finger that
        /// moved furthest does: a thumb holds the button as another drags, or
        /// both drag. Fingers that move together without a press are no motion
        /// of the pointer.
        fn fingers_moved(&mut self, motion: &Motion<'_>) -> Option<(f64, f64)> {
            let device = motion.device;
            let place = |axes: &Axes| (f64::from(axes.x), f64::from(axes.y));
            let steers = motion.action == MotionAction::Move
                && (motion.pointers.len() == 1 || motion.buttons != 0);
            let moved = motion
                .pointers
                .iter()
                .filter(|_| steers)
                .filter_map(|finger| {
                    let (x, y) = place(&finger.axes);
                    let (from_x, from_y) = self.fingers.get(&(device, finger.id))?;
                    Some((x - from_x, y - from_y))
                })
                .max_by(|a, b| a.0.hypot(a.1).total_cmp(&b.0.hypot(b.1)));
            self.forget_fingers(device);
            let all_lift = matches!(motion.action, MotionAction::Up | MotionAction::Cancel);
            for (index, finger) in motion.pointers.iter().enumerate() {
                let lifts =
                    motion.action == MotionAction::PointerUp && index == motion.action_index;
                if !all_lift && !lifts {
                    self.fingers
                        .insert((device, finger.id), place(&finger.axes));
                }
            }
            moved
        }

        /// Decode `pointer` of a pointer event; a touchpad's is its cursor.
        fn pointer(
            &mut self,
            event: &Event<'_, '_>,
            pointer: &PointerFacts<'_>,
            touchpad: bool,
            wheel: &dyn Fn(f32, f32) -> Option<ScrollDelta>,
            output: &mut Assembled,
        ) {
            let motion = event.motion;
            let Ok(label) = u64::try_from(pointer.id) else {
                return;
            };
            let contact = NativeContact(label);
            let kind = if touchpad {
                PointerKind::Mouse
            } else {
                pointer_kind(pointer.tool)
            };
            let device = event.device;
            if kind == PointerKind::Mouse
                && matches!(
                    motion.action,
                    MotionAction::HoverEnter
                        | MotionAction::HoverMove
                        | MotionAction::HoverExit
                        | MotionAction::Move
                )
            {
                self.cursor = Some(Cursor {
                    contact,
                    position: (f64::from(pointer.axes.x), f64::from(pointer.axes.y)),
                });
            }
            let in_contact = match motion.action {
                MotionAction::Down | MotionAction::PointerDown | MotionAction::Move => true,
                MotionAction::ButtonPress | MotionAction::ButtonRelease => self
                    .contacts
                    .buttons(SURFACE, device, contact)
                    .is_some_and(|buttons| buttons.contains(PointerButton::PRIMARY)),
                _ => false,
            } && matches!(kind, PointerKind::Touch | PointerKind::Pen { .. });
            let buttons = native_buttons(motion.buttons, in_contact);
            let reading = |action, time: EventTime, axes: &Axes| {
                let mut reading =
                    NativeReading::new(contact, kind, action, ReadingTime::epoch(time))
                        .on(SURFACE)
                        .at_device(f64::from(axes.x), f64::from(axes.y), event.scale)
                        .with_buttons(buttons)
                        .with_modifiers(motion.modifiers)
                        .with_sensors(native_sensors(kind, event.capabilities, axes));
                if let Some(device) = device {
                    reading = reading.from_device(device);
                }
                reading
            };
            let current = |action| reading(action, event.time, &pointer.axes);
            let open = self.contacts.pointer(SURFACE, device, contact).is_some();
            let assembled = match motion.action {
                MotionAction::Cancel => decode(
                    &mut self.contacts,
                    &current(ReadingAction::Cancel(NativeCancel::Platform)),
                ),
                // The system took the action pointer back (palm rejection): its
                // sequence ends without a lift a recogniser could count.
                MotionAction::Up | MotionAction::PointerUp if motion.canceled => decode(
                    &mut self.contacts,
                    &current(ReadingAction::Cancel(NativeCancel::Platform)),
                ),
                MotionAction::Down | MotionAction::PointerDown => {
                    let button = if kind == PointerKind::Mouse {
                        buttons.iter().next().unwrap_or(PointerButton::PRIMARY)
                    } else {
                        PointerButton::PRIMARY
                    };
                    decode(&mut self.contacts, &current(ReadingAction::Press(button)))
                }
                MotionAction::Up | MotionAction::PointerUp => {
                    let button = if kind == PointerKind::Mouse {
                        self.contacts
                            .buttons(SURFACE, device, contact)
                            .and_then(|held| held.iter().find(|button| !buttons.contains(*button)))
                            .unwrap_or(PointerButton::PRIMARY)
                    } else {
                        PointerButton::PRIMARY
                    };
                    decode(&mut self.contacts, &current(ReadingAction::Release(button)))
                }
                MotionAction::Move | MotionAction::HoverMove => {
                    for (time, past) in pointer.history {
                        self.batch
                            .push_coalesced(reading(ReadingAction::Move, *time, past));
                    }
                    self.batch
                        .decode(&mut self.contacts, &current(ReadingAction::Move))
                }
                MotionAction::ButtonPress | MotionAction::ButtonRelease => {
                    let Some(button) = native_button(motion.action_button) else {
                        return;
                    };
                    decode(
                        &mut self.contacts,
                        &current(if motion.action == MotionAction::ButtonPress {
                            ReadingAction::Press(button)
                        } else {
                            ReadingAction::Release(button)
                        }),
                    )
                }
                // The contact never left: Android re-enters after a press lifts.
                MotionAction::HoverEnter if open => {
                    decode(&mut self.contacts, &current(ReadingAction::Move))
                }
                MotionAction::HoverEnter => {
                    decode(&mut self.contacts, &current(ReadingAction::Enter))
                }
                MotionAction::HoverExit => {
                    self.pending_exit = Some(PendingExit {
                        device: motion.device,
                        time: event.time,
                        reading: current(ReadingAction::Leave),
                        held_at: event.received,
                    });
                    return;
                }
                MotionAction::Scroll => {
                    // A wheel reports from where the cursor hovers: place it first.
                    let mut placed = decode(&mut self.contacts, &current(ReadingAction::Move))
                        .unwrap_or_else(DecodeError::into_inputs);
                    if let Some(delta) = wheel(pointer.axes.hscroll, pointer.axes.vscroll) {
                        placed.extend(self.contacts.scroll(&ContactScroll {
                            surface: SURFACE,
                            device,
                            contact,
                            position: None,
                            phase: None,
                            delta,
                            precision: wheel_precision(&pointer.axes),
                            inversion: ScrollInversion::Unknown,
                            time: event.time,
                            modifiers: motion.modifiers,
                        }));
                    }
                    Ok(placed)
                }
                MotionAction::Other => return,
            };
            output.extend(assembled.unwrap_or_else(DecodeError::into_inputs));
        }

        /// Decode a touchpad gesture's fake fingers; `false` when the event is
        /// the touchpad's cursor instead.
        fn touchpad_gesture(&mut self, event: &Event<'_, '_>, output: &mut Assembled) -> bool {
            let motion = event.motion;
            let Some(first) = motion.pointers.first() else {
                return false;
            };
            let open = self.gestures.get(&motion.device).copied();
            let gesture = match (motion.action, open) {
                // A click presses a button; a gesture presses none.
                (MotionAction::Down, None) if motion.buttons == 0 => {
                    let gesture = if first.axes.swipe_fingers > 0.0 {
                        TouchpadGesture::Swipe
                    } else if first.axes.pinch_scale > 0.0 {
                        let focal = self.cursor.map_or(
                            (f64::from(first.axes.x), f64::from(first.axes.y)),
                            |cursor| cursor.position,
                        );
                        TouchpadGesture::Pinch { focal }
                    } else {
                        let cursor = self.cursor(event, first, output);
                        TouchpadGesture::Scroll { cursor }
                    };
                    self.gestures.insert(motion.device, gesture);
                    gesture
                }
                (
                    MotionAction::Move
                    | MotionAction::PointerDown
                    | MotionAction::PointerUp
                    | MotionAction::Up
                    | MotionAction::Cancel,
                    Some(gesture),
                ) => gesture,
                _ => return false,
            };
            let phase = match motion.action {
                MotionAction::Down => GesturePhase::Began,
                MotionAction::Move => GesturePhase::Changed,
                MotionAction::Up if motion.canceled => GesturePhase::Cancelled,
                MotionAction::Up => GesturePhase::Ended,
                MotionAction::Cancel => GesturePhase::Cancelled,
                // The second finger of a pinch comes and goes inside it.
                _ => return true,
            };
            if matches!(phase, GesturePhase::Ended | GesturePhase::Cancelled) {
                self.gestures.remove(&motion.device);
            }
            match gesture {
                TouchpadGesture::Pinch { focal } => {
                    let factor = f64::from(first.axes.pinch_scale);
                    let delta = match phase {
                        GesturePhase::Began | GesturePhase::Changed
                            if factor.is_finite() && factor > 0.0 =>
                        {
                            GestureDelta::Scale(factor)
                        }
                        _ => GestureDelta::None,
                    };
                    let mut reading = NativeReading::new(
                        PINCH,
                        PointerKind::Trackpad,
                        ReadingAction::Gesture(GestureReading {
                            component: GestureComponent::Scale,
                            phase,
                            delta,
                            with_next: false,
                        }),
                        ReadingTime::epoch(event.time),
                    )
                    .on(SURFACE)
                    .at_device(focal.0, focal.1, event.scale)
                    .with_primary(true)
                    .with_modifiers(motion.modifiers);
                    if let Some(device) = event.device {
                        reading = reading.from_device(device);
                    }
                    output.extend(
                        decode(&mut self.contacts, &reading)
                            .unwrap_or_else(DecodeError::into_inputs),
                    );
                }
                TouchpadGesture::Scroll { cursor } => {
                    let Some(owned) = self.scrolling.phase(
                        SURFACE,
                        event.device,
                        ScrollReading::fingers(phase, true),
                    ) else {
                        return true;
                    };
                    let (x, y) = if owned == ScrollPhase::Changed {
                        (
                            event
                                .scale
                                .to_logical(f64::from(first.axes.gesture_scroll_x)),
                            event
                                .scale
                                .to_logical(f64::from(first.axes.gesture_scroll_y)),
                        )
                    } else {
                        (0.0, 0.0)
                    };
                    let Some(delta) = wheel_step(
                        Some(owned),
                        ScrollUnit::Pixels,
                        WheelAmount::offset(x),
                        WheelAmount::offset(y),
                    ) else {
                        return true;
                    };
                    output.extend(self.contacts.scroll(&ContactScroll {
                        surface: SURFACE,
                        device: event.device,
                        contact: cursor,
                        position: None,
                        phase: Some(owned),
                        delta,
                        precision: ScrollPrecision::Precise,
                        inversion: ScrollInversion::Unknown,
                        time: event.time,
                        modifiers: motion.modifiers,
                    }));
                }
                TouchpadGesture::Swipe => {}
            }
            true
        }

        /// The touchpad cursor a scroll starts from, placed where it last hovered
        /// when its contact is no longer open.
        fn cursor(
            &mut self,
            event: &Event<'_, '_>,
            first: &PointerFacts<'_>,
            output: &mut Assembled,
        ) -> NativeContact {
            let cursor = self.cursor.unwrap_or(Cursor {
                contact: NativeContact(0),
                position: (f64::from(first.axes.x), f64::from(first.axes.y)),
            });
            // Without its cursor the scroll has no position and delivers nothing.
            output.extend(self.enter_at_rest(event, cursor));
            cursor.contact
        }
    }

    /// What every reading of one event shares.
    struct Event<'motion, 'pointers> {
        motion: &'motion Motion<'pointers>,
        device: Option<NativeDevice>,
        capabilities: Option<DeviceCapabilities>,
        scale: DevicePixelRatio,
        time: EventTime,
        received: Instant,
    }

    /// The owned kind of a tool.
    #[must_use]
    pub const fn pointer_kind(tool: Tool) -> PointerKind {
        match tool {
            Tool::Finger => PointerKind::Touch,
            Tool::Stylus => PointerKind::Pen { tool: PenTool::Tip },
            Tool::Eraser => PointerKind::Pen {
                tool: PenTool::Eraser,
            },
            Tool::Mouse => PointerKind::Mouse,
            Tool::Unknown => PointerKind::Unknown,
        }
    }

    /// The owned button of a native button bit.
    #[must_use]
    pub const fn native_button(bit: u32) -> Option<PointerButton> {
        match bit {
            button::PRIMARY => Some(PointerButton::PRIMARY),
            button::SECONDARY | button::STYLUS_PRIMARY => Some(PointerButton::SECONDARY),
            button::TERTIARY | button::STYLUS_SECONDARY => Some(PointerButton::AUXILIARY),
            button::BACK => Some(PointerButton::BACK),
            button::FORWARD => Some(PointerButton::FORWARD),
            _ => None,
        }
    }

    /// The owned buttons of a native button state; a touching contact also holds
    /// the primary button.
    #[must_use]
    pub fn native_buttons(state: u32, contact: bool) -> PointerButtons {
        let mut buttons: PointerButtons = [
            button::PRIMARY,
            button::SECONDARY,
            button::TERTIARY,
            button::BACK,
            button::FORWARD,
            button::STYLUS_PRIMARY,
            button::STYLUS_SECONDARY,
        ]
        .into_iter()
        .filter(|bit| state & bit != 0)
        .filter_map(native_button)
        .collect();
        if contact {
            buttons = buttons.with(PointerButton::PRIMARY);
        }
        buttons
    }

    /// Android measures tilt from the screen normal and orientation clockwise from
    /// upwards; owned altitude is above the surface and azimuth from rightwards.
    /// An angle outside its native range is not reported.
    #[must_use]
    pub fn pen_angles(tilt: Option<f64>, orientation: Option<f64>) -> Option<PenAngles> {
        let altitude = tilt
            .filter(|tilt| (0.0..=f64::from(core::f32::consts::FRAC_PI_2)).contains(tilt))
            .map(|tilt| core::f64::consts::FRAC_PI_2 - tilt.min(core::f64::consts::FRAC_PI_2));
        let azimuth = orientation
            .filter(|orientation| orientation.is_finite())
            .map(|orientation| orientation - core::f64::consts::FRAC_PI_2);
        (altitude.is_some() || azimuth.is_some())
            .then_some(PenAngles::Spherical { altitude, azimuth })
    }

    /// The sensors a device's motion ranges say it reports, read from `axes`.
    /// Contact axes stay in physical pixels; assembly divides them by the scale.
    #[must_use]
    pub fn native_sensors(
        kind: PointerKind,
        capabilities: Option<DeviceCapabilities>,
        axes: &Axes,
    ) -> RawSensors {
        let mut sensors = RawSensors::default();
        let Some(capabilities) = capabilities else {
            return sensors;
        };
        if matches!(kind, PointerKind::Touch | PointerKind::Pen { .. }) {
            if capabilities.has(axis::PRESSURE) {
                // Android pressure may overshoot one by calibration: clamp it.
                let pressure = f64::from(axes.pressure);
                sensors.pressure = pressure.is_finite().then(|| pressure.clamp(0.0, 1.0));
            }
            if capabilities.has(axis::TOUCH_MAJOR) && capabilities.has(axis::TOUCH_MINOR) {
                let (major, minor) = (f64::from(axes.touch_major), f64::from(axes.touch_minor));
                if major.is_finite() && minor.is_finite() && major >= 0.0 && minor >= 0.0 {
                    sensors.contact_size = Some((major, minor));
                }
            }
        }
        if matches!(kind, PointerKind::Pen { .. }) {
            sensors.angles = pen_angles(
                capabilities.has(axis::TILT).then(|| f64::from(axes.tilt)),
                capabilities
                    .has(axis::ORIENTATION)
                    .then(|| f64::from(axes.orientation)),
            );
            if capabilities.has(axis::DISTANCE) {
                let (min, max) = capabilities.distance_range().unwrap_or((0.0, 1.0));
                let span = max - min;
                sensors.hover_distance =
                    (span.is_finite() && span > 0.0 && axes.distance.is_finite())
                        .then(|| ((axes.distance - min) / span).clamp(0.0, 1.0));
            }
        }
        sensors
    }

    #[cfg(test)]
    mod tests;
}

#[cfg(any(target_os = "android", test))]
pub(crate) mod scroll {
    //! Portable failure-policy seam for Android's owner-local scroll-factor cache.

    #![forbid(unsafe_code)]

    use flui_foundation::geometry::DevicePixelRatio;
    use flui_platform::input::pointer::{ScrollDelta, ScrollUnit};

    use crate::input::scroll::{WheelAmount, wheel_step};
    use crate::version::gate::android::{AndroidApi, ScaledScrollFactor};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum FactorApi {
        ThemeAttribute,
        ViewConfiguration,
    }

    impl FactorApi {
        pub(crate) fn for_api(api: AndroidApi) -> Self {
            match api.since::<ScaledScrollFactor>() {
                Some(_) => Self::ViewConfiguration,
                None => Self::ThemeAttribute,
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(crate) struct PixelFactors {
        horizontal: f64,
        vertical: f64,
    }

    impl PixelFactors {
        pub(crate) fn from_physical(
            horizontal: f64,
            vertical: f64,
            ratio: DevicePixelRatio,
        ) -> Option<Self> {
            let (horizontal, vertical) = (ratio.to_logical(horizontal), ratio.to_logical(vertical));
            if horizontal.is_finite()
                && vertical.is_finite()
                && horizontal >= 0.0
                && vertical >= 0.0
            {
                Some(Self {
                    horizontal,
                    vertical,
                })
            } else {
                None
            }
        }
    }

    #[derive(Default)]
    pub(crate) struct FactorCache {
        accepted: Option<PixelFactors>,
    }

    impl FactorCache {
        /// A failed refresh retains the accepted logical factors, even across DPI
        /// changes. With no accepted observation the authored compatibility policy
        /// treats an axis unit as one line, without claiming an OS measurement.
        pub(crate) fn observe(&mut self, reading: Option<PixelFactors>) {
            if let Some(reading) = reading {
                self.accepted = Some(reading);
            }
        }

        pub(crate) fn policy(&self) -> AxisPolicy {
            self.accepted
                .map_or(AxisPolicy::AuthoredLines, AxisPolicy::Pixels)
        }
    }

    #[derive(Clone, Copy)]
    pub(crate) enum AxisPolicy {
        Pixels(PixelFactors),
        AuthoredLines,
    }

    impl AxisPolicy {
        /// The step `AXIS_HSCROLL` and `AXIS_VSCROLL` make: Android's
        /// `AXIS_HSCROLL` is positive right (increasing scroll offset), while
        /// `AXIS_VSCROLL` is positive up (moving content down). `None` for an
        /// axis value that is not finite; the event is dropped.
        pub(crate) fn delta(self, horizontal: f32, vertical: f32) -> Option<ScrollDelta> {
            let (unit, horizontal, vertical) = match self {
                Self::Pixels(factors) => (
                    ScrollUnit::Pixels,
                    f64::from(horizontal) * factors.horizontal,
                    f64::from(vertical) * factors.vertical,
                ),
                Self::AuthoredLines => (
                    ScrollUnit::Lines,
                    f64::from(horizontal),
                    f64::from(vertical),
                ),
            };
            wheel_step(
                None,
                unit,
                WheelAmount::offset(horizontal),
                WheelAmount::content(vertical),
            )
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn android_axis_factor_policy() {
            for api in [23, 24, 25]
                .map(AndroidApi::from_level)
                .into_iter()
                .chain([AndroidApi::UNKNOWN])
            {
                assert_eq!(FactorApi::for_api(api), FactorApi::ThemeAttribute, "{api}");
            }
            for api in [26, 35, 36].map(AndroidApi::from_level) {
                assert_eq!(
                    FactorApi::for_api(api),
                    FactorApi::ViewConfiguration,
                    "{api}"
                );
            }
            let mut cache = FactorCache::default();
            cache.observe(None);
            let fallback = cache.policy().delta(0.25, -0.5).expect("authored fallback");
            assert_eq!(
                (fallback.unit(), fallback.x(), fallback.y()),
                (ScrollUnit::Lines, 0.25, 0.5)
            );
            cache.observe(PixelFactors::from_physical(
                48.0,
                64.0,
                DevicePixelRatio::try_new(2.0).expect("density"),
            ));
            for _ in 0..2 {
                cache.observe(None);
                let accepted = cache
                    .policy()
                    .delta(0.25, -0.5)
                    .expect("accepted native factors");
                assert_eq!(
                    (accepted.unit(), accepted.x(), accepted.y()),
                    (ScrollUnit::Pixels, 6.0, 16.0)
                );
            }
            cache.observe(PixelFactors::from_physical(
                12.0,
                24.0,
                DevicePixelRatio::try_new(3.0).expect("new density"),
            ));
            let recovered = cache.policy().delta(0.25, -0.5).expect("new context");
            assert_eq!((recovered.x(), recovered.y()), (1.0, 4.0));
            for value in [-1.0, f64::NAN, f64::INFINITY] {
                assert!(PixelFactors::from_physical(value, 1.0, DevicePixelRatio::ONE).is_none());
            }
            // A factor the smallest ratio grows past every number is refused.
            assert!(PixelFactors::from_physical(f64::MAX, 1.0, DevicePixelRatio::MIN).is_none());
            assert!(cache.policy().delta(f32::NAN, 0.0).is_none());
        }
    }
}

#[cfg(target_os = "android")]
use std::{
    sync::Arc,
    sync::atomic::{AtomicBool, Ordering},
};

#[cfg(target_os = "android")]
use rustc_hash::FxHashMap;

#[cfg(target_os = "android")]
use android_activity::input::{Axis, KeyAction, ToolType};
#[cfg(target_os = "android")]
use flui_foundation::sync::CrossThreadMutex;
#[cfg(target_os = "android")]
use flui_platform::input::keyboard::{Key, KeyEvent, KeyPress, KeyState};
#[cfg(target_os = "android")]
use flui_platform::{EventTime, input::keyboard::Modifiers};
#[cfg(target_os = "android")]
use keyboard_types::NamedKey as UpstreamNamedKey;
#[cfg(target_os = "android")]
use smallvec::SmallVec;

#[cfg(target_os = "android")]
use crate::{
    input::assembly::{Assembled, ContactRegistry, NativeCancel, NativeClock},
    input::keys::adapter,
    owner::android::ActivityInput,
    version::gate::android::AndroidApi,
};
#[cfg(target_os = "android")]
use flui_foundation::geometry::DevicePixelRatio;
#[cfg(target_os = "android")]
use flui_platform::PlatformInput;
#[cfg(target_os = "android")]
use flui_platform::input::capabilities::PointerKindSet;
#[cfg(target_os = "android")]
use motion::{
    AndroidMotion, Axes, DeviceCapabilities, DeviceDiscovery, Motion, MotionAction, PointerFacts,
    Tool, axis, needs_device_query,
};

/// `AXIS_GESTURE_SCROLL_X_DISTANCE` (API 34).
#[cfg(target_os = "android")]
const AXIS_GESTURE_SCROLL_X_DISTANCE: u32 = 50;
/// `AXIS_GESTURE_SCROLL_Y_DISTANCE` (API 34).
#[cfg(target_os = "android")]
const AXIS_GESTURE_SCROLL_Y_DISTANCE: u32 = 51;
/// `AXIS_GESTURE_PINCH_SCALE_FACTOR` (API 34).
#[cfg(target_os = "android")]
const AXIS_GESTURE_PINCH_SCALE_FACTOR: u32 = 52;
/// `AXIS_GESTURE_SWIPE_FINGER_COUNT` (API 34).
#[cfg(target_os = "android")]
const AXIS_GESTURE_SWIPE_FINGER_COUNT: u32 = 53;
/// `MotionEvent.FLAG_CANCELED` (API 33).
#[cfg(target_os = "android")]
const FLAG_CANCELED: u32 = 0x20;

#[derive(Clone)]
#[cfg(target_os = "android")]
struct CachedDevice {
    capabilities: DeviceCapabilities,
    // The cache and a query snapshot share this global reference. Platform is
    // Send + Sync, so Rc cannot represent that ownership here.
    object: Arc<jni::refs::Global<jni::objects::JObject<'static>>>,
}

#[cfg(target_os = "android")]
enum DeviceReading {
    Present {
        cached: CachedDevice,
        replaced: bool,
    },
    Removed,
    Unavailable,
}

/// Query Java's capability metadata before entering the owner-local state guard.
/// InputManager replaces its cached Java object when a device is reconfigured.
/// JNI object identity avoids descriptors (which can be duplicated) and hidden APIs.
/// For a move the cached reading stands ([`needs_device_query`]): the
/// per-event attach and lookup would run at the touch sample rate.
#[cfg(target_os = "android")]
fn motion_device(
    app: &android_activity::AndroidApp,
    event: &android_activity::input::MotionEvent<'_>,
    cached: Option<CachedDevice>,
) -> DeviceReading {
    use crate::android_sdk::android::view::InputDevice;
    use jni::JavaVM;

    if let Some(cached) = cached.as_ref()
        && !needs_device_query(
            Some(cached.capabilities),
            u32::from(event.source()),
            MotionAction::from_code(event.action().into()),
        )
    {
        return DeviceReading::Present {
            cached: cached.clone(),
            replaced: false,
        };
    }
    #[expect(
        unsafe_code,
        reason = "AndroidApp supplies the live VM handle required by JNI"
    )]
    // SAFETY: AndroidApp owns the running Android VM for its entire lifetime.
    // JavaVM is a borrowed VM handle; constructing it does not destroy the VM.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<_> {
        let result = (|| {
            let device = InputDevice::get_device(env, event.device_id())?;
            if device.is_null() {
                return Ok(DeviceReading::Removed);
            }
            let source = u32::from(event.source());
            let replaced = match cached.as_ref() {
                Some(cached) => !env.is_same_object(&device, cached.object.as_ref())?,
                None => false,
            };
            if let Some(cached) = cached.as_ref()
                && !replaced
                && cached.capabilities.source == source
            {
                return Ok(DeviceReading::Present {
                    cached: cached.clone(),
                    replaced,
                });
            }
            let mut reported = Vec::with_capacity(axis::SENSORS.len());
            let mut distance_range = None;
            for axis in axis::SENSORS {
                let range = device.get_motion_range(
                    env,
                    i32::try_from(axis).expect("BUG: Android sensor axes fit i32"),
                    i32::from_ne_bytes(source.to_ne_bytes()),
                )?;
                if !range.is_null() {
                    reported.push(axis);
                    if axis == axis::DISTANCE {
                        let min = range.get_min(env)?;
                        let max = range.get_max(env)?;
                        distance_range = Some((min, max));
                    }
                }
            }
            let mut capabilities = DeviceCapabilities::new(source, reported);
            if let Some((min, max)) = distance_range {
                capabilities = capabilities.with_distance_range(min, max);
            }
            Ok(DeviceReading::Present {
                cached: CachedDevice {
                    capabilities,
                    object: Arc::new(
                        env.new_global_ref(AsRef::<jni::objects::JObject<'_>>::as_ref(&device))?,
                    ),
                },
                replaced,
            })
        })();
        if result.is_err() {
            // Capability discovery is optional. Do not leave an exception pending
            // on the event-loop thread or manufacture readings after a failure.
            env.exception_clear();
        }
        result
    });
    result.unwrap_or(DeviceReading::Unavailable)
}

/// The Android host's input, as the loop holds it ([`ActivityInput`]): the
/// translation of the Activity's queue with the Java device objects its
/// capability cache compares by identity, the scroll factors and the pending
/// dead-key accent. No user
/// callback lives here.
#[cfg(target_os = "android")]
pub(crate) struct AndroidInput {
    state: CrossThreadMutex<AndroidInputState>,
    scroll_factors: CrossThreadMutex<scroll::FactorCache>,
    /// The accent a hardware dead key left pending, and the key each held key
    /// was pressed as. A `CrossThreadMutex` because `ActivityInput` is `Send + Sync`.
    held_keys: CrossThreadMutex<HeldKeys>,
}

#[cfg(target_os = "android")]
impl AndroidInput {
    /// The translation on a system of `api`.
    pub(crate) fn new(api: AndroidApi) -> Self {
        Self {
            state: CrossThreadMutex::new(AndroidInputState::new(api)),
            scroll_factors: CrossThreadMutex::default(),
            held_keys: CrossThreadMutex::default(),
        }
    }
}

#[cfg(target_os = "android")]
impl ActivityInput for AndroidInput {
    fn devices_present(&self) -> PointerKindSet {
        self.state.lock().motion.devices_present()
    }

    /// The first `MotionEvent` of the process is logged at `info`
    /// (`FIRST_MOTION_SEEN`), every later one at `debug`.
    fn motion(
        &self,
        app: &android_activity::AndroidApp,
        event: &android_activity::input::MotionEvent<'_>,
        scale: DevicePixelRatio,
    ) -> Assembled {
        /// Whether any `MotionEvent` has reached the input in this process.
        static FIRST_MOTION_SEEN: AtomicBool = AtomicBool::new(false);

        let scroll_policy = self.scroll_factors.lock().policy();
        let cached = self.state.lock().capabilities(event.device_id());
        let device = motion_device(app, event, cached);
        let events = self
            .state
            .lock()
            .convert_motion_event(event, scale, scroll_policy, device);
        // The one place a touch is visible between the OS and the framework:
        // a tap that changes nothing on screen is diagnosed from these lines
        // (present → the framework's hit test or arena; absent → the queue
        // never delivered it). The FIRST motion event of the process is an
        // `info` line — a lifecycle fact like "first frame rendered", visible
        // under the default `info` filter — and every one after it is
        // `debug`, so a drag does not flood logcat.
        let first = !FIRST_MOTION_SEEN.swap(true, Ordering::Relaxed);
        let pointer = event.pointer_at_index(0);
        // One field list, two levels: `tracing`'s callsite level must be a
        // constant, so the level is pasted by a local macro rather than
        // chosen at runtime.
        macro_rules! motion_event {
            ($level:expr) => {
                tracing::event!(
                    target: "flui_native::android::input",
                    $level,
                    action = ?event.action(),
                    pointers = event.pointer_count(),
                    converted = events.len(),
                    x = pointer.x(),
                    y = pointer.y(),
                    scale_factor = scale.get(),
                    first,
                    "motion event reached the input queue"
                )
            };
        }
        if first {
            motion_event!(tracing::Level::INFO);
        } else {
            motion_event!(tracing::Level::DEBUG);
        }
        events
    }

    fn touch_exploration(
        &self,
        event: &android_activity::input::MotionEvent<'_>,
    ) -> Option<(i32, f32, f32)> {
        let pointer = event.pointer_at_index(0);
        let code = motion::touch_exploration(
            MotionAction::from_code(event.action().into()),
            tool(pointer.tool_type()),
            u32::from(event.source()),
        )?;
        Some((code, pointer.x(), pointer.y()))
    }

    fn edits_text(&self, event: &android_activity::input::KeyEvent<'_>) -> bool {
        event.action() == KeyAction::Down
            && i32::try_from(u32::from(event.key_code())).is_ok_and(keys::edits_text)
    }

    fn key(
        &self,
        app: &android_activity::AndroidApp,
        event: &android_activity::input::KeyEvent<'_>,
        composing: bool,
    ) -> Option<PlatformInput> {
        let time = self.state.lock().motion.event_time(event.event_time())?;
        convert_key_event(app, event, composing, time, &mut self.held_keys.lock())
    }

    fn finish_drain(&self) -> Assembled {
        self.state.lock().finish_drain()
    }

    fn focus_lost(&self) -> Assembled {
        // An accent pending when the window lost focus does not wait for the
        // first key after it comes back.
        self.held_keys.lock().dead_keys.interrupt();
        self.state.lock().cancel_contacts(NativeCancel::FocusLost)
    }

    fn pointer_capture_changed(&self, held: bool) -> Assembled {
        self.state.lock().motion.capture_changed(held)
    }

    fn capture_lost(&self) -> Assembled {
        self.state.lock().cancel_contacts(NativeCancel::CaptureLost)
    }

    fn refresh_scroll_factors(&self, app: &android_activity::AndroidApp, api: AndroidApi) {
        // Query outside the cache's guard. A failed refresh keeps accepted
        // logical factors; only the never-observed case uses authored line
        // normalization for compatibility with supported API21 devices.
        let reading = scroll_factors(app, api).ok();
        self.scroll_factors.lock().observe(reading);
    }
}

/// The translation of the Activity's queue, and the Java device objects its
/// capability cache compares by identity.
#[cfg(target_os = "android")]
struct AndroidInputState {
    motion: AndroidMotion,
    devices: FxHashMap<i32, CachedDevice>,
    /// The batched samples of the event being read. Kept from one event to
    /// the next for its buffer.
    history: Vec<(EventTime, Axes)>,
}

#[cfg(target_os = "android")]
impl AndroidInputState {
    fn new(api: AndroidApi) -> Self {
        Self {
            motion: AndroidMotion::with_registry(ContactRegistry::new(uptime_clock()), api),
            devices: FxHashMap::default(),
            history: Vec::new(),
        }
    }
}

/// `CLOCK_MONOTONIC`, which the OS stamps input on (`System.nanoTime` and
/// `SystemClock.uptimeMillis` read it), placed on the event timeline.
#[cfg(target_os = "android")]
fn uptime_clock() -> NativeClock {
    let uptime = u64::try_from(crate::owner::android::frame_clock::monotonic_nanos()).unwrap_or(0);
    NativeClock::anchored(std::time::Duration::from_nanos(uptime), None)
}

#[cfg(target_os = "android")]
impl AndroidInputState {
    fn cancel_contacts(&mut self, reason: NativeCancel) -> Assembled {
        self.motion.cancel_contacts(reason)
    }

    /// What the translation held that is due by the end of this drain.
    fn finish_drain(&mut self) -> Assembled {
        self.motion.finish_drain(web_time::Instant::now())
    }

    fn capabilities(&self, id: i32) -> Option<CachedDevice> {
        self.devices.get(&id).cloned()
    }

    fn convert_motion_event(
        &mut self,
        event: &android_activity::input::MotionEvent<'_>,
        scale_factor: DevicePixelRatio,
        scroll_policy: scroll::AxisPolicy,
        reading: DeviceReading,
    ) -> Assembled {
        let id = event.device_id();
        let discovery = match reading {
            DeviceReading::Present { cached, replaced } => {
                let capabilities = cached.capabilities;
                self.devices.insert(id, cached);
                DeviceDiscovery::Present {
                    capabilities,
                    replaced,
                }
            }
            DeviceReading::Removed => {
                self.devices.remove(&id);
                DeviceDiscovery::Removed
            }
            DeviceReading::Unavailable => DeviceDiscovery::Unavailable,
        };
        // Every pointer's batched samples, one pointer after the other: each
        // has the event's own number of them, at the same times, so what is
        // left out for its time is left out of all.
        self.history.clear();
        for pointer in event.pointers() {
            self.history.extend(pointer.history().filter_map(|past| {
                let time = self.motion.event_time(past.event_time())?;
                Some((time, axes(&|axis| past.axis_value(axis))))
            }));
        }
        let samples = self.history.len() / event.pointer_count().max(1);
        let pointers: SmallVec<[PointerFacts<'_>; 4]> = event
            .pointers()
            .enumerate()
            .map(|(index, pointer)| PointerFacts {
                id: pointer.pointer_id(),
                tool: tool(pointer.tool_type()),
                axes: axes(&|axis| pointer.axis_value(axis)),
                history: &self.history[index * samples..][..samples],
            })
            .collect();
        let motion = Motion {
            device: id,
            source: u32::from(event.source()),
            action: MotionAction::from_code(event.action().into()),
            action_index: event.pointer_index(),
            action_button: u32::from(event.action_button()),
            buttons: event.button_state().0,
            canceled: event.flags().0 & FLAG_CANCELED != 0,
            modifiers: keys::modifiers_of_meta_state(event.meta_state().0),
            time: self.motion.event_time(event.event_time()),
            pointers: &pointers,
        };
        // The accepted activity-context policy already projects native
        // factors into logical pixels exactly once.
        self.motion.decode(
            &motion,
            scale_factor,
            &|horizontal, vertical| scroll_policy.delta(horizontal, vertical),
            discovery,
            web_time::Instant::now(),
        )
    }
}

#[cfg(target_os = "android")]
fn tool(tool: ToolType) -> Tool {
    match tool {
        ToolType::Finger => Tool::Finger,
        ToolType::Stylus => Tool::Stylus,
        ToolType::Eraser => Tool::Eraser,
        ToolType::Mouse => Tool::Mouse,
        _ => Tool::Unknown,
    }
}

/// The axes the translation reads, from `value`.
#[cfg(target_os = "android")]
fn axes(value: &dyn Fn(Axis) -> f32) -> Axes {
    Axes {
        x: value(Axis::X),
        y: value(Axis::Y),
        pressure: value(Axis::Pressure),
        touch_major: value(Axis::TouchMajor),
        touch_minor: value(Axis::TouchMinor),
        tilt: value(Axis::Tilt),
        distance: value(Axis::from(axis::DISTANCE)),
        orientation: value(Axis::Orientation),
        hscroll: value(Axis::Hscroll),
        vscroll: value(Axis::Vscroll),
        gesture_scroll_x: value(Axis::from(AXIS_GESTURE_SCROLL_X_DISTANCE)),
        gesture_scroll_y: value(Axis::from(AXIS_GESTURE_SCROLL_Y_DISTANCE)),
        pinch_scale: value(Axis::from(AXIS_GESTURE_PINCH_SCALE_FACTOR)),
        swipe_fingers: value(Axis::from(AXIS_GESTURE_SWIPE_FINGER_COUNT)),
    }
}

/// Convert an Android `KeyEvent` to a `PlatformInput`. `composing` is whether
/// the input method composes now: a key it passed on during a composition is
/// still its own ([`keys::key_composition`]) and feeds no dead-key
/// composition; `time` is the event's own on the event timeline; `held` holds the
/// accent a hardware dead key left pending and the key each held key was pressed
/// as.
#[cfg(target_os = "android")]
fn convert_key_event(
    app: &android_activity::AndroidApp,
    event: &android_activity::input::KeyEvent<'_>,
    composing: bool,
    time: EventTime,
    held: &mut HeldKeys,
) -> Option<PlatformInput> {
    let HeldKeys {
        dead_keys,
        pressed_as,
    } = held;
    let state = match event.action() {
        KeyAction::Up => KeyState::Up,
        // `ACTION_MULTIPLE` is the deprecated auto-repeat spelling.
        KeyAction::Down | KeyAction::Multiple if event.repeat_count() > 0 => {
            KeyState::Down(KeyPress::AutoRepeat)
        }
        KeyAction::Down | KeyAction::Multiple => KeyState::Down(KeyPress::First),
        _ => return None,
    };
    let typing = state == KeyState::Down(KeyPress::First) && !composing;

    // Keycode implements Into<u32> via num_enum::IntoPrimitive
    let keycode_i32 = i32::try_from(u32::from(event.key_code())).ok()?;
    let code = keys::physical_key(event.scan_code(), || {
        adapter::code(ui_events::keyboard::android::keycode_to_code(keycode_i32))
    });
    let named_key = match ui_events::keyboard::android::keycode_to_named_key(keycode_i32) {
        UpstreamNamedKey::Unidentified => keys::unnamed_key(keycode_i32)
            .and_then(|named| named.as_str().parse().ok())
            .unwrap_or(UpstreamNamedKey::Unidentified),
        named => named,
    };
    let modifiers = keys::modifiers_of_meta_state(event.meta_state().0);
    let chord = modifiers.contains(Modifiers::CONTROL) || modifiers.contains(Modifiers::META);
    if composing || (typing && chord) {
        dead_keys.interrupt();
    }
    let typing = typing && !chord;

    let key = if named_key == UpstreamNamedKey::Unidentified {
        let map = app.device_key_character_map(event.device_id()).ok();
        let lookup =
            android_activity::input::MetaState(keys::character_meta_state(event.meta_state().0));
        let mapped = mapped_char(
            map.as_ref()
                .and_then(|map| map.get(event.key_code(), lookup).ok()),
            keycode_i32,
            modifiers,
        );
        match &map {
            Some(map) if typing => dead_keys.press(mapped, &DeviceDeadChars(map)),
            _ => keys::DeadKeyComposer::unchanged(mapped),
        }
    } else {
        let named = adapter::named_key(named_key);
        if typing {
            dead_keys.named(named);
        }
        Key::Named(named)
    };

    let event = KeyEvent::new(state, key, code, time)
        .with_location(crate::input::keys::location_for_code(code))
        .with_modifiers(modifiers)
        .with_composition(keys::key_composition(composing));
    Some(PlatformInput::Keyboard(
        pressed_as.settle(Some(keycode_i32), event),
    ))
}

/// What the host keeps of the keys held now: the accent a hardware dead key
/// left pending, and the key each held key was pressed as.
#[derive(Default)]
#[cfg(target_os = "android")]
struct HeldKeys {
    dead_keys: keys::DeadKeyComposer,
    pressed_as: crate::input::keys::PressedAs<i32>,
}

/// The device key map's dead-character table.
#[cfg(target_os = "android")]
struct DeviceDeadChars<'map>(&'map android_activity::input::KeyCharacterMap);

#[cfg(target_os = "android")]
impl keys::DeadChars for DeviceDeadChars<'_> {
    fn dead_char(&self, accent: char, base: char) -> Option<char> {
        // A JNI failure composes nothing: the accent and the letter are both typed.
        self.0.get_dead_char(accent, base).ok().flatten()
    }
}

/// What a character key maps to: the device map's answer, or the legacy US
/// fallback when the map could not be read.
#[cfg(target_os = "android")]
fn mapped_char(
    mapped: Option<android_activity::input::KeyMapChar>,
    keycode: i32,
    modifiers: Modifiers,
) -> keys::MappedChar {
    use android_activity::input::KeyMapChar;
    match mapped {
        Some(KeyMapChar::Unicode(character)) => keys::MappedChar::Text(character),
        Some(KeyMapChar::CombiningAccent(accent)) => keys::MappedChar::Accent(accent),
        Some(KeyMapChar::None) => keys::MappedChar::Nothing,
        None => fallback_character(keycode, modifiers)
            .map_or(keys::MappedChar::Nothing, keys::MappedChar::Text),
    }
}

/// Legacy US keycode fallback only when the native map lookup fails.
#[cfg(target_os = "android")]
fn fallback_character(keycode: i32, modifiers: Modifiers) -> Option<char> {
    use ui_events::keyboard::android::{
        KEYCODE_0, KEYCODE_9, KEYCODE_A, KEYCODE_APOSTROPHE, KEYCODE_AT, KEYCODE_BACKSLASH,
        KEYCODE_COMMA, KEYCODE_EQUALS, KEYCODE_GRAVE, KEYCODE_LEFT_BRACKET, KEYCODE_MINUS,
        KEYCODE_PERIOD, KEYCODE_PLUS, KEYCODE_POUND, KEYCODE_RIGHT_BRACKET, KEYCODE_SEMICOLON,
        KEYCODE_SLASH, KEYCODE_SPACE, KEYCODE_STAR, KEYCODE_Z,
    };
    let shift = modifiers.contains(Modifiers::SHIFT);
    if (KEYCODE_A..=KEYCODE_Z).contains(&keycode) {
        let base = if shift ^ modifiers.contains(Modifiers::CAPS_LOCK) {
            b'A'
        } else {
            b'a'
        };
        return u8::try_from(keycode - KEYCODE_A)
            .ok()
            .map(|offset| char::from(base + offset));
    }
    if (KEYCODE_0..=KEYCODE_9).contains(&keycode) {
        let offset = usize::try_from(keycode - KEYCODE_0).ok()?;
        return Some(char::from(if shift {
            b")!@#$%^&*("[offset]
        } else {
            b"0123456789"[offset]
        }));
    }
    let (plain, shifted) = match keycode {
        KEYCODE_SPACE => (' ', ' '),
        KEYCODE_COMMA => (',', '<'),
        KEYCODE_PERIOD => ('.', '>'),
        KEYCODE_MINUS => ('-', '_'),
        KEYCODE_EQUALS => ('=', '+'),
        KEYCODE_LEFT_BRACKET => ('[', '{'),
        KEYCODE_RIGHT_BRACKET => (']', '}'),
        KEYCODE_BACKSLASH => ('\\', '|'),
        KEYCODE_SEMICOLON => (';', ':'),
        KEYCODE_APOSTROPHE => ('\'', '"'),
        KEYCODE_SLASH => ('/', '?'),
        KEYCODE_GRAVE => ('`', '~'),
        KEYCODE_AT => ('@', '@'),
        KEYCODE_PLUS => ('+', '+'),
        KEYCODE_POUND => ('#', '#'),
        KEYCODE_STAR => ('*', '*'),
        _ => return None,
    };
    Some(if shift { shifted } else { plain })
}

/// The distance one unit of a wheel or a scrolling axis moves: the public
/// API26 factors, or the public theme attribute on API21–25, projected through
/// the same Activity resource metrics that produced the measurement. The loop
/// reads it with the preferences, on the same events.
#[cfg(target_os = "android")]
fn scroll_factors(
    app: &android_activity::AndroidApp,
    api: crate::version::gate::android::AndroidApi,
) -> Result<scroll::PixelFactors, flui_platform::PreferenceQueryError> {
    use crate::android_sdk::android::Rattr;
    use crate::android_sdk::android::content::Context;
    use crate::android_sdk::android::util::TypedValue;
    use crate::android_sdk::android::view::{ViewConfiguration, ViewConfigurationApi26};
    use crate::owner::android::activity::with_activity;
    use flui_foundation::geometry::DevicePixelRatio;
    use flui_platform::PreferenceQueryError;
    use scroll::{FactorApi, PixelFactors};

    let factors = with_activity(app, |env, activity| {
        let resources = env.as_cast::<Context<'_>>(activity)?.get_resources(env)?;
        let metrics = resources.get_display_metrics(env)?;
        let density = metrics.density(env)?;
        if FactorApi::for_api(api) == FactorApi::ThemeAttribute {
            let value = TypedValue::new(env)?;
            let theme = env.as_cast::<Context<'_>>(activity)?.get_theme(env)?;
            let attribute = Rattr::list_preferred_item_height(env)?;
            let resolved = theme.resolve_attribute(env, attribute, &value, true)?;
            if !resolved {
                return Ok(None);
            }
            let factor = value.get_dimension(env, &metrics)?;
            return Ok(Some((
                f64::from(factor),
                f64::from(factor),
                f64::from(density),
            )));
        }
        let config = ViewConfiguration::get(env, activity)?;
        let config = env.as_cast::<ViewConfigurationApi26<'_>>(&config)?;
        let x = config.get_scaled_horizontal_scroll_factor(env)?;
        let y = config.get_scaled_vertical_scroll_factor(env)?;
        Ok(Some((f64::from(x), f64::from(y), f64::from(density))))
    })?;
    let (horizontal, vertical, density) = factors.ok_or_else(|| {
        PreferenceQueryError::failed("Activity theme has no scroll factor observation".into())
    })?;
    let ratio =
        DevicePixelRatio::try_new(density).ok_or(flui_platform::InvalidPreference::PixelRatio)?;
    PixelFactors::from_physical(horizontal, vertical, ratio).ok_or_else(|| {
        PreferenceQueryError::failed("Android returned invalid scroll factors".into())
    })
}

#[cfg(all(target_os = "android", test))]
mod tests {
    use super::*;

    #[test]
    fn android_native_key_map_preserves_logical_keys() {
        use android_activity::input::KeyMapChar;
        use keys::MappedChar;
        for (mapped, expected) in [
            (Some(KeyMapChar::Unicode('A')), MappedChar::Text('A')),
            (Some(KeyMapChar::Unicode('Я')), MappedChar::Text('Я')),
            (Some(KeyMapChar::Unicode('!')), MappedChar::Text('!')),
            (
                Some(KeyMapChar::CombiningAccent('´')),
                MappedChar::Accent('´'),
            ),
            (Some(KeyMapChar::None), MappedChar::Nothing),
            (None, MappedChar::Text('a')),
        ] {
            assert_eq!(
                mapped_char(
                    mapped,
                    ui_events::keyboard::android::KEYCODE_A,
                    Modifiers::NONE
                ),
                expected
            );
        }
        for (code, modifiers, expected) in [
            (29, Modifiers::SHIFT, 'A'),
            (54, Modifiers::CAPS_LOCK, 'Z'),
            (29, Modifiers::SHIFT | Modifiers::CAPS_LOCK, 'a'),
            (8, Modifiers::SHIFT, '!'),
            (11, Modifiers::NONE, '4'),
            (76, Modifiers::SHIFT, '?'),
        ] {
            assert_eq!(
                mapped_char(None, code, modifiers),
                MappedChar::Text(expected)
            );
        }
    }
}
