//! The native Wayland host against a real compositor: its window against the
//! window conformance checks of `flui-testing`, with what the compositor said
//! in its configures as the readback, and its loop's wakes.
//!
//! The cases need a compositor: they run where `WAYLAND_DISPLAY` names one (a
//! headless Weston in a test session) and say they were skipped elsewhere.
//! The cases of [`optional`] need more of it than xdg-shell: each says what
//! it could not run on a compositor that lacks it, and they run a second
//! time under a headless sway, which has what Weston lacks.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use flui_foundation::PopupId;
use flui_foundation::geometry::{Rect, Size, WindowMetrics};
use flui_native::testing::app::{self, AppCall};
use flui_native::testing::portal::PortalParentRequest;
use flui_native::testing::wayland::{
    ClientFrameReport, MAX_BUFFER_SCALE, bridge_focus, client_frame_report, compositor_report,
    fullscreen_on, offers_activation, outputs, present, present_popup, run_for, suspend,
};
use flui_native::{ExitAnswer, HostWindow, Platform as _, WaylandPlatform};
use flui_platform::PlatformInput;
use flui_platform::WindowFrame;
use flui_platform::input::pointer::PointerEvent;
use flui_platform::popup::{
    PlacementAlignment, PlacementSide, PopupArea, PopupCommand, PopupEvent, PopupGeneration,
    PopupPage, PopupPlacement, PopupShow, PopupSurfaceChange,
};
use flui_platform::{
    IconImage, PlatformWindow, UnsupportedReason, WindowCapability, WindowCommand, WindowExtent,
    WindowIcon, WindowOptions,
};
use flui_testing::window_commands::AdmitAndApply as _;
use flui_testing::window_conformance::{self, Readback, WindowFixture};
use flui_testing::window_handler::{HandlerCall, RecordingWindowHandler};

use crate::placement::{self, Place};

/// The platform on the compositor `WAYLAND_DISPLAY` names, or `None` where
/// there is none to run against. Where `FLUI_REQUIRE_WAYLAND` is set (CI
/// starts a headless Weston and sets it), a missing compositor fails the case
/// instead of skipping it.
fn platform(case: &str) -> Option<WaylandPlatform> {
    if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|name| name.is_empty()) {
        assert!(
            std::env::var_os("FLUI_REQUIRE_WAYLAND").is_none(),
            "{case}: FLUI_REQUIRE_WAYLAND is set and WAYLAND_DISPLAY names no compositor"
        );
        eprintln!("{case}: skipped, WAYLAND_DISPLAY names no compositor");
        return None;
    }
    Some(WaylandPlatform::try_new().expect("the compositor WAYLAND_DISPLAY names answers"))
}

/// The height of the title bar a window draws itself.
fn client_frame_header(report: &ClientFrameReport) -> f64 {
    report
        .pieces
        .iter()
        .find(|(piece, _)| *piece == "header")
        .map_or(0.0, |(_, (_, _, _, height))| *height)
}

/// A Wayland window for the conformance checks. Dropping it closes the window
/// and settles, so a case that fails part way leaves no window behind.
struct WaylandFixture {
    platform: WaylandPlatform,
    window: Rc<dyn HostWindow>,
    handler: Rc<RecordingWindowHandler>,
    /// How many of the frames the window asked for were drawn.
    drawn: Cell<usize>,
    /// A second window that took the activation, closed as the fixture goes.
    cover: Option<Rc<dyn HostWindow>>,
}

impl WaylandFixture {
    fn open(platform: WaylandPlatform, title: &str) -> Self {
        Self::open_with(platform, WindowOptions::default().title(title))
    }

    fn open_with(platform: WaylandPlatform, options: WindowOptions) -> Self {
        let handler = RecordingWindowHandler::new();
        let window = platform
            .open_window(options, Rc::clone(&handler) as _)
            .expect("a Wayland window opens");
        let mut fixture = Self {
            platform,
            window,
            handler,
            drawn: Cell::new(0),
            cover: None,
        };
        fixture.settle();
        fixture
    }

    /// Present a frame for each the window asked for since the last look, as
    /// a renderer would: the raster side's notice, then the commit.
    fn draw_requested_frames(&self) {
        let asked = self
            .handler
            .calls()
            .iter()
            .filter(|call| matches!(call, HandlerCall::FrameRequested(_)))
            .count();
        if asked > self.drawn.get() {
            self.drawn.set(asked);
            self.window
                .surface_target()
                .pre_present_notify(None, flui_platform::SwapChainStatistics::None);
            let _ = present(self.window.as_ref());
        }
    }

    /// The scale the window's buffer is to be drawn at: the one the
    /// compositor asks for, up to the largest a buffer is drawn at. The
    /// compositor's is the fractional one it prefers for the surface, else
    /// the whole one, else that of the output the surface entered, as the
    /// display source reads it on its own connection.
    fn scale(&self) -> f64 {
        self.asked_scale().min(MAX_BUFFER_SCALE)
    }

    /// The scale the compositor asks the window's buffer to be drawn at.
    fn asked_scale(&self) -> f64 {
        let Some(report) = compositor_report(self.window.as_ref()) else {
            return 1.0;
        };
        if let Some(scale) = report.fractional_scale.filter(|scale| *scale > 0) {
            return f64::from(scale) / 120.0;
        }
        if let Some(scale) = report.preferred_scale {
            return f64::from(scale);
        }
        let display = self.window.state().display;
        self.platform
            .display_snapshot()
            .ok()
            .and_then(|snapshot| {
                snapshot
                    .displays()
                    .iter()
                    .find(|info| Some(info.id) == display)
                    .map(|info| info.scale_factor.get())
            })
            .unwrap_or(1.0)
    }
}

impl WindowFixture for WaylandFixture {
    fn window(&self) -> Rc<dyn PlatformWindow> {
        Rc::clone(&self.window) as Rc<dyn PlatformWindow>
    }

    /// What the compositor sent, read here by xdg-shell's own numbering and
    /// never through the window's decoding: the size where it sized the window
    /// itself (maximized or fullscreen), the activation, and whether it draws
    /// the window (configured, on an output, not suspended). A floating
    /// window's size is its client's, which the compositor does not report.
    fn readback(&self) -> Readback {
        /// `xdg_toplevel.state` values, as xdg-shell numbers them.
        const MAXIMIZED: u32 = 1;
        const FULLSCREEN: u32 = 2;
        const ACTIVATED: u32 = 4;
        const SUSPENDED: u32 = 9;

        let report =
            compositor_report(self.window.as_ref()).expect("the window is a Wayland window");
        let has = |state: u32| report.states.contains(&state);
        let (width, height) = report.size;
        // The configure sizes the window geometry, of which a title bar the
        // window draws itself is not content.
        let header = client_frame_report(self.window.as_ref())
            .map_or(0.0, |frame| client_frame_header(&frame));
        let metrics = (width > 0 && height > 0 && (has(MAXIMIZED) || has(FULLSCREEN)))
            .then(|| {
                WindowMetrics::from_logical(
                    Size::new(f64::from(width), f64::from(height) - header),
                    flui_foundation::geometry::DevicePixelRatio::try_new(self.scale())
                        .expect("the compositor's scale is a ratio a screen has"),
                )
                .ok()
            })
            .flatten();
        Readback {
            metrics,
            focused: has(ACTIVATED),
            active: has(ACTIVATED),
            // A toplevel is shown while it is one; whether the compositor
            // draws it is its occlusion. A window it has not shown yet is on
            // no output and waits for its first frame unoccluded.
            visible: report.toplevel,
            occluded: Some(
                report.configures == 0
                    || has(SUSPENDED)
                    || (report.shown && report.outputs.is_empty()),
            ),
            material: None,
        }
    }

    /// Run the loop until the snapshot stops moving, drawing each frame the
    /// window asks for the way its renderer would.
    fn settle(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut last = self.window.state().revision;
        let mut quiet_since = Instant::now();
        while Instant::now() < deadline {
            run_for(&self.platform, Duration::from_millis(25)).expect("the loop turns");
            self.draw_requested_frames();
            let now = self.window.state().revision;
            if now == last {
                if quiet_since.elapsed() >= Duration::from_millis(250) {
                    return;
                }
            } else {
                last = now;
                quiet_since = Instant::now();
            }
        }
    }

    /// A Wayland window takes `WindowCommand::Close`, which the checks use; the
    /// compositor's own close has no lever a test can pull.
    fn close(&mut self) {
        self.window.close_for_cleanup();
        self.settle();
    }

    /// What a native Wayland window answers on any compositor: the input
    /// regions it honours do not depend on the globals beside `wl_seat`.
    fn input_capabilities(&self) -> flui_platform::input::capabilities::InputCapabilities {
        flui_native::input::availability::wayland(
            flui_native::input::availability::WaylandInputGlobals::default(),
        )
    }

    fn has_native_surface(&self) -> bool {
        true
    }

    /// A compositor tells no client of another's pointer constraint: the
    /// `confined` and `locked` it sends reach the window alone, and are the
    /// snapshot's own source, so the fixture has nothing apart from it to read
    /// and leaves the grab check to the snapshot.
    fn held_grab(&self) -> Option<flui_platform::CursorGrab> {
        None
    }

    /// The compositor activates a constraint once the pointer is over the
    /// window: whether its last `wl_pointer` crossing left it, or none came
    /// (a headless compositor's pointer rests where it started).
    fn grab_waits_for_a_pointer(&self) -> bool {
        let over = self
            .handler
            .calls()
            .iter()
            .rev()
            .find_map(|call| match call {
                HandlerCall::Input(PlatformInput::Pointer(PointerEvent::Enter(_))) => Some(true),
                HandlerCall::Input(PlatformInput::Pointer(PointerEvent::Leave(_))) => Some(false),
                _ => None,
            });
        over != Some(true)
    }

    /// A second window, which the compositor activates as it maps it (Weston
    /// and sway give a new toplevel the keyboard), takes the keyboard from the
    /// first. Where the compositor moves no activation (no seat), it is
    /// closed again and the fixture has no lever.
    fn take_focus_away(&mut self) -> bool {
        /// `xdg_toplevel.state`'s `activated`.
        const ACTIVATED: u32 = 4;

        let activated = |window: &dyn HostWindow| {
            compositor_report(window)
                .expect("a Wayland window")
                .states
                .contains(&ACTIVATED)
        };
        let cover = self
            .platform
            .open_window(
                WindowOptions::default().title("taking the focus"),
                RecordingWindowHandler::new() as _,
            )
            .expect("a second window opens");
        for _ in 0..20 {
            run_for(&self.platform, Duration::from_millis(50)).expect("the loop turns");
            cover
                .surface_target()
                .pre_present_notify(None, flui_platform::SwapChainStatistics::None);
            let _ = present(cover.as_ref());
            if activated(cover.as_ref()) && !activated(self.window.as_ref()) {
                break;
            }
        }
        let moved = activated(cover.as_ref()) && !activated(self.window.as_ref());
        if moved {
            self.cover = Some(cover);
        } else {
            cover.close_for_cleanup();
        }
        self.settle();
        moved
    }

    /// A frame drawn as the renderer would into a window of its own (the
    /// compositor shows no frame of a window an earlier check minimized, and
    /// Wayland cannot bring it back), then the next asked for, turning the
    /// loop until a frame request carries the compositor's report of one
    /// drawn, or two seconds pass: `presented` follows the compositor's
    /// repaint, and the window's next frame request carries it. Each request
    /// without a report is answered with another frame, as a renderer
    /// answers it: a compositor that tiles sizes the window as it maps,
    /// and the commit that acknowledges the size replaces the first frame
    /// before a refresh shows it (`discarded`).
    fn present_and_request_frame(&mut self) -> Option<flui_platform::FrameRequest> {
        let handler = RecordingWindowHandler::new();
        let window = self
            .platform
            .open_window(
                WindowOptions::default().title("presenting"),
                Rc::clone(&handler) as _,
            )
            .expect("a Wayland window opens");
        run_for(&self.platform, Duration::from_millis(200)).expect("the loop turns");
        // A report of a frame shown before this one may still wait for a
        // request: the one wanted is this frame's.
        let presented_since = flui_platform::EventTime::now();
        let draw = |frame: u64| {
            window.surface_target().pre_present_notify(
                Some(flui_testing::window_conformance::fixture_frame(frame)),
                flui_platform::SwapChainStatistics::None,
            );
            let _ = present(window.as_ref());
        };
        let mut drawn = 1;
        draw(drawn);
        handler.take_calls();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut last = None;
        while Instant::now() < deadline
            && last.is_none_or(|request: flui_platform::FrameRequest| {
                request
                    .presented
                    .is_none_or(|presented| presented.at < presented_since)
            })
        {
            window.request_redraw();
            run_for(&self.platform, Duration::from_millis(20)).expect("the loop turns");
            for call in handler.take_calls() {
                if let HandlerCall::FrameRequested(request) = call {
                    last = Some(request);
                    if request
                        .presented
                        .is_some_and(|presented| presented.at >= presented_since)
                    {
                        eprintln!(
                            "the frame request after a shown frame: vsync {:?}, presented {:?}",
                            request.vsync, request.presented
                        );
                        break;
                    }
                    drawn += 1;
                    draw(drawn);
                }
            }
        }
        window.close_for_cleanup();
        run_for(&self.platform, Duration::from_millis(100)).expect("the loop turns");
        last
    }
}

impl Drop for WaylandFixture {
    fn drop(&mut self) {
        if let Some(cover) = self.cover.take() {
            cover.close_for_cleanup();
        }
        self.window.close_for_cleanup();
        self.settle();
    }
}

/// The input conformance table on a real Wayland window's capability
/// snapshot (`backend_conformance::wayland_window_conforms`).
#[test]
fn the_wayland_window_input_conforms() {
    super::backend_conformance::wayland_window_conforms();
}

#[test]
fn the_wayland_window_conforms() {
    let Some(platform) = platform("the_wayland_window_conforms") else {
        return;
    };
    let mut fixture = WaylandFixture::open(platform, "window conformance");
    window_conformance::assert_conforms(&mut fixture);
}

/// A compositor that maximized a window before it went fullscreen (Weston's
/// desktop shell) maximizes it again as it leaves fullscreen: asked for normal
/// mode, the window leaves that too, and the compositor's own configure says
/// so.
#[test]
fn a_window_maximized_before_fullscreen_returns_to_normal() {
    use flui_platform::WindowMode::{Fullscreen, Maximized, Normal};

    let Some(platform) = platform("a_window_maximized_before_fullscreen_returns_to_normal") else {
        return;
    };
    let mut fixture = WaylandFixture::open(platform, "maximized under fullscreen");
    for mode in [Maximized, Fullscreen, Normal] {
        fixture
            .window
            .admit_and_apply(WindowCommand::SetMode(mode))
            .unwrap_or_else(|refusal| panic!("SetMode({mode:?}) was refused: {refusal:?}"));
        fixture.settle();
        assert_eq!(fixture.window.state().mode, mode, "after SetMode({mode:?})");
    }
    let report = compositor_report(fixture.window.as_ref()).expect("a Wayland window");
    // xdg-shell's `maximized` (1) and `fullscreen` (2).
    assert!(
        !report.states.contains(&1) && !report.states.contains(&2),
        "the compositor still sizes the window: {report:?}"
    );
}

/// A window left normal, maximized or fullscreen opens in the next run in that
/// mode, over the content size it had in normal mode. Where it stands is the
/// compositor's to say, which tells a client nothing of it. A compositor that
/// carries out no maximize (sway) leaves that mode out.
#[test]
fn a_window_opens_where_the_last_run_left_it() {
    use flui_platform::WindowMode::{Fullscreen, Maximized, Normal};

    let case = "a_window_opens_where_the_last_run_left_it";
    for left_in in [Normal, Maximized, Fullscreen] {
        let Some(last) = platform(case) else {
            return;
        };
        let options = placement::first_run(&last);
        let mut last = WaylandFixture::open_with(last, options);
        let was = Place::of(&last.platform, &last.window.state());
        // The mode a window opens in needs no command.
        let asked = if left_in == Normal {
            Ok(())
        } else {
            last.window.admit_and_apply(WindowCommand::SetMode(left_in))
        };
        last.settle();
        // xdg-shell's `maximized` (1). A compositor that maximizes no window says so and the
        // command is refused (sway from 1.11), or answers the request with a window that is not
        // maximized (sway 1.9).
        let report = compositor_report(last.window.as_ref()).expect("a Wayland window");
        if left_in == Maximized && (asked.is_err() || !report.states.contains(&1)) {
            optional::Optional::Maximize.missing(case, "the other modes");
            continue;
        }
        asked.unwrap_or_else(|refusal| panic!("SetMode({left_in:?}): {refusal:?}"));
        let left = last.window.state();
        assert_eq!(left.mode, left_in);
        Place::of(&last.platform, &left).assert_same(&was, "left");
        let stored = placement::remember(&last.platform, &left);
        drop(last);

        let next = platform(case).expect("the compositor of the last run");
        let options = placement::next_run(&next, &stored);
        let mut next = WaylandFixture::open_with(next, options);
        let state = next.window.state();
        assert_eq!(state.mode, left_in, "opened in the mode it was left in");
        Place::of(&next.platform, &state).assert_same(&was, "opened");
        if left_in != Normal {
            next.window
                .admit_and_apply(WindowCommand::SetMode(Normal))
                .unwrap_or_else(|refusal| panic!("SetMode(Normal): {refusal:?}"));
            next.settle();
        }
        let state = next.window.state();
        assert_eq!(state.mode, Normal);
        Place::of(&next.platform, &state).assert_same(&was, "in normal mode");
    }
}

/// A compositor takes a window that hides off every output, and maps it again
/// as it is shown, with the content size and the title it had: it takes the
/// surface's second role, and its frames. Sway says of no output that the hidden
/// surface left it, so what it is on is asked of a shown window alone.
#[test]
fn a_hidden_window_leaves_the_screen_and_comes_back() {
    let Some(platform) = platform("a_hidden_window_leaves_the_screen_and_comes_back") else {
        return;
    };
    let mut fixture = WaylandFixture::open(platform, "hidden and shown");
    let on_screen = |fixture: &WaylandFixture| {
        let report = compositor_report(fixture.window.as_ref()).expect("a Wayland window");
        report.shown && !report.outputs.is_empty()
    };
    let before = fixture.window.state();
    for round in 0..3 {
        assert!(on_screen(&fixture), "round {round}: shown");
        for (command, shown) in [(WindowCommand::Hide, false), (WindowCommand::Show, true)] {
            fixture.window.admit_and_apply(command).expect("admitted");
            let deadline = Instant::now() + Duration::from_secs(3);
            while on_screen(&fixture) != shown {
                assert!(
                    Instant::now() < deadline,
                    "round {round}: the window is on a screen: {}",
                    !shown
                );
                fixture.settle();
            }
        }
        let after = fixture.window.state();
        assert_eq!(
            (&after.title, after.content_size, after.mode),
            (&before.title, before.content_size, before.mode)
        );
    }
}

/// A compositor puts a window's popup beside its anchor, with the gap between them, keeps a buffer
/// on its surface, answers a page of another size with the place of that one, and takes it off
/// before its window, all without a protocol error. A compositor of an older shell offers none.
#[test]
fn the_wayland_popup_conforms() {
    let Some(platform) = platform("the_wayland_popup_conforms") else {
        return;
    };
    let mut fixture = WaylandFixture::open(platform, "with a popup");
    let state = fixture.window.state();
    if !state.capabilities.popups().is_available() {
        assert_eq!(state.popup_area, PopupArea::Inside);
        eprintln!("the_wayland_popup_conforms: skipped, the shell is older than version 3");
        return;
    }
    assert!(
        matches!(state.popup_area, PopupArea::Compositor { .. }),
        "{:?}",
        state.popup_area
    );
    let id = PopupId::from_wire(std::num::NonZeroU64::MIN);
    let anchor = Rect::from_ltrb(20.0, 30.0, 120.0, 54.0);
    let show = |width: f64, generation| {
        let size = WindowExtent::try_new(Size::new(width, 80.0)).expect("an extent");
        let placement = PopupPlacement::new(PlacementSide::Below)
            .alignment(PlacementAlignment::Start)
            .fallback(PlacementSide::Above)
            .gap(4.0);
        let page = PopupPage::new(size, anchor, placement);
        let show = PopupShow::new(id, page).generation(generation);
        let command = WindowCommand::Popup(PopupCommand::Show(Box::new(show)));
        fixture.window.admit_and_apply(command).expect("admitted");
    };
    let placed = |generation| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            run_for(&fixture.platform, Duration::from_millis(25)).expect("the loop turns");
            fixture.draw_requested_frames();
            for call in fixture.handler.calls() {
                match call {
                    HandlerCall::Popup(_, PopupEvent::Dismissed(why)) => {
                        panic!("the compositor took the popup away: {why:?}")
                    }
                    HandlerCall::Popup(
                        _,
                        PopupEvent::Placed {
                            generation: answered,
                            rect,
                            side,
                        },
                    ) if answered == generation => return (rect, side),
                    _ => {}
                }
            }
            assert!(Instant::now() < deadline, "no place for {generation:?}");
        }
    };
    let mut generation = PopupGeneration::FIRST;
    for width in [160.0, 240.0] {
        show(width, generation);
        let (rect, side) = placed(generation);
        assert_eq!(rect.size(), Size::new(width, 80.0));
        assert_eq!(rect.left(), anchor.left());
        let gap = match side {
            PlacementSide::Above => anchor.top() - rect.bottom(),
            _ => rect.top() - anchor.bottom(),
        };
        assert_eq!(gap, 4.0, "{side:?} {rect:?}");
        assert!(present_popup(fixture.window.as_ref(), id));
        generation = generation.next();
    }
    // A title bar the window draws itself is part of what the compositor counts from: as it goes,
    // the popup is asked for again, and stays where it was over the content.
    let bar =
        client_frame_report(fixture.window.as_ref()).map(|report| client_frame_header(&report));
    if bar.is_some_and(|bar| bar > 0.0) {
        let last = || {
            let places = |call| match call {
                HandlerCall::Popup(_, PopupEvent::Placed { rect, .. }) => Some(rect),
                _ => None,
            };
            let calls = fixture.handler.calls().into_iter();
            let places: Vec<_> = calls.filter_map(places).collect();
            (places.len(), *places.last().expect("a place"))
        };
        let (count, rect) = last();
        let bare = WindowCommand::SetFrame(WindowFrame::None);
        fixture.window.admit_and_apply(bare).expect("admitted");
        let deadline = Instant::now() + Duration::from_secs(5);
        while last().0 == count {
            assert!(Instant::now() < deadline, "asked for no other place");
            run_for(&fixture.platform, Duration::from_millis(25)).expect("the loop turns");
            fixture.draw_requested_frames();
        }
        assert_eq!(last().1, rect);
    } else {
        eprintln!("the_wayland_popup_conforms: the window draws no title bar here");
    }
    fixture.settle();
    fixture.close();
    let calls = fixture.handler.calls();
    let at = |wanted: HandlerCall| calls.iter().position(|call| *call == wanted);
    let released = at(HandlerCall::PopupSurfaceChanged(
        id,
        PopupSurfaceChange::Release,
    ));
    assert!(released.is_some() && released < at(HandlerCall::Closed));
}

/// A window the compositor suspends (occluded) is given no frame, and gives up
/// no frame callback however long it waits; the frame asked for meanwhile is
/// delivered once the compositor shows it again. Neither Weston 13 nor sway
/// 1.9 sends `suspended` (xdg-shell version 6), so the configure's state is
/// put to the window by `testing::wayland::suspend`, as the compositor's
/// configure would.
#[test]
fn an_occluded_window_is_given_its_frame_once_shown() {
    let case = "an_occluded_window_is_given_its_frame_once_shown";
    let Some(platform) = platform(case) else {
        return;
    };
    let fixture = WaylandFixture::open(platform, "occluded");
    fixture.handler.take_calls();
    assert!(
        suspend(fixture.window.as_ref(), true),
        "a configured window"
    );
    let state = fixture.window.state();
    assert!(
        state.visible && state.occluded && !state.is_seen(),
        "a suspended window is shown and occluded: {state:?}"
    );
    // A present armed its callback and the compositor, not showing the
    // window, never answers it; a frame is asked for behind it.
    fixture
        .window
        .surface_target()
        .pre_present_notify(None, flui_platform::SwapChainStatistics::None);
    fixture.window.request_redraw();
    run_for(&fixture.platform, Duration::from_millis(2500)).expect("the loop turns");
    assert_eq!(
        frames(&fixture.handler),
        0,
        "no frame, and no callback given up, while the window is not shown"
    );
    assert!(suspend(fixture.window.as_ref(), false));
    run_for(&fixture.platform, Duration::from_millis(300)).expect("the loop turns");
    assert_eq!(
        frames(&fixture.handler),
        1,
        "the frame asked for while occluded comes once the window is shown"
    );
}

/// A configured window the compositor has not shown yet is on no output (a
/// surface enters one only once it is mapped with a frame), and it is not
/// occluded: an application holds frames back from an occluded window, so it
/// would never draw the frame that maps it.
#[test]
fn a_window_waits_for_its_first_frame_unoccluded() {
    let case = "a_window_waits_for_its_first_frame_unoccluded";
    let Some(platform) = platform(case) else {
        return;
    };
    let handler = RecordingWindowHandler::new();
    let window = platform
        .open_window(
            WindowOptions::default().title("first frame"),
            Rc::clone(&handler) as _,
        )
        .expect("a Wayland window opens");
    run_for(&platform, Duration::from_millis(300)).expect("the loop turns");
    let report = compositor_report(window.as_ref()).expect("a Wayland window");
    assert!(
        report.configures > 0 && !report.shown && report.outputs.is_empty(),
        "configured, not shown and on no output before its first frame: {report:?}"
    );
    let state = window.state();
    assert!(
        state.visible && !state.occluded,
        "a window before its first frame is not occluded: {state:?}"
    );
    window.close_for_cleanup();
    run_for(&platform, Duration::from_millis(100)).expect("the loop turns");
}

fn frames(handler: &RecordingWindowHandler) -> usize {
    handler
        .take_calls()
        .iter()
        .filter(|call| matches!(call, HandlerCall::FrameRequested(_)))
        .count()
}

/// A settled window asks for no frame of its own; a redraw asked for on
/// another thread wakes the loop and reaches the window's handler.
#[test]
fn a_redraw_from_another_thread_reaches_the_window() {
    let Some(platform) = platform("a_redraw_from_another_thread_reaches_the_window") else {
        return;
    };
    let fixture = WaylandFixture::open(platform, "redraw from another thread");
    fixture.handler.take_calls();
    run_for(&fixture.platform, Duration::from_millis(300)).expect("the loop turns");
    assert_eq!(
        frames(&fixture.handler),
        0,
        "a settled window asks for no frame"
    );

    // Asked while the loop blocks with nothing to do: only the wake reaches it
    // before the run ends.
    let requester = fixture.window.redraw_requester();
    let asking = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        requester.request_redraw();
    });
    run_for(&fixture.platform, Duration::from_millis(400)).expect("the loop turns");
    asking.join().expect("the asking thread");
    assert_eq!(
        frames(&fixture.handler),
        1,
        "the redraw asked for on another thread is one frame"
    );
}

/// A present that is skipped (an outdated surface, a zero size) commits
/// nothing, so the frame callback it armed never comes: the next frame waits
/// for the callback's grace, not for good.
#[test]
fn a_frame_callback_no_commit_carried_is_given_up() {
    let Some(platform) = platform("a_frame_callback_no_commit_carried_is_given_up") else {
        return;
    };
    let fixture = WaylandFixture::open(platform, "a skipped present");
    fixture.handler.take_calls();
    // The raster side armed the callback and then presented nothing.
    fixture
        .window
        .surface_target()
        .pre_present_notify(None, flui_platform::SwapChainStatistics::None);
    fixture.window.request_redraw();
    run_for(&fixture.platform, Duration::from_millis(300)).expect("the loop turns");
    assert_eq!(
        frames(&fixture.handler),
        0,
        "the frame waits on the callback first"
    );
    run_for(&fixture.platform, Duration::from_millis(1200)).expect("the loop turns");
    assert_eq!(
        frames(&fixture.handler),
        1,
        "the frame is delivered once the lost callback is given up"
    );
}

/// A run bootstraps, opens a window, and ends with its last window when the
/// application lets it; the application hears the quit once.
#[test]
fn a_wayland_run_ends_with_its_last_window() {
    let Some(platform) = platform("a_wayland_run_ends_with_its_last_window") else {
        return;
    };
    let window_handler = RecordingWindowHandler::new();
    let opened = Rc::clone(&window_handler);
    let log = app::AppLog::new();
    log.answer_exit_policy(ExitAnswer::End);
    log.bootstrap(move |owner| {
        let window = owner
            .open_window(WindowOptions::default().title("a run"), opened as _)
            .expect("a window opens in the bootstrap")
            .try_ready()
            .expect("at once");
        window
            .admit_and_apply(WindowCommand::Close)
            .expect("the window closes");
        Ok(())
    });
    Box::new(platform)
        .run(Rc::clone(&log) as _)
        .expect("the run ends");
    assert_eq!(log.count(AppCall::Ready), 1);
    assert_eq!(
        log.count(AppCall::ExitPolicy),
        1,
        "asked once, at the last close"
    );
    assert_eq!(log.count(AppCall::Quit), 1, "the quit is heard once");
    assert_eq!(window_handler.count(&HandlerCall::Closed), 1);
}

/// A wake deadline that came due is offered to the windows once: a window
/// that produces no frame for it does not turn the loop into a busy one, and
/// the loop waits for the next wake.
#[test]
fn a_due_deadline_no_frame_serves_leaves_the_loop_idle() {
    let Some(platform) = platform("a_due_deadline_no_frame_serves_leaves_the_loop_idle") else {
        return;
    };
    let log = app::AppLog::new();
    let due = Instant::now();
    log.answer_deadline(Some(due));
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    log.bootstrap(move |owner| {
        let window = owner
            .open_window(
                WindowOptions::default().title("a due deadline"),
                RecordingWindowHandler::new() as _,
            )
            .expect("a window opens")
            .try_ready()
            .expect("at once");
        // The loop holds the window until it closes; the run ends on the quit
        // below, which releases it.
        drop(window);
        let proxy = owner.proxy();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            stopped.store(true, Ordering::SeqCst);
            let _ = proxy.request_quit();
        });
        Ok(())
    });
    Box::new(platform)
        .run(Rc::clone(&log) as _)
        .expect("the run ends");
    assert!(stop.load(Ordering::SeqCst), "the run ended on the quit");
    let asked = log.count(AppCall::WakeDeadline);
    assert!(
        asked < 20,
        "the loop asked for its deadline {asked} times in half a second: it spun"
    );
}

/// A turn deadline asked with no window open gives the owner a turn at its
/// instant, within a second of it, and is asked a few times, not polled.
#[test]
fn a_turn_deadline_gives_the_owner_a_turn_with_no_window() {
    let Some(platform) = platform("a_turn_deadline_gives_the_owner_a_turn_with_no_window") else {
        return;
    };
    let log = app::AppLog::new();
    let due = Rc::new(std::cell::OnceCell::new());
    let answer = Rc::clone(&due);
    log.answer_turn_deadline_with(move || {
        Some(*answer.get_or_init(|| Instant::now() + Duration::from_millis(80)))
    });
    let turns = Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = Rc::clone(&turns);
    let quit_at = Rc::clone(&due);
    log.bootstrap(move |owner| {
        // The run ends anyway after three seconds, so a loop that never gives
        // the turn fails the assertion below instead of hanging.
        let stop = owner.proxy();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            let _ = stop.request_quit();
        });
        let quit = owner.proxy();
        owner.on_wake(Box::new(move || {
            let now = Instant::now();
            seen.borrow_mut().push(now);
            if quit_at.get().is_some_and(|due| now >= *due) {
                let _ = quit.request_quit();
            }
        }));
        Ok(())
    });
    Box::new(platform)
        .run(Rc::clone(&log) as _)
        .expect("the run ends");
    let due: Instant = *due.get().expect("the deadline was asked");
    assert!(
        turns
            .borrow()
            .iter()
            .any(|turn: &Instant| *turn >= due && *turn < due + Duration::from_secs(1)),
        "the deadline gave the owner its turn: {:?}",
        turns.borrow()
    );
    let questions = log.count(AppCall::TurnDeadline);
    assert!(questions < 20, "asked {questions} times: polled");
}

/// An exit policy that opens a window and then panics is the run's first
/// failure: the loop goes on for the window, a later handler (the wake
/// deadline) panics and leaves the loop, and the policy's panic is the one
/// that comes out of `run`.
#[test]
fn a_parked_exit_policy_panic_comes_out_ahead_of_a_later_one() {
    let Some(platform) = platform("a_parked_exit_policy_panic_comes_out_ahead_of_a_later_one")
    else {
        return;
    };
    let log = app::AppLog::new();
    let failed = Rc::new(Cell::new(false));
    log.bootstrap(|owner| {
        owner.request_exit_policy_reevaluation();
        let proxy = owner.proxy();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(10));
            let _ = proxy.request_quit();
        });
        Ok(())
    });
    log.react({
        let failed = Rc::clone(&failed);
        move |call, owner| match call {
            AppCall::ExitPolicy => {
                let window = owner
                    .open_window(
                        WindowOptions::default().title("kept by the policy"),
                        RecordingWindowHandler::new() as _,
                    )
                    .expect("a window opens")
                    .try_ready()
                    .expect("at once");
                // The loop holds the window until it closes.
                drop(window);
                failed.set(true);
                panic!("the exit policy");
            }
            AppCall::WakeDeadline if failed.get() => panic!("a later handler"),
            _ => {}
        }
    });
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Box::new(platform).run(Rc::clone(&log) as _)
    }));
    let payload = ran.expect_err("the run returned");
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"the exit policy"));
    assert_eq!(log.count(AppCall::ExitPolicy), 1);
}

/// A frame that serves one obligation and leaves the next due at the same
/// instant earns that one its own frame: the instant is armed again once a
/// frame ran, so three obligations due at one instant get three frames.
#[test]
fn a_deadline_its_frame_left_due_again_gets_another_frame() {
    let Some(platform) = platform("a_deadline_its_frame_left_due_again_gets_another_frame") else {
        return;
    };
    const OBLIGATIONS: usize = 3;
    let log = app::AppLog::new();
    let due = Instant::now() + Duration::from_millis(60);
    let pending = Rc::new(Cell::new(OBLIGATIONS));
    let served = Rc::new(Cell::new(0));
    let asked = Rc::clone(&pending);
    log.answer_deadline_with(move || (asked.get() > 0).then_some(due));
    let (frame_pending, frame_served) = (Rc::clone(&pending), Rc::clone(&served));
    log.bootstrap(move |owner| {
        let handler = RecordingWindowHandler::new();
        // Every frame is produced; one at or after the instant serves an
        // obligation.
        handler.react_to_frame(move |_| {
            if frame_pending.get() == 0 || Instant::now() < due {
                return;
            }
            frame_pending.set(frame_pending.get() - 1);
            frame_served.set(frame_served.get() + 1);
        });
        let window = owner
            .open_window(
                WindowOptions::default().title("a deadline due again"),
                handler as _,
            )
            .expect("a window opens")
            .try_ready()
            .expect("at once");
        drop(window);
        let proxy = owner.proxy();
        std::thread::spawn(move || {
            // Room for three frames on a slow compositor.
            std::thread::sleep(Duration::from_millis(1500));
            let _ = proxy.request_quit();
        });
        Ok(())
    });
    Box::new(platform)
        .run(Rc::clone(&log) as _)
        .expect("the run ends");
    assert_eq!(
        served.get(),
        OBLIGATIONS,
        "each obligation due at one instant gets its frame"
    );
}

/// The platform's display connection answers the display every window target
/// of the platform answers, and keeps answering it after the window closed,
/// when the target answers nothing (ADR-0305 §2).
#[test]
fn a_surface_targets_display_equals_the_platforms_connection() {
    use raw_window_handle::{HandleError, HasDisplayHandle as _};

    let case = "a_surface_targets_display_equals_the_platforms_connection";
    let Some(platform) = platform(case) else {
        return;
    };
    let connection = platform.display_connection();
    let mut fixture = WaylandFixture::open(platform, "display");
    let target = fixture.window.surface_target();
    let display = connection
        .display_handle()
        .expect("the connection answers its display")
        .as_raw();
    assert_eq!(
        target
            .display_handle()
            .expect("an open window answers")
            .as_raw(),
        display,
        "the window's target is on the connection's display"
    );
    assert!(
        matches!(display, raw_window_handle::RawDisplayHandle::Wayland(_)),
        "a Wayland display: {display:?}"
    );
    fixture.close();
    assert!(matches!(
        target.display_handle(),
        Err(HandleError::Unavailable)
    ));
    assert_eq!(
        connection
            .display_handle()
            .expect("the connection outlives the window")
            .as_raw(),
        display
    );
}

/// The cases whose subject a compositor may not offer: a protocol beside
/// xdg-shell, a second output, a seat. Each says what it could not run on the
/// compositor it met, and fails instead where `FLUI_REQUIRE_COMPOSITOR` lists
/// what it lacked ([`Optional::missing`]). CI's headless Weston 13 lacks most
/// of them, so CI's `test` job runs this module again under a
/// headless sway, requiring what sway offers.
mod optional {
    use super::*;

    /// What a case needs of the compositor that one may not offer.
    #[derive(Debug, Clone, Copy)]
    pub(super) enum Optional {
        /// A second output.
        TwoOutputs,
        /// A seat, without which a compositor activates no window.
        Seat,
        /// `xdg_activation_v1`.
        XdgActivation,
        /// `zxdg_decoration_manager_v1`.
        XdgDecoration,
        /// `wp_fractional_scale_manager_v1`.
        FractionalScale,
        /// `zxdg_exporter_v2`.
        XdgForeign,
        /// `zwlr_foreign_toplevel_manager_v1`, through which another client reads
        /// a window's app id.
        ForeignToplevels,
        /// `xdg_toplevel_icon_manager_v1`.
        ToplevelIcon,
        /// A maximized window: a tiling compositor has none.
        Maximize,
    }

    impl Optional {
        /// Every subject, which `FLUI_REQUIRE_COMPOSITOR` names from.
        const ALL: [Self; 9] = [
            Self::TwoOutputs,
            Self::Seat,
            Self::XdgActivation,
            Self::XdgDecoration,
            Self::FractionalScale,
            Self::XdgForeign,
            Self::ForeignToplevels,
            Self::ToplevelIcon,
            Self::Maximize,
        ];

        /// The subjects `FLUI_REQUIRE_COMPOSITOR`, a comma-separated list,
        /// names. A name of no subject fails the case that reads it: a typo
        /// would otherwise turn a required case back into a passing skip.
        fn required() -> Vec<Self> {
            let listed = std::env::var("FLUI_REQUIRE_COMPOSITOR").unwrap_or_default();
            listed
                .split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(|name| {
                    Self::ALL
                        .into_iter()
                        .find(|subject| subject.name() == name)
                        .unwrap_or_else(|| {
                            panic!(
                                "FLUI_REQUIRE_COMPOSITOR names `{name}`, no subject of {:?}",
                                Self::ALL.map(Self::name)
                            )
                        })
                })
                .collect()
        }

        /// The name `FLUI_REQUIRE_COMPOSITOR` lists it by.
        const fn name(self) -> &'static str {
            match self {
                Self::TwoOutputs => "two-outputs",
                Self::Seat => "seat",
                Self::XdgActivation => "xdg-activation",
                Self::XdgDecoration => "xdg-decoration",
                Self::FractionalScale => "fractional-scale",
                Self::XdgForeign => "xdg-foreign",
                Self::ForeignToplevels => "foreign-toplevel",
                Self::ToplevelIcon => "toplevel-icon",
                Self::Maximize => "maximize",
            }
        }

        /// The compositor lacks it, so `case` could not run its subject and
        /// ran `instead`. That is said in the case's output; where
        /// `FLUI_REQUIRE_COMPOSITOR`, a comma-separated list, names it, the
        /// case fails: the run was to prove the subject on a compositor that
        /// has it.
        pub(super) fn missing(self, case: &str, instead: &str) {
            assert!(
                !Self::required()
                    .iter()
                    .any(|subject| subject.name() == self.name()),
                "{case}: FLUI_REQUIRE_COMPOSITOR lists {}, which the compositor lacks",
                self.name()
            );
            eprintln!(
                "{case}: skipped, the compositor lacks `{}`; {instead}",
                self.name()
            );
        }
    }

    /// The compositor a case of this module runs against, as the module's
    /// [`super::platform`] gives it, once `FLUI_REQUIRE_COMPOSITOR` is read:
    /// a name of no subject fails every case before it runs, whether or not
    /// the compositor offers what the case needs, and with no compositor.
    fn platform(case: &str) -> Option<WaylandPlatform> {
        let required = Optional::required();
        if !required.is_empty() {
            eprintln!("{case}: the compositor must offer {required:?}");
        }
        super::platform(case)
    }

    /// A window the compositor moves to another output of the same scale names
    /// that output's display, its handler hears the change, and its scale stays;
    /// moved back, it names the first display again. A client has no other way to
    /// put its window on an output than fullscreen on it, so that is how the test
    /// moves it. Needs a compositor with two outputs and a seat: Weston on its X11
    /// backend with `--output-count=2` (desktop-shell places a fullscreen window on
    /// the output it names only when it activates it, which needs a seat). Sway
    /// leaves a window on the output it went fullscreen on, so the way back is
    /// Weston's. With one output the case is skipped.
    #[test]
    fn a_window_moved_to_another_output_names_its_display() {
        use flui_platform::WindowMode::Normal;

        let case = "a_window_moved_to_another_output_names_its_display";
        let Some(platform) = platform(case) else {
            return;
        };
        let announced = outputs(&platform);
        if announced.len() < 2 {
            Optional::TwoOutputs.missing(case, "nothing of the case ran");
            return;
        }
        let mut fixture = WaylandFixture::open(platform, "moved between outputs");
        let on_output = |fixture: &WaylandFixture| {
            compositor_report(fixture.window.as_ref())
                .expect("a Wayland window")
                .outputs
        };
        let entered = on_output(&fixture);
        let [first_output] = entered[..] else {
            panic!("the window opens on one output: {entered:?}");
        };
        let before = fixture.window.state();
        let first = before.display.expect("the window names its display");
        let other = announced
            .iter()
            .copied()
            .find(|output| *output != first_output)
            .expect("a second output");

        fixture.handler.take_calls();
        assert!(fullscreen_on(
            &fixture.platform,
            fixture.window.as_ref(),
            other
        ));
        fixture.settle();
        assert_eq!(on_output(&fixture), vec![other], "the compositor moved it");
        let moved = fixture.window.state();
        let second = moved.display.expect("the moved window names its display");
        assert_ne!(second, first, "the window names the output it moved to");
        let displays = fixture
            .platform
            .display_snapshot()
            .expect("the displays are read");
        assert!(
            displays.displays().iter().any(|info| info.id == second),
            "{second:?} is a display of the snapshot: {displays:?}"
        );
        assert_eq!(
            moved.metrics.map(WindowMetrics::scale),
            before.metrics.map(WindowMetrics::scale),
            "both outputs have one scale"
        );
        assert!(
            fixture.handler.count(&HandlerCall::StateChanged) > 0,
            "the handler hears the move"
        );

        fixture
            .window
            .admit_and_apply(WindowCommand::SetMode(Normal))
            .expect("the window leaves fullscreen");
        fixture.settle();
        assert_eq!(
            fixture.window.state().display,
            Some(first),
            "back on the first output: {:?}",
            on_output(&fixture)
        );
    }

    /// `xdg_toplevel.state`'s `activated`.
    const ACTIVATED: u32 = 4;

    /// A window tells its accessibility bridge each change of the compositor's
    /// activation: activated as it opens, and not once another window takes it.
    /// Where the compositor activates no window (a headless Weston has no seat),
    /// only the first half runs, and the test says so.
    #[test]
    fn the_accessibility_bridge_follows_the_compositors_activation() {
        let case = "the_accessibility_bridge_follows_the_compositors_activation";
        let Some(platform) = platform(case) else {
            return;
        };
        let fixture = WaylandFixture::open(platform, "activated first");
        let activated = |window: &dyn HostWindow| {
            compositor_report(window)
                .expect("a Wayland window")
                .states
                .contains(&ACTIVATED)
        };
        let first = fixture.window.as_ref();
        assert_eq!(bridge_focus(first), Some(activated(first)), "as it opened");
        if !activated(first) {
            Optional::Seat.missing(
                case,
                "no window is activated, so only the bridge as the window opened was checked",
            );
            return;
        }
        let second = fixture
            .platform
            .open_window(
                WindowOptions::default().title("activated second"),
                RecordingWindowHandler::new() as _,
            )
            .expect("a second window opens");
        for _ in 0..10 {
            run_for(&fixture.platform, Duration::from_millis(50)).expect("the loop turns");
            second
                .surface_target()
                .pre_present_notify(None, flui_platform::SwapChainStatistics::None);
            let _ = present(second.as_ref());
            if activated(second.as_ref()) && !activated(first) {
                break;
            }
        }
        run_for(&fixture.platform, Duration::from_millis(100)).expect("the loop turns");
        assert!(
            activated(second.as_ref()) && !activated(first),
            "the compositor moved its activation to the second window"
        );
        assert_eq!(bridge_focus(second.as_ref()), Some(true));
        assert_eq!(
            bridge_focus(first),
            Some(false),
            "the first window told its bridge it is no longer active"
        );
        second.close_for_cleanup();
        eprintln!("{case}: the activation moved, and both bridges heard it");
    }

    /// `WindowCommand::Activate` asks the compositor for an activation token and
    /// hands it back once it comes: the window does not focus itself, the
    /// compositor decides from the token. The test gives no user input, so the
    /// token names the one thing the seats report, the focus a covering window
    /// took, and the test says whether the covered one came forward: that is
    /// the compositor's rule. Where the compositor takes no activation request
    /// (Weston 13 has no `xdg_activation_v1`), the command is refused at
    /// admission as the device's; where it activates no window (no seat), the
    /// covering half is not run, and the test says so.
    #[test]
    fn an_activation_asks_the_compositor_with_a_token() {
        let case = "an_activation_asks_the_compositor_with_a_token";
        let Some(platform) = platform(case) else {
            return;
        };
        let mut fixture = WaylandFixture::open(platform, "activated on request");
        let capabilities = fixture.window.state().capabilities;
        let activates = capabilities.activates();
        if !offers_activation(&fixture.platform) {
            let refused = WindowCommand::Activate
                .admit(&capabilities)
                .expect_err("a compositor without xdg-activation takes no activation");
            assert_eq!(
                refused.unsupported().map(|unsupported| unsupported.reason),
                Some(UnsupportedReason::NotOnThisDevice),
                "refused as this compositor's"
            );
            Optional::XdgActivation.missing(case, "only the refusal was checked");
            return;
        }
        assert_eq!(
            activates,
            WindowCapability::Emulated,
            "the compositor decides what an activation does"
        );
        let activated = |window: &dyn HostWindow| {
            compositor_report(window)
                .expect("a Wayland window")
                .states
                .contains(&ACTIVATED)
        };
        let cover = fixture
            .platform
            .open_window(
                WindowOptions::default().title("covering"),
                RecordingWindowHandler::new() as _,
            )
            .expect("a second window opens");
        for _ in 0..10 {
            run_for(&fixture.platform, Duration::from_millis(50)).expect("the loop turns");
            cover
                .surface_target()
                .pre_present_notify(None, flui_platform::SwapChainStatistics::None);
            let _ = present(cover.as_ref());
        }
        fixture.settle();
        let covered = !activated(fixture.window.as_ref());
        fixture
            .window
            .admit_and_apply(WindowCommand::Activate)
            .unwrap_or_else(|refusal| panic!("Activate was refused: {refusal:?}"));
        fixture.settle();
        let report = compositor_report(fixture.window.as_ref()).expect("a Wayland window");
        assert_eq!(
            (report.activation_tokens, report.activations),
            (1, 1),
            "the compositor answered the token request the command made, and the window handed \
         the token back"
        );
        let came_forward = activated(fixture.window.as_ref());
        // Whether the window comes forward is the compositor's rule, so it is
        // told and not checked. The test gives no user input, and the token
        // names the one thing the seats report, the focus the covering window
        // took: sway and Mutter leave the window behind, KWin lets the
        // application that has the focus hand it to another of its windows.
        if !covered {
            Optional::Seat.missing(
                case,
                "no window is activated, so the token was not asked from behind a cover",
            );
        }
        cover.close_for_cleanup();
        eprintln!("{case}: covered {covered}, activated after the request {came_forward}");
    }

    /// `zxdg_toplevel_decoration_v1.mode`'s server side.
    const SERVER_SIDE: u32 = 2;

    /// Who draws a window's frame, as the compositor's configure and the
    /// window's own surfaces say, checked against the snapshot: where the
    /// compositor answered with its frame (`xdg-decoration`'s server side) the
    /// window draws none, and elsewhere the window draws its own exactly when it
    /// is decorated, a title bar above its content inside its geometry.
    fn assert_frame_agrees(fixture: &WaylandFixture, context: &str) {
        let mode = compositor_report(fixture.window.as_ref())
            .expect("a Wayland window")
            .frame_mode;
        let own = client_frame_report(fixture.window.as_ref()).expect("a Wayland window");
        let state = fixture.window.state();
        if mode == Some(SERVER_SIDE) {
            assert!(
                !own.has_header(),
                "{context}: the compositor draws the frame, and the window draws none: {own:?}"
            );
            assert!(
                state.frame.has_system_title_bar(),
                "{context}: the compositor's frame"
            );
            return;
        }
        assert_eq!(
            own.has_header(),
            state.frame.has_system_title_bar(),
            "{context}: the window draws its own frame exactly when decorated: {own:?}"
        );
        let content = state.content_size.get();
        if own.has_header() {
            let header = client_frame_header(&own);
            assert_eq!(
                own.geometry,
                Some((0.0, -header, content.width, content.height + header)),
                "{context}: the geometry is the title bar and the content"
            );
            assert_eq!(
                state.outer.size().height,
                content.height + header,
                "{context}: the outer size holds the title bar"
            );
        } else if let Some(geometry) = own.geometry {
            assert_eq!(
                geometry,
                (0.0, 0.0, content.width, content.height),
                "{context}: with no frame the geometry is the content"
            );
        }
    }

    /// A window's frame is the compositor's where it draws one, and the window's
    /// own where it leaves the frame to the client: turned off and on, the
    /// snapshot says who draws it each time, and where the compositor overrules
    /// the request (sway draws a frame around every tiled window) the command is
    /// no longer offered. A compositor without `xdg-decoration` (Weston) draws no
    /// frame, so the window draws its own and takes the command. Under sway the
    /// test's config floats the window titled "a floating frame", whose request
    /// sway honours.
    #[test]
    fn a_window_has_the_frame_its_compositor_leaves_it() {
        use flui_platform::UnsupportedReason::NotOnThisDevice;

        let case = "a_window_has_the_frame_its_compositor_leaves_it";
        for title in ["a floating frame", "a tiled frame"] {
            let Some(platform) = platform(case) else {
                return;
            };
            let mut fixture = WaylandFixture::open(platform, title);
            let refusal = |fixture: &WaylandFixture, wanted: bool| {
                WindowCommand::SetFrame(if wanted {
                    WindowFrame::System
                } else {
                    WindowFrame::None
                })
                .admit(&fixture.window.state().capabilities)
                .err()
                .and_then(|refused| refused.unsupported().map(|unsupported| unsupported.reason))
            };
            assert!(
                fixture.window.state().frame.has_system_title_bar(),
                "{title}: a window opened decorated has a frame, whoever draws it"
            );
            assert_frame_agrees(&fixture, &format!("{title}, opened"));
            let answered = compositor_report(fixture.window.as_ref())
                .expect("a Wayland window")
                .frame_mode;
            if answered.is_none() {
                Optional::XdgDecoration.missing(
                    case,
                    "the frame is the window's own, which is what was checked",
                );
            }
            let first = fixture.window.state().frame.has_system_title_bar();
            for wanted in [!first, first] {
                if let Some(reason) = refusal(&fixture, wanted) {
                    assert_eq!(reason, NotOnThisDevice, "{title}");
                    eprintln!("{case}: {title}: the compositor decides the frame");
                    break;
                }
                fixture
                    .window
                    .admit_and_apply(WindowCommand::SetFrame(if wanted {
                        WindowFrame::System
                    } else {
                        WindowFrame::None
                    }))
                    .expect("an offered command is applied");
                fixture.settle();
                let context = format!("{title}, after SetFrame with the system frame {wanted}");
                assert_frame_agrees(&fixture, &context);
                let decorated = fixture.window.state().frame.has_system_title_bar();
                if decorated == wanted {
                    eprintln!("{case}: {context}: honoured");
                } else {
                    assert_eq!(
                        refusal(&fixture, !decorated),
                        Some(NotOnThisDevice),
                        "{context}: an overruled request is no longer offered"
                    );
                    eprintln!("{case}: {context}: overruled by the compositor");
                    break;
                }
            }
        }
    }

    /// A window draws its buffer at the fractional scale the compositor prefers
    /// for its surface (`wp_fractional_scale_v1`, a numerator over 120): the
    /// snapshot's scale is that fraction, and its drawable area the logical size
    /// times it, rounded half away from zero as the protocol asks. A fraction
    /// past the largest scale a buffer is drawn at is drawn at that one (a
    /// sway output scaled 20 runs it). Where the compositor sends none
    /// (Weston), the scale is a whole one.
    #[test]
    fn a_window_draws_at_the_compositors_fractional_scale() {
        let case = "a_window_draws_at_the_compositors_fractional_scale";
        let Some(platform) = platform(case) else {
            return;
        };
        let fixture = WaylandFixture::open(platform, "a fractional scale");
        let report = compositor_report(fixture.window.as_ref()).expect("a Wayland window");
        let state = fixture.window.state();
        let metrics = state.metrics.expect("a configured window has metrics");
        let Some(numerator) = report.fractional_scale else {
            assert_eq!(metrics.scale().get().fract(), 0.0, "a whole scale");
            Optional::FractionalScale.missing(case, "only the whole scale was checked");
            return;
        };
        let asked = f64::from(numerator) / 120.0;
        let scale = asked.min(MAX_BUFFER_SCALE);
        assert_eq!(
            metrics.scale().get(),
            scale,
            "the compositor's fraction, {asked}, up to the largest"
        );
        let physical = metrics.physical();
        let expected = |logical: f64| (logical * scale).round();
        assert_eq!(
            (f64::from(physical.width), f64::from(physical.height)),
            (
                expected(state.content_size.width()),
                expected(state.content_size.height())
            ),
            "the drawable area is the logical size at {scale}"
        );
        eprintln!("{case}: drawn at {scale} ({numerator}/120): {metrics:?}");
    }

    /// A second client of the compositor, which reads a window's export apart
    /// from the window: it imports the handle as a portal does
    /// (`zxdg_importer_v2`), and hears when the compositor revokes it.
    mod foreign_client {
        use wayland_client::globals::{GlobalListContents, registry_queue_init};
        use wayland_client::protocol::wl_registry::{self, WlRegistry};
        use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
        use wayland_protocols::xdg::foreign::zv2::client::zxdg_imported_v2::{
            self, ZxdgImportedV2,
        };
        use wayland_protocols::xdg::foreign::zv2::client::zxdg_importer_v2::{
            self, ZxdgImporterV2,
        };

        #[derive(Default)]
        pub(super) struct Heard {
            destroyed: bool,
        }

        impl Dispatch<WlRegistry, GlobalListContents> for Heard {
            fn event(
                _: &mut Self,
                _: &WlRegistry,
                _: wl_registry::Event,
                _: &GlobalListContents,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }

        impl Dispatch<ZxdgImporterV2, ()> for Heard {
            fn event(
                _: &mut Self,
                _: &ZxdgImporterV2,
                _: zxdg_importer_v2::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }

        impl Dispatch<ZxdgImportedV2, ()> for Heard {
            fn event(
                heard: &mut Self,
                _: &ZxdgImportedV2,
                event: zxdg_imported_v2::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let zxdg_imported_v2::Event::Destroyed = event {
                    heard.destroyed = true;
                }
            }
        }

        /// The other client.
        pub(super) struct ForeignClient {
            queue: EventQueue<Heard>,
            heard: Heard,
            /// The compositor announces `zxdg_exporter_v2`.
            pub(super) exporter_offered: bool,
            importer: Option<ZxdgImporterV2>,
            imported: Option<ZxdgImportedV2>,
        }

        impl ForeignClient {
            /// Connect to the compositor `WAYLAND_DISPLAY` names.
            #[expect(
                clippy::disallowed_methods,
                reason = "a test's second client reads the whole registry of the compositor under test"
            )]
            pub(super) fn connect() -> Self {
                let connection = Connection::connect_to_env().expect("the compositor answers");
                let (globals, queue) =
                    registry_queue_init::<Heard>(&connection).expect("the registry is read");
                let exporter_offered = globals.contents().with_list(|list| {
                    list.iter()
                        .any(|global| global.interface == "zxdg_exporter_v2")
                });
                let importer = globals
                    .bind::<ZxdgImporterV2, _, _>(&queue.handle(), 1..=1, ())
                    .ok();
                Self {
                    queue,
                    heard: Heard::default(),
                    exporter_offered,
                    importer,
                    imported: None,
                }
            }

            /// Import `handle` as a portal would, and wait for the compositor.
            pub(super) fn import(&mut self, handle: &str) {
                let importer = self
                    .importer
                    .as_ref()
                    .expect("an importer beside the exporter");
                self.imported =
                    Some(importer.import_toplevel(handle.to_owned(), &self.queue.handle(), ()));
                self.queue
                    .roundtrip(&mut self.heard)
                    .expect("the compositor answers");
            }

            /// Whether the compositor revoked what was imported, as of now.
            pub(super) fn revoked(&mut self) -> bool {
                self.queue
                    .roundtrip(&mut self.heard)
                    .expect("the compositor answers");
                self.heard.destroyed
            }
        }
    }

    /// A second client that lists the compositor's toplevels with their titles
    /// and app ids (`zwlr_foreign_toplevel_manager_v1`), as a dock or a task
    /// bar does.
    mod toplevel_list {
        use wayland_client::globals::{GlobalListContents, registry_queue_init};
        use wayland_client::protocol::wl_registry::{self, WlRegistry};
        use wayland_client::{
            Connection, Dispatch, EventQueue, Proxy as _, QueueHandle, event_created_child,
        };
        use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::{
            self, ZwlrForeignToplevelHandleV1,
        };
        use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::{
            self, ZwlrForeignToplevelManagerV1,
        };

        /// A toplevel as the compositor describes it.
        #[derive(Debug, Default, Clone)]
        pub(super) struct Toplevel {
            id: Option<wayland_client::backend::ObjectId>,
            pub(super) title: Option<String>,
            pub(super) app_id: Option<String>,
        }

        #[derive(Default)]
        pub(super) struct Heard {
            toplevels: Vec<Toplevel>,
        }

        impl Heard {
            fn of(&mut self, handle: &ZwlrForeignToplevelHandleV1) -> &mut Toplevel {
                let id = handle.id();
                if let Some(index) = self
                    .toplevels
                    .iter()
                    .position(|toplevel| toplevel.id.as_ref() == Some(&id))
                {
                    return &mut self.toplevels[index];
                }
                self.toplevels.push(Toplevel {
                    id: Some(id),
                    ..Toplevel::default()
                });
                self.toplevels.last_mut().expect("BUG: just pushed")
            }
        }

        impl Dispatch<WlRegistry, GlobalListContents> for Heard {
            fn event(
                _: &mut Self,
                _: &WlRegistry,
                _: wl_registry::Event,
                _: &GlobalListContents,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }

        impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for Heard {
            fn event(
                heard: &mut Self,
                _: &ZwlrForeignToplevelManagerV1,
                event: zwlr_foreign_toplevel_manager_v1::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } = event {
                    heard.of(&toplevel);
                }
            }

            event_created_child!(Heard, ZwlrForeignToplevelManagerV1, [
                zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
            ]);
        }

        impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for Heard {
            fn event(
                heard: &mut Self,
                handle: &ZwlrForeignToplevelHandleV1,
                event: zwlr_foreign_toplevel_handle_v1::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    zwlr_foreign_toplevel_handle_v1::Event::Title { title } => {
                        heard.of(handle).title = Some(title);
                    }
                    zwlr_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                        heard.of(handle).app_id = Some(app_id);
                    }
                    zwlr_foreign_toplevel_handle_v1::Event::Closed => {
                        let id = handle.id();
                        heard
                            .toplevels
                            .retain(|toplevel| toplevel.id.as_ref() != Some(&id));
                    }
                    _ => {}
                }
            }
        }

        /// The other client.
        pub(super) struct ToplevelList {
            queue: EventQueue<Heard>,
            heard: Heard,
            _manager: ZwlrForeignToplevelManagerV1,
        }

        impl ToplevelList {
            /// Connect to the compositor `WAYLAND_DISPLAY` names; `None` where
            /// it lists no toplevels to clients.
            #[expect(
                clippy::disallowed_methods,
                reason = "a test's second client reads the whole registry of the compositor under test"
            )]
            pub(super) fn connect() -> Option<Self> {
                let connection = Connection::connect_to_env().expect("the compositor answers");
                let (globals, queue) =
                    registry_queue_init::<Heard>(&connection).expect("the registry is read");
                let manager = globals
                    .bind::<ZwlrForeignToplevelManagerV1, _, _>(&queue.handle(), 1..=3, ())
                    .ok()?;
                Some(Self {
                    queue,
                    heard: Heard::default(),
                    _manager: manager,
                })
            }

            /// The toplevels the compositor lists now.
            pub(super) fn toplevels(&mut self) -> Vec<Toplevel> {
                self.queue
                    .roundtrip(&mut self.heard)
                    .expect("the compositor answers");
                self.heard.toplevels.clone()
            }
        }
    }

    /// A compositor that takes icons (`xdg_toplevel_icon_manager_v1`) keeps
    /// the window through one of its own, another and none: a picture it
    /// refuses, by its shape or its buffer, ends the connection. What it draws
    /// is its shell's, which no client reads. Where it takes none, the command
    /// is refused at admission as the device's.
    #[test]
    fn a_window_keeps_its_connection_through_its_icons() {
        let case = "a_window_keeps_its_connection_through_its_icons";
        let Some(platform) = platform(case) else {
            return;
        };
        let fixture = WaylandFixture::open(platform, "a window with an icon");
        let capabilities = fixture.window.state().capabilities;
        let picture = |side: u16, pixel: [u8; 4]| {
            let pixels = pixel.repeat(usize::from(side).pow(2));
            WindowIcon::from(IconImage::try_new(side, pixels).expect("a square of pixels"))
        };
        if !capabilities.sets_icon().is_available() {
            let refused = WindowCommand::SetIcon(Some(picture(32, [255; 4])))
                .admit(&capabilities)
                .expect_err("a compositor without icons takes none");
            assert_eq!(
                refused.unsupported().map(|unsupported| unsupported.reason),
                Some(UnsupportedReason::NotOnThisDevice),
                "refused as this compositor's"
            );
            Optional::ToplevelIcon.missing(case, "only the refusal was checked");
            return;
        }
        for icon in [
            Some(picture(512, [255, 0, 0, 128])),
            Some(picture(24, [0, 0, 255, 255])),
            None,
        ] {
            fixture
                .window
                .admit_and_apply(WindowCommand::SetIcon(icon))
                .expect("the compositor takes icons");
            let _ = present(fixture.window.as_ref());
            run_for(&fixture.platform, Duration::from_millis(100))
                .expect("the compositor kept the connection");
        }
    }

    /// A window of a host started with an application id carries it as its
    /// app id from its first commit, which another client (a dock, a task bar)
    /// reads beside its title and a shell matches against the desktop entry
    /// named by the id. Where the compositor lists no toplevels to clients
    /// (Weston), the case is skipped.
    #[test]
    fn a_window_carries_the_application_id_it_was_started_with() {
        let case = "a_window_carries_the_application_id_it_was_started_with";
        if platform(case).is_none() {
            return;
        }
        let Some(mut list) = toplevel_list::ToplevelList::connect() else {
            Optional::ForeignToplevels.missing(case, "the app id was not read back");
            return;
        };
        let app_id = flui_foundation::AppId::try_new("com.example.Notes").expect("an app id");
        let platform = WaylandPlatform::try_new_for(&app_id)
            .expect("the compositor WAYLAND_DISPLAY names answers");
        let fixture = WaylandFixture::open(platform, "an identified window");
        let toplevels = list.toplevels();
        let listed = toplevels
            .iter()
            .find(|toplevel| toplevel.title.as_deref() == Some("an identified window"))
            .unwrap_or_else(|| panic!("the window is listed: {toplevels:?}"));
        assert_eq!(listed.app_id.as_deref(), Some("com.example.Notes"));
        drop(fixture);
    }

    /// The portal parent `fixture`'s window answers one request, once the
    /// compositor named the export.
    fn portal_parent(fixture: &WaylandFixture) -> flui_platform::PortalParent {
        let mut request = PortalParentRequest::ask(fixture.window.as_ref());
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(parent) = request.answer() {
                return parent;
            }
            assert!(Instant::now() < deadline, "the window named its parent");
            run_for(&fixture.platform, Duration::from_millis(25)).expect("the loop turns");
        }
    }

    /// A window the compositor exports (`xdg-foreign` v2) for a portal request
    /// hands it the parent `wayland:<handle>`, which another client imports as
    /// a valid window while the request holds it, and which names nothing once
    /// the request lets it go: the compositor revokes the import. A closed
    /// window hands out no parent. Where the compositor offers no exporter
    /// (Weston), there is no parent.
    #[test]
    fn a_portal_parent_names_the_window_while_its_request_holds_the_export() {
        let case = "a_portal_parent_names_the_window_while_its_request_holds_the_export";
        let Some(platform) = platform(case) else {
            return;
        };
        let mut fixture = WaylandFixture::open(platform, "a portal's parent");
        let mut other = foreign_client::ForeignClient::connect();
        let parent = portal_parent(&fixture);
        if !other.exporter_offered {
            assert!(parent.is_none(), "no export without an exporter");
            Optional::XdgForeign.missing(case, "only the absence of a parent was checked");
            return;
        }
        let name = parent.as_str().to_owned();
        let handle = name
            .strip_prefix("wayland:")
            .unwrap_or_else(|| panic!("a Wayland portal parent: {name}"));
        other.import(handle);
        assert!(
            !other.revoked(),
            "the compositor knows {handle} as a window while the request holds it"
        );

        drop(parent);
        run_for(&fixture.platform, Duration::from_millis(50)).expect("the loop turns");
        assert!(
            other.revoked(),
            "the export is released when the request lets its parent go"
        );

        let second = portal_parent(&fixture);
        assert_ne!(
            second.as_str(),
            name,
            "each request exports the window anew"
        );
        drop(second);

        fixture.close();
        assert!(
            portal_parent(&fixture).is_none(),
            "a closed window names no parent"
        );
        eprintln!("{case}: {name} imported, then revoked with its request");
    }
}
