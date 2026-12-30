# flui-platform Architecture

The contract half of the platform layer ([ADR-0082](../../docs/adr/ADR-0082-platform-api-contract-crate.md)).
`flui-native` holds the hosts and does not re-export this crate: every item has
this one path (ADR-0151 §9).

## Invariants

- **No backend types.** No OS (`windows`, `objc2-*`, `android-activity`,
  `ndk`, `web-sys`), winit, AccessKit or tokio type appears in a signature,
  and none of those crates is a dependency: tier
  C forbids the OS crates and winit, and this crate's own `reach-forbid` adds
  `accesskit` and `tokio`. `flui-native`'s `allowed-dependents` keeps the
  crates above from reaching the backends through a side door.
- **No logging.** A condition the contract meets is the caller's outcome, never a
  log line the contract decides on (ADR-0151 §7): a refusal is an error the
  function returns, a bound applied to untrusted input returns its count
  beside the value for the host that bounds to report (`Opened::bounded`), and
  an edit refused in a text-store grant that runs after its request returned
  goes to the reporter the caller handed in (`commit_composition_in_place`,
  `project_ime_event`). `tracing` is in this crate's `reach-forbid`; the one path to
  it, `flui-foundation`'s own instrumentation, is excused there.
- **No `unsafe`.** `#![forbid(unsafe_code)]`: FFI belongs to the backends.
- **A display id cannot be built from a number, and a period cannot be invalid.**
  `DisplayId` is an opaque `NonZeroU64` with no constructor outside a
  `DisplayRegistry`, which issues it from the OS's own output identity, never wraps and
  keeps resolving known keys after exhaustion (`exhausted_counter_refuses_without_wrapping`;
  the compile-fail fixture `display_id_cannot_be_built_from_a_number`). `RefreshPeriod`
  is 1 ms to 1 s and every constructor refuses what does not describe a cadence, with
  rational rates converted in `u128` (`refresh_value_classification_table`). A snapshot
  never substitutes 60 Hz; that is a consumer's policy (ADR-0236). A display's scale
  is a `DevicePixelRatio`, held by its type to the range a screen can have
  (`DevicePixelRatio::MIN..=MAX`): a host reads the number its operating system reports
  once, where it enters, by `flui-native`'s one scale rule (out of range reads as the
  base ratio and is reported once per source; `crates/flui-native/ARCHITECTURE.md`), and
  no reader of a snapshot checks it again. A recording keeps the number and refuses
  one out of range when it is read.
- **The largest surface is stated here.** `MAX_SURFACE_EXTENT` is the longest side, in
  device pixels, of a surface a window may ask a renderer to draw: the engine caps its
  GPU's texture limit with it and the native hosts read it (what each does with it is in
  `docs/gaps.md`, "A window larger than a renderer draws"), since `flui-native` and
  `flui-engine` both read this crate and neither the other.
- **The stripes of text are the display's, wanted by the user.** `DisplayDescription::subpixels` is
  what a host reads of the panel and `SystemPreferences::text_smoothing` what it reads of the user's
  setting; `WindowDisplay::text_stripes` alone puts them together with the scale of the window
  (ADR-0528 §4).
- **A headroom is finite and at least white; an absent colour says why.** A display's
  colour profile is `DisplayDescription::color`: a `DisplayColor` or the `CapabilityAbsence` the
  platform gives, which `color_space()` and `headroom()` answer as `Unsupported`.
  `DisplayColor` is `Standard(gamut)` or `High(gamut, headroom)`: only the high range
  carries a headroom (or the absence of one), so a standard-range display that
  contradicts its range cannot be built, and its `headroom()` is `Headroom::SDR`
  (`display_colour_table`). `Headroom` refuses a NaN, an infinity, a value below 1 and a
  luminance ratio that overflows. A profile change
  is a display change: a new revision of the same monotone snapshot, so an older sample
  never replaces a newer profile.
- **Grouped by area, one path per item.** The crate is grouped by area
  (ADR-0151 §2): `window` (the window vocabulary, the window trait, state and
  commands, capabilities, placement, geometry, frame, insets, the handler,
  the surface target, the cursor, brightness, frame requests and
  `window::os_options`), `input` (`PlatformInput`, `input::pointer`,
  `input::keyboard`, `input::capabilities`, `input::regions`,
  `EventTime`), `text` (`PlatformTextInput`, `ImeEvent`, `text::store`),
  `transfer` (the clipboard's vocabulary, `transfer::data`,
  `transfer::drag`), `preferences` (with the locale and the regional
  formats), `haptics` (with the tier-1 `HapticFeedback`), `display`,
  `capability` and `notice`, beside the modules that are not an area. The
  contract's everyday names are re-exported at the crate root from an area's
  private modules, so `flui_platform::WindowOptions` is their one path. The
  exceptions are items another crate defines and the contract's signatures
  name, re-exported beside them: `flui-foundation`'s `PressId`
  (`input::pointer::PressId`), `FirstPanic` (`capability::FirstPanic`) and
  `MemoryPressureLevel` (at the root), and `cursor-icon`'s `CursorIcon` (at the
  root, ADR-0089). A
  module is public where its types keep their module path because they are
  not everyone's vocabulary: the eight above inside their areas, `haptics`
  (`PlatformHaptics` and the second haptic tier, which the facade and
  `flui-sdk` re-export only under `unstable-input`, ADR-0210 §9, while
  `HapticFeedback` is at the root), `assets`, `capability`, `executor`,
  `file` (`read_bounded`, the one reader of local files for content), `http`, `launch`, `menu`,
  `popup` (where a popup goes beside its anchor, where a window says it may go and what the
  window is asked of it, ADR-0536 §1–§3, defined in the `window` area),
  `sandbox` and `sound`. The UTF-16 offset types live in
  `text::store::utf16` beside the conversions that take them. The areas
  import in one direction (`lib.rs` names the edges): `window` names `input`,
  `text`, `transfer`, `haptics`, `display` and `preferences`, `input` names
  `text` and `transfer`, and `haptics` names `input`; `transfer::drag` takes
  `PressId` from `flui-foundation`, which defines it, so `transfer` names no
  other area. `capability` names `window` (a `WindowRef` holds its window)
  and `window` names nothing of `capability`, which
  `the_window_area_names_nothing_of_the_capability_area` holds. `testing` exists only under
  the `testing` feature and in this crate's own unit tests: the doubles of its contracts, among them the
  one window double, `MockWindow` (no crate
  outside the core host and the kits implements `PlatformWindow`), and
  `NoNativeSurface`, the surface target of a window with no native surface.
  Production code uses none of it.
- **The text store is owner-thread and UTF-16.** `TextStore` is shared as
  `Rc<dyn TextStore>`; `CommitGate` is not `Send`
  (a `static_assertions` test pins it). Every offset on the surface is a
  `Utf16Offset`, and the conversion to a field's own representation is
  `text_store::utf16`, nowhere else.
- **Input values are finite where they are built.** Every number in `pointer`
  enters through a validated type (`PointerPosition`, `Pressure`,
  `PenOrientation`, `ScrollDelta`, `PanZoomTransform`, …) whose `try_new`
  refuses NaN, infinity and out-of-range values with an `InputValueError`;
  a missing sensor is `None`, never a W3C stand-in value.
  `keyboard::{NamedKey, Code}` are generated by `tests/key_vocabulary.rs`,
  which fails unless they match the pinned
  `keyboard-types`.
- **`PlatformWindow` has no `accessibility()` and no `as_winit`.** The
  accessibility bridge speaks AccessKit, so `flui-native`'s
  `HostWindow: PlatformWindow` carries it host-side: `open_window` returns an
  `Rc<dyn HostWindow>`, and the runner reads the bridge once before handing
  the UI runtime an `Rc<dyn PlatformWindow>`. `tests/compile_fail/a_window_supplies_no_accessibility_bridge.rs`
  pins that the method is gone (E0407).
- **A window fact has one source: the `WindowState` snapshot (ADR-0254 §1).**
  `PlatformWindow` has no getter and no per-fact callback beside `state()`
  and the handler's `state_changed`; its capabilities are a field of the
  snapshot. The one query beside it, `gesture_geometry`, answers no fact of
  the window: it is the system's gesture distances read at the window's
  scale, which can fail and is retried, so it stays a query. Each fact is
  stated once in one shape: the theme is a `Brightness` (the material the
  window system draws behind the content is asked for by a command,
  `WindowMaterial`, and whether a backdrop is in place, by any path, is the
  snapshot's `backdrop` fact, ADR-0469 §1), and
  focus and activation are one `WindowFocus` (`Inactive`, `Active`,
  `Focused`), so a window that holds the keyboard and is not active cannot
  be published; a host whose window system reports the two apart reads them
  through `WindowFocus::reported`, where the focus wins, and `successor`
  publishes a hidden window `Inactive`
  (`focus_implies_activation_and_a_hidden_window_has_neither`).
  Showing, activating and closing are `WindowCommand`s (`Show`, `Activate`,
  `Close`, the last admitted by `WindowCapabilities::closes`), with no method
  twin. `tests/compile_fail/a_window_fact_is_read_from_the_snapshot.rs` pins that a getter does not
  compile.
- **Every implementation says what it does.** No method of `PlatformWindow`
  has a default body: a backend that defers its reveal and forgot
  `reveal_after_first_frame` would never show its window, and one that forgot
  `window_at` or `gesture_geometry` would report an absence it never chose.
  `tests/compile_fail/a_window_says_how_it_reveals.rs` pins it (E0046).
- **The window system's refusal has one shape.** A command
  (`ApplyError::Platform`), a cursor (`CursorError::Platform`) and a
  preference query (`PreferenceQueryError::Platform`) the window system
  refused or failed carry a `PlatformFailure`, so a caller matches one type.
- **A position names its display; a display's bounds are its own logical
  pixels (ADR-0364).** A `WindowPosition` is a finite point of one display, in
  that display's logical pixels from its corner, and is the one shape of a
  window's place: the snapshot's outer and normal positions, `SetPosition`
  and the options' positions. There is no global logical space. The snapshot's
  outer position is measured on the window's `display`, which `successor`
  sets from it. A `DisplayDescription` carries its extent and usable area in its own
  logical pixels (`DisplayBounds`, the usable area inside the extent) and its
  place in the window system's desktop as a `DesktopOrigin`, whose unit is
  the window system's and which no arithmetic mixes with a logical position.
  Commands and options carry the checked types (`WindowPosition`,
  `WindowExtent`), so a number that is not finite cannot be asked for and
  admission checks only an area and the limits' order.
- **A snapshot holds no number that is not a window's.** Its rectangles are
  valid by construction, as its metrics and insets are: `WindowGeometry` is a
  `WindowPosition` where the window system reports one and a `WindowExtent`
  (each side finite and not negative), the content size is a `WindowExtent`,
  and so is each bound of `SizeConstraints`. A window system's report can be numbers no window has (a
  size over a scale of zero, a NaN a compositor sent); a host builds the
  values with `try_new`, and a report it cannot build them from costs the
  snapshot its geometry and nothing else (`flui-native`'s window state cell
  holds the rule for every host):
  - the outer rectangle, the content extent and the drawable metrics stay the
    published ones (a window's first snapshot has an empty rectangle and no
    metrics);
  - `normal_geometry` follows the mode the report gives, as the field's own
    rule says: none for a normal window; the published outer rectangle and content extent for a
    window that left the normal mode since, when it encloses an area, none
    otherwise; the published one for a window already away from it;
  - every other fact of the report (focus, activation, visibility, mode,
    occlusion, execution state, a close, the capabilities) is published as
    from any report.

  A NaN in a snapshot would also never equal itself, so every read
  would publish a revision (`window_geometry` table,
  `a_refusal_equals_itself`). What a command asks of its numbers
  (a positive size, a minimum not above the maximum) stays admission's
  (`WindowCommand::validate`), and `WindowOptions::geometry` holds an opening
  to the same checks, naming the option it refuses (`InvalidWindowOption`).
- **A read of the window runs no handler.** `PlatformWindow::state` may find
  the window system ahead of the published snapshot and publish a revision;
  the `state_changed` that revision is owed is delivered at the owner's turn,
  never from inside the read, whose caller may hold a borrow the handler
  takes again (ADR-0254 §4). `WindowHandle::is_open` asks whether a window is
  open without reading it.
- **Shown, minimized and occluded are three facts.** `visible` is the
  window's show state (`Show`, `Hide`, the opening option), which minimizing
  and covering leave `true`, as Win32's `WS_VISIBLE` and ICCCM's
  Normal/Iconic do; `mode` says minimized; `occluded` says the window system
  keeps a shown, unminimized window off the screen (a covering it reports, a
  cloak, a locked session, a suspended toplevel, a background page or app).
  `WindowState::successor` drops an occlusion reported for a hidden or
  minimized window, so the three never overlap, and `WindowState::is_seen`
  (shown, not minimized, not occluded) is the one reading of "the surface is
  seen" that frame scheduling, haptics and the lifecycle aggregate
  (ADR-0345 §1) take. Whether a covering by other windows is among the
  occlusions a host reports is the capabilities' `reports_occlusion`, so an
  unoccluded snapshot from a host without it (Wayland, mobile, the Web) says
  "not known to be covered", not "seen". Folding occlusion into `visible` made the hosts
  disagree (X11 read a minimized window hidden, Win32 shown); a separate fact
  is what winit (`Occluded`), AppKit (`occlusionState` beside `isVisible`)
  and Chromium (`OcclusionState` visible/occluded/hidden) keep too.
- **A window takes only an admitted command (ADR-0254 §2, ADR-0341).**
  `WindowCommand::admit(&WindowCapabilities)` is the one constructor of
  `AdmittedCommand`, and `PlatformWindow::apply` takes nothing else
  (`tests/compile_fail/{admitted_command_has_one_constructor,
  apply_takes_only_an_admitted_command}.rs`). Admission refuses with
  `InvalidGeometry` first, then `AdmissionError::Unpublished` for
  capabilities no window published, then `Unsupported` exactly when the
  capability is `Absent`. The token carries the *publication* of the
  capabilities it was admitted against, an identity this crate alone mints
  (one process-wide `AtomicIdMint`, never reissued):
  `WindowCapabilities::publish` mints one for a window's first snapshot, and
  `WindowState::successor` keeps it while what the window honours stays the
  same and mints a new one, at the new snapshot's revision, when it changes; a
  successor of capabilities of no publication stays of none. Capabilities of
  a publication cannot say anything but what the window published:
  `WindowCapabilities` hands each capability out by value through an
  accessor (`capabilities.material()`) and has no field to write
  (`tests/compile_fail/published_capabilities_cannot_be_edited.rs`), and
  `into_parts` is the one way out, to parts that turn back only into
  capabilities of no publication, as `unavailable` and the constants are. A
  window opens the token with `AdmittedCommand::against` its own published
  capabilities, which answers `ApplyError::Superseded`, for the command to be
  admitted again, unless they are the token's very publication;
  one publication is one set of capabilities, so nothing is checked twice.
  A window carries out only what its own published capabilities honour
  (`an_edit_of_published_capabilities_is_refused_at_admission`,
  `a_successor_a_caller_computes_opens_nothing`,
  `a_successor_of_unpublished_capabilities_stays_unpublished`), and a window
  double publishes its capabilities once and opens against those. Equality of
  `WindowCapabilities` compares what is honoured, not publication or
  revision. `ApplyError` is the world's (`Closed`,
  `Superseded`, `Platform(PlatformFailure)`, where `PlatformFailure` tells
  `OutOfRange` from `Failed { message }`) and crosses threads, so it does not
  hold the command, whose native view source may not;
  `WindowControl::submit` answers `SubmitError` (`Admission`, `Closed`).
  `WindowCommand::admit_and_apply` is the one path that applies at once
  (admit against the snapshot, apply, admit once more on `Superseded`), and
  answers `CommandRefusal` (`Admission` or `Apply`). `successor` refuses
  only at the last revision (`WindowRevisionExhausted`); with no publication
  left, it withdraws changed capabilities (`WindowCapabilities::withdraw`:
  every command absent as `CapabilityAbsence::WITHDRAWN`, reports kept, nothing
  admitted, and so in every later snapshot) while the window's other
  facts publish on.
- **The cursor is a value of the region that asked for it; a grab lasts while the focus does
  (ADR-0354).** `set_cursor` takes a `Cursor` (`Icon`, `Image`, `Hidden`): hidden is a cursor,
  shown over that window until the next one, never a window-wide switch beside it, so nothing
  must remember to show it again. A `CursorImage` is checked where it is built (each side
  `1..=CursorImage::MAX_SIDE`, sides before pixels, four bytes per pixel, the hotspot a pixel)
  and shares its pixels, so a host keeps the last native cursor it made and compares with `==`;
  `cursor_image` is a verb's `Availability`, answered as the frame-rate hint is
  (`a_cursor_image_holds_only_what_a_window_system_shows`). `SetCursorGrab(Confined | Locked)`
  is admitted against `confines_cursor`/`locks_cursor`, `SetCursorGrab(None)` and
  `SetLevel(Normal)` against nothing, as the normal mode; `WindowState::cursor_grab` is
  `None` for every window without the keyboard focus, which `successor` holds
  (`a_grab_is_published_only_for_a_focused_window`) and every host's window system holds too
  (the conformance check `a_grab_ends_with_the_focus`). A locked pointer's motion is
  `PointerEvent::RawMotion` instead of moves. The level is a snapshot fact (`WindowLevel`); the
  resize steps and the proportion (`AspectRatio`, lowest terms) are requests the window system
  holds during the user's resize, not facts, as the material asked for is (the backdrop in place
  is a fact, `WindowState::backdrop`). A live resize is
  `WindowInteraction::UserResizing`, and `WindowInteraction::is_user` is the one reading of "the
  user changed it".
- **An icon is one picture, and a host shows it at no size it did not draw.** `WindowIcon`
  holds square `IconImage`s of straight-alpha sRGB pixels, no side twice, each checked where it
  is built (`1..=IconImage::MAX_SIDE`, sides before pixels); `at_side` answers any size, as
  drawn or as the mean of the area each pixel covers in linear light, weighted by alpha, since a
  window system that scales an icon itself drops its thin lines
  (`a_reduced_pixel_is_the_mean_of_the_area_it_covers`). A host asks for the sizes its window
  system shows and works from `within` the largest of them. `WindowOptions::icon` and
  `SetIcon(Some)`/`SetIcon(None)` are admitted against `sets_icon`; without an icon a window
  shows the application's own (the executable's, the desktop entry's). The icon is no snapshot
  fact: no window system changes it under the application.
- **A request that is taken back needs no capability.** `RequestAttention(Some)` points the user
  at a window and never moves the focus, which `Activate` asks for; it is admitted against
  `requests_attention`, and the window the user is in asks for nothing. `ExcludeFromCapture(true)`
  is admitted against `excludes_from_capture`, which a host answers for the running system: a
  capability that the system no longer honours is an absence, since an application that shows a
  password must know that a recording sees it. `KeepScreenOn(true)` is admitted against
  `keeps_screen_on`. `RequestAttention(None)`, `ExcludeFromCapture(false)` and
  `KeepScreenOn(false)` ask for what every window already is, so every host admits them. None is
  a snapshot fact.
- **A host holds the screen on until it is told otherwise, or the window closes.** Who asks and
  when is not its matter: `KeepScreenOn` is a switch, and the holds that add up to it, and the
  rule that a window nobody sees keeps no screen on, are `WindowHandle::keep_screen_on`'s in
  `flui-view`, once for every host.
- **The way up of a screen is asked for, and the size of the content is the only answer
  ([ADR-0567](../../docs/adr/ADR-0567-a-page-asks-for-the-phones-screen-while-it-is-shown-and-fullscreen-is-one-word-everywhere.md) §2).**
  `HoldOrientation(Some)` is admitted against `turns_screen` for `Portrait` and `Landscape` and against
  `locks_orientation` for `Current`, since an iPad honours the second alone; `HoldOrientation(None)` is
  what every window already is. A large display of Android turns for no application, so no snapshot
  claims that it did. `ScreenOrientation` has no value a system could not take: Android has no word for
  "upright or landscape to the left".
- **A window says where its popups may go, and shows the newest request of each (ADR-0536 §2, §3).**
  `WindowState::popup_area` is `PopupArea::Screen` where the window knows its place among the
  monitors (`WorkAreas::around` turns their work areas into the logical pixels of the window's
  content, at the window's scale), `Compositor` where the window system places a popup itself, and
  `Inside` where `popups` is absent, which `WindowState::hold_popup_area` holds in every snapshot published. `WindowCommand::Popup` is
  admitted against `popups`; a page with no area or a place that is not finite is refused at
  admission. A window ignores a `PopupShow` whose `PopupGeneration` is no newer than the one
  its popup shows, and a hidden or minimized window keeps no request for later. A popup is no snapshot fact.
- **A window has menus in the bar of its system (ADR-0557 §3, §8, §9).** `WindowCommand::MenuBar` is the
  picture of all of them, admitted against `menu_bar`; `WindowHandler::menu_bar` hears that they were
  opened and what was chosen, and `is_menu_entry_enabled` answers inside the system's question. The places
  (`BarPlace`) say where a menu stands among the system's own, never its order. It is no snapshot fact.
- **A window is opened with its handler (ADR-0254 §4).** `WindowHandler` has
  one required method per obligation (`input`, `popup_input`, `state_changed`,
  `frame_requested`, `close_requested`, `closed`, `surface_changed`) and no
  registration beside it, so nothing a window delivers can arrive before a
  handler exists or fall into an inert default. The host holds it as an
  `Rc<dyn WindowHandler>`, so it stays on the thread that opened the window
  and every method runs there. A method takes no platform argument: the
  owner's platform is a host type (`OwnerPlatform`), which this crate cannot
  name, and a handler that drives the platform captures what it needs.
  `close_requested` answers a `CloseDecision`;
  `surface_changed` names its `SurfaceChange` (`Release` before the surface
  goes, `Rebuild` when a valid one must exist again).
  `popup_surface_changed` hands over the surface of a popup (`PopupSurfaceChange::Shown`, again at
  another size or scale) and takes it back (`Release`) before the host destroys it, at once even while
  another method of the handler runs.
  `popup_input` is the input of a popup, at a point of its page; it shares the order and the answers of
  `input`.
- **"Not here" has one vocabulary.** Every error and outcome that can mean
  absence carries an `Unsupported`, built with `Unsupported::new(reason)` and
  never written as a literal, whose `UnsupportedReason` says why
  (`NotOnThisPlatform`, `NotOnThisDevice`, `NotYetOnThisHost`, `NotDeclared { what }`,
  `Unavailable`, `NotRegistered`, `NoWindow`); each answers
  `unsupported() -> Option<Unsupported>`, and only `Unavailable` is worth
  asking again (`is_retryable`). No reason names an operating-system version
  (ADR-0244). The table test `every_error_carries_its_reason` holds every
  carrier to it.
- **A closed enum is a decision** (ADR-0329, the workspace's
  `clippy::exhaustive_enums`): a
  public enum is `#[non_exhaustive]` where a backend may report something new
  to an application (`WindowExecutionState`, `WindowCommand`, the errors), and
  closed with an `expect` that says why where its set is fixed by what it
  names (a key goes down or up, TSF's lock kinds, the W3C `location` values),
  where `Custom` is its open end (`TransferFormat`), or where every consumer
  must handle a new variant (`PlatformInput`; `WindowMaterial`, which every
  host maps).
- **What a window cannot always honour answers in the same type.** A
  capability is `Absent` exactly when admission refuses its command as
  `Unsupported`; a command admitted and then refused by the operating system
  is `ApplyError::Platform`, a failure rather than a missing capability. A
  capability is one value, a `WindowCapability`: `Native`, `Emulated`, or
  `Absent` with where it is missing, a `CapabilityAbsence` (an
  `UnsupportedReason` narrowed to the three lasting reasons below, one byte):
  `NotOnThisDevice` where this device or its OS build lacks what its platform
  has (a version gate that refused), `NotYetOnThisHost` where the OS has it
  and the host does not implement it yet, `NotOnThisPlatform` otherwise. The
  type holds no retryable reason, and nothing else records the reason, so the
  snapshot and the refusal cannot disagree; `CapabilityParts`, the mirror a
  recording goes through, holds the same values. A host starts from
  `WindowCapabilities::NONE` and names what its window has, so a capability
  the contract gains is absent there until the host carries it out. The
  command-to-field mapping comes from one declaration that
  `WindowCapabilities::slot` matches exhaustively. The window material
  is such a command (`WindowCommand::SetMaterial`, `WindowCapabilities::material`);
  its set is the vocabulary every host shares (`Opaque`, `System`), and a
  material one OS alone has is that OS's extension. The frame-rate hint and
  the input regions stay verbs, because they are sent every frame and
  commands apply at the owner's next turn (ADR-0254 §3): each returns
  `Result<(), Unsupported>` exactly when its capability
  (`WindowCapabilities::frame_rate_hint`, `InputCapabilities::honours_input_regions`)
  says none, has no default body, and the window conformance checks
  both. A verb answers its reason itself: nothing admits it against the
  capabilities, so the capabilities keep no second copy of it. A standalone `testing::MockWindow`
  answers both by its own capabilities (input regions: whether it is built
  `taking_input_regions`); one built over another window hands them to it. Its timed frame
  request (`request_frame_at`, ADR-0389) returns at once standalone, a double whose state is never
  occluded and so is owed no frame, and is handed to the window under it otherwise.
- **The window stays on its owner thread; other threads get a target and a
  requester (ADR-0254 §5).** `PlatformWindow` is neither `Send` nor `Sync`, so
  no window, nor any `Rc`, `Arc` or borrow of one, crosses a thread
  (`assert_not_impl_any!` in `tests/surface_target.rs`). The thread that
  presents frames takes `surface_target()`: a `SurfaceTarget`
  (`HasWindowHandle + HasDisplayHandle + Send + Sync + 'static`) that answers
  `HandleError::Unavailable` once the window is gone, does not keep the
  window open (it may keep the native object its surface draws into alive,
  as wgpu needs), and has the required `pre_present_notify` the raster side
  calls before each present. `swap_chain_notify`, which most hosts ignore, tells it
  of each swap chain before the chain's first present, and of a surface left with
  none, so an X11 or Win32 host
  counts the chain's room and starts a frame as late as it may (ADR-0495, ADR-0514), which
  `frame_gpu_time_notify` tells it by how long the frames before took on the GPU.
  `layers`, which only the Win32 host answers, gives the presenter layers the
  window can be composed of, so it makes a swap chain beside the one on the
  screen and shows it once it holds a frame (ADR-0500).
  The Apple targets hand out their view on the
  main thread only, where AppKit and UIKit make a surface, and Android's on
  its looper thread. A thread that wants a frame asks
  `redraw_requester()`, a `RedrawRequester`; any `Fn() + Send + Sync` closure
  is one, which is what a test double hands out. `testing::NoNativeSurface` (under the `testing` feature) is the
  target of a window with no native surface. `raw-window-handle` appears only
  through the two handle traits and their
  `WindowHandle`/`DisplayHandle`/`HandleError` (ADR-0089).
- **The GPU instance is made on the host's display, not a window's
  (ADR-0305 §2).** `DisplayConnection` (`HasDisplayHandle + Send + Sync +
  'static`) is what a host hands out once for its life: X11 and Wayland their
  connection, so it answers the display handle every target of the host
  answers and keeps answering it after any window closed; Win32, AppKit,
  UIKit, Android and the web their pointerless handle; headless none
  (`HandleError::NotSupported`). No window target implements it, since a
  target answers `Unavailable` once its window is gone. It says too whether its
  host waits for the room of a swap chain by the chain's own signal
  (`waits_for_room`, Win32 alone), since the instance made on it then waits for
  none itself (ADR-0495).
- **A frame request carries when earlier frames reached the screen, on the
  event timeline, each report naming its frame (ADR-0347).**
  `FrameRequest::presented` is a `FramePresented { frame, at, refresh }`: the
  platform's newest report since the window's last request, naming the frame
  shown by the `FrameStamp` its present carried, the instant the display
  started showing it, an `EventTime` like every input stamp, so
  input-to-photon time is a subtraction, and the display's period as a checked
  `RefreshPeriod`; never a prediction (a platform that names when a frame is
  due, or a host that chose its start for a refresh, fills `target_present`).
  The raster side hands each present's stamp to
  the target (`pre_present_notify(Option<FrameStamp>, SwapChainStatistics)`,
  `None` for a present that shows no frame), and a host carries it to the
  platform's answer for that present, never to "the newest present". Whether a
  window reports at all is a capability,
  `WindowCapabilities::reports_presentation`, `Absent` with why not; no verb
  answers for it, so the capability holds its reason. Where the platform reports
  presentation only to whoever holds the swap chain (DXGI), the presenter
  hands the surface target what it read before each present
  (`SwapChainStatistics::Dxgi(DxgiStatistics)`: the presents made so far,
  which number the next, and `DxgiShown`, in the platform's own units), and
  the host rebases it. Where the swap chain tells nothing it hands over the count of
  the presents alone (`SwapChainStatistics::Presents`), which the X11 host matches
  the server's completions by; a presenter that reads nothing passes
  `SwapChainStatistics::None`.
- **A frame request says when the platform discarded what the window
  showed.** `FrameRequest::content_lost` is set by a host whose server keeps
  no copy of a window's pixels: the X11 host sets it on the frame an `Expose`
  asks for, which a window's map after its first frame raises too. The UI
  runtime then publishes its retained scene in that frame with full damage
  though nothing in the tree changed (`UiRuntime::note_frame_request`), and
  every later publication too until a frame submitted since is shown: the
  raster side draws the whole window from what it retained and presents it,
  with no layer painted or recorded again. Damage counted from the last
  frame shown would draw nothing where the tree did not change, and leave
  the exposed part showing what lay there before. A host whose compositor
  keeps the window's last frame never sets it.
- **A frame request says when the user's drag waits for it.**
  `FrameRequest::resize_step` is set by the Win32 host, whose window takes its
  size once the request returns, whatever is drawn by then (ADR-0523).
- **A host may hold a frame until its size can follow.**
  `SurfaceTarget::before_shown` is called on the thread that presents, right
  before a frame can be seen. The Win32 host waits there in a drag, so the
  desktop finds the frame and the window's size at one refresh (ADR-0523 §2).
- **A surface target hears of a frame twice.** `frame_sent_notify` on the
  window's thread as a frame goes to a raster thread, then `pre_present_notify`
  as it presents or `frames_settled_notify` where it does not, each with the
  frame's stamp, so a host counts the room of its swap chain for frames on
  their way too (ADR-0495 §2). `SettledFrames` says whether the frame changed
  nothing, so that the one before it is what it would show, or was not drawn: a
  resize the window manager waits for is answered by the first and left to a
  later frame by the second. `tick_has_room` asks it before the thread draws
  a tick of an animation with no frame of the window's, and
  `tick_settled_notify` tells of one that had room and presents nothing.

## Mapping decisions

### Coordinate conversion preserves admitted reading identity

`PointerMove::try_map_positions` changes only checked positions and preserves
times, sensors, metadata and measured/predicted membership. It does not repeat
source admission when distinct readings collapse to equal local values.
Mapper refusal leaves the source unchanged (ADR-0184). The public
`input_vocabulary_contract` row
`position_mapping_preserves_readings_and_refuses_partial_output` pins refusal
at each sample family and later successful conversion.

### Locale identity survives native observation and resource selection

`Locale` validates a complete BCP 47 tag through one parser boundary (ADR-0173).
Variants, extensions and private use survive equality and serialization;
component constructors reject malformed roles rather than creating unchecked
values. The public `preferences_contract` rows
`preferred_language_identity_preserves_variants_and_extensions`,
`malformed_preferred_language_tags_are_refused` and
`deprecated_subtags_canonicalize_everywhere_a_locale_is_built` pin identity,
admission and the retained aliases, including serde when enabled.

### Preference observations preserve unavailable values and native units

`SystemPreferences` records observations rather than framework fallback values
(ADR-0172). Text factors use the bounded accessibility range `1/64..=64`;
motion observations distinguish
reduced motion from duration scaling. Vertical wheel lines/pages and horizontal
character counts have separate representations. The accent colour is an
`SrgbColor`: finite sRGB components and alpha in `0..=1`, refused rather than
clamped outside it; scroll-bar visibility and what a click in the track does
are separate observations (ADR-0359). The `preferences_contract` table
pins numeric admission, including adjacent rejected boundary values, subnormal
text factors and both signs of zero. The widget contract
`media_text_scaling_changes_the_laid_out_text` checks real paragraph layout at
both admitted boundaries and fallback after extreme observations. These value
tests do not establish the source's lifecycle, ordered delivery or consumer
projection: `flui-runtime`'s `owner_metrics` contracts
(`a_revision_is_accepted_before_the_turn_that_delivers_it`,
`queued_preferences_are_not_coalesced_across_an_input`) and the consumer tables
ADR-0172 names hold those.

Mouse double-click timing and touch double-tap timing are independent observations.
`NativeMouseGeometry` keeps full double-click rectangle dimensions separate from
drag half-extents; `NativeTouchGeometry` retains physical slop and pixel/second
fling limits with their validated sampling `DevicePixelRatio`. Host observations
are comparison and invalidation evidence. `PlatformWindow::gesture_geometry`
queries the consuming presentation's actual coordinate context: `Ok(None)` means
unsupported, while a failed or invalid query is an error and must preserve the
consumer's accepted projection. `preferences_contract` covers independent timing,
per-context projection, zero axes and overflowing division.

### Platform services are capability traits in a contract crate

Text input, haptics, clipboard and system chrome are typed capability traits
(ADR-0030, ADR-0031, ADR-0312), not messages to one embedder, and the traits
live apart from their implementations, so a crate that names a capability links no OS code and a
plugin can implement one without the backends. The contract of each
capability is that of its own ADR.

A capability crate depends on this contract alone (ADR-0154 §1), so the containment its handles
run backend code under reaches it from here: `capability::FirstPanic` is `flui-foundation`'s,
re-exported, and a handle that calls a backend with its own state committed keeps the first panic
and resumes it once the state is whole (ADR-0287).

What only the host owns reaches a provider through its `ProviderContext`
(ADR-0152 §2, item 6; ADR-0154 §9), which grows by methods: `owner()`,
`window()`, `bell()`, the bell of a Linux desktop's window server (a `Bell` the
host installs, `None` where there is none to ring), and `activity()`, the running
Android Activity, read from the
`HostBridge` the composition root fills for each run's host and `None`
elsewhere. The Activity is scoped by the `CapabilityId` the registrar minted
for the provider's registration, which only its `RegisteredProvider` puts in
the context, so no caller names another capability by its string; the
values the host hands providers (`ResultTicket`, `ResultIntent`,
`ActivityResult`, `ResultRequest`) are made only with the `ResultMint`
`HostBridge::install_activity` hands the bridge. `capability::activity_result` holds that vocabulary and no JNI
type: a request is identified by a `ResultToken` the host mints per call and
named by a `RequestKey`, the acquiring capability's `NAME` and the
provider's `ResultKey` kept apart, which outlives an Activity Android
replaces; it ends exactly once, with an `ActivityResult` or a typed
`ResultRefused`, and lasts while the provider holds its `ResultTicket`, whose
`Drop` the host reads as a cancel (the `Resolver` answers no liveness query);
an answer's `Intent` stays with the host until the provider
hands its `ResultIntent` back, and a `ResultIntent` dropped unread releases it;
and the provider's own `jni` crate works on raw pointers the
host lends for one call (`JniFrame`, `IntentFrame`), filling objects the host
made instead of handing the host a reference it would have to trust.

### A provider learns that its window closed, and a system failure names its source

A UI runtime outlives each of its windows but one, so a provider that answers a window later
cannot take "the runtime retired" as the end of the window. `WindowRef::lifetime` is the
window's `WindowLifetime`: `is_closed`, and `on_close`, whose `WindowCloseWatch` runs a
listener once when the window closes. The runtime keeps the window's `WindowCloser` in the
presentation and closes it when the presentation's close begins, before its state drops, from
the one function every close path calls (`begin_close`: a window closed alone, the last window
of a runtime, the headless host's close); a closer dropped unclosed closes too. A listener that
panics does not keep the window open. The file dialogs end their dialog there (ADR-0344).

What a service's own error does not name is `SystemFailure`: an OS error code, a portal's
response code, a bus failure, or an answer outside the system's contract. `LaunchError::Failed`
and `flui-system`'s `DialogError::Failed` carry it, so no backend invents a number or guesses a
named variant for a code it cannot read.

### A launch is decided at the seam, by what its caller allows

`launch` holds the launch policy for every backend, the scripted double included, so no backend
re-implements it (ADR-0360). A URI reaches a backend only as an `ExternalUri`, built from the
schemes its caller names (`&[Scheme::HTTPS]`): bounded before it is read, with no character it
must percent-encode and no hidden one, an authority's `//` written and no user in it, a `mailto`
query of the five admitted fields, and never a scheme of `REFUSED_SCHEMES`, which no `Scheme` can
be. `Launcher`'s path verbs, from the path alone and with no file system call on the owner
thread, refuse a relative path and any Windows prefix but a drive letter, and `open_path` refuses
a name that `runs_when_opened` (`RUNNABLE_EXTENSIONS`, a class id). That name list is the floor; a
backend opens the file off the owner thread and judges what it opened, by its resolved name and
by its own system, before it hands it on.

### What an HTTP request means is decided here

`http` holds the rules of a request, and a backend sends one and answers what came back
(ADR-0498). An address is an `HttpUrl`: checked and written one way before any stack sees it, so no
stack parses one. `HttpRequest::follow` turns a request into the next one of a redirect, or leaves
the answer to the caller; `admit_head` and `has_body` say which answers the request admits.
Another origin is sent only the headers that describe what is asked for, by an allow-list
(`redirect.rs`). Which answer may be kept, how long it holds and what the next request asks its
server are functions too (`kept.rs`, ADR-0610). `Http::send` leaves out the headers that frame a message or belong to its
connection, which the stack writes, and refuses a `GET` or a `HEAD` with a body. In a browser the
page's own rules hold instead: `fetch` gives a page no other.

### A capability's double is built from one scenario primitive

`capability::scripted`, under the `scripted` feature (which `testing` turns on), is what every
simulated provider is made of (ADR-0154 §10), in the contract because a capability crate may
not depend on `flui-testing`. A `Scenario` is one `ManualClock` and one ledger of failures; on
it a double makes a `Script<R, A>` per request type, a `Track<T>` per value the platform changes
(a permission, a `ServiceState`), and `Events<E>` per event stream.

- **Owner-thread state.** Nothing in the primitive is `Send`: the answer of a script, a
  track's value and a stream's event need not be, because `CompletionSource::pending` and
  `Resolver::resolve` ask `Send` of nothing, and a resolver is `Send` exactly when its answer
  is. The one value that crosses a thread is `FailureReport`, through which a `Send + Sync`
  double reports into the ledger.
- **A request is matched by its value.** A step is an `Expect<R>` (`any`, `exactly`, `when`)
  with an `Answer` (`value`, `computed`, `abandon`, each optionally `after` a delay) or, with
  `expect_held`, no answer until the test releases the request; a held step has no delay to
  ignore. The earliest step that accepts a request answers it and is used up. A request type
  fixes its answer type, so an open dialog cannot be answered with a save result.
- **No answer nobody wrote.** A request no step and no standing answer (`otherwise`) takes is
  `ScenarioFailure::Unexpected` and its resolver is dropped, so the caller's completion ends
  `ProviderDropped`; a held request never answered, a step never used, a change the clock never
  reached and an event after its stream's end are the other failures `Scenario::verify` lists.
  A double keeps a standing answer only where it models the service's state (the clipboard's
  text), never as a default.
- **Debts outlive handles, and an unverified run fails.** A script dropped with a held request
  or an unused step hands them to the scenario's ledger, every one before a panic of a request's
  `Debug` is resumed. The scenario panics as its last clone drops when a failure is left that
  no `verify` returned, unless the thread is already unwinding (ADR-0281), so a test that never
  calls `verify` cannot pass with work undone. What `verify` returned is acknowledged by
  position and identity, never by value: how far the owner-thread failures and the cross-thread
  reports had been read, and the ids of the debts and scheduled changes it listed; a failure
  recorded after it is new even when it equals one it returned.
- **What a script holds has one owner.** `scripted::requests::Pending` keeps a script's
  pending requests, its hold count and whether a drain runs; a request stays in it while its
  answer is made. Every event goes through its one transition function, `Pending::apply`,
  which hands back what the script does next: a request arriving, being kept for the test,
  scheduled or answered; a hold taken, dropped or left with `leave_held`; a drain's next step;
  `verify`; a ticket; a release; a panicked answer; the clock. The script carries that out outside
  the borrow, one request at a time. The rules are stated once, in the "Held requests" section of
  `Script`'s docs. Every transition is a row of `every_event_moves_the_pending_requests_as_the_rules_say`
  (`src/capability/scripted/requests/tests.rs`). The rules the script carries out around them are
  pinned by the scenario tests of `crates/flui-testing/tests/scenario.rs`: what a release counts
  (`a_release_counts_only_the_requests_it_answered`,
  `a_request_withdrawn_while_its_release_answer_is_made_is_not_counted`) and how the test's
  panics are kept, each piece of its code contained where it runs and the first panic resumed
  (`a_panic_during_a_drain_is_kept_until_the_rest_are_answered`,
  `an_answer_dropped_by_its_resolver_keeps_the_first_panic_and_the_next_request`,
  `every_value_a_step_lets_go_of_drops_contained_before_the_answer`,
  `an_answers_drop_is_contained_before_the_request_lets_go`,
  `the_last_handles_send_on_lets_go_drop_before_the_answer`). A double that keeps a hold in its
  own state lets go of it with `leave_held` when that state is torn down, so its teardown answers
  nothing (`capability_seam::a_double_torn_down_with_its_reads_held_answers_none_of_them`,
  `crates/flui-testing/tests/capability_seam.rs`).
- **Reports from other threads are bounded.** A `FailureReport` keeps `MAX_REPORTS` and counts
  the rest as one `ReportsDropped`; once the scenario has ended, `report` answers `false` and
  nothing accumulates. A script keeps its first `MAX_RECORDED_REQUESTS` requests and counts
  the rest.
- **One driver holds the clock.** The scenario shows only `now()`; the `ManualClock` is the
  `ScenarioDriver`'s, which `Scenario::drive` hands out once (a second is `AlreadyDriven`, so
  two hosts never move each other's time). `ScenarioDriver::advance` moves the clock and applies
  what fell due in one call, and nothing else can move it: `HeadlessHost::clock()` and
  the deprecated `flui_testing::tester::Tester::clock()` hand out a `HostClock` that reads the time and advances only through the
  driver, and every path of the host that moves time (`pump`, `advance`, a replayed recording or
  pointer script) goes through it. `Scenario::next_due` is a deadline of the host's loop like a
  gesture's: `time_to_next_frame` and `pump_until_settled` wait for it.
- **Every answer is a `Completion`.** A script, a track's `changed` and a stream's `next`
  answer through a `Resolver`, so an answer settles at an owner turn and never inside the call
  that asked; no borrow is held while a matcher, a computed answer or a value's `Clone`,
  `PartialEq`, `Debug` or `Drop` runs, so a caller that asks again from its answer finds the
  script idle. When that code panics, the request it served stays held, every other request
  is still answered and the first panic is resumed (`FirstPanic`). A stream ends once, with a
  `StreamEnd`, and an ended stream answers its end to every later `next`.
- **A request its caller calls off is withdrawn, not owed.** `Script::receive_with_ticket`
  hands back a `RequestTicket`, the scenario's form of a system request that lives while its
  requester holds it (a portal's `Request` object, an activity result's `ResultTicket`).
  Dropping it while the request is held, scheduled or while its answer is made removes the
  request, drops its resolver, takes a scheduled answer off the timeline, stops the answer
  being made (no step is tried after the one that ran, no standing answer runs, nothing is
  recorded or scheduled), tells the observers it ended unanswered and counts it in
  `Script::withdrawn`. A step is used up when its matcher accepted a request still asked for
  once the matcher returns: a ticket dropped from then on leaves the step used and its answer
  unmade (`a_request_withdrawn_while_its_answer_is_made_gets_no_more_of_it`,
  `a_used_step_withdrawn_by_its_own_drop_runs_none_of_its_answer`,
  `a_used_step_withdrawn_by_its_own_drop_schedules_none_of_its_answer`); a withdrawn
  request is neither `Unanswered` nor `NotReached`, and an answered one is untouched.

The launcher, file dialog, clipboard and primary selection doubles are built on it. Three
doubles are not, each for its contract's sake. `testing::FakeHaptics` answers synchronously
through a window's trait object, with no completion to settle. `testing::ScriptedHttp` serves a
`Send + Sync` client whose futures run off the owner thread (ADR-0280); a URL nobody scripted
fails with `HttpError::Connect` naming it and, once `report_to` attaches the client to a
scenario's `FailureReport` (the headless host's own client is attached), is that scenario's
`Unexpected` failure too. `flui_platform::testing::MemoryStorage` is a store behind the
`Send + Sync` storage contract: it keeps what was written and answers reads from it, so there
is no request it could find unexpected.
**Tests:** `deny_then_allow_then_revoke_at_three_seconds`,
`a_request_nothing_answers_ends_its_completion_and_fails_the_run`,
`a_step_answers_the_request_it_matches_not_the_next_one_in_line`,
`a_delayed_answer_settles_at_the_first_turn_at_or_after_its_instant`,
`an_event_stream_delivers_on_virtual_time_and_ends_once`,
`a_script_dropped_with_debts_hands_them_to_the_scenario`,
`a_scenario_dropped_unverified_with_debts_fails_the_test`,
`a_panicking_release_answer_keeps_its_request_held_and_answers_the_rest`,
`a_scripts_last_hold_sends_on_only_what_the_holds_kept`,
`a_request_sent_during_a_drain_queues_behind_the_kept_ones`,
`a_ticket_dropped_during_a_drain_withdraws_its_request`,
`a_release_leaves_the_rest_in_the_script_while_it_answers_one`,
`a_panic_during_a_drain_is_kept_until_the_rest_are_answered`,
`a_hold_taken_during_a_drain_keeps_the_rest_in_order`,
`a_hold_outliving_its_script_answers_nothing`,
`a_panicking_drop_during_a_drain_leaves_the_script_answering`,
`a_release_counts_only_the_requests_it_answered`,
`a_hold_let_go_inside_a_drain_leaves_the_drain_to_finish`,
`leave_held_leaves_the_kept_requests_to_another_hold_or_to_the_test`,
`a_hold_let_go_after_verify_leaves_what_verify_reported`,
`a_request_withdrawn_while_its_release_answer_is_made_is_not_counted`,
`an_answer_dropped_by_its_resolver_keeps_the_first_panic_and_the_next_request`,
`a_hold_left_inside_a_drain_leaves_the_rest_to_it`,
`a_matcher_capture_dropped_on_the_receive_path_keeps_the_request_and_the_first_panic`,
`every_value_a_step_lets_go_of_drops_contained_before_the_answer`,
`an_answers_drop_is_contained_before_the_request_lets_go`,
`a_request_being_answered_stays_in_the_script`,
`the_last_handles_send_on_lets_go_drop_before_the_answer`,
`a_request_withdrawn_while_its_answer_is_made_gets_no_more_of_it`,
`a_request_whose_debug_withdraws_it_is_neither_unexpected_nor_scheduled`,
`a_used_step_withdrawn_by_its_own_drop_runs_none_of_its_answer`,
`a_used_step_withdrawn_by_its_own_drop_schedules_none_of_its_answer`,
`a_request_its_own_answer_withdraws_is_not_answered_or_counted`,
`a_scenario_drives_one_host_at_a_time`,
`the_host_waits_for_a_scheduled_change_as_for_any_deadline`
(`crates/flui-testing/tests/scenario.rs`);
`an_owner_local_answer_settles_through_its_resolver` (`crates/flui-platform/tests/capability.rs`).

### A TSF-shaped pull store carries text input

Text-input authority is divided by contract rather than by one combined event count:

| Boundary | Authority |
|---|---|
| Presentation session, composing geometry and rendering | [ADR-0030](../../docs/adr/ADR-0030-platform-text-input-ime-capability.md), with its scoped successors |
| AppKit direct-key/input-method routing | [ADR-0069](../../docs/adr/ADR-0069-a-keydown-produces-one-semantic-event.md) |
| Portable UTF-16 store, locks, projection and conformance kit | [ADR-0090](../../docs/adr/ADR-0090-ime-pull-text-store-contract.md) |
| Committed-text notification, owner-code containment, composition exits and commit-anchor debt | [ADR-0142](../../docs/adr/ADR-0142-text-store-commit-gate-and-owner-code-containment.md) |
| Win32 owner-thread host, TSF document and COM lifetime | [ADR-0135](../../docs/adr/ADR-0135-win32-text-services-hold-the-text-store-on-the-owner-thread.md) |

Implementation and native acceptance remain separate: ADR-0142's outstanding
composition-exit, slot-residence and anchor-debt requirements are still obligations.
The native adapter does not replace the portable store's lock/settle contract.

`text::store` is a pull protocol (ADR-0090), not a push of whole editing values
between engine and client: the field is
a `TextStore` the platform locks, reads and edits, in UTF-16 offsets, the
shape of TSF's `ITextStoreACP` that AppKit's `NSTextInputClient` and Android's
`InputConnection` also map onto. A push source (`ImeEvent`, shaped after winit's `Ime`) goes
through `project_ime_event`, so a field has one editing path. The contract
holds the lock's values and the `CommitGate` a store reads; the state machine
that keeps the lock rules (`LockArbiter`), the ledger of the committed text
(`CompositionLedger`) and the edit count (`EditGeneration`) have one consumer,
a widget's store, and live in `flui_interaction::text_input` (ADR-0151 §6),
as does the reference store, `flui_interaction::testing::InMemoryTextStore`
(ADR-0264); `crates/flui-interaction/docs/ARCHITECTURE.md` describes them. Every
call into code a store does not control goes through `OwnerCalls` (ADR-0142
item 8; its module doc lists the points).

A host whose platform draws the served field's selection UI says so once for its
life (`TextStoreHost::selection_ui`, `SelectionUi::Platform` on iOS, the field's
everywhere else by the default), and that platform's edit menu reaches the field
the other way, through the store (`TextStore::edit_command_enabled` and
`perform_edit_command` with an `EditCommand`): the store is the one object a host
holds of the field, so the field's own clipboard and selection rules perform it.
Such a platform draws inside `TextStoreRead::visible_bounds` (the field's box cut
by its ancestors' clips) and begins its gestures by `TextStore::press_target_at`
(the field, another target, or nothing, from the window's own hit test and
whether a recognizer on the path would contend for a touch going down there:
a scroll view's drag and a raw pointer-down listener take no press, a
scrollbar's thumb or a tappable row around the field does), so a control drawn
over, beside or around the field keeps its tap. It is asked of the store, not
inside a session, because answering runs code the store does not own, which
must not run under a read lock; `TextStoreError::WindowUnavailable` (asked off
the owner thread, a closing window) and `NoLayout` begin no gesture. It asks
for the field's geometry again on `TextStoreObserver::field_moved`, which a
caret move never sends. `visible_bounds` and `press_target_at` have no default,
so a wrapper cannot drop them; a wrapper store, session, observer or host
forwards all of these (the journal's do).

A push preedit's cursor is the input method's target clause: the projection
selects it inside the composition, as AppKit's `setMarkedText:selectedRange:`
and `text-input-v3`'s cursor do, so a field marks the part being converted on
every path.

What a field asks of the input method and the on-screen keyboard is one value,
`TextStoreStatus::text_input` (`TextInputOptions`): the purpose (a number with
the sign and separator its `NumberFormat` allows), the Enter key's label
(`EnterAction`), capitalization, correction (`Correction::{Off, Suggestions,
Autocorrect}`, three states where two booleans would allow a fourth that no
platform has) and autofill beyond the purpose (`Autofill`). `TextInputOptions::new`
takes the purpose and picks the rest's defaults from it (a search's Enter says
Search; prose is corrected, an address or a number is not), so the purpose has no
builder whose order would matter. Each host passes on what its platform has a
word for and states the rest in `platform-parity.toml`. A secret wins over every
option: `TextStoreStatus::holds_secret` (protected, or asking for a password or a
one-time code) is the one test before an input method may suggest, correct or
learn and before the journal records content; `protected` alone decides what
hides the text. A host acts on `status_changed` only where what it passes on
differs from what it last told the platform, restarts an input method only
outside a composition, and never shows a keyboard for it. The Enter key's label
changes only the label: every host delivers the key as Enter (the Web always
states an `enterkeyhint` so the browser picks none of its own), and the field
acts on its own label (`EditableText` moves the focus on Next and Previous), so a
hardware Enter and every platform's action key behave alike. The Send action is
`EnterAction::SendMessage`: a variant named `Send` would make rustc print the
marker trait in full (`std::marker::Send`) in every user's diagnostics.

**Tests:** the `text::store` module's unit tests; the store tests that need a
store are `flui-interaction`'s (`queued_text_store_grants_respect_gate_changes`,
`ime_events_project_onto_the_store_as_the_text_input_contract_says`); each host's
mapping of the options is pinned beside it (`keyboard_traits`,
`editor_info`, `ContentType::of`, the Web's hints, `scope_for`), the field's in
`flui-widgets`' `the_store_reports_the_text_input_the_field_was_built_with` and
`enter_moves_the_focus_as_the_fields_enter_key_says`, and the recording's in
`flui-native`'s `a_store_focus_keeps_every_field_of_its_status`.

### The input vocabulary keeps what the device reported

`pointer` and `keyboard` follow the W3C Pointer Events and UI Events models
and keep what flattening loses (ADR-0143): a scroll keeps its unit (lines,
pixels or pages, resolved by the scrollable that receives it), its precision,
its gesture phase and whether the platform reversed the device's direction
(`ScrollInversion`, `Unknown` where it does not say); a trackpad gesture is one
pan/zoom stream whose transform is cumulative since its `Start`; the pen eraser
is a tool, not a button; a cancelled sequence says why. A key-down says its
kind in its state (`KeyState::Down(KeyPress::{First, AutoRepeat, Unpaired})`),
so a release carries no repeat, and a dead key is `Key::Dead` with the accent
it leaves pending, never a named key (ADR-0346). A variant has a producer: a
pointer revision or a pen squeeze joins the vocabulary with the host that
reports it (`docs/gaps.md`). A value is checked once, where it is built, so the
framework never re-checks finiteness downstream.
**Tests:** `input_vocabulary_contract` here (sanitization, "no sensor",
scroll units, button sets, generated key spellings, key-down kinds, the dead
key) and `flui-native`'s backend conformance table.

### One rule folds a move into the next

`PointerMove::try_coalesce_from` is how a queue drops a move for a later one: `flui-runtime`'s held
input, `flui-interaction`'s frame queue and its resampler. The later move takes the earlier one's
checked history with its storage and keeps the latest `COALESCED_HISTORY_LIMIT` readings, so a
stalled frame neither copies nor grows it. A complete pointer-identity mismatch is refused before
any mutation. Histories already in order are joined without filtering or sorting; overlapping or
out-of-order packets go through both. `input_vocabulary_contract` holds it:
`coalescing_transfers_only_checked_history_ownership` for ordered, overlapping, equal-time sensor
and future readings, and `a_folded_history_keeps_the_latest_readings_in_its_storage` for the bound
and the storage.

### Data-transfer delivery shares the foundation claim slot

`TransferRequest::pending` makes the pair over one `ClaimSlot` for cancellation, executor
registration and delivery. A producer is consumed by completion, so no
owner registry remains to wake on abandonment. Producer disconnection maps to
`TransferError::SourceGone`; polling any resolved request again is a caller
contract violation. `TransferRequest::ready` keeps its concrete payload locally
and never clones the executor waker.

Executor clone, wake and retirement run outside shared locks. A caught delivery
failure still destroys the executor's waker under containment and preserves the
result; during an existing unwind it is discarded, so a secondary failure cannot
replace the incoming one (ADR-0281 §2–§3). The concrete transfer
payload has no caller-defined destructor. Ordinary successful retirement still
runs destructors, with Rust's normal abort semantics if aggregate destruction
panics twice before containment regains control.

**Tests:** `transfer_request_recovery` exercises public completion during
executor clone, clone failure with a previous registration, displaced executor
retirement, wake/capture failure competition, cancellation and producer loss
during an existing unwind, ready results and next-request progress. Each row
runs in a bounded subprocess so a deadlock or abort cannot hide later rows.

### A haptic pattern is validated once and frozen

`HapticPattern` is built only through its consuming builder, which keeps the
first broken rule (order, finiteness, the unit range, a closed envelope, the
ten-second cap) and freezes the events as an `Arc<[HapticEvent]>` (ADR-0210 §2).
`Intensity` and `Sharpness` admit a finite `f32` in `0.0..=1.0` and read negative
zero as zero. A backend therefore never sees an invalid pattern, and a play can
only degrade, never fail. `PlatformHaptics` gained `perform_with`, `play` and
`capabilities` with default bodies, so an implementor of the Stable `perform`
keeps compiling; `testing::FakeHaptics` (ADR-0264) records each request with the actuator that
played it and the outcome it returned.
**Tests:** `haptic_pattern_builder_rejects_invalid_patterns`.

### Each operating system's creation options are one typed value of it

What a window is created with on an operating system is a field of
`WindowOptions::os_options`, an `os_options::OsWindowOptions` with one optional
value per system that has options of its own, of that system's type:
`windows: Option<Win32WindowOptions>` today (ADR-0254 §8). Options of every
system as fields of the common struct (GPUI) would grow it per system; untyped
keys (SDL) would lose the types; a single slot holding one system's value would
make a cross-platform application choose one, so setting Windows options and
then macOS ones would drop the first. The types live here because the slot is
here; they are pure data, built on every target, so a cross-platform
application sets every system's options without a `cfg` of its own. Only that
system's host reads its field. Another host (the headless host, another
system's) opens the window without it, and the application sees that its
options were not taken when that system's extension in `flui::native` has no
view of the window. They sit in their own public module, `window::os_options`, not at
the root: they are Stable like every item of this crate (ADR-0089 §1 gives no
module a tier of its own), so they take the least committal shape, every
struct and enum `#[non_exhaustive]` and no conversion to the system's own
values, which stay with the host.
**Tests:** `a_win32_window_opens_with_its_options` (`flui-native`),
`config_to_options_keeps_every_field` (`flui-app`).

### The sandbox is detected once, for every crate that needs it

`sandbox` says which sandbox the process runs in (`Confinement`), so `flui-native`'s data folders
and `flui-system`'s grants read one answer (ADR-0380 §3, §4). A contract crate reads one file
here, and only this one: `flui-system` and `flui-native` both need the answer, this is the lowest
crate both depend on, and two readers of one description disagreed before. The read
(`read_flatpak_info`) is bounded, runs off the owner thread, and happens on Linux alone: no other
system has a Flatpak, and on Windows the name is a drive's root. Only the file's absence says the
process is no Flatpak: a description that could not be read is an error, which a caller does not
keep (the grants ask again at the next resolve, the data store at its next call), and
`is_flatpak` (the portal's and the X11 input bus's question) counts it as present. The other
crates ask through these functions and never open the file themselves.

A Flatpak is a process with `/.flatpak-info`: `FLATPAK_ID` alone is inherited by a host process a
Flatpak's terminal starts. The file's `[Context] filesystems=` is modelled as Flatpak writes it,
flattened (no entry takes another back): the key file's escapes undone, the access mode dropped,
an `xdg-*` user folder reached only where the `UserFolder` lookup places it, as Flatpak ignores
an unconfigured one, `host-os` and `host-etc` at `/run/host` and `/run/host/etc`. Flatpak unsets
`TMPDIR`, so it is never read there. A path hidden by `--nofilesystem` under an exposed folder is
a tmpfs the file does not show, and is reached here. The macOS App Sandbox is
`APP_SANDBOX_CONTAINER_ID`; its container is `HOME` only when `HOME` is that container's path,
else the container under the user's home; a `TMPDIR` counts only inside the container
(`usable_temporary`). `Confinement::detect` is a pure function of what it is given;
`Confinement::of_process` adds the process's environment. The user's home comes from a lookup its
caller passes, which reads the system's user database (never `HOME`, since this crate has no
`unsafe` and the standard library's `home_dir` prefers `HOME`), and `detect` calls it only on
the branch that needs it, so an unconfined process, or an App Sandbox whose `HOME` is its
container, never asks the database. The description is judged a file within the bound before
it is opened, and opened without blocking on Unix, so a FIFO at its name never blocks the
reader. What both callers need is public (the variants, their accessors, `is_flatpak`,
`is_plain`, `join_subpath`, `usable_temporary`); the description's path, fields and bound are not.
**Tests:** `a_flatpak_is_a_process_with_its_description_whatever_its_environment_says`,
`the_description_is_read_on_linux_alone_and_within_its_bound`,
`a_description_out_of_reach_is_no_answer_and_still_a_sign_of_flatpak`,
`a_description_that_is_no_file_is_never_opened` (Unix),
`the_user_database_is_asked_only_when_a_sandbox_needs_it_and_never_home`,
`a_key_file_list_is_split_where_its_writer_did_not_escape`,
`a_manifests_relative_entries_never_leave_their_base`,
`a_manifests_filesystems_name_what_the_flatpak_reaches`,
`an_app_sandbox_keeps_to_its_container_whatever_its_environment_names`.
