//! The macOS lane: real input into an app on the user's desktop, what the accessibility API shows
//! of it, and the window server's capture of its window.
//!
//! - **Input.** Quartz events, each from a private event source carrying the lane's tag
//!   ([`activity::LANE_TAG`]). The mouse and its wheel go into the session (`CGEventPost`), where
//!   the window server gives them to the window under the point and moves the pointer. Keys go to
//!   the app's process (`CGEventPostToPid`), but for the repeats of a held key and the release
//!   after them, which go into the session too ([`held::Keystroke::ReleaseRepeated`]): macOS 27
//!   gives an app no repeat posted to its process. The lane sends the mouse and its
//!   wheel ([`mod@pointer`], a scroll counted in points), keys with the character they type, and
//!   text as Unicode runs ([`keys::text_strokes`]). Touch has no Quartz event, and FLUI's AppKit
//!   host reads a pen's tablet events as the mouse, so neither is sent. Positions are global
//!   display points; the lane posts inside the device pixel the driver aimed at and inside the
//!   window, on every display ([`screen`]). An input-method composition goes through the app's own
//!   input path (`input.inject`).
//! - **One path for keys.** A key event and typed text alike become keystrokes planned against
//!   what the lane holds ([`held`]): the system-shortcut rule reads those strokes before a
//!   sequence, and the lane posts them, reading the desktop again before each one. Every event
//!   carries the modifiers the lane holds as its flags.
//! - **Safety.** Before every event, and every keystroke, the rules of [`safety`] are read again:
//!   the window is there and in front with its app taking the keys, nothing physical is held, and it
//!   is under the point a move, a press or a turn of the wheel goes to; each of them but a drag also asks
//!   that it is where the lane located it, and a release goes out whatever covers its point. Before
//!   a sequence, `Lane::check` refuses a key the lane has no code for, a device or button it does
//!   not send, a shortcut the system takes, and a run the system has not permitted (Accessibility).
//!   What the lane pressed is released on every exit.
//! - **Permissions.** Posting events needs Accessibility, the guard's tap Input Monitoring, a
//!   capture Screen Recording ([`safety::Permission`]): the lane asks the system before each
//!   event, release and read that needs one ([`safety::permitted`]), since the person can take one
//!   back mid-run, and answers `not_supported` naming the one missing, never a prompt it waits on.
//! - **The guard** (`MacosGuard`, on macOS) listens on a session event tap for input the lane did
//!   not send ([`activity`]); a tap the system turned off, a watcher gone and a callback that
//!   panicked all end the run, since it would no longer see the person's input. Code macOS calls
//!   back into runs contained ([`callback`]).
//! - **Reading.** [`roles`] is the role table the accessibility API is read against; the lane
//!   projects the window's accessibility tree onto the wire's nodes (`Lane::read_tree`) through
//!   the bounded walk of `lane::walk`, the window frame's own controls and its title left out
//!   ([`frame`]), and presses an element by its identifier (`Lane::invoke`, `AXPress`), answered
//!   as [`press::pressed`] says.
//! - **Capture.** ScreenCaptureKit's capture of the window alone, from macOS 14 (`capture`).
//!
//! The pure parts (the key, role, coordinate and activity tables, the safety rules, the held keys,
//! the pointer plan, the frame projection, the press's answer and the release gates) build on
//! every host, so their
//! tables run on Linux CI; the parts that call macOS are `cfg(target_os = "macos")`.

pub mod activity;
pub mod callback;
pub mod frame;
pub mod front;
pub mod held;
pub mod keys;
pub mod pointer;
pub mod press;
pub mod roles;
pub mod safety;
pub mod screen;
pub mod version;

#[cfg(target_os = "macos")]
mod ax;
#[cfg(target_os = "macos")]
mod capture;
#[cfg(target_os = "macos")]
mod guard;
#[cfg(target_os = "macos")]
mod quartz;

#[cfg(target_os = "macos")]
pub use guard::MacosGuard;
#[cfg(target_os = "macos")]
pub use lane::MacosLane;

/// Whether the system grants the driver's process `permission`, asked without a prompt: what a
/// run on a Mac reads to tell a host that cannot run the lane from a failure. The lane asks the
/// same before each call that needs one.
#[cfg(target_os = "macos")]
#[must_use]
pub fn granted(permission: safety::Permission) -> bool {
    quartz::granted(permission)
}

/// Release everything the lane holds: the keys through `post_key`, then the mouse buttons through
/// `post_mouse`, each event with the modifier flags the lane holds once the keys' release is over;
/// the mouse is tried whatever the keys came to, a panic included.
///
/// # Errors
///
/// What [`release_outcome`](crate::lane::release_outcome) makes of the two releases:
/// [`Error::ReleaseFailed`](crate::Error::ReleaseFailed) naming everything still held.
///
/// # Panics
///
/// The first part's panic, resumed once both parts were tried and what the other leaves held is
/// logged at error level; discarded instead when the thread is already unwinding.
pub fn release_held(
    keys: &mut held::HeldKeys,
    pointer: &mut pointer::Pointer,
    post_key: impl FnMut(held::Keystroke, u64) -> crate::Result<()>,
    mut post_mouse: impl FnMut(&pointer::MouseEvent, u64) -> crate::Result<()>,
) -> crate::Result<()> {
    let mut panicked = flui_foundation::panic::FirstPanic::new();
    let released_keys = panicked.contain(|| keys.release_all(post_key));
    let flags = keys.flags();
    let released_mouse = panicked.contain(|| pointer.release_all(|event| post_mouse(event, flags)));
    crate::lane::release_settled(panicked, [released_keys, released_mouse])
}

#[cfg(target_os = "macos")]
mod lane {
    use std::time::{Duration, Instant};

    use flui_protocol::geometry::LogicalSize;
    use flui_protocol::input::PointerDevice;
    use flui_protocol::session::{Isolation, Placement};
    use flui_protocol::tree::Tree;

    use super::front::{self, Front};
    use super::guard::MacosGuard;
    use super::held::{HeldKeys, KeyInput, Keystroke};
    use super::keys::{self, KeyName};
    use super::pointer::{Point, Pointer, Step, Wheel};
    use super::safety::{self, Desk, Landing, Permission, Refusal};
    use super::screen::{self, PointRect, WindowInfo};
    use super::{ax, capture, quartz};
    use crate::coordinates::{DevicePoint, WindowGeometry};
    use crate::error::{Error, Result};
    use crate::lane::aim;
    use crate::lane::{
        AccessibilityApi, ActingInput, ActivityGuard, DeliveryCount, Lane, LaneCapabilities,
        PositionFidelity, undisturbed, uninterrupted,
    };
    use crate::steps::OsEvent;

    /// Between two looks at a desktop the lane waits on.
    const MOMENT: Duration = Duration::from_millis(20);

    /// How long a repeat of a held key goes before the lane sends anything else. The system drops a
    /// repeat that another event stands behind when the app comes to read it; an idle app needed 10 ms.
    const REPEAT_APART: Duration = Duration::from_millis(30);

    /// The window the lane sends to: its number, its frame and the content and scale the app
    /// reports.
    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Target {
        number: u32,
        frame: PointRect,
        size: LogicalSize,
        scale: f64,
    }

    impl Target {
        /// Where the lane posts an event aimed at device pixel `device`: see
        /// [`screen::points_of`].
        fn points_of(&self, device: DevicePoint) -> Result<Point> {
            screen::points_of(
                device,
                self.scale,
                screen::content_rect(self.frame, self.size),
            )
        }
    }

    /// Where a pointer event lands: the device pixel the driver aimed at, and the point in global
    /// points the lane posts at.
    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Aim {
        device: DevicePoint,
        at: Point,
    }

    /// Waits until the app has had [`REPEAT_APART`] to read the repeat that went out at `posted`.
    fn repeat_read(posted: Option<Instant>) {
        if let Some(posted) = posted {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: nothing tells when the app has read the repeat"
            )]
            std::thread::sleep(REPEAT_APART.saturating_sub(posted.elapsed()));
        }
    }

    /// The macOS lane for the app whose process is `pid`: see the [module docs](super).
    #[derive(Debug)]
    pub struct MacosLane {
        pid: libc::pid_t,
        target: Option<Target>,
        guard: MacosGuard,
        keys: HeldKeys,
        pointer: Pointer,
        wheel: Wheel,
        /// When the last repeat of a key went out.
        repeated: Option<Instant>,
    }

    impl MacosLane {
        /// A lane driving the app whose process is `pid` in `isolation`: see
        /// [`safety::admit_isolation`] for the modes it runs in.
        ///
        /// # Errors
        ///
        /// As [`safety::admit_isolation`]; `invalid_argument` for a process id past what macOS
        /// numbers processes with.
        pub fn try_new(pid: u32, isolation: Isolation) -> Result<Self> {
            safety::admit_isolation(isolation).map_err(Refusal::into_error)?;
            let pid = libc::pid_t::try_from(pid)
                .map_err(|_| Error::invalid_argument(format!("{pid} is no macOS process id")))?;
            Ok(Self {
                pid,
                target: None,
                guard: MacosGuard::new(),
                keys: HeldKeys::new(),
                pointer: Pointer::new(),
                wheel: Wheel::new(),
                repeated: None,
            })
        }

        /// The app's window `placement` describes, among the process's ordinary windows.
        fn find(&self, placement: &Placement) -> Result<Target> {
            let windows = quartz::windows(false)?;
            let found: Vec<&WindowInfo> = windows
                .iter()
                .filter(|window| {
                    window.pid == self.pid
                        && window.level == screen::NORMAL_LEVEL
                        && screen::is_window(window.bounds, placement.size)
                })
                .collect();
            match found.as_slice() {
                [window] => Ok(Target {
                    number: window.number,
                    frame: window.bounds,
                    size: placement.size,
                    scale: placement.scale,
                }),
                [] => Err(Error::not_found(format!(
                    "process {} shows no window of {} x {}",
                    self.pid, placement.size.width, placement.size.height
                ))),
                several => Err(quartz::lane_error(format!(
                    "process {} shows {} windows of {} x {}; the lane cannot tell which is {}",
                    self.pid,
                    several.len(),
                    placement.size.width,
                    placement.size.height,
                    placement.window
                ))),
            }
        }

        /// The app's window `placement` describes, where it stands, which is the lane's target from now on. A
        /// window where the lane left it is taken to stand; one found elsewhere may be on its way
        /// ([`front::standing`]).
        fn locate(&mut self, placement: &Placement) -> Result<Target> {
            let mut target = self.find(placement)?;
            if self.target != Some(target) {
                let began = Instant::now();
                let rest = || {
                    // No guard listens yet: it is armed for the events, after the window is located.
                    undisturbed(safety::LANE, None)?;
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "ADR-0634: the window server moves a window over some time and tells the app alone"
                    )]
                    std::thread::sleep(MOMENT);
                    Ok(began.elapsed())
                };
                target = front::standing(|| self.find(placement), rest)?;
                self.target = Some(target);
            }
            Ok(target)
        }

        /// The windows on the screen once the lane's window stands still, for an event with a point: one brought
        /// to the front from another space arrives there with it. `on_screen` lists them as they were.
        fn arrived(
            &mut self,
            target: Target,
            on_screen: Vec<WindowInfo>,
        ) -> Result<Vec<WindowInfo>> {
            let frame = |windows: &[WindowInfo]| {
                let window = windows.iter().find(|window| window.number == target.number);
                window.map(|window| window.bounds)
            };
            if frame(&on_screen) == Some(target.frame) {
                return Ok(on_screen);
            }
            let began = Instant::now();
            let _stands = front::standing(
                || Ok(frame(&quartz::windows(true)?)),
                || {
                    undisturbed(safety::LANE, Some(&mut self.guard))?;
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "ADR-0634: the window server moves a window over some time and tells the app alone"
                    )]
                    std::thread::sleep(MOMENT);
                    Ok(began.elapsed())
                },
            )?;
            quartz::windows(true)
        }

        fn target(&self) -> Result<Target> {
            self.target.ok_or_else(|| {
                quartz::lane_error(
                    "the lane has no target window: it sends nothing before it locates one",
                )
            })
        }

        /// The safety rules over the desktop as it is now, for an event landing at `aim`, after
        /// the permission posting needs: the person can take it back mid-run, and an event posted
        /// without it is dropped with no word. The app is brought to the front where something is ahead of
        /// it, and a person who used the desktop meanwhile keeps it.
        fn checked(&mut self, target: Target, aim: Option<Aim>) -> Result<()> {
            Self::permitted(Permission::Accessibility)?;
            let mut way = WayToTheFront {
                pid: self.pid,
                target,
                guard: &mut self.guard,
                on_screen: Vec::new(),
                began: Instant::now(),
            };
            let front = front::come(&mut way)?;
            let mut on_screen = way.on_screen;
            // A drag may move the window itself: it is not waited for with the button down.
            if aim.is_some() && front == Front::Ours && self.pointer.buttons() == 0 {
                on_screen = self.arrived(target, on_screen)?;
            }
            let (buttons, modifiers, other_key) = quartz::physical();
            let mut desk = Desk::quiet();
            desk.front = front;
            desk.buttons = buttons;
            desk.modifiers = modifiers;
            desk.other_key = other_key;
            let landing = aim.map(|aim| {
                let window = (self.pid, target.number);
                let reached = screen::reaches(&on_screen, window, aim.at, || ax::hit_pid(aim.at));
                Landing::new(aim.device, reached.is_ok(), reached.err().flatten())
            });
            safety::check_event(&desk, landing.as_ref()).map_err(Refusal::into_error)?;
            uninterrupted(safety::LANE, &mut self.guard)
        }

        /// The checks of a press, a turn of the wheel or a move with no button held that lands at
        /// `aim`: those of every event, and the window where the lane located it. They may bring it
        /// to the front, so where it stands is read after them.
        fn admits(&mut self, target: Target, aim: Aim) -> Result<()> {
            self.checked(target, Some(aim))?;
            let on_screen = quartz::windows(true)?;
            let now = on_screen
                .iter()
                .find(|window| window.number == target.number)
                .ok_or_else(|| {
                    Error::busy("the app's window left the screen since the lane located it")
                })?;
            aim::unmoved(target.frame, now.bounds)?;
            uninterrupted(safety::LANE, &mut self.guard)
        }

        /// The key event or text `event` is, its key resolved.
        fn key_input(event: &OsEvent) -> Result<Option<KeyInput>> {
            let key_of = |name: &str| {
                keys::resolve(name).ok_or_else(|| {
                    Refusal::UnknownKey {
                        name: name.to_owned(),
                    }
                    .into_error()
                })
            };
            Ok(match event {
                OsEvent::KeyDown(name) => Some(match key_of(name)? {
                    KeyName::Named(key) => KeyInput::Down {
                        key,
                        shift: false,
                        character: None,
                    },
                    KeyName::Character {
                        key,
                        shift,
                        character,
                    } => KeyInput::Down {
                        key,
                        shift,
                        character: Some(character),
                    },
                }),
                OsEvent::KeyUp(name) => Some(match key_of(name)? {
                    KeyName::Named(key) => KeyInput::Up {
                        key,
                        character: None,
                    },
                    KeyName::Character { key, character, .. } => KeyInput::Up {
                        key,
                        character: Some(character),
                    },
                }),
                OsEvent::Text(text) => Some(KeyInput::Text(text.clone())),
                _ => None,
            })
        }

        /// Post the keystrokes of `input` one by one, the desktop read again before each, each
        /// recorded and said in `delivery_count` once it was posted.
        fn type_keys(
            &mut self,
            target: Target,
            input: &KeyInput,
            delivery_count: &mut DeliveryCount,
        ) -> Result<()> {
            let pid = self.pid;
            for stroke in self.keys.plan(input) {
                self.checked(target, None)?;
                self.keys.deliver(stroke, delivery_count, |stroke, flags| {
                    quartz::keystroke(pid, stroke, flags)
                })?;
                if matches!(stroke, Keystroke::Repeat(..)) {
                    self.repeated = Some(Instant::now());
                }
            }
            Ok(())
        }

        /// The step a pointer `event` is, and where it lands.
        fn step_of(target: Target, event: &OsEvent) -> Result<Option<(Step, Aim)>> {
            let aim = |device: DevicePoint| -> Result<Aim> {
                let at = target.points_of(device)?;
                Ok(Aim { device, at })
            };
            Ok(match event {
                OsEvent::PointerMove { device, to, .. } => {
                    let aim = aim(*to)?;
                    let step = Step::Move {
                        device: *device,
                        to: aim.at,
                    };
                    Some((step, aim))
                }
                OsEvent::PointerDown {
                    device, button, at, ..
                } => {
                    let aim = aim(*at)?;
                    let step = Step::Down {
                        device: *device,
                        button: *button,
                        at: aim.at,
                    };
                    Some((step, aim))
                }
                OsEvent::PointerUp {
                    device, button, at, ..
                } => {
                    let aim = aim(*at)?;
                    let step = Step::Up {
                        device: *device,
                        button: *button,
                        at: aim.at,
                    };
                    Some((step, aim))
                }
                _ => None,
            })
        }

        /// Post the pointer `event`, each press, release and turn of the wheel said in
        /// `delivery_count` once it was posted.
        fn pointer(
            &mut self,
            target: Target,
            event: &OsEvent,
            delivery_count: &mut DeliveryCount,
        ) -> Result<()> {
            if let OsEvent::Scroll {
                at,
                delta_x,
                delta_y,
            } = event
            {
                let point = target.points_of(*at)?;
                self.admits(
                    target,
                    Aim {
                        device: *at,
                        at: point,
                    },
                )?;
                // The carry moves only once the turn went out; a turn of no whole point posts
                // nothing and keeps its part of a point for the next.
                let mut wheel = self.wheel;
                let (vertical, horizontal) = wheel.turn(*delta_x, *delta_y, target.scale)?;
                if vertical != 0 || horizontal != 0 {
                    let flags = self.keys.flags();
                    delivery_count.send(&ActingInput, || {
                        quartz::scroll(point, vertical, horizontal, flags)
                    })?;
                }
                self.wheel = wheel;
                return Ok(());
            }
            let Some((step, aim)) = Self::step_of(target, event)? else {
                return Ok(());
            };
            let events = self.pointer.plan(step)?;
            match step {
                Step::Down { .. } => self.admits(target, aim)?,
                // Held back by the desktop's checks, a release would leave the app with the button
                // down; one posted without the permission is dropped with no word.
                Step::Up { .. } => Self::permitted(Permission::Accessibility)?,
                Step::Move { .. } if self.pointer.buttons() == 0 => self.admits(target, aim)?,
                Step::Move { .. } => self.checked(target, Some(aim))?,
            }
            let flags = self.keys.flags();
            self.pointer
                .deliver(&events, delivery_count, |event| quartz::mouse(event, flags))
        }

        /// Refuse a call that needs `permission` when the system has not granted it.
        fn permitted(permission: Permission) -> Result<()> {
            safety::permitted(permission, quartz::granted(permission)).map_err(Refusal::into_error)
        }
    }

    /// The desktop while the app is brought to its front.
    struct WayToTheFront<'a> {
        pid: i32,
        target: Target,
        guard: &'a mut MacosGuard,
        /// The windows on the screen, as the last look found them.
        on_screen: Vec<WindowInfo>,
        began: Instant,
    }

    impl front::Desktop for WayToTheFront<'_> {
        fn look(&mut self) -> Result<Front> {
            let window = (self.pid, self.target.number);
            let is_there = quartz::windows(false)?
                .iter()
                .any(|shown| (shown.pid, shown.number) == window);
            if !is_there {
                return Ok(Front::WindowGone);
            }
            self.on_screen = quartz::windows(true)?;
            let front = screen::front_window(&self.on_screen);
            let is_active = || ax::is_active(self.pid);
            let ahead = front::ahead(window, front, ax::focused_pid(), is_active);
            Ok(ahead.map_or(Front::Ours, Front::Behind))
        }

        fn undisturbed(&mut self) -> Result<()> {
            undisturbed(safety::LANE, Some(&mut *self.guard))
        }

        fn ask(&mut self) {
            ax::bring_to_front(self.pid, self.target.frame);
        }

        fn rest(&mut self) {
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: the window server brings a window forward over some time and tells the app alone"
            )]
            std::thread::sleep(MOMENT);
        }

        fn waited(&self) -> Duration {
            self.began.elapsed()
        }
    }

    impl Lane for MacosLane {
        fn name(&self) -> &'static str {
            safety::LANE
        }

        fn capabilities(&self) -> LaneCapabilities {
            // The mouse alone: Quartz has no touch event, and FLUI's AppKit host reads a pen's
            // tablet events as the mouse (`pointer`).
            LaneCapabilities::new(
                vec![PointerDevice::Mouse],
                true,
                Isolation::Shared,
                PositionFidelity::Exact,
            )
            .accessibility(AccessibilityApi::Ax)
        }

        fn guard(&mut self) -> Option<&mut dyn ActivityGuard> {
            Some(&mut self.guard)
        }

        fn locate_window(&mut self, placement: &Placement) -> Result<WindowGeometry> {
            let target = self.locate(placement)?;
            Ok(screen::window_geometry(
                screen::content_origin(target.frame, target.size),
                target.size,
                target.scale,
            ))
        }

        fn check(&mut self, events: &[OsEvent]) -> Result<()> {
            let mut inputs = Vec::new();
            let mut pointer = self.pointer;
            for event in events {
                if let Some(input) = Self::key_input(event)? {
                    inputs.push(input);
                    continue;
                }
                // The pointer's plan, as the lane will post it: a device it lacks, a button no
                // event carries.
                let step = match event {
                    OsEvent::PointerMove { device, .. } => Some(Step::Move {
                        device: *device,
                        to: Point::default(),
                    }),
                    OsEvent::PointerDown { device, button, .. } => Some(Step::Down {
                        device: *device,
                        button: *button,
                        at: Point::default(),
                    }),
                    OsEvent::PointerUp { device, button, .. } => Some(Step::Up {
                        device: *device,
                        button: *button,
                        at: Point::default(),
                    }),
                    _ => None,
                };
                if let Some(step) = step {
                    for planned in pointer.plan(step)? {
                        pointer.apply(&planned);
                    }
                }
            }
            if let Some(handler) = self.keys.system_shortcut(&inputs) {
                return Err(Refusal::SystemShortcut { handler }.into_error());
            }
            Self::permitted(Permission::Accessibility)
        }

        fn send(&mut self, event: &OsEvent) -> Result<()> {
            self.send_counted(event, &mut DeliveryCount::default())
        }

        /// A key event or text is a keystroke or several, a press, a release and a turn of the
        /// wheel one input each, each said once it was posted, so an event cut part way is
        /// partly sent.
        fn send_counted(
            &mut self,
            event: &OsEvent,
            delivery_count: &mut DeliveryCount,
        ) -> Result<()> {
            // `send_guarded` refuses it first; a caller that sends directly hears the same.
            if matches!(event, OsEvent::Composition(_)) {
                return Err(crate::lane::no_composition(self.name()));
            }
            // `send_guarded` waits it out.
            if matches!(event, OsEvent::Pause(_)) {
                return Ok(());
            }
            let target = self.target()?;
            // Whatever comes next, a mouse event too, would drop a repeat still unread.
            repeat_read(self.repeated.take());
            if let Some(input) = Self::key_input(event)? {
                return self.type_keys(target, &input, delivery_count);
            }
            self.pointer(target, event, delivery_count)
        }

        fn release_all(&mut self) -> Result<()> {
            // A release without Accessibility would be dropped with no word: it is refused, and
            // what it would have released stays held and is named (`Error::ReleaseFailed`).
            let pid = self.pid;
            repeat_read(self.repeated.take());
            super::release_held(
                &mut self.keys,
                &mut self.pointer,
                |stroke, flags| {
                    Self::permitted(Permission::Accessibility)?;
                    quartz::keystroke(pid, stroke, flags).map_err(Error::from)
                },
                |event, flags| {
                    Self::permitted(Permission::Accessibility)?;
                    quartz::mouse(event, flags)
                },
            )
        }

        fn read_tree(&mut self, placement: &Placement, _app: &Tree) -> Result<Tree> {
            Self::permitted(Permission::Accessibility)?;
            let target = self.locate(placement)?;
            let mut tree = ax::read(self.pid, target.frame, target.scale)?;
            if let Some(root) = tree.nodes.iter_mut().next() {
                root.window = Some(placement.window);
            }
            Ok(tree)
        }

        fn invoke(&mut self, placement: &Placement, identifier: &str, _app: &Tree) -> Result<()> {
            Self::permitted(Permission::Accessibility)?;
            let target = self.locate(placement)?;
            ax::press(self.pid, target.frame, target.scale, identifier)
        }

        fn capture_window(&mut self, placement: &Placement) -> Result<crate::pixels::Image> {
            let target = self.locate(placement)?;
            capture::capture(target.number, target.frame, target.size, target.scale)
        }
    }
}
