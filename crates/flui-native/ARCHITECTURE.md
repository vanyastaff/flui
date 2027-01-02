# flui-native Architecture

Per-crate ledger for architecture decisions that span more than one module in
this crate. Partial: this file exists for the `## Mapping
decisions` entries below; a full crate architecture writeup is deferred.

The contracts this crate's backends implement — `PlatformWindow`,
`PlatformTextInput`, `PlatformHaptics`, the clipboard's text vocabulary, the
display snapshot vocabulary (`DisplaySnapshot`, `DisplayId`, `RefreshPeriod`),
the `data_transfer` vocabulary with its `DragTransport` (ADR-0312) and the
window and input vocabulary — live in `flui-platform` (ADR-0082), and this crate does not re-export them: each item
has one path (ADR-0151 §9), so a host and `flui-app` import them from
`flui_platform`. What stays here is what names an OS stack, AccessKit or tokio:
`Platform`, the owner-thread capability, `HostWindow` and every host.
`PlatformAccessibility`, the trait the hosts' AccessKit adapters implement, is
`flui-semantics`' (ADR-0082 §2) and is imported from
`flui_semantics::platform`. Only `flui-app` may
depend on this crate (`allowed-dependents`); a crate that needs a capability
trait depends on `flui-platform` instead.

## Invariants

- **The crate is laid out by feature, and its module graph is checked
  (ADR-0151 §10).** `src/` holds, at its top, the crate root (`lib.rs`, which
  picks a host), the table (`host.rs`), `Platform` and its one implementation
  (`platform.rs`), `HostWindow` (`host_window.rs`), the error vocabulary
  (`error.rs`), the table-test runner (`table_test.rs`), `executor.rs` (the
  runtime the Linux and Windows hosts marshal their own I/O on, not part of `Platform`),
  one OS's window extensions (`os.rs`), the process-wide calls
  (`process.rs`), the page's endpoint for a development agent
  (`page_export.rs`), the display connections of hosts whose window system
  has no connection object (`display_connection.rs`) and the test support
  (`testing.rs`). Its directories are the
  tables (`hosts/`), the owner thread and each platform's loop (`owner/`), the
  OS versions (`version/`), the storage position's vocabulary (`storage/`), the
  OS objects two kinds of transfer share (`transfer/`: the Wayland seats' data
  devices, which the clipboard and drag both reach), the native journal
  (`journal/`, ADR-0215 §4), an unpackaged Windows application's registration
  of what it opens (`associations/`) and
  one directory per feature of the closed list: `window`, `input`, `text`,
  `display`, `clipboard`, `drag`, `accessibility`, `haptics`, `fonts`, `http`, `preferences`,
  `lifecycle`. Beside `transfer` there is no directory of code shared across
  features, and there is no
  directory per platform: what two platforms of a feature share is that
  feature's model, and each platform is a file (or, where one OS object or the
  3 000-line limit needs it, a directory) in every feature it fills, named in
  std's words (`windows`, `apple` with `macos`/`ios`, `android`, `web`,
  `linux` with `wayland`/`x11`, `headless`). A public name a host
  offers beyond `Platform` (a window, the headless test controls, the UIKit
  scene events) is named at the crate root, except one OS's window
  extensions, which are named in that OS's module of `os` (`os::windows`,
  `os::macos`), the modules the facade publishes as `flui::native::<os>`.
  The modules have roles: the features listed above; `owner`, `version`,
  `storage`, `transfer` and `display_connection` as the base, which names no
  feature; `hosts`, which nothing names; and the crate-level modules (`host`,
  `platform`, `host_window`, `error`, `executor`, `task`, `os`, `testing`,
  `journal`, `process`, `page_export`, `associations`). A top-level module
  takes one of these roles, so a directory the layout does not name cannot
  come back (`table_test`, built for tests only, needs none). A platform file
  names its model, a base and other features' models, and no other edge exists.
  No window file names another
  feature's: a window's text input, accessibility bridge, actuator and
  chrome reach it through the host table; a feature keeps its own state of a
  window, keyed by the window's identity and set up and dropped by its own
  window hooks; a window reads a display, preference or lifecycle fact
  through an owner hook; and the features that answer one AppKit or UIKit
  view join it through the owner's hooks.
- **A window's id is issued, never derived (ADR-0039 §4).** Each host issues
  the `WindowId` of every window it opens from a `flui_platform::WindowIdMint`
  in its own state (the Win32 `WindowSet`, the AppKit `MacOSWindows`, the X11
  `X11Windows`, the Wayland loop's table, the UIKit scene state,
  the Android loop's `ActivityWindowIds`, `WebLoop::window_ids`), never from an
  HWND, an `NSWindow` address or an X id, which the OS reuses. The headless
  host's mint is one for the process (`HEADLESS_WINDOW_IDS`), since a test
  builds several headless platforms whose windows meet in one application
  registry. A host keyed by a native handle looks the id up in its
  table of open windows, whose entry goes as the window is destroyed; a
  handle that misses names no window. A mint that issued its last id refuses
  the open with `OpenWindowError::IdsExhausted`. The window conformance check
  `a_window_opened_after_a_close_has_an_id_of_its_own` holds a host to it.
- **A host is a table, and `Platform` has one implementation (ADR-0151 §10).**
  `host::Host` names one type for each position of the closed list (loop,
  window, displays, input, text, accessibility, clipboard, primary selection,
  drag, haptics, preferences, lifecycle, chrome, storage), each bounded by its
  position's
  trait; `hosts/<os>.rs` holds the table and its constructor and nothing else,
  and a table that leaves a position out does not compile
  (`tests/ui/host_table_names_every_position.rs`). A position a platform does
  not have is `Absent<F>`, which answers in that position's words for "not
  here" (no drag offered, `Unsupported { NotOnThisPlatform }`, unknown
  preferences); no position or service method falls back to an inert default
  (the clipboard's `write` and `read` derive from its `clipboard`).
  `HostPlatform<H>` implements `Platform` by asking the position that holds
  each method; the application-level positions are static functions over the
  host's loop (`O`), which owns what the operating system hands out once per
  process, and the window-level positions (text, accessibility, haptics,
  chrome) are what each window hands out. Each makes one window's part as the
  window opens, `for_window(&Ref)`, from what the window position says its
  features reach a window by (`host::Window::Ref`): owner vocabulary any
  feature may name (`owner::windows::WindowRef`,
  `owner::apple::macos::ContentViewRef`, `owner::apple::ios::ViewRef`,
  `owner::android::ActivityRef`, `owner::web::CanvasRef`,
  `()` headless). `HostPlatform` builds the table's `host::WindowPositions`, one
  function per position, and hands it to the window position's `Shared`, so a
  window cannot make another type than its table names. The positions make a
  window's four parts together (`WindowPositions::for_window`, one
  `host::WindowFacets` the window keeps as one value). The window keeps what
  they made, hands it out through `PlatformWindow::{text_input, haptics,
  system_chrome}` and `HostWindow::{accessibility, text_store_host,
  capture_text_sizing}`, and tells the text input and the bridge when it goes
  (`TextInput::detach`, `WindowAccessibility::detach`); a window whose table
  leaves a position out hands out that position's `Absent`. The public
  names (`WindowsPlatform`, `HeadlessPlatform`, …) are `HostPlatform` over each
  table, and what a host offers beyond `Platform` (headless test controls, a
  scene registration) is an inherent method on `HostPlatform<H>` for the `H`
  whose loop it is. The headless host's name, window, doubles (`FakeTextInput`,
  `FakeAccessibility`) and test controls are named only at `flui_native::testing`, which the
  `scripted` feature compiles: without it the host still runs under `FLUI_HEADLESS` as a
  `dyn Platform`, and no public path names a double. The crate root names none of them. The
  launch values (an Android intent's extras, the
  environment elsewhere; ADR-0288 §7) and the page's origin are no position:
  the loop answers them (`host::Launch`). Opening a URL or a path, the file
  dialogs and the user's folders are not the core host's at all: they are
  `flui_platform::launch` and `flui-system`'s providers (ADR-0151 §9), and an
  application finds its executable with `std::env::current_exe`.
  The Android host has no public platform name: it starts over the Activity
  the system hands only to `android_main`, through `android_platform(app)`.
- **No public path names an OS type (ADR-0151 §8).** The crate's public API,
  hidden items included, names from outside the workspace only `cursor_icon`
  (the contract's cursor), `raw_window_handle`, `smallvec` (the pointer assembly's
  inline buffers, hidden, for `tests/`) and `web_time` (the web's `Instant`),
  on every target it builds a host for: Linux, Windows and macOS with every
  feature, iOS, Android and wasm32 with their defaults. Beyond those crates:
  every implementor of `flui-semantics`'
  `PlatformAccessibility` (the windows' accessibility bridges) names AccessKit,
  whose tree its methods take;
  `android_platform` and `android_hands_over` (ADR-0366) take the system's
  `android_activity` Activity; and
  `NativeExecutor::from_tokio` borrows the application's `tokio` runtime
  (ADR-0327 §3). No program checks the list before the first release
  (ADR-0375): an OS binding a dependency brings is a finding of the reader.
  The windows a
  host builds are crate-private: the platform hands out `Rc<dyn HostWindow>`,
  a raw window or display handle leaves through the window's `SurfaceTarget`,
  the host's `DisplayConnection` (`OwnerPlatform::display_connection`, from
  the table's window position) and `raw-window-handle`, and what
  one OS offers beyond the window contract is an extension implemented for
  `dyn HostWindow` (`os::windows::WindowsWindowExt::win32`,
  `os::macos::MacOSWindowExt::appkit`) over
  the upcast of a `&dyn HostWindow` to `&dyn Any`, its supertrait: it
  answers `None` for another host's window, and otherwise a view of the OS's
  window (`Win32Window`, `AppKitWindow`) whose commands cannot meet another
  host's. The facade publishes the `os` modules, through `flui_app::native`,
  as `flui::native::<os>` behind its `native` feature (ADR-0254 §8). A widget
  reaches the window it is drawn in through
  `flui_app::native::NativeWindowCapability`, and code that holds a
  presentation's address through `flui_app::native::with_window`. A view's
  method does what it says or reports that it cannot. A `Win32Window` command
  or query first checks that its window still owns the handle (`Unsupported`
  with `NoWindow`); the view borrows a window that is neither `Send` nor
  `Sync`, so it is on the owner thread by its type, and a handle another
  thread answers for is a recycled one, refused as closed. A view has no
  command that overlaps the contract: what `WindowCommand` does (the frame
  and its maximize box, the mode) is a command, not a method of the view,
  which would leave the snapshot behind, and the scale is the snapshot's. A
  refusal of the desktop window manager is `Refused` with its `HRESULT`, and a
  value it cannot draw is refused before the call (`NotOpaque`: a title bar
  has no alpha); each attribute is a constant that pairs its ordinal with its
  value's type, and each mapping is one table read both ways. The contract's
  material (`WindowCommand::SetMaterial`) is a window command: the Win32
  window set reads the build once, and the `SystemBackdrop` gate (build
  22621, `window::windows::material`) is the one gate of
  `DWMWA_SYSTEMBACKDROP_TYPE`. Below it the window's `material` capability is
  unavailable on this device, so admission refuses with `NotOnThisDevice`,
  and `Win32Window::set_backdrop` answers the same; every write of the
  attribute takes the gate's proof. A refusal of the desktop window manager
  is `ApplyError::Platform`. A window that opens on a material
  (`WindowOptions::material`) takes it through the same gate. The snapshot's `backdrop` says whether a material is drawn behind
  the content, whatever drew it (ADR-0469 §1): Win32 reads
  `DWMWA_SYSTEMBACKDROP_TYPE` back and AppKit reads which view holds FLUI's
  (`draws_backdrop` in each `backdrop.rs`), the material a window opens on, an
  applied `SetMaterial` and the extensions' `set_backdrop` included, and each
  path that writes a backdrop publishes the snapshot after its write; the
  hosts that draw none report `false`, and headless reports the material
  it opened on or its last applied `SetMaterial` drew. AppKit draws `System` as `NSVisualEffectView`'s window-background
  material behind FLUI's view, on the main thread every AppKit window is
  made on. Where the OS draws a material and the host does not yet (UIKit,
  Android from API 31 with cross-window blur on), the capability is
  unavailable with `NotYetOnThisHost`; below the version gate, or with the
  device's blur off, `NotOnThisDevice`. The rules are pure
  (`window::capabilities`), and their table tests run on every host. The
  AppKit backdrop (`AppKitWindow::set_backdrop`) is an `NSVisualEffectView`
  material or Liquid Glass, an `NSGlassEffectView` looked up by name
  (macOS 26; `Unsupported` with `NotOnThisDevice` before), holding FLUI's
  view; it answers `MacOSBackdropError` for a closed window, a content view
  something else put there, a view AppKit did not create and a corner radius
  that is not finite. Every other `AppKitWindow` command (tabs, level,
  collection behavior, shadow, alpha) answers `AppKitWindowError`, and a tab
  join `TabJoinError`, each with `Unsupported` and `NoWindow` for a closed
  window; an AppKit window is made on the main thread (`new_inner` takes its
  `MainThreadMarker`) and is neither `Send` nor `Sync`, so its view needs no
  lane check. The values it takes are FLUI's: a level and a collection
  behavior are named choices, converted to AppKit's constants inside the
  crate, and a collection behavior always keeps `FullScreenPrimary`, which
  the contract's full-screen mode needs. The application's alpha
  (`MacOSWindowAlpha`, never NaN or outside `0..=1`) is kept in the window's
  state: a deferred first reveal reveals the window at it instead of at 1.
  What a
  window is created with on one OS is not an extension but that OS's field of
  the contract's `WindowOptions::os_options`, which only that OS's host reads:
  the Win32 window opens with its corners and title-bar theme
  (`Win32WindowOptions`). Two things name a crate the list leaves out, each
  named in the
  manifest: the entry `android_platform(app)`, which takes the Activity
  (`entries`), and the implementations of `flui-semantics`'
  `PlatformAccessibility`, whose methods take AccessKit's tree as that trait
  does (`traits`). Tests in `tests/` read a window's `HWND` the way an
  embedder does, through `raw-window-handle` (`win32_handle` in
  `tests/main.rs`); `tests/os_extensions.rs`, its own harness so AppKit gets the main
  thread, pins that a headless window has no Win32 view and a Win32 window has one, that a
  Win32 window opens with
  the corners and theme its options ask for, that its view refuses another
  thread and a closed window, and, on a Mac, the AppKit backdrop's views.
- **The owner thread's machinery lives in `owner/`, which names no feature
  (ADR-0151 §10).** `owner` holds the owner-thread capability (`OwnerPlatform`,
  `PlatformProxy`, `PendingWindow`, their errors, and the
  crate-private `OwnerHooks` and `ProxyTransport` a host implements),
  `owner::signal` the coalesced owner turns, owner-local `OwnerTurnSlot` registrations and quit admission, and
  `owner::panic_boundary` the containment a panic meets before it reaches the
  operating system (`os_entry`, `flui_foundation::panic`'s one boundary of
  every OS entry of FLUI, which the capability crates call too, below),
  `owner::call_point` the one point where the
  platform calls a handler, `owner::app_delivery` what a loop delivers to the
  application's handler, `owner::window_delivery` what a window delivers to
  its own, `owner::frame_timing` a frame's times on the event clock,
  `owner::notices` the trait a loop pushes system notices through
  (`NoticeChannel`, which the lifecycle feature implements over the loop's
  delivery; a wake marks the display and window caches that registered
  `StaleOnWake` first) and the release of a held session end a loop answers
  (`LifecycleHooks`),
  `owner::sources` what a loop keeps of a feature's source
  (`SystemPreferenceSource`), and `owner::watch` an observation a feature
  started for a loop. `owner` is a base: it names no feature, so no import runs
  from it into a feature's directory. Its public items are named at the
  crate root only. Its tests name no feature or host either: they run over
  stand-ins of the owner's own (`owner::windows::testing::QuietHost<C>`, a
  Win32 host with the window hooks `C` gives, none by default;
  `owner::notices::testing::NoNotices`), and a test that needs a host's real windows is that
  feature's.
- **Each platform's loop is a module of `owner/` (ADR-0151 §10).**
  `owner::windows` is the Win32 message loop and its wake deadlines
  (`deadline_wait`, a high-resolution timer), the room in its windows' swap chains (`room`), the
  owner's message-only window (`control`), the thread's COM apartment, FLUI's
  window class with its raw window procedure, and the hidden top-level window
  that hears the system's broadcasts (`broadcast`); `owner::apple` is
  `NSApplication`'s loop with the owner lane and the wake pump (`macos`) and
  `UIApplicationMain` with its delegates and scenes (`ios`); `owner::android`
  the looper over `android-activity`, whose frames the choreographer paces
  (`frame_clock`, ADR-0269), the JNI `FluiView` and the NDK lookup;
  `owner::web` the `requestAnimationFrame` loop; `owner::linux::x11` the X11
  host's loop over its libxcb connection and an eventfd doorbell;
  `owner::headless` the test
  double's owner turns. The
  hosts' tables name these loops. A multiplexer of the operating system that
  serves several features dispatches through a hook declared beside it, which
  each feature's file implements and the host's table names: on Windows the
  table implements `owner::windows::WindowsHost`, whose `window_class` and
  `broadcast_subscribers` list, in order, what the owner dispatches to. On
  macOS every window's content view is the owner's
  (`owner::apple::macos::content_view`, `FLUIContentView`): it hands its
  events to the input's `ViewInput` and its `NSTextInputClient` methods to the
  text input's `ViewText`, one of each per view, made by the table's
  `MacosHost::view_hooks`, routes a key press between them, and enters the
  display pass (`owner::apple::macos::display_pass`) for the frame its
  `updateLayer` asks the window for. On iOS the window's view hands its
  touches to the input's `ViewTouches` (`IosHost::view_touches`, one per
  view), and its display link's cadence and its screen to the loop's
  `HostDisplays` (`observe_link`, `move_window`, `forget_link`). A
  loop keeps a feature's state the same way: each `owner` module declares one
  host trait (`WindowsHost`, `MacosHost`, `IosHost`, `AndroidHost`,
  `WebHost`, `X11Host`, `HeadlessHost`) whose methods the table implements
  to make what the loop holds, each through a hook trait declared beside the
  loop, and the loop is the table's position for that feature, so the table
  cannot name one type and build another (the displays, the preferences and
  the lifecycle below).
  - FLUI's window class has `window_proc::<H>` as its procedure. Win32 calls
    it with a window's handle and no pointer of FLUI's, so it finds the hooks
    of `H`'s class on its thread (`owner::windows::window_class`, the Win32
    trampoline ADR-0097 grants: `WindowsHost::window_class` makes the hooks
    once per owner thread, as instances that may keep state); it holds the
    panic boundary and offers each message to them in order — the first
    `Some` ends the dispatch, `None` passes it on, and a message no hook
    answers goes to `DefWindowProcW`. A created window is announced to the
    same hooks in order (`window_created`, through the owner's state,
    `OwnerShares::window_hooks`) as a `CreatedWindow` that carries its
    `WindowIdentity` and its `WindowScale`: the window's one DPI, which its
    procedure changes at `WM_DPICHANGED` and every hook reads, keeping no
    copy (seeded once as the window opens: the DPI the system reports, else
    that of the scale it was placed at). A hook keeps its windows in an
    `owner::windows::WindowTable`, put at announcement, read only for the
    window a reference names, taken at destruction or `WM_NCDESTROY` and
    ended with the table released; after each hook
    the window must still be the one created, or no later hook hears of it and
    its open fails (`WindowGone`). Windows holds the class once per process,
    so the class registration records its host and a loop for another host is
    refused with `PlatformError::Init`. Each hook lists the messages it
    answers (`WindowMessages::answers`, with the `wParam` telling apart the
    timers and system commands that share a message) and answers no other;
    the procedure asserts it in debug builds. A hook may hear a message it
    does not answer and pass it on. The hooks are, in order, the text services
    (`text::windows::Tsf`: a new window's TSF connection, its scale, and the
    window's moves, which TSF hears before the procedure answers them; it
    answers nothing), the window's own procedure
    (`window::windows::proc::WindowProc`: creation, close and destruction,
    size, position and their limits, DPI, focus, paint, the cursor, the
    title, the modal size-move and menu loops with their deadline timer, the
    setting changes, the frame, close and delivery requests posted to it and the
    keyboard's system-menu command), the cloak watch
    (`window::windows::CloakWatch`: the thread's one out-of-context WinEvent
    subscription to cloak changes, held from the first window announced to the
    last destroyed, whose callback finds the window by its handle; it answers
    nothing. Test: `one_cloak_subscription_serves_every_window_of_the_thread`,
    `each_window_hears_its_own_cloak`), the input
    (`input::windows::InputWindows`: mouse, pointer, wheel, keyboard,
    characters and the keyboard layout, and the precision touchpad's hit
    test and pacing timer, with the DirectManipulation viewport it gives each
    new window), the session (`lifecycle::windows::SessionWindows`: each
    window's session notification, and the lock and unlock it answers as the
    window's step) and the drop target
    (`drag::windows::DropTargetRegistration`, which registers each window
    created with the loop's `HostDrag` the announcement carries, keeps the
    registration it hands back and revokes it as the window is destroyed;
    it answers nothing). The reference a hook is handed a window by,
    `owner::windows::WindowRef` (the handle and the identity of its context),
    is the owner's; only the window feature reaches the context through it
    (`WindowRef::with_context`), and the window's own procedure borrows it for
    its own messages only.
  - A hook keeps what it needs of a window in itself, keyed by the window's
    identity: made when the window is announced, dropped when it is destroyed
    (`WindowMessages::destroyed`, which the window's procedure announces at
    `WM_DESTROY`) or at `WM_NCDESTROY` for one whose destruction was not
    announced. No pointer of FLUI's goes into a property of the window, which
    another process may write, and a message, step or read for a window a
    hook does not hold finds nothing. The hooks hear the window's steps
    (`WindowMessages::step`, a `WindowStep`: its size, minimizing, keyboard
    gained and lost, paint, modal size-and-move loop, DPI change and the rectangle it
    asks for applied, setting changes, its close callbacks having run, the
    session's lock and a key the application let through), which the hook
    that handles each announces in hook order where it is complete. The
    input's state of a window (its message clock, pointer registry, touchpad
    viewport, hover, dead keys and a pending surrogate) is its
    own; what the window, drag and drop and haptics read of it the owner
    names (`WindowInputs`: the hover, the kind of a press, a
    pen in range), read-only, through the class on their thread
    (`owner::windows::window_inputs`). The text services' state of a window
    is theirs too; the window hands out its text-store host through the
    class's text (`WindowTexts`, `owner::windows::window_texts`). The
    window has no keys of its own: a keydown the application lets through
    reaches only the default procedure. The session's lock is a step the
    window answers by hiding. Tests:
    `a_window_message_reaches_the_hooks_in_order`,
    `a_window_a_hook_destroyed_is_announced_to_no_later_hook`,
    `a_second_host_is_refused_the_window_class` (two instances of the owner's
    quiet host, told apart by type),
    `two_windows_keep_their_own_input`,
    `a_windows_input_is_gone_once_it_is_destroyed`,
    `a_window_the_input_never_saw_has_no_input`, and
    `hosts::windows::tests::the_window_hooks_answer_disjoint_messages`, which
    fails if two of the table's hooks list one message, timer or system
    command.
  - The owner control owns the broadcast receiver and builds it from the
    subscribers the host names over its objects (`OwnerObjects`, with the
    sources `WindowsHost::{preferences, lifecycle}` built from `OwnerSeeds`):
    the displays' `DisplayBroadcasts` (`WM_DISPLAYCHANGE` and a work-area
    change, `WM_SETTINGCHANGE` with `SPI_SETWORKAREA`), the preference source's
    `PreferenceBroadcasts` (setting changes) and the lifecycle's `HostEvents`.
    The receiver tells them a message in order until one answers; a
    subscriber's panic is contained, and the message is answered what a
    subscriber gives for that case (`answer_after_panic`: the lifecycle grants
    a session-end query), 0 otherwise. Windows reads no result from a display
    or setting broadcast, so the displays and the preferences only observe
    (they answer nothing) and every subscriber hears those messages whatever
    the order; only the lifecycle answers, the session-end query and the power
    broadcast, which no other subscriber reads. Each subscriber admits wakes of
    its own: the preferences' closes as their source drops, the displays' when
    the receiver detaches it before destroying its window. Tests: `broadcast_subscribers_hear_a_message_in_order`,
    `the_displays_and_the_preferences_hear_every_change_in_either_order`,
    `display_broadcasts_mark_the_monitors_stale_and_wake_until_detached`.
  - The owner's message-only window answers its own messages (the wake, the
    exit policy, and `MODAL_FRAME`, the clock of the pacing of a modal loop
    run from it) and offers any other, in order, to the `OwnerMessages` hooks
    of the objects the loop holds: today the drag transport the table makes
    (`WindowsHost::drag`). It answers `START_DRAG`, from which a session's
    `DoDragDrop` runs on a fresh owner turn under the owner window's pacing,
    and it cancels a session that has not started when the window is
    destroyed. Every hook hears that end, each in a boundary of its own, so one
    that panics leaves the next told. Tests:
    `ole_drag_and_drop_on_real_windows`,
    `every_owner_hook_hears_the_window_go_after_one_panics`.
  - **A modal loop asks for frames by the main loop's rule, and polls for
    nothing.** While a modal loop stands in for the main loop (OLE's drag
    loop, `DefWindowProc`'s move, size and menu loops, the system menu
    included), a `owner::windows::modal_loop::ModalPacing` of the window (or
    of the owner window, for the drag loop) delivers what the main loop would
    (`ModalFrames`: a due wake deadline once per frame generation, a due turn
    deadline as one owner turn, the invalid windows painted) each time its
    clock fires: a timer of the window, or for OLE's loop, which dispatches no
    timer while the pointer rests, a thread that sends the owner window
    `MODAL_FRAME`. The clock is set by the pure `owner::modal_pace::PaceTimer`:
    for the earliest deadline the last delivery armed, and within
    `ASK_AGAIN_MS` of the platform's code running on the thread, since that
    code may have moved a deadline, as the main loop asks again each time its
    queue runs dry. Every entry of the platform's code on the owner thread
    tells the thread's `ModalLoops` (kept by FLUI's window class on the thread)
    after it ran: the class's procedure after each window message but the
    pacing timer's own, the owner window's after every message but
    `MODAL_FRAME` (a guard, so a contained panic tells it too), the broadcast
    receiver after its subscribers, the cloak hook, and the COM objects the OS
    calls directly: every OLE vtable method (`com_method`, `com_hresult`: a
    drop target's event, a drop source's question, a fetch running the
    provider), every TSF text-store method that reads or edits the document
    (`document_method`), and the UIA activation and action handlers on the
    owner thread. The text store's methods that read no document, and the
    input scope, run no application code and tell nothing. What another thread
    hands the owner knocks at `ModalLoops::wake` once handed over: a window's
    post through the owner queue, an invalidation of a shown window, the owner
    signal's wake (posted or set on its fallback event). The system's loops
    dispatch posted messages and paints themselves, which tell the loops as
    they run; OLE's drag loop dispatches neither while the pointer rests, so
    the knock sets its pacing thread to deliver at once, and that delivery
    dispatches the posted messages of FLUI's range (at most
    `POSTED_PER_DELIVERY`, then another delivery), drives the owner's turn and
    paints. With no deadline and nothing run or handed over, no clock is set:
    a menu left open asks the handler nothing. A window destroyed in its loop
    ends its pacing. Tests: `a_delivery_sets_the_timer_for_what_is_due_and_nothing_else`,
    `platform_code_asks_again_without_holding_the_timer_back`,
    `a_due_deadline_gets_one_modal_frame_per_generation`,
    `a_delivery_that_panics_leaves_the_pacing_asking_again`,
    `an_idle_modal_loop_with_no_deadline_asks_nothing`,
    `a_deadline_a_turn_sets_during_an_idle_modal_loop_is_delivered_in_it`,
    `a_redraw_from_another_thread_is_painted_in_an_idle_modal_loop`,
    `deadlines_are_delivered_while_the_window_is_moved`,
    `a_second_window_repaints_while_the_modal_loop_rests`,
    `work_from_another_thread_reaches_a_resting_drag_loop`,
    `a_com_entry_asks_a_running_modal_loop_again`. Not run: the system menu by
    the mouse, a drag held still over a window of another process.

  On Android the table implements `owner::android::AndroidHost`, which makes
  what the loop holds (the displays, the preference source, the notice
  channel, what the Activity's callbacks mean, the input, the clipboard and
  the drag-and-drop transport: `displays`, `preferences`, `notices`,
  `activity`, `input`, `clipboard`, `transfer`) and names the features'
  objects `FluiView` hands its reports: the text feature's `InputMethod`
  (`input_method`), which answers the input method's calls through the view,
  and the transport, to which the view hands its drag events.

  A loop keeps a feature's object in a field typed by a hook trait declared
  beside the loop, which says what the loop and the windows it opens ask of
  the object, and the owner's host trait makes it: `WindowsHost::drag`
  (`HostDrag`: the owner window's `OwnerMessages`, a window's drag source and
  drop target), `WebHost::clipboard`, `WebHost::drag` (`HostDrag`: the
  canvas's drags, registered into the canvas's registration,
  `CanvasRegistration`, which the window implements: listeners and timers
  that run only while it accepts, which a feature reads read-only
  (`Accepting`), what a feature ends as it retires (`on_retire`: the input
  releases the pointers it captured), pointer custody and the focus area;
  and `CanvasDrag`) and `WebHost::input` (`HostInput`: the canvas's
  pointers, keys, wheel and gestures, registered into the same
  registration, which answer the key route the window hands its text input,
  `CanvasKeys`),
  `WaylandHost::drag`
  (`WaylandDrag`: the drops on the windows, which the seats' data devices hear,
  and the sessions the windows start),
  `AndroidHost::clipboard`,
  `AndroidHost::transfer` (`ViewTransfer`, made for `FluiView`) and
  `AndroidHost::input` (`ActivityInput`: the native queue's motion and key
  events and the scroll factors), `HeadlessHost::devices`
  (`SimulatedDevices`: the devices a test attaches) and `HeadlessHost::offers`
  (`SimulatedOffers`: the drag model's offer table). The table names the
  loop as such a position (`type Drag = WindowsLoop`, `type Input =
  AndroidLoop`, as it names the loop for the displays, the preferences and
  the lifecycle), and the loop answers it from that field, so a table cannot
  name one type and build another. The headless loop holds the simulated system's drag state
  (`owner::headless::OsDrags`) as it holds the rest of that system;
  `drag::headless` is the data-transfer source, a window's drag source and the
  test's side over it. A position whose object is made per call (the Win32,
  AppKit and UIKit clipboards) stays the feature's type. The windows are held
  the same way, through the hooks of the window invariant below.
- **A feature is a directory of `flui-native`: its model beside one file per
  platform (ADR-0151 §10).** `text` was the first. The model is `ime` (what
  the Android and web hosts mirror of a focused field, and the one edit
  between two versions of it), `sizing` (the native text size a presentation
  captures, `capture_text_sizing`, which a platform provides as a
  `NativeTextSize`) and the `Text` position's trait, `TextInput`: the handle
  a window holds its text input by answers one `WindowTextInput`, either
  `Ime` (the field tells the input method whether it may compose and where
  its caret is: headless) or `Store` (the platform reads or
  mirrors the field's store: AppKit, UIKit, TSF, Android, web, Wayland's
  `zwp_text_input_v3`), and `Absent<position::Text>` answers none; each
  window's accessor goes through it, as do its text sizing
  (`capture_sizing`, `invalidate_sizing`, `fence_sizing`) and its going
  (`detach`). UIKit's store host is the one that answers
  `SelectionUi::Platform`: while it serves a field its responder puts a
  `UITextInteraction` on the window's view, whose gestures begin where a press
  lands on the field by the window's hit test, or near a shown handle where
  nothing else takes it; its rectangles are cut to the part of the field the
  window shows and the caret is held inside it; a move of the field itself
  (`TextStoreObserver::field_moved`, not a caret move, never during marked
  text or the interaction's gesture) makes it ask for them again through the
  input delegate's selection will/did-change pair; and the edit menu's
  actions reach the field as `EditCommand`s through its store, only the field
  the menu was offered over. Focus leaving the field dismisses the menu and
  leaves the interaction and the input delegate in place. Where the text feature keeps a
  window's state itself the handle is a key to it: Android's input method
  keeps each window's field by `owner::android::ActivityWindowId`, and the
  Web's text input lives in the canvas window's owner-thread slot. On
  Wayland the seats' input binds each seat's `zwp_text_input_v3` through the
  owner's `SeatText` seam, which `text::linux::wayland` implements and the
  table hands the input, and records its events in the seats' queue in order
  with the keys around them, a seat or manager that goes queued behind what
  its text input reported, so that reaches the field first; a window's text
  reaches the input as an opaque
  `SeatWindowText`, so neither the owner nor the input names the text
  feature's platform file. On X11 the input method is a D-Bus daemon,
  IBus or Fcitx5, asked in the order
  `XMODIFIERS`, `GTK_IM_MODULE` and `QT_IM_MODULE` name: every key the loop
  reads goes through the owner's `LoopText` seam, which `text::linux::x11`
  implements and the table hands the input and the loop. A key of a window
  whose field composes is asked of the daemon and held, keys behind it wait
  in order, and each goes as typed unless the daemon took it; a key
  unanswered within `ANSWER_TIMEOUT`, the keys of a window losing the focus
  or closing, and every key once the daemon is gone go in their original
  order (`input_context::KeyHold`, answers matched by ticket). A key the
  daemon sends the window itself (IBus `ForwardKeyEvent`, Fcitx5
  `ForwardKey`) answers the oldest key of that window still held, which
  then counts as taken, and is typed through the owner's `KeyTypist` seam,
  which the input serves and the window hands its text input at
  `LoopText::window_opened`; one whose key went as typed already is
  dropped, and one sent with no key held is typed only into the focused,
  current field. The daemon is
  spoken to by a task of the host's executor (`x11::bus`) holding one
  context per window, whose replies and signals reach the loop in the
  daemon's order through an inbox the doorbell wakes. IBus is reached
  through its portal in and out of a flatpak: on its own bus it signs its
  signals with a name D-Bus gives no peer, at which zbus closes the
  connection. A context is sent one call at a time, its next once it
  answered the last: IBus handles calls made at once in any order, so the
  letters of a word typed fast would change places. The field is served
  by the same `text_input` client as on Wayland, over a wire that turns its
  requests into the daemon's calls and the daemon's signals into its
  batches. A window's text reaches the loop as an opaque `X11WindowText`.
  Beside it,
  one file per platform with its pure half a module inside it:
  `windows/mod.rs` (the pure `geometry` and `acp`, TSF's `ITextStoreACP`
  answers over the field's store, and the `Tsf` class hook) with `tsf/`,
  `apple/{macos, ios}.rs`, `android.rs` (the pure `ime` and `autofill`, `input`, `sizing`),
  `web.rs` (the pure `ime`, `input`), `linux/{text_input, input_context, wayland, x11}.rs` (the
  pure `text_input` client of `zwp_text_input_v3` over a wire trait, the pure
  `input_context` key hold and D-Bus input-method values, the Wayland
  objects and the X11 daemon's wire and bus task) and `headless.rs`. Each
  feature directory is a feature: a platform
  module names its model, `owner/`, `version/` and other features' models,
  never another platform's module or another feature's platform file;
  `owner/` and `version/` name no feature's item. The
  pure halves are built for their target and for tests on every host; which
  key belongs to the input method is the input feature's
  (`input::android::keys`, `input::web::keys`), and a window's text input
  tells it whether the field composes. Tests of the model and the pure
  halves sit beside them (`text::ime::tests`, `text::android::ime::tests`,
  `text::web::ime::tests`, `text::windows::geometry::tests`,
  `text::linux::text_input::tests`, `text::linux::input_context::tests`);
  `text::linux::x11::bus_tests` serves a window to a stand-in IBus portal on a
  private `dbus-daemon`, and flui-driver's `input_methods` types Chinese into
  an application through the real IBus and Fcitx5;
  `tests/wayland_text_input.rs` drives
  the Wayland client from a real input method on sway.
  AppKit and UIKit use `text::apple::client` over that same store; neither
  keeps a document of its own. UIKit's before and after notices bracket the
  store's publication, with synchronous reads seeing the old and new
  documents respectively (`application_notices_bracket_the_document_the_keyboard_reads`).
  Focus requests wait until publication finishes; replacement or retirement
  of the context invalidates its remaining notices, without retargeting a
  later notice to the new context (`a_will_notice_keeps_its_recipient_until_publication_or_retirement`).
  Callback failures preserve the first panic while draining accepted work;
  retirement withdraws the store and context before callbacks and still
  delivers an accepted completion in place
  (`retirement_delivers_a_completion_accepted_inside_a_notice`).
  The macOS context's `SecureHold` owns its release operation, a function
  pointer in production. Its destructor makes one final attempt after a
  refused release, without claiming the OS must accept it
  (`dropping_a_hold_retries_one_refused_release`,
  `rebinding_gives_the_previous_context_its_secure_hold_back`).
  UIKit's character-range queries keep UTF-16 surrogate pairs whole, including
  in protected fields: offset errors precede `Protected`, so bounded probes
  need no plaintext (`uikit_ranges_keep_supplementary_scalars_whole`), and a
  position a unit away steps over the whole pair
  (`a_step_over_an_emoji_takes_the_whole_of_it`). A point
  hit-test and its scalar range share one read session. Character ranges use
  the containing box's start; an outside point has no range, while the
  separate closest-position query keeps nearest-caret behavior
  (`point_derived_ranges_stay_with_the_queried_field`); read failure drains
  accepted focus requests before resuming the first panic
  (`a_failing_point_read_delivers_reentrant_focus_and_keeps_its_first_failure`).
  Status, edit and composition-completion calls release their queue guard
  and drain accepted host operations before resuming a store failure
  (`failing_store_calls_deliver_focus_before_the_next_edit`). Queued completion
  reads and fallback commits keep newer focus requests behind earlier ones
  (`a_queued_completion_keeps_newer_focus_after_older_requests`). An accepted
  deferred completion still attempts its fallback when the platform's read
  panics, before resuming that first failure
  (`a_queued_completion_finishes_after_its_read_panics_without_moving_focus`).
- **`fonts` answers which system faces fall back, for a locale (ADR-0271
  §3).** `fonts::system_fallback` is the one entry; the composition root hands
  it to the font feed, which calls it on its own thread, never the owner's
  and never in a frame. A platform that cannot answer gives
  `SystemFallback::none`, never a panic. `fonts::linux` opens fontconfig with
  `dlopen` for the query and closes it after, and names a variable font's
  instance by the face it belongs to
  (`a_named_instance_is_the_face_it_belongs_to`); `fonts::android` reads
  `fonts.xml` below API 29 (its parse runs on every host over AOSP's recorded
  files) and asks `AFontMatcher` from API 29, looked up like the other NDK
  functions (`owner::android::ndk::FontMatching`, all seven or none).
  `fonts::windows` hands DirectWrite the sample through an
  `IDWriteTextAnalysisSource` of its own, whose methods cross `os_entry`;
  `fonts::apple` looks `CTFontCreateForStringWithLanguage` up at run time,
  since the macOS floor predates it. What two platforms share and can be
  decided without the OS (naming a face by file or family, reading a sample
  around a position) is the model's, tested on every host.
  A browser names no face and gives no file of one: `fonts::BrowserGlyphs` measures and draws its glyphs one at a
  time in an `OffscreenCanvas` (`HostGlyphs`, ADR-0644), and answers nothing where what the canvas gives back is not
  what was drawn.
- **Clipboard, drag and drop, accessibility and haptics are feature
  directories (ADR-0151 §10).** Each holds its model beside one file per
  platform, and the four are features: a platform file names only its own model,
  `owner/`, `version/` and other features' models. The models are
  `clipboard::lane` (the queue of a clipboard that a thread of its own serves:
  Win32's, and the Apple hosts' and Android's through `lane::thread`),
  `clipboard::patience` (the schedule on which the Win32 clipboard tries again
  to open a clipboard another process holds),
  `clipboard::cf_html` (the form HTML takes on Windows, in the clipboard and in
  a drag), `drag::file_drop` (the form a list of files takes there, `CF_HDROP`),
  `drag::offers` (the offer table every data-transfer source mints its
  ids in, `TransferUri`,
  a URI list as the hosts that read paths or URIs write it, and what a media
  type offers and its bytes carry, shared
  by Android and the Web), `accessibility::bridge` and `haptics::degradation`.
  A platform is one file. One whose decisions need no OS keeps them in a
  module of the file under `forbid(unsafe_code)`, named for what it decides
  (`drag::windows::crossing`, what crosses OLE; `drag::apple::drops`, how a drag
  over the AppKit views is offered and answered; `drag::android::clip`, what a
  clip offers, holds and answers; `drag::web::mapping`, how `DataTransfer`
  types and effects map); the file is compiled under `cfg(any(<os>, test))`
  and its OS side under `cfg(<os>)`, so every host tests that module (the Windows
  file also under the `testing` feature, whose `testing::foreign_bytes` hands
  each parser of foreign bytes to its fuzz target). A child
  file is a module's tests, the mechanism of one OS object
  (`drag::windows::com`, OLE's COM objects), or a split past 3 000 lines. A
  position a platform does not have is `Absent`: accessibility on
  the Web.
  Android's clipboard is `ClipboardManager`, reached
  through JNI from the clipboard's thread.

  Accessibility has no Cargo feature (ADR-0151 §15).
  `accesskit_windows` and `accesskit_macos` are unconditional dependencies of
  their OS, and every Win32 and AppKit window builds its adapter. On Linux
  `accesskit_unix` and `zbus` are unconditional dependencies, as the native
  Wayland host brought them, and `accessibility::{bridge, linux}` compile under
  `target_os = "linux"`. `UnixAccessibility` is the accessibility position of
  every Linux table for any window reference (it needs nothing of the window),
  so the Wayland and X11 windows announce themselves on the AT-SPI bus
  alike. Every Android Activity window builds `accesskit_android`'s low-level
  adapter, which lives on the Java main thread in a `ProvidedTree`
  (`accessibility::provided_tree`), made there by the first call that reaches
  it and guarded on that thread: `FluiView`'s node provider
  answers from it there, a call made from inside another is `Busy`, and a
  publish is posted there and applied in order (`accessibility::android`).
  The view reaches it through a `BridgeSlot`
  (`owner::android::bridge_slot`), which a closing window empties only of
  its own bridge.

  A bridge builds its tree only while assistive technology listens. An
  adapter starts it on the first question a client asks, and on Android as
  soon as a service is reported, so that a reader that asks once and leaves
  (`uiautomator dump`) finds it built. Where the platform
  says the last one left (AT-SPI's screen-reader state, UIKit's
  assistive-technology status, Android's `AccessibilityManager.isEnabled()`
  turning false), `BridgeShared::deactivate` marks the bridge ended, drops
  the tree kept for an activation under the same lock (a whole tree published after the
  end is not kept) and tells the composition root, whatever the bridge's
  state: a root whose listener panicked part way through an activation
  holds what it committed, and only a `false` takes it back. The root drops
  its semantics owner and builds no update until a client returns; then
  the whole tree is built once.

  On Android the fact that a service is enabled has one writer:
  `ProvidedTree::services_changed`, which `FluiView` calls with the
  manager's present answer when its `AccessibilityStateChangeListener`
  fires, as it enters the window and as the bridge arrives (the notice's
  argument is not trusted). Touch exploration ending is no stop, since
  Switch Access and Select to Speak read the tree without it. While no
  service is enabled, the adapter's activation handler (`ServiceActivation`)
  answers no tree and tells nobody, so a question from anything else
  (Assist structure, the autofill framework's compatibility mode, a hover
  posted before the report) is answered from a placeholder, which is dropped
  before the call returns. The adapter is reset before the root is told,
  outside its borrow, and a stop that arrives while a call is inside the
  adapter takes effect as that call returns. A placeholder takes only a
  whole tree: a fragment reaching one is dropped and the root asked for the
  whole tree again (`BridgeShared::request_whole_tree`).

  On Windows the bridge is a hook of FLUI's window class (`UiaWindows`), which
  answers `WM_GETOBJECT` through `accesskit_windows::Adapter`. On
  `WM_SETTINGCHANGE` it reads `SPI_GETSCREENREADER` and
  `UiaClientsAreListening`; when neither reports a listener it puts an adapter
  no client asked yet in the place of the old one and ends the tree, so the
  next client starts it again. AccessKit's adapter asks for a tree once in its
  life and has no way back, which is why the adapter is replaced, not reset.
  The adapter is out of its cell for each call into it: a message UIA sends
  the window from inside one finds no adapter and gets the default
  procedure's answer.

  NSAccessibility is read for the two assistive technologies macOS names,
  `NSWorkspace`'s `voiceOverEnabled` and `switchControlEnabled`, observed by
  key-value observing and read again on the owner lane. When neither runs,
  the bridge replaces its adapter the same way, the old one dropped first,
  since a view takes one subclassing adapter at a time, and not while the
  adapter is in use on the thread, by its activation or a call through the
  bridge, when it answers `TreeEnd::Busy` and reads again after `BUSY_RETRY`
  (`accessibility::apple::listening`). A tree an AX client of another kind
  started lasts until one of the two next stops
  ([gaps](../../docs/gaps.md#a-macos-window-keeps-the-tree-a-client-other-than-voiceover-or-switch-control-started)).
  The browser is not read for a departure: a page builds its tree for its
  life once asked.
  Tests: `each_native_adapter_ends_its_tree_when_its_platform_says_nobody_listens`
  (the per-host table, held to the parity row),
  `the_tree_ends_when_no_named_technology_runs_and_starts_again`,
  `a_tree_is_not_ended_inside_a_call_on_its_adapter`,
  `the_last_service_stopping_ends_the_tree_and_tells_the_root_once`,
  `a_hover_posted_before_the_last_service_stopped_starts_nothing`,
  `a_fragment_never_reaches_a_placeholder`,
  `a_deactivation_reaches_a_root_that_half_took_the_activation`,
  `semantics_stop_with_the_last_listener_and_restart_whole` (flui-runtime).

  Every adapter publishes through `BridgeShared::publish`, which decides what
  the adapter is handed. The composition root lends each update, and the
  adapter copies it inside its own factory (`OfferedUpdate::take`), which AccessKit
  runs only while an assistive technology is attached. `Holding`, one record
  under one lock, says what the adapter holds: a fragment is handed on only to
  an adapter that holds the tree it changes, since AccessKit panics on one that
  reaches a placeholder. The tree is kept, with the changes published after it,
  until the adapter asks for one (`Answer`), so a reader that asks once hears the
  application as it is, also where the platform announces the reader before its
  first question, as Android does. An adapter that asked holds the tree itself.

  AccessKit calls the activation handler while it holds its own state (the
  view's `RefCell` under NSAccessibility, the adapter mutex under AT-SPI) or
  while the bridge has the adapter out for the call (UIA), and the handler
  tells the composition root there; a
  publish the listener makes on that thread, from inside the activation, is
  therefore not handed on, and the activation answers it. A
  publish another thread makes meanwhile reaches the adapter, which
  serializes it. The bridge keeps each activating thread's own depth, so
  activations of one bridge on two threads, ending in either order, never
  clear or leave each other's marks. Tests: `a_fragment_follows_the_tree_it_changes_to_the_adapter`,
  `a_fragment_offered_to_an_adapter_that_started_over_changes_nothing`,
  `an_adapter_whose_activation_panicked_still_takes_the_tree`,
  `a_tree_published_from_inside_the_activation_is_its_answer`,
  `a_publish_on_another_thread_during_the_activation_reaches_the_adapter`,
  `overlapping_activations_on_two_threads_keep_each_others_marks`,
  `a_tree_published_inside_the_activation_answers_it` (UIA on a real window).

  The table's positions make the accessibility adapter and the actuator a
  window hands out (`host::Accessibility::for_window`,
  `host::Haptics::for_window`); the Android window takes its drag source from
  the loop's `ViewTransfer` hook (`drag_source`), and the Win32 and Web
  windows reach theirs through the loop's `HostDrag`; the headless window
  takes its drag source from its loop, which the table's
  `HeadlessHost::drag_source` tells how to make it. The Win32 drop-target hook
  keeps each window's registration, which the transport makes as the window
  is created and the hook revokes as it is destroyed. The Win32 drag
  transport and actuator name a window by `owner::windows::WindowRef`, the
  owner's vocabulary, and never reach its context: the drop target keeps the
  window's callbacks and its `WindowScale` from the announcement, and what
  they read of the window's input (the kind of a
  press, the pen in range) the input answers read-only
  (`owner::windows::WindowInputs`). The Web drag answers
  its events and reads their position as the input does, through the
  owner's `owner::web::event`.
- **The displays are a feature directory, `display/` (ADR-0151 §10).** Its
  model is `display::source`, the id registry and last snapshot every native
  source keeps, and the one publisher of a measured refresh period. A period
  is made by the contract's constructors alone: every source hands the rate
  or interval its platform reports straight to the one for its unit
  (`RefreshPeriod::{from_hz, from_ratio, from_millihertz, from_secs_f64}`),
  whose one check refuses what describes no cadence, and the two that
  measure a cadence, the iOS display link and the browser's frame estimate,
  publish through `MeasuredPeriod::offer`, which replaces the published
  period only when a measurement leaves its band (`outside_band`, the band
  rule the estimate also judges its frames' agreement by). Each platform
  file's pure half also maps what its OS reports of a display's colour to the
  contract's `DisplayColor` (DXGI colour spaces and luminances, Apple's gamut
  and potential EDR headroom, Android's wide-gamut, HDR and highest HDR/SDR
  ratio, a Wayland image description, the browser's colour queries), and a
  report that is not a finite multiple of white publishes no headroom. Where
  the OS reports nothing the colour is the `CapabilityAbsence` that says why:
  X11 `NotYetOnThisHost`, a compositor without `wp_color_management_v1` or a
  device below the API that reports it `NotOnThisDevice`, the browser's
  headroom `NotOnThisPlatform`. The Wayland model numbers each image
  description it asks for and takes over only the newest one's `done`. A
  scale an operating system reports, of a display or of a window (a DPI over
  the base DPI, a backing or content scale, a density, a pixel ratio,
  `Xft.dpi`), becomes a `DevicePixelRatio` once, where it enters, by the one
  rule `display::scale::ScaleStreak::read`: a ratio in `DevicePixelRatio::MIN..=MAX` is taken,
  anything else reads as the base ratio, so the display or window still exists
  with a scale, and the first refusal of a run is handed back to be reported
  with nothing borrowed (`a_reported_scale_is_taken_or_read_as_the_base_ratio_once_reported`).
  A streak is kept per source: one `ScaleStreak` where a host reads one (a
  window, the Win32 system DPI, `Xft.dpi`), `ScaleStreaks` keyed by `DisplayId`
  where it reads several displays in a sample, holding only the displays that
  sample read (`each_source_keeps_its_own_streak`).
  A scale a window is told after it opens (Win32's `WM_DPICHANGED`, Wayland's
  `preferred_scale` and `preferred_buffer_scale`) goes through
  `ScaleStreak::check` instead: one that is no ratio is refused, reported once
  per run as kept, and the window keeps the scale it has: the last one it took
  (`a_dpi_no_screen_has_is_refused_and_the_window_keeps_its_scale`; Wayland's
  `ToldScale`, `a_buffer_is_drawn_at_the_scale_the_compositor_prefers`). The
  refusal carries which of the two its caller did (`Refusal`), so its report
  says it (`a_refusal_names_what_its_caller_did`). Where a source's other
  facts follow from its ratio (a Wayland output's logical size),
  `ScaleStreak::try_read` hands the refusal back and the caller derives them
  from the base ratio, so a display's bounds and scale agree
  (`a_scale_no_screen_has_reads_as_the_base_ratio`). A ratio an application
  hands the runtime is refused typed (`UiRuntimeError::PixelRatio`).
  A pointer reading carries its window's ratio in that type
  (`NativeReading::scale`, and a wheel's and a touchpad frame's), so the
  assembly never meets a scale no screen has; a native recording holds the
  number, and its codec refuses one no screen has on read, as it does a
  display's scale factor, a window's metrics and the system's mouse and touch
  geometry (`CodecError::Ratio`,
  `a_ratio_no_screen_has_is_refused_where_a_recording_holds_it`). The input
  recording refuses the same rows with `RecordingError::Ratio`, and a
  `WindowMetrics` is built from a `DevicePixelRatio`, never from a number.
  `display::source::mapping` reads one table of cadences through the
  Android sample, the Windows rule, the Wayland and RandR models, the
  display link and the estimator; the macOS source hands CoreGraphics' rate
  to `from_hz` from its FFI half. Beside it is one file per platform: `windows.rs` (the
  monitors, `source`; their pure `sample` rules; the `DisplayBroadcasts`
  subscriber, `broadcasts`), `apple/` (`macos.rs`, `ios.rs`, and in
  `mod.rs` the pure `screen` keys and bounds the two share and
  `link_rate`), `android.rs` (`source` and the pure `sample`), `web.rs`
  (`source` with the capabilities it detects, `events`, and the pure
  `capability`, `dppx_query`, `refresh_estimate`, `screen_identity`),
  `linux/` (Wayland and X11 outputs) and `headless.rs`. The
  halves of a platform file are inline modules: a pure one is
  `cfg(any(<os>, test))` with `forbid(unsafe_code)`, so the Linux host runs
  its tests, and the one that calls the operating system is `cfg(<os>)`. A
  platform file has a child file only for a mechanism of one operating-system
  object, for a split the 3 000-line limit forces, or for a module's tests
  (`windows/message_tests.rs`); `linux/` is such a split, past the limit as
  one file even without its tests, one file per protocol connection and per
  pure model. A loop is
  its table's displays position (`type Displays = <Loop>`) and holds its
  displays through the hook its `owner` module declares
  (`owner::<os>::HostDisplays`, on headless the snapshot itself), which the
  table fills through the owner's host trait (`WindowsHost`, `MacosHost`,
  `IosHost`, `AndroidHost`, `WebHost`, `WaylandHost`, `X11Host`,
  `HeadlessHost`); the windows a loop opens reach the displays through the same hook, whose
  implementations hold the bodies. Every observer a display source starts for
  the loop (AppKit's and UIKit's screen notifications, Android's refresh-rate
  callback, the browser's listeners, the Linux connection thread)
  comes back as an `owner::watch::Watch`, which is `#[must_use]` and which the
  loop keeps until it stops, so an unwind cannot skip a stop; the macOS loop
  keeps its watch in a `NativeOwner`, which releases it on the main thread.
  The Android loop's poll rule is the loop's
  (`owner::android::poll`). The iOS source reads the OS version as it is built
  (`version::gate::apple::AppleVersion::read`).
- **The preferences and the lifecycle are feature directories,
  `preferences/` and `lifecycle/` (ADR-0151 §10).**
  - `preferences`: the model is `read` (the source the Windows, AppKit, Android
    and Web hosts are) and `locales` (preferred languages from the forms
    the systems spell them in); the platform files are `windows` (WinRT and
    Win32, told of changes by the broadcast receiver), `apple::{macos, ios}`,
    `android` (`configuration`, and the rules `answers`, `contrast` and `text_weight`),
    `web` (`browser`, the rule `media`, and `text_scale`), `linux` (the Settings
    portal and the rule `settings`; its watch names no host type, so the Wayland
    and X11 hosts both start it) and `headless`.
  - `lifecycle`: the notice channel (`notice`) and the one position of the
    loops that hear the lifecycle themselves; the platform files are `windows`
    (`host_events`, and the rules `messages` and `memory_watch`),
    `apple::macos` (`notices`, and the rule `memory_pressure`), `android` (the
    Activity's callbacks, and the rule `rule`), `web`, `linux` (the inbox, and
    beside it `logind` and `pressure`, each with its rule, `signals` and
    `triggers`) and `headless`.
  - One file per platform, as for the displays: a child file holds only a
    mechanism tied to one OS object (`lifecycle::linux::{logind, pressure}`),
    or a module's tests (`lifecycle/windows/tests.rs`).
  - A loop holds what the two features made through the hooks its `owner`
    module declares, which the table fills through the same host trait as the
    displays (`WindowsHost::{preferences, notices, lifecycle}`,
    `MacosHost::{preferences, notices, notice_sources}`,
    `IosHost::{preferences, notices}`, `AndroidHost::{preferences, notices,
    activity}`, `WebHost::{preferences, page}`, `WaylandHost` and `X11Host::{notices,
    preferences, host_notices}`, `HeadlessHost::notices`): the preference
    source as `owner::sources::SystemPreferenceSource` or a loop's own trait
    over it (`OwnerPreferences`, `UIKitPreferences`, `ActivityPreferences`,
    `owner::linux::LinuxPreferences` for the
    two native Linux loops), the notice channel as
    `owner::notices::NoticeChannel` (`lifecycle::notice::SystemNotices`
    implements it), the Windows lifecycle as `OwnerLifecycle`, and what the
    Activity's callbacks mean as `ActivityCallbacks`. A source the loop starts
    only once it runs is an object the table makes with a method that starts
    it (`NoticeSources::listen` and `PageLifecycle::listen`, which return a
    `Watch`; the Wayland and X11 tables' `preferences` and
    `host_notices`, which take the executor and the signal). The native Linux
    loops share one shape for the session (`owner::linux`): the portal as
    `LinuxPreferences` behind a `PortalSlot` their windows read the colour
    scheme from, and the logind and pressure sources as `LinuxNotices`, which
    deliver to either loop as a `SessionLoop`.
  - Each loop is its table's preference position, and its lifecycle position
    on every host but headless, whose position is its test handle
    (`HeadlessPreferences`, `HeadlessHostEvents`). The loops that hear the
    lifecycle in their own callbacks (AppKit's and UIKit's delegates, the
    Activity's, the native Linux loops' turns) implement
    `owner::notices::LifecycleHooks`, and one generic impl in
    `lifecycle/mod.rs` makes them the position; the Windows and web loops
    answer their own.
  - What the Activity's callbacks mean is the lifecycle feature's
    (`lifecycle::android`, `onTrimMemory` from `FluiHost`'s queue included), behind the looper's
    `ActivityCallbacks` hook; the looper keeps their vocabulary
    (`owner::android::activity_callbacks`). What else a loop hears in its own
    callbacks stays in `owner/`: the macOS reply to
    `applicationShouldTerminate:` (`owner::apple::terminate_gate`) and UIKit's
    scene-destruction error block (`owner::apple::ios`). The JNI access to the
    Activity every feature uses is `owner::android::activity::with_activity`,
    and the observer on an AppKit notification centre the macOS sources
    register through is `owner::apple::macos::observation`; Android's scroll
    factors are input's (`input::android`).
- **The window feature is `window/`, and a loop holds its windows without
  naming them (ADR-0151 §10).** The model is what two or more platforms share:
  the published state (`window::state`), the one rule that decides a window's
  mode from what its window system says (`window::state::mode_of` over
  `ModeFlags`: minimized before fullscreen before maximized;
  AppKit's flags, the X11 window manager's properties, the Wayland
  toplevel's configured states and the Win32
  window's tracked mode each read their report into the flags and nothing
  else), the one rule that turns a logical window extent into device pixels
  (`window::state::device_extent`: `flui_foundation::geometry::device_extent`, the
  conversion the runtime's scene surface uses too, clamped at
  `flui_platform::MAX_SURFACE_EXTENT`; and `window::state::device_limits` for size
  limits, a minimum up and a maximum down and never below it, which Win32 and X11 both
  call; every host that hands its window system an extent or draws a surface of
  its own reads them) and the acknowledgement
  a host waits for before it publishes a window it attached
  (`window::installation`, public at the crate root as `WindowInstallation`,
  `PendingWindowInstallation`, `InstallationCancelled`).
  `window::state::mapping` reads one table through the X11
  window manager's properties, the Wayland toplevel's states (which never
  say minimized, a column of their own), AppKit's raw flags (which keep full screen
  above a miniaturized flag, a row of their own) and the Win32 tracked mode.
  Whether a window is seen is three facts of its snapshot, `visible`, its
  mode and `occluded`, which `WindowState::is_seen` reads together; each
  window reads them from its own OS, the occlusion through `ReportedFacts`
  so no host leaves it out. Shown is the show state: Win32's `WS_VISIBLE`,
  an X11 window mapped, waiting for its first frame or iconic, AppKit's
  `isVisible` or `isMiniaturized`, a Wayland window that has its toplevel
  role, and on Android, iOS and the Web, where the application cannot hide its
  window, open. Occluded is what
  each window system tells of a shown window kept off the screen: a DWM
  cloak, a locked session or one without a display, an X11
  `VisibilityNotify` of `FullyObscured` or
  an unviewable map state, AppKit's `occlusionState` without its visible
  bit, a Wayland toplevel unconfigured, on no output or
  `suspended`, an Activity stopped, a scene in the background, a hidden
  document. Whether a covering by other windows is among them is the
  capabilities' `reports_occlusion` (ADR-0357): native on AppKit, emulated on Win32
  (built off the owner thread in `window/windows/occlusion.rs` over Per-Monitor
  V2 physical pixels, keeping active interactions seen and posting covering
  changes to the owner); on X11 while no compositing manager owns `_NET_WM_CM_S<n>`
  (the server reads a redirected window unobscured), each change of its owner
  heard through XFixes; on Wayland where the window's
  `xdg_toplevel` is version 6 or newer (`SUSPENSION_VERSION`), whose
  `suspended` covers a toplevel the compositor does not show; absent on
  Android, iOS and the Web, whose window systems tell a stop or a hidden page
  and never a covering.
  A host states "not seen" only from what it knows for certain, so nothing that
  stops frames and cancels pointer sequences rests on a guess. The pure `held_to` holds a size to the window's constraints
  for the hosts whose window system applies a size as given (AppKit's
  `setContentSize:`, the headless model). Each platform's
  window is one file beside it (`android`, `web`, `headless`, and
  `linux/{wayland, x11}`, the live Wayland and X11 layers), or a directory where
  its halves or one OS object need one: `windows/` (the pure `limits` and
  `mode`; the window, the set and position, the
  procedure and the backdrop under `cfg(windows)`) and `apple/` (the pure
  `geometry` with its `frame`, `mode`, `surface` (the occlusion bit) and
  `screen_edges`, `macos` with its `delegate` and its public `ext`, and
  `ios`). The platform's system chrome (the table's `Chrome` position) is in
  the same file.
  - **The host seam.** The window position names what a platform's windows
    share, `host::Window::Shared`: the Win32 handle map and configuration
    (`WindowSet`), the macOS configuration, the UIKit window factory, the headless window model,
    and on every host the table's window-level positions
    (`host::WindowPositions`, all Android and the Web share). The host's
    constructor builds it with
    `HostPlatform::from_parts(|positions| shared, |shared| Loop::new(...))`
    (or `try_from_parts` for a loop that can fail): the platform keeps the
    one instance and the loop gets that instance as the hook it declares, so
    the two cannot see different windows; the platform passes it to every
    call of the position.
  - **The loops' hooks.** Each loop declares what it asks of its windows, and
    the window file implements it: `owner::OpenWindows` (whether
    any window is open), shared by the hooks that extend it, and a window's
    delivery to its handler reached through `HostWindow`
    (`owner::window_delivery::WindowDelivery`); `owner::windows::ClassWindows` (the
    deadline redraws and modal paints); `owner::apple::macos::WindowRegistry`
    (the open AppKit windows, for the wake pump's frames and the stop);
    `owner::apple::ios::{SceneWindow, SceneWindows, SceneConsumer,
    SceneInstallation}` (a scene's window, made and driven by the scene
    delegate; the application's handler of `IOSSceneEvent`s, which carry the
    window's installation, adapted by the window feature, whose accepted
    connection returns what the loop watches of that installation, so a
    connection cannot leave the loop with nothing to publish or roll back);
    `owner::android::ActivityWindow` (the Activity's one window);
    `owner::linux::wayland::LoopWindow` and `owner::linux::x11::LoopWindows`
    (what the Wayland and X11 loops ask of the windows they hold); and
    `owner::headless::TrackedWindows`.
  - **The windows a desktop loop holds** are an
    `owner::window_roster::WindowRoster`, by id, on X11, Wayland, Win32 and
    AppKit alike. A loop asks its windows something on every turn, and what a
    window does with it may open or close any of them, so a walk borrows the
    roster only to take its next step: it copies no list, passes over a window
    that closed meanwhile and leaves one that opened to the next walk
    (`a_walk_meets_the_windows_open_when_it_began_and_still_open`), and a
    window drops with the roster free (`a_window_drops_with_the_roster_free`).
  - The Win32 window-thread affinity rules (`owner::hwnd_affinity`) are
    owner machinery: the owner control and the loop apply them as the
    window does; they sit beside the Win32 loop, under `cfg(any(windows,
    test))`, so every host tests them.
  - No window file names another feature's, and no feature's code names the
    window's. A feature keeps its own state of a window: the Win32 text
    services, drop target and session by the window's identity, each set up
    by its window hook's `created` and dropped when the window goes, none
    reaching the window's context; the Android input method its field by
    `ActivityWindowId`; the iOS text input the text size it captured from
    the view's traits. A window reads the facts it needs through its loop:
    the headless windows the laid-out displays and the drag source
    (`HeadlessState::window_display`, `display_bounds`, `window_drag_source`),
    the UIKit window its link cadence and screen through `HostDisplays`, the
    AppKit window its frames through the owner's `bounds_of`. The features
    that answer one AppKit or UIKit view (the input, the text input, the
    window's drawing) join it through the owner's hooks.
- **The input is a feature directory, `input/` (ADR-0151 §10).** Its model
  is what the platforms share: `assembly` (the pointer registry every backend
  assembles its contacts through, the decoder of native readings, a
  touchpad viewport's readings, which report to the crate-level `journal`; it names
  no platform file and forbids `unsafe`), `availability` (each backend's
  input capabilities table), `keys` (the Win32 virtual keys and the mouse
  buttons' codes, `MouseButtonCodes`, the `adapter` from `ui-events` key
  results that Android reads, and the one table of key locations, whose
  named rows give the number the DOM reports for each location and the
  codes that imply it, which every other host reads it from; a character no
  key typed is `CHARACTER_WITHOUT_A_KEY`), `regions` (a window's input
  regions projected to device pixels, rounded outward, and handed the OS only
  when the pixels, the scale or the display changed; every window that takes
  them, the headless one too, projects through it), `scroll` (the one wheel step: a
  platform's amounts in the unit it picks, each axis turned to FLUI's
  direction by whether it moves the offset or the content, an idle axis
  `+0.0` whichever zero the platform reported, a non-finite amount a step of zero
  inside a gesture, whose phase still arrives, and no step outside one;
  Win32's and Wayland's distances counted in steps of 1/120 detent are
  read by one `DetentSteps`) and `event_timestamp_ns` (public at the crate root).
  `input::physical_keys` is the one table of keys, a key's W3C `code` beside the
  number each system gives it, whose columns become arrays as the crate
  compiles; `input::keys::mapping` reads one table of locations through the Win32
  and AppKit columns and the DOM's
  number; `input::scroll::mapping` reads one table of turns through the
  Win32 registry, the Web's, Android's, AppKit's, X11's and Wayland's steps.
  `input::keys::repeat` is the repeat of a held key, which Wayland and UIKit leave to
  the client.
  Beside it, one file per platform, each pure
  half forbidding `unsafe`: `windows/` (`mod.rs`: `InputWindows`, the
  class's input hook, which keeps each window's `InputWindow` keyed by its
  identity; `raw.rs`, the messages decoded; `keys.rs`, the pure key tables;
  `direct_manipulation.rs`, the
  touchpad's DirectManipulation viewport, one OS object, with its pure
  `manipulation` decoder), `apple/` (the pure `keys`, `force`, `tablet`,
  `resting`, `title_bar`, `ios_keys`, `indirect`, `samples` and `wheel`; `macos`,
  `ViewInputs`, the input of one content view, with its `events` and `keyboard`, the
  arrangement of the keys an event came from; `ios`,
  `TouchInputState`, the touches of one view), `android.rs`
  (the pure `keys`, `motion` and `scroll`; `AndroidInput`), `web.rs` (the
  pure `keys`, `wheel` and `pinch`; `events`, `WebInput`),
  `linux/` (the Wayland and X11 hosts' input) and `headless.rs` (`AttachedDevices`, the devices a test attaches). A loop
  holds its input through a hook (`InputWindows` in the window class,
  `ActivityInput`, `HostInput`, `LoopInput`, `SimulatedDevices`), and the
  table's input position names the loop
  (`type Input = <Os>Loop`), whose `host::Input` (the keyboard layout and its
  change) the input file implements. The modules the tables in `tests/` decode
  with are public and hidden from the documentation (`assembly`,
  `availability`, `keys`, `physical_keys`, `windows::keys`, `apple::keys`, `android::keys`,
  `web::keys`,
  `windows::direct_manipulation::manipulation`): the native recordings
  replay through the registry, and the allocation count of
  `pointer_assembly_allocates_nothing_per_event` needs a binary of its own,
  whose global allocator counts every allocation, so neither can reach a
  `pub(crate)` module; the other pure halves (`android::motion`,
  `web::pinch`, `web::wheel`) are `pub(crate)` and tested beside them.
- **The platform calls a handler at one point, with no lock or borrow held
  (ADR-0151 §10).** `owner::call_point::call` takes the handler out of its
  `HandlerSlot` (the application's handler in `AppDelivery`, a window's handler
  in `WindowDelivery`, the keyboard layout callback in the
  `owner::layout_callback::LayoutCallback` every loop keeps, the owner-turn
  callback in its `OwnerTurnSlot`, a UIKit scene's consumer in a field of its
  state) under the slot's own borrow, releases it, runs the handler in
  a panic boundary and puts it back unless one was installed meanwhile: the
  newer one stays and the one that ran is retired once the lock is released. A
  slot can refuse the handler back (a window that cleared, a loop that stopped
  accepting work). The application's and a window's handler are `Rc`s called
  as a clone, so they stay installed while a method runs and may be called
  again from inside it. `install` replaces a handler and `retire` drops any
  other user-owned value the same way, so a capture's destructor may call the
  platform. A handler's panic is the call's `Failure`: the caller resumes it
  where a Rust frame waits (headless, a window's FIFO, a Linux turn) or
  contains it where the operating system called and has an answer (Win32's
  session end, AppKit, UIKit); a handler displaced during a failed call is dropped,
  contained, its panic discarded (ADR-0281). `AppDelivery` and
  `WindowDelivery` call only through it. Tests: `owner::call_point::tests`;
  the public-API tables in `tests/handler_reentry.rs` (headless and Win32, each case on a
  worker thread so that a regression fails as a deadlock
  instead of hanging) and
  `web_session_end_handler_reenters_the_platform`. Android and the Apple hosts
  run the same call point and are type-checked only.
- **A turn deadline is a promise of an owner turn, window or not (ADR-0343
  §1).** The application's handler answers two deadlines, each armed and
  taken with `owner::wake_deadline::WakeDeadline`. `wake_deadline` is work a
  frame serves: at it a loop asks its windows for frames, and the instant is
  delivered again only after a frame ran. `turn_deadline` is work no frame
  serves (a bounded wait, a held write): at it the loop gives the owner one
  turn through `OwnerSignal::wake`, with or without a window open, and asks no
  window for a frame. Every loop arms and takes it with
  `owner::wake_deadline::TurnDeadline`: a turn delivered for the deadline
  serves every deadline not later than that turn's own time, and an answer not
  later than the last time served is not armed again, so no answer spins a
  loop; work ready now asks for a turn through the signal instead of answering
  a past instant, and work to run behind the input answers one instant planned
  after the last turn (ADR-0541 §3). Every host asks it after every owner turn: the Win32 loop
  and its modal loops and the X11, Wayland and Android loops before each wait;
  AppKit, UIKit and the web after each turn, once the handler bootstrapped and
  where a window's request for a frame brings no turn, through one timer of the main
  queue or the page (`wake_deadline::TurnTimer`), which asks again as it fires; the headless
  host when a test
  drives `HeadlessOwnerTurns::drive_at(now)`. A handler that moves the deadline
  outside an owner turn asks for one. `a_turn_deadline_gives_the_owner_a_turn_with_no_window`
  (the `app_handler` table on Win32, `x11_window`, `wayland_window`),
  `a_turn_deadline_asks_no_window_for_a_frame`, `a_past_turn_deadline_gives_one_turn`,
  `a_past_turn_deadline_does_not_spin_the_win32_loop` and
  `a_due_turn_deadline_wakes_the_owner_from_a_modal_loop` hold it.
- **A window states when the user places or resizes it (ADR-0343 §2,
  ADR-0354 §4).** Each host fills `ReportedFacts::interaction` on the report
  that carries a change: Win32 `UserPlacing` inside its size-move loop and
  while the default procedure carries out an `SC_MAXIMIZE`, `SC_MINIMIZE` or
  `SC_RESTORE` the user worked, `UserResizing` from the loop's first
  `WM_SIZING`, and publishes `None` when either ends; a system command the
  window sends itself for an application's command is marked by its sender
  (`WindowContext::in_app_command`) and is not the user's. AppKit states
  `UserResizing` between `windowWillStartLiveResize:` and
  `windowDidEndLiveResize:`, Wayland while a configure carries `resizing`. The
  headless host states what `HeadlessHostWindow::simulate_interaction` said;
  every other host `Unknown` ([gaps](../../docs/gaps.md#only-win32-says-when-the-user-places-a-window-and-not-for-every-placement)).
- **A grab is the desktop's, so it ends with the focus (ADR-0354 §2).** Each
  host takes `CursorGrab::Confined`/`Locked` only for a window with the
  keyboard focus and lets it go on focus loss, hide and close, before it
  publishes: Win32's `ClipCursor` is the desktop's and outlives a window that
  forgets it, so `WindowContext::release_pointer` runs when the window loses the keyboard
  (`standing::Standing`) and as it closes. A locked pointer is not shown, its moves are dropped, and its
  motion is built by `ContactRegistry::raw_motion` from the backend's mouse
  contact (Win32 `WM_INPUT`, X11 `XI_RawMotion`, Wayland
  `zwp_relative_pointer_v1`, AppKit's deltas, the web's `movementX/Y`).
- **The application's handler is passed to `run` (ADR-0254 §4).**
  `AppHandler` (in `platform.rs`) has one method per obligation:
  `ready(OwnerPlatform)`, `quit_requested`, `quit_asked`, `reopen`, `opened`,
  `refused_links`, `session_end`,
  `host_notice`, `exit_policy`, `wake_deadline` and `turn_deadline`, each
  borrowing the owner capability. Every loop keeps one `owner::app_delivery::AppDelivery`
  (`!Send + !Sync`), which its sources report to on the owner thread from construction on: `run` binds the handler on the
  owner thread in a `RefCell`, with the platform and the owner hooks held
  weakly (the platform owns the loop that owns the delivery), and each call
  mints the capability it borrows. A report (quit, reopen, notice) goes
  through one FIFO: accepted before the handler is bound, between the bind and
  the call of `ready` (the bind holds the queue for it), or while `ready` or
  another method runs, it waits and is delivered in
  order on the owner thread; the quit is heard once per run. A question (session
  end, quit, exit policy, wake deadline) is asked at once, re-entrantly if need be,
  and a report it raises is delivered right after its answer; the answer is
  kept beside the panic of a report delivered after it (`QuestionOutcome`), and that
  panic takes the path the same report's takes delivered alone, whether or
  not an answer came: an OS caller keeps the answer and logs the panic (a
  blocked session end stays blocked), a caller with a Rust frame gets the
  panic, and nothing is parked. With no handler bound the host answers
  it itself (proceed, its own exit default, no deadline), and so it does for
  an exit the handler leaves to it (`ExitAnswer::HostDecides`): the desktop
  hosts end the loop, the headless platform keeps running. An exit policy
  that panics is terminal (ADR-0258 §2), decided once, in
  `AppDelivery::exit_policy`, for every host: the host's default answers so
  the teardown can proceed, the panic is parked as the run's first failure,
  and the policy is not asked again, so one that panics on every call neither
  spins nor floods. Each loop only carries it out: the Win32, X11, Wayland
  and AppKit loops run their loop under a `FirstPanic` and resume it out of
  `run` once the quit is delivered and the handler released, ahead of any
  panic the loop raised after it (`AppDelivery::resume_after_run`), where a
  Rust frame waits
  even though the question was asked inside a window procedure; the headless
  platform resumes it into the call that asked (a window's close, the
  reevaluation's `drive`) or into its quit; a loop that never returns to a
  Rust frame (UIKit, the web page, the Android Activity) never asks the exit
  policy, so nothing parks there (ADR-0258 §3: iOS logs what reaches
  `applicationWillTerminate:`, which `QuestionOutcome::or_contain` does at once). A
  panicking method is contained, the tail behind
  it still delivered, the first panic returned. The loop releases the handler
  when its run ends; a release made while a delivery runs (the web page and the
  Android Activity end from inside a method) waits for that delivery, so the
  quit it queued is heard first, and one made before `ready` was called
  releases at once. The released handler is dropped contained, never left in
  the owner thread's table to be dropped when the thread exits. The handlers
  tests run a platform with are `testing::app` (the `testing` feature). The
  lifecycle position keeps only the release of a held session end and the
  activation; the keyboard layout callback belongs to the input position
  (`host::Input`, sealed: nothing outside the crate calls it, ADR-0151 §9): one
  `LayoutCallback` per loop, where a registration
  replaces the callback before it on every host, and a callback's panic is
  its turn's failure (below). Tests: `owner::app_delivery::tests`,
  `owner::layout_callback::tests`, the row "a layout callback registered twice
  is replaced" of `tests/handler_reentry.rs`,
  `tests/app_handler.rs` and the application
  tests of `tests/handler_reentry.rs`.
- **A quit the user asks for is the application's to decide; a phone holds
  its background for its writes (ADR-0350).** AppKit cancels
  `applicationShouldTerminate:` for a quit outside a session end and asks
  `AppHandler::quit_asked` in a task of its own on the owner lane: `Quit`
  stops the loop in order, `KeepRunning` leaves every window and its handler
  as they were. A handler that panics answers `KeepRunning`
  (`AppDelivery::quit_asked`), no handler `Quit`. The headless host asks when
  a test reports one (`HeadlessHostEvents::quit`); Win32, X11 and Wayland
  hear no application-wide quit. iOS and Android report
  `SessionEndSupport::Background`: `Ending` once per trip to the background,
  whose `Block` iOS holds as a UIKit background task, ended exactly once on
  release, expiry or the scene's return (`owner::background`), and
  Android needs no task for. Tests: the row "a quit the user asks for is the
  handler's to decide" of `tests/app_handler.rs`,
  `owner::background` tests.
- **The OS enters the crate through one boundary (ADR-0151 §16).** An entry is
  code the operating system calls, or a library from inside its own entry: a
  function with a foreign ABI (a window procedure, an enumeration callback, a
  JNI native, an NDK callback), a
  `define_class!` method, a method of a windows-rs `I…_Impl` (a COM vtable
  entry), an AccessKit handler, and a closure handed to the OS (an `RcBlock` or
  `StackBlock`, a WinRT delegate, a GCD work item: any closure literal given to
  a function of an OS binding crate). Its body is a constant (a literal or a
  path: no code runs), one call of `owner::panic_boundary::os_entry(entry,
  args, after_panic, body)`, or one call of an adapter whose body is that call:
  a free function of the same file not shadowed by an import, or a method
  called as `Type::name` or `Self::name` (`com_method`, `com_hresult` and
  `TsfStore::document_method` for COM, `jni_native`, `Self::scene_event` for
  UIKit scenes). Out of an `extern "C"` frame a panic would abort the process
  unannounced, out of an `extern "C-unwind"` one unwind through AppKit's or
  libdispatch's frames; `os_entry` logs it with its text, under the entry's
  name and with `args` (what the OS called with, `Copy + Debug`: a message
  and its window, the delegate), contains the log, discards the payload (ADR-0281 §2), then
  answers what `AfterPanic` says: `Answer(fn(A) -> R)`, a failure the OS
  understands made from the arguments only after a panic and capturing
  nothing (a broadcast receiver grants a session-end query it could not
  answer; `applicationShouldTerminate:` lets a session end go on and cancels
  any other quit); or `Abort`, where the state behind the entry may be torn
  (FLUI's window procedure, the cloak hook, a UIKit configuration or init).
  An answer that panics too ends the process.
  Steps inside an entry are contained apart, each logged with its text
  (`contain_os_entry` for a broadcast subscriber or an owner-window hook,
  `contain_owner_callback` elsewhere): a TSF method that poisons its document
  keeps its services' entry depth as a guard, so a panic past the poisoning
  cannot leave host operations queued forever, and a view's `dealloc` still
  runs the super `dealloc` after its context's teardown failed. The `dealloc`
  objc2 generates for a `define_class!` class has no body in the crate: it
  destroys the class's ivars in place on the last release, whoever makes it
  (a UIKit view outlives its window in the view hierarchy and in the
  autorelease pool each native callback pins it in, and owns its touches
  alone). So every class declares its ivars as
  `owner::panic_boundary::ContainedIvars<…>`, whose destructor is one call of
  `os_entry`: what a view or a delegate owns is destroyed inside the
  boundary, a destructor's panic is logged, and the super `dealloc` still
  runs. Each class's `#[ivars = …]` is that type and a class's own `Drop`
  follows the entry rule. A GCD work
  item's body is a `move` closure, so its captures drop inside the boundary; a
  block's or delegate's captures live as long as the OS keeps it and are
  values whose destructor runs no user code. Every OS entry is a constant or
  one call of `os_entry`. `wasm_bindgen` closures are
  out of that rule because wasm32 aborts on panic,
  android-activity's procedures contain their own, and `flui-hot-reload`'s
  plugin ABI is outside this crate. Tests: `flui-foundation`'s `os_boundary`
  module (the first failure is logged before the answer, with the entry's
  arguments; a panicking log stays inside;
  `contained_ivars_keep_a_destructors_panic_inside_the_boundary`),
  `owner::panic_boundary::tests` (a contained step is logged with its text),
  `a_failing_subscriber_is_logged_and_a_session_end_still_granted`,
  `a_panicking_listener_stays_inside_its_handler` (AccessKit, Windows and
  Linux), the TSF row `a_tsf_call_failing_past_its_poisoning_leaves_no_depth`
  and, on macOS, `a_tick_whose_hook_panics_leaves_no_tick_queued`,
  `a_tick_whose_hook_rearms_then_panics_keeps_the_newer_tick` and
  `a_session_end_is_under_way_from_its_announcement_to_its_answer`.
- **`Platform` and `HostWindow` are sealed (ADR-0151 §5).** Each has a private
  supertrait: `Platform`'s is implemented for `HostPlatform<H>` alone,
  `HostWindow`'s for every type that implements the crate-private
  `CoreHostWindow`, which each host's window implements beside its
  `HostWindow`. An outside implementation does not compile, and the error
  names the seal (`tests/ui/platform_and_host_window_are_sealed.rs`). The
  window seal goes through one generic implementation so that the error lists
  the same implementations on every target and feature set. `PlatformWindow`
  stays open for test doubles.
- **A window leaves a backend as an `Rc<dyn HostWindow>`, and stays on its
  owner thread (ADR-0254 §5).** `HostWindow: PlatformWindow` adds the one
  AccessKit-speaking accessor, `accessibility()`. `Platform::open_window` and
  `WindowOpen::Ready` return it; a deferred open (`PendingWindow`) resolves to
  an `OpenedWindow`, whose owner-scoped identity any thread may hold and which
  `OwnerPlatform::opened_window` resolves back to its live `Rc<dyn HostWindow>`
  on the owning platform's thread while open. Every backend window implements it next to its
  `PlatformWindow` impl, and its accessibility bridge is fixed when the window
  is built, so a runner may read it once. Neither `dyn PlatformWindow` nor
  `dyn HostWindow` is `Send` or `Sync`; what other threads hold of a window
  is `Send + Sync` and does not keep the window open:
  - its `SurfaceTarget` (`surface_target()`), from which the renderer takes
    the raw window and display handles. It answers `Unavailable` once the
    window's `Retirement` started (`WindowDelivery::clear`, where every host
    retires its native window) and, per host, when Win32's identity probe no
    longer finds the window behind its handle, on any thread but the main
    one for AppKit and UIKit, on any thread but the looper for Android, or
    when the Android activity has no native window. A target keeps alive
    what its handle names, so a handle it gave out never dangles:
    the Apple targets a retained reference
    to the content view (`MainRetainedView`, taken and released on the main
    thread, a drop elsewhere posts the release there), Android's a counted
    `NativeWindow`, the Wayland target an `Arc` of the window's `wl_surface`
    (destroyed when the last holder drops) and a clone of the connection. Its
    `pre_present_notify` arms the Wayland frame callback on the
    native Wayland host, and returns at once elsewhere. It is also where a
    presentation report starts, and every report names the frame the present
    it describes carried (ADR-0347): the native Wayland target asks
    `wp_presentation` for a feedback per present of a frame, numbered, the
    frame kept by the number (`presented::CommitFeedbacks`): a feedback binds
    to the surface's next commit whichever present makes it, so it counts as
    committed once a frame callback armed with its present or later fired,
    and the next present forgets the unconfirmed ones; its `presented` event
    the window rebases from the compositor's clock (`clock_id`) onto the event
    clock. The Win32 target rebases the DXGI frame statistics the renderer
    read (`SwapChainStatistics::Dxgi`) from the performance counter, measuring
    the refresh period between two reports (`frame_timing::PresentTracker`:
    a read naming the present or refresh already reported is no report,
    `DxgiShown::Disjoint` forgets the last refresh, and each present's frame
    is kept by its DXGI number until the statistics name it or a later one
    shown, per surface generation, since a present number is a swap chain's
    and a replaced surface, or a new chain of the same one, numbers from the
    start again). The X11 window
    selects its own Present events (`present_events::PresentEvents`): the
    server completes each present by the number the GPU driver gave it, which
    is its place in its swap chain, the count the renderer hands over
    (`SwapChainStatistics::Presents`). `presented::PresentsInFlight` keeps each
    present's frame by that number, and a completion is of the oldest one: the
    server takes a window's presents in order, and completes one another
    replaced as that one arrives, so a skipped present ends itself alone. A
    completion with a number no present has had shows that the driver counts its
    own way, and the window then hears no more of it. A present taken while the
    window is unmapped puts nothing on the screen and is not reported. The time
    comes on `CLOCK_MONOTONIC` and is held between the hand-over and the
    reading; no refresh period comes with it, since the server's refresh
    counter counts presents under Xwayland. Under a compositing manager
    the refresh is the one the frame was copied into the window's picture at, so
    the capability is `Emulated`. Every other reporting
    host forgets what it kept of a surface at a present of another surface
    generation; the X11 window keeps those presents, which complete before the
    new surface's, and their reports are refused by the generation they name.
    The AppKit window reports from its view's backing layer, not the target:
    `owner::apple::metal_layer::FluiMetalLayer` (from `makeBackingLayer`)
    is the `CAMetalLayer` wgpu takes as the view's root layer and gets every
    drawable from, and its `nextDrawable` adds a presented handler to each,
    which Metal calls on a thread of its own with the drawable's
    `presentedTime`, rebased from `CACurrentMediaTime` onto the event clock,
    with the refresh of the window's display; the handler names the frame the
    target's `pre_present_notify` wrote into the slot `nextDrawable` armed for
    that drawable. The headless window keeps each present's frame until its
    simulated window system shows or discards it.
    Each reports into the window's
    `frame_timing::PresentationReports`, which the `WindowDelivery` keeps and
    `dispatch_frame` empties into the next frame request
    (`FrameRequest::presented`): the newest report wins; a report of a frame
    of another presentation than the window's newest present carried is
    dropped, and so is one of a frame no newer than one kept or carried, or
    shown before it. A stamp ahead of the event clock's
    reading when the report arrives (a rebase's error, a compositor that
    adds its display's latency) is carried with its stamp while it lies
    within `REPORT_LEAD`: the stamp is the phase of the refresh grid the
    frame clock plans on, and a report held back until the clock reached it
    would be replaced by the next one, so a host whose every stamp leads
    would report nothing while it presents. A stamp further ahead is no time
    of a frame, and the report is dropped: kept, a rebase saturated at the
    timeline's end would silence the window for good. Every host's reports
    pass there, and no host judges a stamp's lead itself: the Win32 window
    hands on the swap chain's stamp and its counter reading as they are. The headless window reports the presents a test has its
    simulated window system show (`HeadlessHostWindow::simulate_presented`,
    `simulate_discarded`). The web's window answers
    `NotOnThisPlatform` (a browser names the frame's start, never its showing),
    an X11 window `NotOnThisDevice` until a window of the platform reported a
    frame (`WindowManagerSupport::names_presents`),
    and UIKit and the Activity
    `NotYetOnThisHost` (`window::capabilities::PRESENTATION`: a UIKit view
    backed by its own `CAMetalLayer` showed nothing on the iOS Simulator, and
    Android's swap chain that knows is wgpu's). Only the web target and
    `MainRetainedView` carry an `unsafe impl Send`/`Sync`, whose SAFETY
    names the invariant;
  - its `RedrawRequester` (`redraw_requester()`), how a waker, a signal
    written on a worker or an accessibility adapter's thread asks for a
    frame: Win32 and Android ask the window system directly, AppKit
    hops to the owner lane, the headless host waits for an owner turn, UIKit
    and the web serve every frame from their display links.
  A host table of open windows (the Win32 `WindowSet`, the AppKit registry, the
  Wayland table and the X11 table) is `Rc`/`RefCell` state of the owner thread
  (ADR-0327 §5); on AppKit a cross-thread callback holds a `MainWeakWindow`
  over `NativeOwner<Weak<MacOSWindow>>`, which only the main thread dereferences.
- **A window publishes a state snapshot and takes commands (ADR-0237).** There
  is one window trait. `PlatformWindow::state` returns an immutable
  `WindowState` with a revision, and `apply` takes an `AdmittedCommand`
  (ADR-0254 §2); the snapshot's `capabilities` say which commands the window
  honours, each as a `WindowCapability`: `WindowCommand::admit` refuses with
  `Unsupported` exactly when the matching capability is `Absent`, for the
  reason it holds, `Emulated` marks what the host builds itself (the Win32
  borderless fullscreen, the Web's close, which retires the canvas), and the
  capabilities of each backend are what its `apply` carries out today: every
  host starts from `WindowCapabilities::NONE` and names what its window has,
  so a capability the contract gains is absent on a host until that host
  carries it out (`an_x11_window_has_the_capabilities_it_names` writes one
  host's whole set out). Every host's `apply`
  opens the token against the capabilities of its last published snapshot
  (`WindowStateCell::published_capabilities`), never a constant of its own, so
  a capability change the snapshot published (the headless `simulate_capabilities`) answers
  `ApplyError::Superseded`. `WindowStateCell::open` publishes the window's
  first capabilities (`WindowCapabilities::publish`, ADR-0341: the contract's
  publication, never reissued), so a token admitted for another window opens
  nothing on this one, and capabilities built by hand or edited admit nothing. A
  cell publishes the snapshot that takes the last revision with its capabilities
  withdrawn and freezes there, so no revision names two snapshots; a window opened with no publication
  left opens with withdrawn capabilities (`WindowCapabilities::withdraw`, from the cell's
  `PublicationMint`), so a
  window takes no command it may have lost
  (`the_snapshot_that_takes_the_last_revision_withdraws_the_capabilities`,
  `a_window_opened_with_no_publication_left_publishes_on_withdrawn`). The
  conformance check `a_command_admitted_before_a_revision_is_superseded`
  holds a host to it where its fixture can revise capabilities. A command no
  host arm carries out, the Android and UIKit windows' included, answers
  `ApplyError::Platform` (`window::state::not_carried_out`), never `Ok`, and
  a Win32 position beyond its device range is `PlatformFailure::OutOfRange`:
  admission held it finite, the range is the window system's. A size past the
  largest surface is not refused: the Win32, X11 and headless hosts clamp it by
  the one extent rule (`window::state::device_extent`), as ADR-0254 lets a command
  "take effect or be clamped, as the next snapshot shows" (AppKit does not yet,
  `docs/gaps.md`).
  Showing, activating and closing are commands like the others
  (`Show`, `Activate`, `Close`); there is no method twin. The snapshot
  describes what the OS reported, not what a command asked for, and holds
  every fact of the window (ADR-0254 §1): the drawable `WindowMetrics` (a
  report that is not a drawable area keeps the last), appearance, display,
  safe area, execution state, focus, activation, visibility, hover and the
  capabilities.
- **The snapshot is the one source of a window fact.** No getter and no
  per-fact callback exists beside it: a consumer reads `state()` and hears
  the handler's `state_changed`, and one that needs to know which fact changed compares
  the snapshot with the last one it saw (`flui-app`'s
  `RuntimeEvent::of_state_change`). Whether a window is seen is
  `WindowState::is_seen`: shown, not minimized and not occluded. Each host sets a
  `StatePublisher` on the window's `WindowDelivery` when the window opens
  (`publish_through_owner`, over an owner-thread weak reference to the window). The publisher
  reads the window again and answers `Publication` (changed, unchanged,
  held) without announcing anything; `publish_state` runs it and
  raises the handler's `state_changed` when the revision grew, so each fact the OS
  reports is one revision and one notification. This happens in the OS
  callback that reported the fact (each `WM_SIZING` of a Win32 live resize
  inside its modal loop). While a window holds its publishing back (Win32
  through a DPI change or a fullscreen switch), the change publishes and
  announces once, when the hold ends, so a callback reads the finished new
  state. A `StateChanged` queued inside a callback that panics is still
  delivered: its revision is already published. The Win32 publisher reads
  only a context whose `WindowIdentity` is its window's, so a recycled
  handle publishes nothing of another window; every fact comes from the
  window procedure on the owner thread, and a read the context refuses
  leaves the snapshot stale for the owner's next read. A fact another
  feature reports reaches the snapshot the same way: the hover is what the
  last `WindowDelivery::report_hover` said, whether Win32 or web input,
  AppKit's tracking area reported it. An
  observation committed at its delivery point (the Web's focus and
  visibility) is published right after its commit. The facts beyond
  geometry (metrics, appearance, safe area, execution, hover, activation,
  capabilities) are one value, `window::state::ReportedFacts`, that every
  host builds. On Win32 activation is `WM_ACTIVATE` (a window whose child
  window has the keyboard is active and not focused) and focus `WM_SETFOCUS`,
  and both are facts of the thread: a window that opens behind another
  application's has them at once, and when the user brings it forward it is
  told `WM_NCACTIVATE` alone. `standing::Standing` takes each of the three
  with `GetForegroundWindow` beside it, so the window is active and focused
  only in front, and the snapshot, a pointer grab, what is held in the window and the UI Automation tree
  all read that one standing
  (`a_window_that_opens_behind_another_has_the_keyboard_once_in_front`,
  `a_change_of_the_keyboard_is_heard_whichever_message_tells`). A
  Win32 window asks for the foreground in one place (`request_foreground`),
  which Windows grants only to the process the user works with or one it handed the right
  (`AllowSetForegroundWindow`); `Activate` refused it flashes the taskbar
  button until the window is in front, as `RequestAttention` does by itself
  (`window::windows::attention`), and never forces the foreground, and opening a
  link, file or folder hands the right only to the handler process the shell
  started, by its id (`ShellExecuteExW`, `foreground_recipient`): a handler
  already running gets nothing and comes forward under the OS's own rules,
  as no process is ever handed the right to take the foreground from any
  other (`ASFW_ANY`). An AppKit window's `Activate` of an application
  behind another asks AppKit cooperatively (`window::apple::activation`),
  and for refused ones the application owes at most one request for attention
  at a time (`PendingAttention`, shared by every window of the platform),
  presented by the first refused `Activate`'s follow-up for every window that
  asked since. It is owed until that follow-up makes it while the application
  is still behind, a window takes the keyboard (`handle_focus_gained`), or the
  last window that asked is put away (`Hide`, `windowWillMiniaturize:`,
  `handle_close`, `RequestAttention(None)`, each taking back only its own
  claim), which also cancels the request that was made. What a window asks
  itself (`RequestAttention`) is a request of its own beside it
  (`macos::attention::DockRequest`), cancelled as that window takes it back,
  hides or closes. AppKit reports a
  window's activation as its key window, and the other hosts have no notion
  apart from focus (the canvas focus, the scene and the Activity), so their
  activation is their focus. `window_facts_arrive_only_in_the_snapshot` pins one revision and
  one notification per fact; `flui-platform`'s
  `tests/compile_fail/a_window_fact_is_read_from_the_snapshot.rs` pins that the getters are gone.
  Every backend keeps its last snapshot in a `window::state::WindowStateCell`
  (built like `DisplaySource`): an OS event marks the cell stale, the next read
  samples the OS with no lock held, and a sample equal to the published one
  keeps the revision. A host hands the cell a `Sample`: the facts it read and
  its geometry as a `Result`. What a refused geometry keeps and what the read
  still publishes is the contract's rule, stated in `flui-platform`'s
  ARCHITECTURE.md ("A snapshot holds no number that is not a window's"); the
  cell applies it at a window's opening and after, says the refusal once per
  run of them in the window's turn, and reads again at the next invalidation
  (`a_refused_geometry_keeps_the_published_one_and_publishes_the_other_facts`;
  the conformance check `a_report_that_describes_no_window_publishes_nothing`
  where a fixture can make its window system report one). The Win32 window keeps a DPI whose
  ratio is in range (`WindowScale`), and a `WM_DPICHANGED` naming another changes
  nothing. The handler's `state_changed` is raised after the publish, outside
  the cell, only when the revision grew, and by one of two routes. A change
  the window system reported is announced from the host's own callback
  (`publish_state`, `dispatch_state_changed`). A revision that a read
  published (`PlatformWindow::state` finding the cell stale: after a system
  wake, or on UIKit, which rereads on every call) is queued with
  `WindowDelivery::state_changed_after_read` and delivered at the owner's
  next turn, which every host asks its loop for (a bare `HeadlessPlatform`
  with no owner loop delivers it ahead of the window's next delivery, as
  `docs/gaps.md` records): the reader may hold a borrow
  the handler takes again, and the handler never runs from inside a read
  (`a_revision_a_read_published_is_announced_at_the_owners_turn`). The
  headless window's read changes nothing either: a snapshot its simulated
  window system reported (`simulate_state`) stays the one read until a
  simulation or a command changes the model. Win32 and AppKit refresh from their
  window messages and delegate callbacks, the
  Web from the layout, focus and visibility observers and on each owner
  wake, which is how a screen change reaches it; the headless window
  keeps a model that stands in for the OS (`HeadlessWindowPolicy` makes it clamp a size
  or decline a maximize) and publishes after each command or `simulate_*`
  call. The iOS window rereads its metrics and lifecycle on each `state` call
  and publishes from its view's metric updates and each lifecycle step.
- **The macOS window is reached on its owner thread only, by type.**
  `MacOSWindow` is neither `Send` nor `Sync`, so every window method and
  extension command runs on the thread that holds the window, the AppKit main
  thread, and messages AppKit directly. What leaves the thread is the window's
  `MacOSRedraw`, which queues a redraw on the owner lane
  (`exec_async_on_owner`) when asked from another thread, and its
  `MacOSSurface`, which hands out the content view's pointer while the window
  is open and never messages it (raw-window-metal checks that the Metal layer
  is made on the main thread).
- **The native Wayland host waits on two descriptors and nothing else**
  (`owner::linux::wayland`, the rule of ADR-0249). The owner thread blocks in
  `poll` on the compositor's socket (libwayland's `prepare_read`, so a GPU
  driver reading the same display on its own thread is never starved) and an
  `eventfd` every other producer writes: the owner signal and a redraw asked
  for on another thread. A turn dispatches what the compositor sent (the
  dispatch of a window's objects only records), then lets each window settle
  with no lock of the loop held (take up a configure, publish
  the snapshot, ask about a close, deliver a frame that is due), then drives
  the owner turn and asks the exit policy when the last window closed. A wake
  deadline that came due is offered to the windows as frame requests once and
  armed again only after a frame ran (`owner::wake_deadline::WakeDeadline`,
  the X11 and Win32 loops' rule), so a window that declines its frames, or one
  the compositor does not draw, leaves the loop idle. The loop wakes for a
  wake deadline no sooner than a window can take a frame (`owner::frame_hold::FrameHold`,
  `frame_hold::deadline_wake`): not before a frame callback out is answered or given
  up, and not by time while the compositor alone can release every window
  (unconfigured or suspended), so a deadline that moves on each answer polls
  no window
  (`wayland_scripted::a_moving_wake_deadline_polls_no_window_the_compositor_never_draws`);
  a loop that no longer
  accepts work asks for no deadline. A turn whose dispatch recorded events
  ends before it would block, so they are applied first, and a flush the socket cut short makes the
  wait watch the socket for writing (`wait::before_poll`). A frame callback a
  skipped present never committed is given up after `frame_hold::HOLD_GRACE`, so
  a window the compositor does not draw is asked for one frame per grace and
  no turn waits on it
  (`wayland_scripted::a_window_the_compositor_never_draws_keeps_the_loop_turning`);
  its renderer presents without waiting on the compositor either (ADR-0356).
  A connection the compositor closes, while a window opens or after, fails
  the open or ends the loop with `PlatformError::EventLoop`
  (`wayland_scripted::a_compositor_that_hangs_up_while_a_window_opens_fails_the_open`,
  `a_compositor_that_hangs_up_on_a_frame_ends_the_loop_with_an_error`).
  The loop belongs to the thread that made it: its event queue, window table
  and the outputs the compositor announces are `Rc`/`RefCell` state of that
  thread (ADR-0327 §5), while the objects' dispatch data stays `Send + Sync`,
  as `wayland-client` requires of it.
  The host and the display source connect to the one socket `WAYLAND_DISPLAY`
  names, read once: the host hands the display source the socket it connected
  to (`WaylandHost::displays`), so the outputs are its compositor's whatever
  the environment says later, and a test connects both to a compositor of its
  own (`WaylandPlatform::try_new_at`). An output removed with no `leave` stops
  holding a window three ways: the loop's live outputs, the window's entered
  list and the display source's snapshot
  (`wayland_scripted::an_output_removed_under_a_window_leaves_it_on_the_others`).
  The window (`window::linux::wayland`) sizes its surface
  through `wp_viewport`, so a buffer of any size is valid during a resize. A
  configure that only sizes the window is acknowledged when the frame laid out
  at its size starts, and that frame's present commits it; the first, one that
  changes the states and one of a window that draws nothing are acknowledged
  and committed at once. The frame that takes it up starts, as every frame,
  once the frame under way presented or the renderer or the app runner said
  it does not (`SurfaceTarget::frames_settled_notify`), for a second at
  most. With a viewport, one no frame takes up within 100 ms is committed
  without one; without a viewport it waits for its frame (`frame::ConfigureCommit`,
  `wayland_scripted::a_configure_takes_effect_with_the_frame_drawn_at_its_size`,
  `wayland_scripted::a_configure_waits_for_the_frame_on_its_way`,
  `wayland_scripted::a_frame_that_presents_nothing_holds_no_configure_back`).
  Of a burst the window takes up only the newest configure, whose size it
  takes, so a burst costs one acknowledgement per read of the socket or per
  frame, not one per configure (`wayland_scripted::a_configure_storm_settles_on_the_last_configure`:
  200 sent before the loop turns, at most four acknowledged, in order); its
  capabilities follow the
  compositor's `wm_capabilities` where it sends them (version 5); one that
  sends none (sway 1.9) is taken to offer every mode. A window tiled and in
  no mode takes the tiling's size, so `SetSize` is `NotOnThisDevice` while it
  is. A configure that leaves the size to a window still at the size it
  opened at holds that size within the compositor's `configure_bounds`
  (version 4), each axis on its own; a size asked for or taken since is not
  held to them (`configure::Bounds`,
  `wayland_scripted::a_window_opens_within_the_compositors_bounds`,
  `a_window_opens_within_the_compositors_bounds`). Its buffer is drawn at the
  compositor's fractional scale (`wp_fractional_scale_v1`), else the
  surface's preferred whole scale, else the largest of its outputs', and at
  scale 1 without a viewport: `scale::buffer_scale` is the one place that
  decides. Its frame is the compositor's answer through
  `xdg-decoration`, never the request; a configure after a request that names
  no mode answers it with the mode unchanged (wlroots sends no mode twice).
  Where the compositor offers none, or leaves the frame to the client, a
  window that wants a frame draws its own (`client_frame`, see "A Wayland
  window draws its own frame on subsurfaces, not through the engine" below);
  only a compositor that draws a frame although asked not to (sway frames
  every tiled window) makes `SetFrame` to the system frame or none `NotOnThisDevice`
  (`decoration`). A suspended window is
  occluded: it is given no frame and gives up no frame callback until the
  compositor shows it again, when the frame asked for meanwhile is delivered
  (`frame::Pacing`). A window the compositor does not draw without saying so
  answers no frame callback: each callback it gives up doubles the next one's
  grace from `HOLD_GRACE` to `MAX_HOLD_GRACE` on the one schedule
  of a surface that shows nothing (`flui_platform::Backoff`, ADR-0357), a
  deadline of the loop's wait, never a poll, and the first `done` ends the
  backoff; a `done` releases the callback out only when it answers that
  callback or a later one, and an older one gives it the first grace
  (`frame::Callbacks`, by ticket). Where the compositor offers `xdg-foreign` v2 the window
  exports itself for each portal request that names it
  (`PlatformWindow::portal_parent`, ADR-0365) and answers `wayland:<handle>` when the
  compositor's `handle` event comes; the answer holds the `zxdg_exported_v2`, whose drop
  destroys it and flushes the connection on whichever thread the request ended, so no handle
  names the window between requests. The window's close destroys every export a request still
  holds (`Exports::close`, before the role objects go), so none outlives its toplevel. A compositor with no exporter and a closed window answer no
  window; an X11 window answers `x11:<XID>` at once.
  Where the compositor offers `xdg-toplevel-icon` the window hands it its icon (`wayland::icon`):
  a buffer at each size the compositor's `icon_size` events named, or at an icon theme's sizes
  when it named none, for scale 1 and scale 2, all in one pool, and the icon object goes before
  its buffers, since the other order is the protocol's `no_buffer` error. The compositor applies
  it with the surface's next commit: the first frame's at open, one without a frame for
  `SetIcon` (`a_window_shows_its_icon_at_the_sizes_the_compositor_prefers`).
  A request for attention is an activation token that names no input: the compositor weighs an
  activation by the input its token names, and one without it marks the window and leaves the
  focus (`a_window_asks_for_attention_with_a_token_that_names_no_input`). The protocol takes no
  activation back, so `RequestAttention(None)` there drops a token not handed back yet, and a mark
  the compositor has made stays until the window is seen.
  A window keeps its screen on by an inhibitor on its surface where the compositor has
  `idle-inhibit`, else through the desktop's session ([below](#a-window-keeps-its-screen-on)).
  The window tells its AT-SPI bridge each change of the
  compositor's activation, which `UnixAccessibility::focus_changed` passes to
  the adapter (the X11 window already called it), and where its content is
  (`WindowAccessibility::bounds_changed`): the compositor tells a client
  nothing of its window's position, so the window is at the origin and its
  content below the title bar it draws itself (`scale::unplaced_bounds`),
  while the X11 window passes its frame's and its content's rectangles on the
  root each time a read of the server finds them changed. That read follows
  the events the server sends the window (`ConfigureNotify`, including the
  synthetic one ICCCM 4.1.5 has a window manager send when it moves a frame,
  `ReparentNotify`, `_NET_FRAME_EXTENTS`, the focus), so a manager that moves
  a frame without telling the client leaves the old position until the next
  such event ([gaps](../../docs/gaps.md)). The headless window passes its
  simulated rectangle, which `HeadlessWindowSystem::accessibility_bounds`
  reports. AT-SPI's screen
  coordinates of a node are the content's origin plus the node's place; the
  bridge reaches the adapter through `AtSpiAdapter`, the three calls it makes
  of `accesskit_unix::Adapter`. `Activate` is a request with an
  `xdg-activation` token (`activation`): the window asks for one naming the
  last user input (its seat, serial and surface, `UserInput`, kept by the
  loop in `LastInput`, which the windows read; no input records into it until
  the host binds its seats, so every token asks for attention) and hands
  it back once the compositor has shown the window (a frame callback came, or
  the surface entered an output), each token once and in order. The
  compositor decides: a token with no input behind it asks for the user's
  attention, so `activates` is `Emulated`, and `NotOnThisDevice` without
  `xdg_activation_v1`. The launcher's `XDG_ACTIVATION_TOKEN` is read once by
  the loop and given to the first window its table holds (`WindowTable::register`),
  so a window that failed to open leaves it; the variable stays set, as unsetting it
  races every thread reading the environment. `current_host` picks the native Wayland host
  for a Wayland session (`choose_linux_host`).
- **Linux host events reach the owner through an inbox, and a machine that
  waits for the application waits for delivery, not for receipt.** Two sources
  run beside the owner and never run application code: an async logind task
  (`lifecycle::linux::logind`) and a kernel-pressure thread
  (`lifecycle::linux::pressure`). Each posts a `HostEvent` to one `Inbox` and
  wakes the owner, which drains it in its next turn (`HostNoticeSource::take`).
  logind's sleep and shutdown carry a
  completion: the delay inhibitor is held until the owner has delivered the
  event (a panic in a subscriber drops the completion too) and is released
  after at most four seconds, inside logind's own `InhibitDelayMaxSec`.
  Shutdown on Linux is a notification: the answer to the session-end query is
  not read, because logind cannot be asked to wait for the user. The decisions
  (signal decoding, trigger requests) are pure rules beside their sources
  (`lifecycle::linux::logind::signals`, `lifecycle::linux::pressure::triggers`),
  and the X11 atoms to a window mode are the window feature's
  (`window::linux::x11::mode`), each checked on every host.
- **An OS version is compared only inside `version::gate` (ADR-0244).**
  Windows, iOS and Android each have one version type (`WindowsBuild`,
  `AppleVersion`, `AndroidApi`), each in a module of `version/gate.rs` built
  for its target and for tests and forbidding `unsafe`, read once when the
  platform is built and kept in it, with its number private; reading it is the
  one part that needs the system, under `cfg(<os>)` (`read_build`, the
  `RtlGetVersion` call behind `WindowsBuild::read`; `AppleVersion::read`; the
  Android level is read where the NDK is looked up, `owner::android::ndk`).
  What a version unlocks lives with the code that uses it: the virtual-mode
  display query's gate and its flags are the Windows display source's
  (`display::windows`). The floors are
  `version/floor.rs`, generated from `platform-support.toml` by `flui-cli`'s `platform_floor`
  test. An API newer than the floor is a marker type implementing
  `Gate`, whose doc says what the code does without it; `version.since::<F>()`
  returns a `Since<F>` proof or `None`, and the gated call takes the proof. A
  gate at or below the floor fails to compile, so raising a floor turns the
  gates it makes dead into errors, and an unreadable version unlocks nothing.
  Clippy refuses `objc2::available!` and `AndroidApp::sdk_version`. `version`
  is a base: it names no feature, in its tests too. Each
  module that declares markers checks them, at the version before `SINCE`, at
  `SINCE` and at an unknown version: `os_version_gate_table` the markers of
  `version::gate` and `ndk_gate_table` the NDK functions'
  (`owner::android::ndk`), through `version::gate::testing::row`, and
  `virtual_mode_gate_table` the display query's (`display::windows::sample`).
- **Every collection the peer fills is bounded.** A Wayland compositor and an
  X server are peers, not trusted parts of the process: what one of their
  events adds and only another of their events removes has a fixed cap, named
  as a constant with why its number was chosen, and the event past it is
  refused, delivered as a partial frame, or replaces what it supersedes —
  whichever is true to it — never held without end. The caps: open touches per
  device (`MAX_TOUCHES`, in the shared registry, so X11 and every backend too),
  a Wayland touch frame's steps and a tablet frame's button changes (delivered
  in parts), tablets and tablet tools per seat, seats, outputs, the keys a keyboard holds
  (in the shared `xkb::Keyboard`, which also refuses a key code outside its
  keymap), one queued keymap per seat, the X11 devices and valuators a
  query lists, and the X11 monitors the display source reads and the outputs
  it asks about (`x11_model::MAX_MONITORS`, `MAX_OUTPUTS`; of the server's
  modes it keeps those a CRTC runs:
  `a_list_without_end_is_read_as_far_as_its_cap`). A pointer frame's axes are
  fixed fields and bounded by their type. A Wayland window's scale is a `BufferScale`
  (`window::linux::wayland::scale`): whatever fractional, preferred or output
  scale the compositor names, the window's content and its own frame are
  drawn at no more than `BufferScale::MAX`, lowered further where a
  configure's size at that scale would pass `flui_platform::MAX_SURFACE_EXTENT` device
  pixels, the largest surface a renderer draws, so the window still
  draws at a size the renderer accepts; only a window with no viewport, at
  scale one, publishes no metrics past it
  (`a_window_publishes_what_a_surface_can_be`). A window's own frame follows
  the pointers of at most `user_input::MAX_SEATS` seats, the seats the input
  binds (each on its own, and a seat that goes is followed no more), and
  keeps one action asked for, which a later press replaces. It draws each of
  its five pieces at most once a turn, at the window's `BufferScale`, none
  wider or taller than
  `MAX_SURFACE_EXTENT`, so every window that publishes metrics has its frame
  (`a_window_that_publishes_metrics_draws_its_whole_frame`), and none of more
  than `MAX_PIXELS`, into at most `MAX_BUFFERS`
  buffers a piece: one the compositor released is drawn into again, and
  where it releases none the oldest is destroyed for the next
  (`a_hostile_scale_draws_no_gibibyte`,
  `a_compositor_that_releases_nothing_is_lent_a_bounded_set`,
  `each_seats_pointer_is_followed_on_its_own`). The registry keeps no list of
  the globals a compositor announces: a global is bound as it is announced,
  by the loop, the display watch or a feature, or not at all, and clippy
  refuses `wayland_client::globals::registry_queue_init`, which keeps them
  all. A seat's pointer grab is one entry while a button is held, and it and
  the last input go with a seat the compositor removes
  (`a_seat_that_goes_leaves_no_input_behind`), whose held keys are released
  (`a_seat_that_goes_releases_the_keys_it_held`). A drag session watches the
  one grab it started under (`user_input::Inputs::watch`): a release over its
  surface, its seat's removal in either order, or its pointer going (after
  a leave or not) ends the session as cancelled, since the compositor says
  nothing of a drag it ignored or one whose seat went
  (`a_watched_grab_ends_when_its_seat_goes`,
  `a_watched_grab_ends_when_its_pointer_goes`), and the window that started
  it closing ends it too; a seat that
  goes takes the move, resize or menu its press asked of a window's frame
  and leaves a close, minimize or maximize
  (`a_seat_that_goes_leaves_the_actions_that_name_no_seat`). The Wayland seats' queue of
  recorded events holds what one read of the socket dispatched, since the
  loop delivers it before it reads again; a keymap is queued as the
  compositor's file, and a newer one replaces the queued one and closes its
  file unread, so delivery reads one keymap of up to 8 MiB per seat. Each cap
  in the pure translation has a test that feeds 10 000 distinct events without
  the one that clears them and fails with the cap removed; the seat, output
  and tablet caps sit where a global, a tablet or a tool is bound, which only a
  compositor reaches.

  What the application asks of a peer is bounded the same way where the peer
  decides how long it takes. The reads of a selection another client owns
  share one read and its answer per offer, and at most
  `clipboard::linux::MAX_READERS` wait at once, a read past them refused as
  unavailable (`clipboard::linux::wayland::reads`,
  `reads_of_one_offer_share_one_answer`; the X11 host keeps the same
  constant). A `send` to the application's selection or drag takes a place
  among the transfer's writers before the application is asked for
  anything, so a client asking faster
  than it reads costs it nothing
  (`a_send_past_the_writers_asks_the_provider_nothing`).

  Every object a Wayland compositor can make the client hold is one of four
  kinds. **Destroyed on arrival:** a `zwp_tablet_pad_v2`
  (FLUI does not read it), and a pad's group, ring or strip the moment an event
  of its own or its parent's reaches it; a data offer or a primary selection
  offer an event brings to a device already let go of. **Capped:** outputs
  (64), seats (16), tablet tools per seat (16), tablets per seat (4; held,
  though FLUI reads none, since wlroots sends a tool's `proximity_in` only to a
  client holding the tablet it is on), and one of each manager a
  feature binds (the tablet, gestures and cursor-shape managers, the data
  device and primary selection managers, the text input manager; a second
  announcement is not bound); the loop's own globals are the first of each
  kind announced while it starts, and none after (`LoopGlobals`), and the
  seats' input draws its theme cursors with the loop's `wl_compositor` and
  `wl_shm`, binding neither again. **Replaced by the next:** the offers of a
  data device and of a primary selection device (`DeviceOffers`). A device
  introduces an offer before the event that says what it is, so it holds the
  one it introduced last, the selection's and a drag's: three at most. One
  introduced and named by no event is destroyed when the device introduces
  the next, a selection's or a drag's when the next of its kind replaces it,
  and all of them when the device goes
  (`a_device_holds_one_offer_no_event_named`). **Tied to a request of ours:**
  a seat's pointer, keyboard and touch, a pointer's pinch and cursor-shape
  device, a window's surfaces and frame callbacks, the buffers of its own
  frame (`MAX_BUFFERS` a piece, destroyed with the frame), an activation token
  (destroyed at its `done`), a presentation feedback (ended by its own
  `presented` or `discarded`), and the display watch's colour objects: an
  output's `wp_color_management_output_v1`, and one image description with
  its information at a time per output — a change announced while one is read
  is asked for once it is done or failed, and the description it replaces is
  destroyed (the information destroys itself at its `done`). The display
  watch, on its own connection, reads at most the outputs the loop binds. A
  data offer keeps at most 100 MIME types of at most 255 bytes each, each
  once, however often its owner repeats one.
- **Work per peer event is bounded.** What a compositor's or an X server's
  event costs is a constant, or linear in that event's own bytes; never in
  data the peer sent before (a keymap's size, a list's length), so a burst of
  small events cannot cost a burst of large reads. Where an event needs such
  data, it is read once when the data arrives and looked up after, or read at
  most twice a loop turn. The handlers:
  - a Wayland group change names its layout from where the keymap's text
    names it, found once when the keymap was taken (`KeymapSource::Compositor`'s
    `layouts`, ranges into the text rather than copies of it); a keymap is read
    and compiled once per seat per delivery, its file at most 8 MiB
    (`a_layout_switch_reads_no_keymap`, `layout_names_are_held_in_the_keymap_text`);
  - an X11 turn takes at most `MAX_TURN_EVENTS` events off the connection
    and leaves the rest for the turns after, with the frames, the owner turn
    and the deadlines between them (`a_turn_takes_a_bounded_number_of_events`);
    the wait finds an event the connection has already read before it
    sleeps, so the turn after a capped one runs at once
    (`a_flood_is_served_turn_after_turn_with_no_sleep_between`). What an
    event of the turn costs is in the handlers below. The events are off the
    connection, so whatever one of them runs and however it fails (a
    handler, a listener, a `tracing` subscriber that hears the loop report a
    request the server refused), `X11Loop::hear_all` has the rest heard, and
    the first failure goes on after the last
    (`a_failure_while_an_event_is_heard_leaves_the_rest_of_the_turn_heard`);
  - an X11 event that may change a window's snapshot (a configure, a map or
    unmap, a reparent, the visibility, the focus, a property of the window,
    the root's active window, a hover the input reports) marks the window and
    makes no request; a change of what the window manager supports (the
    root's `_NET_SUPPORTED` or `_NET_SUPPORTING_WM_CHECK`, a window manager's
    `MANAGER` message, the end of the window manager's own window) marks the
    support and every window. The support is read once if marked, by
    whoever asks for it first (a window's read, a command, an opening) or
    after the turn's events (three properties, the `WM_S<n>` selection's
    owner where no EWMH window manager answers, and one selection of events
    per window manager), and each marked window once after the turn's
    events (a batch of eight requests): a turn reads a window once however
    many events named it (`a_burst_of_state_events_reads_each_window_once`),
    so a stream of events leaves the frames their turns
    (`a_stream_of_events_leaves_the_frames_their_turns`), and a handler that
    runs in the turn that marked the support reads it new
    (`a_handler_in_the_turn_a_window_manager_dies_acts_without_it`). A
    command reads the mode it acts on first if the window is marked, and
    tells the handler of that read only at its end, once its own state is
    committed (`a_command_acts_on_the_window_as_it_is_now`,
    `a_window_minimized_as_it_hears_its_show_stays_minimized`);
  - the X11 motions of one pointer over one window with nothing between them
    are heard as one (`owner::linux::x11::Heard`, a slice of the turn's
    events; `one_pointers_motions` alone says which belong together): the
    drag, the windows' chrome and the text input hear its last, and the
    input delivers it as one move
    through the earlier positions, of which a move keeps the latest
    `PointerMove::COALESCED_HISTORY_LIMIT`
    (`a_pointers_motions_fold_into_the_last`,
    `a_run_of_motions_is_one_move_through_them`,
    `a_burst_of_motion_is_one_move_through_it`), and a drag session finds the
    window under the pointer once for the run, in at most `MAX_DEPTH` round
    trips (`drag::linux::x11::source`);
  - an X11 hierarchy change is read from the flags the server sends, since a
    removed device comes with no use
    (`a_hierarchy_change_is_read_from_its_flags`,
    `a_master_pointer_comes_and_goes_with_the_hierarchy`): it removes what it
    names removed or disabled with no read, and asks the server for each
    device it names added, enabled or attached, by that device's id, as GTK's
    `handle_hierarchy_changed` and winit's `xinput2_hierarchy_changed` do:
    one query per device the change carries, at once, so a device's events
    later in the same batch find it
    (`a_pen_plugged_in_mid_batch_draws_as_a_pen`), at most `MAX_DEVICES`
    queries a change, and none for a device past the `MAX_DEVICES` the
    decoder knows (`a_hierarchy_change_asks_only_for_what_it_names`); an
    `XIDeviceChanged`
    applies the classes it carries, as GTK's `handle_device_changed` does, with
    no query (`a_device_change_brings_its_own_classes`); an XKB keyboard or map
    change marks the keymap, which is read once, before the next key or state
    change or as the turn's events end, bounded work since an X keymap is
    bounded by the protocol (key codes 8 to 255, four groups)
    (`a_burst_of_keymap_changes_reads_the_keymap_once`); an XKB state change
    names the layout from the names read with the keymap;
  - the X11 display source, on its own thread and connection, hears at most
    `MAX_STEP_EVENTS` events a step (`display::linux::x11`), and a step that
    stopped at that cap comes back for the rest instead of waiting on the
    socket, and the display thread looks at its stop between steps, so a
    peer that sends without end never holds it
    (`a_session_that_never_waits_still_stops`); a RandR event reads the RandR
    state, up to the caps above, a
    change of `RESOURCE_MANAGER` the scale alone, and a change of the desktop
    or of the work area the work area alone
    (`a_randr_reconfiguration_on_a_real_server_is_published`);
  - an X11 selection read takes its answer only as bytes typed as the form it
    asked for, at most `MAX_TEXT` of them
    (`an_answer_that_is_not_the_form_asked_for_is_passed_over`);
  - the scans an event makes run over the bounded collections above: held keys
    (128), a device's touches (32) and a touch frame's steps (256), a tablet
    frame's buttons (32), the seats (16), outputs (64), the X11 devices (128)
    and valuators (36), and the registry's contacts and devices, which those
    bound; a window lookup scans the application's own windows;
  - an X11 event's valuator mask is read in the event's own length;
  - a pointer event over a Wayland window's own frame looks its surface up
    among the five pieces of each window's frame, finds its seat among the
    pointers the frame follows (`MAX_SEATS`) and hit-tests the five pieces;
    the frame's title is shaped and rasterized again only when the title, the
    room it has, the scale or the fonts changed, and a turn draws each piece
    at most once, at no more than `BufferScale::MAX` and `MAX_PIXELS`, into a
    buffer it keeps rather than a memory file made for the draw
    (`client_frame`);
  - a Wayland global announced or removed is compared with the interfaces
    the loop and the features bind and looked up among the outputs
    (`MAX_OUTPUTS`) and seats (`MAX_SEATS`): no list of globals is kept, so
    none is scanned, and one of version zero is bound by none;
  - a Wayland `data_offer` replaces the one offer its device waits to have
    named, and a `selection`, `enter`, `leave` or `drop` looks at the three
    offers the device holds;
  - a Wayland seat that goes releases the keys its keyboard held (128) and
    is forgotten by the frame of each of the application's own windows.

---

## Mapping decisions

### Android captures safe-area geometry on the Java view thread

System-bar and display-cutout insets are sampled from the Activity decor view.
Packaged applications require API 23, where `View.getRootWindowInsets` becomes
available; both SDK-tools packaging and generated Gradle configuration enforce it.
The owner accepts a reply only while its window remains live and the sampled
physical size matches the current native window; a reply taken at an older size
is asked for once more. The window asks on every resize, configuration change,
new native window, the loop's first turn, `Start` and inset change `FluiView`
reports from `onApplyWindowInsets`, which the system also calls as the view
enters the window; nothing asks on a timer (ADR-0378). From API 30 the insets are the
visible bars (`getInsets`), so hidden bars reserve no space; below it the stable
insets are the only reading without keyboard occlusion. One query may be
outstanding; a request while it is out asks once more after its reply settles,
since that reply may predate the change. Accepted changes dispatch callbacks after
cache guards are released. `android_insets_native_metrics` pins density
conversion, stale orientation rejection and invalid conversion inputs; native
rotation and resume additionally require a device run.

Android printable keyboard keys come from the input device's `KeyCharacterMap`
using the event's native meta-state, and named keys from the key code. The physical
`code` comes from the kernel's scan code, in the evdev column of
`input::physical_keys`, and from the key code where an event has no scan code or one
the table has no key for. Unavailable maps retain the legacy US keycode fallback,
including Shift and Caps Lock. A successful map reporting no character remains
unidentified. `android_native_key_map_preserves_logical_keys` pins the projection,
while actual layout and Shift mapping require live input.

A hardware dead key is composed here, because a native activity receives the raw
key events and no `TextView` key listener composes them. Its map entry
(`COMBINING_ACCENT` with the spacing accent) reports `Key::Dead(Some(accent))` and
leaves the accent pending in `keys::DeadKeyComposer`; the next character key's first
press types `KeyCharacterMap.getDeadChar(accent, base)`, or the accent and the
character when the pair composes nothing, so no keystroke is lost. A modifier keeps
the accent, a named key that types nothing and focus loss drop it, and a key the
input method passes on during a composition feeds nothing
(`a_hardware_dead_key_composes_with_the_next_key`, over a stand-in key map).

### The web window keeps its canvas and two hosts in one order, and takes them out

`window::web::root::PageRoot` is what a web window puts in the page
(ADR-0255 decision 16). A page with no canvas of its own gets a root,
`flui-view`, appended to the body and fixed over the layout viewport
(`position: fixed; inset: 0`, not `100vh`, which on a phone runs under the
browser's toolbars), holding the canvas, the text-input host
(`flui-text-input`) and the semantics slot (`flui-semantics`), in that
order. A page that supplies `<canvas id="flui-canvas">` owns its layout: the
two hosts are inserted after the canvas, and when the window retires the
canvas gets back everything the window wrote on it: the attributes of one list
(`owner::web::CANVAS_ATTRIBUTES`: `width`, `height`, `tabindex`, `inputmode`, which every writer goes through, `CanvasWrites`) and its inline
style, restored through the CSSOM, which a Content Security Policy that
refuses inline style attributes allows. For the window's life the canvas has
two more siblings, which selectors such as `canvas:last-child` see; they
change no layout, since they generate no box and all they hold is
`position: fixed`. They stay beside the canvas so what the semantics slot
holds is hidden by the canvas's ancestors and placed in the containing block
a transformed ancestor gives it. A `#flui-canvas`
inside another window's `flui-view` (another FLUI instance on the page) is
not the page's: the window makes a root of its own, whose canvas takes the id
only while no element has it. The hosts are `display: contents`, so they give
no box, ancestor or containing block the canvas does not have; the text input
and the accessibility put their elements only into them (`HostSlots`, on
`CanvasRef`), so the semantics slot stays last whichever of the two adds its
element first. Dropping the `PageRoot` takes out what it added, on a close and
on an open that failed after the root was made.

The safe area is the part of each band `env(safe-area-inset-*)` names
unsafe that the canvas lies under. The text-input host's padding is those
`env()` values, so its computed padding is the bands in CSS pixels;
`window::safe_area::within` intersects them with the canvas's box in the
layout viewport (the window's `innerWidth`×`innerHeight`, which quirks mode
does not change) and scales them into the window's logical pixels, as the
keyboard's inset and floating frame are. The bands are zero unless the page covers the display
(`viewport-fit=cover`, which the page `flui build` writes asks for). They are
read once and kept (`HostSlots::unsafe_edges`), since reading them is a style
recalculation every state sample would pay, and read again after a window
resize, a turn of the screen (`screen.orientation`'s `change`, or `orientationchange`: half a turn changes no size yet swaps the side bands) or a visual-viewport or scroll change.

`a_window_takes_the_part_of_each_band_over_it` pins the intersection on
Linux; the Node suite's `web_window_keeps_its_canvas_and_hosts_in_order_and_takes_them_out`
and `web_window_reads_the_safe_area_from_the_viewport` drive the fake page,
and the headless-Chrome `the_window_keeps_its_canvas_and_hosts_in_order_and_takes_them_out`
checks the order, the teardown and the page canvas's attributes. No mobile
browser has run the safe area.

### Web subscriptions belong to one actual canvas registration

The canvas owns an exact DOM-object registration claim. Another live owner of
that same node is refused before modifying its layout or title; identifiers
and labels are not ownership. Keyboard listeners on the canvas require both
that source target and effective document/root focus before reading key data.
The existing dispatch result independently controls ancestor propagation and
cancelable defaults. A moved canvas retains ownership inside open or closed
shadow DOM; unrelated host inputs remain outside it.

Each private immutable Fn token owns its body and exact removal identity. JS
wrappers hold weak body references. Close fences delivery before detaching all
subscriptions and disconnecting the resize observer, and preserves admitted
callback/close order through the existing window FIFO. Final owner Drop uses
the same idempotent retirement. A refused detach transfers only its inert
weak wrapper to wasm-bindgen's managed JS lifetime; application captures still
retire. Normal removal drops the token without page-lifetime retention.
Installation rolls back its prefix before Created. ResizeObserver absence uses
the explicit window-resize fallback; failure of that mandatory fallback refuses
opening. The platform frame slot retires by callback-set identity, so stale
owners cannot erase replacements or publish redraws.

Web occlusion follows the canvas document's `hidden` value (the canvas itself is always
shown), independently of
focus and CSS layout visibility. Construction samples it; an owned mandatory
Document `visibilitychange` listener updates it. Successful registration
reconciles both focus and visibility before Created, including source changes
during earlier listener installation.

Native focus and visibility observations carry their cache commit in the existing FIFO. A
queued callback therefore observes its own delivered value through getters,
even when input or focus callbacks synchronously trigger opposing transitions.
Accepted native focus and visibility observations also finish their commits and notifications
after a dispatch unwind. Recovery retains the same FIFO so a reentrant
observation follows the already accepted tail; ordinary aborted events are
discarded.

Native pointer capture custody is published on the exact canvas claim, apart
from its Rust buttons cache. A live body rechecks its admission after DOM
getters, translation and native capture calls. A host call that closes before
actually capturing cannot leave an outgoing capture behind. Outgoing release
checks whether a different current claim admitted that same pointer and does
not release the newer owner's capture. Retirement removes all of its native
admissions before the first release, which itself may reenter the host.
Terminal close, clear and retirement notices finish after an admitted callback unwinds;
ordinary nested events from the aborted transaction remain discarded. The
portable `tests/window_callback_unwind.rs`
pins capture release, the original failure, a competing retirement failure and
a subsequent healthy owner. Terminal close preserves the application's actual
cancellation hook before clearing captures; ordinary aborted events are not
replayed. An opaque FnOnce environment that double-panics during invocation
before reaching the containment boundary cannot be rescued. These checks do
not establish wasm panic-abort recovery.

On the Web the containment is inert. wasm32 builds with `panic=abort`, so a panic
in a browser callback traps the module before `contain_owner_callback`, the
provider containment or any drop-based cleanup runs; the first failure is the
panic hook's console message and the page stays dead until reloaded. Everything
above that recovers after a caught panic (retained first failure, capture
release, the next healthy owner turn) holds on the targets with unwinding and is
not claimed for browser builds. Web code therefore reports a failure it expects
as a typed error and never relies on a caught panic. Building the target with
unwinding is not an option yet: it needs a nightly toolchain and
`-Zbuild-std`, which the pinned stable toolchain does not use.

Browser compilation alone does not prove the DOM delivery contracts. Headless
source-focus controls are distinct from real system/page focus transitions.
A controlled `Document.hidden` source is not a real background-tab transition.
Constructor events do not establish physical keyboard layouts or OS IME.

### Apple displays are resampled on events and keyed by display, not by connection

`display_snapshot` runs on every owner wake, so the macOS and iOS sources keep
the last sample and read the screens again only after something marked it
stale.

**macOS.** `NSApplicationDidChangeScreenParametersNotification` (attach,
removal, mode, refresh rate, arrangement, scale) is the invalidation: the
handler stores one atomic flag and wakes the owner, and the owner samples on its
own turn. A window publishes its state, the display among it, from
`windowDidChangeScreen:` and from a backing-property change, and marks the
display snapshot stale first because
the snapshot carries each display's scale. A window that resolves its screen to
a display the published sample does not hold (a monitor plugged in since)
marks it stale too. The key is `CGDisplayCreateUUIDFromDisplayID` under
`DisplayKey::MacosUuid`, not the `CGDirectDisplayID`, which changes when the
same monitor is replugged. A screen with no `NSScreenNumber`, or no UUID, is
left out of the snapshot (a placeholder key would be shared by two such
screens), and a window on it reports no display. The function lives in
ColorSync, so the backend links that framework as winit does.

**iOS.** The source retains each `UIScreen` it numbers (`ScreenLedger`) and
keys the display `DisplayKey::IosScreen(number)`. A screen is recognised by
object identity against the retained ones, never by address: a released
screen's address can be reused, and its number is not. Screen and scene
notifications invalidate the snapshot; a window re-reads its scene's screen
when layout runs, since a scene can move to another screen without a new
attachment. The period in the snapshot is the cadence the window's
`CADisplayLink` measures (`targetTimestamp - timestamp`), published for the
screen the window is on only when it leaves a 5% band around the last
published value, so an adaptive ProMotion panel does not republish every tick.
Nothing is reported before the first tick (not the maximum), and a link that is
invalidated takes its period back.

**ProMotion.** An iPhone caps the link at 60 Hz unless the bundle sets
`CADisableMinimumFrameDurationOnPhone`, which `flui build` writes into the
`Info.plist`. The link is asked for `preferredFrameRateRange` 60 to
`maximumFramesPerSecond` (a maximum under 60 lowers the minimum with it); the
property came with iOS 15, the floor, so the call takes no version proof. The
platform reads `NSProcessInfo.operatingSystemVersion` once into a value it owns
(no `static`) for the gates above the floor. The 60 Hz floor of the range and
the 5% band are choices to confirm on a device; no Apple code runs in CI.
macOS reads it when the platform starts, for the refusal, and again into its displays for the
gates above the floor (the power state, the screen's safe area, the display link and, on x86_64,
the potential headroom); a reported 10.16, which version-compatibility mode gives, reads as
unknown (`MacOSVersion::from_reported`).

The rules (UUID keying, screen ledger, version proof, frame-rate request, band)
are pure modules of `display::apple` and `version::gate` built for tests on
every host, so Linux CI runs them; the UIKit and AppKit glue around them is only
type-checked: no Apple code runs in CI.

### Native text sizing captures conversion inputs on the owner lane

`HostWindow` and `OwnerPlatform` acquire an owner-local `CapturedTextSizing`;
native capsules remain in the backend and app composition root. Foundation
requests identify validated authored size and growth profile, and replies carry
only validated logical sizes. A retained capsule does not authorize publication
after presentation or capture replacement (ADR-0183).

Android copies `DisplayMetrics` before applying the native SP converter and
dividing by the captured density. UIKit retains the complete trait collection
and uses each profile's `UIFontMetrics` with a regular system reference font to
obtain numeric point sizes; portable shaping still selects the authored face.
Neither backend samples a sparse curve or substitutes a scalar for missing
native answers.

Each host maps the system text size the way its OS exposes it, and the
mapping claims no more than that:

| Host | Observation | Policy the runtime applies |
|:--|:--|:--|
| Android | the SP converter for each authored size, which carries the OS's own nonlinear growth | exact answers |
| iOS | `UIFontMetrics` for each growth profile | exact answers |
| Windows | one `UISettings::TextScaleFactor`, 1 to 2.25 | `TextSizing::linear` |
| Linux, GNOME | the portal's `text-scaling-factor`, which GTK applies to every font size alike | `TextSizing::linear` |
| macOS, other Linux desktops, web | none | `TextSizing::linear(1.0)`, the authored size |

Windows publishes only the scalar. WinUI scales larger text less, by a curve
it does not document, so FLUI's large text grows more than a WinUI control's at
the same setting. FLUI applies the scalar as published rather than guess the
curve, and does not count the linear mapping as native parity. GNOME's factor
is linear in GTK too, so there the mapping is the native one. An exact host
never falls back to the scalar for a missing answer (ADR-0183). A subtree
or a style opts out with a fixed policy or a fixed intent; the paragraph
resolves each span once, from its own authored size, which
`the_system_text_scale_grows_each_span_once` pins.

The private `text::android::tests` exercises dropped and
stale receipts, bounded retry, settled inboxes, deadline expiry and late healing
through the acquisition protocol. It also runs on a non-Android test host, which
does not execute JNI conversion. Native Android and UIKit conversion require
their SDK and device verification; portable receipt tests do not establish it.

### Owner capability boundaries have external compiler witnesses

`OwnerPlatform` stays owner-local, and another thread reaches the owner only
through `PlatformProxy`. A text-store host is reached through that owner capability;
the hidden token cannot be imported or forged with `Default` outside this crate.
`trybuild_ui::ui_tests` pins the external caller diagnostics alongside valid
owner-local access and `PlatformProxy` thread bounds. It also checks each
retired tracker, embedder and timestamp name independently (ADR-0082 §5).

### Win32 mouse samples preserve their queued generation times

Each window rebases `GetMessageTime` onto the shared process epoch using
`GetTickCount64`. The 32-bit message tick is extended by a wrapping subtraction
from current uptime, so an uptime rollover cannot compress a queued gesture.
Messages older than an entire 32-bit wrap cannot be distinguished by Win32's
timestamp. Sent messages inheriting an older retrieved timestamp cannot move
the window's clock backwards. The sample timestamp is committed before hover
callbacks or native capture changes can dispatch another message.

Keys are stamped from the same clock, read before the keydown drains its
characters, so a key and a click queued behind a long frame keep their order.
The clock keeps one floor for every stamp the window delivered: a `WM_POINTER`
reading or a touchpad step stamped from the performance counter raises it, so
a key in the same system tick, whose millisecond tick reads earlier, is not placed before the
reading delivered ahead of it (`a_coarse_stamp_never_precedes_a_delivered_precise_one`,
and the key rounds of `focus_loss_ends_a_touch_and_silences_its_tail`), and a focus
loss stamps the cancels of the other contacts after the touchpad's
(`a_focus_loss_stamps_its_cancellations_in_order`).

`queued_mouse_samples_keep_native_message_time` drives the public native window
with delayed queued mouse samples, `queued_key_events_keep_native_message_time`
with a key down, a mouse move and the key up. The private arithmetic row
`message_clock_preserves_wrapping_samples_and_window_epochs` covers rollover,
older sent timestamps, epoch rebasing and saturation: there is no public API
that advances the OS uptime by 49.7 days. These checks do not establish physical
mouse delivery, pen/touch translation, or other backend clocks.

### Every host's input clock is anchored once

A host's input owner reads the clock its OS stamps input on beside the event
timeline as it starts (`NativeClock::anchored`): `GetTickCount64` with the
performance counter on Windows, the system uptime on Apple's platforms,
`CLOCK_MONOTONIC` on Wayland, X11 and Android, `performance.now()` on the Web.
From then on a stamp is placed against that one pair, so two stamps keep the
distance the OS gave them. `EventTime` counts from the process's
epoch on every host, which is what lets an input be compared with a frame's `vsync`
and with a deadline. Android's stamps count from the device's start and the
page's from the page's own load, so a stamp taken as it comes would sit days or
seconds ahead of the frames (`an_uptime_stamp_lands_on_the_event_timeline`, and
`an_input_is_stamped_on_the_timeline_the_owner_reads` in a browser).

### A Win32 mouse is one pointer whichever message carries it

Under `EnableMouseInPointer` a mouse's presses arrive as `WM_POINTER` with the
mouse's pointer id, but a cursor moved by `SetCursorPos` (or a host that keeps
the legacy route) arrives as `WM_MOUSEMOVE`, and the wheel always arrives as
`WM_MOUSEWHEEL`/`WM_MOUSEHWHEEL`. Every one of them reads as the one reserved
mouse contact (`MOUSE_CONTACT` in `input/windows/mod.rs`), so a consumer sees the hover, the
presses and the scrolls of one pointer. The injected recording
`win32_sent_mouse_and_wheel.jsonl` pins it: run on a Windows host, its live
session (`a_captured_native_mouse_session_replays_to_what_it_delivered`) fails
against the golden when a `WM_POINTER` mouse id is its own contact. A wheel turn
goes through the window's registry (`ContactRegistry::wheel`) only so the native
capture journals it; it belongs to no contact sequence.

The window's hover (the snapshot's `hovered`, the immediate cursor apply)
follows the mouse on either route through one `WindowContext::set_hovered`,
which publishes (`WindowDelivery::report_hover`) only when the hover changed: `WM_MOUSEMOVE`/`WM_MOUSELEAVE`
on the legacy route, and on the `WM_POINTER` route every mouse message but a
capture change enters and `WM_POINTERLEAVE` leaves. The hover is settled before
the input of its message reaches user code, so a callback that pumps a message
bringing the cursor back is not undone (`a_leave_callback_that_hovers_again_keeps_the_hover`).
The system captures a mouse press on
the `WM_POINTER` route itself, so a drag released outside the client area still
delivers its release. A press dragged outside sends no leave while it is held,
and no pointer message follows a `WM_POINTERCAPTURECHANGED`, so on a capture
change the hover is read from the cursor (on the client area of this window,
the window on top there). `a_pointer_routed_mouse_hovers_the_window` drives both with
`SendInput` moves (never `SetCursorPos`, which arrives as `WM_MOUSEMOVE`).

Losing the keyboard (`standing::Keyboard::Lost`) or being minimised (`SIZE_MINIMIZED`) ends every
open contact on the window as `FocusLost` and cancels an open touchpad
manipulation without pausing the viewport, since an inactive window scrolls
under the cursor; the releases may go elsewhere, and what still arrives for an
ended contact is an orphan. `focus_loss_and_minimising_end_the_held_press`,
`focus_loss_ends_a_touch_and_silences_its_tail` and the viewport row
`focus_loss_cancels_without_pausing` pin it.

### Win32 pointer readings keep counter resolution

`POINTER_INFO.dwTime` advances with the ~15.6 ms system tick, so a coalesced
120–240 Hz pen or touch burst from `GetPointer*InfoHistory` shares one value and
a velocity fit would see zero intervals. Each reading is stamped from its
`PerformanceCount` instead, rebased onto the shared epoch through a counter
reading taken beside the window clock's epoch (`Instant` is the same counter on
Windows). `dwTime` stamps a reading only when its source reports a zero count
or the counter could not be read. Conversion runs in 128-bit arithmetic and
saturates at the epoch range.

The current reading is the newest history entry and is decoded with it, so the
event and its last coalesced sample carry one time.

A pen is placed from `ptHimetricLocationRaw` through its device's
`GetPointerDeviceRects`, read once per message, so a stroke keeps the fraction
of a pixel the integer `ptPixelLocationRaw` drops. A mapping that is missing,
empty, or more than a pixel from the reported pixel (a rotated display maps the
axes otherwise) leaves the pixel (`native_pen_position_keeps_himetric_precision`;
`synthetic_touch_and_pen_reach_native_pointer_dispatch` holds each injected pen press
against its own himetric reading and device rectangles within 1e-6).

A frame of several touches or pens reaches the window as one
`PlatformInput::PointerFrame`. Its pointers are read from the frame's own
history (`GetPointerFrameTouchInfoHistory`, `GetPointerFramePenInfoHistory`,
`GetPointerFrameInfoHistory`: one row per entry, one column per pointer), never
from `GetPointerInfo`, which answers for the message last retrieved for that
pointer: for a pointer other than the message's own, its previous frame. The
system still sends one message per pointer of the frame. Each is retrieved and
the frame is delivered on the first, by its frame id; `SkipPointerFrameMessages`
is not used, because the system then held back the next frame of the pointers
whose messages it discarded (`two_injected_touches_arrive_as_one_pointer_frame`).

Every message's packets are read into buffers its window keeps
(`input::windows::raw::pointer::PointerReads` over `input::windows::history::History`,
one flat buffer per packet kind), and assembled from there without a copy per
pointer: a frame of two touches with batched samples asks the heap for the frame and
for each move's samples, which the application receives
(`a_frame_of_two_touches_allocates_only_what_it_delivers`).

The private `native_pointer_decoding_contracts` rows
`coalesced_burst_is_ordered_by_performance_count` and
`current_reading_is_stamped_from_its_performance_count` drive the producer's
history decoding with one shared `dwTime`; the `reading_without_*` and
`count_*_epoch_*` rows pin the fallback and range. No public API synthesizes a
native pointer history. They do not establish physical pen or touch delivery.

### Browser capture ends each admitted contact once

The canvas requests native pointer capture before delivering Down. Its
owner-local admission set is updated before release or input callbacks:
Up and browser Cancel consume admission, and a capture loss cancels only a
still-admitted contact. The loss following a normal terminal event stays inert,
and a later contact can reuse the pointer identity. Native capture refusal is
reported through diagnostics without discarding the original Down. Synthetic
DOM events do not create native capture admission.

The DOM's floating-point `offsetX`/`offsetY` getters supply logical pointer and
wheel positions. Local wasm-bindgen getters preserve their CSSOM View double
precision where web-sys exposes the historical integer signatures. Some
browsers round wheel offsets themselves. For a canvas whose whole ancestry
has no CSS coordinate transform or zoom, viewport coordinates minus its border
box origin and border widths recover the padding-edge position, including
fractional origins. A transformed canvas retains the browser's local offsets;
its wheel precision remains browser-limited rather than applying an incorrect
bounding-rectangle inversion.

Browser cancellation, duplicate capture loss and recovery, fractional
pointer/wheel positions, and a trusted drag whose release occurs outside the
canvas are not covered by automatically executed CI tests; a wasm compile does
not prove them. Browser touch-action policy remains page-owned.

### Web events are answered while the browser waits on them

A DOM event's default can be cancelled only inside its listener, so every
canvas listener that dispatches applies the result there: `propagate: false`
stops propagation to the canvas's ancestors (never same-target listeners),
`default_prevented` cancels a cancelable default. Wheel scrolling follows the
result instead of always cancelling page scroll; the FLUI runtime answers
pointer input handled, so a FLUI page still never scrolls under its canvas,
while an embedder whose callback declines lets the page scroll.

A trackpad pinch reaches Chromium and Firefox pages as Control-held wheel
events and WebKit pages as `gesture*` events (`input::web::pinch`). A
Control-held sequence is classified by its first event (a pixel `deltaY` with
no `deltaX` that is a whole number neither of CSS pixels nor of device pixels
is a pinch, anything else a scroll: a mouse detent at a page zoom is
fractional CSS pixels but whole device pixels) and each step
continues the sequence as its first was. The step factor inverts Chromium's
`-100 · ln(scale)` encoding. Control is stripped from the pinch's modifiers,
since the browser synthesizes it. The End is a deadline on the event
timeline, the last step plus `PINCH_GAP`, delivered by a registration-owned
timer or by the next input that passes it, whichever comes first, and stamped
with the deadline either way. A Control-less wheel ends it at its own time.
When the application does not prevent the default of a sequence's first
event, the pinch it started is cancelled and the rest of the sequence reaches
neither the application nor `preventDefault`, so the browser zooms the page.
The capability is `Emulated` where ctrl+wheel is the source and `Native` where
`GestureEvent` exists. WebKit's cumulative scale and degrees become per-step
factors and clockwise radians; web-sys has no `GestureEvent`, so the crate
binds its getters. A gesture that starts while a touch is open is left to the
touches: WebKit on a touch screen reports a two-finger pinch both ways. A pen
whose browser reports only `tiltX`/`tiltY` (Pointer
Events 2) keeps them as tilt planes, read through fractional getters.

The mouse is one contact whatever `pointerId` an engine gives it (1 in
Chromium and WebKit, 0 in Gecko), reserved pointer identity one, and a wheel
event, which names no pointer, scrolls as that pointer; touches and pens take
identities from two. A mouse or pen entering or leaving the canvas outside a
press is an `Enter` or `Leave`, and a pen that leaves is out of range and its
contact ends. When the page loses the OS focus (`blur` at the window) or is
hidden, every open sequence is cancelled with `FocusLost` and its capture
released: the browser may never deliver its release. The browser's context
menu is answered as the application answered the secondary press that opened
it; one no secondary press opened (the menu key) is prevented.

`pinch::tests` pins the decoders in Linux CI. `tests/web_browser.rs` runs
in headless Chrome:
`a_wheel_scroll_is_answered_with_its_dispatch_result`,
`a_ctrl_wheel_pinch_reaches_the_application_as_a_pan_zoom` (End from the
timer, stamped with the deadline), `a_refused_pinch_is_left_to_the_browser`,
`webkit_gesture_events_reach_the_application_as_a_pan_zoom`,
`a_touch_pinch_is_delivered_once`, `a_press_the_page_loses_is_cancelled`,
`a_wheel_scrolls_as_the_mouse_and_never_as_a_touch`,
`a_hovering_pen_ends_where_it_leaves`,
`the_context_menu_is_answered_as_its_secondary_press` and
`a_pen_reporting_only_tilt_planes_keeps_its_orientation`. Those events are
constructed, not trusted: no trackpad, Safari or page zoom has run
(`a_mouse_detent_at_a_page_zoom_stays_a_scroll` pins Chromium's documented
zoomed detent in the decoder).

### Web drag and drop is HTML drag and drop, answered in its events

`drag::web` holds the platform's one `DragTransport`,
`WebTransfer`, and each canvas's `WebDragSource` (ADR-0211 §11). A drag over
a canvas mints an offer from `DataTransfer.types` and its file items: the
browser hides the data until the drop, so a hover reads only types, and
FLUI's session identity travels as a type with its parameters. `dragenter`
is cancelled when the input callback prevents its default, which makes the
canvas the drag's target; `dragover` additionally needs the target's cached
feedback to accept, and its `dropEffect` names the one accepted action. The
drop copies every string representation out and keeps its files before the
event returns; requests are then served from memory, a file through
`Blob.arrayBuffer`. `conclude_drop` and `dragleave` retire the offer. The source hears the
`dropEffect` the drop event returns with and nothing after, so the event returns with what the
target concluded by then: `none` for a drop that failed and for a move not concluded yet
(`mapping::told_effect`, ADR-0312 §4). Chromium tells it the last `dragover`'s answer instead, so a
drag that a canvas of the page started takes its end from the drop on the page's canvas
(`WebTransfer::landed`) before the effect its `dragend` names. A file is read only after the event,
so a drag that carries files permits no move (`mapping::allowed_of`).

A browser starts an HTML drag only from its own drag gesture on a draggable
element and allows no data after `dragstart`. A canvas with a source is
draggable; its `dragstart` asks synchronously whether the runtime started a
session on this mouse or pen press, before the browser's drag threshold (a
long-press trigger, typically), and then stores every representation the
request names through `setData` and its actions as `effectAllowed`. Otherwise
the `dragstart` is cancelled and the press continues as pointer input, which
Chrome keeps delivering, and a session the runtime starts later in that press
is refused as `DragError::Unsupported` (`Unavailable`) so it stays in its window. A waiting
session no `dragstart` takes by the release ends `Cancelled`; `dragend`'s
`dropEffect` is the end it reports. A provider that panics at `dragstart` is
contained and reported (`drag::web::mapping::serve_stored`), its session
ends `Cancelled` and the `dragstart` is cancelled, since no `dragend` follows a
refused drag. Close restores the canvas's draggable attribute and ends a
waiting or running session cancelled.

`mapping::tests` pins the mapping in Linux CI. In headless Chrome,
`an_html_drag_over_the_canvas_is_offered_and_dropped`,
`a_declined_drag_is_refused_and_its_leave_retires_the_offer`,
`an_unprevented_dragenter_leaves_the_drag_to_the_page` and
`dragstart_runs_a_waiting_session_and_refuses_otherwise` use constructed
`DragEvent`s with a real `DataTransfer`, whose effects a constructed object
ignores, so the harness supplies them as plain properties. With trusted input
over WebDriver BiDi Chrome itself runs both
directions within one page: a session started from the press's dispatch
becomes an HTML drag a page element takes the text of, and a page element's
drag drops onto the canvas, whose target reads it after the drop. The drag
source's press listener precedes the dispatching one, since the runtime's
quiescent point is still inside that dispatch.

### One module moves the input method between fields

Android's view, the browser's surface, AppKit's and UIKit's client and Linux's text-input object each
hold a copy of the focused field for the platform's input method. `text::mirror_host` owns what they
share, and a host implements `MirrorHost`: how its platform is told that a field is left, that one is
served, and that a composition ends.

- **A request made inside a store call waits.** The host counts its calls into a store
  (`text::host_queue::HostQueue`). A focus change or a completion asked for meanwhile is queued and
  runs once the outermost call returns, in the order it was made. Each step of a move counts as a call
  too, so a newer request never lands in the middle of an older one.
- **A field that loses the input method keeps no composing range**, whether another field takes the focus
  or the window closes. The platform forgets the field, its observer goes, and what it still composes is
  committed in place, in that order: nothing is written back to the platform for a field it no longer
  shows. A listener of that commit may close the window, and then no field is served after it.
- **A refused completion leaves both sides composing.** The store may refuse the commit in place its caller
  makes then too, and the input method goes on with the word. On Linux, where the input method writes the
  whole word again, the client resets it once it finds the field without the composition
  (`a_word_committed_past_a_refused_completion_stands_once`,
  `a_word_no_completion_ended_is_composed_on`).
- **A field speaks for itself only while it is served.** Its store may hold a grant back until another
  field has the focus, whose text the platform shows by then. `commit_and_tell` commits all the same and
  tells the platform nothing; a host's other grants ask `ServedField` first.
- **An accepted request is answered.** A panic in one step ends neither the move nor what waits
  behind it, and reaches the caller after both. A completion accepted before the window closed commits in
  place.

Windows keeps an algorithm of its own (`text::windows::tsf`, ADR-0142): one text service there serves
several documents. The rules are pinned in `text::mirror_host::tests`, over a host that only records what
it was told, so every host's rule runs on Linux.

### The web window serves the focused field's store to the browser's input method

`text::web::WebTextInput` is the web window's
`TextStoreHost` (ADR-0090, ADR-0135), reached through
`OwnerPlatform::text_store_host` as Win32's text services are. The focused
field's store is mirrored into an `EditContext` on the canvas where the
browser has one (Chromium; web-sys binds none, so the crate declares it) and
into a hidden `<textarea>` in the window's text-input host where it does not. The browser
edits its copy and reports each edit (`textupdate`, or the textarea's
`input`, diffed against the text the host last gave it by
`text::ime::diff`, the mirror's one edit); the host applies it to the store under an
asynchronous lock, the text a composition inserted marked composing until
`compositionend`. The application's changes reach the copy through the store's
observer. Offsets are UTF-16 code units throughout. The browser has no call that commits a
composition, so `complete_composition` re-attaches the surface, which makes
the input method let go, and answers `Abandoned` for the caller to commit in
place; a completion that waited commits in place itself.

A key the input method processes is the input method's: it reaches the window
marked `ImeComposition::Active` when its event composes, when it carries the
input method's key code 229 (WebKit dispatches the key that ends a composition
after `compositionend`, with `isComposing` false), or while the surface
composes (`input::web::keys::key_composition`). No shortcut, focus traversal
or drag cancellation takes such a key, and its default stays the input
method's, so Escape cancels the composition first. A key the application
handles has its default prevented, so the browser does not also type it into
the surface.

The text-input host belongs to the canvas's focus area: it is named on the canvas's
claim (`EditorSlot`), focus moving between the canvas and an element of it is not a window focus
change, its keys reach the window through the canvas's key route
(`CanvasKeys`), focusing the canvas forwards focus to it, and detaching gives
focus back to the canvas.

Beside the textarea the host holds a form with a transparent `<input>` over
each field that names an `Autofill` (`text::web::autofill`, ADR-0647), which a
password manager reads and fills. An input lies between the pointer and the
canvas: its pointer events are dispatched to the canvas again, so every
listener of the canvas hears them there. While such a field is focused its
store is served through its input, as through the semantics host's element
(`FocusedField`), and the input holds the field's own text, a password in
clear, where the store reads out bullets of the same length.

On Android the same list of fields becomes virtual views of `FluiView`
(`text::android::autofill`, ADR-0647 §3). `AutofillSession` turns each list
into the fields and the notices of `AutofillManager`, and `ViewAutofill` posts
both in one call to the Java main thread, where the system asks for the
structure.

A mobile browser shows its keyboard only for an element focused inside the
handler of a tap, and iOS Safari zooms the page into a focused field whose
text is below 16 CSS pixels. Every element the host focuses for editing (the
textarea, a semantics field) has `font-size: 16px`
(`owner::web::EDITOR_FONT_SIZE`), and every focus the text input makes
passes `preventScroll`. The window has one hidden editor for its whole life,
where Flutter 3.50's web engine, by its default strategy, makes an editing
element for each connection and removes it when the connection ends, keeping
only an element of an autofill form
([`text_editing.dart:1594, 1763-1768`](https://github.com/flutter/flutter/blob/ab2912035e/engine/src/flutter/lib/web_ui/lib/src/engine/text_editing/text_editing.dart#L1584-L1771));
with semantics on it edits in the semantics node's own element and leaves it on
disable
([`semantics/text_field.dart:128, 149`](https://github.com/flutter/flutter/blob/ab2912035e/engine/src/flutter/lib/web_ui/lib/src/engine/semantics/text_field.dart#L113-L156)).
Here a field change rewrites
its content and hints and leaves its focus, so the keyboard stays up from one
field to the next, and a store released with no field after it gives the
focus back to the canvas. In the `pointerup` handler of a touch or pen tap (a
contact that travelled at most `TAP_SLOP`), after the canvas's input
dispatched it: a tap on the served field's box gives the focus back to an
editor that lost it (iOS hides the keyboard by blurring). An editor that kept
its focus is the normal state while typing and moves no focus, which would
commit a live composition and reset the keyboard's shift and page; it gives
its focus to the canvas and takes it back inside the handler only when the
browser reports the keyboard hidden (Android's Back keeps the focus):
`navigator.virtualKeyboard`'s empty rectangle while the window has it overlay
the page (`window::keyboard::page::keyboard_state`). An inset inferred from the
visual viewport is no report (Safari pans the viewport over a field near the
bottom, a resizing or hardware keyboard leaves no inset), so where only that
exists a tap moves no focus. `navigator.virtualKeyboard.show()` shows nothing without
`virtualkeyboardpolicy="manual"`, a policy under which no focus opens the
keyboard by itself, so it is not used; a tap elsewhere or a drag leaves the
keyboard. The canvas hands the focus it takes (a click, the compatibility
`mousedown` after a tap, the host's own round trip) on to the editor that
serves a field or that a tap focused, through one listener for the window's
life (`forward_canvas_focus`). The hidden editor's attributes follow its
state and are written only by `set_hidden_state`: a served field's hints, or,
idle, `aria-hidden`, `inputmode="none"`, `autocomplete="off"` and no value. A
composition still live when a field gives the editor up is committed in place
to it, once, and the idle state's value, replaced from script, ends it in the
browser with no focus move (`the_hidden_editor_s_attributes_follow_its_state`,
`a_composition_left_in_one_field_lands_in_no_other`,
`a_tap_on_a_field_that_kept_its_focus_reopens_only_a_hidden_keyboard`,
`a_tap_s_compatibility_mousedown_leaves_the_focus_on_the_editor`).
With nothing served (and no `EditContext`) the editor is focused with
`inputmode="none"` and `aria-hidden`, which opens no keyboard and announces
nothing; the field that attaches writes its hints, and two animation frames
of that tap without one give the focus back. A field attached outside a tap
focuses the editor only while the canvas has the page's focus.
`navigator.userActivation.isActive` is not used: it stays true for seconds
after a tap, outside its handler. The `EditContext` path writes the canvas's
`inputmode` and `enterkeyhint` through `owner::web::CanvasWrites` and puts the
page's values and the canvas's own `editContext` back when it lets the field
go; an `EditContext` has no capitalization, correction or autofill for the
browser to read, so those reach only the editors. The
headless-Chrome tests (constructed events; the test driver has no trusted
input) `a_tap_focuses_an_editor_the_field_attached_after_it_takes_over`,
`a_tap_no_field_follows_gives_the_focus_back_to_the_canvas`,
`moving_from_one_field_to_the_next_keeps_the_editor_and_its_focus`,
`a_tap_on_a_field_that_kept_its_focus_reopens_only_a_hidden_keyboard`,
`a_hidden_keyboard_opens_again_on_a_tap_on_the_field_alone`,
`a_page_canvas_gets_back_the_inputmode_and_the_style_it_had` and
`the_hidden_editor_states_each_purpose_and_enter_action` pin the rule; whether
Safari on iOS and Chrome on Android open the keyboard is a device run
(`platform-parity.toml`, "Input purpose and hints").

`the_purpose_picks_the_input_mode`,
`a_key_of_the_input_method_is_marked_composing` and `ime::tests` pin
the rules in Linux CI, and the conformance table's
`a_key_during_composition_is_the_input_methods` holds them for the web
profile. In headless Chrome, `an_edit_context_serves_the_focused_field`,
`escape_while_the_field_composes_is_the_input_methods` and
`a_textarea_serves_the_field_without_edit_context` drive constructed events;
a manual run drove Chrome's own input-method path
(`Input.imeSetComposition` and `Input.insertText` over ChromeDriver's DevTools
channel, a trusted Escape and key over BiDi) through both surfaces. No OS
input method, candidate window or soft keyboard has run.

### The web window's accessibility is a parallel ARIA DOM over the canvas

AccessKit has no adapter for the browser, so `accessibility::web` writes the
browser's accessibility tree itself (ADR-0255 decision 18; the tree is the host's own, ADR-0336): one `flui-node`
element per AccessKit node, nested as the tree is, inside a
`flui-semantics-host` in the window's semantics slot. The pure part runs on the Linux
host: `aria::describe` maps a node to its element (`role`, the name as
`aria-label` or as the element's text for a role named by its content, a
control's value after its label ("Size Large"), since ARIA says a value of
its own only for a range and a field; states, ranges, a table's extent and a
cell's place in it, `data-flui-id` from `author_id`, relations such as
`aria-labelledby` and `aria-controls` as lists of the targets' element `id`s
(a random scope per host, then the node's identifier; a node named directly
emits no `aria-labelledby`, which would override its name), the box in its
parent's element) and `mirror::Mirror::apply` turns each `TreeUpdate` into DOM
operations, refusing one that names a node it never received, after which the
composition root is asked for the whole tree once. `dom` runs the operations
and writes only what changed between two specs.

- **Activation is a placeholder.** The browser does not tell a page that a
  screen reader runs. Until one does, the page holds a 1×1, clipped
  `flui-a11y-placeholder` button labelled "Enable accessibility". Its `click`, or
  Enter or Space on it, puts the host in its place and tells the activation
  listener, after mirroring the tree published before it. Nothing
  deactivates it.
- **The host is `position: fixed` over the canvas, with `opacity: 0` and `pointer-events:
  none`.** The canvas alone paints, the pointer keeps reaching it and FLUI keeps hit-testing it.
  The host is placed again on each publish and on scroll (captured on the
  window), window resize and visual-viewport changes, the listeners the text
  input's editor uses (`owner::web::listener::viewport_listeners`). A
  transformed ancestor makes it the host's containing block, so the host is
  measured after placing and moved by the difference in its own scale. A
  scale on the canvas alone becomes the host's own `transform` from its top
  left corner; a rotation is not followed. The root's device-pixel-ratio
  transform is dropped, since CSS pixels are already logical. The host covers
  the canvas's client box, inside its border, the box the window's layout
  size reads.
- **What stands in the semantics slot is hidden with the canvas.** In a
  `display: contents` slot after the canvas, the placeholder and the host
  share every ancestor's `display` and `visibility`; the canvas's own are copied on each placement and whenever a
  `MutationObserver` sees its `style`, `class` or `hidden` change.
- **Work is queued.** A publish, an activation, a DOM event's action and a
  re-placement run in order from one queue. A listener that publishes from
  inside its call, or an event fired synchronously by a change (a removed
  element's `focusout`, the host's own `focus()`), waits for the work before
  it, and no listener runs while the mirror is borrowed. The host listens on
  itself for `click`, `focusin`, `contextmenu`, `input` and `scroll` of every
  element, so no element keeps a listener. An event that finds the mirror
  borrowed is the host's own and is dropped, and a `Focus` on the node the
  tree already focuses is not echoed. A `click` or a `contextmenu` on an
  element whose node answers neither goes up to the nearest node that is
  pressed or has a menu, and stops at a disabled control, a field and a
  slider.
- **Where the browser must act, the element is the native one.** A link with
  an address is an `<a href>`, so a screen reader reads and offers the
  address; a `click` on it never navigates, it is the node's action. A slider
  a user can move (a leaf taking a value or a step, its range finite) is an
  `<input type="range">`, which the browser adjusts for a screen reader where
  it adjusts no ARIA slider; the moved value asks for `SetValue` or a step,
  and the input shows the node's value until the tree publishes the moved
  one, written again whenever its range changes, which the input sanitizes it
  against. A value or a maximum its step does not reach from the minimum gets
  `step="any"`, as the input would snap or never reach it. A node mirrored as
  another element later (a link given its address) gets a new element in its
  old one's place, with its children. Both are out of the Tab order
  (`tabindex="-1"`).
- **A node that takes a scroll offset is a scroller.** Its element scrolls
  (`overflow: auto`, no scrollbar to take its box, `direction: ltr` whatever
  the page inherits) over an empty `flui-scroll-extent` as much larger than
  its box as its published extent is long, and is scrolled to its published
  position less its minimum, the order ADR-0273 publishes it in. Its
  children are published where they are seen, so each is placed as far into
  the content as it is scrolled. The browser scrolling it, for a screen
  reader's swipe or to reveal its cursor's element, asks for
  `SetScrollOffset` and scrolls back to the published position until the node
  publishes the new one; a scroll to where the node already is (the host's own,
  after a publish) asks for nothing. The host hears `scroll` in the capture
  phase, since it does not bubble. A scroller is scrolled once the host is
  shown: one published while the canvas, or an ancestor that leaves it no box,
  was hidden is scrolled when it shows, which a `ResizeObserver` on the canvas
  hears.
- **The host is part of the canvas's focus area** (`EditorSlot::set_semantics`),
  so focus moving between the canvas, its editor and the host's elements is no
  window focus change. Keys on an element reach the window through
  `CanvasKeys`. The tree's focus moves the page's focus only while the page's
  focus is the window's, on the canvas or in the host (activating a focused
  placeholder puts it on the canvas); a focus whose element takes no DOM focus
  puts it on the canvas, as does a node that takes text with no field of its
  own (a date, a spin button): the window's text input serves it there (an
  `EditContext` or the hidden editor).
- **A text field is a native one** (`Tag::Line`, `Tag::Area`): an `<input>`
  whose `type` lets a script set its caret and keeps the value it is given
  (`text`, an address's too, `search`, `password`, `tel`), or a `<textarea>`,
  valued as published. The host names the
  tree's focused field in `FocusedField`, which `CanvasRef` hands the host and
  the text input alike; while the text input serves a store, it serves it
  through the named field instead of an editor of its own, so a screen reader
  reads and edits the element the input method edits. The store is the source
  of truth: the field's edits reach it first and its text is written back, the
  host writes no published value over a served field, and a field no store is
  served through shows its published value again after an edit and once the
  text input releases it (`FocusedField::on_release`). The field's
  hints are the store's status (`inputmode`, an `autocomplete` of its autofill
  or purpose, `enterkeyhint`, `autocapitalize`, `autocorrect`, `spellcheck`).
  The focus leaving the field, the field's removal
  or the host's retirement moves the store back to the canvas, and the
  element keeps no listener of the text input's. A hidden editor that takes
  the store over takes the canvas's focus only, never another element's of the
  host; the canvas forwards its focus to the host's field only while the host
  names it, and a field the store moves to takes the canvas's focus. A field
  shows the store's text as the browser's value sanitization lets it (a
  single-line input drops line breaks, a textarea shows a CRLF as one line
  feed) and maps its offsets to the store's
  (`FieldValue`), so an edit next to a unit it cannot show keeps it; its
  selection keeps its direction.
- **Static text that publishes runs is selected as the page's selection**
  (ADR-0214). Its element's text is the runs' text joined, not its value
  (which may join a label to it), so an offset in the page's selection is a
  position in the runs: `selection::position_at` and `selection::offset_of`
  convert UTF-16 offsets to (run, character) and back, a character being as
  many UTF-8 bytes as the run's `character_lengths` says; an offset inside a
  surrogate pair or a cluster moves back to the character's start. The last
  selection static text published (`Op::Select`) is set as the page's
  selection, again when the text it lies in is written or its element moved,
  but only while the page's selection is empty, a caret or already in the
  host: a selection of the page's own text stays. A `selectionchange` with
  both ends in such text asks `SetTextSelection` of the nearest node over both that takes it (the
  paragraph, or the selection area), and the page shows the published
  selection again until the node publishes the new one; the published
  selection itself asks for nothing.
- **A live region enters the page empty.** A browser reads out a change to
  a live region it has seen, not one inserted with its text, so an element
  that is `aria-live` polite or assertive and created or replaced with text
  is created without it (`hold_live_text`) and given the text its node holds
  then once the page has rendered it: each region counts two animation
  frames of its own (`FrameWait`, `count_frame`), whichever callback of its
  frame created it, and a published selection in its text is shown again
  once it is written. That covers an announcement published before the host
  existed (the announcer nodes of ADR-0204 §4 are live regions) and a live
  region the tree adds with its content. A region removed before then is not
  written; a background tab runs no frame, so its regions are given their
  text when it is shown again.
- A panic in a DOM listener traps the instance (wasm32 aborts), so no listener
  needs an OS-entry boundary. The browser reports no screen reader's cursor:
  `ASSISTIVE_FOCUS` is `Unreported`.

`a_node_is_described_as_its_element`,
`a_node_the_browser_must_act_on_is_its_native_element`,
`a_text_field_is_a_native_field_of_its_kind`,
`an_offset_in_the_text_is_a_run_and_a_character`,
`a_paragraph_s_text_is_its_runs_and_its_offsets_their_positions`,
`the_page_shows_the_published_selection`,
`a_live_node_is_a_live_region`,
`each_update_becomes_the_dom_operations_it_needs`,
`a_scroller_scrolling_replaces_its_children`,
`an_update_that_cannot_stand_is_refused_and_changes_nothing`,
`a_field_shows_the_store_s_text_as_the_browser_holds_it` and
`an_edit_of_the_shown_text_is_an_edit_of_the_store` pin the mapping on
Linux. In headless Chrome,
`the_tree_reaches_the_dom_once_the_placeholder_is_activated`,
`a_click_on_an_element_reaches_the_action_listener`,
`a_click_on_the_text_of_a_card_presses_the_card`,
`a_link_is_an_anchor_whose_click_is_the_node_s_action`,
`moving_a_slider_s_input_asks_the_node_for_its_value`,
`scrolling_a_scroller_asks_the_node_for_its_offset`,
`a_focused_text_field_is_edited_through_its_element`,
`the_store_goes_back_to_the_canvas_when_the_field_goes`,
`a_control_the_focus_moved_to_keeps_it_from_the_fallback_editor`,
`the_canvas_keeps_the_focus_a_field_left`,
`a_field_the_focus_moved_to_takes_the_hidden_editor_s_focus`,
`a_field_keeps_the_line_breaks_it_cannot_show`,
`a_textarea_s_line_feed_is_the_store_s_crlf`,
`a_field_s_selection_keeps_its_direction`,
`the_page_s_selection_is_the_selection_of_static_text`,
`a_live_region_is_given_its_text_once_rendered` and
`the_semantics_host_stays_over_the_canvas_when_its_container_scrolls` drive
constructed events. No screen reader has read the host.

### The Windows display snapshot is cached and invalidated, not sampled per turn

The host reads the snapshot on every owner turn, and one sample costs an
`EnumDisplayMonitors` pass, a `QueryDisplayConfig` and a few
`DisplayConfigGetDeviceInfo` calls. `WindowsDisplays` therefore answers from its
last sample until a flag set by `WM_DISPLAYCHANGE` or a `SPI_SETWORKAREA`
setting change (both on the hidden broadcast receiver, whose
`DisplayBroadcasts` subscriber handles nothing else of the display: it sets
the flag and wakes the owner, because the message can arrive inside a COM
call), or a window's `WM_DPICHANGED` says the displays may differ. The flag is cleared before the read, so an invalidation that lands
during a sample survives it.

The refresh period is the path's `targetInfo.refreshRate` rational, converted
through `RefreshPeriod::from_ratio` so 60000/1001 stays exact. A monitor whose
path has no rate (0/0) or has no path takes `EnumDisplaySettingsW`'s
`dmDisplayFrequency`, where 0 and 1 mean unknown. `QueryDisplayConfig` passes
`QDC_VIRTUAL_MODE_AWARE` only with the `Since<QdcVirtualModeAware>` proof `WindowsBuild`
hands out for build 18362 and later; the build comes from `RtlGetVersion` once
and lives in the source, not in a `static`.

A window's display is the sampled monitor whose handle equals
`MonitorFromWindow(MONITOR_DEFAULTTONEAREST)`, resolved through that monitor's
native key. The lookup reads the last sample and never takes one, because the
host calls it while deriving window displays from a snapshot it already
accepted. A handle the sample lacks (a monitor plugged in since) answers `None`,
never the primary, and invalidates the snapshot once per revision (a repeated
miss costs nothing), so the next owner turn samples it. The window's display
is a field of its state snapshot, read again on `WM_WINDOWPOSCHANGED` (the
default procedure derives `WM_MOVE` and `WM_SIZE` from it) and on
`WM_DPICHANGED`, which holds publishing until the new rectangle has landed.
An equal sample keeps the revision, so a drag on one monitor announces no
display change, and a move across monitors of different DPI announces one
snapshot per change. Tests: `display::windows::tests` and `ndk::tests`
(pure), `display_change_message_invalidates_the_snapshot_and_wakes_the_owner`
(in `src`, it counts samples, as do the DPI and work-area rows) and the
native contract rows `refresh_is_the_rational_active_mode`,
`window_display_is_a_display_of_the_snapshot`, `a_dpi_change_publishes_the_new_scale_once` and
`moves_within_one_monitor_keep_the_display`. A transition between two monitors needs a second monitor and
is not a CI row; it ran by hand (see
`docs/platform-parity.md`). Unplugging a monitor on Windows was not run.

### A window's position is a point of its display, converted through that display alone (ADR-0364)

A `WindowPosition` names its display and is measured in that display's logical
pixels from its corner, so a host converts it through the display it names and
never through the window's own scale: the same position lands on the same
pixel whichever display the window is on, and a position read back converts to
the corner it was read from.

- **Win32 and X11** lay their desktop out in device pixels, and share
  `window::desktop::DisplayFrame`: the display's published `DesktopOrigin`
  (device pixels there) and its scale. `to_desktop` is `origin + snap(at ×
  scale)`, refused past the `i32` range; each host refuses past its own range
  too (Win32's `DEVICE_COORDINATE_LIMIT`, X11's signed 16 bits), as
  `PlatformFailure::OutOfRange`, never saturating. `position` is `(pixel −
  origin) / scale`, in which a difference of two `i32`s is exact.
  `display_of_rect` names the display holding the largest part of a device
  rectangle, the first of equals, else the nearest (Win32's
  `MonitorFromRect(MONITOR_DEFAULTTONEAREST)`), in 128-bit area and distance.
  A Win32 window's outer position is measured on its `MonitorFromWindow`
  display; the rectangle a maximized, minimized or full-screen window returns
  to is measured on the display holding most of it, which need not be the
  window's. An X11 window's display is `display_of_rect` of its outer
  rectangle.
- **Both read the published snapshot** (`HostDisplays::published`, which never
  samples) while they report a window and when they apply `SetPosition`, so a
  position an application read converts back with the same numbers. A
  position whose display the snapshot no longer holds is refused with
  `ApplyError::DisplayGone` before any call; an opening at one is placed by
  the window system.
- **AppKit** measures in points, its screens' logical pixels, and adds or
  takes away the screen's corner (the AppKit section above).
- **The headless host** keeps a window's position on its display and lays its
  displays left to right in device pixels, so `window_at` and the
  accessibility bridge read a window's place on that desktop through its
  display's origin and scale. Maximize fills the display's usable area,
  fullscreen the whole display.

Rows: `a_position_converts_through_its_own_display`,
`a_window_spanning_two_displays_has_one_pixel_and_two_names`,
`a_rectangle_is_on_the_display_holding_most_of_it` (pure), `open_geometry`
(Win32 opening), `a_position_set_on_a_normal_window_moves_it`, which checks the
corner against `GetMonitorInfoW` and `GetDpiForMonitor`, and
`a_position_on_a_display_the_host_does_not_hold_is_refused` (real Win32
windows), `open_plan_places_by_display_origin_and_scale` and
`a_window_is_on_the_display_it_overlaps_most` (X11). Two monitors of
different DPI are not a CI row; the parity source owes the run.

### Windows preferences have a window-independent owner lifetime

`Platform::preferences` reads text scale, animation preference, high contrast,
double-click interval, discrete wheel distances and ordered UI languages before
any user window exists.
Unknown observations remain absent. The owner context holds one WinRT STA entry,
native interfaces and subscriptions. Foreign reads are refused. Direct
`RoActivateInstance` avoids generated process-wide factory caching: recreating a
host after its apartment ended reproduced a stale-factory access violation with
`UISettings::new`. `windows_reads_preferences_before_a_user_window_exists` in
`tests/preferences.rs` exercises successive host lifetimes, refusal, repeated
native reads and subsequent native window creation. Its independent `UISettings`
reader compares the public motion observation with the current Windows animation
setting; merely returning a present value cannot satisfy the assertion.

UI languages use `GetUserPreferredUILanguages`, sharing this source's broadcasts,
cache and retry lifetime (ADR-0173). The private
`languages::tests` injects capacity races and malformed UTF-16
lists that cannot be produced deterministically through the public OS API. It
pins ordered complete tags, count/terminator validation and bounded retries;
failed query outputs never become a preference observation.

The same source samples mouse rectangle/drag metrics at an explicit 96-DPI
bootstrap context without user windows. Those raw observations only invalidate
consumers. Each presentation queries `GetDpiForWindow` and
`GetSystemMetricsForDpi` for its live HWND; scaling a representative window's
metrics cannot reproduce this query. Full double-click dimensions and drag
half-extents remain distinct, and legitimate zero axes are retained. The public
native row compares the projection with independent Win32 reads and checks
foreign-thread and closed-window refusal.

The source is the model the AppKit, Android and Web hosts share
(`NoticedPreferences`, below). Its hidden top-level HWND receives setting
broadcasts outside user-window membership and exit policy; that window and the
WinRT `UISettings` events tell the source of a change and wake the owner, and
never invoke runtime code. A getter that fails leaves its value as the answer
before had it and the others to deliver (`Sample::take`), and the read is retried
as a failed one is. The native message loop waits no longer than the retry,
independently of frame deadlines, and reads then itself; the owner is woken only
for what that read finds, and a stopped owner has no retry to wait for.
`preference_failure_retries_without_a_user_window` injects native-getter errors
and a panic, runs the actual Win32 loop without user windows, and checks recovery
followed by quiet idle. The source goes before its subscriptions are removed, and
their captures hold it weakly, so an event the system still sends wakes nobody
(`a_notice_of_a_source_that_is_gone_wakes_nobody`,
`a_receiver_the_os_keeps_stays_registered_and_inert`).

`setting_messages_wake_the_owner_without_a_user_window` sends a message to the
platform's own native receiver and checks owner delivery and teardown. It does not
change OS preferences or establish actual OS-generated notifications, value-change
delivery or retry after a failing owner consumer. Those remain
pending under ADR-0172. The headless row checks that absent observations do not
claim OS defaults.

`native_setting_message_replaces_the_cached_observation` strengthens the native
message proof: an injected answer seeds a distinguishable scale, then a message to
that exact receiver must cause a real OS read on the registered owner callback.
Without the notice the source keeps the seeded value and the test fails.
The OS configuration is never changed; this proves message-to-observation delivery,
not an actual OS preference change or a rendered native application's update.

### Native gesture sampling follows public API refresh limits

The browser is read by the model the Windows, AppKit and Android sources are
(`NoticedPreferences`, below): each media query's `change`, the window's
`languagechange` and the size of the text-scale probe tell the source, wake the
owner on a later microtask, and the owner's turn reads everything once. A turn
with nothing said asks the browser nothing
(`a_turn_asks_the_browser_only_after_an_event`). The regional formats have no
event of their own; a reader changes them outside the page, so its return
(`focus`, `visibilitychange`) is a notice too. No observation depends on a
canvas.

The reader's text scale is no script value either. `preferences::web::text_scale`
keeps one hidden element beside the page's body, as wide as `font-size: medium`
and as high as `env(preferred-text-scale)`, and a `ResizeObserver` on it: the
first is the font size chosen in the browser, the second the system's text scale
on a phone, and on a page that opted in with
`<meta name="text-scale" content="scale">` the two together. The page's own font
sizes move neither, and an element a script removed is put back at the next read
(`a_pages_own_font_size_is_not_the_readers_text_scale`,
`a_changed_text_scale_wakes_the_owner`,
`the_measured_element_survives_the_page_and_leaves_with_the_loop`, in a real
browser).

The WASM case `browser_motion_observations_wake_replace_and_retire_their_owner`
covers the source's initial observation, delivery, replacement and retirement
through a controlled JS boundary. It is not an actual OS-setting change test.

The same host observation set also reads motion. AppKit reads
`NSWorkspace::accessibilityDisplayShouldReduceMotion`. Shutdown and unwinding
fence the signal before retiring that source. Initial native observations,
foreign-thread refusal and reentrant retirement without a user window need a
macOS main-thread process; local cross-compilation does not establish them.

Android reads `Settings.Global.ANIMATOR_DURATION_SCALE` through the
Activity's ContentResolver during preference sampling, validates it before
publication, and leaves geometry-only queries independent of that setting.
UIKit retains both bold-text and reduced-motion notification tokens on one
owner; notifications only wake that owner, which samples the getters and checks
admission before publishing. Successful registrations acquire ownership
immediately so partial registration unwinds retire earlier tokens. Closure makes
all callbacks inert before taking tokens out of the borrow and removing them.
These sources feed the existing ADR-0172 delivery path and ADR-0195 projection.
Local cross-target clippy compiles these native paths; it does not execute their
OS getters or external-setting notifications.

Linux owners use one Settings portal connection on the existing background
executor. The calls are awaited there, but the connection's own I/O runs on
zbus's `zruntime` thread: the workspace builds `zbus` without its `tokio`
feature, so a capability crate that talks D-Bus reaches no Tokio (ADR-0154 §1),
at the cost of that one extra thread. A `zbus` service handler runs on that
thread too, outside any Tokio runtime. Setting and service-owner subscriptions precede the initial read;
the accepted snapshot is committed before waking the owner. Initial bootstrap
waits at most 500ms before the bootstrap (`AppHandler::ready`); unavailable or stalled observations stay
unknown and can recover later. No D-Bus call runs in the frame path.

One `ReadAll` call reads every observed setting, and its answer is accepted as
one snapshot, so no turn of the owner sees half a theme change. A
`SettingChanged` signal is only a reason to read: `xdg-desktop-portal` passes on
the signals of every backend, and the one that sent it need not be the one whose
value the portal answers. A read answers every signal queued before it, so a
change that signals ten settings costs one read as it starts and one as it ends
(the `theme` case). Where two backends have a namespace the portal lists it
twice, the preferred backend's first; the first value of a setting wins, as in
the portal's own `ReadOne` (`second-backend`).

`preferences::linux::settings` says what the values mean. Unsigned
`org.freedesktop.appearance/reduced-motion` maps 1 to Reduce and other values to
NoPreference; without it GNOME's `org.gnome.desktop.interface/enable-animations`
answers, and with neither motion is unobserved, as every setting without a value
is. The appearance `accent-color` is an sRGB `(ddd)`; a component outside `0..=1`
is the portal specification's "unset", which clears an accepted accent. GNOME's
`overlay-scrolling` gives the scroll-bar visibility (ADR-0359). The double-click
interval is GNOME's `org.gnome.desktop.peripherals.mouse/double-click` or
Plasma's `DoubleClickInterval` in the `KDE` group of `kdeglobals`, which the
portal gives as text and signals no change of, so a running application may keep the old one until
it starts again. That portal lists only what the user changed: a key missing from the group is back
at its default, while an answer without the group keeps it. An interval of over five seconds is refused, and the title bars of both hosts take the same
interval as content does, 400 ms where none is named. On X11 the interval the settings manager of
the screen names (XSETTINGS `Net/DoubleClickTime`, `preferences::linux::xsettings`) holds over the
portal's: Xfce, MATE and Cinnamon keep theirs outside what a portal reads, and one may still
answer with GNOME's default there. A value of the
wrong type or outside what a snapshot admits is refused and logged, and the
setting keeps what it had. A setting the answer lacks keeps its value while the
same portal answers, and loses it with the first answer after `NameOwnerChanged`
or on a new connection (`Missing`).

The watch never polls. A read is retried on `READ_RETRIES`' doubling schedule,
which runs out, after one that fails in a way that passes by itself (the call
timed out, no reply, the portal's `Failed`), and after an answer with no observed
setting at all: the portal folds a backend that has not started or has gone into
no settings, and the backend's return changes no owner on the bus and sends no
signal. A setting missing beside others that answer, a portal without the
Settings interface and a portal not on the bus (`ServiceUnknown`) wait for the
next `SettingChanged` or `NameOwnerChanged`, each of which starts the schedule
over.
A session bus that does not answer, or a connection that ends before the portal
answered on it, is tried again on `CONNECT_RETRIES`' schedule, which only a
connection the portal answered on starts over, and once it runs out the watch
ends with the observation it has.
Shutdown fences owner admission before cancelling the task, whose state holds
no strong owner/source cycle.

The same read gives `org.freedesktop.appearance/color-scheme`: 1 is dark,
everything else (no preference, prefers light, a missing key) light. It is kept
beside the snapshot, not in it, because brightness is presentation-specific
(ADR-0172): the owner's wake hands the accepted value to each window, and a
window with no theme of its own (X11 always, Wayland without an app
override) publishes it in its window state, a new revision only when it
changed. The two are accepted together, from one answer of the portal.

The snapshot's `brightness` is the user's theme on every backend, never a
value the backend chose for its own chrome, and the handler's `state_changed` announces
it only when it changed. Windows reads `AppsUseLightTheme` and sets the DWM dark
title-bar flag to match it on creation and on each `WM_SETTINGCHANGE` that
changed it, until the app picks the chrome through `Win32Window` or opens the
window with a theme of its own (`Win32WindowOptions::theme`;
`set_theme(System)` hands it back); reading the flag back would report the
backend's own choice. macOS
resolves the window's `effectiveAppearance` against Aqua and DarkAqua, with the
content view's `viewDidChangeEffectiveAppearance` as the change source. iOS
samples `userInterfaceStyle` on construction, on `traitCollectionDidChange:` and
on `didMoveToWindow`, apart from the window metrics: the theme needs neither a
laid-out size nor an attached window. Android reads the
configuration's night mode on `ConfigChanged`, and the Web listens for
`prefers-color-scheme`'s `change`.

The process-isolated `linux_preferences` table runs through public
`X11Platform` owner capabilities with a private session bus. It checks initial
sampling without a window, live changes, unknown values, unsupported observations,
GNOME's keys, two backends, a whole theme change, service replacement, failed-read recovery without
another notification, foreign-thread refusal and reentrant capture retirement.
`libtest-mimic` keeps execution on the main thread and supplies the
Cargo/nextest protocol. These tests execute Linux D-Bus and the X11 host, but do not change a desktop's
actual OS settings or establish live behavior of the other native platforms.

Thread-safe residual handles may outlive the event-loop owner. The last clone
of a runtime the host owns (`NativeExecutor::own`) requests nonblocking runtime
shutdown, so releasing a retired proxy inside another async runtime or inside
the executor's own task cannot invoke Tokio's blocking runtime destructor. This
retains normal runtime cancellation of queued async work; already executing
blocking work finishes independently. `the_last_own_executor_retires_inside_a_task`
exercises both contexts, and the Linux table's `late-proxy` case covers the
actual preference source and stopped host.

AppKit observes `NSEvent::doubleClickInterval` on the application owner lane.
Android observes public `ViewConfiguration` timeouts and physical touch/fling
metrics using the Activity context and its resource density; its presentation
query samples that context again. Neither backend invents unsupported mouse or
touch geometry. iOS and web retain unknown numeric gesture observations.

AppKit posts nothing when the double-click interval changes. The macOS host
wakes its owner on the workspace's accessibility display-options notification
(reduce motion, increase contrast), the current-locale notification (preferred
languages) and the application becoming active, and the owner samples every
value again. The interval therefore refreshes when the user comes back from
System Settings; a change written while the application stays active waits for
its next activation. The observers hold only a weak owner signal and end before
the source, with the platform or at the loop's shutdown. A failed or
unwound read schedules one owner wake at its retry deadline, since no timer
would otherwise come back for it.
Android has no single notification for its observations either. Configuration
values (locales, font scale and weight, density) invalidate on `ConfigChanged`,
whose accepted changes are delivered before subsequent input. `FluiView` reports
the rest: content observers on the animator duration scale, touch feedback,
long-press timeout and high-contrast-text settings, the `UiModeManager` contrast
listener from API 34, and `onApplyWindowInsets`. Each reaches the owner as a view
event that reads again. The view observes only while attached to the window: it
registers in `onAttachedToWindow` and then reports once, so a change made before
observation began is read too, and unregisters when detached and in `detach`,
which clears its handle first. A view that never reaches the window, or that the
native side detaches because it could not keep it, leaves nothing that could call
a freed handle. Nothing samples in its place: the loop reads on its own only on
its first turn, after `Start` and at a due retry (`poll::LoopReads`), and an
installation that fails or stops short reaches the owner once as
`ViewEvent::Installed` with its `ViewMissing`, which the loop logs. The
long-press timeout is read from its secure setting, since `ViewConfiguration`'s
copy can still be old when the observer fires.

The Windows, Android, AppKit and Web sources are one model, `preferences::read::NoticedPreferences`
(ADR-0378), over what each system supplies (`SystemReads`: the read, the clock,
and `Retrying`, a timer while the application is active on AppKit, the loop's
deadline on Windows and Android, the next notice in the browser, whose read has
no way to fail) and what observes its changes, which the system's part owns. A new
source wakes its owner once, for the first read. The application's turn reads the
source on every wake; the
source asks the system only when a notice came since its latest answer or a
retry is due, and otherwise returns that answer. The Android loop decides which
notices read in `poll::LoopReads::hear` (`ConfigChanged` and a view report read
at once, `Start` at the next turn; `ConfigChanged` and `Start` tell the source
first, and `JavaView::settings_changed` tells it as the view reports, before the
owner wakes); each WinRT event, setting broadcast, AppKit observer and browser
event runs `Notices::notice_and_wake`, which tells the source and wakes the owner,
and does nothing once the source is gone. A value counts as accepted
only when the application confirms
its delivery (`Platform::preferences_delivered`, which `refresh_preferences_with`
calls after `update_preferences` succeeds; required on every host position and
source, an explicit no-op where nothing waits), and only for the latest read's
answer: a re-entrant delivery's older confirmation is ignored. A change read inside the
application's turn (`OwnerSignal::in_application_turn`, not the owner-work part
of a turn) is owed to that turn (`owe_delivery`): delivered, it costs nothing
more; dropped, the turn's end wakes the owner once more, and a second drop of the
same value waits for a notice. A change read anywhere else wakes the owner. One
notice is therefore one owner turn. A failed or panicking read (the panic is
contained in the source and its payload discarded) is retried on `Retries`, 0.5
to 16 s apart six times, then waits for the next notice; so is one that left a
value unread, whose other values hold meanwhile and whose unread ones are named in a warning;
one that read nothing is a failed read. A cold source has
delivered nothing; an initial query error cannot abort platform bootstrap or
publish a fabricated default. The model's tests drive it through `SystemReads`
with the owner signal and its turn in virtual time
(`an_idle_source_never_wakes_the_owner`, `one_change_notice_is_one_owner_turn`,
`application_turns_ask_the_system_only_after_a_notice`,
`a_change_a_turn_drops_is_read_again_once`,
`a_confirmation_of_an_older_read_is_ignored`,
`failed_reads_back_off_and_stop_until_the_next_notice`,
`an_unread_value_keeps_the_others_and_is_retried`); AppKit's getters and
observers themselves run only on a Mac, and `UISettings` only on Windows.
A failed or panicking read leaves the admission's next retry deadline
(`READ_RETRIES`); unrelated owner wakes cannot repeat the getter early, and a
read before the deadline or after the retries ran out returns
`PreferencesDeferred` before native work. A read off the owner thread is refused
before the admission and changes nothing. `bounded_native_read_admission`
exercises the admission through failure, competing admission and recovery after
unwind.

Android API26 public horizontal/vertical scroll factors normalize fractional
axis values to logical pixel deltas exactly once. API21–25 resolve the public
`listPreferredItemHeight` theme attribute through the Activity's display metrics,
without hidden API reflection; this is the public
[AndroidX compatibility path](https://android.googlesource.com/platform/frameworks/support/+/34ede8799a022385ca94a1bc111f978ac2e65f45/core/core/src/main/java/androidx/core/view/ViewConfigurationCompat.java).
These pixel packets bypass discrete wheel preferences. A failed refresh keeps
the accepted logical factors; when no factor was ever observed, an explicit
authored compatibility policy treats each axis unit as one line. That fallback
does not claim an OS factor. `android_axis_factor_policy` runs the actual portable
cache/normalization seam and covers API selection, fractional values, failed
refresh, recovery and invalid projection. It does not prove execution on an
Android device. The AppKit/Android native sources require device validation in
addition to cross-target type checking.

### Android text weight shares the Activity preference source

The preference aggregate reads `Configuration.fontWeightAdjustment` through the
Activity's resources on API31 and later. Earlier SDKs never query the missing
field. Android's undefined sentinel is unavailable, zero is known no preference,
and signed adjustments remain exact until the text consumer applies its policy
(ADR-0174). A JNI error leaves the weight as it was and the read is retried;
geometry-only reads skip this text observation entirely.

`android_text_weight_query_contract` exercises the private production query seam
with unsupported SDKs, undefined and zero values, signed extremes, query failure
and recovery. The public OS interface cannot deterministically inject SDK levels
or field-query failures, which is why this seam is tested privately. Removing
either SDK admission or sentinel handling makes its corresponding case fail.
This portable test and Android cross-target checking do not prove JNI execution
or configuration-change delivery on a device.

### Native Win32 delivery survives message-post refusal

Owner turns ordinarily use the internal HWND's posted message, including inside
native modal loops. If posting fails, the transport signals an unnamed auto-reset
kernel event. The FLUI message loop waits on that event alongside its message queue
and frame/source deadlines, including an infinite idle wait without user windows.
Both paths drive the same owner-turn slot and quit policy. A strong `OwnedHandle`
owner spans every wait; closing admission prevents a retired proxy from posting.
The event contains no callback or UI state and requires no polling thread.
If both the post and kernel signal fail, the caller still receives an error and
OwnerSignal retains its debt. The system's move, size and menu loops and a
third-party modal loop do not wait on this private event; fallback delivery
resumes when FLUI regains its loop. OLE's drag loop does not wait on it either,
but the wake knocks at its pacing, whose delivery drives the owner's turn.

A deadline is a high-resolution waitable timer's (`owner::windows::deadline_wait`),
since a millisecond timeout ends at the system clock's next tick, up to 15.6 ms
late; a system without that timer (before Windows 10 1803) waits by the timeout.
`a_short_deadline_is_met_without_waiting_for_a_clock_tick` holds the median
lateness to 2 ms.

Every other message the host posts to a window of its owner thread carries
accepted work: a hidden or minimized window's frame request, the deliveries
another thread raised for a window, a close the handler granted behind a
running method, the exit policy's request and the low-memory
report. Each goes through `OwnerQueue::post`, and names its window by identity
in its parameters, which the procedure checks. A post to a handle that is no
window of the owner thread is refused (`PostRefusal`). A post the thread's
queue refuses for its quota is handed to the owner signal, which inherits the
event fallback above: once the next owner turn has released its state
(`OwnerSignal::run_outside_turn`), the message is sent, which on the owner
thread calls the window procedure past the full queue, so the procedure answers
it as it answers the posted one and a modal loop it opens still gets owner
turns. A send checks again that the handle is the owner thread's window, so it
never waits on another thread. Nothing is logged where a post is asked for.

Each kind of work a window posts from any thread is posted at most once until
the window takes it (`WindowPost`): a burst of wakes is one frame request
(`FramePost`, as Win32 folds a painted window's invalidations into one
`WM_PAINT`) and a burst of deliveries one `DELIVER_QUEUED`, so neither can
fill the queue, and a refused burst is one item for the owner's turn. Two
posts stay outside `OwnerQueue` because their refusal loses nothing: a system
character the queue refuses back after a keydown runs its default at once, and
a drag start the owner window cannot take is refused to its caller with
`DragError`.

`failed_native_posts_still_deliver_owner_turns_and_quit` injects refusal into
the owner signal's own post (worker admission, reentrant continuation and quit
through the actual native loop). `window_posts_under_a_full_queue` fills the
thread's queue to its quota: a thousand frame requests on a hidden window from
a worker are one frame, a delivery queued without draining reaches the window, and the
last window closed by a command or by a posted close still ends the loop.
`a_burst_of_queued_deliveries_is_one_post_and_one_debt` and
`a_burst_of_frame_requests_on_a_hidden_window_is_one_frame` show the folding,
and `host_event_sources` shows a refused low-memory report sent from the
owner's turn.

### Native Win32 delivers admitted idle deadlines through live window paints

The owner loop keeps admitted deadline delivery separate from the next question
to the application's handler. When due, it invalidates each still-current
window before a new question can abandon a late deadline. A finite message wait
rounds upwards, reserves the infinite timeout sentinel, and drains input and
quit messages without parking again after readiness. A run has one handler, so
the instant alone names an answer; observing no deadline permits later
admission of the same absolute instant. The count of the frames the handlers
produced at delivery is the delivery generation: the same instant re-arms
after every frame
produced since its delivery (`FrameRequestOutcome::Produced` or `Failed`, or a `frame_requested`
that panicked), and never when none was. A frame request no handler runs a
frame for (no window, a window that has let go of its handler, or a handler
that answers `FrameRequestOutcome::Declined`, visible or hidden) is not counted, so
a delivery that reaches no frame cannot spin.
Questions run outside every borrow. A handler whose answer unwinds out of the
loop is dropped contained, so a hostile capture whose destructor panics cannot
replace the first failure.

The bounded native rows `deadline_rearms_independent_windows_without_input`,
`deadline_query_can_close_an_independent_window`,
`deadline_none_allows_same_instant_readmission`,
`deadline_queued_three_times_at_one_instant_gets_three_frames`,
`deadline_no_frame_can_service_does_not_spin`,
`deadline_window_declining_its_frames_does_not_spin`,
`deadline_hidden_window_declining_its_frames_does_not_spin`, and
`deadline_query_unwind_destroys_hostile_captures` belong to
`test_window_lifecycle_contract`. They exercise the native wait and paint
producer, cancellation, independent windows and recovery. They do
not establish GPU presentation, UIA timing or other platform backends.

### Windows identity admission precedes native window acquisition

Backend window identities admit the final nonzero value once, then latch zero
as permanent exhaustion. Both normal windows and owner-control windows reserve
identity before creating a native HWND, so a capacity failure cannot leak an
already acquired window. Catching that failure cannot reissue an old identity.

The row `window_identity_exhaustion_permanently_refuses_retries` of
`identity_exhaustion_acquires_nothing` (`owner/windows/tests.rs`) drives
`WindowIdentity::admit`, the admission `WindowsWindow::try_new` runs around
`CreateWindowExW`, from a local counter with an acquisition that records
native creation, checks repeated refusal and verifies that refused admission
never acquires. This tests the admission boundary, not recycled HWND behavior.
The platform reserves its owner-control identity before it initializes COM or
creates its message-only window; the row `platform_identity_exhaustion_acquires_nothing`
retries an exhausted platform admission and checks that the thread's COM
apartment and the message-only windows are unchanged.

### The Win32 clipboard is served by a thread of its own

Every `WindowsClipboard` read and write is a request to one `flui-clipboard`
thread per process (ADR-0337 §3), started with the first request and never
stopped. The owner thread only queues, into the queue the clipboard thread of
the Apple hosts and Android serves from too (`clipboard::lane`), bounded at
`MAX_WAITING` requests and `MAX_QUEUED_BYTES` of write text (a write that comes
to an empty queue is taken whatever its size); a request past either is refused
`Unavailable` at once. The thread
owns one message-only window (`HWND_MESSAGE` parent) and is the only place
`ClipboardSession` opens the clipboard, always with that window as the owner,
serving the requests in the order they were made, so a read after a write
answers what the write left. Each answer goes to its request's resolver after
the clipboard is closed again. A read whose readers all went away is still
performed: a handle's shared read waits for it whatever its readers do. A
request's patience to open counts from its turn; the wait for its turn is
bounded apart (`clipboard::lane::LONGEST_QUEUED`), past which it answers
`Timeout`. Waiting is a state of its own (`lane::Queued`), which the turn
consumes: a request attempting is never measured against the bound again.
That bounds the turn, not the answer: a request whose turn comes
just inside it still waits its own call to Win32, so the worst case is
`LONGEST_QUEUED`, `PATIENCE` and Win32's thirty seconds.

- **Nothing the thread does not own can stop it.** A request's task (its
  conversions and `tracing` events: a subscriber is user code), its answer's
  delivery and the report of a failure each run contained. The resolver is
  kept apart from the task, so a task that panics still answers its request
  `Unavailable`; the first failure is reported and discarded, a panicking
  report is discarded too, and the thread goes on to the next request.
  Nothing else in its loop runs code it does not own (the window's messages
  cross `os_entry`), so the loop has no failure to restart from; were it to
  end all the same, a request's answer is owed until settled (`PendingReply`), so the
  request at its turn and those queued answer `ClipboardError::Gone` as they
  drop, its channel closes and every later request answers `Gone`, as every
  request does when the thread could not start. A full queue answers
  `Unavailable`, worth a retry.
- **A write is made before the clipboard is emptied.** Every format is
  registered and its global memory allocated and filled first, the text encoded
  into it directly, so a write that cannot be made whole leaves the clipboard as
  it was; after `EmptyClipboard` only `SetClipboardData` itself can fail, which
  leaves the clipboard with what went before the refused format.
- **A list of files goes in two formats.** A `text/uri-list` is written in the
  format of its name, and its local files as `CF_HDROP` beside it, which
  Explorer pastes (`drag::file_drop`); a read takes the list, else the files
  another application copied.
- **Two waits are another process's.** `OpenClipboard` fails while another
  window holds the clipboard (clipboard managers and `rdpclip.exe` open it
  after every change): the request tries again on `clipboard::patience`'s
  schedule and is refused `Unavailable` when its patience runs out (ADR-0337
  §2). `GetClipboardData` of text its owner renders on demand waits for that
  owner's `WM_RENDERFORMAT` answer, measured at the owner's own delay and at
  thirty seconds, Win32's bound, for one that never answers, which answers
  `Timeout`. Both waits happen on the clipboard thread, never on the owner's.
- **The thread pumps while it waits.** Between attempts it waits in
  `MsgWaitForMultipleObjectsEx` on its wake event and its message queue and
  dispatches what arrives: another process's `EmptyClipboard` *sends*
  `WM_DESTROYCLIPBOARD` to the current owner and waits for it.
- **The owner window shuts other openers out.** Win32 refuses a concurrent
  `OpenClipboard` from any other owner, `NULL` included; with a `NULL` owner
  every `NULL` opener of the process counts as the same owner, so another
  thread's `EmptyClipboard` could free a handle a read is scanning.
  Since one thread opens every session, FLUI's own sessions never overlap and
  need no process-wide lock.
- **No COM.** The thread reads with `GetClipboardData`, which needs no
  apartment; `OleGetClipboard` would tie its data object to the calling
  thread's apartment.

Rejected: reusing the owner thread's loop, which waits on another process for
as long as it takes (above) and exists only on the Win32 backend, not while a
headless test drives the process and not before `run`; and a bounded wait on
the owner thread for a worker, which still freezes the owner for the bound and
cannot cancel the worker's `GetClipboardData`.

Tests (`clipboard::windows::tests`, on Windows):
`a_write_and_a_read_while_the_clipboard_is_held_for_a_moment_land_once_it_is_let_go`,
`a_clipboard_held_past_the_patience_refuses_the_write`,
`a_write_that_cannot_be_made_leaves_the_clipboard_as_it_was`,
`a_panicking_subscriber_leaves_the_clipboard_thread_serving`,
`a_read_of_text_rendered_late_never_holds_the_caller`,
`a_read_of_text_never_rendered_in_time_answers_timeout`,
`a_burst_of_clipboard_writes_is_answered_in_full` and
`a_null_owner_open_on_another_thread_fails_while_a_session_is_open`. Each takes
the module's lock and puts back the standard formats it found (text, DIBs, the
file list, the locale), never forcing another owner's delayed rendering of
anything else and never setting OLE's private formats again; a restore that
fails is reported, never panicked on.

### A host clears an expiring entry only while the system still shows it

`NativeClipboard::clear_expired` clears the clipboard for an expiring write's
entry (`ClipboardWrite::expires_after`) only while the clipboard still holds it
(ADR-0363 §3); when to ask is the composition root's rule, not a host's. A
clear is served in order with the writes, so one asked after a write is
checked against what that write left (the X11 thread holds a clear behind a
write that waits for its timestamp). When an expiring write lands the host
records its entry with the system's token; any other write that lands forgets
it; an entry whose token no longer matches is forgotten for good
(`host::clipboard::ExpiringRecord`, the part Win32, AppKit, UIKit, Android and
the in-memory clipboard share).

- **Win32.** The token is the sequence number with the owner, read after the
  write's session closed, since closing a session that changed the clipboard
  moves the number once more; a clipboard the thread's window no longer owns by
  then lost the entry, and nothing is recorded. The owner is read before the
  number, so a copy landing between the two reads moves the number past any
  stamp that could equal it. The clear reads the stamp and empties the
  clipboard inside one session, which no other process can change.
- **AppKit and UIKit.** The change count, which moves when the pasteboard
  changes hands. The check and `clearContents` (`setItems:` on UIKit) are two
  calls: a copy made between them is cleared too. UIKit also sets
  `UIPasteboardOptionExpirationDate`, so the system removes the item at its time
  after the process too.
- **Android.** A writer mark (the process's random hash seed) and the entry's
  number in the clip description's extras; the clear reads the description and
  clears in a second binder call. Without input focus the system hands no
  description: `ExpiredClear::Unseen`, which the composition root asks again when
  the application is next in front (`ExpiryClearing::AtTimeOrInFront`).
- **X11.** The window gives the selection up at the time it took it, which the
  server ignores once another client took it later: one step of the server.
- **Wayland.** The entry's source is destroyed; the compositor serves requests
  in order, so a selection another client set first already cancelled it.
- **The loop's end.** Win32, AppKit, UIKit and Android queue the clear and wait
  for it within the bound they are given, since the system's clipboard outlives
  the process; X11 and Wayland answer `NotHeld`,
  since the selection ends with the connection the loop releases.

Tests: `an_expiring_entry_is_cleared_only_under_its_stamp` and
`an_expiring_entry_clears_only_while_the_clipboard_still_holds_it` (Win32, the
second on the real clipboard, saved and put back),
`an_expiring_entry_is_given_up_only_while_the_clipboard_still_holds_it` (X11),
the expiring step of `wayland_clipboard`'s `the_selection_crosses_between_clients`,
`an_expiring_entry_is_cleared_only_while_it_is_still_there` and
`a_record_forgets_an_entry_its_token_no_longer_matches`.

### Win32 callbacks live in the window's owner-thread context

`WindowsPlatform`, `WindowsLoop` and `WindowsWindow` are neither `Send` nor
`Sync` (ADR-0327 §5, pinned by `assert_not_impl_any!` beside each), so every
registration, command and teardown they take runs on the thread that created
them, and none of them carries a thread check or a cross-thread fallback of its
own. What crosses a thread crosses by its type: the owner signal's wake and
`OwnerPost` (a message to the owner window while it exists), the frame and delivery
posts a window makes to itself, the surface target, the pacer of a modal loop.

- **Storage.** A window's handler lives in its `WindowDelivery`, an
  owner-thread slot the window shares with its `WindowContext`; it is set
  when the window opens, never registered later; what the loop holds for the
  application (its handler's `AppDelivery`) and the input position's keyboard
  layout callback live as
  `Rc<RefCell<AppHooks>>` in the `OwnerControlContext` of the owner message
  window, shared by every window context; the owner-turn callback lives in that context's `OwnerTurnSlot`.
  Both contexts sit behind `GWLP_USERDATA`, are reached only through the
  owner-thread gates (`with_window_context_checked`, `OwnerControl::shares`),
  and are freed by `WM_DESTROY` / `WM_NCDESTROY` on the owner thread, where the
  loop's `OwnerControl::close` and the last wrapper's drop destroy their
  windows. The gates keep their thread check, because the slot is a raw pointer
  and the handles another thread holds reach the same window handle. What the
  window procedure records of a window (bounds, scale, visibility, focus) is a
  `Copy` record in an `Rc<Cell<_>>` the wrappers and the context share
  (`window/windows/record.rs`): an update takes the record and returns the next
  one, so no read or update holds it
  (`a_read_inside_a_record_update_sees_the_last_record_set`); the exit policy's
  coalescing flag is a `Cell` as well. The COM apartment is an
  `Rc<ComApartment>`, and every COM user of the thread that can outlive the
  loop holds one: each window's wrapper and context, its drop-target
  registration, its text services and its touchpad viewport
  (`a_window_that_outlives_its_platform_revokes_its_drop_target_inside_com`).
  A drag source holds none: its `DoDragDrop` runs from the owner window, which
  lives no longer than the loop that holds its own `Rc`. The COM objects the
  host implements are the exception to `!Send` (ADR-0419): COM may call one,
  and release it for the last time, on any thread, so every `#[implement]`
  type of the crate's sources is `Send + Sync`, with a static assertion beside
  it. What one holds of the owner thread's state (the drop target's cells, the
  data object's provider, the text store's document) is a `ComState`
  (`owner/windows/com_state.rs`), a key into the owner thread's table. A
  method that asks for that state on another thread answers
  `RPC_E_WRONG_THREAD` and reaches none of it
  (`a_com_objects_state_answers_its_own_thread_and_refuses_another`,
  `a_drag_object_called_on_another_thread_is_refused`, the text services'
  "called on another thread" case); a method that needs none (the data
  object's format questions, its identity) answers any thread. State released
  on another thread runs no destructor there: the owner drops it the next time
  it makes or reads a slot, and leaks it if it never does
  (`state_released_on_another_thread_is_dropped_by_its_owner`). Plain data is
  held thread-safe instead: the format enumerator's `Arc` and atomic index
  (`a_format_list_hands_each_format_out_once`), the viewport handler's channel
  sender (`a_handler_callback_queues_its_reading`).
- **Refusal.** A registration on a window that is gone, or on a handle the OS
  recycled for another window, is refused, and the callback is dropped right
  there. Whether a handle still names its wrapper's window is
  `hwnd_affinity::handle_names` (`Nothing`, `AnotherWindow`, `ItsWindow`): the
  window's thread against the one that created it (which keeps the answer in
  this process), its class and its slot against what the wrapper installed,
  never the caller's thread
  (`a_handle_names_its_wrappers_window_only_while_its_slot_is_the_wrappers`).
- **Restore through the call point.** Dispatching the window-event or
  keyboard-layout handler goes through `owner::call_point::call`: it is taken
  out of its slot, run with no borrow held, and put back only if the slot is
  still empty. A handler registered while it ran — including by itself — wins,
  the rule `OwnerSignal::drive_in` already follows.
- **Icon.** The context keeps the application's icon beside the two handles made of it, one at
  `SM_CXSMICON` for the caption and one at `SM_CXICON` for the taskbar, both at the window's DPI,
  and makes both again when the DPI changes: Win32 would scale one handle to every size
  (`a_window_shows_its_icon_at_the_sizes_of_its_dpi`). A handle is replaced by `WM_SETICON`
  before the old one is destroyed, and the window's retirement gives it back its class's icon
  before the context goes. The class carries the executable's first `RT_GROUP_ICON`, the one
  Explorer shows (`a_modules_icon_is_the_first_of_its_resources`).
- **Quit order.** The run's teardown destroys the owner window, tells the
  application's handler it quits (once, its panic contained), then releases
  the handler: it drops contained, or stays alive when the teardown runs
  during an unwind. The owner hooks the delivery holds weakly are declared
  before the teardown guard, so they outlive it.

Tests (CI only type-checks Win32, in its full lane; the nightly `windows-latest` run executes them): the owner-affinity refusal order is pinned
by `refusal_precedence_is_gone_then_foreign_thread_then_class_then_slot`
(`owner/hwnd_affinity.rs`), and the callback panic and re-entrancy rules by
`tests/window_callback_unwind.rs` and `tests/handler_reentry.rs`.

### Each Win32 window owns its text services, activated at creation and deactivated by `WM_DESTROY`

A window's TSF connection (`text::windows::TextServices`, ADR-0135 §3) lives in the text
feature's hook on FLUI's window class (`text::windows::Tsf`, a `WindowTable` by the window's
identity), activated on the owner thread once the window's context is installed (the class's
hooks hear the hook's `created` first, before the drop target and the precision touchpad; TSF's
calls read the window's `WindowScale`), so the host exists
before any field can focus; a lazy activation would put the first `ITfThreadMgr::Activate`
inside a focus change, under owner code. A failed activation leaves `None` and the `WM_CHAR`
path; a window a message of the activation destroyed fails its open
(`a_window_destroyed_during_activation_fails_the_open`). The hook deactivates it at the
window's `Closed` step, which `WM_DESTROY` tells after the close callbacks (the presentation's close unfocuses its field through the still
active host) and before the context retires; the shutdown is a host operation, so one that
arrives inside a TSF call into a store waits for that call. Its application-code failures are
logged, contained: the window procedure aborts on a panic. Test:
`a_window_offers_its_text_services_as_its_host`, and the `window destroyed inside a TSF call`
row of `the_text_services_answer_a_completion_for_its_store`.

A field's screen rectangles move with its window, so `WM_MOVE`, `WM_EXITSIZEMOVE` (heard by
the `Tsf` hook before the window's procedure answers them; TSF reads the window's position
from the system) and `WM_DPICHANGED` (told from the window's own handling, once the new scale
TSF reads is applied) tell the focused field's store (`TextStore::screen_moved`), which reports
`OnLayoutChange` by its own notification rule: not while a lock is held or its gate is shut,
since TSF answers with a synchronous lock request. An input method then moves its candidate
window with the text; failures are logged, contained
(`a_moved_window_tells_tsf_its_layout_changed`, a move under a held lock included).

### AppKit reopen signals use a loop-owned serialized callback pump

The owned application delegate implements
[`applicationShouldHandleReopen:hasVisibleWindows:`](https://developer.apple.com/documentation/appkit/nsapplicationdelegate/applicationshouldhandlereopen(_:hasvisiblewindows:)).
It always returns false: FLUI owns window policy and does not ask AppKit to create
an untitled document. Both visible-window flag values deliver the same existing
reopen, which the application's handler hears (`AppHandler::reopen`). Apple's flag
counts miniaturized windows as visible; it is
not a substitute for presentation visibility or frame eligibility.

The Objective-C method only records a signal and schedules weak loop control.
A pending count, queued flag and active guard serialize owner-lane delivery,
including callbacks that pump nested native events. Starting-phase signals wait
until the loop runs. The registration current at delivery receives each signal;
a replacement installed before that turn receives it. During delivery, callbacks
are called through the call point outside locks and restored only if no
replacement exists and quit has not been requested. Active remains set through
callback destruction, so a nested signal is retained until its predecessor's call
and cleanup finish.

Explicit quit fences registration, delivery, restoration and window admission
immediately, including before deferred termination evaluation. Old delegates
reference only their old loop; stopped loops cannot act on a later run. Handler
replacement/destruction happens outside locks, preserving the existing
handlers-then-state lock order. Callback, destructor and native/dispatch boundary
panics use hostile-payload-safe containment; a panicking registration does not
prevent another pending signal from reaching its replacement or restored slot.

A manual macOS run separated direct delegate routing from actual LaunchServices
reopen AppleEvents. The latter invoked `open -a` on the exact running temporary
bundle and required callback and normal return in the original PID. That run
covered the platform signal, not a rendered resident application or a framework
root-window creation API. It needs a macOS host with an active GUI session.

### Headless explicit quit reaches the handler outside platform state

`HeadlessLoop::quit` uses the same discipline as its window close and
exit-policy re-evaluation paths: it marks the loop stopped, then reports the
quit to the application's handler with the state borrow released. The delivery
hears the quit once per run, so a recursive or repeated quit does not reach
the handler again. A handler's panic propagates to the Rust caller after the
state is released. `explicit_quit_reenters_and_reaches_the_handler_outside_the_state_lock`
re-enters the quit from inside the handler and checks the state was not
borrowed (`try_borrow_mut`), so a regression fails the assertion instead of
panicking inside the handler.

The headless loop is owner-local: its state, its windows and each window's
model are `Rc`/`RefCell`, and an assertion beside `HeadlessHostWindow` keeps
it off other threads. What the simulated operating system changes from any
thread, as a native source does (Linux's display thread, its portal
preferences), keeps its own shared lock outside that state:
`HeadlessDisplayControls` and `HeadlessPreferences` are `Send + Sync`, commit
there and wake the owner, while `HeadlessHostEvents` drives notices and session
ends on the owner thread.

### Standalone AppKit stops its loop and returns through Rust cleanup

The application handler's exit policy remains the boundary: `flui-app`
owns UI runtime/service policy; `flui-native` owns window bookkeeping and native
loop actuation. AppKit now implements both policy installation and coalesced,
any-thread re-evaluation. Close callbacks finish before the deferred owner turn
consults the hook. Hooks run outside locks, and both loop phase and window count
are checked again afterward because a hook may open a replacement window.
Reentrant requests get another owner turn; a replaced hook is never overwritten
by restoring the old leased callback. No public policy variant is added.

`LoopOwnership` accepts only a standalone NSApplication: a running application
or existing delegate is rejected before bootstrap or activation mutation. The
constructor merely acquires the singleton. The run scope retains its delegate,
sets Regular activation, and restores the previous policy only while its own
delegate and installed policy are still current. External replacements survive.
A terminate request nobody announced goes into the same deferred quit path and
is answered TerminateCancel, so AppKit does not exit the process itself; a
session end is answered differently (see the section after this one).

Explicit quit bypasses the last-window veto. `stop(None)` plus an application
NSEvent wakes the native wait; quit during bootstrap skips `run()` entirely.
This follows [Apple's stop contract](https://developer.apple.com/documentation/appkit/nsapplication/stop(_:))
and winit 0.30.13's `stop_app_immediately` implementation, read as prior art
(winit is not in the workspace). This is the
standalone main loop contract; nested modal loops and foreign-loop embedding are
not supported by this owner. Physical keyboard/menu wiring is a separate input
concern, not proved by sending `terminate:` in a probe.

Shutdown first closes admission, clears callback cycles and closes remaining
windows on main, then invokes quit once outside locks. Cleanup also runs on
bootstrap error/unwind. User callback/destructor panics are contained per cleanup
step and logged; caught panic payloads are destroyed under containment
(ADR-0281). Resource cleanup after such a panic is
best effort, while the guard still detaches its own delegate.

Native window release now executes inline on its owner, including after the
loop returns, through the same panic boundary used by lifecycle cleanup: a
panic payload is destroyed under containment (ADR-0281)
while ordinary local resource destructors still execute. `windowWillClose:` pins its receiver with an extra retain transferred
to the surrounding autorelease pool before callbacks can drop the final wrapper.
That prevents deallocation under the native close stack. Worker drops remain
nonblocking queued tails; if the owner no longer services them, that existing
fallback can leak native resources and never releases them off-main.

**Verification:** a manual macOS run staged a fresh bundled subprocess per case
with an eight-second kill/reap limit. Cases required post-return, quit,
callback-drop and stack-drop markers, and weak NSWindow references had to be nil
after an explicit autorelease pool drained. Replacement windows had to survive a
later owner turn before being closed; replacement hooks had to actually execute.
Foreign ownership, pre-run/bootstrap quit, bootstrap failure/unwind and quit
panic each had their own case.

### An AppKit window's mode, the host's notices and a session end (ADR-0237)

AppKit has no mode property. `window::apple::geometry::mode` reads a window's mode
from its flags (full screen outranks miniaturized, which outranks zoomed, and a
zoom counts only for a resizable window) and plans the toggles that reach
another mode from those flags. `ModeSequence` orders the commands: a full-screen
or Dock step animates, AppKit ignores a toggle sent meanwhile, and what the
window looks like afterwards is known only afterwards, so a command that
arrives during one, and the rest of a mode whose first step is one, are held
and planned again from the real flags at the step's `windowDid…` notification.
The newest command wins. A step whose notification never comes stops holding
after three seconds. AppKit keeps no rectangle to return to from a zoomed,
minimized or full-screen window, so the backend records the outer rectangle and the content size
just before the window leaves normal mode, and again after a command that gives a miniaturized
window another frame.

A position is the outer top-left on the screen the window is on, in that
screen's points from its corner (ADR-0364). AppKit measures from the bottom-left
corner of the primary screen, so `window::apple::geometry::frame` flips through
the primary screen's height into points from its top-left, and a screen
publishes its corner in that flipped desktop as its `DesktopOrigin` and its
extent and visible frame in its own points. A position is the desktop point
less its screen's corner (`position_on`), and back (`desktop_point`), with no
scale between them: a screen's logical pixels are points. Both read the
published snapshot, so a position an application read converts back to the
same frame; `Platform::open_window` turns the options' positions into desktop
points before the window is built, and one on a screen the snapshot no longer
holds leaves the place to AppKit.

The notice sources (`NSWorkspace` sleep and wake, the distributed screen lock
notifications, the memory-pressure dispatch source) start in `run`, after the
application's bootstrap, and only forward to `SystemNotices`; a wake
marks the displays and every window's state stale first. The distributed centre
is asked to deliver while the application is inactive, and is put back when the
sources drop. The memory-pressure source's handler holds the source and
`Drop` cancels it, which ends that cycle.

A session end is two events. `NSWorkspaceWillPowerOffNotification` asks the
application's handler and `TerminateGate` remembers the answer; the terminate request
that follows is answered `NSTerminateNow` (after the handler hears `Ending`), or
`NSTerminateLater` while the application holds the session end, with the reply
sent when it releases its blocks or after four seconds. The release reaches the
gate as a task of its own on the main queue, never from the stack that dropped
the block. AppKit says nothing when the user calls a log out off, so an
announcement no terminate request follows within ten seconds is reported
`Cancelled`; a Cmd-Q inside those ten seconds is taken for the session end,
which the live checks record. A terminate request with no announcement is an
ordinary quit. The application's quit is not reported for a session end: the
process ends with the session, and the application was told what to save.

### Win32 decides the exit policy on an owner-window turn

A `WM_DESTROY` that leaves the platform tracking no top-level window does not
ask the exit policy itself: it posts one coalesced message to the owner
message-only window, and `Platform::request_exit_policy_reevaluation` posts the
same message (refused once the owner window is closed). Both run on the owner
thread: another thread asks through `PlatformProxy`, whose request reaches the
platform in an owner turn, so the coalescing flag is a `Cell`. The owner
procedure then checks that no window is tracked and no quit is under way, asks
the application's handler through the call point with no borrow held, and
checks the window count again, since the handler may have opened a replacement
window. A handler that panics gets the host's answer (the exit), and its
panic resumes out of `run` once the loop ended, as on every host
(`AppDelivery::exit_policy`). An allowed exit ends the
loop the way `quit` does. A run with no handler bound allows the exit. Deferring the
decision keeps the handler, which re-enters the embedder,
out of a `WM_DESTROY` nested inside
embedder code that closed the window. The native rows in `tests/contract.rs`
(`closing_the_last_window_ends_the_loop`,
`exit_policy_veto_holds_until_a_reevaluation_allows_exit`,
`window_opened_by_the_exit_policy_keeps_the_loop`,
`panicking_exit_policy_ends_the_loop_and_resumes_after_it`) run the real message loop.

### A turn after a handler's panic

**Rule:** what a turn took off the operating system's queue is delivered whatever
a handler does with part of it, and the first panic of the turn is raised
after the last delivery (AGENTS.md "Current forms", `FirstPanic`; ADR-0281
§4). A handler is a window's or the application's, the keyboard layout
callback, or a field's text store. Where a Rust frame waits on the loop (the
headless platform's caller, the X11 and Wayland `run`), the panic then unwinds
out of it. Where the operating system called, an unwind cannot leave the
entry (ADR-0258 §4, ADR-0151 §16): the entry delivers the rest of what it
was handed (a window's FIFO), and then Win32's window procedure ends the
process through `os_entry`'s `AfterPanic::Abort`, while the AppKit and UIKit
entries that run a handler log the panic and answer the operating system
through `AfterPanic::Answer`, so the next event is delivered as before. A
panic reaching the platform at all is a defect of `flui-app`'s handlers, which
contain every application panic (ADR-0258 §4), so the rule decides how such a
defect ends, not whether an application survives one. The keyboard layout
callback's panic on X11, Wayland and macOS and a Wayland field's text store's
follow the rule, like every other handler's.

- X11: `dispatch_events` hears every event of the turn in its own containment
  and raises the first panic after the last (`hear_all`); a feature's
  deliveries to several windows fold the same way. A layout change an event
  notices is told to the callback at the turn's `settle`, after the events,
  so the callback's panic costs no key or state event of its turn.
- Wayland: `turn` runs the input's, the clipboard's and the drag's deliveries
  and each window's settle in one `FirstPanic`, and the input delivers every
  recorded wire, each window's share of an input, the capabilities and the
  layout callback in one too.
- Headless: a handler's panic resumes into the test's call after the queued
  tail is heard (`AppDelivery`, `WindowDelivery`).

Tests: `a_panicking_method_keeps_the_first_panic` (headless,
`tests/app_handler.rs`), `window_handler_obligation_table`, the row "a layout
callback registered twice is replaced" (headless),
`a_window_follows_its_focus_when_a_handler_panics_at_its_loss` and
`a_panicking_layout_callback_costs_no_key_of_its_turn` (X11,
`tests/x11_input.rs`) and `a_handlers_panic_leaves_the_rest_of_the_turn_delivered`
(Wayland on Weston, `tests/wayland_input.rs`); a second layout callback
replaces the first on X11 and Wayland too
(`a_second_layout_callback_replaces_the_first` in both files).

### The surface-availability signal is a handler method, not a polled query

**Rule:** a backend that learns the GPU surface's native backing is about to go
away must say so through `WindowHandler::surface_changed(SurfaceChange::Release)`
**before** the handle behind any surface built from it dies, so the presentation
can drop that surface at the right moment. A backend that never emits the signal
is harmless: the surface is never released, which is the pre-#1146 behavior. A
backend that emits `Release` and never `Rebuild` is not harmless, because the
presentation stays released, every later frame is a skipped one, and the window
paints nothing forever.

**Choice:** a required method of the window's handler (ADR-0254 §4), called through
the window's `WindowDelivery`, in the same FIFO and through the call point as the
rest of what the window delivers. `Release` means "release the surface before this
call returns"; `Rebuild` means "a surface valid for the handle available now must
exist", which the runner acts on unconditionally rather than by comparing it
against what it already holds — that statelessness is the point, since a `Release`
can be lost and an "already present, do nothing" rule would then keep a surface
built from a dead window for the rest of the process's life. `SurfaceChange` has
these two directions and no third: a third state of the *surface* belongs in its
own method, per ADR-0035's split of this family by signal rather than by arity.
Android and the Web emit it. Android's `Stop` and `TerminateWindow` send `Release`,
`Start` and `InitWindow` send `Rebuild` — `owner/android/looper.rs`'s module doc
carries why that pair, and not `Stop` alone, is the correct mapping; `Pause` keeps the
surface, since a paused Activity that stays on screen keeps drawing (ADR-0366). The Web sends
`Release` on `webglcontextlost` and `Rebuild` on `webglcontextrestored`: the canvas stays, the context behind it is gone, and
whatever was built on it must be rebuilt once the browser gives one back. The loss is
cancelled with `preventDefault` — without that the browser never restores the context —
and a browser that never restores it leaves the page without a surface, which is all the
page can know. A lost WebGPU device is not a surface event, so it does not use this
signal; the GPU context marks it lost and wakes its owner (`GpuContext::on_device_lost`).

**Alternatives considered:**

- A polled query on the window (a `surface_is_available()` the runner reads each
  iteration). Rejected: a poll cannot carry this deadline. The drop has to happen
  while the native handle is still valid, which on Android means inside the
  `TerminateWindow` callback; a query consulted at the next loop iteration reports
  a window that is already gone.
- A `#[non_exhaustive]` parameter. Rejected: every consumer of this signal
  branches on two states, and a variant added later would reach every handler
  as a wildcard arm that does nothing.
- Delegating the surface to the platform, the shape Leptos reaches on Android by
  hosting a Tauri v2 WebView. Rejected as unavailable rather than inferior: it
  requires giving up the adapter, the swapchain, and any ability to composite
  native-rendered content into the framework's own UI. It would not escape the
  problem either, since a wgpu surface inside a WebView is canvas-backed and
  wgpu's wasm backend does not recover from `webglcontextlost`.

**Elsewhere:** unlike winit and bevy, which key only on `InitWindow`/`TerminateWindow` (winit's Android backend forwards nothing for `Start`/`Stop`), this backend keys on `Stop`/`Start` as well: the window pair is where the handle actually dies and returns, and the lifecycle pair is where the framework is told the app is going away, so emitting on both is the more conservative choice, at the cost the trade-off below books. Flutter's `SurfaceProducer.onSurfaceCleanup` is the same contract under another name: a signal before the surface's destruction, because another thread can still touch the surface after an after-the-fact callback (ADR-0063 names both spellings).

**Trade-off:** releasing on `Stop` unconditionally makes the cost per-edge rather
than per-defect. Android maps `false` to both `Stop` and `TerminateWindow` and
`true` to both `Start` and `InitWindow`, and the seam attempts a recreation on
every `true`, so every `Stop`/`Start` pair pays a release, a create/configure,
a lane generation mint and a full repaint — including the stops where the native
window was never destroyed. A dialog over the activity or a multi-window
deactivation only pauses it, and pays nothing. A second `true` over a surface still held on the same window is not
paid twice but refused: Vulkan allows one `VkSurfaceKHR` per `ANativeWindow`, so
the second create fails, the held surface stays, and no second mint or repaint
follows (ADR-0063 decision 6 books what that refusal costs under the vendored
`wgpu-hal`, and marks the ordering that could produce it as unverified). Dropping
a configured `wgpu::Surface` is
not cheap either: it reaches `vkDeviceWaitIdle` before destroying anything, which is
an unbounded wait on whichever thread runs the callback. That is why the release is
a synchronous, surface-only operation that performs no lane handoff, no probe and no
submit, and why the `TerminateWindow` release that follows `Stop` in the ordinary
cycle is an idempotent no-op — while its caller holds the raster lane's guard across
it by design, so the wait does happen with the lane held.

**Unasserted:** the order against the handle's death is pinned by no test. The
headless window's `simulate_surface_change` drives the platform's own dispatch to
the handler (`surface_changed` is a required method, so no backend can drop it
silently), and the delivery's ordering rows pin the call itself. The Android arms themselves are
**type-checked by CI's `cross-typecheck` job and executed by nothing**: no gate
on this host runs the Android backend, so their mapping is an inference from `android-activity`'s
documented contract, recorded rather than measured.

### A frame comes only when one is asked for, and every stoppable producer stops without one

**Rule:** a host whose frames come from a producer it can stop (Android's
looper turn, iOS's `CADisplayLink`, the page's `requestAnimationFrame`) runs
that producer only while the window owes a frame. The record of what is owed is
one type, `owner::frame_demand::FrameDemand`, on all three. A request from any
thread marks it, and only the first request since the last frame wakes the
producer. The producer takes the mark before the frame runs, so a request made
during the frame is served by the next one, and an older wake never clears a
newer request. After a frame that left nothing marked, the producer stops.

**Choice:**

- **Android** wakes the looper on the first request, and the looper turn takes
  the mark only when it can deliver the frame.
- **iOS** pauses the link after a tick that left nothing marked. Its requester
  resumes the link on the main thread: inline from there, otherwise through the
  main queue. The lifecycle hold (background, no published attachment) is
  separate from the demand, and a release always owes a frame. A wake deadline
  that came due is a frame request to the scene window, made once and armed
  again only after a frame ran (`owner::wake_deadline::WakeDeadline`, the
  Win32, X11 and Wayland loops' rule). No owner turn need follow a native
  delivery (a display-link frame, a touch batch), so every run of a scene
  window's deliveries, one that unwound too, ends by posting one coalesced
  main-queue task that asks the handler for the next deadline
  (`WindowDelivery::after_each_run`), which may be one that run left.
- **The Web** loop asks the browser for the next frame only when one is marked,
  or while the refresh estimate is still measuring. The estimate measures for a
  window of intervals from start and after each restart (scale, screen,
  visibility). A request wakes the owner, and the owner's turn resumes the loop.
  The time the loop stood still is not an interval.

The runtime asks through `request_redraw` for every frame it needs (`wake_frame`,
animations, a failed frame the handler asks for again), so a host that waits
for a request never misses a frame the runtime wants. Win32, AppKit, Wayland and
X11 already paint only on request and keep their own mechanisms:
`WM_PAINT`, the display pass, the compositor's frame callback, and on X11 a
window's redraw flag that rings the loop's doorbell. None of them has a producer
that ticks on its own.

**Rejected:** ticking every refresh and letting the runner skip frames that are
not dirty. A still screen then pays a callback per refresh, and on iOS it keeps
the main thread awake. A second, per-host demand record would let the hosts
drift apart.

**Enforced by:**
- `owner::frame_demand`'s `a_frame_is_owed_only_until_a_frame_takes_it`.
- `owner::animation_frame`'s
  `a_turn_goes_on_only_while_a_frame_is_asked_for_or_measured`.
- The estimator table's `measures_until_a_window_and_again_after_a_restart`.
- The wasm32 suite's `web_frames_run_only_while_one_is_asked_for`.

### A frame starts once its window's swap chain has room, as late as its frames allow

**Rule:** a desktop host whose swap chain would make a frame wait asks for no frame until the chain
has room for it, and then none until its time (ADR-0495, ADR-0514), so the owner thread sleeps in its loop, where input, a
wake and the other windows end the sleep, and a frame shows the input read right before it. In
`owner::frame_hold` `RoomWait` holds a frame back and lets it go ahead after a grace, and `deadline_wake`
keeps a wake deadline asleep while no window can start a frame. `owner::counted_room::CountedRoom` counts a
signal that takes room as it is waited for.

A frame on its way to a raster thread's present keeps the room it started with, by its `FrameStamp`:
the thread also presents what ends no frame, a tick of an animation it draws alone and a second
present of one frame. It asks before a tick (`SurfaceTarget::tick_has_room`), which then holds room as
a frame on its way does. `owner::frame_turns::FrameTurns` says whose the next refresh is: not a tick's while a frame of the window comes, which
shows the animation too, until that frame is late for its refresh, or two ticks after it last asked in vain:
the window's thread is busy then, and the ticks go on with the room. It refuses it too while the last frame
that presented is in the chain, until the refresh that shows it. A frame drawn for longer than a refresh leaves the
one before its own to a tick. While a step
of a resize waits for the display it refuses too, or the chain would never be empty. A frame or a tick
that ends without a present gives its room back with no signal, so the target sends the window a message,
which ends the wait in its procedure.

How long before its refresh a frame starts is each window's own (`owner::frame_lead::FrameLead`, ADR-0514): the lead
that costs least by what its frames took lately, where a frame seen a refresh sooner is weighed against a refresh
without a new one at one rate, `Needs::WORTH`. `owner::frame_times::FrameTimes` measures a frame from the moment it could
start until the GPU was done with it (`SurfaceTarget::frame_gpu_time_notify`), so the time a window's frame waited for
another window's on the same thread is in it. When the refreshes begin is what the window's own chain told last, by DXGI's
frame statistics on Win32, the server's completions on X11 and Metal's presented handlers on macOS, so another display's
are not taken for the window's.
What no measure holds, as the compositor's own work or a GPU that tells no time, is learned from the frames that were late
though they fitted their time.

- **X11** counts the presents of the chain `SurfaceTarget::swap_chain_notify` named that the server has
  not completed, with those on their way to it (`window_presents::WindowPresents`). The redraw flag stays
  set, and the completion wakes the loop, which looks again; what ends without a present rings the loop's
  doorbell where a frame waits for its room. Where the server completes none, as under Mesa's software
  driver, a chain that is to wait for the refresh starts its next frame nine tenths of one after the last that drew.
- **macOS** keeps the presents that Metal has not told of (`owner::apple::layer_frames::LayerFrames`): each drawable's
  presented handler says when it was shown, on a thread of its own, and has the window look again on its owner lane. A
  frame is due a whole refresh before it is seen, since the window server composes for one, or two where the presents shown
  say that it needs as many (`owner::apple::server_depth::ServerDepth`). The server gives a drawable back as it takes the
  next present: the layer has room from then on, by the refreshes counted since the last present shown, and no longer than
  until the display should show what the server took. A frame started without room would end in
  `nextDrawable`, which holds the main thread for up to a second behind a covered window; the layer has three drawables
  under `FrameLatency::Low` too, so that one started on a wrong count does not. What AppKit draws for itself starts at
  once.
- **Win32** waits on DXGI's waitable object (`owner::windows::room::SwapChainRoom`). What the window has
  to paint stays the system's to keep, as its invalid region, where every loop on the thread finds it.
  The main loop hides a paint without room (`HeldPaints`) while it asks for its next message and while
  it sleeps, the object beside its messages, and the class's procedure gives the hidden ones back as it
  is entered, before any code of the application's. Where another loop dispatches the paint, and in a
  step of a live resize, the window's procedure waits for room itself for a slice
  (`WindowContext::starts_frame`), serving the messages other threads send, and leaves the paint pending
  when it gets none.
- **A step of a live resize** (`window::windows::live_resize`, ADR-0523) draws the size `WM_SIZING`
  proposes before the window takes it, and `WindowContext::draw_ahead` has it presented between two
  refreshes with time for the window's size to follow (`resize_step::until_shown_with_size`). `WM_SIZE` ends
  the step once the display shows that frame (`WindowContext::ends_step`). `resize_step::NextSize` is what the
  window knows of its next size: while one is coming, whoever reads the window reads that one
  (`proc::sample_state`), and a size that did not come ends the drawing ahead for the drag.
- A resize in place keeps DXGI's object and the room taken of it. `CompareObjectHandles` tells that
  from another chain, whose count starts over, as each chain on a window's layers is. A chain set to hold
  fewer presents takes nothing back from the object, so `CountedRoom::reduce_held` takes it.
- A window that shows nothing (`WindowState::is_seen`) presents nothing, so its frames wait for nothing.

**Rejected:** waiting in the window's procedure always, which is the wait this removes; and leaving
the paint invalid in the queue, since `MsgWaitForMultipleObjectsEx` then returns at once for as long
as the chain is full.

**Enforced by:**
- `x11_presented::a_frame_starts_once_the_swap_chain_has_room_for_it` and
  `a_moving_deadline_sleeps_while_a_frame_waits_for_its_chain`, on a real X server.
- `window::windows::frame_tests`, real windows over a semaphore in place of the chain's object.
- `owner::frame_lead::tests`, `owner::frame_times::tests`, `owner::frame_hold::tests`,
  `owner::windows::room::tests`, `owner::apple::layer_frames::tests` and `owner::counted_room::tests`, where
  `the_ticks_of_an_animation_leave_a_frame_its_room` runs frames and ticks over a display and a chain of
  its own.

### A Win32 window composes its swap chains from a thread of its own

**Rule:** a window's DirectComposition tree lives on one thread for its whole life, and what shows a
layer or moves a native view talks to that thread.

**Context:** a DX12 window goes from one swap chain to the next through layers
([ADR-0500](../../docs/adr/ADR-0500-a-window-shows-a-swap-chain-once-it-holds-a-frame.md)). The raster
slot holds them and may run on any thread, while the tree's COM interfaces are not `Send` and ADR-0323
§3 lets the list of `unsafe impl Send` only shrink.

**Choice:** `window::windows::layers::Composition`, one for a window and one for a popup, is a channel to
a thread `flui-window-layers` that owns the tree and ends with it. `WindowLayers`, the host's
`SurfaceLayers`, is the renderer's hold on it. A layer is a surface handle, which any thread makes and
which goes to that thread to be shown; `show` returns once the commit is made. The visuals of the native
views ([ADR-0577](../../docs/adr/ADR-0577-a-native-view-lies-under-the-windows-surface-and-shows-through-a-hole-the-frame-cuts-for-it.md)
§4) are under the layer in the same tree, and `show` places them in the same commit. A window has one
tree at a time, since DirectComposition takes one target for a window: dropping the layers takes the
tree out of the window before it returns, so the next one finds the window free.

**Rejected:** the tree on the window's own thread, which a raster thread would wait for inside a modal
size loop; and an `unsafe impl Send` over interfaces Microsoft calls thread-safe.

**Enforced by:** `window::windows::layers::tests::a_window_is_composed_of_the_layers_of_one_tree`, on a
real window.

### AppKit's frame source stays the view's display pass, and its re-arm crosses one owner-lane turn

**Rule:** a display-driven backend's produce signal must be able to re-arm itself
from inside the frame it just produced. AppKit discards a `setNeedsDisplay:`
issued while it is displaying the view, so a backend whose only frame source is
`drawRect:` and whose re-arm happens there is circular — one frame, no wake, no
frame. A re-arm AppKit silently drops is worse than a missing feature: the pump
stops with no error, no log line, and a perfectly healthy-looking request behind
it.

**Choice:** the view's display pass stays the frame source. It is the signal
AppKit actually delivers, and the produce contract the engine consumes is
dispatched from it (`owner::apple::macos::content_view`'s `update_layer` →
`WindowDelivery::dispatch_frame`). When a pass is asked for is the window's:
once its layer has room, as late before a refresh as the frame allows
(ADR-0514 §12). The pass reaches the view through
its layer, not `drawRect:`: the view is backed by its own `CAMetalLayer`
(`owner::apple::metal_layer::FluiMetalLayer`, from `makeBackingLayer`), which
wgpu draws into directly and whose drawables report when they were shown, and
a `drawRect:` view's bitmap would cover the drawable after every pass. Such a
view draws through `updateLayer` (`wantsUpdateLayer`), with the redraw policy
set to `DuringViewResize`, the one a `drawRect:` view has: a view that makes
its own backing layer is otherwise never redrawn. Its contents placement is
`TopLeft` (`layerContentsPlacement`, which AppKit maps to the backing layer's
`contentsGravity`, a property it owns on a layer-backed view): a drawable that
is not the layer's size, as a frame not drawn in time for a step of a live
resize is, keeps its own size at the view's top-left corner, where the default
placement stretches it to the layer until the next frame. Contents that are not
stretched are laid out by the layer's `contentsScale`, which the default
placement made irrelevant: the window sets it to the scale its metrics, and so
its drawables, are sized by, when it is made and at every change of its backing
scale (`content_view::set_layer_contents_scale`), since wgpu leaves the scale
of a view's own layer alone. Qt's `QNSView` answers the same placement for its
Metal layer and sets its scale on a backing-properties change; Rune sets the
gravity on the sublayer wgpu makes under winit's view. Type-checked only: no
resize was looked at by eye, and no frame on a Retina display, where a wrong
contents scale would show at twice the size. AppKit's own backing layers
hand their `display` to the view; `CAMetalLayer`'s does nothing, and the view
answers no `displayLayer:`, so `FluiMetalLayer::display` calls the view's
`updateLayer` itself. The in-pass `setNeedsDisplay:` behaviour described below was
observed on `drawRect:`; the same re-arm runs from `updateLayer`, and
`appkit_window::a_redraw_from_another_thread_is_queued_without_waiting` and the
frame pump of a running app pass on it. What changed is the re-arm.
`owner::apple::macos::display_pass` marks the thread for the duration of the frame
AppKit asked for (an RAII guard, nesting-safe, thread-local), and
`window/apple/macos/redraw.rs::dispatch_redraw_request` (the single decision point `request_redraw`
calls) sends the `setNeedsDisplay:` inline at any other moment, but hands it to
the next owner-lane turn when the caller is inside that pass. This is ADR-0039
§4(c) realised on AppKit: the frame transaction is a region the drain gate is
closed for, and a wake arriving while it is closed defers rather than draining.
The deferred turn checks the marker again before messaging AppKit, because a
display pass that opens a nested run loop services the same lane from inside
itself, which the deferral would otherwise reproduce silently. The window holds
the request then and looks again every 50 ms (`NESTED_LOOP_LOOKS`), so that it is
sent once the pass has ended, whether or not anything asks for a frame again.

On macOS a `setNeedsDisplay:` sent from inside `drawRect:` is discarded: the view draws once and never again, whether the request goes to the view or to its backing layer, while the same call deferred to the next main-queue turn draws every frame.

**Alternatives considered:**

- Re-arm through the backing layer (`[view.layer setNeedsDisplay]`). Rejected by
  measurement, not by taste: the layer's `needsDisplay` reads `YES` right after
  the call while the view is still never redisplayed — the flag that survives is
  not the flag AppKit acts on, so it is not a usable signal to test against
  either.
- Move the frame off the display pass entirely (`CADisplayLink`, i.e.
  `NSView.displayLink(target:selector:)` on macOS 14+, or `CVDisplayLink`).
  Deferred, not rejected: ADR-0044 names `CADisplayLink` as macOS's intended
  produce signal, and ADR-0045 (Proposed) keeps macOS on `RasterMode::Inline`
  until the locked `wgpu-hal`'s Metal path stops messaging `NSView`/`NSWindow`
  from the calling thread. Until that lands, the frame has to be able to re-arm
  from where it runs.
- A diagnostic redraw tick in the backend (an `NSTimer`/thread poke behind a
  `FLUI_MACOS_REDRAW_POKE_MS`-style knob). Rejected, not deferred: it contradicts ADR-0353 — the platform paces
  production, a sleep never does — and it pre-empts the `PlatformProxy` redraw
  verb ADR-0045 decision 5 scopes to #559 by shipping a second, private frame
  source. The primer that starts a measurement belongs to the measuring harness.

**Elsewhere:** the Rust macOS UIs that pace on `CVDisplayLink` render directly from the link's callback and never call `setNeedsDisplay:`, so they do not meet the discarded in-pass request that this backend defers. One behaviour of theirs this backend still lacks is the fix for the stall that keeps a cold start from beginning: a single synchronous frame on re-activation.

**Trade-off:** this deferral is AppKit-local, and the same defect had a second
instance on another backend with the opposite sign. Web's `request_redraw`
dispatched the frame immediately and the window's queue drained
synchronously until it was empty, so a frame callback that re-armed
recursed *within* the originating call rather than reaching a browser frame turn;
in the interaction gallery an animation started from a click (a swiped row
closing) re-armed every frame at the same frame time and held the page's thread
for good. Both were the same contract failing: **a redraw request issued from
inside a frame request must be deferred to the platform's next frame turn, not
serviced in place.** Web now serves `request_redraw` from its
`requestAnimationFrame` loop alone, which requests a frame on every animation
frame (`a_redraw_waits_for_the_next_animation_frame` in `tests/web_browser.rs`,
run in headless Chrome). The concept still lives per
backend rather than in a shared place, so a third backend writing a frame loop
has to rediscover it.

**Replacement coverage:** three tiers, because no single one reaches the claim.
`display_pass.rs`'s four tests pin the marker (set inside a pass, restored on
drop, nesting, thread grain). Two always-run window tests pin the decision
without an NSWindow
(`a_redraw_request_inside_a_display_pass_defers_and_never_sends_inline` and its
complement — deleting the deferral branch fails the first, checked by mutation:
with `dispatch_redraw_request`'s body replaced by an unconditional inline send,
that test fails and the other five in scope still pass), because a bare test
process cannot construct an NSWindow at all. The behavioural end-to-end pin was a manual macOS run: a real visible window
on the real AppKit run loop, whose frame callback re-arms the way the engine's
frame does, behind a primer that stops at the first frame so the measurement
cannot be explained by it. With the deferral the window drew every display
frame; with the deferral branch removed it drew once and never again.

### macOS reports the period its display paces at, in the display snapshot

**Rule:** a backend that can tell an embedder the display's refresh period should
report the cadence that display is *running* — not a capability of the panel
and not a generic default. The value is a floor for pacing ("never produce faster
than this", the display snapshot's `refresh_period`), so a rate that is too high paces
against a cadence the display is not running, and a rate that cannot be
determined must be reported as unknown rather than guessed at.

**Choice:** `Platform::display_snapshot` carries, for every `NSScreen`, the
period `display::apple::screen_cadence::refresh_period` decides from three
reports, each reached from the screen via `NSScreenNumber`:

- the rate of the display's *current* mode (`CGDisplayModeGetRefreshRate`),
  made a period by `RefreshPeriod::from_hz`, where it names a cadence;
- where it does not (CoreGraphics reports 0 for a mode it cannot describe, which
  some built-in panels are in, and a 0 turned into a period is infinite), the
  nominal period of a `CVDisplayLink` on that display
  (`CVDisplayLinkGetNominalOutputVideoRefreshPeriod`, a `CVTime` handed to
  `RefreshPeriod::from_ratio`), from a link made for the question and released
  unstarted; `None` when that is indefinite too;
- Low Power Mode (`NSProcessInfo.isLowPowerModeEnabled`, macOS 12, behind the
  gate of `owner::apple::low_power`): while it is on, the built-in panel
  (`CGDisplayIsBuiltin`) has the period of 60 Hz when its own is shorter. A
  ProMotion panel refreshes at 60 Hz there while its mode and its display link
  still say 120, and frames produced at 120 queue behind it. An external
  monitor is not held: a window there shows each frame for several refreshes
  (ADR-0518).

The window names its display in its state snapshot, **cached** in
`MacOSWindowState` beside `scale_factor`: re-read in the handler that already
updates the scale (`handle_backing_properties_changed`, reached from
`handle_screen_changed`), which then publishes the window's state, and seeded when
the platform binds its display registry to the new window, which is safe there
because the window is created at the origin — a point on a screen — so
`-[NSWindow screen]` answers rather than returning nil. Caching is the one place
this diverges from the winit implementation it otherwise mirrors: winit queries
the monitor per call, but here every snapshot reads the display, so it is read
from AppKit only where it can change, and a change invalidates the snapshot. The
window binds the registry before it is shown (`UnshownWindow::show`), so its
first snapshot, published from `windowDidBecomeKey:`, names its display. A screen
is keyed by the UUID of its display (`CGDisplayCreateUUIDFromDisplayID`).

**Alternatives considered:**
- `NSScreen.maximumFramesPerSecond` — rejected twice over. It is macOS 12+, above
  this crate's 11.0 deployment floor, so an unguarded call would crash on 11;
  and it reports the panel's hardware *maximum*, so it over-reports on a
  ProMotion display running a 60 Hz mode — exactly the too-high rate the rule
  above forbids. winit does not use it.
- Querying per call, the way winit does — rejected here for lane safety, above.
- The `objc2-core-video` bindings for the display link — not taken: the three
  functions the fallback calls are declared beside `CGDisplayCreateUUIDFromDisplayID`
  in `display/apple/macos.rs`, and the crate would add a second CoreGraphics
  binding family (`objc2-core-graphics`) next to `core-graphics`.
- Linking `NSProcessInfoPowerStateDidChangeNotification` — not taken: the
  constant is macOS 12's, and a binary that names it would not load on the
  releases below it. Its address is looked up by name
  (`power_state_notification`), as `fonts/apple.rs` looks up a CoreText
  function.
- Measuring the cadence from a running display link, as the iOS host does —
  not taken: Rune reads a ProMotion panel's link at 120 Hz under Low Power Mode,
  so a measurement would not find the 60 Hz either.

**Elsewhere:** the order, the mode's rate first and the display link only for a mode that names no cadence, is winit's. The Low Power Mode hold of the built-in panel at 60 Hz follows Rune, which reads `CGDisplayIsBuiltin` and `isLowPowerModeEnabled` at each change of display; this host also reads the flag again when Foundation posts the power-state notification.

**Trade-off:** the cached display follows the window across screens and backing
changes. A mode change that leaves the window where it is (a user switching
refresh rate in System Settings) is observed too: `DisplayObservers`
(`display/apple/macos.rs`) marks the snapshot stale on
`NSApplicationDidChangeScreenParametersNotification`, and from macOS 12 on
Foundation's power-state notification, and wakes the owner; the next sample
publishes a new revision when a period changed, and each window pushes the
period of its display to its layer's presentation reports at its next frame
request (`sync_layer_refresh`). A display whose mode reports 0 Hz makes a display
link at every sample that follows an invalidation, not at every wake. None of
this ran on a Mac: not a live refresh switch, not a 0 Hz panel, not Low Power
Mode on a ProMotion panel
([Most implemented rows never ran on their environment](../../docs/gaps.md#most-implemented-rows-never-ran-on-their-environment),
[Power-aware pacing and throttling](../../docs/gaps.md#power-aware-pacing-and-throttling)).
The display the rate was measured on has one fixed mode.

**Replacement coverage:** the rule is free-standing and AppKit-free.
`a_macos_screen_paces_at_its_mode_its_link_or_the_low_power_rate` holds its
table: a 120 Hz built-in panel under Low Power Mode paces at 60 Hz, an external
one and a slower one keep their periods, a 0 Hz mode takes the link's nominal
period, and an indefinite, zero or negative one is no period;
`a_mode_with_a_rate_asks_no_display_link` holds that a link is made only for a
mode that names no cadence. The macOS column of
`every_display_source_reads_a_cadence_alike` holds the mode's rate to the same
period every other source reads (non-cadence inputs — zero, negative, NaN,
±infinity — are unknown rather than an infinite or panicking period), and
`macos_shim_keeps_the_period_it_reports_today` holds the common panel rates to
the value the display shim reports. The reads themselves are
FFI. The live path is pinned behaviourally by the same manual macOS run that
pins the frame pump: the period the real backend reported matched the
`CGDisplayModeGetRefreshRate` of an independent AppKit probe on the same
panel. Like every macOS-gated test here, these run
locally only — CI has no macOS test job and `cross-typecheck` is lint-only.

### A macOS window's safe area is what its screen's camera housing covers of it

**Rule:** the safe area of the window snapshot (`WindowInsets::safe_area`,
ADR-0277) is measured against the window's content, so a host publishes how
much of that content an unsafe band covers, not the band's size.

**Choice:** a screen reports the band its camera housing takes as
`NSScreen.safeAreaInsets` (macOS 12, behind the `ScreenSafeArea` gate; below it
a window has no safe area). At every sample the window reads its screen's frame
and insets with its content rectangle, and
`window::apple::geometry::frame::safe_area_on_screen` answers, for each edge,
the length the content and that edge's band share. A window that covers its
screen has the screen's top inset; a window the system keeps below the housing,
and any window under the menu bar, has none. An inset is never more than its
band, and the part of a window past the screen's edge counts for nothing: a
window dragged up onto a monitor arranged above the panel still names the panel
as its screen until AppKit says it changed, and what lies beyond the panel's top
is on the other monitor, not under the housing. That is where the rule departs
from the Web host's (`window::safe_area::within`), whose canvas past the
viewport's edge is scrolled out of sight and counts as covered.
The mode is not consulted: a borderless window laid over the whole screen is
under the housing as much as a full-screen one is. The screen is read at the
sample and not cached beside the window's display: the inset is a function of
the content rectangle, which the same sample reads, and a window is sampled
when it is resized or moved, changes screen or backing scale, and ends a
full-screen transition.

**Alternatives considered:**
- An inset by mode (a full-screen window gets the screen's top inset) — not
  taken: where the system keeps a full-screen window below the housing it
  would pad the window a second time, and it would miss a borderless window
  laid over the screen.
- `NSView.safeAreaInsets` (macOS 11), the view-level value the iOS host reads —
  not taken: on a window whose content fills the frame it counts the title bar
  as unsafe, which is where an application draws its own
  (`WindowFrame`'s application title bar).

**Trade-off:** `auxiliaryTopLeftArea` and `auxiliaryTopRightArea`, the strips
beside the housing a title bar may still use, are not read: the whole band is
unsafe. A change of the screen's insets that comes with no resize, move, screen
change or transition of the window is not seen until the next of those.
Nothing ran on a Mac with a housing, and whether AppKit's full screen puts a
window under the band there or below it was not observed
([Mobile system UI](../../docs/gaps.md#mobile-system-ui)).

**Replacement coverage:**
`a_window_under_the_camera_housing_has_its_band_as_a_safe_area` holds the
overlap against stand-in insets, with a window above, across and below the
screen's top edge, and `screen_safe_area_gate_table` the version floor. The
AppKit reads, and the sample that publishes the inset, are type-checked only:
no test here makes an `NSWindow`.

### AppKit's input method is a route for a `keyDown:`, not a second producer of one

**Decision.** `FLUIContentView` (the owner's `content_view`) conforms to
`NSTextInputClient` (all 11 methods plus `add_protocol`), and `keyDown:` becomes
a gate rather than a direct conversion: while no field has focus
(`ViewText::takes_key_presses`, answered by `TextClient::takes_key_presses`)
it hands the event to the view's input exactly as before; while one does it
hands the event to `interpretKeyEvents:` and emits nothing itself, with
`doCommandBySelector:` handing the events the input method declines back to
the input. `performKeyEquivalent:`, which AppKit asks before the menu bar and
before `keyDown:`, takes the same route and then offers the bar what is left;
`owner::apple::key_route` keeps the order, so that no key is acted on twice
(ADR-0535). The methods turn AppKit's arguments into Rust values and call the
view's `TextView` (`text::apple::macos`), which answers them from the focused
field's store through `text::apple::client::TextClient`, the window's
`TextStoreHost` (ADR-0090): a query runs under a synchronous read lock and an
edit under an asynchronous read-write lock. The table's text position is
`MacOSTextInput`, which binds a view's `TextView` and hands out its store host.

**Why.** AppKit's composition pipeline is entered only by `interpretKeyEvents:`,
which calls *back* into the same view (`setMarkedText:` while composing,
`insertText:` on commit). Calling it alongside the existing conversion would make
one physical press reach the application twice — a `Key::Character` **and** an
edit of the field's store. That is ADR-0044 §3's double-producer defect class, and
ADR-0069 states the contract it violates. The gate makes the focused field the *only*
variable: the pre-existing path is byte-identical at the default, so the
conformance adds no regression surface to a window with no focused field.

**Elsewhere:** winit documents the same rule: with IME allowed the window receives `Ime` events and, during the preedit phase, no `KeyboardInput`; with it disallowed it receives a `KeyboardInput` for every keypress. Its release is gated too, on a different variable: `key_up` queues a `KeyboardInput` only outside a preedit, so a committed character's release still arrives. `key_up` here gates on the same condition expressed in this backend's own state (`TextClient::reports_key_release`, false exactly while AppKit's context holds marked text), so a release inside an open composition is suppressed for the same reason the press was: the application never saw that key go down.

**A composition that ends keeps its text, and AppKit is told.** `unmarkText`
ends the field's composition and keeps what was composed; an empty
`setMarkedText:` ends it and leaves nothing in its place. AppKit's input
context keeps marked text of its own, so when the field's composition ends
without the input method (the presentation completes it for a press, focus
moves, the application edits the composing text) the context is told to forget
it (`InputContext::discard_marked_text`), or its next commit would insert the
composed text a second time. A field that loses focus keeps what was composed
in it (`a_field_losing_focus_keeps_what_was_composed_in_it`,
`completing_a_composition_makes_appkit_forget_its_marked_text`).

**Rejected.** Unconditional `interpretKeyEvents:` (the two-producer defect).
Gating on `-[NSTextInputContext handleEvent:]`'s `BOOL` — the routing decision is
already correct before the call, and consulting AppKit first would take the
keyboard path in exactly the states where both producers are live. A pre-call
predicate on the key, which is undecidable before the input method runs, and
wrong per layout: on a U.S. layout a plain letter *does* reach `insertText:`.

**Ranges are the field's.** `markedRange` answers the composition's span in the
field's document and `{NSNotFound, 0}` when nothing composes; `selectedRange`
answers the field's selection, and not-found when no field has focus. Where a
run loop nested in a turn asks and the store grants no lock, both answer as the
field stood under the last one: dictation and an input method take not-found for
a field that is gone and drop their text
(`the_ranges_are_answered_while_the_field_grants_no_lock`). `NSRange` is UTF-16
and so is the store's `Utf16Range`, so the view converts nothing; a range that
names half of a surrogate pair is widened to the pair before the store sees it
(`half_an_emoji_names_the_whole_of_it`). `firstRectForCharacterRange:` answers
the range's first line and the part of the range on it, found from the carets
(`a_range_is_answered_by_its_first_line_and_the_part_on_it`), so the candidate
window stands by the first line of a composition that wraps.

**Trade-off, named rather than assumed.** The class-registration block cannot run
under a bare `cargo test` (an unbundled `NSWindow` throws
`_CFBundleGetValueForInfoKey`), so a bundled manual run on a real Mac executes
it, and all five of its assertions pass. What that run showed about the rect is
that it is non-zero and screen-relative; the **direction** of the
`firstRectForCharacterRange:` Y-flip is designed rather than observed, because a
flip of the wrong sign produces a non-zero screen rect too. Observing which
side of the caret the candidate window would land on needs a real input method
to ask, which is the same gap as for real composition below.
**Replacement coverage.** The client's rules are pure Rust over the
`InputContext` seam and run on every host (`text::apple::client::tests`):
`kana_composed_then_converted_is_committed_in_the_field` (which also pins the
`keyUp:` gate while marked text is held and after it ends),
`an_edit_replaces_the_range_appkit_names`,
`a_reconversion_reads_the_field_as_it_stands`,
`the_candidate_window_follows_the_composition`,
`an_edit_inside_a_frame_waits_for_it_instead_of_being_dropped`. They drive the
client, not AppKit: what has run on a Mac, and that real composition
(press-and-hold or a CJK source) has not, is the parity table's row "IME
composition and candidate placement" (`docs/platform-parity.md`).

### iOS binds UIKit through `objc2`, and its loop-exit signal is `applicationWillTerminate:`

**Decision.** The iOS host (`owner::apple::ios` and the `ios` files of its
features) binds UIKit through `objc2`
0.6 / `objc2-ui-kit` 0.3 / `objc2-quartz-core` / `block2` /
`dispatch2`, and takes its framework loop-exit signal from
`applicationWillTerminate:`. ADR-0071 carries the full record.

**Why `objc2`.** `cocoa` has no UIKit surface at all, so UIKit is bound through
the same `objc2-*` family the macOS host uses (next section).

**Why `applicationWillTerminate:`.** `UIApplicationMain` never returns, so
there is no "after `Platform::run`" for the runner to use — the desktop and
Android runners call `teardown_platform_ui_runtime()` there. Without a deliberate
choice the framework never receives its loop-exit signal on iOS and leaks every
UI runtime, service pool and the clipboard for the process's life. That delegate
method is the only pre-exit notification iOS sends, so the platform fires its
quit handler from it and the runner runs the teardown.

**Alternatives considered.**
- *A process-global for the delegate's session state* — rejected: it would add
  a new process-global to the runtime's ambient reach, and the state is
  main-thread-only anyway. A thread-local is the owner-affine
  scope ADR-0027 prefers and matches winit's own `ACTIVE_EVENT_LOOP`.
- *`UIScene` adoption* — deferred, not dropped. It is the multi-window iPadOS
  feature and would make `UIScreen.mainScreen` (deprecated in the scene era)
  scene-relative; this backend presents one full-screen window, so the app-wide
  accessor is the honest spelling and the module carries an
  `expect(deprecated)` with that reason.
- *`objc2-ui-kit` with default features* — rejected: it enables all ~456
  header features, compiling the whole framework's bindings for a handful of
  classes. The backend names the classes it messages, as `winit-uikit` does.

**Trade-off.** Two `objc2` generations are in the tree: this backend uses
0.6/0.3 (already there via `wgpu-hal`), while `accesskit_macos` 0.27 and
`accesskit_ios` 0.3 still pull 0.5.2/0.2.2. The duplicate resolves when
AccessKit's adapters move, not by anything here. A real device is not
covered. `cross-typecheck` lints `aarch64-apple-ios`, and the nightly run builds
for a Simulator and boots one for the counter scenario: that run alone compiles
the module only a Simulator has (`window/apple/ios/simulator_metal.rs`).

**Replacement coverage.** The counter scenario on a Simulator
(`an_agent_presses_the_counter_on_a_live_device`) for the
end-to-end path, and three host-run unit tests on `display.rs`'s bounds
arithmetic. The engine-side portability fix this uncovered, the requested
device limits lowered to the adapter's own (`negotiated_limits`) because the
simulator's Metal adapter caps `max_inter_stage_shader_variables` at 15 where
`wgpu::Limits::default()` asks for 16, carries a comment at the clamp.

### macOS and iOS share the `objc2` binding stack

**Decision.** Both Apple backends bind their platform frameworks through the
`objc2` family (`objc2`, `objc2-app-kit` for macOS/AppKit, `objc2-ui-kit` for
iOS/UIKit, `objc2-foundation`, `objc2-quartz-core`) at the
versions `wgpu-hal` already pins. The crate depends on neither `cocoa` nor
`objc`. ADR-0071 carries the full record.

**Why.** `objc` has not released since 2019 and points at `objc2` as its
successor; `cocoa` deprecated its whole surface in the same direction and has no
UIKit bindings at all. Every shipping Rust Apple stack is on `objc2` (winit since
0.30, `wgpu-hal`, egui, slint, gpui), so one binding generation serves both
hosts.

**One binding generation: typed classes and messages (ADR-0369).** Every class
an Apple host registers is a `define_class!` class whose Rust state is its
`ContainedIvars` (`FLUIWindow`, `FLUIWindowDelegate`, `FLUIContentView`, the
loop delegate, the Metal layer, every iOS class), and the macOS window holds
what it messages as typed, retained objects (`Retained<NSWindow>`,
`Retained<FluiContentView>`, its delegate) with its `MainThreadMarker`. A raw
`*mut AnyObject` is left only where another API takes one (`ContentViewRef`,
the raw window handle). AppKit holds a window's delegate weakly, so the window
keeps it and, in its drop, detaches it and hands it to the autorelease pool,
since the drop may run inside one of the delegate's methods.

**Owner-thread state.** What only the AppKit main thread touches is a `Cell` or
`RefCell` (ADR-0323 §1): the window's state, the iOS window's metrics, screen
and theme. The loop control crosses threads (the owner signal's wake and the
notice observers hold it weakly and post to the main queue), so what it keeps
beyond the signal is one main-thread part behind a `MainThreadBound`: `Copy`
states (`LoopState`, `TerminateGate`) in `Cell`s, changed by pure transitions
and stored before the application is told anything, so a callback that
re-enters the control reads the state it left and nothing is found busy. The
loop holds its `MainThreadMarker` instead of a thread check. What stays atomic
crosses a thread or outlives the window and says so at its declaration (the
window's `closed` flag, which `Send + Sync` surface targets and
`ContentViewRef` hold).

**A click into an inactive window (`acceptsFirstMouse:`).** The content view
asks its input, which answers by the press model (`input::apple::title_bar`):
a press on the move area of a title bar the application draws activates the
window and moves it at once, as the system's title bar does; a press inside an
`InputRegionKind::FirstClick` region (a `FirstClick` widget's box), its edges
included in logical units as the hit test counts a box, activates it and is
delivered, marked `is_first_click`; a press anywhere else only activates it,
AppKit's convention. The region is a rough pre-filter: the gesture binding
admits a marked press only when its hit path runs through the `FirstClick`
box (`FirstClickTarget`), and hands it only to the box's subtree on that path
(`HitTestEntry::subtree_entries`), so a widget painted over the box does not
receive it. The answer issues a ticket for the press's event number and timestamp,
read only for a press it delivers marked, and only the press with that stamp
is marked when it arrives (`FirstClickTicket`): any press spends the ticket,
so an answer whose press never came marks none.

**Typed messages.** objc2's `msg_send!` verifies return types against the
selector encoding at run time, so a selector declared with the wrong return type
(`makeFirstResponder:` returns `BOOL`, not `void`) fails at its first call
instead of being accepted silently.

**Trade-off.** A second `objc2` generation is still in the lock via
`accesskit_macos` 0.27 and `accesskit_ios` 0.3 (both on 0.5); resolved when
those move, not by anything here.

**Replacement coverage.** The four bundled macOS probes drive the `msg_send!`
sites through the production launch path; the five real-`NSPasteboard` tests and
the `display.rs` arithmetic run in the normal suite.

### Window-independent owner turns

`owner::signal` owns coalescing, callback leases and quit admission for
native desktop and headless. Physical posting is serialized with queued-state
acknowledgement: a concurrent sender cannot receive success for another sender's
failed post. Callbacks and capture drops execute outside locks; active delivery
covers both, so nested owner dispatch cannot recursively invoke a replacement.
Quit fences admission before posting and remains retryable after posting failure.
Per-run weak proxy stamps retain the original owner thread even after expiry.

The signal holds admission and scheduling state; the callback waits between
turns in the `OwnerTurnSlot` (`!Send`) the host's loop keeps and passes to
`register_in` and `drive_in`, so `OwnerPlatform::on_wake` takes a callback that
is not `Send` and closing or dropping the last `Arc<OwnerSignal>` on another
thread never drops it there. Each host clears the slot on the owner as it
quits. Win32 keeps it in its owner control context, which `WM_NCDESTROY`
frees on the thread the loop never leaves; AppKit
keeps it main-thread-bound in its loop control, made on main the first time
the owner needs it. `on_wake` returns nothing: every host has owner turns,
and a callback offered once the signal has fenced admission (a quit) or the
loop has dropped its slot is dropped on the owner, contained, and never runs,
since no turn would come. Tests, headless only:
`an_owner_turn_callback_keeps_owner_local_state_until_the_quit` and
`an_owner_turn_callback_offered_after_the_quit_is_dropped_unrun`.
**Unasserted:** no test pins the Win32 and AppKit paths.

A posted turn is acknowledged when it begins (`OwnerSignal::begin_turn`), not
when the application's turn runs. A loop that reads what wakes asked of it
before driving (the Linux loops' host notices, portal appearance and X11 window
properties) begins the turn, reads, then drives the `OwnerTurn`; a wake that
lands while it reads posts the next turn, which reads again, instead of being
settled by the drive with its change unread. `OwnerSignal::drive_in` begins and
drives at once, for loops that read nothing first (Win32, AppKit, UIKit, web,
headless) or read only after the drive (Android's view events, UIKit's scene
installation). A begun turn dropped before it is driven (a read that unwinds,
a loop that returns early) posts the next turn for the work still owed. A wake that
finds no callback stays owed, and a registration posts it. Tests:
`a_wake_while_the_loop_reads_gets_a_turn_that_reads_again`,
`an_undriven_turn_posts_the_next_one`,
`a_change_with_no_turn_callback_reaches_the_next_one_registered`.

A window another thread asks for (`PlatformProxy::open_window`) queues on the
same signal, at most 64 at once, and opens in a turn of its own before the
application's turn, through the platform `DirectOwnerHooks` gave the signal, in
the order asked. Every host serves it, since every host's hooks are
`DirectOwnerHooks`; only the headless deferred-open test mode answers
`Unsupported`. The factory and the window's first delivery run outside the
signal's lock with their panics contained, and the request is answered with the
window's identity or why it did not open; a request whose `PendingWindow` was
dropped opens nothing, and a quit or close answers what is still queued with
`OwnerGone`. The window stays with the loop's own table, as the windows the
owner opens do. Tests: `tests/proxy_open_window.rs`,
`a_window_asked_for_on_another_thread_opens_on_the_loop`.

macOS posts through GCD, and Win32
through a dedicated message-only class with its own typed userdata. Headless
provides `HeadlessOwnerTurns`, an owner-local driver and one-shot posting failure
injection for deterministic app recovery tests. Successful headless run return
leaves the retained logical owner alive; failed bootstrap, quit and destruction
close it. The app uses this transport for pending-window completion without a
window or UI runtime frame. It is not a generic closure executor.

A live macOS run needs a GUI session. External counters assert owner affinity, nonrecursive delivery, shutdown capture
release and rejected work after quit. On Windows, a turn through the real
message loop runs on the owner and is released there. **Unasserted:** no test
pins this. CI only type-checks Win32, in its full lane. UIKit, Android and the web register
the same way over their loop's slot; proxy window creation support is separate from wake/quit support.

### Reveal without changing window mode

`WindowCommand::Show` is distinct from a restore: restoring also removes
maximization, while revealing a resident application's existing main window must
preserve maximized/fullscreen mode and geometry. The command reveals and
requests focus; operating-system focus policy still decides whether focus moves.
AppKit deminiaturizes then orders the window forward. Win32 queries
`WINDOWPLACEMENT` fallibly and interprets `WPF_RESTORETOMAXIMIZED` only for minimized
placement, using `SW_SHOW` for non-minimized windows.
A window whose capabilities leave `shows` and `activates` `Absent` makes `admit` refuse the
command before any mutation, with the absence's reason. A closed window refuses every command with `Closed`.

Source: [Win32 WINDOWPLACEMENT](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-windowplacement).
Headless tests model minimized independently from maximized/fullscreen.
Windows evidence is strict cross-compilation, not a native runtime claim.

Win32 show verifies retained callback-Arc identity under the owner context guard
before reveal and again after callback-capable show/foreground calls. Recycled
HWND or context addresses cannot redirect a retained wrapper's show operation.
The portable operation-sequence test asserts that stale identity causes neither
reveal nor focus. This does not change the separate legacy teardown route or
claim native Windows runtime verification.

### The first reveal waits for the first presented frame, behind alpha 0

AppKit shows a window the moment it is ordered front, and the first frame
reaches the compositor only once the GPU stack behind it exists and the first
present lands, which on a cold launch takes seconds, so ordering an opaque window
at open shows its bare background for that whole gap. The deferral is the caller's to ask for,
through `WindowOptions::reveal`: with `WindowReveal::AfterFirstFrame`, macOS
orders a `visible: true` window front at `alphaValue` 0 and gives it its alpha
(opaque, or what `AppKitWindow::set_alpha` gave it meanwhile) when the embedder reports the first presented frame through
`PlatformWindow::reveal_after_first_frame`, or when the window is shown
explicitly (`show`, `set_visible(true)`, `activate`). The flag is settled under
the window's state lock, never inside an owner route, so exactly one caller
performs the reveal.

Opt-in rather than the backend's default, because the reveal report is a
promise only a frame-loop owner can keep, and the promise is selected at the
one place that keeps it: `flui-app`'s desktop runner asks for
`AfterFirstFrame` at its two open sites (the main window and a window opened
through `Windows`, both through `runner::desktop::OpeningWindow::open`), whose
frame closure performs the reveal. The options every open site builds
(`AppConfig::window_options`) stay at `AtOpen` on purpose.
A direct consumer of this crate, such as the platform probes, has no first frame to report, and a window
whose reveal waits for a call that never comes is a window nobody sees. The
default `WindowReveal::AtOpen` therefore leaves alpha untouched and those
windows appear at open, as they always did. A backend that cannot defer treats
`AfterFirstFrame` as `AtOpen`.

Transparent rather than hidden, because an un-ordered window gets no Metal
drawable: wgpu reports the surface occluded on every acquire, so a reveal that
waited for a present into a hidden window would wait for something that cannot
happen and fall through to the embedder's 1 s fallback. Ordered at alpha 0, the
first acquire still comes back occluded once (a post-configure quirk of the
Metal surface) and the second presents; a manual macOS run pinned both.

The embedder's half is `flui-app`'s `FirstReveal` policy: the first presented
frame earns the reveal, and a frame that ran and presented nothing arms a
bounded fallback (one second from that outcome, not from install, so a slow
cold frame still inside its render arms nothing) after which the window is
revealed regardless — a surface that never presents yields a window the user
can see and close rather than a process with no window. The fallback deadline
joins the desktop wake-deadline route and the frame closure's dirty predicate
like every other wake-deadline source there.

Wayland maps a surface at its first commit, which is the first present, so the deferral there
is the protocol's own. Win32's native backend is likewise unchanged.

### A hidden Wayland window is a surface without its role

xdg-shell has no request that hides a window. Its client destroys the toplevel, which unmaps the
window, and makes another to show it (`window::linux::wayland::toplevel::role`). The `wl_surface`
outlives both roles, and with it whatever names the window by its surface: the seats' input, drags,
the accessibility bridge, the runtime and the renderer's target. An application that closes to a
status icon keeps its state this way, which a closed window's runtime does not.

- **One path gives a window its role,** at open and at each `Show`: from what the window keeps of the
  commands it took (title, limits, frame, icon, mode, owner), so a command to a hidden window is
  carried out as it is shown. A mode still on its way as the window hides is asked for again. A tile's
  size is the compositor's and is given up with the role.
- **`Hide` and `Show` set what is wanted, and the owner's turn carries it out** (`settle_role`), since a
  command may come from inside the window's handler, which could not hear of its surface before the
  call returns. Both in one turn leave the window as it is. The snapshot says at once what was asked.
- **The renderer lets go of its swap chain first** (`SurfaceChange::Release`) and makes another once the
  surface has its role again (`Rebuild`). A renderer on a raster thread waits for that thread inside
  `Release`, so no present comes after it unless that thread hangs and is given up. A present over a surface without a role leaves a buffer on
  it, with which it can take no role, and Mesa's `FIFO` present waits for the callback of a frame that
  no compositor shows. The memory of the chain is given back with it.
- **What the compositor says of the role before is not heard**: events of destroyed objects are dropped
  at the dispatch, so no serial of the old role is acknowledged on the new one, and a callback of a
  commit made before neither holds the next frame back nor says that the window is shown
  (`Commits::unmapped`). Exports of the window for a portal go with the toplevel they name.
- The compositor forgets who owns a window as the owner's toplevel goes: an owner names itself again to
  the windows it owns once it is mapped. That is read from a frame shown or an output entered since the
  window has its role: a compositor (sway) may tell a hidden window no `leave`.
- A window hidden as it covered an output covers that one again, and one opened hidden for a display
  covers that display as it is first shown.

### A popup of a Wayland window is an `xdg_popup` the owner's turn brings to the compositor

`window::linux::wayland::toplevel::popups` holds what ADR-0536 §4, §5 and §9 ask of this host.

- **A command changes only what the window is to show** (`ShownPopups`) and wakes the owner, whose turn
  makes, moves and destroys the native objects (`settle_popups`). A popup is made once its window is
  mapped, as the shell requires of a parent, and one that is not on the screen refuses it
  (`PopupDismissal::WindowChanged`).
- **One request for another place at a time.** A page that changes with every frame asks for its newest
  place once the compositor answered the one before, and a place answers the generation its token names.
- **Places are relative to the window geometry**, which a title bar the window draws starts above the
  content, and which the anchor rectangle may not leave. The host turns both into the content's points,
  and asks for a popup's place again when the geometry changes under it.
- **The surface is larger than the page** by the room of its shadow. Its window geometry and its input
  region are the page, and the seats count a point from the page's corner. A press there is kept as the
  window's last input, which outlives the popup. It is drawn at the window's
  scale and paced by the window's frames: it waits for no callback of its own.
- **Popups go topmost first and before the window's role**, each after its renderer let go of the
  surface (`PopupSurfaceChange::Release`). A closed window reports none of it to their owners.
- **A popup grabs under the press that opened it** (ADR-0536 §8). The seat assembly keeps the serial of
  the newest 32 presses of pointers by their `PressId`, and as many of keys (`input::presses`), past their end; `PopupShow::opened_by` names
  one, and `xdg_popup.grab` is asked before the first commit, as the shell requires. A press the host no
  longer keeps, or none, grabs nothing. One popup of the application grabs at a time
  (`WaylandInput::popup_grabs`): every popup's parent is a window, and a second grab would need the
  first as its parent, or the compositor ends the connection. The compositor moves the keyboard and the
  seat's text input to the popup that grabs, and the seats read both as in its window; the caret is told
  from the popup's corner (`SeatText::popup_placed`).
- **A drag over a popup is its window's** (ADR-0536 §6). The drag (`WaylandDrag::popup_placed`) keeps where
  each popup's surface is on the content and tells the window a point of that; a popup that goes with a drag
  over it tells the window the drag left, before the compositor does.
- A shell before version 3 cannot place a popup again: there a window reports `PopupArea::Inside`, and
  menus stay in it.

### Per-window execution eligibility

`WindowExecutionState` separates native execution permission from focus, visibility
and GPU readiness (ADR-0072). The callback slot is private. iOS serializes native
observations in a separate queue and delivers effects through immediate calls
through the call point, independently of the general input/frame FIFO. Invocation and capture
destruction are contained separately, outside storage locks. Only resource intents
advance the generation: focus reentry cannot cancel a resource transition, while
superseded resource continuations and queued restorations are rejected. A queued
background pauses native ticks immediately, including during nested UIKit loops. Temporary inactivity preserves the surface;
true background suspension pauses the display link and releases it. Foreground
restores execution while unfocused; duplicate foreground preserves established
focus. Headless simulation exercises the same observation contract.

Android records `Start`/`Stop` in the standing it shares with its window before
invoking embedder callbacks. Its window reports `Running` while the Activity is on
screen, paused or not, and otherwise `Suspended` (ADR-0366); the foreground refines
the focus, and native-window availability remains a separate fact.
This makes redraw-backed owner continuations honest: the loop consumes redraw
flags only after polling confirms execution is still running. A queued `Stop`
therefore preserves the flag rather than acknowledging a continuation whose frame
will be refused; `Start` makes the callback deliverable again. The app also retains
a logical continuation when the initial actuator refuses it and retries from the
next fresh native root.

A manual run on a dedicated booted iOS simulator covered the cases
foreground-reentered-background, background-reentered-foreground,
duplicate-foreground, foreground-callback-panic, nested background and
foreground transitions while active or inactive, nested-foreground-then-panic,
superseded-foreground, and background-nested-run-loop. The last verified that a
queued background stops frames before the observer pumps a nested native run
loop.
The run terminated only its owned process after marker completion; this is not a
claim of normal UIKit loop return or a real OS background transition. Xcode 26.2
is the verified SDK. UIScene ownership and migration remain separate work.

### UIKit scene attachments

UIKit process bootstrap and scene connection are separate ownership boundaries
(ADR-0073). `IOSPlatform::on_scene_event` registers the fallible, owner-thread
consumer before UIKit connections. A stable logical view backs a session; native
windows/controllers and display links belong to individual attachments. A
reversible disconnect retains the logical owner but denies new raw handles.
Terminal close fences callbacks and retires the attachment before disposal.

An attachment's display link is added to the main run loop in
`NSRunLoopCommonModes`. The run loop `UIApplicationMain` drives leaves its
default mode for `UITrackingRunLoopMode` while UIKit tracks a touch (a native
scroll view or control, an edit menu, an interactive keyboard dismissal), and
a link in the default mode alone would deliver no frame until
the tracking ends; the owner's wakes already run there, since the GCD main
queue is served in the common modes.

The view observes `UIKeyboardWillChangeFrameNotification`,
`UIKeyboardDidChangeFrameNotification`, `UIKeyboardWillShowNotification` and
`UIKeyboardWillHideNotification` and keeps one note of them
(`window::keyboard::Note`): the frame the keyboard goes to, in screen
coordinates, or that it left its dock and where it then came to rest. Each
metrics sample converts that frame into the view as it lies then and publishes
the keyboard's placement (ADR-0373). What a notification makes of the note
standing is `KeyboardNotification::kept`'s rule and which placement a frame names is
`window::keyboard::placement`'s, both pure and tested on every host
(`the_notifications_heard_name_where_the_keyboard_rests`,
`a_frame_names_where_the_keyboard_rests`). The finished frame change is
observed because it alone says where a keyboard the user dragged or undocked
ended up: UIKit sends its zero frame while the drag lasts and announces an
undocking as a hide.

`MainThreadBound` protects native storage. Final worker drops enqueue retirement
on main rather than synchronously waiting for it. Plain cached metrics remain
readable without touching UIKit. A native weak-view check verified both
retention through logical close and eventual release after a worker's final drop.
OwnerSignal/GCD carries typed process wake/quit independently of display links;
it grants no operating-system background execution entitlement.

### Browser display units, held buttons and callback reentry

Browser screen dimensions are CSS pixels; display bounds expose rounded device
pixels after applying the device pixel ratio. Pointer coordinates retain the
platform input contract of logical pixels, including the upstream
`PhysicalPosition` storage name. DOM button masks preserve X1/X2 on down, up,
move and wheel events.

Platform window-event handlers are called through the call point outside the
state mutex and restored unless the callback installed a replacement. Setter
retirement also occurs outside the mutex. Quit commits stopped state and
reports the quit to the application's handler, which hears it once, so reentry
cannot report it again; the handler is released after.
Source inspection and type checking do not prove browser execution
or arbitrary aggregate destructor containment.

### The Web display period is measured from animation frames and is an estimate

**Rule:** a browser page cannot ask for its display's refresh rate, so the Web
backend reports one only as a measurement of what the page can see, says so, and
reports unknown until it has measured. Capabilities are detected by asking for the
function, never by reading a browser version.

**Choice:** `display::web::source` owns the snapshot. The period comes from the
timestamps `requestAnimationFrame` hands the platform's existing frame loop
(`owner/web.rs`), fed to `display::web::refresh_estimate::RefreshEstimator`: the trimmed
mean (without the fastest and slowest tenth) of the last 30 intervals, with
intervals longer than three times the window's lower quartile left out (a background
tab, a debugger pause, throttled frames: a window that is mostly throttled has a slow
median, so the baseline is the fast end, not the median). A mean and not a median
because a clock clamped to whole milliseconds reports 120 Hz as 8 and 9 ms
intervals, whose median is 8.0; the trim keeps a few dropped frames out. The first
value waits for a full window. A replacement is published only when it has left a 3%
band around the published value and then stayed within 1% of where that run began for
five consecutive frames, while the mean of the latest ten intervals agrees with it
(within 6%): while the window holds two rates the estimate glides from one to the
other at a value the display never ran at (a live run published 95 Hz on the way from
144 to 100 Hz before the stability rule), and a gliding estimate is never still. The band keeps 59.94 and 60 Hz one value and 60, 75, 90,
120 and 144 Hz apart. The estimate restarts when the tab becomes visible and when
the pixel ratio changes (the intervals no longer describe the cadence; the published
period stays until a fresh estimate replaces it), and is forgotten when the
`currentScreen` object changes or, without screen access, when `window.screen` raises
`change` (the only sign of a move to another monitor, indistinguishable from a
metrics-only change), whose rate the old value does not describe. A
published change invalidates the cached snapshot and wakes the owner through the
`OwnerSignal`; the owner's next turn reads the new snapshot.

`Platform::display_snapshot` runs on every owner wake, so the snapshot is cached and
read from the browser again only after an event that can change it: a pixel-ratio
change, a published period, `change` on `window.screen`, a change of the screen list,
of a listed screen or of the window's screen.
The pixel ratio is watched with `matchMedia("(resolution: Xdppx)")`
(`display::web::dppx_query`): the query matches while the ratio is exactly `X`, so it
fires on any change and is spent by it, and the next one is armed for the new ratio.
Arming checks `matches()` and reads the ratio again, a bounded number of times, when
it moved between the read and the listening (a query that does not match would never
fire for a change that already happened); a refused query is retried for as long as it is refused, after a growing wait
(one frame, two, four, up to 120), and also at once on a window `resize` or a
`window.screen` change, which zoom already fires: a watch that stays unarmed would
miss every zoom and scale change (accepted work must stay deliverable). Every query is listened to with one retained JS function, so the callback
that is running never frees itself. `window.screen` raises `change` for a size, ratio
or position change in Chromium without any permission, detected by `onchange` being
present (`WebFeature<ScreenChange>`); the browser calls that need a capability are
methods on its proof, defined in `display::web::source` beside `BrowserFeatures`.

Several screens are listed only when `getScreenDetails` exists and the
`window-management` permission already reads `granted` (the older
`window-placement` name is tried when the current one is rejected). The platform
never requests the permission: a prompt is the application's explicit act, and a
permission granted later is noticed through the `PermissionStatus` change event.
Each `ScreenDetailed` object is the screen's identity, held in a retained list
(`display::web::screen_identity`): a screen found in the list keeps its `DisplayId`, an
object that matches nothing gets a fresh one, and an id leaves the list with its
screen and is never issued again. Labels are not keys; two identical monitors share
one. A `change` on a listed screen (it is followed with the list) refreshes the
snapshot. The estimate belongs to the screen the window is on (`currentScreen`); the
others report unknown. The current screen reports `window.devicePixelRatio` as its
scale, which includes page zoom, exactly as in the single-screen case. Bounds do not
move with zoom (a live run showed them inflating): with access they use the screen's
own `devicePixelRatio`, origin included, so a layout of mixed-ratio screens is the
browser's coordinate space expressed per screen, not one global device grid; without
it they use the page's ratio when `window.screen` was first seen (Chrome's
`screen.width` ignores zoom and `devicePixelRatio` is OS scale times zoom, so the
zoom cannot be separated afterwards), taken again on a `change` of `window.screen`.
A page that starts zoomed overstates its bounds until then. The first time a listing
appears, its `currentScreen` adopts the id of the single-screen display, so the
window sees the display gain a name, not change.

**Limits:** in a browser whose `screen` has no `onchange`, moving the window between
two screens of equal pixel ratio but different size raises no event, so the bounds are
stale until the next one. The estimate is the presented cadence: a power saver, a
throttled frame or a variable-refresh panel lowers it. Both are documented on the
module. The window's state names the current screen. Every event above wakes
the owner, and the wake reads the window's state again before the owner's turn,
so the turn sees the window's display and the display snapshot of the same
moment (`web_window_names_the_display_the_snapshot_describes`).

**Alternatives considered:**
- Reading `screen.refreshRate` or any version-keyed table: no such property is
  standard, and a version says nothing about what the user enabled. Rejected.
- Requesting Window Management access on startup: the prompt would appear in every
  application. Rejected; the application asks, the platform follows.
- Keying a screen by its label or position: both repeat or move. Rejected for the
  object, the only identity the API offers.

**Coverage:** the rules are free-standing and run on every host
(`display::web::tests`, `dpr_change_arms_the_query_for_the_new_ratio`,
`retained_screen_keeps_its_id`, `web_feature_absent_gives_no_handle`); the browser
glue runs on Node in the wasm lane against a controlled boundary
(`tests/wasm32/display.rs`) and by hand in a browser.

### Web logical keys validate their source grammar

Web keyboard and MouseEvent-based pointer/wheel input preserve positive
canonical getModifierState observations, including AltGraph and toggle states,
alongside the four convenience booleans. Supported legacy Hyper/Super modifiers
normalize to Meta. No source inference from Ctrl+Alt, AltRight or a named-key
sequence is made; raw facts remain distinct from widget command interpretation
(ADR-0201). What each native host observes is the keyboard row of
`platform-parity.toml`.

The browser page's `observed-modifiers`, `modifier-getter-reentry` and
`modifier-getter-retirement` controls tested registered DOM delivery through public
input, source metadata, same-family reentry and retired-owner silence followed
by healthy replacement delivery. FnLock/SymbolLock and legacy source overrides
are explicitly controlled-getter cases. Constructor delivery is not a physical
keyboard/layout or native-IME witness.

The private DOM getter retains the original UTF-16 string until admission.
`JsString::is_valid_utf16` refuses an unpaired surrogate before conversion can
replace it with U+FFFD. The literal replacement character and valid surrogate
pairs remain valid inputs. The getter runs once, including during reentry.

Both DOM keyboard states resolve the owned named-key vocabulary and accepted
Hyper/Super aliases before admitting a character value. A Web character is a
nonempty NFC string with zero or one non-control base followed by combining
characters, as defined by
[W3C key strings](https://www.w3.org/TR/2025/REC-uievents-key-20250422/#key-string).
Control means Unicode category Cc; combining means Mc or a nonzero canonical
combining class. A scalar or grapheme count does not establish that grammar.
Refused values become Unidentified without discarding physical code, location,
timestamp, modifiers, composition or the Down/Up observation. No normalization
rewrites source meaning. Common KeyText and native producers keep their
nonempty-text contract (ADR-0143).

The private Web conversion uses ICU4X `icu_properties` and `icu_normalizer`
2.3 compiled data. General categories, canonical combining classes and NFC
therefore come from one library cohort; combining classes reuse normalization
data. Dependencies are wasm-target-only, and admission adds no owning service,
mutable cache or public parser. Browser execution establishes
constructor-driven translation; it does not establish physical layouts or IME
text commits.

### Accessibility adapters retire on the owner thread

The Win32 and AppKit accessibility adapters live in `Rc` facets on the owner
thread (`PlatformAccessibility` carries no `Send` or `Sync`, ADR-0323 §4,
ADR-0327 §5), so the compiler forbids dropping or detaching an adapter from
another thread. Native wiring remains source-reviewed and subject to platform
type-checking.

### Input processing has no unused platform-side duplicate

ADR-0082 §5's helper retirement removes the zero-consumer `PlatformEmbedder`
abstraction and platform velocity/timestamp helper types. Backends retain their
actual event clocks and translation paths; interaction owns velocity tracking.
The compile-fail cases `basic_velocity_tracker_is_retired`,
`platform_embedder_is_retired`, `system_timestamp_is_retired` and
`timestamp_provider_is_retired` check, one name each, that the retired types
are unavailable at the crate root. This does not adopt the ADR's
remaining backend consolidation or capability removals.

### Android has no separate page-aligned container

Android exposes no framework allocator or page-aligned vector. The removed
container had no production consumers, while its generic element retirement
could leave already-dropped elements marked initialized after a destructor
panic. Framework buffers use standard owning containers; wgpu owns GPU
allocation and its backend alignment requirements. A device's native page size
does not require every application-side vector to use a custom allocator.
This removes an unused unsafe surface rather than asserting native allocation
behavior: Android execution remains unavailable on this host.

### AppKit tab joins borrow live windows

`AppKitWindow::add_tab_to_window` takes `&dyn HostWindow` and answers whether
AppKit received the join (`TabJoinError` when it did not). A numeric ID cannot
establish ownership of an Objective-C object. The backend rejects a window of
another host, a closed window (`Unsupported` with `NoWindow`, as every view
command answers) and joining a window to itself before messaging AppKit; both
windows are on the main thread that made them, since neither is `Send` nor
`Sync`. Both borrowed wrappers own their NSWindows, which are created with
`releasedWhenClosed:NO`; explicit native retains span the callback-capable
join. No state or registry mutex spans that call.

The method's public compile-fail doctest rejects numeric IDs, and its compiling
example pins the borrowed-window signature and its `Option<bool>` answer. These
compiler checks do not prove native tab grouping or close/reentry behavior.
AppKit runtime execution remains unverified on the Windows audit host.

### Win32 observations and closed-window tracking

A window context holds weak references to the wrapper's observation cache and
platform registry. Native size, position, visibility, focus and DPI messages
publish cache changes before invoking callbacks; no cache mutex spans a user
callback or native call. Initial dimensions are the native client dimensions,
and setters do not overwrite a synchronous native observation with their
requested outer dimensions. Minimization keeps the last non-minimized size.

`WM_DESTROY` clears userdata and retires its context ledger before the window
leaves the set by its id (`window::windows::set::WindowSet::remove`). The removed
owning `Rc` is dropped with nothing borrowed.
Consequently its destructor cannot recursively destroy the
in-flight native window, and an old wrapper cannot remove the window a reused
HWND names now. Weak context references do not alter the wrapper's final-state
owner count or introduce another cycle. WNDPROC callback failures retain the
existing fail-stop policy; this does not claim recoverable native unwinding.

`test_window_lifecycle_contract` adds bounded Windows subprocess rows
`native_close_retires_final_registry_owner`, `closed_window_retires_tracking`,
`close_callback_releases_external_owner`,
`resize_callback_observes_current_client_bounds` and
`hidden_popup_is_natively_hidden` and
`move_callback_observes_full_native_coordinates`. These create actual hidden native windows,
check owner retirement (including the registry's final owner during native
`WM_CLOSE`) and subsequent opening, compare getters inside and after
real native resize delivery, query native popup visibility and compare full
client-origin observations across a native move beyond signed16 coordinates
and a subsequent ordinary move. Cache and Moved events use `ClientToScreen`;
packed message coordinates remain a fallback only if that query fails. These rows do not
exercise monitor DPI migration or interactive focus changes.

`resize_callback_preserves_large_native_dimensions` pins unsigned `WM_SIZE`
decoding in the same bounded native family. A hidden popup is resized separately
to a width and height above 32767, comparing `GetClientRect` with callback sizes
and public getters inside and after delivery, followed by an ordinary resize.
The row requires the actual native dimension to reach the unsigned range; an OS
limit reports an unavailable witness instead of allowing a false positive.
Zero-size clamping and minimized-window handling retain their existing behavior.

### Win32 keyboard delivery preserves permitted native defaults

Keyboard down/up messages run the input callback first and reach `DefWindowProcW`
unless its result prevents native default handling. This includes the conservative
`DispatchEventResult::DEFERRED` returned during callback reentry. System-key defaults
provide native actions such as Alt+F4, whose close command still passes through the
existing close-veto hook. A callback may close its window; the outgoing context's
guard pins its allocation while a userdata comparison refuses native defaults on
a retired context or a recycled HWND.

The bounded Windows subprocess rows `unhandled_system_key_closes_window`,
`allowed_system_key_closes_window`, `prevented_system_key_preserves_window`,
`system_key_close_honours_veto` and `system_key_callback_can_close_window`
(`tests/contract.rs`) send the system-key message through an actual
owned HWND and dispatch the resulting native system command. These are native
message-protocol checks, not physical keyboard input or rendered application checks.

### The Wayland seats' dispatch records, and the loop delivers before its windows settle

The Wayland table's input position is its loop, which reaches the seats'
input through a hook the table fills (`owner::linux::wayland::WaylandInput`,
implemented by `input::linux::wayland::SeatInput`). The loop offers the hook
every global it does not bind itself; the input binds `wl_seat` (to version
9), `zwp_tablet_manager_v2`, `zwp_pointer_gestures_v1` and
`wp_cursor_shape_manager_v1`, and makes each seat's pointer, keyboard,
touchscreen, tablet seat, gesture objects (a pinch and a swipe, and a hold
from the gestures global's version 3) and cursor-shape device as the capabilities
and managers arrive, in either order. A window joins the input as it opens,
with its identity, its `wl_surface` and its delivery (`SeatWindow`), before
the handler hears its capability snapshot, and leaves it as it retires; it
names the input feature nowhere, and its `set_cursor` goes through the same
hook.

The dispatch of the seats' objects runs inside the owner's queue borrow and
only records: each event is copied into a plain wire event
(`input::linux::wayland::wire`) or a keyboard event, the surface it names
resolved to its window by proxy identity, never by protocol id. On every
turn, after the queue is read and before the windows settle, the loop asks
the input to deliver: the wire events are assembled through one
`ContactRegistry` (`SeatAssembly`), keys through the compositor's XKB keymap
(the `Keyboard` of `input::linux::xkb` the X11 host reads too, compose included,
over `KeymapSource::Compositor`: the keymap the compositor shared, read
within 8 MiB, libxkbcommon loaded at run time), and each input
reaches its window's delivery with no cell of the input borrowed, so a
handler that opens or closes a window, sets a cursor or quits finds the
input as it was; events a handler's roundtrip records meanwhile are
delivered in the same turn. A held key repeats on the client, by
`wl_keyboard.repeat_info`, and the loop's wait is bounded by the next repeat
(`LoopTurn::input_due`). A keyboard of a seat bound below version 4 is never
told its repeat and repeats at `repeat::UNTOLD`, 25 a second after 600 ms: its
keymap, which a compositor sends first, carries the keyboard's version
(`a_keyboard_never_told_its_repeat_still_repeats`,
`a_keymap_of_an_old_keyboard_brings_its_repeat`, and against a version 3 seat
`wayland_scripted::a_seat_too_old_to_tell_its_repeat_repeats_a_held_key`).

What the translation decides is in the module docs of
`input::linux::wayland`; the parts with a test of their own: a pointer frame
is one scroll, a wheel's `value120` in detents, fingers phased until their
stop (`a_wheel_frame_is_one_step_in_detents`,
`a_finger_scroll_is_phased_until_its_stop`); a leave with a button held
cancels the press (`a_leave_with_a_button_held_cancels_the_press`); a touch
frame is one pointer frame (`the_touches_of_a_frame_are_one_pointer_frame`);
a tablet frame becomes enter, press or move, buttons, lift and leave
(`a_tablet_frame_is_one_reading_per_change`); a pinch's scale since its
start becomes each update's own factor, and its scale and rotation one update
(`a_pinch_is_one_pan_zoom_about_the_cursor`); a swipe's steps sum into its
travel where the cursor rests (`a_swipe_is_one_gesture_where_the_cursor_rests`);
a hold rests until it lifts or a gesture starts
(`a_hold_rests_until_it_lifts_or_a_gesture_starts`); both come through the wire from
the scripted compositor, which binds no hold below the gestures global's version 3
(`wayland_scripted::a_touchpad_swipe_and_hold_reach_the_window_through_the_wire`,
`wayland_scripted::a_gestures_global_without_holds_gives_the_window_none`). The compositor's millisecond
stamp is read on `CLOCK_MONOTONIC` only within a second of the clock read
on arrival, and the arrival stamps the event otherwise
(`a_stamp_off_the_monotonic_clock_takes_the_arrival`): Weston's X11 backend
stamps on the X server's clock, which the recording below shows.

`tests/wayland_input.rs` drives a real seat: Xvfb, a Weston on its X11
backend with the kiosk shell, and XTest input, so the window hears what
Weston's `wl_pointer` and `wl_keyboard` send
(`a_compositor_seat_reaches_the_window`). With `native-capture` its journal
replays to exactly what the window heard and is checked in as
`wayland_weston_mouse_wheel.jsonl`. Touch, tablet tools and gestures have no
device in a headless Weston: they reach the host over the wire from the
compositor `wayland_scripted` scripts, and its recordings
(`wayland_scripted_touch_and_pinch.jsonl`, `wayland_scripted_pen.jsonl`) are
checked in beside it. A compositor without `cursor-shape` (Weston 13) gets the
cursor theme's image (`wayland-cursor`, `XCURSOR_THEME` and `XCURSOR_SIZE`)
on a surface of the pointer's own, drawn for the window's scale rounded up;
`wayland_input` sees Weston 13 show the theme's pointer. A theme ships a few
sizes, and the nearest to the asked one need not be a multiple of that scale
(Adwaita's 64 at 3), while `wl_surface.attach` refuses a buffer whose size is
not a multiple of the surface's buffer scale with a protocol error that ends
the connection. So the image is put on the surface at the scale only where it
divides both sides, else through a `wp_viewport` at the image's logical size
with buffer scale 1, else, with no viewporter, at the largest smaller scale
that divides it (`cursor::CursorBuffer::fit`,
`a_theme_image_fits_its_cursor_surface`); the requests the surface is sent
for each are `CursorBuffer::requests`, which the dispatch carries out one by
one (`a_cursor_surface_is_sent_what_its_image_needs`). A window that publishes
another scale tells the input (`WaylandInput::rescaled`), which draws a theme
cursor over it again for that scale
(`wayland_scripted::a_theme_cursor_is_drawn_again_when_its_window_changes_scale`);
a compositor that enforces the buffer-scale rule on the cursor surface keeps the
connection open
(`wayland_scripted::a_theme_cursor_its_scale_does_not_divide_goes_through_a_viewport`).

Each seat's keyboard has its own keymap, window and repeat (`SeatKey` on
every keyboard wire, `keyboards::Keyboards`); a key repeats only while its
keyboard is in a window, and the modifiers it held leave with it; those the
compositor tells after, with no window under the keyboard, hold for the seat's
pointer until the next `wl_keyboard.modifiers`
(`wayland_scripted::a_modifier_reaches_the_pointer_of_a_window_without_the_keyboard`). The
assembly knows each device's seat, so a removed seat ends every device of
it, tablet tools included. A keymap past 8 MiB is refused.

### The X11 host reads one libxcb connection on its owner thread, and its windows publish what the server holds

`X11Platform` (`hosts/linux.rs`) is built on one libxcb connection
(`owner::linux::x11::X11Connection`, x11rb's `XCBConnection`, libxcb loaded at
run time): the windows send their requests on it and the loop reads every event
off it. A window's surface target names another one as the window's display
(`DriverConnection`), which the graphics driver reads: Mesa keeps a thread per
swap chain that sleeps on the connection it presents on, and what such a read
takes off the socket beside the driver's own events waits in libxcb's queue,
where the loop's `poll` does not see it. The platform
belongs to the thread that builds it: its window table, input, input method and
clipboard are `Rc`/`RefCell` state of that thread (ADR-0327 §5), and `run` on
another thread is refused with `PlatformError::EventLoop`.

The loop (`X11Loop::run`) waits in `poll` on the connection and an eventfd
doorbell, with no timeout but the application's wake deadline, so an idle
application costs no CPU. The owner signal's notify, a window's redraw
requester and an exit-policy request ring the doorbell from any thread; the
loop reads it before anything it rang for, so a ring during a turn wakes the
next one. A turn delivers a deadline that came due as a frame request to every
window, by the rule `owner::wake_deadline` shares with the Win32 loop (a
deadline no frame serviced is not delivered again until a frame ran or the
instant changed), hands the events the server sent to the features and the
windows, at most `MAX_TURN_EVENTS` of them, begins the owner turn, delivers
what the sources queued (logind and memory pressure, the portal's colour
scheme, a change of the displays, which marks every window), has each window
the turn marked read itself once, drives the turn, delivers the frames the
windows asked for, and asks the exit policy when a window closed or the
application asked again. That is `X11Loop::turn`, the one turn there is:
`run_loop`, which `run` enters once the application is ready, takes it, and
so does `pump_for`, which a test turns the loop by hand with. A request that
waits for its reply reads events off the socket into libxcb's queue, where
`poll` cannot see them, so the loop looks for one before it waits; and a
window that waits for a frame keeps it from waiting at all.
What bounds a turn's work is under "Work per peer event is bounded".

The window (`window::linux::x11::X11Window`) publishes what the server and the
window manager hold, never what it last asked: its content's geometry and its
origin on the root, `_NET_FRAME_EXTENTS`, the map state, `WM_STATE` and
`_NET_WM_STATE` (decided by `mode_of`), the input focus and
`_NET_ACTIVE_WINDOW`, asked in one batch and then answered. The outer
rectangle is the content's grown by the frame, in 64-bit arithmetic; the
window's display is the one its outer rectangle overlaps most, and its scale
that display's (`Xft.dpi`). An event that may change any fact (a configure, a
map or unmap, a property, the focus, the visibility, a hover) marks the
window, and the loop has each marked window read itself and publish once a
turn, after the turn's events; a command reads the window first if it is
marked, and again after it is carried out. A window is shown while it is
mapped, waits for its first frame, or is iconic and not hidden: hiding
withdraws it, iconic or not (`a_minimized_window_that_is_hidden_reads_hidden`).
What a window honours follows the window manager's support
(`window::linux::x11::support`), which tells three cases apart
(`WindowManager`): none runs; one runs that speaks only ICCCM, owning the
screen's `WM_S<n>` selection (ICCCM §2.8) and publishing no
`_NET_SUPPORTING_WM_CHECK`, as twm does; one runs that speaks EWMH. With no
window manager, minimize, maximize and fullscreen are unavailable on this
device and minimizing is not observed; an ICCCM window manager iconifies
(`WM_CHANGE_STATE`) and keeps `WM_STATE`, and nothing of EWMH is assumed of
it; an EWMH window manager that does not list a state in `_NET_SUPPORTED`
leaves that mode unavailable; the root's `_NET_SUPPORTED` changing revises
every window's capabilities, so a command admitted before is superseded. A
window manager that is killed or crashes changes no property of the root
window, so the platform hears the end of the window it names in
`_NET_SUPPORTING_WM_CHECK`, or of the selection's owner for an ICCCM one
(`StructureNotify` selected on it, as GDK's `fetch_net_wm_check_window`
selects it; Qt's xcb plugin reads `_NET_SUPPORTED` only on the root's
property change, and keeps a dead window manager's list), hears a window
manager announce itself (`MANAGER`), and reads the support again
(`a_window_manager_without_ewmh_is_followed`). Either window is any id a
client wrote, so one that is the root or the connection's own names no window
manager (`X11Connection::is_peers`, the rule an `INCR` requestor follows too;
`a_check_window_that_is_no_window_managers_is_refused`). The events a client
selects on a window are one mask, which each selection replaces: on a peer's
window the platform selects the union of what each feature asked, kept in one
owner-local table the windows, the drag, the screen's settings and the loop share
(`PeerWindows::hear_peer`, `forget_peer`), so the window manager's watch and
a transfer whose requestor is the same window keep each other's events
(`features_that_hear_one_peer_window_keep_each_others_events`). A command is
checked against what the window honours now, read first if the window is
marked, so one admitted under a window manager that is gone is superseded;
a read inside a command that publishes a revision rings the loop's doorbell,
so its announcement waits for no other wake
(`a_command_that_reads_its_window_anew_asks_for_a_turn`). Without a window
manager, what one wrote on a window (`WM_STATE`, `_NET_WM_STATE`,
`_NET_FRAME_EXTENTS`) is a dead one's and says nothing
(`WindowManagerSupport::kept`): the server maps the windows it had iconified,
so the window reads normal, with no frame, and takes the focus from the server
(`a_window_outlives_a_window_manager_that_was_killed`,
`what_a_window_manager_wrote_stands_while_it_runs`). The material and the
frame-rate hint are unavailable on X11; text input waits
for the host's input method, and the cursor is the input's (below).
Commands go to the server (title, place, size, `WM_NORMAL_HINTS`,
`_MOTIF_WM_HINTS`, map and the ICCCM withdraw) or to the window manager (the
EWMH `_NET_WM_STATE`, `WM_CHANGE_STATE` and `_NET_ACTIVE_WINDOW` messages); a
window not mapped keeps the mode and the level it is to be mapped with, and its
place, in `ToMap`, since the window manager takes all three back as it lets go
of a window that hides. It writes the level to its own `_NET_WM_STATE`, which the
window manager reads as it maps the window, and the mode too where the window has
no place of its own; one that has a place asks for its mode at `MapNotify`, after
the window manager took that place as the one to return to
(`a_window_hidden_and_shown_keeps_its_mode_level_and_place`,
`a_window_hidden_and_shown_in_one_turn_is_as_it_was_last_asked_to_be`). Logical
numbers become 16-bit X11 coordinates and
extents only when they are finite and fit (`window::linux::x11::placement`).

A change of the desktop's scale (`Xft.dpi`) changes no X11 window by itself: the window asks for the
logical content size it had, at the new scale and rounded to its pixels, once it is in normal mode
(`a_window_keeps_its_logical_size_as_the_scale_changes`).

The icon is `_NET_WM_ICON`, written before the window is mapped, at an icon theme's sizes up to
256 pixels beside the sizes the application drew (`hints::net_wm_icon`), since a window manager
takes the nearest and scales it. `SetIcon(None)` removes the property, and the window manager
shows the icon of the desktop entry the window's class names
(`a_window_carries_its_icon_at_a_themes_sizes`).

A request for attention is both the urgency bit of `WM_HINTS`, which every window manager reads,
and `_NET_WM_STATE_DEMANDS_ATTENTION`, which the EWMH ones show and take off once the user came.
No window manager takes off the bit of `WM_HINTS`, so the window does, on the focus
(`a_window_asks_for_attention_until_it_has_the_focus`).

A window answers what its window manager asks beyond its close, a policy the
Wayland host holds too (`xdg_wm_base.ping`): it lists `_NET_WM_PING` and sends
each ping back to the root as the loop hears it, on the owner thread and
flushed at once, so an owner that hangs answers nothing and its window
manager can offer to end it, and a long turn holds no answer back
(`a_window_answers_the_window_managers_ping`); it names `WM_CLIENT_MACHINE`
from `uname`, and `_NET_WM_PID` only beside it and only from the initial PID
namespace, where the window manager's id for the process is the same
(`client_process::ClientProcess`: inside Flatpak's or a container's namespace the
id names another process outside it, and `NSpid` cannot tell where the
sandbox mounts its own `/proc`). Where the server has SYNC it
lists `_NET_WM_SYNC_REQUEST` and names two XSync counters, the basic one and
the extended one. `resize_sync::ResizeSync` decides when they are set: a request
waits for the configure after it, and then for the next frame the loop delivers
(`X11Window::deliver_frame`) to be shown; at the window's read a configure that
asked no frame is answered by the last frame drawn, since an earlier read may have
met its size: once that is shown, or, where it failed, by the one that follows. A
frame handed to the GPU is presented at a
later refresh by a FIFO swap chain, so an answer at the hand-over lets a window
manager that composites (mutter, KWin), which shows the window as it was until
the answer, draw the new size around content of the old one; the server's
completion of the present (`presented`) is when the content is on the screen, or
in the picture a compositor reads. xfwm4 and openbox resize the window without
waiting and only take their next step at the answer, so one stale frame a step
stays theirs. The renderer presents on the raster thread, after the frame's
handler returned, so the request waits for that frame and then for its present
(`window_presents::WindowPresents::became_of`). The renderer says how a frame that
presents nothing ended (`flui_platform::SettledFrames`). One that was not drawn, since
the raster thread had two from before the resize or failed at this one, leaves the
request to the next one (`WindowPresents::drawn_since`): those before it are of the
old size, and so is what a wake finds that has nothing to draw while the renderer
waits to try again. One that changed nothing, and one with nothing to draw after which
the window asks for none, a handler that panicked included, is answered as those
before it are shown. A driver that numbers its presents its own way tells of none, and
the request is answered as the frame is presented. Whatever was drawn or shown, the
answer comes within 100 ms of the end of a request's first frame, one that a newer
request follows meanwhile included, so a window manager never comes near its own
limit (250 ms in KWin on X11, 500 in xfwm4, a second in mutter); where the server had
the present for half of that, the frames after it wait for none until the server
completes one again. The extended
counter tells the answer alone. EWMH lets a window make it odd while it draws a
frame, for a toolkit that paints into its window in parts; a frame of the GPU's
reaches the window as one present, so the two changes would tell nothing and cost
each frame two requests, two alarms in mutter and two messages back, and xfwm4
takes any change of the counter for the answer. The counter never rests above
`i64::MAX - 1` (`a_request_is_answered_once_its_frame_is_shown`,
`a_resize_is_answered_once_its_frame_is_shown`,
`a_synchronised_resize_is_answered_after_its_frame`,
`the_extended_counter_tells_the_answer_alone`,
`openbox_paces_an_interactive_resize_by_the_windows_counter`).

A window's identity is the `WindowId` the platform issues from its `WindowIdMint`;
the X id only routes an event to the window that holds it now and is
forgotten as the window closes, before the X window is destroyed. A close (the
window manager's `WM_DELETE_WINDOW`, which asks the handler, or
`WindowCommand::Close`, which does not) withdraws the window at once, delivers
`closed`, takes the window out of the tables, and destroys the X window only in
the completion of the delivery's clear (`WindowDelivery::clear_then`), after the
handler and the renderer it owns are let go of; the surface target answers
`Unavailable` from the start of that retirement.

The loop's sources are the table's (`owner::linux::x11::X11Host`): the RandR
display source of `display::linux` on a connection of its own, the Settings
portal of `preferences::linux` and the logind and pressure sources of
`lifecycle::linux`, through the hooks the Wayland loop holds them by too
(`owner::linux::{LinuxPreferences, LinuxNotices}`); every window hands out the
AT-SPI bridge of `accessibility::linux`. `current_host` picks the host for
an X11 session (`choose_linux_host`).
The text position is `X11Text`: the focused field is served to IBus or Fcitx5
over D-Bus, and to an XIM server where neither answers (`text::linux::x11`);
the drag position is the loop's, XDND as target and as source (`drag::linux::x11`);
the clipboard is the clipboard feature's, on a connection and thread of its
own.

The input position is the loop's (`type Input = X11Loop`): the table makes
the input feature's `input::linux::x11::X11Input` (`X11Host::input`) and the
loop holds it by the hook `owner::linux::x11::LoopInput` and hands it every
event before the windows. A core `FocusOut` the input follows and leaves to
the window too, which hears it even when a handler panicked at what the input
delivered first: the loop catches that panic, hands the window the event and
raises the panic after. Another client's grab of the keyboard moves no focus and
takes the key events, so at each `KeymapNotify`, which the server sends as the focus
comes back from it too, the input releases the keys it holds that the server says are up
(`a_key_let_go_under_a_grab_is_released_as_the_grab_ends`).
A window reaches the input through the loop as it
opens (its capabilities, then `window_opened` with an `InputTarget`: its
`WindowRef`, its delivery and the `WindowScale` the window updates as it reads
its display), as it closes (`window_closed`, keyed by identity, so an X id
given to a later window is not dropped) and to set its cursor; an entry the
input lets go of goes outside its borrow, since its handler may set a cursor
as it drops.

XInput 2 is asked at 2.4: each window selects every master device's pointer,
touch and key events, and on 2.4 the touchpad's pinch; the root selects the
device hierarchy. The pure `input::linux::x11::decode` turns copied events
(`XiEvent`, with typed `XiMaster` and `XiSlave` ids) and the server's device
list (`DeviceDescription`) into owned input through the shared pointer
assembly: one cursor contact per master pointer (a mouse and a touchpad move
the same cursor), a pen its own contact that takes the cursor over and gives
it back with a leave on the window it hovered and an enter, a touch screen's
touches by touch id (its crossings are no contact), events the server
emulated (`XIPointerEmulated`: legacy wheel buttons, a touch's pointer)
dropped, a scroll valuator's change in detents of its increment (fractional
for a touchpad, unphased), the legacy wheel buttons of a device with no scroll
valuator whole detents, a pinch one pan-zoom as on Wayland (each update one update with its own
factor and clockwise radians), a swipe one gesture of the finger count the
server names, its accelerated steps summed into its travel (XInput 2.4 has no
hold), and a grab's
leave mid-press a platform cancel. A device the hierarchy reports removed or
disabled ends its contacts and is removed before the list is read again, so
one plugged back in under its id is a new device. The change is read from its
flags (`decode::HierarchyInfo`): the server sends a removed device with no
use, so `XIMasterRemoved` and `XISlaveRemoved` alone say what went, and only a
disabled device, which it still lists, is told apart by its use. A burst of
one device's motions over a window is one move, at the last position, through
the earlier ones (`X11Pointers::motions`). A window losing the focus
ends its own contacts; what moves on another window stays. An event's time is
the server's millisecond time (`NativeTime::TickMillis`, placed across the
wrap) while it is within a second of the monotonic clock, which a local
server keeps, else its arrival, so a burst read in one turn keeps its
spacing.

Keys come through XKB (`input::linux::xkb`, the Wayland host's input's too):
its tables are pure (`code_of`, `keysym_key`, `key_of`, `modifiers_of`,
`group_name`), and its `Keyboard` holds libxkbcommon's keymap, state and
compose, loaded at run time, read from a `KeymapSource` (here the server's
core keyboard, which the source holds open as its connection). The state is
set from the server's `StateNotify`; a keysym is a named key or the character
it spells by itself, a kernel key code the physical key. A window losing the
focus ends the compose sequence in progress and releases there each key still
held. The layout is XKB's name of the current group, and a group or keymap
change runs the listeners with no lock held. A window's cursor comes from the
cursor theme (x11rb's `cursor::Handle`), by the CSS name, its alternatives and
then the core cursor font's closest glyph, loaded once per shape. Deliveries
are collected under the input's owner-thread borrow and dispatched after it,
each in a boundary of its own, the first panic raised again after the rest
are delivered.

Tests of the input: `input::linux::x11::decode::tests` (scrolling, the pen
taking the cursor over, touches, a touch screen's crossing, a grab's cancel,
the hierarchy and a pen plugged back in, one window's focus loss, the
server's time, a pinch, the valuator mask, device roles, buttons),
`input::linux::x11::live::tests::a_handler_dropped_with_its_entry_may_set_a_cursor`,
`input::linux::xkb::tests`, the native X11 decoder in the backend conformance
table (`native x11`), and in `tests/x11_window.rs`
`xtest_pointer_buttons_and_wheel_reach_the_window` (with `native-capture`,
held against `x11_xtest_mouse_and_wheel.jsonl`),
`xtest_keys_reach_the_focused_window`,
`losing_the_focus_ends_a_dead_key_and_releases_held_keys`,
`a_window_follows_its_focus_when_a_handler_panics_at_its_loss` and
`a_window_shows_the_cursor_it_asks_for`, and the real window through the
backend conformance table (`the_x11_window_input_conforms`, in
`tests/x11_backend_conformance.rs`): XTest's pointer for the contact rows, a
master pointer the server adds for the named device, the focus taken away for
the platform's cancel and XTest's keys for the menu keys, with each row XTest
cannot drive (touch, pen, pinch, a step's own stamp, a position that is not
finite) and each row of an input method listed there with what it reports and
why; the harness runs the X11 rows of the native recording contracts beside
them. Tests of the window: the pure
modules' tables
(`what_the_window_manager_supports_is_what_a_window_honours`,
`logical_numbers_become_x11_numbers_only_when_they_fit`,
`an_unmapped_window_asks_its_mode_in_its_state_property`,
`a_delivered_deadline_is_armed_again_only_after_a_frame`), and
`tests/x11_window.rs`, a harness that starts its own Xvfb and openbox:
`the_x11_window_conforms`, `a_decorated_window_is_placed_and_measured_by_its_frame`,
`a_window_opened_in_a_mode_is_mapped_in_it`,
`the_window_managers_close_asks_the_handler`,
`a_frame_asked_for_on_another_thread_wakes_the_loop`,
`the_loop_ends_with_its_last_window` and
`a_wake_deadline_no_frame_serviced_is_delivered_once`.

The drag position is the loop's too (`type Drag = X11Loop`): the table makes
the drag feature's `drag::linux::x11::X11Drag` (`X11Host::drag`), the platform's one
`DragTransport`, and the loop holds it by the hook
`owner::linux::x11::LoopDrag`, hands it every event before the input, and
wakes for the deadline of the fetch it waits on. A window opening tells it
with the same `InputTarget` and is marked `XdndAware` (version 5); closing
ends a drag over it with nothing told, while a drop it took stays fetchable
until concluded. Its windows are XDND targets: the offer is minted at the
first `XdndPosition`, so `Entered` carries the pointer and the source's
action (an `XdndActionAsk` reads the source's `XdndActionList`); each
position is answered `XdndStatus` from the feedback the target cached while
hearing it, asking for every movement; a drop resolves the action from that
feedback, and a refusal answers `XdndFinished` at once while the window hears
`Exited`. A drop the window took answers `XdndFinished` as the target concludes it,
unaccepted where it went without the data
(`a_drop_without_its_data_finishes_unaccepted`). A source that crashes, or destroys its window
without `XdndLeave`,
says nothing else, so from its enter until its hover ends and its offers are
concluded the drag hears its window's end (`PeerInterest::DropSource`). Every
feature that hears another client's window for its end selects with a checked
request (`select_checked`: a window already gone is told only by the refusal,
and `hear_peer` then drops its entry), and a source whose `XdndSelection`
nobody owns at its enter is taken as gone, which also covers a dead source's
id reused by another client. The loop hands every `DestroyNotify` to
`LoopDrag::window_destroyed` in its own containment; the hover ends as if the
source left, and a dropped offer of it answers `SourceGone` until concluded
(`the_loop_ends_a_drag_whose_source_goes`, `a_source_that_goes_ends_its_hover`,
`a_dropped_offer_whose_source_goes_answers_gone_at_once`). The drag stops
hearing a source nothing names at the end of the loop's turn, on the owner
thread where the table of peer windows is. Types map to representations in the
pure `drag::linux::x11::model`: text
once, in the reader's preferred form, HTML (UTF-8, or UTF-16 behind its mark),
every other media type as named. A request converts `XdndSelection` at the
drag's last time into a window made for that fetch and destroyed as it ends,
so a late answer reaches no later fetch; it is read on the owner thread as the
loop hands over the answer, `INCR` a chunk at a time. At most four run at once
and more wait their turn, starting as a fetch ends or its offer is retired;
each is held to its limit before a byte is read and to five seconds between
answers. Nothing is dispatched or completed under the transfer's lock, so a
handler may fetch or conclude while it hears the drop, and a handler that
panics as it hears a position still answers the source with a refusal before
the panic goes on; the step's requests are answered whatever fails first, a
waker's panic included, and the first failure goes on; a drop whose handler
panics before concluding it is finished unaccepted. A drag entering while the
last one's exit fails learns its types before that failure goes on, and a
diagnostic found under the lock is emitted once it is let go.

A window is a source too: its `drag_source` starts the runtime's OS session
(`drag::linux::x11::source`) when the drag leaves it with a button held, so the
press's implicit grab keeps the pointer's XInput 2 events coming to the window
wherever it goes, and the session takes them before the input does. The
press is the session's from then on: at the loop's next turn the window's
input ends its contacts as `CaptureLost` (`LoopDrag::pointers_taken`,
`LoopInput::pointer_taken`), as a Wayland compositor's leave does, so the next
click starts afresh. The session owns `XdndSelection` through a window of its
own, unmapped, made as it starts and destroyed as it ends, a session starting
only once the server names it the owner. Each visit to a target, from its
enter to its leave or the end of its drop, has a window of its own too: the
messages name it as the source, it lists the session's types in
`XdndTypeList` (text as `UTF8_STRING` and `text/plain`, every other format as
its media type, the private identity included) and hears the target's
replies, so a late reply to a visit the pointer left, or to an ended
session, decides nothing now. Each movement finds
the `XdndAware` window under the pointer, FLUI's own among them, entering and
leaving targets as it crosses them, the first where the pointer is as the
session starts, each in the lower of the two XDND versions; one position
waits for its status at a time, the newest held meanwhile, and a release while one waits sends the held
one and waits for its answer, so the drop is decided where the button was let
go. Only the release of the button the drag holds ends it, never a wheel's
notch or another button. The release drops on a target that accepted with an
action the runtime allows and leaves one that refused. The session grabs the
keyboard until the drop, so Escape reaches it wherever the focus goes; where
the grab is refused, the window losing the focus cancels it. Escape or the window
unmapping (which ends its grab) leaves and cancels, and a drop ends at `XdndFinished` with the target's action if the
runtime allows it, cancelled otherwise or after five seconds without one. A
session whose `XdndSelection` another client takes ends cancelled and lets go
of nothing, a stale clear from its own earlier release told apart by the
server's current owner. The data goes only to the client whose target took
the drop, once it took it (a client's windows share the base of their X
ids); a target hovered over, or any other client, reads nothing but the types
`XdndTypeList` lists anyway. A conversion is served from the session's
provider on the owner thread, with no cell borrowed: in one property when it
fits one chunk (256 KiB, or less under the server's request limit), `INCR`
otherwise, and only while the session that served it still holds the drop of
the requestor's client. An `INCR` answer announces its length (a payload past
32 bits is refused), selects the property and structure events of a requestor
of another client, and writes a chunk at each deletion, then the empty one
that ends it. At most four are written at once, holding at most 64 MiB of
payload between them: answers of the same bytes as the same type share one
payload, counted once, and one past either bound is refused by its length
before it is held, the payload held as the provider made it, with no copy.
A new conversion into the same property, whatever it asks for (`TARGETS`
included), replaces its
answer. Each holds its payload until it ends, its requestor takes no chunk for
five seconds or is destroyed, or the session ends, which leaves it unfinished,
ICCCM giving a source no way to say so; each chunk written, the empty one that
ends it included, gives the target five more seconds to finish the drop. What
a step of the session finds while it is out of its cell (a failed request or
flush, a refused or stalled answer) is emitted once it is back there or ended.
The session lives in an owner-thread cell; its provider and end hook run
outside it, and the provider is dropped contained, so the hook hears the end
though a capture fails (ADR-0281 §3).

Tests of the drag: `drag::linux::x11::tests` holds the model's tables
(`messages_read_what_the_source_wrote`, `types_offer_each_format_once`,
`bytes_make_their_payload`, `an_incr_write_numbers_its_chunks`,
`incr_writes_are_bounded_and_let_go`,
`incr_writes_share_a_payload_and_hold_a_byte_budget`, …) and, against the X server CI starts, a source
on a connection of its own: `an_accepted_drop_is_fetched_and_finished`,
`a_refused_drop_finishes_unaccepted_and_exits`,
`a_drag_that_leaves_retires_its_offer`,
`a_retired_offer_frees_its_fetches_for_the_requests_waiting`,
`a_failing_drag_handler_still_answers_the_source`,
`requests_are_answered_though_the_handler_and_a_waker_fail`,
`a_drop_whose_handler_fails_finishes_unaccepted`,
`a_drag_entered_over_a_failing_exit_offers_its_types`,
`a_diagnostic_is_emitted_with_the_lock_let_go`,
`an_incr_answer_is_read_in_chunks_and_held_to_its_limit` and
`a_type_unnamed_or_named_past_a_media_type_is_refused_once`; a session from the window to
another connection's window: `a_session_drops_on_a_target_that_accepts`,
`a_session_released_over_a_refusing_target_is_cancelled`,
`a_session_with_no_button_held_does_not_start`,
`a_session_takes_its_windows_press`,
`a_session_drops_at_its_own_buttons_release`,
`a_release_waits_for_the_answer_where_it_let_go`,
`a_finish_with_an_action_not_allowed_is_cancelled`,
`a_session_whose_selection_is_taken_ends_and_keeps_off_it`,
`a_session_the_selection_refuses_does_not_start`,
`an_end_hook_hears_the_end_though_the_provider_fails_as_it_drops`,
`a_session_enters_an_older_target_in_its_version`,
`a_session_started_over_a_target_enters_it_at_once`,
`a_session_whose_window_unmaps_ends_cancelled`,
`a_session_without_the_keyboard_ends_as_its_window_loses_the_focus`,
`a_late_finish_does_not_end_the_next_session`,
`a_status_for_an_earlier_visit_does_not_decide_the_drop`,
`only_the_dropped_on_client_reads_the_session_data`,
`a_payload_past_one_property_is_written_incrementally`,
`a_stalled_incr_requestor_is_let_go_and_the_drop_goes_on`,
`a_conversion_into_an_incr_answers_property_replaces_it`,
`an_incr_diagnostic_is_emitted_with_the_session_in_its_cell`; and in `tests/x11_input.rs`,
with the host's own loop and window, XTest holding and moving the pointer:
`an_xtest_drag_from_the_window_drops_on_another_client`, which also checks
that the window's press ends cancelled and its next click arrives whole, and
`an_xtest_escape_cancels_a_drag_after_the_focus_moved`.

### The desktop's bell is rung on the host's own connection

`OwnerPlatform::bell` is a `flui_platform::capability::Bell` over the connection of the loop, and
the composition root hands it to the capability crates (ADR-0154 §9). X11 sends the core `Bell`
request at the volume the user set; a sound server or a window manager hears it as XKB's bell event.
Wayland rings `xdg_system_bell_v1` for no surface in particular, and answers `None` where the
compositor has no such global. Both send the ring at once, since a turn that ends the loop does not
wait again. A bell holds no connection alive, so one kept past the loop rings
nothing (`the_desktops_bell_is_the_servers`, `the_desktops_bell_is_the_compositors`).

### A popup of an X11 window is an override-redirect window the owner's turn brings to the server

`window::linux::x11::window::popups` holds what ADR-0536 §3, §5 and §9 ask of this host, and
`input::linux::x11::live::popups` its input and its grab (§6, §8).

- **A command changes only what the window is to show** (`ShownPopups`) and wakes the owner, whose turn
  makes, moves and destroys the X windows (`settle_popups`), after the turn's reads. A window that is
  not on the screen refuses a popup (`PopupDismissal::WindowChanged`), and one whose place X11's 16-bit
  numbers do not hold is dismissed.
- **The host moves a popup with its window's content**, since an override-redirect window follows
  nothing. No window manager frames, places or focuses it.
- **A shadow needs a compositing manager.** While one runs (`_NET_WM_CM_S<n>`), the popup has a 32-bit
  visual and room for the shadow, which its SHAPE input region leaves out, so a press there reaches
  what is behind. Without one the surface is the page: nothing would blend the room. An X window keeps
  the visual it was made with, so a popup is dismissed as the manager comes or goes, or as the room it
  has is another at a new scale.
- **A menu holds the pointer and the keyboard paired with it from the press that opened it.** The input
  keeps the newest 32 presses of pointers by their `PressId`, and as many of keys (`input::presses`), with the server time and the
  master device of each, and grabs with `owner_events`: a press on the application's windows is
  reported to them, one elsewhere to the popup, which takes it away
  (`PopupDismissal::PressOutside`). A wheel turn outside dismisses nothing. A refused grab dismisses
  the menu. A newer menu takes the grab over from an older one, which has it back as the newer goes. A
  press on the title bar an application draws takes the menu away too. A window is refused a hold of the
  pointer (`CursorGrab`) meanwhile.
- **A press belongs to the surface it was made on until it is up.** The server sees to that with the
  grab it starts for a press, but starts none while a menu holds the pointer: the input keeps where each
  master pointer pressed (`HeldPress`) and hands its motion and release there. A button still down on a
  window as the menu goes keeps the pointer that window's until the release (`press_holds`), taken at the
  time of the press, so that the same press may open the next menu. An OS drag begun under a menu takes
  the pointer the same way, and the menu goes.
- **Keys stay the window's.** The focus does not move, and a key the grab reports on the popup goes to
  its parent window.
- **A drag over a popup is its window's** (ADR-0536 §6). The popup says it is XDND aware
  (`LoopDrag::popup_opened`), the answers to the source name the popup, and the window hears the point of its
  content, past its edge too.
- **An X window lives as long as its last holder** (`PopupWindow`): a popup that goes is unmapped at
  once and destroyed when the renderer let go of the surface, so a late present meets a live window.

### A popup of a Win32 window is an owned window that never takes the activation

`window::windows::popups` holds what ADR-0536 §3, §5, §6 and §9 ask of this host, and
`input::windows::popups` its input. When a popup is made, moved and destroyed is the rule every host
that places popups itself shares (`window::popups`).

- **A command changes only what the window is to show** and posts `SETTLE_POPUPS`, on whose turn the
  popups are brought up to date. That turn may come while a method of the handler runs (one that
  opened a modal dialog of the system): `WindowDelivery::between_methods` then keeps the work until the
  method returned, since the handler could not let go of a surface before.
- **The keyboard and the activation stay with the window.** The popup is `WS_EX_NOACTIVATE`, shown
  `SW_SHOWNOACTIVATE`, and answers `WM_MOUSEACTIVATE` and `WM_POINTERACTIVATE` with "do not". So it
  needs no grab: a press in another application deactivates this one (`WM_ACTIVATEAPP`), one on the
  system's frame is a `WM_NC*DOWN` of the window it is of, a modal dialog or the system menu sends
  `WM_CANCELMODE` or `WM_ENTERMENULOOP`, and another window made active `WM_ACTIVATE`. Each takes the menus of every window
  away, those asked for and not shown yet included. A menu a press opened, a key's included, is refused where the user left
  the application before it showed. A menu ends the hold of the pointer (`CursorGrab`) any window of
  the application has.
- **A popup's pointer is its window's.** Its messages are read into the registry of the window, on a
  surface named by the popup's `HWND`, so the mouse going from one to the other stays one pointer and
  a press is named apart from every other of the window. A wheel turn goes to the popup under the
  pointer, whatever window the system sent it to.
- **The room for a shadow is seen through.** The popup has no redirection bitmap, and its swap chains
  go on a `DirectComposition` tree. `WM_NCHITTEST` lets a press on that room through to the window
  under it (`HTTRANSPARENT` reaches windows of the same thread alone, past any other); where one of
  another application is next under it the popup takes the press itself, as one outside, and what is
  there does not hear that press.
- **A screen reader finds the page in the window's tree:** the popup hands `WM_GETOBJECT` to its window.
- **A drag over a popup is its window's** (ADR-0536 §6). A popup shown is a drop target of its own
  (`WindowStep::PopupOpened`, `DropTarget::for_popup`), which tells the window the point of its content; to OLE
  a drag that crosses from one to the other leaves one target and enters another, so the window hears a new
  offer. A popup hidden (`WindowStep::PopupHidden`) is revoked, and a drag over it leaves.
- **The popup's window is destroyed with no method of the handler running**, since a renderer that draws
  inside one lets go of the surface only as the method returns.
- **A renderer that did not let go keeps the popup's window.** `keep_past_close` records it, and the
  window is then hidden and given no owner, so that it outlives its window, and stays until the
  process ends.

### The menu bar of macOS is drawn from values, for the last key window

`owner::apple::standard_menus` holds the menus every application has, `owner::apple::joined_menus` how the
entries of a window join them and whose window it is (`BarOwner`), both without AppKit and tested on every
host; `owner::apple::macos::menu_bar` turns the result into `NSMenu`s (ADR-0535, ADR-0557 §7 to §12).

- **The bar is the loop's.** `LoopOwnership` installs it and takes it away, and a process that has a main
  menu keeps it. Each window tells it what it has and that it became key or closed.
- **It is drawn in the default mode of the run loop** (`performSelector:withObject:afterDelay:`), in which
  no menu is open, and a menu that did not change keeps its `NSMenu`.
- **What is on the screen counts** until it is drawn anew: a question and a choice go to the window whose
  menus were drawn last, though another came to the front (`BarOwner::drawn`).
- **AppKit asks as it opens a menu or looks for a key.** `menuNeedsUpdate:` comes first and tells the
  window, once while the user goes from menu to menu, which then remembers where the user works and what
  the entries mean; `validateMenuItem:` asks the window about each entry;
  `chooseEntry:` queues the choice behind what the handler does. A question while a method of the handler
  runs is answered no: the handler cannot be entered again.
- **A key is offered to the bar only when the content left it** (`key_route`), and an entry of the
  application is off then unless the user gave it a key of their own, so no command runs twice and what
  the content left on purpose stays left.

### A popup of an AppKit window is a panel that never becomes key

`window::apple::macos::popups` holds what ADR-0536 §3, §5, §6 and §9 ask of this host, and
`owner::apple::macos::popup_view` its panel and its view. When a popup is made, moved and destroyed is
the rule every host that places popups itself shares (`window::popups`).

- **A command changes only what the window is to show** and asks for a turn of the main queue, on
  which the popups are brought up to date, between two methods of the handler
  (`WindowDelivery::between_methods`).
- **The desktop is in points here, and a place asked for is in device pixels of its window.**
  `window::apple::geometry::popup` holds the pure conversion: a popup is drawn at the scale of its window on
  every display, so its view gives the layer that scale back when AppKit sets the display's.
- **The keyboard stays with the window.** The panel is non-activating and is never key or main, a
  child of its window at `NSPopUpMenuWindowLevel`. A child follows its parent's moves until the route
  hears of them and goes.
- **There is no grab, so monitors and notices stand for one** (`PressesElsewhere`), held only while a
  window has a popup on the screen: a global monitor of mouse presses, which other applications get; a
  local one, for a press on a window AppKit made in this application, as the title bar of a window in
  full screen; `NSApplicationDidResignActiveNotification`; and `NSMenuDidBeginTrackingNotification`, for
  the menu bar and every other menu of AppKit's. A press on the frame of a window is read in the window's
  `sendEvent:`, as no view of the content hears it, one that only activates its window as AppKit asks
  about it (`acceptsFirstMouse:`), and a window that is no longer key says the rest.
  Each takes the menus of every window away. A menu may show while the application is not active, as a
  secondary press does not activate it, so one that shows after the user left stays until the next press.
  A menu ends the hold of the pointer (`CursorGrab`) any window of the application has.
- **A popup's pointer is its window's.** The popup's view hands its events to the content view of its
  window, read from the corner of the page, on a surface named by the `PopupId`; a press held as the
  popup goes is cancelled there.
- **The room for a shadow takes the press on it**, as one outside, and what is under it does not hear
  that press: AppKit has no region of a window that presses fall through while the page takes them.
- **A screen reader finds the page in the window's tree:** the popup's view answers
  `accessibilityHitTest:` from its window's content view.
- **The panel goes with no method of the handler running**, and a renderer that did not let go keeps
  its view (`keep_past_close`), for it may still present to the view's layer.

### A Wayland window draws its own frame on subsurfaces, not through the engine

Where the compositor draws no frame (Weston, GNOME) or leaves it to the
client, a decorated native Wayland window draws its own
(`window::linux::wayland::client_frame`): a title bar and four resize
margins, each a `wl_subsurface` of the content surface, synchronized with it,
drawn on the owner thread into `wl_shm` buffers it keeps and draws into again
once the compositor releases them, `MAX_BUFFERS` a surface at most. It is
drawn at the window's `BufferScale`, which no compositor's scale takes past
`BufferScale::MAX`, and with no more than `MAX_PIXELS`: a compositor names
any scale, and the frame's cost is the host's to bound. The title is shaped by
Parley and rasterized by `FontRasterizer` through `flui-painting`, as the renderer's
text is, over a font collection the host's windows share: the bundled faces
at once, the host's once a background scan added them, which wakes the loop.

The engine does not draw it, though that was the first shape asked for:

- the host cannot reach the engine: the host's manifest forbids the name in
  every root build (`reach-forbid`), and the
  engine's device and raster thread are the composition root's
  (ADR-0091); a `wgpu::Instance` the host made apart from its surface is a
  defect of its own;
- the content surface is the renderer's alone (ADR-0063), so the frame
  needs surfaces of its own, as libdecor, SCTK's frames and winit's
  `sctk-adwaita` draw it; a toolkit that draws its frame inside its content
  (GTK4's header bar, Chromium's views frame) draws an application's own
  title bar, which is the contract's `WindowFrame::AppTitleBar`, not
  the frame `WindowFrame::System` promises;
- the engine drawing it from `flui-app` would split one host obligation over
  the host, the composition root and the raster lane, a second swapchain a
  window, and a commit order across threads, for a 37-pixel bar.

What the frame decides is in the module docs of `client_frame`: the
geometry is the bar and the content, so a configure's size loses the bar to
the content and the limits gain it; the buttons follow `wm_capabilities`; a
press asks for a move, a resize or the window menu with its own seat and
serial, which the window carries out as it settles; the frame goes in
fullscreen, its margins on a maximized window and at each tiled edge. The
seats' input reaches it through `owner::linux::wayland::FramePointer`: a
pointer over one of its surfaces is the frame's, and none of its events
reaches the window's input; the frame follows each seat's pointer on its own,
so one leaving lets go of nothing another holds. Tests:
`a_frame_lies_around_its_content`,
`the_frame_goes_away_in_fullscreen_and_at_tiled_edges`,
`the_pointer_on_a_frame_asks_for_what_it_pressed`,
`a_window_has_the_frame_its_compositor_leaves_it` (Weston and sway), and
`tests/wayland_frame.rs` on Weston's desktop shell through XTest.

### A Linux window carries the class its host decided once, from the application id

A Linux host is started with the application's `flui_foundation::AppId`, or
without one (`CurrentHost::start_with`, `start_single`), and decides at start
the `window::linux::class::AppClass` every window carries: the id, or the
executable's stem in ASCII (`flui_foundation::executable_class`). A Wayland
window sets it with `xdg_toplevel.set_app_id` before its first commit; an X11
window writes it as both halves of `WM_CLASS`, claims it as
`_GTK_APPLICATION_ID` when it is an id, and writes `WM_HINTS` with `InputHint`
set. The desktop entry `flui build linux` writes is named by the same class and
names it as `StartupWMClass` (ADR-0351). The single-instance bus name, mutex
and pipe are the id itself: its grammar is a D-Bus name's and its length fits
the pipe's 256 characters (`APP_ID_MAX_LEN`), so the host checks nothing
again. Tests:
`a_window_is_classed_by_the_application_id_or_the_executable`, and
`a_window_carries_the_application_id_it_was_started_with` on Xvfb with
openbox and under sway (read through `zwlr_foreign_toplevel_manager_v1`).

### A window keeps its screen on

`WindowCommand::KeepScreenOn` is a switch, and `window::screen_on::ScreenOn` its one state on
every host with a screen: the system's hold, taken when the window first asks, dropped when it no
longer does, closes, or gives its place to another (an Android activity's next window). A headless
window notes the switch and has nothing to hold. What the hold is differs, and letting go of it is
its `Drop`:

| Host | The hold | Ends by itself |
|------|----------|----------------|
| Windows | a power request for the display and one for the system beside it, without which the machine sleeps under a lit display | the user puts the machine to sleep, after which the window asks again (`PBT_APMRESUMESUSPEND`, subscribed to while it holds, since Modern Standby is not told to every window); five minutes after its time to sleep, a machine with Modern Standby on its battery |
| macOS | an activity that disables idle display sleep (`NSProcessInfo`) | no |
| iOS | `UIApplication.idleTimerDisabled`, one switch for the application, so its windows share an `IdleTimer`, which counts them and leaves the switch as it was found | the application leaves the foreground |
| Android | `FLAG_KEEP_SCREEN_ON` on the activity's window, set on its main thread; the flag is FLUI's, so one the application's own Java code set goes with the hold | the window is not visible |
| X11 | the server's saver and power saving suspended (`MIT-SCREEN-SAVER` 1.1), and the desktop's session | the connection ends |
| Wayland | an inhibitor on the window's surface (`idle-inhibit`), else the desktop's session | the surface is not visible |
| Web | a screen wake lock | the page is hidden, or the browser saves a battery |

The desktop's session (`window::linux::desktop_idle::BusyDesktop`) is asked over the session bus:
the portal's `Inhibit`, then `org.freedesktop.ScreenSaver`. X11 asks both the server and the
session, since a desktop turns the server's saver off in favour of a timer of its own and a bare
window manager has no session. A hold has a bus connection of its own, so a process that dies
holds nothing. The answer is late and optional: the portal names the request at once and may say
later that its backend failed, after which the screen saver is asked. A service that leaves the bus
takes the request along, so both are asked again three seconds later. That neither took it is told
in the log, and that the user forbade it to this application by nobody. So the capability on Linux
without the inhibitor is `Emulated`.

A host does not weigh whether the window is seen, though some systems do: `WindowHandle` of
`flui-view` takes the switch back from a window nobody sees, so the rule is the same on all of
them. Where a system ends the hold as it takes the window from sight, the window asks again by the
same rule once it is seen.

### A phone's screen has one record of what is asked of it

Fullscreen on a phone is `SetMode(Fullscreen)`, as on a desktop, and `HoldOrientation` names the way up
([ADR-0567](../../docs/adr/ADR-0567-a-page-asks-for-the-phones-screen-while-it-is-shown-and-fullscreen-is-one-word-everywhere.md)).
Both belong to the Activity or to the scene's root controller and not to a surface, and both outlive the
moment they are asked in, so each host keeps one record of what stands and writes it whole:

| Host | The record | Written |
|------|------------|---------|
| Android | `window::activity_screen::ActivityScreen`: fullscreen, the way up, the icons of each bar | on Android's main thread, from the newest request at the time it runs; again as the window regains the focus and as its insets change, since below API 30 a dialog and a keyboard clear the decor view's flags |
| iOS | `window::apple::scene_screen::SceneScreen`, which the root controller answers from | by `setNeedsStatusBarAppearanceUpdate`, `setNeedsUpdateOfHomeIndicatorAutoHidden` and `setNeedsUpdateOfSupportedInterfaceOrientations`; a scene connected later reads what stands |
| Web | `window::web::page_screen::PageScreen` | as asked; the way up again as the page enters fullscreen, since a page in a tab is refused it |

The mode is published as it is, never as it was asked. Android says `Fullscreen` once the bars were
hidden and while the display is not shared: a split screen hides no bars. A browser answers later: each
request is settled by its own promise, never by the next event of the page, which may answer an exit asked
for before, and a page that no longer wants the screen as it arrives in fullscreen leaves it.

Android keeps the orientation of an Activity whose process ended, so the first write of a new process gives
it back to the manifest, whether or not anything was asked.

An application delegate of iOS allows every orientation, and the root controller answers what the package
lists while nothing is held: the system takes only what both allow, so a narrower delegate would refuse a
page that asks for more than the application starts in.

The two records are plain state machines, tested on every host; the page's is tested in Chrome with
stand-ins for the two requests a browser grants to a click alone (`tests/web_browser/screen.rs`).

### Linux displays come from the compositor on a connection of their own, and a window names its display by native number

`display/linux/` reads the outputs of a Wayland compositor or an X
server without a window system: `wayland_model` and `x11_model` are pure (they
take events or a RandR state and answer `OutputView`s, so every host checks
them), `wayland.rs` and `x11.rs` are thin adapters behind the `wayland` and
`x11` features, and `source.rs` resolves the views into the snapshot and keeps
them current from the thread `flui-display-linux`. The native Wayland and X11
hosts take their snapshot from it; Windows and macOS take theirs from their native
sources.

**Why a connection of its own.** A second connection costs a socket and a
thread and gives a snapshot before the loop runs. The
thread only waits (`poll` on the connection and a stop `eventfd`), swaps the
new list in, marks the snapshot stale and wakes the owner through a `Weak`
signal; application code never runs on it. Shutdown closes the owner signal's
admission first, then writes the stop descriptor and joins; the thread drops
the connection before it ends. A source that cannot connect, or loses its
connection, answers every snapshot with that error until a watcher starts
again, instead of reconnecting on every owner wake.

**Which protocol.** The rule is the session rule in `display::linux::protocol`,
which the native host choice and the display source share: a `WAYLAND_DISPLAY`
that names a socket means Wayland, else a non-empty `DISPLAY` means X11.
`WAYLAND_SOCKET` is not followed: it hands over a single connected descriptor
that the process's own window system takes, and a second reader would steal the
connection, so the source connects by `WAYLAND_DISPLAY` only
(`the_protocol_is_the_session_a_connection_can_reach`).

**Wayland.** An output is listed after its first `wl_output.done`, and each
later burst replaces what is listed only at `done`
(`wayland_output_applies_only_after_done`). `wl_output` is bound at version 4
where offered; version 1 has no `done` and is not bound. `zxdg_output_v1`
supplies the logical position and size, and its own `done` closes a burst only
below version 3. Bounds are in the compositor's logical space (Wayland has no
global device-pixel space), the scale is the mode's width over the logical
width (1.5 where `wl_output.scale` says 2), and `refresh` is millihertz, zero or
less meaning unknown. There is no primary output and no work area. The key is
the version 4 `name`; an output without one gets a fresh id that it keeps while
its global exists (`wayland_below_v4_mints_fresh`), and two live outputs that
report one name are two displays, the later keyed fresh
(`two_outputs_reporting_one_name_are_two_displays`).

**X11.** RandR 1.5 monitors are the displays; an older server is an error. A
monitor is keyed by the XID of its **first** output
(`x11_monitor_is_keyed_by_its_first_output`); a monitor with no output (made by
`xrandr --setmonitor`) is not listed. The refresh rate is `xrandr`'s:
`dot_clock / (htotal * vtotal)` with `vtotal` doubled for a double-scanned mode
and the interlace factor folded into the numerator, in 128 bits
(`x11_big_dot_clock_does_not_overflow`), and zero totals are unknown
(`x11_zero_htotal_or_vtotal_is_unknown`). The scale is `Xft.dpi / 96`, the usable
area the monitor cut to `_NET_WORKAREA` of the current desktop. A whole
reconfiguration (screen, CRTC and output notifications) is one read of the
state, and a state whose displays are unchanged wakes nobody. The read stops
at the caps of `x11_model` (`MAX_MONITORS` monitors, `MAX_OUTPUTS` outputs
asked about, the modes a CRTC runs); a change of the resources reads the scale
alone and a change of the desktop or of the work area the work area alone,
since neither moved an output.

**Native number.** A display answers to a number of the window system: the
`wl_output` global name on Wayland, and on X11 the **CRTC** (not the RandR
output). A display therefore answers to the CRTCs behind all of its monitor's
outputs and to its global (`a_window_matches_its_output_by_native_id`: mirrored
outputs of one rectangle stay two displays, a tiled monitor is one). A number
with no match, or a window with no output, has no display. The Wayland host
names a window's output by number; the X11 host does not.

**What reaches the window.** A Wayland window is on the first output its surface
entered that it has not left, so a window the compositor moves to another output
names that output's display, whatever its scale. Where the compositor prefers no
scale for the surface (no `wp_fractional_scale_v1`, `wl_surface` before version
6), the buffer is drawn at the largest scale of the outputs the surface is on,
so a window across a scale-1 and a scale-2 output is sharp on the denser one
whichever it entered first, while it still names the display of the first: a
window's scale is its own fact, not its display's. Both are read from one
snapshot (`WaylandDisplays::on_outputs`, `owner::linux::wayland::outputs::OnOutputs`);
an output the surface entered first that the snapshot does not hold yet leaves
the window on no display rather than on the next one
(`a_window_is_on_its_first_output_and_drawn_for_the_densest`). A change of the monitor list
needs no event of its own: the thread wakes the owner and the host derives every
window's display from the new snapshot.

**What was not run.** The pure rows run on every host. The thread is tested
against a scripted session on Linux (`source::tests`: change, wake,
stop-and-join, failure, panic, closed owner, dropped signal). The Wayland and X11
adapters were run live against WSLg (Wayland and XWayland), a headless weston and
an Xorg dummy server whose modes `xrandr` changed. A window
moved between two real monitors was not observed.

### The file store replaces a value with `std::fs::rename`, and probes an access refusal

`storage::FileStore::write` stages the bytes in a file `tempfile` names uniquely
in the target's own directory, but opens it with `std` and moves it with
`std::fs::rename`, never `NamedTempFile::persist`. On Windows `tempfile` passes
`MoveFileExW` and `SetFileAttributesW` a path without the `\\?\` prefix, which
fails past 260 characters, and marks the file it creates
`FILE_ATTRIBUTE_TEMPORARY`, which the replaced value would keep; `std` prefixes
the path and falls back to POSIX-semantics replacement. A write based on a
version holds an exclusive `File::try_lock` on `<root>/.flui-storage.lock` from
comparing the stored version to the rename, so two processes on one directory
cannot both succeed from the same base. The comparison checks the stored
length against the base's (`StoredVersion::byte_len`) before reading, so a
value of another length is never read for it. A file system without locks
refuses such a write as `Unsupported` (`NotOnThisDevice`) rather than writing unguarded:
`std` maps only some of its codes to `ErrorKind::Unsupported`, so
`ERROR_INVALID_FUNCTION` (1), `ERROR_NOT_SUPPORTED` (50) and `ENOLCK` are
recognised by code.

Each write, and each copy set aside, stages its bytes in a `.flui-staged-*` file
that it holds locked until the file has its name. A writer killed before that
leaves the file behind, unlocked. A store's first write into a root, in either
mode, removes the staged files that nobody holds and that are older than 60
seconds, and a write a minute later sweeps again while any was left; once none
is, the store lists the directory no more. The age covers the moment before a
live writer takes the lock, and on Windows the one between closing the file and
the rename: there a lock keeps readers out of a file under any name, so the
writer lets go first, with the time of now on the file. On a file system without
locks nothing tells a killed writer from a slow one on another machine, whose
clock the age would be read by, so nothing is swept there. Another program's
files never carry the prefix, and a link or a directory that does is not the
store's.

A copy takes its name by a hard link, which fails where the name exists, so the
name holds the whole copy from the first moment. Android refuses an application
hard links, and some file systems have none: there an empty file made exclusively
claims the name and the copy replaces it, and a process killed between the two
leaves the empty file.

A read, a comparison with a base and a copy open the value through `open_value`,
which refuses a directory, a pipe or a device in its place without waiting for
it. A comparison and a copy read it in pieces of 64 KiB, versioned by
`StoredVersionBuilder` as they go; the page's IndexedDB hands a value over whole,
so on the Web both hold it. `WriteMode::Replace` never opens the value.

What is stored outlasts a loss of power through `flui_foundation::durable`: the
staged file is synced before the rename and, on Unix, the directory after it and
the parent of each directory the first write makes. On Windows a power loss right
after a write may bring back the previous whole value. On Apple systems a network
share refuses the full sync `std` asks for (`F_FULLFSYNC`), and `sync_file` falls
back to `fsync` there; without it every write to such a share fails.

Windows reports a sharing violation (32) and a lock violation (33) only by code;
both are `Busy`. `ERROR_ACCESS_DENIED` (5) is both lasting (a read-only file,
an ACL, a directory in the file's place) and passing (a holder that did not
grant delete sharing, a file pending delete), so a refused rename probes the
target. A directory or a read-only file is `Inaccessible`. A target that
refuses even an open requesting no access is pending delete and `Busy`: an ACL
does not refuse that open, and `fs::metadata` cannot tell, because on that
refusal `std` reads the attributes from the directory listing. A target that
then refuses to be opened for writing with code 5 is `Inaccessible` and never
retried; one that opens, or is held without write sharing, is `Busy`.
Machine-local values always live in `<local root>/.machine-local/`, so they
stay apart from roaming values when both roots are one directory (Linux),
however the two paths are spelled: the store never compares paths. No
`StorageName` starts with `.`, so neither that directory, the lock file nor a
staged file collides with a value.

`storage::file_store::tests` stops a write at
each step and reads the old whole value until the rename and the new one after
it; `two_threads_interleave_and_exactly_one_conflicts` holds one writer between
its comparison and its rename until the other has tried, and fails without the
lock; `a_store_sweeps_stale_staged_files_until_none_is_left` ages one orphan,
keeps a young one until it is old enough, and a foreign file;
`a_sweep_leaves_a_live_writers_staged_file` holds a writer whose staged file has
the age of a leftover, `a_copy_cut_short_has_no_name` stops a copy before it
takes its name, and `a_copy_takes_the_first_free_name` refuses it the hard link.
`storage::os_error::tests::os_error_classification_table`
pins the mapping of codes to `StorageError`, including the lock codes.
`tests/file_store.rs` covers the directory
created on the first write, a directory in the file's place, the lock, the
read limit, the two scopes under separate roots, one root and one root spelled
two ways, a long non-ASCII path; on Unix only, a pipe in the file's place and a
stale base refused against a sparse terabyte without reading it; on Windows
only, a read-only target
(`Inaccessible`), one held without delete sharing and one pending delete
(both `Busy`, reached through code 5 and the probe). `sync_all` matters only on
power loss, which no test causes; a killed process (`taskkill /F`) and two
processes on one directory are left to the dated native run.

### Every backend assembles pointers through one registry

Backends copy each native event into a plain `input::assembly::NativeReading`
(no `windows::*`, `objc2`, JNI or DOM type) and `decode` it against a
`ContactRegistry` (ADR-0217 §3). The registry keys a contact by surface, device
label and contact label, except the backend's reserved contact (a mouse on
Win32, AppKit and the Web, the Pencil on UIKit), which is one cursor whichever
device drives it: a reading naming another device or none moves it and it
carries the device that drove it last; mints pointer and device identities in order and refuses
permanently after the last; keeps a mouse's contact for the life of its device on
the surface; returns a lifted pen to hovering on the same identity until the
platform's leave, so its `Enter` and `Leave` pair up (a touch ends at `Up` or a
cancel, and any contact a cancel or a retirement removes, a hovering pen at a
window's focus loss among them, delivers the `Leave` for an `Enter` it delivered,
after which the platform's own leave is a silent orphan; a hovering pen whose label returns as
another kind leaves first); drives touch and pen sequences by their contact (a barrel button
changes within it, or while the pen hovers) and mouse sequences by any held
button; counts clicks only from OS settings a backend supplies (Win32 today, AppKit
reports its own count); folds trackpad components into one
`PanZoomAccumulator` session; and chooses each sequence's clock when it starts:
the performance counter when the device and the host report one, otherwise the
coarse stamp, after which that device stays on the coarse stamp. Stamps within a
sequence never run backwards. A reading is measured completely before anything is
committed: an undecodable one cancels its open contact as `InvalidInput`, an orphan
(a release, leave, cancel, touch move or gesture update for no open contact) emits
nothing, and both log a diagnostic. `MoveBatch` stamps a native batch's coalesced
readings on the contact's clock in order and fails the whole batch on one bad
reading; a failing prediction is only dropped. The reading that began the current
press sequence stays on the contact for a native drag start. Decoding allocates
nothing per event once contacts are open; a coalesced batch allocates the
vocabulary's sample buffer.

`input::assembly::tests` pins label reuse after
Up, primary admission, the mouse cursor's identity and cancellation, the
reserved contact across devices (`the_reserved_contact_is_one_cursor_across_devices`), the pen
contact rule, a lifted pen's hover until its leave, an entered touch's leave at its end, the originating reading, device hot-plug, identity exhaustion, click
counting across the OS interval and rectangle, gesture accumulation including the
session end, move batching, undecodable and orphan readings, a press before any
position, and clock rebasing, wrap, saturation, monotonic order and per-device
choice; `pointer_assembly_allocates_nothing_per_event` in
`tests/allocation/pointer_assembly.rs` counts allocations over every per-event
path with a positive control. The backends' own rows (Win32
`native_pointer_decoding_contracts`, AppKit
`native_pinch_and_rotation_share_one_cumulative_gesture`, UIKit
`native_touch_readings_keep_sensor_presence_and_pen_angles`, Android
`motion::tests`) pin only the copy into readings. Scroll phases
go through the shared `ScrollPhases` grammar, and a two-finger pan is a phased
scroll on every backend; a pinch's translation is
its focal point, which every `Update` refreshes (ADR-0217 §4;
`two_finger_pan_is_phased_scroll_on_every_backend`,
`pan_zoom_carries_only_scale_and_rotation`).

### Android motion events decode through a cfg-free translation

`input/android.rs` only copies each `MotionEvent` out of the NDK
into plain facts (`input::android::motion::Motion`: source, action, buttons,
and each pointer's tool, axes and history) and discovers its device's motion
ranges through Java; `input::android::motion::AndroidMotion` turns the facts
into readings, so Linux CI runs what the device runs
(`input::android::motion::tests`). Two decisions are
the translation's own:

- Android ends a hover with `ACTION_HOVER_EXIT` at the instant a pen or a
  cursor goes down and starts it again with `ACTION_HOVER_ENTER` when it lifts.
  The exit is held: a press from the same device at the same time continues the
  hovering contact, so a pen keeps one pointer identity from hover through
  contact and back, as on Win32 and UIKit; any other event, or an owner turn
  `EXIT_GRACE` (40 ms) after it, delivers it as a leave, since the press can
  reach the queue a turn after its exit and a pen leaving range sends nothing
  more. An enter for a contact still open is a move.
  (`a_pen_keeps_its_identity_from_hover_through_contact`,
  `an_exit_no_press_continues_is_a_leave`.)
- A touchpad in pointer mode reports finger tools from `SOURCE_MOUSE`. Its
  hovering finger is the cursor and is delivered as the mouse; its gestures
  arrive as fake fingers around the cursor and are never touches. A press
  whose first pointer carries `AXIS_GESTURE_PINCH_SCALE_FACTOR` opens a pinch,
  delivered as `PanZoom` scale about the cursor; one without opens a
  two-finger scroll, delivered as phased `Scroll` from the cursor by
  `AXIS_GESTURE_SCROLL_*_DISTANCE`, already in the owned sign; one with
  `AXIS_GESTURE_SWIPE_FINGER_COUNT` is a three- or four-finger swipe, which the
  system navigates with and FLUI does not translate; a press with a button
  held is a click. The axes stand in for `getClassification`, which
  `android-activity`'s event wrapper does not expose; both arrived in API 34,
  where the availability table starts reporting precise scrolling and
  trackpad gestures. (`a_touchpad_pinch_is_pan_zoom_about_its_cursor`,
  `a_touchpad_scroll_is_phased_from_its_cursor`,
  `touchpad_clicks_swipes_and_touches_stay_what_they_are`.)
- A pointer lifted with `FLAG_CANCELED` (API 33: the system rejected a palm)
  is cancelled, not released, so a tap under it never accepts
  (`a_cancelled_pointer_up_is_a_cancel_not_a_lift`).

The Java device query (`InputDevice.getDevice` and its motion ranges) runs
for every event but a move (`ACTION_MOVE`, `ACTION_HOVER_MOVE`, the events at
the sample rate), for a device id the cache does not hold, or for a source it
was not read for: a device the OS reset or removed is seen at the press that
starts a sequence and at the lift, exit or cancel that ends it (a reset
cancels its sequences) (`the_device_is_queried_for_every_event_but_a_move`).

A `MotionEvent` carries no estimated properties to revise.
A run on a device held the translation (see the
native recording section below).

### A native recording is the journal of one pointer registry

A native recording (ADR-0215 §4) holds what a backend hands the shared
decoder, not OS structures: a header with the backend, the clock anchors
(epoch, uptime, performance-counter count and frequency) and the registry's
setup (reserved contact, first identities, click settings), then one row per
registry call — a reading, a coalesced batch, a device hot-plug, a surface or
contact cancel. Replaying the rows through the same calls reproduces the
backend's `PlatformInput` on any host, so Linux CI exercises Win32 QPC
stamping, AppKit and UIKit uptime clocks, Android history batches and DOM
predictions. The format is the `HostInput` recording's framing (JSON Lines, a
major version, unknown fields skipped, an unknown variant a typed error). A
writer writes `FORMAT_VERSION`; a reader reads every version from
`OLDEST_READABLE_VERSION` on whose fields and shapes are the current ones, and
refuses a row, not the recording, whose value the current version bounds
tighter (version 4 bounds every ratio to the range a screen can have). Its
schema is `flui-protocol`'s `native_recording`, which a reader such as the
driver reads without this crate, and its codec is `journal::codec`
(`journal/`, a crate-level module, since it names the input feature's model
and the Win32 touchpad assembler its replay drives), built only in a debug
build with `native-capture`, or with `testing`, so serde never enters the
backend graph and a release build compiles no journal, though `flui-app`
turns the feature on in every build (ADR-0151 §16). The header declares every device label its rows read, with the
kinds they read it as, and the reader refuses a row that names another.

Recordings are captured in debug builds with the `native-capture` feature:
`journal::capture::capture` installs a sink on a thread, and
every registry created there while it is installed — a backend window's
included — reports each call before acting on it. A registry reports to the
capture installed when it was created, identified by session rather than by
index, for as long as that capture's guard lives; the sink runs with its own
reentrant calls skipped, and a panicking sink is dropped and leaves the
registry unchanged. A call made on the registry from outside a reading is
journaled by its caller: a Win32 wheel turn (`ContactRegistry::wheel`), a
scroll step on every other host, its phase already resolved and its place the
event's own where the event has one (`ContactRegistry::scroll`), and a
touchpad viewport's callback or abandonment (`TouchpadAssembler`), whose
pinch readings and pans are assembled unjournaled because replaying the
viewport row derives them again. The codec reads every number back to the bits it was
written from (serde_json's `float_roundtrip`): a cumulative pinch scale read
one ulp off replays a different transform than the device delivered.

A capture that is sent on rather than kept is `journal::lines::capture_lines`:
its `LineSink` gets each stream as the wire's `native_recording::Line`s, a
header once the stream's setup is done (its first row, so the header holds the
setup made before it) and then one line per row, each kept and redacted only
as the sink asks, but a header and a setup row (a device added or removed, the
click thresholds, the preferences, the displays, a window's state) always in
both, so a sink can keep them for a reader that joins later. The header it
sends names no device: the writer fills them in from the rows. It is the source
of the driver agent's `native` recordings (ADR-0288 §11). A host installs it
before its platform starts, since a registry reports only to the capture present
when it was made, so it names the backend from `current_host()`, the one
choice `current_platform` starts (`CurrentHost::backend`).

A recording journals one stream, which its header names: a registry's (the
default, the only one with a clock), a loop's application delivery (`app`:
system notices, session-end phases and reopens, reported by `AppDelivery`
before it delivers them), a window's delivery (`window`: each key event and
each input method event, in the order the window hands them to its handler,
reported by `WindowDelivery` as it delivers them, so every host's keys are
journalled at one seam and an input the window drops is not, ADR-0445), a platform's reads of
the system (`platform`: what each `Platform::preferences` and
`Platform::display_snapshot` read returned, an observation or a failure,
reported by `HostPlatform` after the host's source answers) or a window's
snapshots (`window_state`: the one it opened with and each one its
`WindowStateCell` published as changed, whole, reported after the cell's lock
is released; every host publishes through the cell, so no host reports them
itself). Each delivery, platform and cell opens its stream when it is made,
numbered with the registries in creation order. The `preferences` row is the schema
`flui-testing`'s `HostInput` recordings write their preferences rows in
(`flui-protocol`'s `native_recording::Preferences`), and both mirrors convert
through `flui_platform::PreferenceParts`, whose public fields make a new
preference a compile error in each until it is mirrored; a display converts
through `DisplayParts` the same way (a colour variant added to `DisplayColor` is
refused as unmirrored until the codec writes it), and a snapshot through
`WindowStateParts` and `CapabilityParts`. A display's id is issued
by its platform's registry and means nothing outside it, so a recording writes
its number as a label, a snapshot names its display by the same label, and a
replay issues one id of its own for each label across all its streams
(`DisplayKey::Injected`). A snapshot's revision is written as a fact; a replay
publishes the snapshot through `WindowState::successor`, so the replaying
window earns its own revisions and the successor's rules hold as they did live.
The recorder redacts what a key typed, input method text and window titles by
default (ADR-0215 §5) and marks each row that lost it (a character's text, a
dead key's accent, and the code and location that spell them and a `Process` or
`Unidentified` key; any other named key, the
modifiers and the time stay), and it replaces a display's name and gives
its persistent key a pseudonym counted within the recording, a row that stays
replayable. `NativeRecording::replay_into` replays every row, in order, into
a `ReplayTarget`, which takes the kinds of row it reproduces: a registry's rows
as the input the registry assembles, each other row as itself. A row the target
refuses, or one that lost its text, stops the replay with a `ReplayError` that names
the row and its line, never a skipped row; `replay` is the target that takes a
registry's input alone. The headless host is the target of the other streams
in the tests: its host events take the `app` rows, a headless window takes
the `window` rows and, through `HeadlessHostWindow::simulate_state`, the `window_state`
rows, and its
preference source and display controls take the
`platform` rows, answering the application's next read as the recorded one
returned. A failed read is the kind of `PlatformError` it returned and its
message; a headless source fails a read only as its own kind of source does,
so a failure of another kind is refused
(`app_recordings_replay_on_the_headless_host`,
`window_recordings_replay_on_the_headless_host`,
`key_recordings_replay_on_the_headless_host`,
`platform_recordings_replay_on_the_headless_host`,
`window_state_recordings_replay_on_the_headless_host`,
`captured_streams_replay_to_what_the_session_delivered`,
`a_capture_that_keeps_text_journals_each_key_as_delivered`).

The `window` stream also holds what the window's close and its text store host
did. `WindowDelivery` journals a `close_request` row when its handler (the
application's close guard, in `flui-app`) has answered, before the answer is
acted on: `close`, `keep_open`, `closing` (an earlier request was granted, the
handler not asked), `no_handler` or `panicked`, and whether the request waited
behind a running method. It journals `closed` with its cause: `granted_request`,
or `no_request` (the application's close command or the system taking the
window away, which ask no veto). Both go through `contain_owner_callback`, so a
sink that panics ends its capture and never drops a granted close. A replay asks
its window's handler only where the live one was asked (`close`, `keep_open`)
and compares the decision; `closing` and `no_handler` replay without asking,
`panicked` is refused as incomplete, and `closed` closes the window unless the
replayed request already did.

A pull-model input method (TSF, AppKit, UIKit, the Android and web mirrors, the
Linux text inputs) edits the focused store with no event, so its edits are
journaled at the store: in debug builds with `native-capture`,
`OwnerPlatform::text_store_host`, the one place a host is handed out, wraps it
in `journal::store_capture::JournaledHost` when a capture was installed as the
window opened (otherwise the host is handed out as it is). Every host handed out
for a window shares the window's `StoreJournal`, held in `RefCell` on its
delivery: the focused store and the `IdMint` of `RecordedStore` keys, never
reissued, so a lock deferred past a focus change names the store it ran on. The
wrapper serves a `JournaledStore` in place of each focused store and maps
`complete_composition` back by the presented store's identity. Each lock the
input method is granted becomes one `store_lock` row: every read and edit in
order with the store's answer (a refusal by its kind), and the document the lock
found when the recording does not hold it yet (the first lock after the focus,
and the first after the application changed the store, which the wrapped
observer notices). Geometry reads change nothing in the store and are not
recorded; an offset asked at a point is kept and not asked again on replay.
A document the recording already holds the store at (what the last lock found
and left unchanged) is not written again, so a store nobody observes does not
copy its text into every row. Whenever a lock runs unrecorded, for any reason
(nobody wants the row, the store is protected, the store's status panicked),
the journal forgets the document it held, so the next recorded lock records the
document it finds.

What the journal holds of a field is bounded by what the field allows and what
anyone wants. A protected store gives one `protected` row, with no text, range,
offset, length or lock kind, for as long as it stays protected, however many
locks its input method was granted: the count of locks would count the keys
typed. The row carries one bit, that a lock was granted on the protected field,
at the row's position: that something was typed or read there, never what or
how much. Its replay is refused as withheld. When the field stops being
protected, the next lock records its document like any other's, in full when the
recording keeps text: that is the text the user chose to reveal. A document
longer than `MAX_STORE_TEXT_BYTES` UTF-16 units is never read; a row holds at
most `MAX_STORE_STEPS` calls and `MAX_STORE_TEXT_BYTES` of text; a lock past
either, or whose body unwound, is written `incomplete` and refused on replay.
Whether the sink wants rows is a value the capture holds (`capture_wanting`'s
`AtomicBool`, which `capture_lines` updates from `LineSink::wants` at each row
that is not a setup row, a store's focus among them): a lock reads it with no
lock taken and no code of the sink's run, and while it is `false` the lock runs
untouched. Every call the journal makes into code it does not own runs
contained, and the host's own work happens whatever it does: in a lock the
store's status runs under `FirstPanic`, the granted body runs, and the first
failure is raised after it; at a focus the store's status, the sink and the drop
of the store let go run under `FirstPanic`, the host is told of the focus
(serving the store unjournaled when its focus row could not be written), and the
first failure is raised after; every row a lock or a window's close writes goes
through `contain_owner_callback`.

`store_focus` is not a setup row a late reader is handed, so focus changes never
crowd window state out of that prefix; a stream's `cut` is one, made whether or
not a reader wants rows, so a reader that joins after it is handed the cut with
the stream's setup. A reader that joins late gets the header with `joined_late`
set (`flui-runtime`'s `NativeLines::join`), and the recording begins at that
point. A reader relaxes an order rule only for context that would have come
before it: a lock on a store no focus row in the recording named (focused
before the join), and a first close row that follows a grant the recording did
not see; a store focused after the join, and every close row after the first,
are held to every rule. A replay refuses a lock on a store focused before the
join with `ReplayError::JoinedLate`. In any other case the reader refuses what no
live stream writes: a store focused twice, a lock on a store with no focus row,
a lock before the recording holds its store's document, and close rows in an
order no delivery writes (a second close, a request after the close, `closing`
with nothing granted, a request after a grant, a cause that contradicts the
requests). The in-process writers never write what their reader refuses, and
the recorder never holds more: `Recorder` counts each row's bytes and the rows
as they arrive, under the rule `NativeRecording::write` applies
(`flui_protocol::native_recording::Budget`, which the reader counts its lines
with too),
replaces the first row past either bound with a `cut` row naming why and keeps
nothing its source reports after it, so a recording holds at most `MAX_ROWS`
rows and `MAX_RECORDING_BYTES` of lines however long the capture runs; a row
longer than a line may be is held as a `Row::Gap` of one row, counted like any
row, so what the recorder holds always writes. A live writer never knows
whether another row comes, so it keeps room for a cut after every row.
`NativeRecording::write` holds every row: it checks its header first, refuses a
header or a row longer than a line with `CodecError::LineTooLong` and nothing
written, writes a recording within the bounds whole, and otherwise takes back
rows from the first one past a bound until a `cut` row fits, encoding nothing
past it, so a value the format does not mirror past the cut does not fail the
write. A `Row::Gap` is written as the format's `gap` line, read back as one,
and stops a replay with `ReplayError::Gap`. A line sink drops what a source
reports after its cut. `flui record --native` in `flui-cli`, which writes a
live stream's lines as they come, keeps the same `Budget`: a header longer than
a line opens no file, each row is admitted with the bytes its header grows by
to declare the row's devices, a row the file cannot hold on its own becomes a
`gap`, and the first line past a full bound becomes a `cut` that ends the file.
A replay of a cut recording replays every row before the cut and returns
`ReplayExtent::Cut` with its line and reason, never plain success. `StoreLock::replay_on` replays a lock under a
synchronous lock of the recorded kind, restoring the found document first, and
compares every answer: a read that answers otherwise is a
`ReplayError::Diverged` naming the row. The reader treats a recording as
untrusted input: a line past `MAX_LINE_BYTES` is refused before it is parsed, as
is a row past `MAX_ROWS` and a line that takes the recording past
`MAX_RECORDING_BYTES`, and a store lock's bounds, ranges, answer-or-error shape,
lock kind and protected emptiness are checked before any call is built
(`a_native_recording_past_its_bounds_is_refused`,
`window_store_and_close_recordings_replay_on_the_headless_host`,
`a_row_replayed_otherwise_is_a_divergence`,
`a_store_lock_the_recording_joined_after_is_refused`,
`close_rows_out_of_order_are_refused`, `a_recording_past_its_bound_is_written_cut`,
`a_live_recording_past_its_bound_holds_one_cut_and_nothing_after`,
`the_writer_refuses_a_line_no_reader_takes_and_writes_what_fits_whole`,
`a_live_row_past_the_line_bound_is_held_as_a_gap`,
`captured_store_locks_replay_to_the_document_they_left`,
`a_protected_store_journals_nothing_of_its_content`,
`a_protected_store_journals_one_row_whatever_was_typed`,
`the_granted_body_runs_when_the_store_status_panics`,
`the_host_is_told_of_a_focus_when_the_store_status_panics`,
`an_unchanged_document_is_not_written_again`,
`the_journal_reads_no_document_it_cannot_hold_or_nobody_wants`,
`a_store_lock_past_its_bounds_or_unwound_is_incomplete`,
`every_close_answer_and_cause_replays`, and `lines`'
`a_cut_is_a_setup_line_and_nothing_follows_it`). The driver's own `--record` of
these rows waits for the `flui-driver` crate.

On a Windows host the injected goldens are recorded: each child row of the native window contract
(`a_captured_native_pointer_session_replays_to_what_it_delivered` for a touch
and a pen from `InjectSyntheticPointerInput`,
`a_captured_native_mouse_session_replays_to_what_it_delivered` for mouse buttons
and wheels from `SendInput`) checks that its journal replays to exactly what the
window delivered, then holds it against its checked-in golden by shape
(`native_recording::capture::hold_against_golden`: the replayed events with
times left out and positions in device pixels). `FLUI_NATIVE_RECORDING_DIR`
also writes the fresh recording there, and `FLUI_NATIVE_RECORDING_BLESS`
(`--bless`) writes it over the golden. On another host, install `capture` on
the owner thread before the backend opens its windows.

The Android goldens were recorded on a device by a `NativeActivity` library
that installed the capture before the Android platform created its registry and
shared the codec and sink, then in the tests and now `journal::codec` and
`journal::recorder`, through `#[path]`. Each session, in a
fresh launch, is injected by the system (`adb shell input`, and `uinput`
devices the real `InputReader` reads: a pen with pressure, tilt and hover, a
touchpad in pointer mode), and the library wrote its journal and the `Debug`
of every pointer event its window delivered. The host test
`pulled_device_recordings_replay_to_what_they_delivered` of `native_recording_contracts` requires the replay
to equal what the device delivered exactly, then holds the recording against
its golden by grammar (`capture::grammar`: who entered, pressed, moved,
pinched or scrolled, in order, with each press's sensors), not by shape: the
device batches and resamples moves by its frame timing, so their number and
positions change from run to run.

A browser page has no file system, so the web goldens were recorded by
splitting the same steps between the page and the host. The page opened the web
backend under a `Recorder` (the capture, kept installed across the event-loop
turns the driver's input arrives on) and reported the recording as JSON Lines
with the pointer events the window delivered and the recording's replay; the
driver sent trusted mouse, pen and touch input over WebDriver BiDi, required
the replay to equal what was delivered (DOM wheel scrolls excepted: they have
no contact, so the registry never sees them), wrote the recording on the host
and held it against
`web_bidi_mouse_pen_touch.jsonl` natively
(the row `browser_sessions_hold_against_their_goldens` of `native_recording_contracts`, given
`FLUI_NATIVE_RECORDING_FRESH`). Its moves are single steps between pauses
longer than a frame, and touches move one at a time, since Chrome
interpolates a move over its action tick and its touch predictions depend on
timing; the shape is then the same on every run.

`native_recording_contracts` in `tests/native_recording/mod.rs` replays one
recording per backend (`win32_pointer_info_recordings_decode_to_their_host_input`
and its AppKit, UIKit, Android, Wayland, X11 and web rows, the web's Chrome capture
`web_bidi_recording_decodes_to_its_host_input` among them) against hand-computed
transcripts, writes each back byte for byte, refuses unknown variants, other
versions, out-of-range values and undeclared devices, and, with the feature,
pins the capture's journal, session identity, panic containment and reentrant
release and replacement.

Its `app_title_bar_snapshots_keep_their_wire_values_and_replay` row records actual
headless snapshots with shown, hidden and asymmetrically offset controls. It checks the
wire fields independently, replays the exact payload and distinct frame capability
slots, and refuses negative offsets; the format rejection row refuses both version 1
and a future version. `tests/window_state.rs` checks the same authored frames at open,
after commands and after leaving fullscreen. On Windows, `native_window_commands`
checks the system-frame fallback against the native caption style and refuses an
unsupported app-titlebar command without changing the snapshot.

### A window's input waits behind its capability snapshot

A window is opened with its handler (ADR-0254 §4), so nothing it delivers can
arrive before there is someone to hear it: the window's `WindowDelivery`
delivers the capability snapshot (`PlatformInput::Capabilities`, the
backend's availability table from `input::availability` with the presence its
device registry reports) as the handler's first `input`, before the open
returns, and every later capability change in order with the input around it.
A close request is a delivery of the same FIFO: asked at once when nothing
runs, and raised behind a running method (a `WM_CLOSE` sent from inside
`input`) it keeps the window for now and is asked after the method returns,
a granted one closing the window by the host's deferred close (Win32 posts
`CLOSE_WINDOW`, headless closes by command, AppKit sends `close`).
A state change noticed during a read (`WindowDelivery::state_changed_after_read`)
is queued and delivered in an owner turn the window asks for
(`WindowDelivery::resume_through`: a posted `DELIVER_QUEUED` on
Win32, the loop's owner signal on headless, AppKit, UIKit and Android).
The host keeps no input for a handler still to come: a handler that cannot
take its input yet keeps it itself (`flui-app`'s `WindowRoutes` holds what
arrives before the window's presentation exists and hands it over in order).
A delivery raised inside a handler method waits for it: an input that needs an
answer gets the deferred form of its result (ADR-0207) and is delivered once,
after the running method returns. A method's panic is contained at the call
point, the tail behind it is still delivered in order, and the first payload
is resurfaced afterwards; remaining work is resumed by an owner turn the
backend's `OwnerSignal` schedules (`OwnerSignal::owner_wake` into `OwnerTurnSlot`), so an idle
application still drains it.
The tests of `tests/input_capabilities.rs` pin
the order (`the_first_event_after_open_reaches_the_handler`,
`capability_change_is_ordered_with_input`,
`input_raised_from_input_is_delivered_after_it`) and the panic
(`a_panic_on_the_snapshot_is_resumed`); `window_handler_obligation_table`
pins each method's obligation on the delivery itself.

Which devices are present is read, never sent: a host gives its `WindowDelivery`
a reader over its `DeviceRegistry` (`WindowDelivery::read_devices_through`), and
the delivery compares what it reads with what the handler was last told after
each pointer event but a cancel, so a change is told right behind the event that
brought it. A device that came or went while a reading was decoded is an event
of every window that shares the registry (`input::assembly::is_device_change`):
X11 and Wayland have one registry for a connection, Android one for the
activity, headless one for the platform and Win32 one for each window. A device counts as
every kind it was read as, so an Android tablet's one digitizer is touch and
pen. X11 and Wayland list their devices at open, Win32 its digitizers and
touchpads (`GetPointerDevices`), and Android learns of a device from its first
event; AppKit, UIKit and DOM readings name no device, so nothing is present
there ([gaps](../../docs/gaps.md#pointer-and-keyboard-gaps)). The rows
`the_devices_present_follow_the_events_of_their_registry` and
`the_last_capabilities_heard_are_the_current_ones` of
`window_handler_obligation_table` pin the order, and
`a_device_a_gesture_brings_is_every_windows` the windows.

### Every backend's haptics table is a pure function

`haptics::degradation`, the haptics model, holds each backend's ADR-0210 §7 row as a
function from the device's facts (OS version, API level, primitives, pen
waveforms) to the native call and its `HapticOutcome`; the native backends call
it, and Linux CI runs every row (`degradation::tests`). A source the backend
does not know plays on the window's actuator (`actuator_for`,
`degradation::tests`), and the conformance table's
haptics rows hold every backend to that and to its claimed capabilities. Where a
backend can only step between values, a step takes the lower of its two ends, so
no table raises an intensity.

Where an Android 36 device has envelopes, the whole pattern plays as one
`BasicEnvelopeBuilder` envelope: silent steps join the events, and a continuous
event ramps to its first point in one millisecond, the shortest step an envelope
takes, then holds it. A pattern of continuous events plays exactly; one with
transients reports `Approximated`, because a transient becomes a 10 ms pulse in
the envelope: the public `Composition` takes only primitives, so no single
effect mixes the two. Transient-only patterns are compositions of primitives
chosen by sharpness and intensity; overlapping events, and devices without
envelopes, take the amplitude waveform. Composition delays count from the
previous primitive's end, so the backend subtracts the durations API 31 reports.

iOS plays tier 1 through the view-bound generators from 17.5 and the view-less
ones before, and patterns exactly through Core Haptics. Each event is its own
`CHHapticPattern`, started at its time on the engine's clock, because a
parameter curve scales every event of its pattern; a curve longer than Core
Haptics' sixteen control points is split into curves that start where the one
before ended (`ios_pattern_parts`). The engine is created on the first pattern;
its stopped and reset handlers only record the restart obligation and wake the
main thread, which restarts it, and a pattern requested meanwhile plays its
fallback (ADR-0210 §8). The macOS and iOS paths have only been compiled. The
Web path ran in headless Chrome: before the
page's first trusted click `navigator.vibrate` is refused for want of user
activation and the window's actuator reports `Unavailable` with no
capabilities; after it a request is `Submitted`. Chrome's own answer is all
that ran: a headless desktop has no vibration motor.

Android tier 1 posts `performHapticFeedback` to the Java main thread, which
owns the decor view, and the owner never waits for it (ADR-0348 §2): a busy
Java thread, or one blocked on the native thread in a lifecycle callback,
never stalls the owner. One call waits at a time (`AndroidViewAnswers`): a
request made while it waits posts nothing and reports `Suppressed`, since a
call queued behind a stalled thread would only play late. The Java thread
answers each call as it makes it; `false` (feedback off for the view or the
system, or no window) is a state of the view, so later requests report
`Suppressed` until a call plays again, and otherwise a request reports the
table's outcome. A JNI failure is logged; it, or a posted call dropped unrun, is
counted as answered, one call's event that changes nothing after it.

Android pattern vibrations go to the `Vibrator`, which needs the install-time
`VIBRATE` permission (this crate declares it and `flui build` writes it into
the manifest, ADR-0307). Without it the
backend reads the vibrator as offering nothing, so its patterns report
`FallsBack` and play their fallback through `performHapticFeedback`, which needs
no permission, rather than claiming what the vibrator would refuse. Every
pattern carries the touch usage, `VibrationAttributes.USAGE_TOUCH` from API 33
and sonification audio attributes before it (`android_vibration_usage`), so the
touch-feedback setting and intensity govern it. On a Galaxy S21 (Android 15,
amplitude control, no primitives) a device run played the
semantic feedback and a continuous swell as touch vibrations, and
a two-tap pattern falls back, as the table says. Android 15 also files a short
effect sent without attributes as touch, so the usage is not observable there;
`degradation::tests` pins it.

A Win32 window has no actuator of its own (`InputHapticsManager` is
unpublished), so it plays on the pen in range of it (ADR-0210 §5): the pen a
request names while the window's pointer registry holds it open, touching or
hovering, otherwise the pen read most recently (`ContactRegistry::pen_contact`,
`a_pen_in_range_is_its_haptic_contact`). Its pointer id gives the
`SimpleHapticsController` through `PenDevice::GetFromPointerId`, read on each
request since the pen behind a pointer is the OS's; with no pen in range, or no
controller, both tiers report `Unavailable`. The controller's calls come from
`pen_timeline`, which hands a continuous waveform its length where the
controller takes a play duration and stops it at its end otherwise
(`degradation::tests::pen_timeline_rows`), and a per-window worker
thread, in the multithreaded apartment, makes each at its time; a newer request
replaces what is left of an older one, and dropping the window's actuator stops
what still plays. The worker's mailbox holds one request: one the worker has not
taken while a controller call stalls (a Bluetooth pen's HID write leaving range)
is replaced unplayed, and a waveform reached more than two frames after its time
is skipped, so feedback never plays late in a burst
(`a_stalled_pen_worker_plays_only_the_newest_request_and_never_late`). `a_window_without_a_haptic_pen_in_range_reports_unavailable`
drives a real window on a Windows host, with no pen and with a pen pointer the
OS has no pen device for; no haptic pen has played through it yet.

### Win32 precision touchpads are DirectManipulation viewports

`WM_POINTER` reports a touchpad's contacts but not a two-finger pan, its
inertia or a pinch. Each Win32 window owns a manual-update
DirectManipulation viewport over its client area, created beside its text
services from the platform's COM apartment; a window whose viewport does not
initialise reports `precise_scroll` and `trackpad_gestures` `Unavailable`
(`input::availability::windows`), otherwise `Native`. The system offers a
contact in `DM_POINTERHITTEST` to the window under it; only a `PT_TOUCHPAD`
pointer is handed to the viewport, so touch and pen stay raw `WM_POINTER`
contacts. The viewport's handler only sends a plain `ViewportReading`
(status or content transform) over a channel; `Update` runs it synchronously and
the window takes the readings afterwards, so no user code runs inside a COM
callback. The viewport is shared as `Rc<ComViewport>` and every COM call runs
with no `RefCell` borrow of the window's touchpad held. Delivery goes through
a per-window outbox: an input callback that runs a nested message loop (a
dialog, a menu) can pump again from its `WM_TIMER` or `WM_PAINT`, and that
nested pump appends behind what the outer pump has not delivered yet, so the
outermost delivery keeps decode order (a nested `Changed` never overtakes the
outer one, a cancellation never precedes the steps it ends).

`input::windows::direct_manipulation::manipulation` is the cfg-free decoder, replayed from a
checked-in recording on Linux CI. A manipulation is a pan or a pinch, decided
by whichever passes its slop first (2 device pixels of translation, 2% of
scale), since a pinch's centroid drift is not a scroll. A pan is phased
`Scroll` (device pixels, positive when the offset grows, so fingers moving up
scroll down); `Inertia` ends the finger phase and starts
`ScrollPhase::Momentum*`; `Ready` ends everything and asks the window to
return the content to the origin, and the content update that causes arrives
while nothing is open and is not input. A pinch is `PanZoom` on a trackpad
contact at the cursor; the viewport is not configured for rotation, which a
touchpad does not report. A pinch whose fingers lift with the centroid moving
ends at `Inertia`, and the coast that follows publishes nothing but is still
reset at `Ready`, so scale never accumulates across pinches. A status that is
not `Running`, `Inertia` or `Ready` (`Disabled`, `Suspended`) cancels what is
open. Every reset re-anchors the decoder at the origin, so the next
manipulation is measured from where the reset put the content even when the
window discarded the reset's own content update (a paused window does).
Until a slop is passed the fingers rest: `Running` begins a `TouchpadHold`
on a trackpad contact of its own, the pan or pinch cancels it as it begins,
and a stop with no slop passed ends it, so a framework fling stops when the
fingers touch, as the viewport's own momentum does
(`a_manipulation_inside_the_slop_is_a_hold`). Swipes of three fingers or more
stay the shell's: no Win32 path reports them to a window.

Pumping is the window's own: `WM_PAINT` pumps a running or coasting viewport
before the frame callback, `WM_TIMER` (8 ms, clamped by the system) paces a
manipulation no frame serves and still fires inside menu and drag loops, and
a pump that delivered input invalidates the window so the next step is drawn
without the application asking for a frame. A resting viewport has no timer
and costs a frame nothing. `WM_ENTERSIZEMOVE` pauses the viewport (open
phases are cancelled, the content reset, contacts declined, the timer
stopped) and `WM_EXITSIZEMOVE` resumes it. A
failing `Update`, or `WM_DESTROY`, cancels what is open and releases the
viewport (disable, remove the handler, abandon, deactivate) before the
window's callbacks go; the COM apartment outlives its interfaces. After a
failing `Update` the window republishes its capabilities without
`precise_scroll` and `trackpad_gestures`, since two-finger scrolling then
reaches it as wheel ticks (`a_failed_viewport_withdraws_the_touchpad_capabilities`).
A frame takes the cursor where it last read it when it cannot be read, and a
viewport that has never read it stops and drops the manipulation (its next
contact starts it again) rather than placing it at the origin. The
viewport's content rectangle is far larger than the window so the system
never rubber-bands a manipulation.

The decoder rows (`manipulation::tests`), the recording and the
capability table run everywhere. On Windows,
`touchpad_viewport_initialises_and_survives_its_messages` initialises a real
viewport and sends it its messages, and the in-crate rows
`the_window_pumps_paces_and_pauses_its_viewport` and
`destroying_the_window_cancels_what_is_open_before_it_closes` drive a real
window's pump, frame request, pacing timer, nested delivery, size-and-move
pause and teardown with readings sent into the viewport's own channel. No
precision touchpad has driven a manipulation: that run is
`docs/platform-parity.md`'s condition for ✅.

The recording `win32_direct_manipulation.jsonl` is a regular native recording:
the codec's `viewport` row carries one viewport callback (a status or the
content's scale and offset) with the cursor, scale and clocks of its frame, its
`viewport_abandoned` row one abandonment (the window or its viewport going
away, or a size-and-move pause), and `native_recording_contracts` replays them
through the same `TouchpadAssembler` and the same registry (the pinch is the
registry's gesture reading). Its header's `provenance` says it was written by
hand from the documented callback order. The capture journals both calls as
these rows (`a_captured_registry_journals_the_recording_it_replays`), so a
`native-capture` run of the window on a precision touchpad records the golden
that certifies it; no injector reaches the touchpad, so that run needs the
hardware.

Hardware verification still owed (the Windows device run, on a machine with a
precision touchpad; none of these has run):

1. Sign convention: two fingers moving up scroll the content down (scroll
   offset grows, `dy > 0`), moving left gives `dx > 0`, with Windows'
   "scrolling direction" setting flipped both ways; the viewport must not apply
   that setting a second time.
2. Slop and mode choice: a slow two-finger pan never starts a pinch, a pinch
   whose fingers drift never scrolls, and the first scroll step is not lost.
3. Inertia feel: a flick coasts as `MomentumBegan`, `MomentumChanged`,
   `MomentumEnded` at frame cadence with no stall at the first step, a touch
   during the coast ends it (`MomentumEnded`) and begins a new pan, and the
   8 ms timer plus the self-invalidation keep frames coming with an otherwise
   idle application.
4. Reset: after `Ready` the next manipulation starts from the origin (no
   jump), at 100%, 150% and 200% display scale and after a window resize.
5. Modal-loop pause: starting a window drag or resize with a manipulation
   open cancels it (`Cancelled` or `MomentumEnded`), contacts during the loop
   are declined, and scrolling works again after `WM_EXITSIZEMOVE`.
6. Contact routing: with two windows, the manipulation reaches only the window
   under the cursor; touch and pen contacts never reach the viewport; unplugging
   the touchpad mid-pan cancels it.
7. Capabilities: `precise_scroll` and `trackpad_gestures` read `Native` on
   such a machine and `Unavailable` when DirectManipulation cannot start.

### Win32 drag and drop runs `DoDragDrop` on the owner window's next turn and paces frames from a thread

The platform owns one `OleTransfer`, its only `DragTransport`. Every window
registers an `IDropTarget` with `RegisterDragDrop` as it is created (after its
text services, so OLE needs the apartment `OleInitialize` entered, not a bare
`CoInitializeEx`) and revokes it in `WM_DESTROY`, leaving a drag still over it
first. A drag entering a window mints an offer in the transfer's table, keeps
the drag's data object for lazy fetches until the target
concludes the drop or the drag leaves, and answers `DragEnter`/`DragOver` from
the feedback the window cached, narrowed to one permitted action. The drop's
action is that cached answer; a refused drop leaves instead. Formats map one to
one (`CF_UNICODETEXT`, CF_HTML, `CF_HDROP`, `PNG` and a registered format per
media type); the session identity travels as the format registered under its
bare media type, with its parameters in the data, because Win32 cannot register
a format per session. The mapping, the byte layouts, the effect mapping and the
drop source's decision are the platform file's pure module,
`drag::windows::crossing`, checked on every host; the COM side is the rest of
`drag::windows`, its COM objects in `drag::windows::com`.

The data object of a drag from another application is a proxy whose calls that
application's thread answers when it likes, so the owner thread fetches nothing
through one (`drag::windows::foreign`). The offer keeps the object by its entry
in the process's global interface table, a number any thread turns into a proxy
of its own; an agile reference (`RoGetAgileReference`) would do as well and
needs a COM pointer shared between threads. Each fetch runs on a thread of the
multithreaded apartment under the places and deadlines of `drag::reads`
([below](#another-applications-content-is-read-off-the-owner-thread-its-size-first)),
decodes there, asks again a source that refuses the call as busy, and is
cancelled with `CoCancelCall` once nobody waits for it. What the drag offers is
still read on the owner thread as it enters: the source is inside its
`DoDragDrop` then, whose loop answers. An object the owner thread serves itself
(FLUI's own drag: no proxy, `foreign::is_foreign`) is fetched as it is asked
for, since a fetch from another thread would come back to it.

A source may take its data back once `DoDragDrop` returns, which is when the
target's `Drop` does. A source that serves longer says so
(`IDataObjectAsyncCapability`, `GetAsyncMode`): `Drop` starts an operation and
returns, and the operation ends on a thread of its own
once the target concluded the drop and the last read let go of the object: with the
drop's effect where the target has the data, and else with `E_ABORT` and none. The
source is asked from a thread of its own, before the target is told of the drop
(`ForeignReads::start_operation`), and again while it refuses calls for now. One
that waits for `Drop` to return answers at once, so the target is told after the
answer or after 50 ms (`START_GRACE`), in which nothing else of the thread runs. One inside
a fetch asked for during the drag answers no call until it has served it, a wait
the owner thread takes only where its messages run. Once `Drop` has returned the
source is asked no more (`ForeignObject::drop_returns`), and an operation it was
just starting ends the same way. At most `host::MAX_TRANSFERS`
threads ask at a time; a drop past them is one whose source is not asked.

Until its source has said that it serves on, `Drop` waits until the target concludes
the drop, at most `host::TRANSFER_TIMEOUT`, whoever serves the object: its answer is
what a source of a move deletes its own by, so `Drop` answers the action only to a drop
concluded `Taken`, and `DROPEFFECT_NONE` to one that failed or is not concluded in time
(`WaitingSource::answer`). It runs the thread's messages itself
(`owner::windows::deadline_wait::wait_running_messages`) under the owner window's
modal pacing (next), so windows keep drawing. COM's own wait
(`CoWaitForMultipleHandles`) chooses the messages it runs, and on Windows drew no
frame for as long as it lasted. What the user does with the pointer, the pen and
the keyboard stays in the queue: a press taken inside the wait could start a move,
a menu or a drag, whose loop keeps the drop's source for as long as the user
likes. A drag session accepted meanwhile starts once the drop has returned. A
request made later is served as long as the source still answers.
`drag::windows::foreign::tests` run both kinds of source from a thread of their
own, and `a_drop_waits_for_the_data_another_thread_serves`,
`a_drop_on_a_source_inside_a_fetch_keeps_the_windows_drawing` and
`a_session_accepted_while_a_drop_waits_starts_after_it` the drop on a real
window; a source in another process is owed
([gaps](../../docs/gaps.md#no-native-drag-and-drop)).

A window's drag source starts the session the runtime asks for, but not inside
the call. The host calls it once its outermost runtime callback ends, which is
still inside the window's own callback drain; a modal loop there would queue the
source window's input and frames until the drag ended. So the start records the
request (one at a time; a second is refused with `DragError::Unsupported`, `Unavailable`) and
posts `START_DRAG` to the owner window, whose procedure hands it to the
transport's own `OwnerMessages` hook, which runs `DoDragDrop` on a fresh turn of
the message loop; a request whose message never runs is told `Cancelled` when
the owner window is destroyed (the hook's `destroyed`) or the platform goes. `DoDragDrop`'s loop follows the mouse
alone, and a pen or touch contact the window takes as `WM_POINTER` is never
promoted to mouse input, so it sets no mouse button in the key state the loop
reads: a start whose contact is a pen or touch (by the window's pointer
registry), or with no mouse button held, is refused with
`DragError::Unsupported` (`NotOnThisPlatform`) and the drag stays in its window (ADR-0211 §11,
`a_drag_the_os_loop_cannot_carry_stays_in_its_window`, the pure rule
`os_loop_buttons`). The drop source drops when the buttons held at the start
are released and cancels on Escape or on another button.

`DoDragDrop`'s loop waits for input and for messages other threads send, and
nothing else: while the pointer rests it dispatches no posted message, timer or
paint, so the main loop's deadline delivery and a `WM_TIMER` would both stall.
The session runs under the owner window's modal pacing, whose clock is a
thread that sends `MODAL_FRAME` to the owner window, which the loop's wait does
dispatch: the owner delivers a due wake deadline as the main loop would (once
per frame generation), sends `WM_PAINT` to every invalidated window with
`UpdateWindow`, and sets the thread for the next delivery by the rule every
modal loop shares (see "A modal loop asks for frames by the main loop's rule"):
with nothing due the thread sleeps until the thread runs the platform's code (a
drop target's event, a window message) or another thread hands the owner work, and
a knocked delivery dispatches the posted work and the owner's turn too. The session's
callbacks run with no `RefCell` borrow or lock held across a COM call or a
dispatch: the provider is leased out of the data object while it runs, so a
fetch from inside it is refused rather than reentered, and every COM method
contains a panic as `E_UNEXPECTED`.

A drag that leaves its window on the window's mouse capture asks
`PlatformWindow::window_at` what is under the pointer before it escalates: the
point goes to the screen with `ClientToScreen`, `WindowFromPoint` and
`GetAncestor(GA_ROOT)` honour the desktop's stacking order, and only a window
whose context this thread reaches is the process's own; a point over its frame
rather than its client area, over another application's window, or past the
device coordinate range answers `Outside`. The runtime then reaches a sibling
window of its own without starting `DoDragDrop` (ADR-0211 §2).

`ole_drag_and_drop_on_real_windows` runs on a Windows host: the registration,
OLE's calls on a window's registered target (answers, drop, fetches of every
format, a refusal, a provider fetching from inside itself, a window its drag
callback closes), the deferred start through a real `DoDragDrop`, a second
window's frames while the loop rests, a drop into a FLUI window through the
real loop, woken by posted mouse moves rather than the system pointer (on the
desktop that takes input, ADR-0355 §4), and
`window_at` across two placed real windows.
`crossing::tests` pins the pure half everywhere, and
`a_delivery_sets_the_timer_for_what_is_due_and_nothing_else` the pace. Not run: a drag to
or from another process (Explorer, a browser), a held mouse button, pen or
touch, and a whole `flui-app` with two runtimes.

### Calls into the Android SDK go through generated bindings

`android_sdk/` holds `jni`'s `bind_java_type!` declarations for the SDK members the host calls,
generated from `android.jar` by `jbindgen` and checked in (ADR-0377 §5): a misspelt class, method
or descriptor is a name those modules do not declare, so it does not compile, and
`compiler_guards` builds `android/os.rs` on Linux to show it
(`tests/ui/android_sdk_member_is_misspelt.rs`; the other generated files build only in the Android
type-check). `android_sdk/members.txt` lists the members, one
DEX signature a line, and `tools/android-sdk-bindings.sh <platform-dir>` writes the modules from
the SDK platform of `platform-support.toml`'s `target-sdk`; `--check` compares them with what
that platform generates. A binding type holds the members of one class that need one API level,
named `…Api<N>` above the floor (`VibratorApi26`, `VibratorApi33`): `jni` looks up every method of
a binding when the binding is first used, so one binding holding a newer member would fail as a
whole on an older device, where each type fails alone, with an error, as the hand-written
call of its member did. `haptics::android`, `clipboard::android`, `preferences::android`,
`display::android`, `window::android`, `input::android`, `text::android`, `http::android`,
`accessibility::android` and `owner/android/`'s `launch`, `java_host`, `java_view` and
`result_bridge` call the SDK through them. What those files still write by hand (`jni_str!`,
`jni_sig!`) goes to FLUI's own Java classes (`FluiView`, `FluiHost`, `FluiActivity`), which are
not in `android.jar`; `drag::android` calls only `FluiView` and the class of a `String` array.
`accesskit_android` is built on the same jni 0.22, so TalkBack's node provider hands the adapter
the native method's own environment. `flui-system` generates
its own set (`crates/flui-system/src/android_sdk/`) with the same script
([gaps](../../docs/gaps.md#jni-calls-are-hand-written-signature-strings)).

### An HTTP request runs on a few threads, one hop at a time

`http::blocking` runs the requests of every native host: a queue, the threads that empty it, the
head and body queues between a thread and the reader, the redirects and the decoding of a body.
A `Stack` under it opens one connection for one hop, and answers its head and its chunks: `ureq` on
Linux, WinHTTP, `NSURLSession`, `HttpURLConnection`. The stack follows no redirect, keeps no
cookie and caches nothing, since those rules are the contract's (ADR-0498).

- **Kept answers.** A request that asks (`HttpRequest::keep`) goes to the disk first, as to one more
  origin with places of its own (`blocking::serving`), and from there on to its server with the
  question whether what is kept still holds. What may be kept and how long it holds are functions of
  the contract; `blocking::kept` holds the files, one for an answer, whole or not there (ADR-0612).

- **Threads and places.** At most 64 threads for a client, each kept for ten seconds without work
  (`blocking::workers`). An origin has six places of its own, and up to 32 while its connection
  carries many requests at once, which `Connection::multiplexes` says; what it takes past six comes
  out of 26 places that all origins share. The next place goes to the origin with the fewest
  requests under way. A redirect to another origin gives its place up and waits for one there.
- **Limits.** One watchdog thread keeps every request's deadline and idle limit and aborts the
  connection of a hop that is late (`blocking::watchdog`). It looks at an exchange when its next
  limit would fall, so a chunk that arrives costs it nothing. The silence counts from the hop's send
  on, but not between the two steps a stack tells of the request's own body (`Upload`). An `Abort`
  may be called from any thread while the hop's own thread is inside the stack, whose own time
  limits are off; one that comes before the connection is there is kept (`Slot`, `Disconnect`), and
  a connect it does not reach (each of `ureq`'s, and one that `HttpURLConnection` had only begun)
  has the idle limit as its own.
- **A decoded body** is read a piece at a time (`blocking::body`), so the request's limit counts
  the bytes the application gets, and a body that swells ends at it. A body shorter than its
  `Content-Length` fails.

### Android's Java side is `FluiActivity`, its queue and `FluiView`, in the APK

The Java classes (`FluiActivity`, `FluiHost`, `FluiView` and its helpers) are compiled from
`android/java` into `android/classes.dex` by the `Android dex` workflow, checked against the
sources by `tests/android_dex.rs`, and declared in this crate's
`[package.metadata.flui.declares.android]` (`dex`, `java`; ADR-0307 version 2), so `flui build` packs the dex of the `flui-native` an application
links into its APK, and a Gradle build compiles the sources. The generated manifest names
`FluiActivity`, a `NativeActivity` subclass, with `hasCode="true"` (ADR-0255 decisions 1 and 4).
Before the platform starts, `owner::android::java_host` reads through the Activity's class loader
whether the APK has `FluiHost`, whether its `PROTOCOL` is the library's, whether the Activity is
a `FluiActivity` and whether it owns `FluiHost`'s queues; anything else refuses the start with
`PlatformError::HostProtocol`, `Init` or `SecondActivity`, naming what it found, before any
native method is bound (decision 5, ADR-0366). `owner::android::java_view`
then loads `FluiView` through the same loader on the Java main thread, binds its native methods
with `RegisterNatives` on the class it returned (`FindClass` would search the system loader), and
lays one full-window view over the Activity's content (ADR-0348). Every owner-to-view call is posted
(`JavaView::post`, or `post_or` when a refusal must still discharge an obligation, as a drag the
view could not start must still end); every native method only queues a `ViewEvent` and wakes the
owner, which delivers them in order each loop turn, and contains a panic before it reaches the
JVM. The view holds a `Box<Weak<JavaView>>` as its handle; `detach` clears the view's copy and
then frees it, both on the Java main thread, the only thread that calls the view's natives.

`FluiActivity` forwards what `NativeActivity` drops into queues in `FluiHost` (ADR-0255 decision
2): `onTrimMemory`, at most one entry per trim level; each intent `onCreate` and `onNewIntent`
receive, at most `MAX_OPENED_ITEMS`; and each answer `onActivityResult` brings to a request for a
result (below). The queues are Java statics: they buffer what arrives before `android_main` runs
or between two platforms of one process. A process runs one platform, in a task of its own
application (ADR-0366 §2): `FluiHost.admit` decides in `onCreate`, before the library starts, which
instance owns the queues, and any other one starts the Activity again in the application's own task
with what it received, granting it the shared URIs, or, already forwarded beside a live owner,
queues it for the owner, and finishes. `owner::android::admission` is that decision as data, held
to the Java side by its test. Such an instance runs none of the application: `android_hands_over`
tells the entry first, and `java_host::check` refuses it with `PlatformError::SecondActivity`.
`java_host::HostQueue`
registers `nativeWake` and binds its wake handle (a `Box<Arc<Inbox>>`) on the Java main thread
when the platform starts, and an entry queued before wakes it at once; each later entry wakes the
owner, which takes the inbox's flag and only then drains the queue through JNI, each loop turn,
running or not. `bind` and the reads take the Activity and answer a non-owner nothing, so a
finishing platform takes nothing that arrived for its successor, and a new owner forgets the old
handle. At the loop's exit `FluiHost`
forgets the handle, unless a later platform bound its own since, and the handle is freed, both
on the Java main thread, the only thread that passes it to `nativeWake`. The Java side queues
and wakes and never waits for the owner; the lock guards the deques alone.

A capability provider reaches the Activity through its context (`ProviderContext::activity`,
ADR-0154 §9, ADR-0340 §2). It is the Android host's alone, so it is no position of the host table
and no method of `Platform`: `android_platform` returns an `AndroidStart` with the platform and
the bridge of the Android loop's `owner::android::result_bridge::ResultBridge`, and `flui-app`'s
Android runner installs the bridge in the registry's `HostBridge` for the loop's life. Every
Android platform has one: the epoch its requests carry, which `FluiHost.nextEpoch` gives each
platform of the process, is read before the platform starts, and one that cannot be read refuses
the start. The `Activity` a provider gets is scoped by the `CapabilityId` its registration minted
(compared by address, so no caller names another capability by its string); the capability's
name, which the registry holds unique and to the `ResultKey` rule
(`CapabilityConflict::InvalidName`), keys requests across Activities, so a request's `RequestKey`
is two parts, the capability's name and the provider's key, kept and compared apart in Rust, in
Java and in the saved state. Installing the bridge hands it its `ResultMint`
(`ActivityBridge::bind`), the only maker of the tickets, data, results and requests it hands
providers. A request is a `ResultToken` the bridge mints per call (`ResultTokenMint`, never
reissued, so a token is also its request's age) and the epoch. The provider fills an `Intent` the
bridge made and lends it (`IntentFrame`), so no reference flows from a provider's JNI code into the
host.

Every closure the host sends to Android's Java main thread goes through
`owner::android::main_thread::post` (or `run`, for a step whose only report is its failure, which
calls `post`), which runs it inside `os_entry` and reports each exit but success; the identifier `run_on_java_main_thread` appears nowhere else in a
build, the tokens of macro calls and `macro_rules!` bodies included. android-activity would only log a posted
closure's panic and lose what it owed; under `post`, a work's report settles it (the insets query
answers none), and every capture of the work, the report's included, is destroyed inside the
boundary on every exit, since the last reference to a host object may be one of them
(`every_capture_of_posted_work_is_destroyed_inside_the_boundary`). `FluiView`'s installation is
`owner::android::view_install::ViewInstall` over the JNI calls it makes: the handle the view names
its bridge by is freed only once no view in the window names it, so an installation that Java
refused, or that stopped short after Java took the handle, asks the window for the view naming it
(`FluiView.handle()`), detaches it and frees the handle, and keeps the handle when the window cannot
be read; a `detach` that fails keeps it too
(`every_exit_of_the_installation_frees_only_handles_no_view_names`). Every native method of
FluiView's classes is one call of `owner::android::native_call::jni_native`: Java receives the method's answer, or its "nothing" (`false`, `0`,
`null`, no value) after a failed JNI call or a panic, and never a pending exception, which
`ClearsPending` describes to the log and clears on every exit
(`a_native_method_answers_and_leaves_no_exception_pending_on_any_exit`): each caller is a
framework callback on the main thread that catches nothing, where an exception would end the
process. A contained failure costs the one call; the Activity goes on. android-activity keeps work it cannot deliver
rather than dropping it, so the dropped-unrun report may never come on Android: a launch reports
`taken` from its body, and one the Java main thread has not taken within `HAND_OFF_LIMIT` ends as
`HandOffFailed` at that deadline, which the loop's poll waits for (`LoopTurn::hand_off_deadline`);
a failed or panicked hand-off ends it at once. There `FluiHost.launch` picks the request code
Android sees from the range it keeps for the host (`FIRST_HOST_CODE..=LAST_HOST_CODE`, within 16
bits; an application's own codes below it pass through untouched), holds the start until
`onStart` while the Activity is stopped, and answers `ANSWER_TOO_MANY` past `MAX_OPEN` open
requests across the process or `MAX_OPEN_PER_CAPABILITY` of one capability's, every Activity's
counted; `FluiHost.cancel` takes a started request off at once and parks its code until Android's
answer for it, which reaches nobody. `FluiActivity.onSaveInstanceState` saves the started requests' codes
and key parts, and a recreated Activity restores them, with epoch 0 when its process died, before
`NativeActivity.onCreate` starts `android_main`, so `FluiHost.stillToCome` already knows them when
a provider reattaches. `onActivityResult` queues the answer with its epoch, token and key parts.
Every Java queue is read before `FluiHost` lets go of what was read (`peekEntries`/`commitEntries`,
`peekOpened`/`commitOpened`, `peekAnswers`/`commitAnswers`), each record on its own: a record that
cannot be read is skipped and logged, and taken off with the rest, so it never holds its queue,
and the exception a failed JNI read leaves is cleared before the next call. An answer whose key
cannot be read still settles this Activity's request by its token; one of a kind or with a code
the library does not know settles it as `AnswerUnreadable`, and one whose `Intent` the host could
not keep as `DataLost` with its code, each logged: every record taken off the queue ends a request
or is reported. The result `Intent` never leaves the owner thread or the host: the router holds it
by a global reference under its request's token and capability, and that capability's provider
reads it once by handing the answer's `ResultIntent` to `Activity::take_data`. A `ResultIntent`
dropped unread (a completion nobody receives, a retired runtime, a provider that went) releases
it, which the router sweeps. A request lives while its provider holds its `ResultTicket`; the drop
records the release and wakes the owner through its signal, and that turn's sweep ends it as
`Cancelled` and posts `FluiHost.cancel` for a started activity. Each count has one owner:
`FluiHost` counts what it holds (waiting, started, answered and not drained) against `MAX_OPEN`
and `MAX_OPEN_PER_CAPABILITY`; the router counts only what Java no longer holds (drained `Intent`s
not taken, earlier answers waiting, launches the Java main thread has not taken). Reattachments
under a key wait only while `FluiHost.stillToCome` (waiting, started, or answered and not drained
under the key) counts an answer for each; each turn the bridge holds them to it
(`ResultRouter::reconcile`).

The pure model, `owner::android::activity_results::ResultRouter`, routes each drained `Answer`:
one of this epoch settles the open request with its token once, and one for a token that is not
open is stale; one of another epoch belongs to an earlier Activity, whose runtime ended with it:
whatever it says, it ends the oldest reattachment still waiting under its key (oldest by token),
or waits, at most `MAX_EARLIER`, oldest first by its arrival sequence, for `Activity::reattach`
under its key, which answers `NothingPending` when nothing waits and nothing more is to come. No
rule depends on a request's place in a list. At the loop's exit every open request
ends as `ResultRefused::ActivityEnded` and later ones are refused; the router resolves nothing
under its own borrow (`Delivery`). Its tests run on every native host beside it
(`an_answer_settles_the_request_its_token_names_once`,
`each_launch_that_is_not_answered_ends_with_its_reason`, `an_intent_nobody_receives_is_released`,
`an_earlier_activitys_answer_waits_for_its_key` and the rest of its table), as do the posting
function's (`posted_work_reports_every_exit_but_success`) and the drains' record by record
(`a_record_that_cannot_be_read_is_skipped_and_the_rest_delivered`). A permission request
(`onRequestPermissionsResult`) is the same shape, a request code answered once, and joins as one
more `FluiHost` method and answer kind on this router with the first capability that needs a
permission (ADR-0152 §2, item 8).

The window keeps one soft input mode on every level (ADR-0340 §3): `adjustResize`, with the window
edge to edge, `Window.setDecorFitsSystemWindows(false)` from API 30 and the decor view's
`SYSTEM_UI_FLAG_LAYOUT_STABLE | _LAYOUT_HIDE_NAVIGATION | _LAYOUT_FULLSCREEN` below it.
`FluiActivity.onCreate` applies it after `NativeActivity.onCreate` has set its own `adjustResize`
(so the manifest's attribute would change nothing) and before the window's first layout; the
layout flags are added to the decor view's, where the status bar's appearance also lives. The
decision as data is `owner::android::window_setup` (a pure function of the API level,
`the_window_resizes_its_insets_not_its_surface_on_every_level`), and
`fluiactivity_applies_this_table` holds `FluiActivity`'s constants to it. In that state Android
dispatches the input method's inset to the views (`Type.ime()` and its `WindowInsetsAnimation`
from API 30, the system window inset below it) and leaves the content, and so the surface, at its
size. The count of `WindowResized` during a keyboard animation on both sides of API 30 is owed on
a device (`docs/platform-parity.md`, "Soft-keyboard insets").

The window's `TextStoreHost` is `text::android::AndroidTextInput`. The input method edits the
view's mirror, under the rule of ADR-0348: the owner's `text::android::ime::Ledger` (one per
view, shared by the windows over it) mints a `Publication` for each snapshot and records the last
report it replayed; `text::android::ime::Mirror`, on the Java main thread, turns each report into
one edit, numbered by a `ReportId`, against the publication it holds. A snapshot reaches the view
in one posted call (`text::android::input::Publisher`): the view first reports what the input
method did since its last report, an open batch edit included (`FluiView.reportPending`), the
mirror decides against it (`Mirror::decide`), the view's editor takes the snapshot, and only then
the mirror (`Mirror::take`); a call that fails asks the field for one resynchronisation. A
selection-only snapshot that missed a report is not taken (`Install::Keep`) and the owner still
replays the edit; a text snapshot that missed one wins and restarts the input method, and the
owner drops the edit (`Ledger::replay`, `EditReplay::Stale`); a selection change that moved or
ended the composition is published as a text change; otherwise the input method restarts only
when a snapshot ends its composition or changes the composed text, and is told the rest
(`updateSelection`, and `updateExtractedText` for a monitoring input method). The focused field's
own tap asks for the soft keyboard (`TextStoreHost::show_keyboard`, `FluiView.showKeyboard`), and
the keyboard's Cut and Copy reach the clipboard except from a protected field. A key the native queue delivers while
the view reports a composition is one the input method declined, since Android pre-dispatches
every key to it. One that acts on text ends the composition and is the field's (`keys::edits_text`,
`InputMethod::key_declined`), any other is marked composing (`key_composition`). `drag::android::AndroidTransfer` is the
platform's one `DragTransport`: drags over the view mint offers from their
`ClipDescription` (`drag::android::clip::offered`) and drops are answered from the cached
feedback. `FluiView` holds a taken drop's `ClipData` and URI permissions under the offer's key
(`drag::android::drops::java_key`) until the target concludes it, and a request reads one
representation from it under its limits (`clip::delivered`): text, HTML and the URI list on the
requesting thread, a URI's bytes on a thread of their own under the places and deadlines of
`drag::reads` ([below](#another-applications-content-is-read-off-the-owner-thread-its-size-first)).
A read nobody waits for is stopped by cancelling the open and closing the stream
(`cancelDropRead`). The view lets go of a refused drop at once,
and of every held one when it leaves the window.
The system takes the answer of `ACTION_DROP` as it returns, so another application's drop whose
target then goes without the data is told as done
([gaps](../../docs/gaps.md#no-native-drag-and-drop)). FLUI's own drag dropped on its own target
waits past `ACTION_DRAG_ENDED` for the target's conclusion (`Drops::own_ended`), and a failed one
ends cancelled.
`drag::android::AndroidDragSource` serves the whole clip at the start (`clip_parts`) and maps
`ACTION_DRAG_ENDED` to `OsDragEnd` (`source_end`). Without the view, or below API 24, the
window reports no drag source and `outgoing_drag()` `Unavailable`.

The view names no text item: its input method calls (`nativeImeState`, `nativeImeAction`,
`nativeImeCursorUpdates`) go to the `java_view::InputMethod` the host's table hands it
(`owner::android::AndroidHost::input_method`), the text feature's `ViewInputMethod`, on the
Java main thread. Each answers an `InputMethodReply`: whether the input method composes now,
which the view applies, and the work the owner runs against the window in order with the
view's other reports (`ViewEvent::RunOnWindow`): an edit replayed into the field, the editor
action committed and delivered as the key it stands for, a cursor update request. What the
view reports of its editor (`EditorState`) is the view's own vocabulary. A pen tip the loop
reads is offered to `InputMethod::pen_down`; stylus handwriting has not run on a device (the
S21 has no S Pen).

`ime::tests` (`src/text/android/ime/tests.rs`), `clip::tests` (beside
`drag::android::clip`) and `drops::tests` (beside `drag::android::drops`) pin the pure
halves in Linux CI, with the Android rows of
`backend_conformance` and `tests/input_capabilities.rs`. A run on a device
covered the JNI half: a drag started there dropped on its own window, and the default
keyboard composed, committed, passed Escape on while composing and sent its action key.

### The platform names the data roots; the Web keeps values in IndexedDB

`OwnerPlatform::data_store` answers where an application keeps its data, so the host
asks the running backend instead of guessing from the target. The default is
`storage::data_dirs` (the `dirs` crate), in the process's container when it
runs in one (`storage::container`, over `flui_platform::sandbox`'s detection
and the package identity): a Flatpak's `~/.var/app/<id>/data` even without
`XDG_DATA_HOME`, the macOS App Sandbox's container even without `HOME`, a
packaged Windows application's `LocalState` and `RoamingState` instead of the
`%APPDATA%` copy Windows would redirect it to (ADR-0380 §4). The host's store
(`DataStore::of_process`, `storage::process_store`) finds them at its first call
that can read the container, on the thread the host runs that call on (never
the owner thread; `flui-app`'s storage host uses the IO runtime's blocking
threads), since a Flatpak's description is a file. One find runs at a time, the
calls that arrive meanwhile share its outcome, and one refused (a description
out of reach) answers all of them, the next call reading again; a packaged application's
store from before it was packaged is copied over then, once, within
`MAX_MIGRATED_FILES` and `MAX_MIGRATED_BYTES`, into a staging folder made with
`create_dir` and renamed into place whole, after the staging folders an earlier
copy left are swept by their exact name (folders only, no link followed, at most
`MAX_SWEPT`). One instance migrates at a time, under an exclusive lock on one
lock file in the package's `LocalState` (`migration_lock`) held for the sweep,
the copy and the rename (its folder made first); an instance that finds it held
waits for it, however long the holder's copy takes (the system releases a
crashed holder's lock), then judges the root again and takes the one the holder
put in place. The wait blocks: one find runs at a time (`process_store`'s
`FindState`), every call that arrives meanwhile waits for its outcome, and
`flui-app`'s storage host runs the store's calls on the IO runtime's blocking
threads on FLUI's default pools, so there the wait holds none of the IO workers
other work shares; on a host's own IO pool (an embedder's) the calls run in its
IO task, and the wait holds that task. What a stalled holder still holds back
is that instance's storage answers (`docs/gaps.md`). A failed copy or rename
removes its staging folder and reports its own error, and a root another
instance placed first is kept. The old store stays the store only where the new
root was shown to hold none (`roots_after_migration`): after a failed copy,
which the next start tries again, and for a store past the bound, which is
never copied; the session reads and writes it where it is, so no new root
orphans it. A new root that could not be read stays the store, so a session
never goes back to an old store an earlier copy replaced. The container under
the user's home is under the
home the user database records (`getpwuid_r`), never `HOME`. The Flatpak
description is read on Linux alone. Android overrides it, because `dirs`
has no root there: data under `internal_data_path()`, which Auto Backup copies,
and machine-local values under its sibling `no_backup`, which Android never
backs up. Headless never touches the user's directories: it answers with a
memory store per application that the platform owns, or with the root a test
names with `with_data_root`, where the test reads back the bytes written.
`DataStore` hides which of the two, with `FileStore`'s calls.

`flui-app`'s `tests/headless_storage.rs` (`selected_memory_reaches_app`,
`memory_isolated_across_runs`, `disk_survives_fresh_platform`) acquires storage from a
mounted widget and reads and publishes through the runner's IO lane. It checks
the configured directory's precedence over the application ID, sharing with the
platform's store, isolation between applications and platforms, and disk readback
after a fresh platform starts. A handle retained after the run ends refuses new
requests, and a subsequent unconfigured run inherits no storage. The native
`tests/file_store.rs` covers versions, limits and copy names;
`copies_preserve_bytes_per_name_and_scope` also checks the retained backup bytes
after their source is replaced. `debug_releases_storage_before_calling_the_writer`
checks that a formatter may read the store without a lock held across its call.

On wasm32
`FileStore` keeps the native methods, returning futures: one record per name in
the IndexedDB database `flui-storage`, keyed `<root>/<name>`, the value a `Uint8Array`. Each call is one transaction on a
connection it opens and closes, so an idle connection never blocks another
tab's upgrade. A based write reads, compares and puts inside one readwrite
transaction; the browser runs readwrite transactions over one store one at a
time across every connection of the origin, so of two tabs writing from one
base exactly one succeeds. `Replace` skips the comparison, as on native. A
quota abort is `Full`, a page without IndexedDB `Unavailable`, a record that is
not a `Uint8Array` `Inaccessible` on read and never a base. Each value's
length is a record in a second object store, `lengths`, put in the same
transaction as the value, so it can never pair with another tab's value. A
read over the limit and a based write whose base has another length
(`StoredVersion::byte_len`) are decided from that record alone, without a
cursor over the value; a value with no record (another script wrote it) is
loaded and measured. The JavaScript values stay
in a task of the page (`spawn_local`) and the answer crosses a oneshot, so the
returned futures are `Send` and the host's IO lane awaits them.

A Web Lock around a compare-and-replace in `localStorage` was rejected:
`localStorage` has no lock across tabs, but neither is it consistent across
them. Each tab reads a cache the browser updates asynchronously, so a tab
granted the lock next can still compare against a stale value. IndexedDB's
transaction scheduling covers ordering and visibility at once.
`tests/wasm32.rs` (`page_store`) covers a based write from its base and from a
stale one, two writes from one base started together (exactly one lands), the
read limit and a base of another length decided without a value cursor (the
stand-in counts them), and a page without IndexedDB. Node has no IndexedDB, so CI runs
them against a stand-in that runs one transaction at a time; with
`WASM_BINDGEN_USE_BROWSER=1` they run against a browser's own. Storage needs no Cargo feature:
the application's identifier (`AppIdentity::with_app_id`) or `AppConfig::storage_dir`
is the one switch.

### Another application's content is read off the owner thread, its size first

What another application hands the host (a clip, a drag, the documents an intent names) is
untrusted: its size and its timing are the other application's. The rules, on every host that
reads such content:

- **No provider on the owner thread.** A content provider answers when its application does (a
  cloud provider once it has downloaded the file), and the Android owner thread drains
  NativeActivity's input queue and runs frames. The clipboard's thread (`clipboard::lane::thread`)
  takes the clip and answers text from its items (`FluiClip.text`); an item that is a URI or an
  intent holds none, so a clip of those reads `Ok(None)`, as a clipboard on every other host answers
  one with no text representation, and no stream is opened. A read that asks for a picture opens
  the clip's `content:` URIs on a thread of its own, and another waits for it: up to
  `host::TRANSFER_TIMEOUT`, past which it answers `Timeout` and cancels the read. The clipboard's
  thread serves the next request meanwhile (`lane::PayloadRead::Elsewhere`). A provider that never
  lets go keeps its place, `host::MAX_TRANSFERS` of them in all, and one that refuses gives way to
  the next format asked for (`clipboard::android::formats`). A paste on the Java side takes the
  same text (`FluiView.clipText`, below API 31 and through the content receiver from it), and the
  receiver hands back what it does not take. No class calls `coerceToText`.
- **No URI opens what is the application's own.** This process may open what the application that
  wrote the clip may not, so a clip or a drop naming a `file:` URI, or a provider of this
  application that it does not export or guards by a permission, is not opened
  (`FluiClip.isOpened`): its bytes would be handed to the target as another application's. The
  application's own `FileProvider` is among them, also where the application itself put its URI
  there. `FluiClips`, which serves what the application copied, is the exception.
- **The limit is the clipboard's.** Text read or pasted is refused whole past
  `host::MAX_TEXT` bytes, the limit of every host's clipboard read, on its UTF-8 length, counted
  in Java before anything is copied (`FluiView.utf8Length`; `FluiView.MAX_PASTED_BYTES` states the
  same value, and a test holds them equal). A read then copies the text three times, each within
  the limit and at most two at once: the UTF-8 array Java encodes (`FluiClip.text`), the bytes JNI
  copies out of it, and the shared text the answer holds.
- **A drop's reads have places and deadlines.** On Android and Windows each read of a drop another
  application serves runs on a thread of its own, at most `host::MAX_TRANSFERS` at once
  and `host::MAX_WAITING_TRANSFERS` waiting, past which a request is `Busy`
  (`drag::reads`, with no OS call, so every host checks it; the host names what a read calls and how
  one is stopped, `ReadSource`). A request is answered `SourceGone` when its offer retires first and
  `TimedOut` `host::TRANSFER_TIMEOUT` after it was asked for, its wait for a place included (a waiting
  request times out where it waits). Its read is then stopped by a cancel worker, so neither the
  owner thread nor the watch over the deadlines waits on the source, and keeps its place until its
  thread is out of the source: a source that never answers holds four threads. A thread that cannot
  start answers what it was for (`reads::settle`): without the watch the waiting requests and running
  reads answer `SourceGone` and none starts with no deadline, a read with no thread answers
  `SourceGone`, and a cancel worker that cannot start is tried again by the watch every
  `reads::CANCEL_RETRY`. Requests are completed, and threads started, with the reads unlocked
  (`reads::After`).
- **A picture FLUI copies is a file its provider serves.** A clip carries no bytes, so
  `clipboard::android::copies` writes each type into the application's cache and `FluiClips` serves
  them all as one URI, whose reader names the type it wants,
  under `<application id>.flui.clips`: not exported, readable by the application the system granted
  the URI alone, and from the files alone, so a paste after the application was closed starts its
  process and works. The files go with the next copy, once the application sees a clip that does not
  name them, and at the time an expiring write set, whatever the clipboard holds by then
  (`copies::Served`). Text, markup and the first URI are one item of the clip, since an application
  that pastes text joins every item's.
- **Size first, then a read that stops.** The bytes behind a URI are read on a thread of their own
  (above); the size the provider states (`AssetFileDescriptor.getLength`, the file's size when it
  states none) is asked before anything is read and one past the request's limit is refused, and
  the read stops at the limit however much was stated. It holds one buffer of the bytes (two while
  it grows and while the answer is copied out), the Rust side one more and the payload's shared
  bytes, each made before the previous is dropped.
- **Documents open on workers.** An intent's `content:` documents are opened
  (`FluiHost.openDocument`, `documentName`) on worker threads of the loop's
  (`owner::android::documents`): the owner accepts each intent, at most `MAX_WAITING_INTENTS` at
  once, each document a job under a ticket of its own, and delivers the intents in the order they
  arrived, each once every document has an outcome, so a slow provider holds back the later intents
  and never the owner's turn. An outcome finds its document by its ticket alone; one for a document
  already refused reaches no other and is dropped, which closes its descriptor. Every accepted
  document ends with exactly one outcome: the file, or an `OpenRefusal` naming why (the provider
  failed; the read grant ended with the Activity, `SecurityException`; the intent's
  `OPEN_DEADLINE` passed, and the owner cancels the open through its `CancellationSignal`, a
  one-way binder call that never waits for the provider; the platform retired; no thread could
  start). The poll wakes for the earliest deadline (`LoopTurn::open_deadline`). One worker runs
  while it keeps up; `ContentProvider.openFile` ignores the cancellation unless a provider
  overrides it, so once every worker is inside an abandoned open, a job waiting starts another, up
  to `host::MAX_TRANSFERS`, the bound of the drop reads too; past them the
  jobs are refused at their own deadlines. What a worker finishes after the platform retired it
  drops itself. An intent is heard after the trim levels `FluiHost` queued in the same turn: a
  trim level never waits for another application's provider.
- **A drag's types are bounded the same everywhere.** Every host's drag reads the first
  `host::MAX_OFFERED_TYPES` types its source names and none past them, and leaves out a
  type longer than `host::MAX_TYPE_LEN` bytes, which counts toward them
  (`drag::offers::offered_types`): X11 reads that many atoms of `XdndTypeList`, Wayland that many
  `wl_data_offer.offer` events (a repeated name counts), Windows that many entries of the format
  enumerator, the Web that many `DataTransfer` types and files, and Android copies that many out of
  the `ClipDescription` in Java (`FluiView.mimeTypes`) and reads them one local reference at a time
  (`drag::android::clip::read_type_names`), so the native frame stays bounded on API 23 to 25,
  whose local reference table holds 512 for the thread.

### Android samples its displays through JNI and refreshes them on announced change only

**Rule:** `Platform::display_snapshot` runs on every owner wake, so a backend whose
source costs a native round trip keeps the last snapshot and reads again only after
something that can change it has announced itself. Nothing polls.

**Choice:** `display::android::source` reads every `Display`
(`DisplayManager.getDisplays`): the real size and density (`getRealMetrics`,
scale `densityDpi / 160`), the rate of the current `Display.Mode`
(`getRefreshRate` when the mode is absent), the highest rate among
`getSupportedModes`, and `getDisplayId`, which keys the identity
(`DisplayKey::AndroidId`; `getUniqueId` is hidden). The Activity's display is
`Activity.getDisplay` from API 30 and `WindowManager.getDefaultDisplay` below; it
is what `AndroidWindow::display_id` answers. The snapshot goes stale on
`ConfigChanged`, on `Resume` and on the choreographer's refresh-rate callback
(API 30+: an adaptive 60/120 Hz switch raises no configuration change); each of
those wakes the owner, whose next wake does the read. Below API 30 the rate is read
at the first two events only. The kept snapshot is the shared `DisplaySource`
cache (`invalidate`, `snapshot_with`); an Activity whose display is absent from
a sample is `note_miss`ed, which allows one more sample per snapshot revision.
`getDisplays()` also lists virtual displays, and a display id is never reused
within a boot, so a re-plugged display gets a new identity. The callback runs in
the app thread's own `poll_events`, invalidates the source and wakes the owner; it is taken down
(`AChoreographer_unregisterRefreshRateCallback`) on that thread when the loop
exits, before the data it points at is freed, and a registration dropped on any
other thread leaks that data instead of freeing what a late call could reach.
The loop has no timer of its own (ADR-0249): every producer wakes the looper
(`request_redraw` on the request that sets its flag, `OwnerSignal`, the Java
view's queue, the inset reply, this callback), and `poll_timeout` blocks until
the next wake deadline or preference read (`LoopReads`: the first turn, `Start`,
a due retry) while the Activity is on screen, and while stopped until a deadline still ahead or a wake (ADR-0366). A
deadline already behind while stopped waits for a frame, so it does not cut the
wait to zero.

`owner/android/ndk.rs` reads the API level once, when the platform is
built, and keeps it in the platform (no `static`): `android_get_device_api_level`
looked up by name, then `__system_property_get("ro.build.version.sdk")`. The
function is exported by `libc.so` only from API 29 and is an inline function in the
NDK header below it, so linking it directly would break `minSdk` 23; the property
reader is exported from API 23. NDK functions newer than `minSdk`
(`ANativeWindow_setFrameRate`, `AChoreographer_registerRefreshRateCallback`: API
30) come back as `NdkFn<N>`, a typed handle that exists only when the level and the
symbol both do, and that keeps the `dlopen` handle of its library alive. `N` is a
marker of the sealed `NdkFunction` trait, which pairs the symbol name, the first
level (as its `Gate`) and the pointer type taken from the NDK header, so resolving is
safe code. The Java-side gates (`Context.getDisplay`, `fontWeightAdjustment`, the
scaled scroll factors) take the same level, and an unreadable level is
`AndroidApi::UNKNOWN`, which unlocks nothing.

`PlatformWindow::set_frame_rate_hint` is `ANativeWindow_setFrameRate(window, max, DEFAULT)`
for `High`, with `max` the highest supported-mode rate of the Activity's display, and
`0.0` for `Default`. The window keeps its last hint and sends it again on
`InitWindow`, because the request rides on one `ANativeWindow`, and again when a
sample finds another highest rate for the Activity's display (a `High` hint
skipped while that rate was unknown). The host also sends its demand on
`SurfaceRestored`; the two overlap on a resume and are idempotent. Where
`ANativeWindow_setFrameRate` did not resolve (`HostDisplays::takes_frame_rate_requests`),
the window's `frame_rate_hint` capability is `Unavailable` and the hint answers
`Unsupported` with `NotOnThisDevice`.

**Alternatives considered:**
- `DisplayManager.DisplayListener` — it needs a Java object implementing the
  interface, which a `NativeActivity` app without Java code does not have.
- Polling `Display.getRefreshRate` — the loop polls nothing (ADR-0249, ADR-0378),
  and a display read on a timer would cost a round trip each time for a value
  the choreographer announces.
- Linking `android_get_device_api_level` or the API 30 functions directly — the
  binary does not load on an older system.

**Trade-off:** below API 30 an adaptive-rate switch that raises no configuration
change goes unnoticed until the next one or a resume. The JNI path, the
choreographer registration and the frame-rate request run only on a device; the
host tests cover the level lookup (`ndk::tests`), the value
classification (`display::android::tests`) and the poll timeout
(`a_stopped_loop_blocks_until_it_is_woken`), and CI type-checks the rest for
`aarch64-linux-android`.

### A Win32 window opens hidden, in its mode, and is shown by its first frame

**Rule:** `CreateWindowExW` never gets `WS_VISIBLE`. The window is created at the outer rectangle its
content and the frame around it take in normal mode, which Win32 keeps as the one it returns to
(`rcNormalPosition`), put in its opening mode (fullscreen is entered
while hidden), and only then shown, with the command of that mode (`SW_SHOWMAXIMIZED`,
`SW_SHOWMINIMIZED`, else `SW_SHOW`). Its first sight is therefore the final one: no normal window that
jumps to maximized. `WindowReveal::AtOpen` shows it before `open_window` returns;
`AfterFirstFrame` waits for `reveal_after_first_frame`; `visible: false` waits for `show`.

**Why a deferred window answers `visible`:** the runtime gates frames on visibility, and the frame that
earns the reveal must run. A deferred window therefore reports `visible` (and seeds its visibility edge
filter `true`) while it is natively hidden. A hidden window is never sent `WM_PAINT`, so
`request_redraw` on one posts a frame request to the window instead.

**The first show is one slot** (`WindowContext::first_show`), taken by whichever of the reveal, `show`,
`activate` or a mode that shows the window comes first. A mode set on a window still waiting for its
first frame is staged in the slot, not shown early. A window to be shown maximized is a hidden normal
one for Win32 until then, and its snapshot says maximized all the while (`FirstShow::reported`): an
application that remembers its placement never reads it as normal. Tests:
`a_window_to_be_shown_maximized_is_never_reported_normal`,
`a_window_yet_to_be_shown_maximized_reads_as_maximized`.

**Frame and limits:** `resizable` is `WS_THICKFRAME | WS_MAXIMIZEBOX`, `WindowFrame::System` is the caption; a
popup has neither, so a window without a frame reports `resizable: false` and gets its wish back with
the frame. `WM_GETMINMAXINFO` turns the app's logical inner-size limits into outer limits in the
window's current DPI with the frame measured for the style the window has
(`window::windows::limits`); a fullscreen window keeps the system's rectangle.

**A scale change keeps the content's logical size.** Left alone, the system scales the outer
rectangle linearly across a DPI change, while the caption and border metrics are rounded at each
DPI, so the content drifts by pixels at each change (an 800×600 content measured at 96, 120, 144
and 168 DPI in `window::windows::rescale`'s test). A normal window answers `WM_GETDPISCALEDSIZE`
with the outer size whose content is its logical size at the new DPI under the frame measured
there (`rescale::rescaled_outer`), which the system then suggests in `WM_DPICHANGED` and positions
against the pointer during a drag. The window keeps the logical size it rescaled from
(`WindowContext::kept_logical`) for as long as its content still has that size's pixels, so
several changes in a row come home at the size they left instead of walking a pixel at each
rounding; a resize changes the pixels and the kept size gives way. A maximized, minimized or
fullscreen window answers none; the rectangle a fullscreen window returns to is rescaled by the
same rule under the style it returns to, with a kept size of its own. Tests:
`a_rescaled_window_keeps_its_content_where_linear_scaling_drifts`,
`a_kept_logical_size_comes_home_across_several_changes`,
`a_scale_change_keeps_the_contents_logical_size`,
`a_fullscreen_window_covers_its_monitor_through_a_dpi_change`. The rectangle a maximized window is
restored to is the system's across a scale change
([gaps](../../docs/gaps.md#a-maximized-win32-window-is-restored-to-the-rectangle-the-system-scaled)).

**A maximized window without the system's title bar leaves the taskbar uncovered.** Its client is
the work area: an application's title bar takes it in `WM_NCCALCSIZE`, a window without a frame,
which the system would maximize over the whole monitor, in `WM_GETMINMAXINFO`
(`chrome::maximized_area`). Either stands `chrome::AUTO_HIDE_BAR_REVEAL` back from each monitor
edge that holds an auto-hide app bar, since a window covering the whole monitor reads to the shell
as fullscreen and the bar would no longer slide in. The monitor is the one the proposed rectangle
lies on (a window restored straight to maximized is still parked off every monitor). The shell's
answer (`ABM_GETSTATE`, then `ABM_GETAUTOHIDEBAREX` per edge) is a cross-process call that runs
the thread's sent messages meanwhile and blocks on a hung shell, so the window keeps it per monitor
(`WindowContext::app_bars`, read with no borrow held) until `WM_SETTINGCHANGE` or
`WM_DISPLAYCHANGE`, which also measure a maximized window again when its monitor's bars changed:
moving an auto-hide bar to another edge leaves the work area the whole monitor, so the system
sizes nothing. Tests: `the_client_reaches_the_top_and_a_maximized_one_leaves_an_auto_hide_bar_its_edge`,
`a_frameless_window_is_maximized_to_the_work_area` (the rules),
`a_maximized_window_leaves_each_auto_hide_bar_its_edge` and
`a_settings_change_measures_the_bars_again` (the shell's answer supplied in the window's kept bars).

**An application's caption buttons** (ADR-0286 §7) take the non-client pointer messages and,
where `EnableMouseInPointer` was refused, the legacy non-client mouse messages over them as the
client messages they stand for (`input::windows::caption`): a press captures the mouse as a press in
the content does, a move tracks the non-client leave. The input keeps which pointer the buttons
last saw (`InputWindow::caption_hover`); the first non-client move of it over the bar or a border,
which the application hears nothing of, delivers one leave at the button, as does
`WM_NCMOUSELEAVE` when the cursor left the window, and a message in the content clears it. The
input takes those messages only after asking the window whose caption buttons they are
(`owner::windows::WindowChrome`, the window's own hook as the class's chrome, so the hooks still
answer disjoint messages): where the system draws the title bar, or the window is fullscreen, they
stay the default procedure's, so a press on the system's own button is never the application's.
Tests: `caption_buttons_take_the_legacy_mouse_messages_over_them`,
`a_move_off_a_caption_button_ends_the_hover_it_saw`,
`the_input_takes_only_the_applications_caption_buttons_and_ends_their_hover` (both routes; a
pointer's packets need a real pointer, so the pointer route is checked by what the input keeps).

**Fullscreen from another mode:** a visible maximized or minimized window is restored (`SC_RESTORE`)
before the style is replaced, and the style saved to return to has no `WS_MAXIMIZE` or
`WS_MINIMIZE`. A resize does not end fullscreen, and a minimized fullscreen window comes back
fullscreen.

**No host switches fullscreen by its own decision.** No host has a key of its own for it: a key for
fullscreen is the application's. A change the system makes (the macOS green button and its
full-screen space, the browser ending fullscreen on Escape, a window manager or a compositor) is
reported in the snapshot and not fought. A borderless Win32 window has no exit of its own, so every
exit is a `SetMode` that names where it goes (`proc::FullscreenExit`), from fullscreen or from
minimized out of fullscreen: `Normal` takes the style and the rectangle it had before fullscreen
back, `Maximized` maximizes it with that rectangle as the one it is restored to. That rectangle is
fitted first to the work area of the nearest monitor when the one it was on is gone
(`mode::fit_within`). A fullscreen window leaving for `Normal` is moved there with one
`SetWindowPos`; one leaving for `Maximized`, or out of minimized, is placed with one
`SetWindowPlacement`, which never shows the normal rectangle on the way to maximized nor fullscreen
on the way out of minimized. Each publishes one snapshot, in
the mode it ends in, and sends no system command, so no report of the round trip says the user
placed the window (ADR-0343 §2) and no placement is written as the user's. Tests:
`a_key_the_application_lets_through_leaves_the_mode_alone`,
`a_fullscreen_window_maximized_again_never_reads_normal`,
`a_minimized_fullscreen_window_leaves_in_one_step` (Win32 window commands table),
`a_rectangle_comes_back_inside_a_monitor_that_is_there` (the fitting rule),
`leaving_fullscreen_returns_to_the_state_it_left_in_one_step` (headless window state table).

**A mode change the window system answers in steps is published once.** X11's window manager
answers each `_NET_WM_STATE` request with a property change of its own (openbox, leaving
fullscreen for maximized, reads normal three times on the way; leaving it for normal on a window
maximized before, reads normal at the screen's size, maximizes the window again and only then
leaves maximized), a Wayland compositor may answer `set_maximized` or `unset_fullscreen` in
several configures (Weston restores the maximized mode a window had before fullscreen), and
AppKit animates a full-screen transition and a zoom, and puts the frame the window had before
full screen back only after `windowDidExitFullScreen:`.

So a host tells the window's state cell of every request it makes that changes or leaves a mode
(`WindowStateCell::expect_mode`), one for the mode the window is in too: each request replaces
the wait of the one before, whose answers may still be coming. The requests are `SetMode`, a
`SetSize` of a maximized or fullscreen window (X11 `resize`, Wayland `leave_compositor_modes`),
the maximize toggle and the buttons of a title bar or frame the window draws itself, and on
AppKit every zoom and full-screen transition, the user's included (`windowShouldZoom:toFrame:`,
`windowWill{Enter,Exit}FullScreen:`). A request nothing answers ends the wait instead
(`end_mode_wait`): a Wayland minimize, which no compositor reports, a mode an unmapped X11 window
writes into its own properties, and a frame AppKit gives a zoomed window at once (a size, a
position, limits, a style).

Until the wait ends, a read is published by its mode:

- **In the mode asked:** as read. From the first such read the window waits only `MODE_SETTLE`
  more, against a step the window system had still to take.
- **In another of normal, maximized and fullscreen:** it is a step. The snapshot keeps the mode
  it has and names, as its `normal_geometry`, the rectangle the window returned to as the change
  began (the published one, or the outer rectangle of a window that was normal); every other
  fact (the geometry, the metrics the renderer draws at, the focus) is as read.
- **Minimized, or of a window published minimized:** as read. A window shown again is drawn at
  once and no snapshot says minimized of a window on screen, so a window asked out of minimized
  into maximized or fullscreen publishes the modes it passes through (openbox: normal, then
  maximized). This is the one case where a step's mode is published.

A snapshot in normal mode names no rectangle of its own, and `WindowPlacement::from_state` takes
its outer rectangle for the window's place. So a normal read of a window on its way into normal
mode from elsewhere (its snapshot was in another mode as the change began, a request before this
one was still being answered, or a read since found another mode) names the rectangle the change
began with too, until the wait ends: openbox's first normal read out of fullscreen is still
screen-sized. A window asked for the mode it is settled in was nowhere else, so its reads are
published as read: the request publishes no revision, and a window the user moves meanwhile is
remembered where it is. A window moved within `MODE_SETTLE` of arriving in normal mode from
another mode names the old rectangle until the wait ends, and its own from then on.

The snapshot holds the last settled mode; it never names a transition. Past `MODE_ANSWER_LIMIT`
(AppKit: its animation limit while a step animates, then `MODE_ANSWER_LIMIT` after the
transition's end, for a wait that had not ended before it) the window publishes what it reads, so
a change the window system refused or the user overtook is published then. Each host reads the
window again when the wait ends with nothing heard: the X11 loop wakes for it and has the window
read itself (`LoopWindows::wait_deadline`), the Wayland loop wakes for it (`LoopWindow::mode_due`)
and every turn reads its windows, and an AppKit window keeps one timer on the owner lane armed
for the instant the wait ends now (`WaitEndRead`), armed again when a request, a read or a
transition's end moves that instant. X11 records the rectangle a window returns to only from a
read in the mode its change asked for, so a normal-mode step on the way to maximized is no place
it returns to, and takes a size or a position it is asked for into it at once, which no earlier read
undoes before the window manager answers with a `ConfigureNotify` (`NormalPlace`); and a command acts
on the mode the server said (`mode_now`), not the one the snapshot holds.

AppKit's full-screen transition the user starts (the green button, the system's shortcut) is the
user's request through the system's own chrome, carried out and reported, as a window manager's
maximize button is on Linux; it lands in full screen or, as it leaves, in the zoomed state or
normal mode the window entered from (`ModeSequence::fullscreen_transition`).

Tests: `a_fullscreen_window_changes_mode_in_one_step`,
`a_mode_change_another_client_overtakes_is_published_when_the_wait_ends`,
`a_command_during_a_mode_wait_acts_on_the_mode_the_server_says` and
`a_request_for_the_mode_the_window_is_in_publishes_nothing` (X11 under openbox),
`a_mode_the_compositor_reaches_in_two_configures_is_published_once` and
`a_mode_the_compositor_does_not_carry_out_is_published_when_the_wait_ends` (Wayland, scripted
compositor), `a_mode_change_in_flight_publishes_its_steps_in_the_mode_the_window_left` and
`a_mode_wait_settles_waits_longer_and_ends` (the cell),
`a_fullscreen_transition_lands_where_it_heads_or_where_it_came_from` and
`one_timer_reads_a_window_at_the_end_of_its_wait` (AppKit's models),
`from_state_remembers_the_normal_bounds_relative_to_the_usable_area` (the placement). What is
left open, a window system slower than these waits and the modes published on the way out of
minimized, is in
[gaps](../../docs/gaps.md#a-window-system-slower-than-the-mode-wait-publishes-its-steps).

`WINDOWPLACEMENT` rectangles are workspace coordinates; a task bar on the top or left edge
moves the work area, so they are converted with the monitor's work-area offset.

**System events** arrive on the hidden top-level receiver (`owner/windows/broadcast.rs`), which a
message-only window could not be: `WM_QUERYENDSESSION` and `WM_ENDSESSION`, `WM_POWERBROADCAST` (a
machine with Modern Standby sends it of a sleep to subscribers alone, so the receiver is one,
`owner::windows::sleep_notice`, and `PowerHeard` drops what it hears twice elsewhere),
`WM_WTSSESSION_CHANGE`, and a posted message from a pool thread waiting on the low-memory event
(`lifecycle::windows::host_events`; rules in `lifecycle::windows::messages` and
`lifecycle::windows::memory_watch`). A session-end query the host answers with a block is refused and
registered as a shutdown reason on the first visible window of the thread (the receiver otherwise);
`OwnerPlatform::release_session_end` withdraws it. The host's answer carries no reason text, so the system is given
a fixed neutral one. A critical session end is never blocked, and a panicking hook answers
`Proceed`. The low-memory event is a level, not an edge: the watch reports once, stays deaf for
`HOLD_INTERVAL`, and only then waits again. `WTSRegisterSessionNotification` asks for this session only.

**Verified:** the pure rules by host tests; the window and the receiver against the real system by
`windows_window_commands` and `windows_host_events` (messages sent to the real windows). A real
log-off, sleep, lock or low-memory state, and the first frame seen by eye, have not run.

**Modes on a window that is not shown:** `Normal` keeps a hidden window hidden and decides how it is
first shown; `Minimized` and `Maximized` show it, as `ShowWindow` does; only a window waiting for its
first frame stages a mode without showing it. Size limits also hold a window without a sizing border
(`WM_WINDOWPOSCHANGING`), since the system asks for them only while sizing one that has it. A change
that takes several steps (entering fullscreen, changing the frame) publishes one snapshot.
`WTSRegisterSessionNotification` is asked once at startup; if it fails (an app started before
Remote Desktop Services at logon), lock and unlock stay unreported for the process.

### Android reads the Activity's lifecycle as three facts and a cycle

**Rule:** an Activity callback is mapped by one pure rule
(`lifecycle/android.rs`, behind the looper's `ActivityCallbacks`) and delivered through `ActivityTarget`, which
`AndroidLoop` implements; nothing in the event loop decides what a callback
means. The window's published state is refreshed before its observer is told.

**Choice:** `onStart`/`onStop` give visibility, `onResume`/`onPause` the foreground,
`onWindowFocusChanged` focus; none implies another. The window reports from the three together
(`activity_callbacks::ActivityStanding`, ADR-0366): running while visible, so a paused Activity that stays on
screen keeps drawing, taking input and serving its owner; focused while focused and in the
foreground. `onLowMemory` is `Critical`, and
each `onTrimMemory`, which `FluiActivity` forwards through `FluiHost`'s queue, is the level its
value asks for, delivered as it arrives, a repeated level included: every call asks for memory
back again. The session ends once per start-to-stop
cycle, by whichever of `Stop` and `SaveState` comes first (the order differs
below and above API 28; a Back that finishes the Activity never saves state),
so the notice repeats on every trip to the background and asks for saving. The
application's handler is asked through the call point, and stays bound when it
panics.

**Verified by:** `android_lifecycle_mapping*`, `a_paused_activity_that_stays_visible_keeps_running`
and `app_delivery::tests` on the host, and `the_host_queue_is_read_as_the_java_classes_lay_it_out`
and `only_the_activity_that_owns_the_queues_binds_and_reads_them`, and `owner::android::admission`'s
tests; the `MainEvent` match
and the queue's JNI run only on a device.
