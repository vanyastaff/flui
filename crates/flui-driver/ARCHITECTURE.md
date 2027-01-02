# flui-driver architecture

The client half of the driver protocol (ADR-0238): the app's agent (ADR-0239, ADR-0288) knows the
app's trees, frames and input, and this crate composes that with what only the OS can do.

## Invariants

- **A client, never linked into an app.** The crate reaches neither `flui-native` nor `flui-app`
  (`reach-forbid`), and only `flui-cli` takes a normal edge to it. Its OS code (the lanes) is a
  client's, which is why ADR-0082's rule for framework crates does not bind it.
- **One conversation, three transports.** `connection::socket`, `connection::page` (feature
  `chrome`) and `connection::in_process` carry the same lines (`flui_protocol::envelope`): a web
  app's page export is reached through the Chrome lane's session (`connect` with a function that reports each
  line through a binding, each request a `send` through `Runtime.callFunctionOn`),
  and the headless target runs the agent's own `flui_runtime::agent::Session` through
  `flui_testing::agent_service::HeadlessAgentService`, so the in-process answers are the ones a socket carries.
  A payload is the frame right behind the answer that announced it: `connection::PendingReply` holds
  the answer until its payload comes, and anything else there breaks the call as a protocol error.
  The transport trait, `connection::Transport`, is private. The driver is a
  `flui_protocol::client::Connection` (`client.rs`, ADR-0400 §1) over the window that had content
  when the connection was first used, kept for the session: every call, wait, input and end
  addresses it, a call whose parameters name no window is sent to it and one naming another is
  refused (`invalid_argument`), and once it closes each operation answers `gone`, the end's
  release counting a closed window as holding nothing. An app launched a moment ago has no window
  yet: the first use asks for one until the session's wait for the app is spent
  (`a_starting_app_is_asked_until_it_shows_a_window`). `Tester::attach` puts the scenario tester
  over the driver, and the driver names no check in `Connection::end_checks`, since it reads
  neither a ledger nor an exact frame. `tests/device.rs` lists scenarios once with `scenarios!`
  and runs them headless, over the in-process target, and in the app's window through the agent's
  input and the X server's
  (`one_list_of_scenarios_runs_in_the_window_and_through_the_x_server`).
- **Virtual time on the headless target.** The headless app's host runs on a thread of its own and
  pumps no frame by itself: a call that waits asks for one frame at a time, each 16 ms of the
  host's clock unless the launch names a longer period (`Launch::frame_period`, a window
  presenting more slowly),
  and the call's budget is counted in that time. A run is the same on every host.
- **The headless app keeps a native app's edges.** What failed in a frame, a handler's panic included, is
  told in its window's log and the app serves on (`HeadlessHost::pump_past_failures`); the frame that
  closes its primary window ends it with exit code 0, or with 101 and the panic's text where that window's
  end panicked, whatever else is open, and what the agent had not written goes with it; the
  call waiting and every later one fail as the process gone.
- **The socket goes with the driver.** One thread owns the stream, non-blocking; dropping the
  connection (a close, an error returned, a panic unwinding past it) closes its channel, and the
  thread shuts the stream down and is joined, so the app sees the driver leave on every exit. At
  most `INCOMING_ROOM` frames of at most `INCOMING_BYTES` together (one payload and one line) wait
  for the caller; past that the thread stops reading, and drops nothing. Where the app has no room
  for a request, the thread takes in what the app sends; a payload on its way excuses an app that
  takes nothing (`TakenIn::Payload`), lines do not. Why the connection broke is recorded in one place
  (`SocketConnection::take`), the first failure kept for every later call. Before why it ended, the
  thread hands over every complete line it read and those the stream has ready, reading at most
  `INCOMING_BYTES` past the failure and one more to learn whether anything followed, and why it
  ended names what it did not hand over (an unfinished last line, a line too long, what the app
  sent past the bound); a send that finds the thread ended keeps the lines it reads to learn why.
- **An event goes to one reader.** `Driver::observe_events` gives the connection a sink, which its
  thread runs on each event as it reads it, in the order the app sent them and contained: an
  answer that reaches the caller finds every event sent before it with the sink, however many
  there were, and nothing is kept for a caller that does not ask. A sink that blocks stops the
  reading, so what the app may leave unread bounds it; a sink that panics loses the event it held,
  which `Driver::take_events` counts; a line that cannot be read may have been an event, so it ends
  the conversation there and no event reaches the sink past a hole; and the sink is dropped after the
  last event of the conversation, which tells who waits on it that no more come (ADR-0421 §8). Without
  a sink the connection keeps the newest `EVENT_ROOM` events for `take_events`, and `TRACE_EVENT_ROOM`
  while a trace is recorded, which takes them only once a command has ended. A trace is made of its
  recording's events, so a session with a sink records none.
- **An endpoint nobody greets at is met again.** A session is connected once the hello is answered.
  Until its wait is over (or the launched process is gone, or the `Interrupt` of `Driver::connect` is
  raised) `SocketConnection::connect` opens and greets again after a refused connection, one closed at
  the hello and one left silent for `HELLO_TIMEOUT`: a forwarded port accepts before the app has bound its socket, an app being replaced
  takes a connection it will not read, and an endpoint with no room closes one. A wrong token reads
  the same, so it is told once the wait is over. An answer that refuses the client is final. The last
  hello has what is left of the wait and at least `HELLO_LEAST`.
- **What was not sent is not reported as sent.** The thread closes its channel of requests before
  it tells anybody of the end, so a call made after that fails without `may_have_run`.
- **A call nobody waits for is withdrawn** (`connection::waiting`, ADR-0421 §4). `Driver::interruptible`
  makes calls until an `Interrupt` is raised, by a Ctrl-C handler, a server whose client cancelled or a
  test's own timeout, on any thread. The call under way is withdrawn with a `cancel` line, the app says
  within `WITHDRAWN` (1 s) whether it had begun, and every later call is refused unsent. A call whose
  budget ends is withdrawn too, without waiting for the answer: an app that was stopped reads the
  request and its withdrawal together when it goes on. One loop waits over every transport on the wall
  clock (`Wire`), and looks at its interrupts every 10 ms, events or none; the in-process connection
  looks once a frame. The interrupts nest: a call ends when any of those around it is raised. The wait for
  an app that starts takes one as well (`Launch::interruptible`), and ends the app.
- **A timed-out call is resent only when it repeats.** A call with no answer in its budget is
  `timeout`, with `may_have_run` and retry `never` for a call that does not repeat
  (`Method::repeats`, ADR-0421 §4: an act, a start, a stop), and retry `soon` for one that does
  (a read, a build status); `call_repeats` reads the rule for a call named on the wire. A late
  answer is passed over by its id. `Error::Timeout`
  says what it awaited (`AwaitedCondition`): the agent's answer or, where the agent answered `timeout`, what the
  app was to come to. Either is a `Connection`'s `CallError::Unanswered`, which releases the input of the
  connection's window; a tool on the host that hung is the lane's failure, `CallError::Failed` with its
  message.
- **A gesture the app's agent serves is the agent's, whole; its path is the driver's.** Every
  entry to a gesture, a call by name or by type and `Window::act` alike, goes through the method
  table's dispatch and asks `compose::choose_path` over the call's `via`, the session's policy, the
  gesture's forms and the lane, and refuses there what the policy requires and the gesture or the
  session lacks. When the agent's hello lists the gesture and the path chosen is not `os`, the
  gesture goes to the agent with that path as its `via`, required when the policy requires it
  (`compose::agent_via`): the agent knows nothing of the session's policy, and one that receives
  no `via` takes the synthetic path. The agent then locates, holds for actionability and injects
  in the application (ADR-0400 §2); a call that prefers `os` with no lane falls back as
  `choose_path` says and is the agent's too. The driver composes a gesture only on the `os` path
  or for an app that does not serve it, and the sequence it performs is
  `flui_protocol::input::gestures`'s, the one the agent plays. `scroll_into_view` is a semantics
  action alone and `scroll_until_visible` the agent's synthetic input alone, so a call that requires
  another path is refused by the same rule. A gesture composed here reads its
  target over the wire, so it takes its extent from the element's whole bounds and what the call
  leaves unnamed from `gestures::Defaults::WINDOWLESS`; the agent aims at the part the window shows
  and takes the window's own gesture settings.
- **A window not on the screen yet is waited for at the seam.** An app answers its driver before its
  first frame shows the window, by seconds where another thread draws the frame and the machine has
  no GPU, and the runtime counts such a window as visible, since its frames must run. So only the
  lane says whether the window is there: `Window::on_screen` asks `Lane::locate_window` again while
  it answers `NotFound`, for the session's `timeout`, before input goes out, and `Window::on_lane`
  runs a capture, a read of the OS tree or an activation that found nothing once more when the
  window came. What is not found in a window on the screen is answered at once.
- **The audit of larger text is a method the driver composes.** `audit.text_scale` runs
  `flui_protocol::client::audit_text_scale` with the driver as its connection, on the window the call
  names (`Driver::connected_to`), and the window the connection had stands again after it, a panic
  included. What the window emulated before is given back though the caller stopped waiting
  (`Connection::give_back` outlasts an interrupt): `an_audit_its_caller_leaves_gives_back_what_it_found`.
- **OS input rules are held at the seam, not by each lane.** `compose::choose_path` never falls
  back to the OS path; `lane::admit` (over `os_input::admit`, the guard's one source being
  `Lane::guard`) refuses OS input in process, and on the shared desktop or a physical device
  without a guard, before the run is announced and again at every `lane::send_guarded`, which
  asks the guard before every event and releases everything on every exit, naming what the
  release leaves held in `ReleaseFailed`: after a run that ended for its own reason, that
  failure is its `first`, whose effect and verdict it answers with (`Error::effect`,
  `Error::is_cannot_verify`); after a run that went out whole, it comes inside `PartlySent`, as
  below; an input-method composition reaches only a lane whose capabilities
  say it composes (`LaneCapabilities::compositions`, the Chrome lane alone), refused before the
  desktop is locked or the run announced, at `send_guarded`, and by every other lane's own `send`;
  `OsInputLock` holds one session per user's desktop (a headless browser, the session's own,
  takes none), its file in a directory only that user can write (`$XDG_RUNTIME_DIR` where it names an
  existing directory, trusted as the XDG specification requires, or else a `flui-driver-<uid>`
  of mode 0700 in the temporary directory on Unix), `busy` only while another
  handle holds the OS file lock (a lock file this user may only read is opened for reading, one
  it cannot open is `Error::Io`, never retried); the first OS
  event of a session is announced once; once OS input went out, a failed read of what it did is
  `may_have_run`, never not run. Whatever ends a run once an input of it reached the device, a
  refusal, the guard's interruption, a failed command, a release that fails after the last
  event, `send_guarded` answers as `Error::PartlySent` around it, on every lane, read from one
  record (`lane::Delivered`): the lane says each input of an event that reached the device
  (`Lane::send_counted`, through `DeliveryCount::send`, whose input's type says whether it acts
  (`lane::OsInput`), so a move, a pen's hover and a lane's housekeeping, the X11 keymap change
  and its settle, are never said; a send that put part of its input out, a `SendInput` that
  inserted some of its events, a macOS text run posted without its release, says that part
  (`lane::SendFailure`), and the held record keeps what that part left down for the release (a
  Windows packet's unit, released with that packet's own key-up; a macOS run's key), until a
  release or a later stroke that lets it up (a whole packet, a whole run) clears it. By
  default an event sent whole is one input where it acts; the held parts of Windows, X11 and
  macOS say each keystroke, button and click of the wheel, and Android each command, an `input`
  line or a pen report, taken or unanswered, by the same type rule), the
  run counts every event taken whole, a pause and a move included, and the failing event where
  part of it went out (`Effect::partial`, in events; Android's commands taken and unanswered in
  its detail), and no retry is invited, which would send them again; a failure with an effect of
  its own that invites no retry (a timed-out command) stays as it is.
- **A process asked to end lets go of its input first** (`lane::ending`). What a lane pressed stays
  down in the X server, in Windows and on a device when the driver's process goes, and a signal ends
  it where no destructor runs. While `send_guarded` has a sequence out, and at no other time,
  `SIGINT`, `SIGTERM` and `SIGHUP` (a console's events on Windows) are noted and held back: the
  sequence stops, in the middle of a pause too, with `AskedToEnd`, the lane releases what it
  holds, and the signal is then given back to what the process had set for it, its default end or a
  host's own handler. Asked again meanwhile the process is asked once, since a closing terminal and
  `timeout` ask twice by themselves; a lane whose call hangs holds it back for 3 s at most. A process
  that is killed is told nothing, and its input stays down. A panic of the lane or its guard goes on
  once the input is let go.
- **An act through the OS answers what the app was delivered, read as a difference of counts.** A
  window's journal counts the input of each kind the platform ever delivered to it, and the text it
  typed there. `compose::os::perform` reads the counts before the first event, sends, and has the app
  hold a `wait.until` over `Condition::Input` and `Condition::Typed` until each has grown by what the
  run sent, so the answer comes with the input and not at the next poll, and no entry is read,
  however long the session. All of it is `ran`; part of it, or none, is `may_have_run`, naming what
  arrived of what was sent. `ExpectedDelivery` counts by the app's own rule, the same on every platform: a
  text counts its UTF-16 code units, whether keys typed it, an input method committed it or the
  platform wrote it into the field, a password field included, and the keys that typed it are not
  counted beside it; a pointer's moves count nothing; and what a press and a release of a key count
  is one function both sides call (`flui_protocol::input::counting::KeyCount`). Five limits remain.
  Four can say `ran` of an act that lost a part: several scrolls are `ran` once one arrived, since a
  host hands the app the ones of one turn as one; input that arrives late from an earlier act, or
  from a person, counts as this act's; a key pressed again while it is held writes its text again on
  macOS, which counts there and is not expected, since other platforms count no repeat; and a text
  counts as the platform's lock on the field ends, also where the application edited the field from
  inside that lock and the field drops the text. The fifth says less than happened: a press of the
  space key that an input method takes and writes into the field itself stays `may_have_run` on
  Windows, where the app hears nothing of the key, its release included. A window the act closes
  answers the wait by the input that closed it. What the act changed is read from the trees before
  the first event and after a frame, compared by `flui_protocol::snapshot::TreeSnapshot`, as the
  agent compares its own. Each element the pointer lands on is looked at once more right before the
  first event, and one a pointer no longer reaches at the point aimed at is refused with nothing
  sent, unless the caller took the checks off. Pinned by `tests/os_answers.rs`, and the count of a
  key by `flui-protocol`'s `tests/key_counts.rs`.
- **A person's interruption followed by a failed release is cannot-verify, the held input
  named.** When the guard sees the person's input, the run stops and is cannot-verify: the input
  that reached the app is no longer the scenario's, so neither a pass nor a failure of the app can
  be read from it. A release that then fails does not turn that into a failure of the app, which
  did nothing wrong; nor may it go unsaid, since input stays down on the person's desktop.
  `send_guarded` answers `Error::ReleaseFailed` with the keys, buttons and contacts still held in
  `held` and the interruption as `first` (inside `PartlySent` once an input of the run reached
  the device), from which `Error::is_cannot_verify` and
  `Error::effect` answer: the report says cannot-verify, and the error says what to release by
  hand. The same holds for any first failure: a timed-out act stays `may_have_run`.
- **What a lane cannot send is refused before anything is sent.** `lane::send_guarded` asks
  `Lane::check` over the whole sequence before it arms the guard: a key a lane has no code for, a
  device or button it lacks, a chord the OS shell takes. Nothing is pressed, so nothing is
  released.
- **A press carries the point it acts at.** `steps::OsEvent::PointerDown` and `PointerUp` name
  the point the scenario put the pointer at, so no lane asks a copy of its own where a press goes,
  and a sequence that presses a pointer it has not moved is refused for every lane where a
  sequence is admitted (`steps`), before anything is sent. A finger goes down at that point, and
  a macOS mouse event names it; the X11, Windows and Wayland desktops press a button and turn the
  wheel where their one pointer is (`lane::aim`). What a lane still keeps is for what it holds: the
  last point of a contact, a pen or the macOS mouse, where `release_all` lifts it. The Chrome lane
  names no point either: the browser presses where that input source last moved, which no other
  source moves. Wayland shows its pointer to no client, so its lane moves it to the point again
  before each press and release. X11 and Windows show it, so `aim::aim_press` asks for the app's
  window, and the guard for a person's input before and after that, brings the pointer back where
  a scroll elsewhere or the app moved it, and begins again when it had to: the last thing read
  before a press or a click of the wheel is the pointer at the point. Where it does not stay
  nothing is pressed.
- **Nothing holds a release back.** It is brought to its point and sent whatever that came to, with
  no check of the desktop before it (`aim::aim_release`, and the macOS, Wayland and contact lanes
  alike): the window that took the press hears its end, whatever covers the point or took the
  keyboard by then, and held back it would leave the app with the button down. What went wrong is
  the step's failure after it went out.
- **What a person did is the answer to what it broke.** A check, a move or a press can fail because
  a person moved the window or the mouse, or took the focus, after the guard was last asked.
  `lane::send_guarded` asks it once more when an event failed, so every lane ends such a run as
  `interrupted_by_user`, which is cannot-verify, not as a failure of the app.
- **What is under the point is checked before a press.** On X11, Windows and macOS the app's window
  is under every point a pointer goes to, presses or scrolls at, checked again at each press and
  each click of an X11 wheel, and a window that moved or changed its size since the lane located it
  takes no press and no turn, nor on macOS a move with no button held, for the sequence's points name
  other places in it (the Android lane
  asks the same before every event). No desktop lets a client hold the stacking still, so a window
  that opens between the check and the press the system plays is not seen; the X11 lane does not
  grab the server for it.
  On macOS the window list says what covers a point, not what takes the mouse there (the Dock of
  macOS 27 lists a window of the whole screen that every click passes), so where only other
  processes' windows are listed over the app's, accessibility is asked whose the point is.
- **A lane imports no other lane.** What more than one lane uses is a module of `lane`:
  `lane::walk` (the bounded accessibility walk), `lane::ax` (the macOS accessibility API's rules,
  such as an element's label, on every host, and its client on macOS, which the macOS lane and
  the iOS Simulator lane read through),
  `lane::pacing` (the slices of a pause and the echo deadline), `lane::screen` (a
  window's geometry from its device origin) and `lane::tool` (a host tool, `adb` or `xcrun`, run
  to its end within a deadline and a bound on what it prints).
- **A lane's OS code builds on its OS only; its tables build everywhere.** `lane::windows` keeps
  the key, role, coordinate and activity tables, the safety rules and the contact frames pure, so
  Linux CI runs them; the modules that call Windows (`win32`, `guard`, `uia`, `capture`, `job`)
  and `WindowsLane` are `cfg(windows)`. `lane::macos` does the same: its key, role, screen,
  activity, pointer, frame and release tables, its safety rules and its callback containment are
  pure, and `quartz`, `ax`, `guard`, `capture` and `MacosLane` are `cfg(target_os = "macos")`.
  `lane::x11` keeps its keysyms, keymap and held input, safety rules, echo count and image layout
  pure, `lane::atspi::roles` and `lane::wayland::mapping` are pure, and the parts that reach an X
  server, AT-SPI or libei are Linux only (libei with the `wayland` feature). `lane::android` is
  host code that drives `adb`, so all of it builds on every host, and its tests script the device
  (`testing::ScriptedAdb`); `lane::ios_simulator` drives `xcrun` the same way
  (`testing::ScriptedXcrun`) and reads the Simulator's window through `HostAccessibility`
  (`testing::ScriptedSimulatorScreen`; the Mac's `MacAccessibility` alone is
  `cfg(target_os = "macos")`), and only starting an app needs a Unix host, whose socket the
  simulator reaches. `lane::chrome` (feature `chrome`) is host code on every desktop: its
  keys, actions, input-method steps and screenshot decoding are pure tables, and what reaches a
  browser goes through its session.
- **The Android lane reaches the device through one door.** Every `adb` command runs through
  `lane::android::adb::Adb` with a deadline and a bound on its output, and its failure says
  whether the command reached the device (`adb::RunFailure`: never started, or its answer lost).
  A timed-out command that acts is `timeout` with `may_have_run`, and one that reads
  (`CommandOutput::Data`: the windows, the settings, a dump, a capture) keeps no effect, since it sends
  nothing that acts on the app; a stream (`getevent`, `uinput`) hands over bounded records, at
  most a fixed number waiting; a value from outside the lane enters a device shell line only
  through `adb::quote`. What the device prints is read as untrusted input: sizes checked before
  decoding (`screencap`, `uiautomator dump`), node, depth and device counts bounded.
- **The Android lane holds what `input` holds, and records it once taken.** `input` holds no key
  between commands, so `lane::android::held::HeldInput` sends a key at its release (alone, or as
  one `keycombination` with the modifiers held) and holds only the one `motionevent` contact and
  the pen's range and touch, each recorded when its command returned (the pen's when its `uinput`
  device answered a sync); a press whose answer was lost (a timeout, a bound, a pipe) is held and
  cancelled at the release, and a key a command whose answer was lost may have left down is
  named in `Error::ReleaseFailed`, never pressed again; a command whose `adb` never started holds
  nothing.
  It refuses a second contact, a sequence that ends with a key down (which would never be sent),
  the keys and chords that leave the app or change the device (the fallbacks of AOSP's
  `Virtual.kcm` and `Generic.kcm` among them, `safety::FALLBACKS`), and a press of any pointer,
  the mouse included, going down at the display's edge; before each press, key, text and scroll
  one `dumpsys window -a` must show the window the lane located holding the focus, compared by
  its hash, frame and rotation, on the display holding the device's focus: another display, or
  the app's window on another display, is `android_default_display`, another window of the
  app's title is `NotForeground`, the same window moved or turned is `Busy` until the lane
  locates it again. The whole dump runs under the window manager's lock, which every window
  change on the device waits for, once a locate and once before each such command; `-a` is what
  prints the frames. A window that takes no focus over the press point is not checked
  (`docs/gaps.md`). A contact going down is recorded before its command goes out, so a send that
  times out, loses its answer or unwinds leaves it for the release to cancel.
- **The Android lane takes no device nobody named.** `adb::HostAdb` has no constructor without a
  serial, so every command it runs names one; `lane::android::host_device` builds it from
  `FLUI_ANDROID_SERIAL` and asks `adb` nothing without it. What the lane leaves on the device is
  its own: each window dump at a path of its own, removed with the earlier ones by every dump that
  runs to its end (never a later dump's) and with all of the session's by the lane's end, and a
  forward from a loopback port the lane picked, asked for with `--no-rebind` (a port another
  session holds is refused and another picked) and removed by that port at its end once `adb`
  made it or may have (its answer lost). Each step of the lane's end, and the destructors of its
  device and streams (the binding's code), runs under one `FirstPanic`; a destructor has no
  caller to raise to, so the first panic is logged and destroyed. The lane worker runs every job,
  drops every job it skips, and retires the lane, each under containment, so no destructor's
  panic ends it before its release; its join destroys a payload
  that ever escaped that. A job's answer nobody receives (its ticket dropped before or after
  the answer) destroys its value or panic payload under containment on whichever thread lets
  it go last, the lane's or the caller's (`lane::Answer`).
- **The Android lane finds the app's nodes by matching, never by guessing.** `accesskit_android`
  sets no `viewIdResourceName`, so `Lane::read_tree` is handed the app's own tree and
  `lane::android::tree` matches the dump to it: the root is the child of the decor view that fits
  the app's root, where `FluiView.install` puts it, and a node fits an app node by structure and
  the order the adapter adds children in (those `accesskit_consumer`'s filter keeps), the class
  `lane::android::roles` gives its AccessKit role, its content description, its toggled state
  where the app's read reports it (a radio button's selection included; a grid cell's, and that
  of a list item, list box option, menu list option, tab or tree item publishing a selection, it
  does not report, and the match does not read the dump's: `tree::Unobservable::UnreportedToggle`)
  and enabled state, and its bounds at the surface's origin; two candidates the order does not
  tell apart are `Error::Ambiguous`, and bounds off the display place a node nowhere. Only a
  matched node carries the app's role and identifier; what a dump cannot show
  (`tree::Unobservable`) projects as the app published it. Only the read of the tree dumps: the
  window is located from `dumpsys window` (`device::parse_windows`): the focused window by its
  hash, on the default display, located again after the dump, which a replaced or moved window
  or another turn makes `Busy`; so input and capture pause no accessibility service, and no dump runs while
  any service does (`safety::check_dump`). `invoke` is refused, since UI Automator performs no
  accessibility action.
- **The OS tree is compared with the app's tree of its own revision, on every lane:**
  `Window::compare_projection` reads the app's tree again while it moves, by the rule its
  rustdoc states, and answers `Busy` when it never held still.
- **The iOS Simulator lane sends no input** until a supported channel exists (the flui-driver
  spec's rule; `lane::ios_simulator::xcode` has the evidence): `Lane::check` refuses every input
  event as `not_supported` naming `ios_simulator_hid`, with the Xcode and runtime, before anything
  is sent. It reads the screen through `simctl io screenshot`, of the display the window fills on a
  device that has several (`display::showing`), whose file length and declared size
  are checked against the window before a pixel is decoded, and takes no simulator nobody named
  (`FLUI_IOS_SIMULATOR_UDID`). A session holds its simulator (`SimulatorLock`), since the launch
  and the terminate name the app by its bundle identifier; it always ends the app it started with
  `simctl terminate`, since an iOS app does not exit when its driver goes, reading an answer that
  nothing runs as an app that already exited. The launch values reach the app as
  `SIMCTL_CHILD_` variables in `simctl`'s environment, never in a command's text or debug form,
  and no such variable inherited from the driver's environment reaches it.
- **The iOS Simulator lane reads what the Simulator serves the Mac, and matches it.** The
  Simulator vends the iOS app's elements to AppKit as elements of the device's window (Apple's
  private translation framework), which the public `AXUIElement` API reads; the lane takes no
  private framework. Apple documents none of it: DeviceHub's trees (Xcode 27.1) are recorded
  through the lane's own reader and checked in as fixtures (`tests/ios/`,
  `testing::SimulatorRecording`, written by `examples/ios_simulator_record.rs`), which pin the
  role each row of the table is served as and the app's identifier as `AXIdentifier`;
  Simulator.app's are not recorded, and the read stands for VoiceOver on iOS only as far as
  they confirm it (`docs/gaps.md`).
  The read hands back the elements as served (`accessibility::ScreenElement`), and everything
  after it is pure code both the Mac and the scripted window go through (`ios_simulator::tree`).
  The window is one on screen titled `<device> – <runtime>`, found without looking the
  Simulator's process up by name, and taken by an allow-list that every host goes through, the
  scripted window included (`tree::choose_window`): the one window naming the device's UDID is
  taken, whatever the others name; else the one naming no UUID, only while no other listed
  simulator, in any state, shares the title; one naming any other UUID never; two naming the
  UDID, or two naming none when none names it, are refused. A device renamed or removed since
  the lane connected is refused (`accessibility::screen_title`). The screen's elements are read
  by a pure walk over a source (`accessibility::walk_screen`): a level the node budget or a
  vanished element cuts is marked unread on its parent, the screen included. Both reads of a
  tree, `lane::walk::read` and this walk, hold one rule with its cause (`lane::walk::Cut`): a
  bound, the list gone (a step to a next child that finds an element gone; `ax::child_at`
  answers `kAXErrorInvalidUIElement`, the parent gone, as that), or one element gone while read,
  left out of a list read on to its end. Each marks its level unread and the read truncated, and
  a press refuses a lone match on a short read with a retry unless a bound cut it
  (`WalkCutoff::repeats`). The projection leaves FLUI's announcers out only of the list that holds
  them (a lifted container's, else the screen's) read whole, since a gap may have taken one of
  them. The searches (`walk::find_by`, the screen search) keep
  their own record of a cut, the screen search's retry by the same two causes
  (`tree::SearchReach`). Every element the read asks is given the
  client's deadline and carries it, so a timeout, a press's included, names the deadline of the
  element its call was asked of, or says that element refused it. A window's identity texts are
  read whole up to `accessibility::IDENTITY_TEXT_LIMIT` by the pure `window_identity`, every
  host's, and a longer one names something else, so a window that names the UDID is still taken
  beside it. DeviceHub's window shows a plain wrapper of the `iOSContentGroup`; a plain group
  that is the screen is Simulator.app's shape, which is not recorded, so the screen search holds
  for both (`tree::find_screen`), a group of the app window's shape or of that window turned a
  quarter, which DeviceHub keeps upright as the device turns (`tree::screen_scale`), and a
  subrole the API fails to answer read as none on an element that is no group, a group's failing
  the read (`tree::window_facts`): it reads the window's chrome first, breadth first
  within ten levels, each element's children listed by the bounded listing the screen's walk
  shares (`accessibility::list_children`), then goes into each plain group of the app window's
  shape with what is left of the budget to look for an `iOSContentGroup` under it, never into an
  `iOSContentGroup`. What cuts the search inside a plain candidate is the candidate's; a cut of
  the chrome (an element gone, or the budget) is the search's (`tree::SearchReach`). The choice
  is `tree::choose_screen`: an `iOSContentGroup` wherever it was found, else the shallowest plain
  group, refused when the chrome was cut, with no retry offered when the budget cut it. The read
  as a whole is `tree::read_screen`, the Mac's and the tests' over their own trees: the search,
  the walk, and the screen's frame alone read again after it, a screen moved or gone meanwhile
  answering `Error::Busy`. An element gone anywhere in the read (the search, the walk, the
  frame) goes through one trust check, the source's failure asked twice at most: once before
  the search answers, and once for the walk and the frame read again together. While the
  process is no longer trusted it is the permission refused, never a cut, a short read or a busy
  screen; while it is trusted, an element gone in the walk leaves its level unread and the read
  truncated, so a press does not take a lone match it could have been the twin of. The scripted window
  (`testing::ScriptedSimulatorScreen`) serves a screen already read and shares only
  `tree::choose_window` and `tree::locate`.
  `Lane::read_tree` and `Lane::invoke` are handed
  the app's own tree, and each element is matched among the descendants of the node its nearest
  matched ancestor fits (the bridge serves only the elements VoiceOver reads), an app node once,
  by the role `lane::ios_simulator::roles` gives `accesskit_ios`'s trait, its label (a static
  text's from its value, the rule `lane::ax::label` the macOS lane shares), its checked and
  enabled state, an identifier it carries, and its frame on the window; two candidates alike are
  `Error::Ambiguous`. A press finds its element again by the facts the read gave, refusing none,
  two, and one on a read that stopped short (`tree::locate`), and presses it through `AXPress`
  with the answer the macOS lane's press gives too (`lane::ax::pressed`). A failure while the
  process is no longer trusted answers the Accessibility permission, wherever it comes, except a
  press already sent: one not answered, or whose element went away, keeps `may_have_run` and
  names the permission in its message.
- **The X11 lane rechecks the server before every event,** as the Windows lane does the desktop:
  the window is the app's (by the process X-Resource reports for its client, or its
  `_NET_WM_PID`) and mapped, it has the keyboard focus, it is under a point the event lands on, and
  no button or key it did not press is held (`lane::x11::safety::Refusal`). XTEST fakes a core
  pointer and keyboard only, so touch and pen are refused before any event.
- **Every X11 key goes through one plan over the server's keymap.** `lane::x11::held::HeldInput`
  plans a key or text against the keymap and what the lane holds, records a press once the server
  took it, and owns the StickyKeys count across sends; a character on no key is typed through a
  spare key mapped for the text, with a pause after mapping and before emptying, since an app
  reads its keymap again only when told it changed. The release of everything empties every
  mapped key too, and completes no desktop shortcut: while a modifier is held it presses and
  releases a spare key with nothing on it first (`HeldInput::mask`), which ends a run of lone
  Shift taps, and a release that would still complete StickyKeys is not sent. A wheel click is a
  press and a release held as a button's are, so a click left down is released with the rest, and
  a scroll of more than `held::MAX_WHEEL_CLICKS` clicks is refused before any event.
- **A second press of a held key is a repeat, or refused.** An X server drops a press of a key that is
  down and repeats the key pressed last on a clock of its own, a modifier never. The lane reads that
  clock in XKB's controls and waits an interval and a half, past the delay, which holds a repeat (`Keystroke::Repeat`,
  `HeldInput::repeats_by`); it cannot watch for it, since XInput 2's raw events, which the guard reads,
  show none. Where no repeat comes, on Wayland, whose
  compositor may drop the press, and on Android, whose `input` sends a press with its release, the
  sequence is refused before its first event. Typed text with the character of a held key goes
  through a spare key, for the release of its own would let the held one go.
- **The X11 guard tells the lane's XTEST input from anyone else's by counting.** It reads XInput
  2's raw events on its own connection; an event from a device other than the XTEST devices is the
  person's, and one from them past the count of events the lane faked is another program's, which
  ends the run as the person's does. Each faked event waits for its echo, so a guard that stopped
  seeing the lane's input ends the run.
- **The Wayland lane sends OS input only into a compositor of its own.** Wayland shows a client
  no input it did not send, so the lane has no guard: on the shared session `lane::admit` refuses
  its input, and it only reads. Keys and text go through EI's text interface as keysyms and UTF-8,
  so no keymap is read; a portal that refuses or a compositor that does not answer is a lane the
  host cannot run, and the portal of the driver's own session bus, the person's desktop, is
  refused for a compositor of the run's own. A Wayland client is told nothing of where its window is: the lane maps from the
  origin its owner gives it, or refuses naming `window_position`.
- **AT-SPI is read, never switched on.** Both Linux lanes read the app through
  `lane::atspi::client` on the accessibility bus the session bus names, finding the app by the
  process owning its bus connection; AT-SPI off in the session is a lane the host cannot run, and
  the lane leaves the person's setting alone.
- **What the driver starts ends with it, however it goes** (`process_tree`, through which `flui` runs its
  commands as well: a test and what lists or counts the tests). On Unix a launched
  app, the lane's Chrome and a host tool each join a process group that a small process
  of the system's shell leads, the keeper. It reads a pipe only the driver holds the other end of,
  and kills its group at the pipe's end, which the system brings with the driver's process, a killed
  one's too. The group's id is the keeper's, taken while the keeper is not reaped, so the session
  ends the group whether or not the app still runs, and reaches nothing else. A daemon that made a
  session of its own (`adb`'s server) is outside it. A tool that ended by itself leaves what it
  started; one that is ended takes it along, a stream of `adb` too. A parent-death signal (`PR_SET_PDEATHSIG`) reaches one
  process, on Linux only, and fires at the end of a thread, so it is not used.
- **The macOS lane posts the mouse into the session and keys to the app's process.** Every event comes
  from a `kCGEventSourceStatePrivate` source whose user data is the lane's tag, and carries the
  modifiers the lane holds as its flags (a modifier is a flags-changed event with the flags it
  leaves). The mouse and the wheel go out through `CGEventPost` at the session tap: the window server
  gives them to the window under the point and moves the pointer, as for a hand. `CGEventPostToPid`
  is for keys: AppKit gives a press, a drag or a turn of the wheel posted that way no window
  (macOS 27). Posted at the HID tap events would show in the hardware state; posted into the session
  they do not, so anything that state shows held is someone else's and refuses the event. The guard,
  a listen-only session tap, takes an event for the lane's only with a state of the source's own, the
  tag and the driver's process id together, and a tap the system turned off ends the run.
- **The repeats of a held key go into the session, and so does its release after them.** An app gets
  no key event marked as a repeat that is posted to its process (macOS 27). In the session a repeat
  goes to whatever takes the keys, which the lane read as the app just before. The session counts the
  key held from then on until it sees the release, whichever stroke lets the key up
  (`Keystroke::ReleaseRepeated`). An interrupted run's release is posted whatever is in front: if the
  person took another app, that app gets a key-up it does not know, and the driven one, which drops
  its held keys as it loses the focus, gets none. The system drops a repeat that another event stands
  behind, so the lane gives the app a moment to read one before it sends any other event.
- **A point is computed from a window that stands.** An app that comes to the front from another space
  slides in with it, its window listed all the way. The macOS lane locates a window it has not seen
  at its place before only after it was at one place for a while (`front::standing`). An event that
  finds the window elsewhere waits likewise, and then a press, a turn of the wheel or a move is
  refused, since its point is one of the old place. A drag goes on without either: it may be what
  moves the window.
- **A privacy permission is asked, never awaited.** Before every event, release and read that
  needs Accessibility, Input Monitoring or Screen Recording, the macOS lane preflights it (from
  macOS 10.15, the release that brought them) and refuses with `not_supported` naming
  `macos_permission_<name>`, since the person can take one back mid-run and an event posted
  without it is dropped with no word; a release refused so leaves its key or button held and
  named (`Error::ReleaseFailed`). It never shows or waits on a prompt.
- **Code macOS calls back into is contained.** The guard's tap callback and ScreenCaptureKit's
  completion handlers run under `FirstPanic` (`lane::macos::callback`): a panic never unwinds into
  the system's frame, the guard stops watching (which ends the run), and a capture answers a
  typed failure.
- **A newer Apple API is looked up, never linked.** FLUI runs on macOS releases older than
  ScreenCaptureKit, so the lane loads that framework by path when a capture is asked for and
  finds its classes by name: a release without them answers `not_supported`, and the driver links
  only frameworks every release has.
- **The Windows lane rechecks the desktop before every event.** It sends nothing off the desktop
  that takes the user's input (`UOI_IO`), and that refusal is a lane the host cannot run
  (`cannot_verify`); then the window, the foreground, what is under a point the event lands on and
  the physical input held, each refusal with its wire code (`safety::Refusal`). Every event carries
  the lane's tag, which is how its guard tells the lane's input from anyone else's.
- **Every key goes through one checked plan.** A key event and typed text become keystrokes
  planned against what the lane holds (`lane::windows::held::HeldKeys`): the shell-hotkey rule
  reads those strokes before a sequence, and the lane sends them, reading the desktop again before
  each. What the lane holds (keys, buttons, contacts) is recorded as soon as Windows took the
  press, before the guard confirms its echo, and forgotten once it took the release, so a press
  whose echo never came and a refused release are both released again. `HeldKeys` is also the
  one owner of what the shell's shortcuts count across sends (the modifiers of a chord, the run
  of lone Shift taps): every key edge Windows took goes through it, a release of everything
  included. Only another key restarts the run or breaks a chord: Windows documents five presses
  of Shift and nothing about a pause or pointer input between them, so neither resets the count.
  The lane never completes a shortcut the shell takes on a release: a key event that would
  (letting go of Control+Shift or Alt+Shift, the fifth lone Shift press or its release, since
  Microsoft does not say which one turns Sticky Keys on) is preceded by a press and release of
  the unassigned virtual key `0xE8` (`held::MASK`), as AutoHotkey masks one, so the app still gets
  its keys, the mask among them. The release of everything masks whenever a modifier is held, and a release that
  would still complete a shortcut (the mask not sent) is not sent. Only a press the shell takes
  (the Windows key, Alt+Tab, Ctrl+Shift+Esc, a lock key) is refused before a sequence.
- **Nothing stays pressed without a word.** Where no caller is left to retry (the lane's worker
  ending, a job that panicked), the worker releases once more after a failed release and logs
  what is still held at error level; the error (`Error::ReleaseFailed`, the lane's own failure,
  apart from `input_held`) names every key, mouse button and touch contact still down and a pen
  down or in range, gathered from the lane's parts by `lane::release_outcome` with each part's
  first failure, so one part's failure never hides another's. It never waits, and a panic in that release (the
  lane's, a log subscriber's) is held behind the job's panic (`FirstPanic`), never in its place.
- **An accessibility provider's answers stay apart.** A UI Automation read or invoke tells a
  provider that timed out (`timeout`), an element that went away (`gone`) and a pattern the
  element does not offer (`action_unsupported`) from each other; a timeout or a gone element
  during an invoke carries `may_have_run`.
- **A pause is the run's, not the lane's.** `send_guarded` waits it out in slices with the guard and
  `ending` looked at between them, and a lane is never handed one. A guard whose
  watcher is gone, or whose hook no longer sees the lane's own input, ends the run, never reads as
  a quiet desktop.
- **No trampoline for the guard.** A low-level hook procedure gets no context, and a process-global
  cell would be a trampoline only `flui-app` and `flui-native` may hold (ADR-0097): the procedure
  posts what it saw to its own thread's queue, and the loop that owns the state classifies it.
- **A lane stays `Send` without a new `unsafe impl`.** OS handles a lane keeps (a window, a
  synthetic pointer device, a window number) are kept as integers; a COM object (UI Automation,
  Direct3D, a capture session), an accessibility element or a Quartz event source lives for one
  call on the lane's thread.
- **A launched Windows app runs in a kill-on-close job.** The app starts suspended and joins the
  job before its first instruction, and the job's handle closes with the session or with the
  driver's process, however that ends.
- **The Chrome lane's browser is one session's, headless, behind two pipes the driver alone holds** (ADR-0531).
  `browser` starts it with `--remote-debugging-pipe`, so it listens on no port, and
  `lane::chrome::devtools::Session` is the only owner of the pipes: one thread blocks writing, one reading,
  and what they share is one record (the commands awaited by number, the app's document, the first reason the
  session broke) that no lock is held on over a read or a write. A late answer finds nobody; a message past
  `MAX_MESSAGE` is skipped as it comes; at most `MAX_PENDING` commands and `MAX_MESSAGE` bytes wait to be written,
  and a write that takes nothing for 5 s breaks the session as the next caller gives up; every command has a
  deadline and one past it is answered `timeout`; the page's lines wait for its connection within
  `PAGE_ROOM` lines and `PAGE_BYTES`, past which the page's connection breaks with why rather than
  the pipe going unread, which would starve the lane. The session owns the browser and the page's loopback
  server and ends both once its last handle went, then waits for its threads: on Unix a second at most, and on Windows
  another program started at the same moment may hold the pipes' other ends, so there the call is cancelled.
- **What a page holds ends with its document.** The app's document is the execution context of its origin in the
  tab's top frame, the only one whose lines count and that is called into. As it ends (loaded again, crashed, its
  tab closed) every command it was to answer hears so at once, and `lane::chrome::devices`, the one record of
  the keys, buttons, contacts and composition, keeps only that a contact is still to be cancelled: Chrome holds it
  into the next document, which hears of no other until then. The record turns an event into its commands, so a
  sequence is checked whole before its first event goes, and a release lets go of what is recorded and of
  nothing else, an unanswered press included, naming what the browser refuses to let go of. A cancel of a
  composition is sent for an open one alone: elsewhere Chrome takes it as deleting the selected text.
- **What the browser sends is untrusted.** A screenshot's base64 length is checked
  before it is decoded and its PNG goes through `pixels::codec` (`lane::chrome::screenshot`), and the page's
  server answers only `GET` and `HEAD` of plain names under its root, for the `Host` it bound, each connection
  within one deadline. The driver has no network client.
- **The OS tree is read against the app's through one projection.** A lane projects its OS tree
  onto the wire's nodes, and `projection::Projection` compares the two through
  `flui_protocol::tree::normalized_outline` (ADR-0095 §4), the one definition of what only one
  backend reports.
- **Mapping refuses, never clamps.** `coordinates::to_device` maps in `f64` with every step checked
  and refuses a point outside the surface; `steps::os_events` hands a lane single-step moves, each
  followed by a pause, at most `flui_protocol::input::MAX_STEPS` per move, as
  `flui_protocol::input::plan` lays them; the moving sources of a tick share
  one timeline, each split by its own duration, so they move together and each keeps its own
  speed. Steps due within one millisecond go out together, so every
  pause is whole milliseconds, none under one, and a tick's pauses add up to its length exactly.
  A wheel source carries the part of a device pixel each scroll leaves into the next, and a scroll
  that adds up to no whole pixel yet sends nothing. A scroll by lines is refused: an OS event
  scrolls by device pixels, and no lane knows the line height the app scrolls a line by. A scroll
  that names its precision or its phase is refused too: the OS names both from the device it
  drives, so an event sent through it cannot claim another. What no
  lane sends and what the plan refuses (`steps::admit`, which needs no window) are refused before
  the desktop is locked, the window located or the run announced.
- **A hung app costs one timeout.** Reading a UI Automation, AX or AT-SPI element stops at the
  first property read that times out or finds the element gone
  (`lane::walk::Properties`, which all three readers walk through), and the walk ends
  with `timeout`.
- **Waits are on the connection's clock.** An action's actionability wait ends at a deadline on
  the clock the connection counts budgets in, or as soon as the window presents no frame before
  it. The answer is read after the last wait: `compose::actionable` reads the element's facts
  again after its last frame, so an element that turns actionable on that frame is acted on, and
  a refusal reports what the app last showed.
- **A capture names its source, and a source the driver cannot read is named, never faked.**
  `pixels::Capture` carries its `CaptureSource`, backend, scale and frame. `os` comes from the
  lane (`Lane::capture_window`, one `pixels::Image` type for every lane); `presented` and
  `rendered` are the app's own, the rows of RGBA that follow its answer (`Image::of_screenshot`),
  refused when they are not as long as the answer's size takes; one the app does not serve is
  `not_supported` naming the method.
- **A baseline is a reference as a golden is.** `pixels::Baselines` (feature `testing`) holds the masked capture by the
  policy of the run, `flui_foundation::testing::references::ReferenceRun` (ADR-0610): a bless writes one that has
  other pixels and its check passes; otherwise it passes by matching, and `Missing`, `SizeDiffers` and `Differs`
  fail, write nothing beside the baseline and leave the bytes a bless would write in the store of
  `flui test --review`. The baseline is read once, for the comparison and for the store. The writer of that store is
  behind `flui-foundation/testing`, which the program that ships does not turn on
  (`the_program_that_ships_has_no_feature_of_the_tests`), so all of it is behind `testing` here. A stable capture
  compares masked images, so what a mask hides cannot keep it unstable,
  and it ends after `MAX_STABLE_CAPTURES` captures whatever its clock does.
- **Every image and trace the driver reads is bounded before it is decoded.** A PNG's file
  length, then its declared size, then the decoder's allocations (`pixels::codec`); a trace's
  file length, then its bytes as they are read (one past the bound stops a file that grows),
  line length and row count (`trace::reader`); a native recording through the format's own
  `Budget` (`trace::native::read`). Native streams are read only as `native/index.json` names
  them, at most `MAX_NATIVE_STREAMS` and `MAX_NATIVE_TOTAL_BYTES` together (every size added up
  before any is read), each under its one name (`<stream>.jsonl`). A trace's files have fixed
  names, each checked from the top down to be no symbolic link or junction (`native/`,
  `evidence/` and the file), so none resolves outside the trace.
- **A trace records the caller's commands, once each.** `Driver::command` is the one place a
  command becomes a row: the outermost call only (`command_depth`), its parameters as written
  (locators, never only the handle they resolved to), written before it runs, its result after;
  a panic out of the command restores the depth and writes no result. The rows of the trace's own
  recording go to `input.jsonl` and `native/`; every other event is written and kept for
  `take_events`. Events the connection dropped are a `gap` row, a `gap` in `input.jsonl` and in
  every native stream (which ones lost lines is not known) while the recording runs, and part
  of the caller's dropped count; once the recording ended, no line of it is left to lose. A write that fails is the trace's first failure, nothing is written after it, and
  `finish_trace` answers it; a session that ends unfinished leaves no `end`, which readers report
  as incomplete, and so does a last line torn mid-write.
- **A handle is written with a locator of its element** (`trace::aimed`, ADR-0497 §3). `Driver::command`
  asks `element.locator` for each element the parameters are aimed at by handle, as the protocol's schema of
  `Target` finds them, before it writes the row: after the command the element may be gone. The calls
  are inside the command (`inside_a_command`), so they are no rows. The locators are the app's words,
  and redacted as such. `CommandRow::with_locators` puts them in the handles' place, for the test
  where the element is of the main window, and for a replay where no answer of its own named it.
- **A command's rows hold what its window showed** (`trace::look`, ADR-0241 §2). `Driver::command` reads the
  window's elements, and its pixels where the trace keeps captures, before a command that acts and after
  one that acts, waits or failed, inside the command as the locators are, so a look is no row. The app may
  refuse any part, or close the window under it: the look is then of what is left, or names the window alone,
  and the command goes on. A tree is redacted before the hash that names it is taken, and a look before an
  act that found what the last one did is not said again (`Step::before` finds it).
- **What a step came to is judged here, once.** `rows::unmet` says whether an answer is a check that did not
  pass, `trace::Step::failure` whether a step did what it was sent for, and `trace::Difference` what it
  changed of its window. `flui drive`, `trace show` and the inspector's player say what these say.
- **The app records only while a trace holds its recording.** `start_trace` makes the trace's
  files before it sends `recording.start`, and every way out after it (a recording file that cannot
  be made, a panic) sends `recording.stop` and removes what it made, never what was there: each
  file is made new (`create_new`), and the directory goes only if the trace made it and nothing
  else is in it. A passing run that keeps no trace removes the same files by the same rule
  (`TraceWriter::remove`).
  `finish_trace` takes the trace out of the session before its own stop, so the stop is no row.
- **One writer of native recordings.** `trace::native::NativeFiles` writes a recording's native
  layer for a trace and for `flui record --native` alike, and `trace::native::read` reads one
  back through `flui-protocol`'s schema, without the core.
- **Redaction follows the protocol's schema** (`trace::redact` over `trace::handles::WireSchema`).
  A string whose schema closes it (a word, a handle, a pattern) is kept; free text is redacted
  under the names of `trace::TEXT_FIELDS`, a command's `TextMatch` kept as the caller's own; what
  the schema does not describe, and every string and number of a command its method does not
  read, are redacted, since nothing says what they are.
  `trace::every_text_field_of_the_wire_is_redacted_or_named_as_kept` holds every free string field
  of the schema to one side of the list, so a new field cannot join the wire unread. A string that
  names keys (`trace::KEY_FIELDS`) is kept only when none of them may have typed a character: the
  names kept are listed (`trace::NAMED_KEYS`), since a word put where a key goes has the shape of
  a name. A capture is text too, kept only with `keep_text` or `keep_captures` and else counted in
  its result's `withheld`. A replay never sends redacted text (a redacted row ends it, refused
  there) and redacts what the target answers before it compares or reports it.
- **A replay that matched replayed the whole trace.** `ReplayReport::matched` needs the trace's
  `end`, a command, an answer to each and no difference; what a redacted trace could not compare is
  counted (`redacted_texts`). A failure is compared by its cause (`TraceError::cause`: the wire's
  code, or the name of the driver's own failure), since a message is prose.
- **A generated test claims what the trace shows** (`trace::codegen`): a statement is written for a
  command that succeeded and a check that held, each check asserted (`Check::of`), and every other
  command that acts is a comment with its reason. A trace can come from elsewhere, so its text
  reaches the test only through `{:?}`, as a literal, or through `in_comment`; a handle of the
  recorded run other than the main window's is never sent, and a recording's or a subscription's
  number is the one the test's own start answered.
- **A generated test is a scenario over any connection** (ADR-0400 §1): `fn name<C: Connection>(t: &mut
  Tester<C>)`, run in the app a `Launch` starts or, by `CodegenOptions::mounted`, in the test's own
  process. An act or a wait the `Tester` has no verb for goes by its name (`call_by_name`), which serves
  each method of a window and `input.perform_actions`, so what is not of a window (`app.explore`, `app.check`) is
  a comment. The tests an exploration writes are not of this form: they need every window
  and the app's end.
- **The first look for a window holds out for it.** An app that was launched or attached to a moment ago
  shows its window later than its endpoint, and `window.list` says that it is `starting`.
  `Driver::windows_once_shown` is the one place that looks: while the app says so it asks again, for as
  long as the session was given to connect, once, and a session in process, where no window opens while
  the caller waits, not at all (`only_the_first_look_for_a_window_holds_out_for_it`). An app whose windows
  are closed has none at once. `Driver::main_window`, with it a trace's start, a generated test and a
  `Connection`'s first call, and the calls of `flui drive`, `flui mcp` and `flui perf` that name no window
  go through it, `flui mcp`'s for as long as it waits for an app that restarts.
- **A trace replays against the protocol it was recorded at.** A replay compares each result
  field by field, so `trace::replay` refuses a trace whose header names another protocol than the
  app speaks (`Error::Version`), before any command.
- **A replay reads handles only where the method's schema has one** (`trace::handles` walks
  each value along the protocol's own schema of its method, made with `schemars`): a text, a
  locator's name or an input source's id shaped like `e1` is text, though a node's `id` is a
  handle. The numbers of recordings and subscriptions are plain integers in the schema, and a perf
  span has none, so `trace::handles::Hold` names each start with its stop.
  `trace::no_field_the_trace_redacts_holds_a_handle` keeps the names the redaction goes by off
  every name that is a handle anywhere.
- **An exploration answers steps, not a seed** (`explore`). A failure is reproduced by a list of steps
  on locators that was run and seen to fail. A seed gives the same steps only while the app, its tree
  and this crate stay as they are, so it is no part of what is kept: any small generator will do
  (`fastrand`), and a trace names no seed. The list is data (`Step` is `serde`), taken again by
  `Explore::replay` and written as a Rust test by `FoundDefect::to_test`.
- **The search is led by what each act has brought** (`explore::map`). `app.trail` tells which handlers,
  writes and views ran for a step. An act never tried on its screen promises as much as its like has
  brought elsewhere, one tried there promises again on each element and in each state of the screen it was
  not tried on, the less the more often that was so, and what is a way off promises the less the longer
  the way; a fresh start of the app is such a way. One measure decides between them, so there is no order
  of phases to get stuck in. A screen is its kinds of element, not its texts, so a counter is one
  screen in many states, and a list of a thousand rows offers one act on a thousand elements, with the
  buttons of a row told by their places in it. What one element came to is kept of that one (`Who`: its
  name less the numbers, and its place among those of the name): the row that ends the app takes no other
  row with it. Ways are known from state to state and from screen to screen: the first bring the
  search back to a basket of three with something left to do in it, the second serve an app that never
  shows the same state twice. An app without the trail is led by its screens and their states alone.
- **What is left alone is held before each step, not in the choice of it** (`RunningApp::take_guarded`). A list
  being shortened or replayed was never chosen on the screen it now meets, so the rule stands where every
  step passes, at each frame the step waits, against the tree of that frame: the focus for a key, and for a
  pointer the point the agent says it would aim at. The act itself waits for nothing. A list with a step
  that was barred is none a failure is told by: whoever takes its steps elsewhere does reach that. What the
  search reads off a tree only spares it steps that would be barred.
- **What a hurried step came to is news of no screen.** The next step was chosen on a screen that may be
  gone, so neither teaches the map anything but what is shown after them. A failure of its own handler is
  looked for at once, before the next step's handler can be taken for the one that failed.
- **An app's own end is no failure.** A step that closes the last window, ends the app with exit code 0
  or leaves `Explore::stay_within` starts the app again. One that answers that it is shutting down has said
  only half of it: it is waited for until it is gone (`Driver::came_of`), for a panic of its last turns is a
  failure, in the exploration and in the test written of it. A step whose element is gone or covered was not
  taken, and stays so where a failure met it meanwhile; where the app ended under it nobody can say, and the
  test written of it fails at that step until the element is there. What fails is `explore::Violation`, a
  closed list, and every new kind of it says when two of them are the same failure (`is_like`): shortening
  keeps to the failure it began with, and another one it comes upon is a failure of its own. A callback's
  panic names no place, so it is told by the handler that ran last before it.
- **What shortens a list only ever holds one that failed** (`explore::shrink`), so a budget that runs
  out leaves a longer list and never a wrong one. The list an exploration hands it is run first, with the
  steps that could not be taken: they took their time. One that does not fail again is told as it was.
- **What was found outlives the app.** An error of the lane or of a start ends the exploration, and it is
  answered in place of the result only while nothing was found.
- **The verdict rule is one function.** `flui_protocol::report::Report::verdict`: `fail` when a
  check failed, else `cannot_verify` when a check could not be made or nothing was checked, else
  `pass`.
  `Error::is_cannot_verify` decides which failures cannot be verified.
- **The method table is the one list of methods.** `rows` reads each method's names, effect, hold
  and schemas from `flui_protocol::for_each_method!`, for a front end that takes a method by name:
  `flui drive`'s commands and the MCP server's tools have no list of their own.
- **The other end is asked for what its hello lists.** An app lists what its agent serves, a `flui run`
  what it serves itself, and a drive session of `flui drive` what its own driver composes too, so
  `session.close` through one ends that session. What no end lists the driver composes, or refuses.
- **The MCP server keeps sockets, not state** (`mcp`, feature `mcp`, ADR-0421 §7 to §10); an app a
  model launched is its `Host`'s, which ends it with the server. What a
  call leaves is the app's, under the lease of the connection that made it, so a server that is
  killed leaves nothing. It keeps two connections, an observer's and a driver's, each opened by the
  first call that needs its role and replaced when it broke: the call goes again only when
  `call_repeats`, or when another run of the app refused it unlooked at. Both are to one run of the app:
  one that reaches another closes those kept, which would go on answering for the run before. An
  idle connection closes only when
  `session.holds` says it holds nothing. A server that keeps traces (`mcp::traces`)
  makes every call over one connection, so a trace holds them in their order, starts the trace of
  each connection before its first call, and closes none for being idle: it takes what the app sent
  between two calls instead, since what a person does in the app meanwhile waits in a bounded queue.
- **What a session may reach is asked where it reaches it** (ADR-0421 §9). `Driver::restrict_to` takes
  authorities from a session, and nothing gives one back. Every call by name is held to them as it is
  dispatched, and every call to the app as it is sent (`Driver::admit`); without `os` the lane goes.
  The list of the MCP server's tools is what a model is shown, not what holds it. The server closes its
  two connections for `session.close` itself.
- **A handle says which run it is of** (`rows::arguments`, ADR-0502), since each run numbers its
  windows and elements from the start: `w1/e12@7f2m`, with four characters of the run's epoch.
  `Row::read` takes the marks off a call's parameters, and the `Arguments` it answers give them out
  only for the run they are of (`Arguments::for_run`), `stale` for another, so no path to the app
  can leave the question out. `Row::qualify` and `Row::text` write the mark on an answer. Where a
  handle stands is read from the method's schema (`trace::handles`). Neither front end keeps a
  record of what it showed.
- **Every request names its run** (`connection::Requests`): the epoch of the hello its connection
  read, so the app itself refuses one that reached another run, and nothing is asked before a hello.
- **Changed references have one reader, and it needs no app** (`references`, feature `references`, ADR-0610).
  `references::Pending` reads the store the tests of a project left, and takes or refuses a change; that nothing
  is taken under `CI` is held there, for whoever calls. `references::answer` answers the four rows `references.*`, and
  `flui drive` and the MCP server's session hand it their parameters before anything would connect. A row
  whose authority was not granted is not listed, and so never called. A file's length and
  the size its header declares are held to a bound before `references::picture` decodes it. `references::page` is
  the review as one HTML file: everything a test wrote goes through its `escape`.
- **A call holds up no other request** (`mcp::calls`). One thread makes the calls in the order they
  came and owns the two kept connections; the serving loop answers the rest, keeps the calls that wait (64,
  the next is refused `busy`), and says what a lost connection held on the first result it sends,
  which the call that found out may not be: its client may have cancelled it.
- **A wait holds up no other call** (`mcp::turns` says whose turn it is, `mcp::waits` makes the waits). A row
  of the group `wait` is made in its turn like every other, over a connection and on a thread of its own;
  `Event::Asked` lets the calls after it go on. What it came to goes to the loop as the end of any call,
  by the ticket it was handed on with. One that lost its app comes back as `CameTo::Again` and is made
  anew before those that wait. The idle clock of the two kept connections counts the waits beside them.
  A server that keeps traces makes a wait as every other call: a trace is one line of steps.
- **A cancelled call is withdrawn.** Each call has an `Interrupt`, which `notifications/cancelled`
  raises: a press the app had not begun is never made, one still waiting for its app to answer is not
  sent, and the client gets no response to either.
- **The server ends with its calls ended.** Whichever way its client leaves, the thread of the calls is
  let finish, so every trace has its end: the loop answers what was asked while each answer comes within
  `ENDING` (1.5 s) of the one before, then withdraws the rest; a client that is gone, and a stop
  the process was told, withdraw at once. `LEAVING` (2 s), over `WITHDRAWN`, bounds the wait after that.
- **The client's streams each have a thread** (`mcp::streams`). The loop that serves waits for neither a
  line to come nor one to be taken, so it hears that it is to end under a full pipe. The lines wait in a
  channel without a bound of its own; what bounds them is what the loop asks for: the thread that reads
  takes a message for each word it is given, withheld while 64 answers are unread, and the next call is
  made while at most one is.
- **A tool's parameters are the method's schema, shortened for a model** (`mcp::schema`): a
  description keeps its first sentence, alternatives of one kind are joined, and a definition over
  640 bytes is written once and referred to. `with_no_flag_the_core_methods_are_the_tools` holds
  the size of the core list. A call is checked against the whole schema, so the short one
  only describes.
- **An answer that holds elements has one text** (`rows::Row::text`, ADR-0486 §1), which the MCP
  server sends a model and `flui drive` prints. It is found by the output type (`Tree`, `Matches`,
  `ActOutcome`, `WaitOutcome`, `Trail` and the like), so a new method that answers with one needs no code here. The
  server gives it a budget (`mcp::budget`). `flui_protocol::tree::TextLimit` first cuts the longest
  texts to one length, so a document in a field hides nothing beside it; what then does not fit
  `outline_within` leaves out level by level.
- **An image is sent in the window's points** (`mcp::image`, ADR-0486 §2): the capture's rows averaged
  down to the logical size and to what a model reads whole, encoded once, and announced with the
  size, scale and length of what is sent.
- **A client's time line is bounded and never changes what was read** (`time_line`, ADR-0603 §3). A
  `TimeLine` keeps as many bars and steps as the app's own ring has events, and 4096 steps a
  segment, and 8 MiB of what the work is about; a fact of the journal of frames waits for its segment among
  4096 and 8 MiB of them at most, the names of the steps take 8 MiB, and one read asks each journal for 64 answers at most and says whether that was all
  (`Reach`). Where facts were lost, the segments they could have named say so. A segment
  is behind an `Arc` that is replaced when more is learned of it, so a reader that kept the
  segments of an earlier moment still holds them as they were. `perf.explain` (§7) tells the breakdown
  of its segments (`time_line::explain`): the `Driver` keeps the time line of the last four windows asked
  about, since the span is a hold of its connection's lease, and lets one go where a `perf.start` or a
  `perf.stop` may have ended the span.
- **A saved time line reads back as it was, and a viewer nests it right** (`time_line::file`,
  ADR-0625). What a viewer draws a bar from is laid out so that nothing covers what ran before it;
  the measured number stands in the arguments wherever that is another, and a reading takes it.
