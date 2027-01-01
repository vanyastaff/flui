# flui-material Architecture

Per-crate ledger for Material widgets and theming.
Design decisions that span more than one module in this crate land here.
Module-level docs may repeat a local note and should cite this file when the
contract is shared.

Adopted incrementally: sections below cover the decisions this crate has
recorded so far.

---

## Mapping decisions

### `InkWell` owns its ripple; no ink-feature registry

`InkWell` mounts the catalogs' interactive node (ADR-0322 §1,
`flui_widgets::__private::node`, doc-hidden): one element and one render
object carry its tap (`ControlTap`, the press slots of `GestureDetector` and the
raw contact ends), its focus node and ring, its activation bindings and the
five interaction states, where it nested a `GestureDetector`, a `Listener`, a
`MouseRegion`, `Actions`, `Focus` and `FocusRing`. Its `enabled` is the node's
switch, so a disabled well keeps its activation bindings declared and switched
off. `ink_well_a11y_tree_matches_wrappers`,
`ink_well_contests_like_gesture_detector`,
`a_disabled_ink_well_is_disabled_in_every_part` and `perf_ink_well_over_text`
pin it.

Each `InkWell` owns its feedback (Compose's `Indication` model): a state layer
whose colour goes to the one of the strongest active state at its `StateLayerAlpha`
(a `ColorMotion`: the well states the run and the raster side draws it, so a
fade costs a paint at its start and one at its end),
and a short queue of waves, painted by that node (ADR-0593 §2) under the
child, or over it with `ink_over_child`, and clipped to the well's shape. A wave is recorded once, as the disc of its last
radius, and states its growth as a scale track and its fades as alpha tracks (an
`InkMotion`) from the times of the press and of the release, so a press costs a paint at
its start, one at its release, one at its end and, held past its growth, one as it rests.
A timer ends the wave, since the raster side reports no motion that the scene does not
show. Where the raster side may not run it (`MotionScope::track_start`), two animations
drive the same formulas, from where the wave is if that changes while it is held. There is no registry on an ancestor
`Material`, so ink never bleeds into a neighbour. While ripples run, the wave
carries the pressed alpha and the state layer leaves `Pressed` out; reduced
motion keeps the state layer (with `Pressed`) and grows no wave. Colours come
from the well's `overlay_color` (alpha included), else the ambient
`RippleConfiguration` colour or the theme's `on_surface` at the token alpha; a
`RippleScope` without a configuration turns both parts off. Waves follow the
press the tap recognizer shows: a wave starts at `on_tap_down` (at once when
no rival holds the contact, else at the press timeout or the win; at the win alone
while a tap nearer the contact would take a release, ADR-0595) and ends with
`on_tap_up` or `on_tap_cancel`; the raw contact ends (the up, a primary
release under another button, a pointer cancel) end it too. A second contact
beside a pending tap grows no wave. `Pressed` is the node's from the tap's down to
the up, and an activation holds it 100 ms more (ADR-0322 §3). The state layer drops
`Pressed` only while a wave carries it, and shows a held contact as pressed
when no wave runs (reduced motion). An idle well attaches no painter, so it
records nothing.

A press is also answered as the platform's own controls answer it: `PressFeedback`
(`flui-widgets`) plays the system's click for a tap, or the key or the assistive
press the well takes for one, under the Android conventions, and answers a long
press there with a vibration and on iOS with the click and a heavy impact; a desktop
gets neither. It answers the press, whether or not the handler does something. The
checkbox, the switch and the radio are wells and click too, as Android's own do;
Flutter's are silent. `PressFeedbackMode` switches it off for a subtree, where
Flutter has an `enableFeedback` on each control and style
(`a_well_answers_a_press_with_the_click_of_its_platform`,
`press_feedback_vibrates_for_a_long_press_as_its_platform_does`).

`tests/ink_ripple.rs` and `tests/ink_well.rs` pin the tokens, the wave's radius and fade
timing (a release waits out the 75 ms fade-in; a cancel or a drag past the
slop fades at once), clipping between adjacent wells, finite geometry for a
huge well, a press without a wave, reduced motion and a disabled
configuration through the commands as the raster side shows them (`Frame::shown_commands`).

### Drawer admission follows position and run ownership

A drawer is closed when its normalized progress is zero and it owns no active
run. Directional settlement alone does not prove an endpoint: grabbing a closing
panel stops its reverse run at the current interior position. The panel and scrim
remain mounted, cancellation settles from position, and starting an opening run
at zero mounts before the first value sample. Render transitions still publish
ordinary value ticks without rebuilding the widget each frame.

`grabbing_a_closing_drawer_preserves_its_panel` checks both alignments through
public pointer input and committed scene geometry, with cancellation and release
on both sides of halfway, dragging to zero, mounting an opening run at zero,
a fresh closing gesture and unmount withdrawal. The existing
`drawer_slides_without_rebuilding_per_frame` pins retained frame publication.

### A snack bar's display timer sleeps on the UI runtime's clock

Once an entry's entrance settles, the messenger spawns a task on the UI
runtime's `AsyncDriver` that sleeps for the entry's display duration on the
runtime's clock (`TimerHandle`) and then hides it with `Timeout`. Nothing
ticks while the bar rests, so the UI runtime asks for no frame between the
entrance and the timeout. The task's `TaskToken` is the timer: hide, remove,
clear, the pop of its entry and dispose drop it, which cancels the task. A
timer names the entry it counts for and hides only that entry while it is
still the front, so an earlier entry's deadline cannot close the next one, and
an entry gets one timer however often its entrance is seen to settle.

`a_resting_snack_bar_schedules_no_frame_until_its_timeout` records the frames
of a resting bar through `MotionRun`, sees none of them ask for another
frame, then carries the clock past the deadline in one frame and observes the
`Timeout` completion. `a_display_timer_counts_for_one_entry`, a row of the
private Messenger fault table, checks the single task per entry, its
cancellation on removal and the next entry's own timeout.
`snack_bar_keeps_its_display_duration_under_reduced_motion` checks the
mounted presentation's visible interval and Timeout delivery.

### Only the root scaffold of a nested set shows the snack bar

A `Scaffold` registers with its messenger only when no ancestor scaffold
belongs to the same messenger (Flutter's `_isRoot`), so a scaffold nested in
another's body shows no snack bar of its own. A scaffold under a messenger of
its own is the root of that messenger's set.
`a_nested_scaffold_leaves_the_snack_bar_to_the_outer_one` mounts a scaffold in
a scaffold's body and finds one bar, below the inner scaffold.

### Typography presets retain explicit numeric growth profiles

Default typography preserves authored font sizes, weights, spacing and line
height. Its sizing intent selects a growth profile independently of those values
(ADR-0183). This is FLUI's projection of its presets, not a Material scaling
formula or a promise of native custom-font identity.

| Preset | Numeric growth profile |
|---|---|
| display large, medium, small | LargeTitle |
| headline large, medium, small | Title1, Title2, Title3 |
| title large, medium, small | Title3, Headline, Subheadline |
| label large, medium, small | Callout, Caption1, Caption2 |
| body large, medium, small | Body, Body, Footnote |

The public `retained_theme_roles_paint_distinct_numeric_sizing_answers` row
uses mounted theme styles with the same authored size but different profiles,
reads actual painted glyph sizes, and replaces/removes policy without forcing
the root to rebuild. Color-only descendants inherit their parent profile;
explicit profile and Fixed descendants replace it.

### SnackBar hover pauses only the addressed display timer

Each mounted presenter holds a hover lease for its exact queued entry.
The lease counts hovered presenters, so one scaffold's exit cannot resume a
timer another scaffold still holds. The entry and messenger are weakly
addressed; an old entry's callbacks cannot change the next entry's timer.
The first hover cancels the timer's task and keeps the time left; the last
hover to end spawns a new task for that remainder. An entry hovered when its
entrance settles starts its timer paused. Replacing or disposing a presenter
withdraws its hover admission before retiring its captures; retired callbacks
cannot acquire it again. Hover does not rebuild the tree.

`snack_bar_display_timer_pauses_while_hovered` drives real pointer hover and
observes the preserved remainder and one Timeout completion.
`unmounting_a_hovered_snack_bar_releases_its_timer_pause` keeps the messenger
and timer mounted while removing the Scaffold, then observes completion.

### Contrast selects authored palettes within the effective brightness family

`MaterialApp` selects light/dark using `ThemeMode` and, for System mode, the
nearest media brightness. Contrast remains independent of an explicit mode.
The selected family's optional contrast theme wins when requested. Missing
contrast themes retain ordinary selection: dark theme, then base theme, then
default; light selection uses base theme, then default. A light contrast theme
is never substituted for a missing dark contrast theme. Authored colors are
not automatically transformed.

`contrast_selects_authored_themes_in_a_retained_app` exercises mode, ambient
brightness, missing slots, live restoration and unrelated size updates.

### Catalog events forward the dispatch's write context

Press, selection and value-change setters accept `&mut EventContext` and an
`EventOutcome` result (ADR-0086). Composed controls pass the context they
receive from `InkWell` or the input widget; they do not open a new write
scope per wrapper. Query callbacks keep their return values and receive no
writer. `InkWell`'s keyboard activation is an action bound on its node, which
runs inside the key event's dispatch and receives its context (ADR-0086,
amending ADR-0023), so it opens no write scope of its own. Pointer activation forwards
the gesture's context. Both paths retain pressed-state-before-callback
ordering.

`FloatingActionButton::new().child(child).on_pressed(callback)` uses the same disabled
default and setter shape as the other buttons. An optional generic callback
in the constructor obstructed higher-ranked closure inference and forced
type annotations even for a disabled button. The setter gives the closure
its expected signature directly. **Unasserted:** no test pins this.

`tests/ink_well.rs::pointer_and_keyboard_activation_write_the_owning_signal`
and `tests/checkbox.rs::a_toggle_passes_its_value_and_writer_to_the_callback`
exercise the production dispatch, signal mutation and reader rebuild.

### Checkbox value/tristate is a private mode enum, not independent fields

**Rule:** An `Option<bool>` value paired with a `bool` tristate flag admits an
illegal pair (`tristate == false` with `value == None`). If only a debug assert
guards it, a release build can paint an indeterminate dash while semantics
report unchecked / not mixed — an a11y contradiction. The type has to forbid
the pair.

**Choice:** FLUI stores a private `CheckboxMode::{Binary(bool),
Tristate(Option<bool>)}` and exposes two constructors:

- `Checkbox::new(bool)` — binary on/off; indeterminate is not representable
- `Checkbox::tristate(Option<bool>)` — third (`None`) value always allowed

There is no `.tristate(bool)` builder that could reintroduce the illegal pair.
The semantics state is derived from the mode via `checkbox_state`
(`Tristate(None)` → `Toggled::Mixed`; binary never publishes `Mixed`).

**Alternatives considered:**

- Release `assert!` in `build` alone — still admits the pair
  until first build; forgeable in-module; weaker than the type system.
- Public `CheckboxValue` enum on the API surface — stronger than needed for
  callers; dual constructors already close the cross-crate hole.
- Fallible constructor returning `Result` — worse ergonomics for a widget that
  can encode the invariant at compile time.

**Trade-off:** a single constructor with a `tristate` flag is not offered.
Call sites migrate `new(Some(x))` → `new(x)` and
`new(v).tristate(true)` → `tristate(v)`. The steady-state tap cycle, paint
marks and AccessKit checked/mixed semantics agree for every legal state.

**Replacement coverage:**

- Integration (`tests/checkbox.rs`): `indeterminate_tristate_exports_mixed_semantics`
  (the `None` state exports mixed). The paint mark for each state and a binary
  checkbox never exporting mixed are **Unasserted:** no test pins this.

Same public-widget invariant class as GitHub #1101 (tabs length/index):
caller-violable construction contracts ship in release, preferring
unrepresentable illegal states over `debug_assert!` alone.

### TabController length/index is enforced in release

**Rule:** Debug-only asserts on `initialIndex` / `set_index` bounds and
children↔length agreement are not enough. In release, `TabController` could
store an out-of-range index (listeners rebuild against impossible state) or
`TabBarView` could hide every child when lengths disagreed.

**Choice:**

- Construction (`TabController::new`, `with_previous`,
  `DefaultTabController::initial_index`): release
  `assert_construction_tab_index` — `(length == 0 && index == 0) || index <
  length`. With `length == 0` only `initialIndex == 0` is accepted.
- Mutation (`set_index` / `animate_to`): release `assert_set_index_in_range`
  — `index < length || length == 0`. When
  `length < 2`, the call remains a no-op after the check (including any
  index on a length-0 controller).
- `TabBarView::build` / `TabBar::build`: release-assert
  `tabs|children.len() == controller.length()` (empty `TabBar` requires
  `length == 0`).

Length shrink via `DefaultTabController` still clamps through
`recreate_for_length_change` before constructing the next controller.
`previous_index` may remain out of range after a shrink; only the live
`index` is construction-validated.

A bounded `TabIndex` newtype was considered but deferred: tab count is
dynamic across controller identities, so type-level encoding alone does not
close `set_index(usize)` without also changing the public mutation API.
Release assert matches the AGENTS temporary fallback for caller-violable
`usize` contracts.

**Trade-off / recovery paths:**

| Violation site | Release outcome |
|----------------|-----------------|
| `set_index` / `animate_to` from app or gesture code | Process panic (not under `build_or_recover`) |
| `TabBar` / `TabBarView` length mismatch inside `build` | Caught → framework `ErrorView` |
| Construction `new` / `initial_index` | Process panic at the call site |

Callers must keep controller length and `TabBar`/`TabBarView` lists in sync —
a requirement that is enforced in release, checked in `build`.

**Unasserted:** no test pins this.

### Tab position is derived from one source, never written back

`TabController` keeps two values: the committed `index` and a continuous
`position()`. The position has exactly one source at a time — the controller's
own `AnimatedValue<f64>` when no `TabBarView` is attached, the attached view's
`PageController::page()` while one is — so there is no offset write-back from
the pager and no "index is changing" counter. `animate_to` commits the index at
once and retargets the source (`animate_to_page` for a pager); `set_index`
jumps it. A swipe, a key of the pages or a reveal moves the pager directly, and the index
commits where the pager rests, to the page in sight. The controller does not ask who moved it: at
the end of each frame in which the pager stopped or stands elsewhere it looks whether the pager
scrolls and whether a finger holds it (`ScrollPosition::is_held`), and only a pager at rest
commits. So a jump that stops a running tab animation commits nothing of the page it passed, a
finger that catches the pages holds them (`a_finger_that_catches_the_pages_holds_them`), a view
that left takes its look with it (`unmounting_the_view_mid_drag_keeps_the_index`), and index and
position agree at every rest, which `the_tabs_and_their_pages_are_where_the_model_says` holds for
random steps. A tap on the selected tab brings back pages a finger sent elsewhere
(`TabController::go_to`); `animate_to` and `set_index` of the selected index change nothing, since
an application may repeat them during a drag. The owned value runs on
the `VsyncScope` clock that a `TabBar` or `DefaultTabController` binds, so
reduced motion settles it on the next frame; a drag is direct manipulation and
follows the finger under reduced motion too. A controller has one position
source, so it drives at most one mounted `TabBarView`: a second view on it is
refused at build (an `ErrorView`) and the first keeps the pager. The owned value is taken out of its
cell while it is driven, so a position listener that re-enters the controller
never meets a held borrow; a nested request is applied by the outer drive.

The indicator is one rect painted from the position on a repaint listenable,
without rebuilding the bar. `TabIndicatorAnimation::Linear` interpolates both
edges; `Elastic` eases the right edge by `sin(πt/2)` and the left by
`1 − cos(πt/2)`. Both are functions of the position alone, so the leading edge
leads in either direction of travel and a reversal paints the same rect for the
same position. Right-to-left rows mirror the fractions.

A `TabBarView` swipe is a path, so the view offers "Previous tab" and "Next tab"
(`TabController::step_alternatives`, Ctrl+[ and Ctrl+]) as `Alternative::Companion`
commands, and the `TabBar` on the same controller is their companion: it registers on
the controller's `CompanionLink` in `resolve_controller` and releases the registration
in `dispose`, and each tab is a `SemanticsRole::Tab` node declaring an anchor made once
per controller. The commands perform a private `TabStep` intent that `TabBarView`
answers through `TabController::animate_to`, not `PageIntent`: the tab is selected at once, as a tap
selects it, where the pager's own intent selects it once the page rests. A step past either end is a
disabled action and the bar publishes no node for it
(`the_end_tabs_have_no_step_beyond_them`); unmounting the bar unregisters it
(`unmounting_the_tab_bar_unregisters_it`); a view with no bar is rejected by
`assert_gesture_alternatives` and warns (`tab_bar_view_without_a_tab_bar`); the
passing row is `tab_bar_view_with_its_tab_bar`, all in `gesture_alternatives`.

`a_drag_moves_the_position_and_indicator_but_not_the_index` (full and reduced
motion), `a_released_drag_commits_the_page_it_settles_on`,
`a_jump_during_a_tab_animation_keeps_the_jumped_index`,
`a_second_view_on_one_controller_is_refused`,
`a_tap_on_the_indicator_band_reaches_the_tab`,
`a_tap_without_a_view_animates_the_position_and_settles`,
`the_elastic_indicator_stretches_mid_way_between_tabs`,
`the_indicator_mirrors_in_a_right_to_left_row` and
`reduced_motion_settles_the_owned_position_on_the_first_frame` read the
painted indicator from the recorded display list.

### Page transitions are a per-platform theme map over the widgets-layer hook

The route machinery that lets a page pick up a transition it was not given is
`flui-widgets`' `PageTransitions` hook (ADR-0221); which transition runs is
Material policy and lives here. `ThemeData::page_transitions_theme` maps each
`TargetPlatform` to a `PageTransition`, defaulting to fade-forwards on Android
(450 ms, `EASE_IN_OUT_CUBIC_EMPHASIZED`), the shared parallax slide on iOS and
macOS (500 ms, the one copy in `flui-widgets`, ADR-0221 D4) and zoom elsewhere
(300 ms); shared axis and fade through (300 ms) are opt-in variants, `None`
cuts, and `Custom` takes any `PageTransitionBuilder`. `MaterialApp` installs
the resolved page builder above its navigator, with the dialog's 150 ms fade
in the popup slot, inside an `AnimatedTheme`, so a theme change animates the
colours and reaches routes pushed after it, never one already running.

`tests/page_transitions.rs` (`android_fades_forwards_over_450_ms`, `apple_platforms_slide_over_500_ms`, `desktop_platforms_zoom_over_300_ms`, and their siblings) checks each default and variant at
its duration boundary (still running just before, settled after) and against
its curve at mid-run; `a_material_dialog_fades_in_over_150_ms` pins the
dialog and `page_transitions_theme_defaults_and_equality` the map.

### `OpenContainer` morphs inside its route, not in a separate overlay flight

The container transform is a `PopupRoute` over the page the container sits on,
pushed through that page's `PageHandle`, whose `PageTransitionBuilder` draws
one surface running from the source's rect to the navigator's. It shares only the
flight seat with `Hero` (the anchor, the measurement and the frozen placeholder,
reached through `flui_sdk::widgets::__private`): it has no tag matching and no
divert, so it needs no flight manager. The morph's frame is new, so its origin
is unknown until it has been laid out and measured; until then the morph is
offstage and the source still shows in its seat, so no frame draws the source
shifted by the navigator's offset. The morph measures its frame in a post-frame
callback after the frame it mounts in, and on every later tick; a route that is
already settled when the morph mounts (a zero duration) never ticks, so the
post-frame measurement is what brings it onstage. On that first measurement the source freezes
at its committed size with its child offstage, so neighbours do not move and
the child's state survives; it is released only once the morph has left the tree *and* the route
has completed, so a page dropped while covered keeps the source frozen.
A flight's phase is one `FlightPhase`: underway, with the source in its seat or
frozen and the route's result unwatched, awaited or arrived, then landed for
good. Whether the morph is expected, mounted or has left sits beside it, as an
input the morph reports; `ResultWatch::releases` is the one rule that lands the
flight. With no async driver no result is watched, and the source comes back as
soon as the morph leaves the tree; a result that arrives before the morph ever
mounted lands the flight at once.

The source is measured in the morph frame's coordinates (both mapped through the
render root, so a scale or rotation above the navigator cancels instead of being
applied twice) on every tick of the
route animation, so the exit lands where the source is now. That only holds if
nothing moves the page below during the morph. A `PageRoute` coordinates its
covered transition only with other page routes, so a popup leaves the page
below still: a theme's covered transition (Zoom scales the page below to 1.05)
would otherwise scale the source under the morph.
The result is delivered from a task on the tree's `AsyncDriver` that owns its
own token, so a page the navigator accepted reports its value even after the
container unmounts. The route resolves its result when the pop is accepted, but
the task holds the value until the flight lands (the morph has left the tree and
the source is back), so `on_closed` never runs under the closing transform; the
landing only wakes the task, because it can be reached from the morph's
`dispose`, where user code must not run.

The scenarios in `tests/open_container.rs` (`half_time_rect_is_between_and_the_placeholder_keeps_size`,
`scrolling_between_push_and_pop_moves_the_reverse_end`, `pop_with_a_result_resolves_on_closed`,
and their siblings) read the committed scene:
`half time` (rect strictly between, curve value, placeholder keeps the marker
still; fails with the page below animating), `reverse re-measure` (fails without
the per-tick measurement), `pop result`, `flipped exit`, `fade schedules`,
`reduced motion`, `semantics`, `opens once`, `untappable`, `offset navigator`
(fails with the source frozen and the morph drawn before its frame is measured)
and `router` (fails with a `PageRoute` pushed onto the Router's navigator);
`pop result` also fails with the result delivered under the exit, and
`zero duration` fails with only the tick listener measuring the frame.

### `Radio` publishes the radio role, and a forced merge keeps it over a tile's button

**Rule:** a behavior the platform accessibility contract requires is dropped
only by decision, recorded where a reader will find it.

**Why:** the role is what separates a radio from a checkbox to a screen reader:
the two publish the same toggled state, and only `RadioButton` says the state is
one-of-a-set rather than independent.

**Choice:** `Radio::build` describes its well's node as a `SemanticsRole::RadioButton`
with the toggled state (`Description::new(SemanticsRole::RadioButton).toggled(…)`),
enabled while the well has its tap.

Inside a real `ListTile` the tile's node and the radio's node conflict (each
declares a role, and both declare `enabled`), so they stay **separate** nodes:
the tile exports `Button` and the radio `RadioButton`. A single node for a tile
plus its radio is a *forced* merge: wrapping the `ListTile` in `MergeSemantics`
folds the radio into the tile's node, and `more_specific_role` keeps
`RadioButton` over `Button`. That composition is pinned in `tests/list_tile.rs`;
the precedence itself is flui-semantics' decision, recorded in
[`crates/flui-semantics/ARCHITECTURE.md`](../flui-semantics/ARCHITECTURE.md).

**What is still not wired, named rather than implied.** Platform-conditional
`selected` and `hint` fields are not published: FLUI's semantics surface has no
platform dimension, so this is a deliberate drop of a platform-dependent
behavior, not an oversight.
`focus_node` / `autofocus` keep the crate-wide `InkWell` gap `Checkbox` and
`Switch` already name. A `Radio` takes a screen reader's `Click` through the tap its
`InkWell` registers, and under `MergeSemantics` with a `ListTile` that click is the
radio's, not the tile's, because the merged node announces the radio's selection (ADR-0392,
`merge_semantics_over_a_tile_and_radio_clicks_the_radio` in `tests/list_tile.rs`).

**Replacement coverage:**

- `a_mounted_radio_announces_as_a_radio_button` (`tests/radio.rs`) — the direct
  case.
- `merge_semantics_over_a_tile_and_radio_announces_as_one_radio_button`
  (`tests/list_tile.rs`) — the absorbed case, and the only leg that can fail on
  the precedence: the forced merge meets the tile's `Button` and the radio's
  `RadioButton`, and resolves `RadioButton` because checkable roles rank above `Button`; with
  that order reversed it would resolve `Button`.
  Mounting the radio as the render *root* makes it form its own node,
  so nothing merges and the composition never arises.

### `TextFormField` is a `FormField<String>` over `TextField`, and takes the user's edits from `on_changed`

**Choice:** a `FormField<String>` whose builder returns a `TextField` with the
field's error written into the decoration, and a `reset` that writes
`initialValue` back into the controller. A field error
replaces the decoration's `error_text`, so it reaches `InputDecorator`'s error
line and the error caret colour exactly as a hand-set error does; with no
field error a caller-set `error_text` stays. The user's
edits come from `TextField::on_changed` rather than a controller listener,
because FLUI's controller listeners are `Send + Sync` and cannot reach the
owner-thread field state; the controller is read before the field validates or
saves (`flui_sdk::widgets::__private::TextFormFieldCore`, shared with
`RawTextFormField`; this type supplies only the Material input), so a caller's own controller edit is still validated and
saved but does not count as the user's interaction — see `flui-widgets`'s
[`ARCHITECTURE.md`](../flui-widgets/ARCHITECTURE.md#editabletexton_changed-reports-only-the-users-edits-and-a-text-form-field-reads-its-controller). `initialValue` and `controller` are two constructors
(`new`, `with_initial_value`) rather than an assert.

**Tests** (`tests/text_form_field.rs`):
`validator_error_reaches_the_input_decorator_error_line` (no "Required" is
rendered when the builder does not write the field's error into the
decoration).

### A `Material` surface publishes the theme's body text style

Under a `Theme`, `Material` wraps its child in a `DefaultTextStyle` carrying
`text_theme.body_medium` (empty when the role is unset), so plain `Text` on any
surface, a `Scaffold` body or a `Card` included, reads as body copy rather than
`MaterialApp`'s loud fallback. The surface is the seam, not the `Scaffold` body
slot, because every Material container needs the same answer. Components that
style their own text (`ListTile`, `Dialog`, `SnackBar`, `DataTable`, `SliverDataTable`, `AppBar`,
the buttons) publish a `DefaultTextStyle` inside their surface, and because
`DefaultTextStyle` replaces the enclosing style, theirs wins. The lookup
depends on the `text_theme` slot only. Without a `Theme` nothing is published,
so a bare `Material` stays a pure surface. There is no `text_style` override:
a caller who wants a different default nests its own `DefaultTextStyle` inside
the surface, which has the same effect. The style is not animated, because
`AnimatedTheme` already interpolates `text_theme` each frame and a second
animation would trail the theme. This matches `Material`'s other properties,
which also apply at once.

**Test** (`tests/scaffold.rs`):
`plain_body_text_takes_the_theme_body_style_and_components_keep_theirs` (a
body `Text` paints in `MaterialApp`'s red 48 px fallback without the
publication; a `ListTile` title keeps `body_large`/`on_surface`).

### An app bar's title is one line that grows as far as the bar has room

`AppBar` publishes, over its title, a limit of one line with an ellipsis and a `MediaQuery` whose text
sizing is at most the toolbar's height over the height of the title's line, and never below 1. The bar has a
fixed height, so a title that wraps or grows past it is painted over what is under the bar. For the default bar
and title that is twice the authored size, the growth WCAG 2.2 SC 1.4.4 asks for, where a fixed factor would not
follow a taller bar. A sizing the platform answers size by size is left as it is, since it has no one factor.

**Test** (`tests/app_bar.rs`): `a_title_grows_with_the_text_and_stays_on_one_line_in_the_bar`.

### A control's state colours are one record read at paint

`ButtonStyleButtonCore`'s state and its controller's listener share one `ButtonStyleSource`, the
one allocation the button makes for its painted state: a `flui_painting::PaintSource` (a
`flui_foundation::Hosted` value) whose `PaintRecord` holds the background, the elevation, the shadow color and the
foreground as one
`Cell` record beside a `StyleOwner` (the style tiers with the computed default style inline,
the build fields of the last build as the listener compares them, and the mark of a running
resolve), with the source's listener list in the same allocation. The source is the `Listenable`
the `Material` surface's `RenderPhysicalModel` subscribes to, once for the three values it reads, so the
surface's relay is the subscription's one allocation; the fields `SURFACE_FILL`, `SURFACE_ELEVATION` and
`SURFACE_SHADOW` (`RecordField<0>` to `RecordField<2>` of the record) are read at paint by
`flui_painting`'s own code, so no application code runs at paint, and a commit that changes any
field notifies once. A resolve reads the tiers
under a shared borrow: only `did_update_view` replaces them, and it never runs inside a resolve.
The listener keeps the padding, the sizes and the shape of the last build only when a tier their
resolution consults before the first constant value resolves through a function or a map
(`StyleTiers::layout_varies`), since every change of the tiers is followed by a build that
records again; M3's defaults set them as constants, so a button's source is 128 bytes smaller
(`the_layout_is_kept_only_where_a_consulted_tier_varies`).
After the first hover, a hover and a press allocate nothing on this path, the controller's real
listener and the mounted surface's relay included
(`a_hover_and_press_after_the_first_allocate_nothing`, counted by the lib test binary's
`CountingAllocator` around each state change).
The label's paragraphs and icons take the foreground (`FOREGROUND`, `RecordField<3>`) the same way,
through `DefaultTextStyle::live_color` and one `IconTheme`: the ambient theme with the button's
fields over it (`IconThemeData::merge`), of which `IconButton` sets the size and the symbol effect.
The resolve, its commit and the listener are `src/state_source.rs`'s, generic over the family's
`StateStyle`. `Checkbox`, `Radio` and `Switch` share `src/painted_control.rs`'s
`PaintedControl` over it: the controller seeded with `Selected` and `Disabled`, the source and
the listener, and so does `FloatingActionButton`, whose surface reads the elevation alone from it.
`InputDecorator` keeps its hover in one: its `DecoratedBox` reads the fill and the underline as one
`FillAndBorder`, and its label reads its colour, through a `DefaultTextStyle::merge` of the label's
style over the text style around the field. The text styles, which the build reads, are the
resolution's other half (`PaintedStyle::Composed`), the label's without its colour, so a hover builds
only where a theme varies the hint, the supporting line or more of the label than a plain colour. The
states a field's view gives (`Disabled`, `Focused`, `Error`) are the
style's, and its controller holds `Hovered` alone.
Each gives what it paints (`PaintedStyle`); a selection control's painter reads them from the source and
repaints for it, and a switch's painter for its toggle position too (`SwitchPaint`), the record
holding the colours of both ends. The state reads the theme in `build`, so such a control adds no
element, and `did_update_view` writes the states under `FollowStates::before_build`, so that no
resolver of a painted colour sees the old theme with the new view's states (the well resolves its
overlay in its own listener). A mounted one allocates its source and, in
its painter's subscription, a relay and the gate that silences it; a switch adds its `SwitchPaint`
and the pair of its two subscriptions.
One function resolves every painted and build field of the style against the controller's states
into locals, and only a whole resolve is committed; it runs in the controller's listener and in
`build`, which follows every change of the view or of a dependency. Each holds the source's
`Resolving` mark over the resolve and the commit, so a resolver or a reader of the record that
writes the controller re-enters the listener as `Followed::Busy`, which changes nothing, and the
running resolve reads the controller again: up to `RESOLVE_ROUNDS` resolves, after which the
listener commits nothing and schedules a rebuild. A reader that moves the states during the
listener's commit also schedules one; `build` reads the states again after its commit and
resolves and commits again when they moved, up to `RESOLVE_ROUNDS` commits, and schedules nothing,
since a rebuild asked during a build joins the same drain. A write the controller takes while a
control under it disposes (`WidgetStatesController::is_disposing`, held over the whole of
`InteractiveNode`'s dispose, a cancelled contact included) runs no resolver: the listener returns
`Followed::Deferred` and schedules a rebuild, which a button being removed never runs. A hover or
a press builds nothing beyond `InkWell`'s attach and detach of its painter. The listener schedules a rebuild only when the padding, a size,
the shape, the text style or `Disabled` resolves otherwise than at the last build, when the
states moved as above, or when a resolver panics; it schedules before a panicking reader's panic
resumes. A resolver's panic is contained there, commits nothing, and the rebuild raises it in
`build`, where the build boundary puts the error view in the button's place. `build` records the
build fields only when its commit held no reader's panic, so the next change of the states
rebuilds the button out of its error view. A style or theme change
that leaves the states alone commits in `build` and repaints the surface.
`checkbox_states_at_paint`, `selection_states_at_paint`,
`hovering_and_pressing_a_fab_repaints_without_building`, `hovering_a_field_repaints_without_building`,
`hovering_a_field_in_error_repaints_its_label_without_building` and
`button_states_at_paint` (the hover and press counts, a foreground and a padding that vary by state, a
panicking resolver, a style or theme change, a button removed while pressed),
`a_resolver_that_panics_commits_no_field`, `a_panicking_record_reader_does_not_drop_the_rebuild`,
`a_resolver_that_writes_the_states_commits_the_newest`,
`a_resolver_that_flips_the_states_ends_in_one_rebuild`,
`a_resolve_that_never_settles_commits_nothing_and_rebuilds`,
`a_record_reader_that_writes_the_states_ends_in_one_rebuild`,
`a_record_reader_that_writes_the_states_during_the_build_commits_the_newest` and
`a_build_whose_record_reader_panics_rebuilds_on_the_next_change` pin it.

### A carousel's card covers the item's mask, its content keeps the item's extent

`CarouselView` lays `flui_widgets::Carousel` out with no item spacing and puts each item's content
on an M3 card: a `Material` clipped to its shape and inset by the padding inside the item's
mask, so the 8 dp gap and the rounded corners sit on the part of the item that shows. The card
is placed again from `CarouselItemScope::mask` through its listenable, which notifies on every
scroll and after each layout that moved a mask; the mask
is centred on the item, so it also gives the item's extent, and the content stays laid out at
that extent behind the card, offset by the mask's start, without reflowing. A card is a button
(an `InkWell` whose node describes a button) only with `on_tap`. The snap is
`KeylineSnap::for_layout` unless the view sets one: one item per swipe for every layout whose
items rest whole, none for an uncontained one, as Compose's carousels default.
`carousel_view::cards_cover_the_shown_part_of_each_item`,
`carousel_view::every_layout_implies_its_snap` and
`carousel_view::the_implied_snap_settles_a_release_and_none_scrolls_freely` pin it.

### Animated icons are generated constants with their frames beside them

`AnimatedIcons` holds the fourteen Material pairs as `AnimatedIconData` constants in
`src/animated_icons/data/`, generated from the SVG key frames in `assets/animated_icons/` by
the test `animated_icon_data::material_icon_constants_match_their_frames`, which fails when
the constants and the frames disagree and writes the constants under `FLUI_BLESS=1`, so
neither is edited by hand. Those frames come from Flutter's generated data (BSD-3-Clause) at
the revision the folder's `README.md` names, written by the same test when `FLUI_FLUTTER_DIR`
names a Flutter checkout; the license sits beside them and the folder is left out of the
published crate, which ships only the constants. Flutter's format is not copied: the constants
are FLUI's key-frame format, and an icon that is not Flutter's comes in as SVG key frames.

**Test** (`tests/animated_icons.rs`): `every_icon_draws_inside_its_box` (every pair passes its
check, draws inside its box at 0, ½ and 1, and exactly the four direction icons mirror).

---

## Thread safety

No locks. Material widgets are built and mutated on the UI runtime thread;
shared interaction state uses `WidgetStatesController` / `Rc` callbacks as
elsewhere in the widget layer.

---

## Behaviour contracts

### NavigationBar configuration bounds hold in every profile

`NavigationBar` requires at least two destinations and a selected index within
that immutable list. Construction and the selection setter reject violations
in release as well as debug; no bar can publish a selection outside its own
list. These programmer-error contracts are enforced where
the configuration is constructed. There is no mutable controller or externally
replaceable list on this widget, so adding a public count/index type would add
a conversion without removing another source of count disagreement.

`tests/navigation_bar.rs` includes
`an_empty_destination_list_is_rejected`, `a_single_destination_is_rejected`,
`an_index_at_the_destination_count_is_rejected` and
`an_unrepresentable_destination_index_is_rejected`; pointer delivery and disabled
destinations remain covered in that family.

### SnackBarAction claims activation before invoking application code

The one-shot claim belongs to the retained action state. Its installed
callback claims the shared `Cell` at event time, so two complete pointer
contacts before a rebuild cannot execute the action twice. It schedules the
disabled configuration before invoking application code. A callback panic
propagates with the action still claimed; dismissal follows only a successful
callback. A newly mounted action starts with a fresh claim.

In `tests/snack_bar.rs`,
`action_press_closes_the_snack_bar_and_is_single_fire`
and `action_callback_panic_disables_the_button_and_fresh_action_progresses`
exercise consecutive contacts before a frame, successful dismissal, disabled
button semantics after an ordinary callback panic, and fresh-action input.
The pointer recovery row observes the resulting disabled button; it does not
isolate scheduling order because `InkWell` also schedules pressed-state
updates before invoking the action.

### The focus follows the end a drawer goes to

`DrawerFocus` holds the scope of the panel. It takes the focus as the drawer starts to open and gives
it back as it starts to close, so a panel that slides out is no stop of Tab. A drag that crosses the
middle reports the open state and leaves the focus, which moves with the release, or with an
application that closes the drawer the drag brought to its edge: a move builds
nothing (`drawer_slides_without_rebuilding_per_frame`,
`an_open_drawer_has_the_focus_until_it_closes`).

### Drawer release uses admitted gesture policy

Panel translation and scrim opacity consume the controller through
`SlideTransition` and `FadeTransition`. Value ticks update retained render
layers; only status changes request a controller rebuild to mount or remove
the open surface. `drawer_slides_without_rebuilding_per_frame` dispatches a
real edge drag, observes movement and effective scrim alpha in the committed
scene, and checks the frame build report on opening and closing frames for
both edges. Its frames do not dirty the logical root. It also checks panel
tap delivery and scrim dismissal.

One gesture owner survives the edge strip opening into the panel. It changes
only its child and hit extent, preserving the captured contact through rendered
frames. `a_drawer_release_keeps_finger_speed` pumps between moves and measures
painted position and release speed on both sides, including a viewport narrower
than the authored panel. The common `fling_across` admission converts velocity
using that extent (ADR-0188).

Both the closed edge strip and open panel settle from the admitted signed
horizontal component of `DragEndDetails::fling_velocity()` (ADR-0172), before
normalizing by the actual panel width. The drawer's authored fling threshold
and position-based settling remain independent of the contact's minimum and
maximum. `drawer_settling_uses_the_captured_fling_profile` and
`open_drawer_settling_uses_the_captured_fling_profile` observe settled panel
geometry, retained active policy and fresh-contact recovery.

### Drawer cancellation settles without release momentum

Drawer edge and panel consumers use measured velocity only for
`GestureEndReason::Completed`. For `Cancelled` they settle with zero velocity,
choosing the resting endpoint from the current position, as the panel's
preacceptance cancellation already does. Cancellation cannot turn a short
fast movement into a fling toward the opposite endpoint.

In `tests/drawer.rs`,
`cancelled_fast_edge_drag_settles_closed_below_halfway`
and `cancelled_fast_panel_drag_settles_open_above_halfway` dispatch pointer
cancellation, tick the settle animation and check both the public handle and
the mounted scrim, then complete a fresh gesture to the opposite endpoint.
The existing
`a_fast_release_below_halfway_flings_the_drawer_open_rather_than_snapping_shut`
row preserves the ordinary-release velocity contract.

### Data-table checkbox spacing consumes the resolved theme cascade

The presence of a custom checkbox margin is resolved together with its value:
the widget override wins over the theme, and either tier gives the first data
column its full horizontal padding. Only the absence of both tiers selects
the default half-padding beside the checkbox. Heading and data cells consume
the same resolved choice.

In `tests/data_table.rs`,
`themed_checkbox_margin_matches_the_same_widget_margin` and
`checkbox_margin_override_beats_the_theme_without_changing_default_spacing`
compare actual mounted heading/data text insets and checkbox-column widths;
they retain widget precedence and the unchanged default-spacing control.


### Tab-bar height follows actual tab overrides

A nonempty secondary tab bar allocates the largest requested content height
plus its indicator band. The default tab height is the empty-bar fallback,
not a lower bound on explicit smaller overrides. Preferred size and the
mounted layout consume the same calculation. Mixed default/override tabs and
larger overrides keep their existing maximum-height behavior.

In `tests/tabs.rs`,
`small_tab_height_overrides_determine_the_mounted_bar_height` and
`mixed_and_empty_tab_bars_keep_their_content_height_rules` observe preferred
size and actual loose-parent layout, with bottom indicator-band coordinates.


### Completion failure does not strand the accepted snack-bar queue

After a dismissed entry is popped, the cancellation of its display timer, its
completion, the next entrance and scaffold rebuild delivery are independent
attempts under one `FirstPanic`. The earliest caught failure propagates after
the drain's advancing guard is released; a later payload is discarded.
Scaffold rebuild handles are snapshotted before host callbacks, so those
callbacks cannot run under the registration RefCell borrow. The completed
entry and each delivered handle are destroyed one at a time under the same
containment, so after a caught failure a panicking destructor is discarded
behind the first one (ADR-0281 §3).

This does not contain a callback body's panic competing with its consumed
`FnOnce` captures' destruction before control returns: that destructor runs
during the callback's unwind and aborts, as in std (ADR-0281 §1).

In `tests/snack_bar.rs`,
`a_completion_panic_still_advances_the_accepted_snack_bar_queue` observes the
original ordinary completion panic, the next accepted bar's mounted entrance
and eventual Timeout on virtual frames, then a fresh show/remove operation.

The private `a_panicking_completion_does_not_lock_future_queue_operations`
family separately injects completion, entrance-listener and scaffold-delivery
failures, individually and in chronological competition. Lifecycle-acquired
rebuild probes have distinct mounted owner inboxes so each fanout wake is
observable. Their private map registration is a delivery fault seam, not
supported cross-UI runtime Messenger topology. Rows check the first failure, every
eligible delivery, actual subsequent rebuilds and accepted queue progress.


### Drawer drag extent follows its constrained declared panel width

The standard Drawer enforces its configured width under finite loose Align
constraints. DrawerController uses an existing LayoutBuilder to cap its drag
and velocity divisor by the incoming maximum width; the tight slot minimum
must not expand a smaller declared panel. Before layout its configured extent
remains the fallback. Generic custom children must declare matching panel_width;
this is not a descendant-size measurement API. A collapsed or unusable extent
ignores movement and settles by position without dividing velocity by it.

The existing drawer family rows
`narrow_start_drawer_cancel_uses_its_actual_panel_extent` and
`narrow_end_drawer_cancel_uses_its_actual_panel_extent` use real cancelled
contacts to cross half of a 100-pixel mounted panel, then reverse-close and
reopen it. Actual material geometry pins the constrained panel width.
`smaller_configured_drawer_keeps_its_declared_panel_extent` and
`ordinary_drawer_keeps_its_configured_extent_in_a_wider_viewport` preserve
50-in-100 and 304-in-400 behavior.
`retained_drawer_recomputes_its_extent_after_a_collapsed_resize` keeps a contact
across a zero-width resize, then uses the retained handle and a new contact
after resizing to 100 pixels.

### A drawer threshold changes scaffold structure only when two slots reorder

Drawer callbacks commit the handle's opened state and forward the application
callback independently of rebuilding Scaffold. The handle holds one
`DrawerSlot` per side: absent, closed or open. Scaffold's build moves a slot
to absent when the drawer is not configured, which drops its open state, so a
drawer configured again starts closed; a report that reaches an absent slot is
dropped. The controller reports through three paths (`open`/`close`, a fling,
a drag crossing halfway), and each records the state it reported; a drag
reports a crossing only when it differs from that record, so a drawer opened by
its handle reports closed the moment a drag carries it past halfway, and never
reports open twice on the way. `a_drawer_removed_while_open_comes_back_closed`
fails with the open state kept beside a separate "configured" flag, and
`dragging_an_opened_drawer_past_halfway_reports_it_closed` with a record only
the drag path writes. Its child order depends only
on the end drawer's opened state when both drawer slots exist. Only a change
to that ordering schedules a scaffold rebuild; a single drawer crossing its
halfway threshold updates render-owned slide and scrim geometry directly.
DrawerController's status subscription still mounts and removes its panel.

`drawer_slides_without_rebuilding_per_frame` observes captured pointer moves
and virtual settling frames through the mounted tree. It asserts no builds
for single-drawer movement across halfway, sixteen pixels of panel movement
per input sample and matching scrim opacity, followed by panel and scrim taps.
`incoming_end_drawer_scrim_covers_the_outgoing_start_panel` keeps the old
panel visibly covering a tested point while the new drawer enters. Its tap
must reach the incoming scrim and close that drawer, without reaching the
outgoing panel's callback. Disabling the ordering update makes that callback
receive the tap instead.

### Progress indicators share one value policy, one gap and one reduced-motion rule

`LinearProgressIndicator`, `CircularProgressIndicator`, `LinearWavyProgressIndicator` and
`CircularWavyProgressIndicator` resolve a determinate value through one policy: clamped into
`[0, 1]`, a non-finite value keeping the last finite one (0 before the first), so the drawn
bar or arc and the announced percentage are always finite. Each leaves a 4 dp gap between the
active indicator and its track, never wider than the active part itself; a linear track ends
in a 4 dp stop dot, drawn only while there is track at the end to mark. The circular gap is
widened by a stroke because its round caps reach half a stroke past each end; the circular
indicator has no stop, since its track closes on the active arc. An indeterminate circular
indicator is `flui-widgets`' `ActivityIndicator` in the primary color, and the circular wavy
one samples the same `ActivityArc` motion, so there is one copy of that motion. The arc and the two bars
of the linear indicator are lines lit in parts (`LitLine`, ADR-0606): the raster side draws them while the
UI thread is busy, with no frame of the tree. The wavy indicators are painted anew each frame.

A wave travels one wavelength a second and its amplitude eases to zero over 500 ms at or below
10 % and at or above 95 %. Under reduced motion it lies flat and still; an indeterminate
indicator of any kind draws a still frame that reads as activity, never as a percentage; a
determinate value jumps. `MaterialApp` installs the circular indicator as the refresh
indicator style (ADR-0235).

`LoadingIndicator` and `ContainedLoadingIndicator` take the same value policy and the same
progress-bar semantics. Indeterminate, they morph through seven `material_shapes` in a fixed
order, a new morph every 650 ms on a spring (damping ratio 0.6, stiffness 200) that adds a
quarter turn, over a steady turn every 4666 ms. The morph cycle runs 28 morphs, four rounds of
the shapes, so the quarter turns add up to whole revolutions and the shape does not jump when
the cycle repeats. Every shape is scaled by one factor, from the farthest point of any of them,
so that no shape turned any way leaves the 38 dp square. Determinate, the circle morphs into
the soft burst. Under reduced motion, a disabled ticker or without a ticking scope an
indeterminate one shows the soft burst standing still and releases its controllers.
`ThemeData::style` chooses between the Material 3 baseline and Expressive in one place;
`MaterialApp`'s refresh indicator style shows `LoadingIndicator` for `MaterialStyle::Expressive`
and `CircularProgressIndicator` otherwise.

`tests/progress_variants.rs` pins each rule: `linear_gap_and_stop`, `circular determinate
arcs` (including the jump under reduced motion), `determinate values stay finite`, `circular
indeterminate is the activity arc`, `waves rise, lie flat and travel`, `wave amplitude eases
in`, `material app refresh shows the circular indicator`, `loading indicator morphs on a
spring`, `loading indicator stands still`, `loading indicator follows its value`, `contained
loading indicator has its container` and `expressive material app refresh shows the loading
indicator`.
