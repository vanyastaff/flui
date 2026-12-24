# ADR-0514: A window's frame starts as late before its refresh as the window's frames allow

- **Status:** Accepted (2026-12-24)
- **Date:** 2026-12-24
- **Revised:** 2026-12-24: §11 says when a frame starts on Wayland, which was at the compositor's callback, and §12 when on
  macOS, which was in AppKit's next display pass; §1 names the frames shown for several refreshes (ADR-0518)
- **Supersedes:** [ADR-0508](ADR-0508-a-windows-frame-starts-one-refresh-ahead-and-a-refresh-earlier-only-while-its-frames-need-it.md)
  whole (a frame starts as the chain runs empty, or a refresh before that while the window's frames were seen
  to miss one; its §7 is §8 here), and with it what ADR-0508 superseded:
  [ADR-0495](ADR-0495-a-desktop-host-starts-a-windows-frame-once-its-swap-chain-has-room.md) §2 only, for what a
  frame waits for (fewer presents in the chain than it holds, or the compositor's callback) and when a tick is drawn
  beside it, and
  [ADR-0347](ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md)
  decision 4 only, for what `FrameLatency::Balanced` holds (two frames in flight), and decision 1 only, for the two times of
  a request where the host chose when its frame starts (the platform's last refresh, and the next where it names one)
- **Related:** [ADR-0495](ADR-0495-a-desktop-host-starts-a-windows-frame-once-its-swap-chain-has-room.md)
  §1 and §4 (the count of the chain and the grace, which stay),
  [ADR-0356](ADR-0356-a-surface-its-compositor-paces-presents-without-waiting-on-the-compositor.md) (the callback says
  that there is room, which stays),
  [ADR-0388](ADR-0388-a-slot-frames-gpu-time-is-read-from-two-timestamp-passes.md) (the GPU's time of a frame),
  [ADR-0439](ADR-0439-a-motion-track-is-a-pure-function-of-time-in-the-scene-that-the-raster-side-samples-on-a-cadence-and-the-hit-test-reads-at-the-events-time.md)
  §3 (the renderer's own frames)
- **Sources:** Chromium 83.0.4103.1, [`cc/metrics/compositor_timing_history.cc`](https://chromium.googlesource.com/chromium/src/+/refs/tags/83.0.4103.1/cc/metrics/compositor_timing_history.cc);
  Mutter, [Dynamic frame clock dispatch max render time for reduced input latency](https://gitlab.gnome.org/GNOME/mutter/-/merge_requests/1762);
  KWin, [Fixing KWin's performance on old hardware](https://planet.kde.org/xavers-blog-2024-06-24-fixing-kwins-performance-on-old-hardware);
  Microsoft, [Reduce latency with DXGI 1.3 swap chains](https://learn.microsoft.com/en-us/windows/uwp/gaming/reduce-latency-with-dxgi-1-3-swap-chains);
  Wayland, [`wp_presentation`](https://wayland.app/protocols/presentation-time);
  sway, [`max_render_time` of an output](https://man.archlinux.org/man/sway-output.5)

## Context and problem statement

A frame shows the input that was read as it started. One that starts as the display took the frame before it
(ADR-0508) shows input a whole refresh old, though its own work takes 3 ms of 16.7. One that takes 12 ms of a 10 ms
refresh, part on the CPU and part on the GPU, missed a refresh first and then ran two refreshes ahead, with input of
that age, though it needs little more than one.

Chromium's compositor, Mutter and KWin start their frames late: each guesses how long the next one takes from
those before it and starts it that long before the refresh. Mutter's authors measured some 10 ms less at the median
for most applications. The UI frameworks FLUI is compared with start a frame at the refresh, or a full queue ahead.

How long before its refresh does a window's frame start, when nobody knows how long it will take?

## Decision drivers

- A pointer, a pen and a scroll are seen as late as the frame that follows them starts early.
- A refresh without a new frame is seen too, and is worth more than the milliseconds that risk it.
- The answer is the window's and the moment's, without a word from the application.
- A guess is only as good as what is known: some devices time nothing, some drivers report no refresh, and a wait
  ends late by the system's timer.

## Considered options

1. The lead that costs least, by the times of the frames before.
2. By the chain alone: a frame starts as it runs empty, and a refresh sooner while frames miss (ADR-0508).
3. A percentile or the longest of the last frames, and a margin.
4. `FrameLatency::Low` by default, or two presents always.

## Decision

Chosen option: 1, because it is the only one that says what a late frame is worth, so that nothing in it is a margin
somebody liked, and one rule then serves a frame of 1 ms, one of 25 and two windows on one thread.

§1. **A frame is for the refresh after the ones its window's chain is full of, and starts its lead before that.** Over
an empty chain that is the next refresh, over one present the second. The lead goes up to two refreshes, where a chain
of two is full and a frame starts as soon as there is room, as before. Every other rule of ADR-0495 stands: a frame
without room waits, the grace ends each wait, and the windows that wait for nothing wait for nothing. Where the machine
saves energy and a fast display shows each frame for several refreshes, the refresh a frame is for, and the time a lead
is measured in, are those of
[ADR-0518](ADR-0518-on-a-machine-that-saves-energy-a-frame-is-shown-for-several-refreshes-and-the-host-tells-their-interval.md)
§2.

§2. **The lead costs least by the window's own frames.** A frame seen a refresh sooner is weighed against a refresh that
shows no new one at one rate: 128 of the first are worth one of the second. A lead costs its own length, and 128 for
each refresh that the frames which take longer miss, by their share: one, or two where a frame takes a refresh more than
its lead and a longer one had it in time. `Needs` keeps how many of the window's frames took each 32nd of a refresh, the weight of each halved once 256
more were drawn, and takes the least of that sum.

- So a long frame is made room for where it comes more than once in some 128 for each refresh it takes from the lead, and
  costs its own refresh where it is rarer. Light frames beside it stay late, or not, by what that comes to.
- A frame may take a little longer than any before it, so the steps right above those seen have a share of their weight.
- Another period starts the measure over: the frames are as long, and a refresh is not.

§3. **A frame takes from the moment it could start until the GPU is done with it.** It could start at its lead before
the refresh, or as it was asked for or its chain got room for it where that is later. So the time it waited for another
window's frame on the same thread is its own, a pointer that moves late in a refresh makes no frame long, and neither
does a wait for room, which no longer lead would shorten. The renderer tells the end: the
present names the frame by its stamp, and the device's timestamps come two frames later
(`SurfaceTarget::frame_gpu_time_notify`, from the times of ADR-0388). A GPU takes its frames one after another, so
one starts there no sooner than the one before it ended. A frame the device did not time ends as it is presented.

§4. **What no clock tells is learned from the frames that were late.** The compositor's own work before a refresh, a
GPU without timestamps and a timer that ends late are in no measure. A frame that had its whole lead, fitted it and was
seen a refresh after it was due all the same has the lead made longer (`Unseen`). It was late where it is still in the
chain then, or where the chain let go of it at a later refresh, which is all that a chain of one present says. That is
judged as the next frame starts, since the time of a short frame is told before the refresh that it then misses. When the
chain did so is the server's word on X11, and on Win32 the moment a thread woke that slept for the chain's signal; one
that was busy meanwhile finds the present gone and learns nothing from it.

**The two frames after a late one start as soon as there is room**, as many as fill the chain. What made one late may make
the next one so, and over a chain of one a frame that waits for its time takes a refresh more each time. So a window
loses what it does over a full chain where no lead helps, and little more while it finds that out: a need of more than two
refreshes, a chain that nothing leaves, a display slower than its period says. One of the two that is in time says nothing
of its lead, and one that is late says that its lead is too short. Neither says how long a frame takes, since both waited
on the GPU for the late one.

How far the lead is short, a late frame does not say, and it may be late whatever its lead: a compositor misses a refresh of
its own now and then. So the steps that a lead has more than §2 gives are compared by what became of the frames with each
number of them, and those are taken that cost least at the rate of §2: their own length, and 128 for the share of frames
that were late with them.

- Two numbers of steps whose shares chance may set apart, by one deviation, are one, and the smaller is taken for both. So
  steps that help nothing are not kept, and a need that is there beside the compositor's own misses is met: the frames with
  fewer steps were late more often than those with enough.
- A late frame has them compared, with one number that no frame had yet in the comparison as if none were late with it: one
  step at first, then twice as many as before, 16 more at most. That goes on for as long as it may cost less than the best
  one known: the rarer frames are late, the sooner it ends, and where one in 20 is, only with the longest lead.
- Fewer steps are tried after 128 frames with the same number at the soonest: one fewer, then two and so on. A frame that
  is late with them brings back the best number known. The next try waits twice as long then, up to 8192 frames, and leaves
  half as many out, or all of them where one was one too many: a need that ended is found so.
- Of the frames with one number of steps some thousand count, the older ones for half: a need that comes after minutes
  without one is met within a dozen late frames. What became of other numbers of steps is dropped after 8192 frames, and
  sooner the more of them are late, since there is more to win then where it is wrong.

§5. **When a refresh begins is the word of the window's own chain**: DXGI's frame statistics on Win32, the last present
the server took on X11, or else the moment the chain let go of a present while a frame waited. From one that was told the
refreshes are counted for a quarter of a second, since the error of the period adds up. Around the edge of a refresh the
count and the chain may differ by one, either word a little late, and the chain is then read as the count says. Without a
period of the display, and without a word of a refresh and nothing in the chain, a frame starts at once.

§6. **The first frame after a rest starts at once**, since nothing newer is known to come. The machine slowed down
meanwhile, so its time is kept apart from those that follow, as the longest of the last such ones, a step less at each frame
since. Where the renderer drew an animation alone in between, what the chain holds is the animation's. The frame then starts
in time for the refresh after those presents, by the time that the last first ones took and two steps more, or by the
window's own lead where that is longer, a whole refresh until one is known: it allows for what no clock tells (§4). It never
starts later than it was planned to while the chain grew. The refresh that it is told to be for, which the renderer's own
ticks wait for (§7), is the one that the time of the first ones alone gives. The window's lead in its place would name one
too late for a window that never drew many frames in a row, and the animation would stand for a refresh.

§7. **The renderer's own frames share the chain.** On a raster thread an animation the renderer draws by itself has a
tick at each refresh that the window has no frame for (ADR-0439 §3), and a frame of the window shows what a tick would.
`CountedRoom::tick_has_room` refuses one, and on X11 `WindowPresents::tick_has_room`:

- while a frame is on its way, waits for room or its time, or is drawn and not late yet;
- while the window's last frame, presented, is still in the chain, for an eighth of a refresh past the interval after its
  start: the next frame may still be asked for, and the word that the display took the last one may be late;
- never for longer than two intervals after the window's thread asked last: it is busy then, and the ticks go on.

A frame that is seen later than at the next refresh, whether it is drawn for that long or waits for its time, leaves the
one before its own to a tick, where the chain has room for both. A tick refused is asked for again each quarter of the
refresh, since a window often asks for one more frame after its last with nothing to draw, and the refresh is the tick's
once that ended.

§8. **`FrameLatency` says how many presents the chain may hold, not how many it does.** `Balanced` is at most two, `Low`
always one. No API of the application's changes, and `flui_native::owner::frame_lead::FrameLead` holds the rule for both
hosts, `owner::frame_times::FrameTimes` its measure. iOS, Android and the Web ask for a frame in the display's own pass:
they start their frames a refresh ahead, as before.

§9. **What moves in a frame moves on as the display does.** A frame that starts late starts at another moment of its
refresh each time: its timer ended later, or another window's frame ran first. Animations that took that moment for their
time would move on by it. So the request of a frame (ADR-0347 decision 1) names the refresh it is for as its
`target_present`, and as its `vsync` one so many refreshes before that as for the frames since the last rest: one, or two
once a lead was longer than a refresh. That is a time already past as the frame starts, as decision 2 there has it. The
tracks that the raster side draws show the same time (ADR-0439 §3), whichever side of a refresh it gets to them. In the model
below, with timers up to a millisecond late, 65 of 100 frames would move on by another time than the display did at the time
of their start, 3 at that of the last refresh (45 where a frame takes just about one), and by this rule only one that
comes after a lost refresh.

§10. **A wait that cannot end in time is not begun.** The main loop of a Win32 thread waits on a timer of high resolution.
Another loop on it (a menu, a drag, a message box) waits in ticks of the system clock, up to 16 ms each, so a frame there
starts as soon as its chain is empty, or has room where the lead is longer than a refresh. A present that the display does
not take, as that of a covered window, holds a frame with room back for two and a half refreshes.

§11. **On Wayland a frame is for the refresh after the one that shows the last commit, and is due as the compositor takes
what that refresh shows.** A compositor takes the newest commit of each window some time before a refresh, draws them all
and answers the commit's frame callback; a commit made after that waits for the refresh after. So the callback says that
there is room (ADR-0356), not that a frame has to start. `wp_presentation` says when each commit was seen, and so how long
before that it was taken: Mutter and KWin take one as late as they may themselves, and wlroots at the refresh before unless
it is told otherwise.

- `Commits` keeps the longest of late, a sixteenth less at each commit, since a callback read late makes it look short, and
  the lead of §1 starts there and not at the refresh.
- The last commit is seen at a time that is known, not one of a count of presents: a chain of one, whose next frame may
  start before that. Until `wp_presentation` told of it, that is the callback and what the compositor needs. A busy thread
  reads the callback late and none reads it early, so up to three quarters of a refresh past one are put down to that.
- A commit that replaces one not taken yet would never be seen, so no frame starts before the callback, nor while the
  renderer still has the last frame, for the grace of ADR-0495 at most. No tick is drawn beside a frame of the window
  that the compositor would take for that frame's refresh.
- sway with a `max_render_time` answers the callbacks as a refresh begins and takes the commits so long before the next. It
  tells only the first of the two, so a frame there is made ready for the start of the refresh, as without the option.
- A compositor that does not offer `wp_presentation`, or tells of a variable rate, gets its frames at the callback.

§12. **On macOS a frame is done a whole refresh before the one that shows it**, since the window server composes for that
long. On macOS 27.3 with an external display of 100 Hz (M1, the screen mirrored, two runs, 58 frames for each time), a frame
sent 0.6 to 8.8 ms before a refresh was shown at the one after it, and one sent 10.6 to 18.8 ms before was in time. So the
lead is what §1 gives and the display's period before that, where a Wayland compositor's part is learned.

- The window's Metal layer is its chain, and Metal says when it showed a present, or skipped it: that time is the refresh
  of §5. The layer has room again a refresh sooner, as the server takes the present and gives back the drawable of the one
  before it, and nothing tells of that. So the refreshes are counted, and a present is taken at the first one with its frame
  done on the GPU. A window whose room came with the word alone would show a new frame at every second refresh under
  `Low`, which lets one present wait.
- The server may need two refreshes. In 6 of 11 runs of a window with light frames on that Mac, one whose drawable was taken
  16 to 19 ms before a refresh was late from about the 18th frame to the 1000th, and one 21 ms before was in time; the
  drawables came back as before. Nothing tells of that. A lead that learned it from late frames lost 17 refreshes in each of
  three such runs, and in the tests' model every third under `Low`. So `ServerDepth` reads it from the presents shown: held
  for less than two refreshes since its frame was done, a present was taken one before it was seen; held for longer with the
  refresh before free, two. When a frame was done is known by how long the last eight took on the GPU, and each answer holds
  for all of them. Two of 64 presents have to say the latter with none between that says the former, as one is late where the
  server was busy. A window that shows a frame at every second refresh alone tells nothing: its frames are long, or the
  display runs slower than it says.
- Less is tried after 512 presents, and after twice as many each time that costs a refresh or two, 8192 at most. The frames on
  their way as the count changes teach the lead nothing, and it starts over with another display or rate. With it ten more
  runs of 1000 frames lost 0 to 2 refreshes after the 60th: eight at 12.8 to 13.4 ms from a frame's start to its refresh, and
  the two over a server that needed two refreshes at 22.8. Frames started at once, as before, took 38 to 48.
- A present that is not shown after that is still in the layer, as in a window that another covers, and no frame starts over
  it: `nextDrawable` would hold the main thread for up to a second.
- The layer always has three drawables, whatever the renderer's `FrameLatency`, which the count above keeps to. Over two,
  one frame started for a present that the server did not take after all would wait in `nextDrawable`. One whose frames
  start a refresh or more before the server takes them still may, once, as the window is covered, and so may any frame
  where the server needs two refreshes: the word of the last one comes too late to hold it back.
- Frames that followed one another in AppKit's display passes were seen 29 ms after they were asked for there, or 38.5 by
  how the queue began. One sent as late as it could be was seen after 10.9.
- The wait ends by a strict timer of the main queue, which was 0.06 ms late there. `dispatch_after` was 1.3.
- The frame runs in the display pass it asks AppKit for, a moment later, and keeps its refresh until then though its room
  was counted for less. A display pass that AppKit wants for itself, one of an edge being dragged among them, draws at once.

### What that comes to

In the model of the tests, a display and a chain of two over 4000 refreshes, with each frame up to a tenth longer or
shorter than named and now and then three tenths, the timer up to 0.1 ms late:

| Frames | Refresh | Age of what is seen, in refreshes | The same over a full chain | Refreshes lost |
|---|---|---|---|---|
| 3 ms | 16.7 ms | 0.30 | 1.99 | none |
| 3 ms | 10 ms | 0.43 | 1.98 | none |
| 3 ms | 4.2 ms | 0.90 | 1.96 | none |
| 8.8 ms | 10 ms | 1.09 | 1.98 | none |
| 3 ms, then 9 ms on the GPU | 10 ms | 1.53 | 1.98 | none |
| 3 ms, one in 100 of 14 ms | 10 ms | 1.57 | 1.98 | none |
| 3 ms, one in 1000 of 14 ms | 10 ms | 0.49 | 1.98 | 2 in 1000 |
| 3 ms, no timestamps | 10 ms | 0.37 | 1.98 | 2 in 1000 |
| 3 ms, then 9 ms on the GPU, no timestamps | 10 ms | 1.69, and 1.59 once that is learned | 1.98 | 2 in 1000, then none |
| 3 ms, for a compositor that takes one in 50 of them 5 ms before the refresh | 10 ms | 0.83 | 1.98 | 2 in 1000 |
| 3 ms, for one that takes each 1 ms before the refresh | 10 ms | 0.48 | 1.98 | 1 in 1000 |
| 3 ms, for one that takes each 12 ms before the refresh | 10 ms | 1.62 | 1.98 | 1 in 1000 |
| 3 ms, for one that misses one refresh in 50 | 10 ms | 0.61 | 2.02 | 18 in 1000, as over a full chain |
| 3 ms, for one that takes each 1 ms before the refresh, and misses one in 50 | 10 ms | 0.62 | 2.02 | the same |
| those that take longer than two refreshes | any | as over a full chain | | as over a full chain |

Over a chain of one (`Low`) the light frames of the table are as old as over two, in place of 0.98 of a refresh. A frame
of 8.8 ms is 0.99 old there, since there is no room for it before the last one is seen, and loses the 13 refreshes of
1000 that such a chain loses without a lead.

Under ADR-0508 a frame that fits a refresh is one refresh old, and one that does not is two.

Behind a compositor, by how long before a refresh it takes what that shows:

| Frames | Refresh | Taken before | Age, in refreshes | At the callback | Refreshes lost |
|---|---|---|---|---|---|
| 3 ms | 16.7 ms | 2 ms | 0.40 | 1.11 | none |
| 3 ms | 10 ms | 2 ms | 0.62 | 1.18 | none |
| 3 ms | 10 ms | 10 ms | 1.24 | 1.96 | none |

### Consequences

- Good, because what a scrolled or animated window shows is as old as its frames are long: a third of a refresh for a
  light one, in place of a whole one.
- Good, because a window whose frames overlap needs no try that fails now and then: its lead is a refresh and a half
  where that is enough.
- Good, because two windows on one thread learn what the other costs them as part of their own time.
- Bad, because a frame longer than those before it loses a refresh that a full chain hides. The rate of §2 is a
  judgement, and a constant of one type.
- Bad, because the time of a frame is learned from the frames: the first ones after a change of page may be late, for a
  frame or two.
- Bad, because the rule is as good as the period the system names. A display of a variable rate reports the shortest of its
  periods: while it runs slower each frame looks late, and starts as soon as there is room, as over a full chain.
- Neutral, because a click or a key press after a rest finds the chain empty and starts its frame at once either way.

### Confirmation

- `owner::frame_lead::tests`, a model of windows, a display and a chain: `a_frame_starts_as_late_as_it_may` over the
  lengths and rates of the table, `long_frames_now_and_then_cost_little`, `what_is_not_known_well_costs_few_refreshes`
  (refreshes told off by a millisecond and a half or not at all, a late timer, a late word of the chain, no timestamps, a
  chain of one),
  `windows_that_share_a_thread_keep_the_pace_of_full_chains` over 100 pairs of lengths,
  `a_frame_shows_a_pointers_newest_place`, `a_frame_is_measured_from_when_it_could_start`,
  `a_frame_after_a_rest_starts_at_once`, `a_frame_after_a_rest_waits_for_what_the_renderer_drew`,
  `a_frame_after_a_rest_allows_for_what_no_clock_tells`, `a_frame_of_a_window_just_awake_starts_as_the_first_one_tells`,
  `a_present_nobody_takes_holds_no_frame_back`, `a_busy_thread_makes_no_frame_late` (stalls of 14 and 25 ms),
  `a_present_of_the_renderers_own_makes_no_frame_late`, `a_frame_that_is_not_measured_teaches_nothing`,
  `a_frame_is_late_whenever_its_time_is_told`, `a_frame_late_for_another_refresh_teaches_nothing`,
  `a_longer_lead_has_to_help`, `what_no_lead_helped_is_tried_again`,
  `a_need_no_lead_meets_costs_what_a_full_chain_does`, `a_need_after_a_calm_is_met_soon`,
  `the_longest_lead_is_tried_at_the_last`,
  `a_window_that_is_light_again_starts_late_again`,
  `a_step_that_is_needed_is_rarely_tried_without`, `a_need_that_ends_is_forgotten`,
  `a_frame_starts_early_where_its_wait_may_end_late`,
  `animations_move_on_as_the_display_does`, `animations_keep_their_distance_until_a_rest`,
  `a_frame_starts_with_room_alone` and `another_display_starts_over`.
- `owner::frame_timing::tests::a_frame_is_asked_for_with_the_refreshes_it_lies_between`, the request made of a start.
- `owner::frame_times::tests`, the measure of a frame by what tells of it, in each order it may be told in.
- `owner::counted_room::tests`, the ticks beside it: `frames_now_and_then_beside_an_animation_cost_it_no_refresh` and
  `letters_beside_an_animation_cost_it_no_refresh` run both over a model of the two threads, the GPU and the display.
- `window::windows::frame_tests::a_window_starts_its_frames_as_late_as_what_they_take_allows` and
  `frames_that_fit_a_refresh_start_with_an_empty_chain`, on real windows with a semaphore in place of the chain's object,
  and `a_chains_own_statistics_tell_when_a_refresh_began`.
- `owner::frame_lead::tests::a_frame_starts_as_late_as_a_compositor_takes_it`, the model behind a compositor,
  `window::linux::wayland::commits::tests`, and `wayland_scripted::a_frame_starts_as_late_as_the_compositor_takes_it`, the
  whole host against a compositor with a screen of its own.
- `owner::apple::layer_frames::tests::a_frame_is_done_before_the_refresh_in_which_it_is_composed`, a window server as measured,
  `a_window_server_that_shows_frames_later_is_met` with `server_depth::tests` beside it,
  `a_slower_display_is_no_slower_server`, `another_rate_starts_the_depth_over`,
  `one_long_frame_does_not_hide_a_slow_server`,
  `a_covered_window_waits_without_a_drawable` and `a_frame_waits_for_room_in_the_layer`; `owner::apple::macos::owner_lane`
  holds the timer.
- `window::linux::x11::presented::tests` and `x11_presented::a_frame_starts_once_the_swap_chain_has_room_for_it`.
- `a_windows_sink_hands_back_the_gpu_times_of_its_frames` (`flui-app`), the way of the GPU's time to the window.
- `a_tick_without_room_is_asked_for_again_within_its_refresh` (`flui-engine`, `tests/tracks.rs`).

## Pros and cons of the options

### 1. The lead that costs least

- Good, because a rare long frame and a frequent one get different answers from one rule.
- Good, because the lead is a length, not a count of refreshes: between one present and two there is no jump.
- Bad, because it needs the time of each frame from three places, in the order they happen to be told in.

### 2. By the chain alone

- Good, because it needs no clock, and is right for whatever makes a frame long.
- Bad, because a frame of 3 ms shows input a refresh old.
- Bad, because it learns that a frame is too long, or no longer is, by losing one.

### 3. A percentile or the longest of the last frames

Chromium takes the 90th percentile of the last 60 durations of each stage. Its source says what that number does: the
compositor stops trying to win latency back once it misses about six deadlines a second, and notes that the percentile is
yet to be tuned. KWin starts "much earlier" where the last times were volatile, after a rolling average, and the longest
of them too, had left stutter behind.

- Good, because a number of the last frames is easy to say and to keep.
- Bad, because a percentile says how many frames are late and nothing of how late the others are for it: the tenth
  percentile above is worth one millisecond in one window and ten in another.
- Bad, because the longest of the last frames answers one stutter with a high latency for as long as it is remembered.

### 4. One present always, or two

- Good, because it needs no rule.
- Bad, because one runs a window at half its rate whose frame takes a little longer than a refresh, and two makes every window
  pay for the few that need it. Microsoft leaves that choice to the application, which cannot answer: its frames fit or do
  not by the page shown, the window's size and the machine.

### Rejected inside option 1

- **To measure a frame from its start.** A window behind another one's frame on the same thread starts late, finds that its
  own frame is short, and starts late again: it misses a third of its refreshes.
- **To take the first frame after a rest for one like the others.** The machine wakes for it, so it is long, and a window that
  draws now and then beside an animation would hold that against every frame of its next animation.
- **To add a step for each late frame, and to take one back after 128 in time.** Under a compositor that misses one refresh
  in 50 the frames of 3 ms came to start two refreshes ahead, 1.94 old in place of 0.43, and as many refreshes were lost. On
  the author's machine 7 lost ones of 966 raised the lead of a light window from 14 to 18 of 32 steps in ten seconds.
- **To take the steps back where the longest lead was late too, and to bear frames as rarely late as those.** That finds the
  misses of the compositor's own and not a need beside them. On the author's machine a light window, late by both, went up
  to 47 steps in one run of three and stayed there, and its frames were 24 ms old in place of 16. The comparison chosen
  tries as many in one run of three too, and is back at 36 four seconds later.
- **To start a window nobody knows with a full lead.** Two such windows on one thread lose up to 148 of 500 refreshes while
  they find out: they fill their chains one after the other. It starts with a lead of one refresh, and with a full one
  only where its first frames after a rest took longer than that.
