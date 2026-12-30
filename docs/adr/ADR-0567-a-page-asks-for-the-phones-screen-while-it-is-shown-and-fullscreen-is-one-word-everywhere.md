# ADR-0567: A page asks for the phone's screen while it is shown, and fullscreen is one word on every platform

- **Status:** Accepted (2026-12-29)
- **Date:** 2026-12-29
- **Supersedes:** [ADR-0232](ADR-0232-annotated-regions-and-overlay-style.md) for the one edge its style is read
  at (§4 reads two), and [ADR-0031](ADR-0031-platform-haptics-capability-and-system-chrome-deferral.md) §5 for
  orientation and the system UI modes it deferred
- **Related:** [ADR-0254](ADR-0254-window-contract.md) (a command is a
  request, the snapshot its outcome), [ADR-0307](ADR-0307-platform-declarations-are-crate-metadata.md) (what `flui build`
  writes into a package)

## Context and problem statement

A FLUI application on a phone cannot hide the system bars, cannot hold the screen in landscape for a film
and cannot start upright. The icons of Android's navigation bar keep one colour whatever is under them.
Desktop windows and the browser's page already go fullscreen by `WindowCommand::SetMode`.

Two facts limit what can be promised:

- On a display at least 600 dp wide Android takes neither upright nor landscape of an application that targets
  API 36 and later ([Android 17](https://developer.android.com/about/versions/17/changes/ff-restrictions-ignored)), iPadOS takes
  none of an application whose scenes resize, and an iPhone Duo's inner display takes none either. iOS 26
  added a preference to keep the orientation as it is
  ([TN3192](https://developer.apple.com/documentation/technotes/tn3192-migrating-your-app-from-the-deprecated-uirequiresfullscreen-key)).
- Android names an orientation by one constant out of a list, which has none for "upright, or landscape to
  the left only". Flutter takes any set of four orientations and leaves such a set stuck upright
  ([flutter#147460](https://github.com/flutter/flutter/issues/147460)).

How does a page say what it wants of the screen, so that nothing is left behind when it goes?

## Decision drivers

- One word for one thing: code that goes fullscreen on a desktop does so on a phone.
- A request ends with the page that made it: popped by Back, covered or thrown away by a panic.
- No request the type admits and a platform cannot carry out.
- The snapshot says what is, never what was asked for.

## Considered options

1. **Process-wide setters**, as Flutter's `SystemChrome.setPreferredOrientations` and
   `setEnabledSystemUIMode`.
2. **Holds on the window**, taken by a widget while it is shown, as `KeepScreenOn` is.
3. **An annotation in the scene**, as the overlay style: the topmost region's request wins.

## Decision

Chosen option: 2. A setter leaves the whole application sideways when one path out of a page forgets to
set it back. An annotation is read from a painted frame, so a page would be painted upright once before
it turns, and a request would hang on where a region lies.

### §1 Fullscreen on a phone is `WindowMode::Fullscreen`

`CapabilityParts::enters_fullscreen` is `Native` on Android and iOS, by `WindowCommand::SetMode` and by the mode
a window is opened with. The snapshot says `Fullscreen` while the window asked for it and has the display to
itself: in split screen Android hides no bars, so the mode is `Normal` there and `Fullscreen` again after it.

- Android hides the status and the navigation bar; a swipe from the edge shows them over the content for a
  moment, and that changes no mode (`BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE` from API 30, the sticky immersive
  flags below). The content lies under the camera's cutout too, whose inset stays in the safe area; below
  API 30 the bars' stable insets are left out of it while they are hidden. The flags below API 30 are one
  word with the icons' colour (§4), written whole from one record, and written again as the window regains
  the focus and as the system reports them changed, since a dialog and a keyboard clear them.
- iOS hides the status bar and lets the home indicator fade (`prefersStatusBarHidden`,
  `prefersHomeIndicatorAutoHidden`).

There is no choice of which bar to hide and no choice of how it comes back: one behaviour is what both
systems recommend for films, books and games, and a page that wants less keeps the bars and its safe area.

`WindowHandle::enter_fullscreen` returns a `FullscreenHold`, and the widget `Fullscreen` holds one while it
is shown and tells `on_leave` when the window left it otherwise. The window keeps one record of its holds:

- A hold taken while the window is not fullscreen asks for it, whatever stands already: after the user left,
  a new hold enters again.
- Only a window that was seen fullscreen can leave it: a snapshot published on the way in is no leave, nor is
  `Minimized`.
- The last hold dropped asks for the mode the window had, also while the first request is unanswered. Where
  the window left fullscreen by itself, the drop asks for `Normal` if that is the mode it has, which withdraws
  a request the system still holds, and for nothing if it is another one. A minimized window is asked once it
  is back.
- After `WindowHandle::set_mode` the mode is the caller's, and the drop asks for nothing, also where the user or a
  split screen took the window out and it came back. A window that was fullscreen before the first hold is the
  same, and `on_leave` hears that the user left it all the same. Set to another mode than `Fullscreen`, the window
  has left the holds that stand, arrived or not, and a hold taken later is a new first one. A fullscreen state
  published after that is a late answer to an older request, not the user's return.
- A hold the window has left stays so while a newer one has the window fullscreen.
- A page the user took out of fullscreen does not enter again as it is covered and uncovered.

A browser answers later: the host keeps whether the page is wanted fullscreen, and leaves as it arrives there
unwanted.

### §2 The orientation is a hold, and the newest one stands

`WindowHandle::hold_orientation(ScreenOrientation)` returns an `OrientationHold`; the widget `HoldOrientation`
keeps one while its child is shown. The newest hold decides; dropped, the one before it does; with none left
the screen turns as the application's package says (§3). `OrientationHold::set` changes a hold in its place,
so a page rebuilt under another one does not come before it.

`ScreenOrientation` has three values:

| Value | Android | iOS | The Web |
|---|---|---|---|
| `Portrait`, upright | `PORTRAIT` | the mask of the root controller, and a geometry request from iOS 16 | `portrait` |
| `Landscape`, either way up | `SENSOR_LANDSCAPE` | the same | `landscape` |
| `Current`, as it is now | `LOCKED` | `prefersInterfaceOrientationLocked` from iOS 26; before it a mask of the one orientation the scene has as the command comes | the type it has |

`Current` means the screen as it was when its page asked. Once another hold turned the screen, `Current` would
keep it the way that one left it, so from then on the hold asks for `Portrait` or `Landscape`, the one its
content had. A page behind another one covers its hold (`OrientationHold::cover`) and does not drop it, so it
has the same memory and asks for nothing until it is in front again.

It crosses the contract as `WindowCommand::HoldOrientation(Option<ScreenOrientation>)`. Two capabilities admit
it, since a system may honour one and not the other: `turns_screen` for `Portrait` and `Landscape`,
`locks_orientation` for `Current`. Android and an iPhone have both, an iPad the second from iPadOS 26, a
desktop neither. A browser has both where `screen.orientation.lock` exists, until it answers
`NotSupportedError`: then the window publishes that it has neither.

A command is a request: a large display of Android and the inner display of an iPhone Duo do not turn, and the
content's size is the only answer. A hold on a window nobody sees stays asked for, since the system applies it
to the application in front alone and a request made on return would turn the screen under the user's eyes. A
browser takes it in fullscreen only, so the host keeps what was asked and asks again as the page enters.

What §1 and §2 ask belongs to the Activity and to the scene's root controller, not to the window's surface: a
window that is replaced lets go of both and is refused afterwards, and a controller attached later is handed
what stands.

### §3 The package says how the application starts

`[app] orientation = "portrait" | "landscape"` in `flui.toml`; without it the screen turns freely. The build
writes it as the activity's `android:screenOrientation`, the iPhone's `UISupportedInterfaceOrientations` (an iPad
keeps all four, which its multitasking requires) and the web manifest's `orientation`. A hold (§2) may ask for
another one: Android's activity takes it and is given back what the package manager reads in its manifest; on
iOS the application delegate allows all, and the root controller answers what the package lists while there is
no hold.

### §4 Each system bar has the icons of its own edge

A painted frame is probed at the middle of its top and of its bottom edge.
`PlatformSystemChrome::set_overlay_style` names the bar, `SystemBar::Status` or `SystemBar::Navigation`, and each
is delivered as ADR-0232 says, on its own. Android sets the navigation bar's icons from API 26, and from API 29,
where the system draws a scrim behind them, asks it for none from then on; iOS has no such bar. While no content
has chosen them the icons are those of the window's colour (ADR-0232) and the scrim stays, since a list scrolls
under it: the system's from API 29, and below it one the host paints, as AndroidX's `enableEdgeToEdge` does. It is
dark below API 26, where the buttons are light over any content.

### Consequences

- Good, because a page left by Back, by an error or by a covering page leaves no bars hidden and no screen
  sideways.
- Good, because an application written for a desktop's fullscreen works on a phone unchanged.
- Bad, because a page cannot hide the status bar alone, and cannot ask for one side of landscape.
- Bad, because on iOS 15 a page that asks for landscape turns only once the user turns the phone: there is
  no public request.
- Neutral, because whether a large display obeyed is told by the content's size alone.

### Confirmation

- The holds, their order, the leaving and the drop in each state of the window: `crates/flui-view/tests/window_handle.rs` and
  the widgets' tests over the headless window, which records what it was asked.
- `window_conformance` applies the two commands on every host that says it honours them.
- The table of Android constants, of iOS masks and the flags below API 30 are pure functions tested on Linux.
- What `flui build` writes: the manifest and property list tests of `flui-cli`.
- The probe of both edges: `overlay_style` in `flui-runtime`.
- Owed on devices: a phone with a cutout and three-button navigation, Android 10 and below, an iPhone, an
  iPad, an iPhone Duo, Chrome on Android.
