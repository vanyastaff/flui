# ADR-0508: A window's frame starts one refresh ahead, and a refresh earlier only while its frames need it

- **Status:** Superseded (2026-12-24)
- **Date:** 2026-12-23
- **Supersedes:** [ADR-0495](ADR-0495-a-desktop-host-starts-a-windows-frame-once-its-swap-chain-has-room.md)
  §2 only, for what a frame on X11 and Win32 waits for (fewer presents in the chain than it holds);
  [ADR-0347](ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md)
  decision 4 only, for what `FrameLatency::Balanced` holds (two frames in flight)
- **Superseded-by:** [ADR-0514](ADR-0514-a-windows-frame-starts-as-late-before-its-refresh-as-its-frames-allow.md) whole: a frame starts
  as late before its refresh as the window's frames allow, by how long they took; its §7 is §8 there
- **Related:** [ADR-0495](ADR-0495-a-desktop-host-starts-a-windows-frame-once-its-swap-chain-has-room.md)
  §1 and §4 (the count of the chain and the grace, which stay),
  [ADR-0500](ADR-0500-a-window-shows-a-swap-chain-once-it-holds-a-frame.md) §5 (a step of a drag waits
  for an empty chain)
- **Sources:** Microsoft, [Reduce latency with DXGI 1.3 swap chains](https://learn.microsoft.com/en-us/windows/uwp/gaming/reduce-latency-with-dxgi-1-3-swap-chains);
  Android, [Frame pacing](https://developer.android.com/games/sdk/frame-pacing) and
  [Buffer stuffing and recovery](https://android.googlesource.com/platform/frameworks/native/+/android-16.0.0_r2/libs/gui/BufferStuffing.md)

## Context and problem statement

`FrameLatency::Balanced`, the default, lets a swap chain hold two presents. An animated window whose
frame takes 3 ms of a 10 ms refresh fills it: the host starts each frame as the chain gives room for one
present, with another still waiting, so the frame is seen two refreshes later and shows input that old.

`FrameLatency::Low` lets it hold one. The same window is then a refresh ahead and loses nothing, and one
whose frame takes 12 ms is seen at every second refresh, at half its rate.

Microsoft puts the choice to the application: a latency of one "results in the least possible latency but
also reduces CPU-GPU parallelism", and two is for one whose work on both together takes longer than a
refresh. An application of a UI framework cannot answer: its frames fit or do not by the page shown, the
window's size and the machine, and change from one second to the next.

How far ahead of the display does a window's frame start?

## Decision drivers

- A pointer, a pen and a scroll are seen as late as the frame that follows them starts early.
- A frame lost to a wrong answer is seen too, and more than the refresh that a right one gains.
- The answer is the window's and the moment's, without a word from the application.
- What the graphics API tells of a frame's time on the GPU comes late, differs between backends and is
  missing on some.

## Considered options

1. The host tells by the chain: a frame starts with an empty chain, and with room for one more while the
   window's frames were seen to miss a refresh.
2. `Low` by default.
3. As it is: two, and the application may ask for one.
4. Measure the CPU's and the GPU's time of each frame and compare them with the refresh, as Android's
   frame pacing library does.
5. Start each frame as late in the refresh as the time it is expected to take allows.

## Decision

Chosen option: 1, because it needs neither a clock on the GPU nor a word from the application, and what it
reads, a present leaving the chain, is the event the host already waits for.

§1. **A frame starts once its window's chain is empty.** It is seen at the next refresh. On X11 the chain
is empty once the server completed every present made on it, on Win32 once its waitable object gave back
the room of each and no frame is on its way to it. Every other rule of ADR-0495 stands: what ends the wait,
the grace, and the windows that wait for nothing.

§2. **A window whose frame missed its refresh takes the chain's room, from that moment on.** A frame that started
as the chain ran empty is due out of it at the next refresh. While it is still there half a refresh later, it
missed: the next frame then goes at once, over it, and those after it as soon as there is room. The chain itself is
asked, so a window's thread that comes late, from another window's frame or an event of its own, makes no miss.

- The refresh a frame is due after is the one it starts in, not the one its window heard of last: on a thread with two
  windows the second starts behind the first one's frame, and the time that took is not its own.
- When the refreshes begin is what the window's own chain reported last: DXGI's frame statistics on Win32, the last
  present the server took on X11. DWM's report of the compositor's refresh is of one display, and another that
  refreshes as often does so at other times. From a report the refreshes are counted for a quarter of a second, or
  the error of the period adds up; without one, from when the window heard that its chain ran empty.
- A report may name a moment to come: X11 stamps a picture's first line and may tell of it in the blank before, which
  is a tenth of the refresh of a fast display. The refresh began by the moment it is heard of. The error of the count is
  left: a frame let go within a sixteenth of a refresh before a counted one started in that one, unless its window saw
  the chain hold it back well before the refresh in between.
- A frame that goes on a run, and that the chain did not hold back, is due the same way where it starts in the first
  half of a refresh of a known beginning. So is the first one after a rest where it starts within a sixteenth of a
  refresh after one. Any other started somewhere inside a refresh, and has one more: the first one after a rest
  starts wherever its event came, and says nothing of the frames that follow.
- A frame that waited for no chain, of a hidden window or on its way to a chain of another size, tells nothing.
- The refresh is the period of the display the window is on. Without one the window takes the room and never tries an
  empty chain.

§3. **A refresh that shows no new frame weighs as much as 128 frames each seen a refresh sooner**, a second or two
of them. All that decides when the window goes back to an empty chain is that rate:

- A try is worth it once 128 frames fitted. After a miss that follows so many the window waits for room in 16
  frames and tries again: a long frame is often followed by another, and a stutter now and then is no reason to
  show every frame late.
- After a miss before that the window waits twice as long as the last time, and four times where the try failed
  within its first 16 frames, up to 1024: one of the first frames says that the window's frames do not fit, a later
  one that some do not. A try that fails loses a refresh or two, so those of a window that never fits cost less than
  half of what they would gain.
- A frame counts, towards a try and towards the wait before one, where it took its window one refresh: it waited for
  the chain and was let go a refresh after the one before, or waited for nothing and was asked for within a refresh of
  the start of that one, as the frames that a pointer asks for are. One that waited for its room longer puts the try
  off by 128. Frames that take longer than a refresh do neither, so their window never tries.
- Time without a frame counts as frames do, from half a refresh past the second one after the last frame, which a slow
  one would have taken: an application that rests between short animations does not carry the wait of one over into the
  next. One that draws at every second or third refresh carries it, and loses nothing by it at that rate: its frames
  find the chain empty.

§4. **What that comes to**, in the model of the tests, which runs 60 000 frames over a display and a chain of two and
holds each row, with the beginning of the refreshes told and without:

| Frames | Seen two refreshes after their start | Refreshes lost to a full chain's |
|---|---|---|
| 4 ms of a 10 ms refresh | none | none |
| the same, with one of 14 ms in 2000 | 0.8 % | 1 in 2000 |
| the same, with one of 14 ms in 300 | 5.6 % | 1 in 300 |
| the same, with one of 14 ms in 100 | 93.5 % | 1 in 1000 |
| 11 to 25 ms on one thread | as over a full chain | 1 at the start |
| 3 ms and then 9 ms on another thread | 99.9 % | 1 in 967 |
| 9 ms and then 9 ms on another thread | 99.9 % | 1 in 483 |

Two animated windows on one thread, a frame of the first and then one of the second, over 15 625 pairs of lengths,
each from 0.5 to 12.9 ms in steps of 0.1: together they show 99.8 % of the frames that two full chains do. In 40 of
the pairs one window shows less than three quarters of its frames, or both less than nine tenths. They lie where the
first window's frame takes 94 to 97 % of a refresh and the second one's the rest or little more, which is then seen
at every second refresh, and where the two take 2 to 11 % more than a refresh, with the longer one second. The worst
of the pairs shows three quarters together, one window every frame and the other one half. Where the beginning of the
refreshes is told half a millisecond early there are 96 such pairs, from 89 % of a refresh on, and 31 where it is told
that late, the worst with two thirds for either window. The tests hold a sample of the pairs, those worst ones in it.

§5. **The renderer's own frames share the chain.** On a raster thread an animation the renderer draws by itself has a
tick at each refresh that the window has no frame for (ADR-0439 §3).

- A frame of the window shows what a tick would, so none goes while one is on its way, nor for a refresh after the
  start of one that was presented: that frame is seen where the tick would be.
- A tick refused is asked for again each quarter of the refresh. A window often asks for one more frame after its
  last, with nothing to draw. Over an empty chain that one goes right after the refresh, where the tick is due as
  well, and the refresh is the tick's once it ended.
- Once a tick follows a frame, the window's thread sees no more of when that frame left the chain, so the tick tells
  whether it missed: where the thread still draws it a refresh after its start, where it was presented later than
  that, or where it started right after a refresh over an empty chain and is in it still an eighth of a refresh past
  the next one. The window's next frame takes the room at once. A frame that left the chain by then fitted, and counts
  as one: a long frame in some hundred costs a window as little beside an animation as without one.
- What the ticks left in the chain is seen in two refreshes, and the first frame after them waits as long before it
  calls that a miss.

§6. **The wait for an empty chain ends as the miss is certain**: a refresh and a half after the one the frame before
started at, and one refresh more where that one was a try or started somewhere inside a refresh. So a display that rests for a second, or a count that lost a signal and is one present too high for good, costs
what any miss does. The grace of ADR-0495 §4 stays for a chain without room.

§7. **`FrameLatency` says how many presents the chain may hold, not how many it does.** `Balanced` is at most
two, `Low` always one. No API changes, and `flui_native::owner::frame_lead::FrameLead` holds the rule for both
hosts. Wayland asks for a frame at the compositor's callback (ADR-0356), and macOS, iOS, Android and the Web
in the display's own pass: they are one refresh ahead already.

### Consequences

- Good, because what an animated or scrolled window shows was read one refresh later than before, wherever
  its frames fit one: 16.7 ms at 60 Hz. On Windows at 100 Hz a list scrolled by the wheel is seen 19.9 ms after the
  request of its frame in place of 29.9, at the same 99.7 frames a second.
- Good, because a window beside it that is slower keeps its own second present: the answer is each window's.
- Good, because the chain holds one present fewer to be drawn again, or thrown away, as a drag changes the
  window's size.
- Bad, because a window with a long frame now and then drops a refresh at each, where a full chain hides it. The
  rate of §3 is a judgement, and a constant of one type.
- Bad, because a window whose frames overlap pays a refresh or two for a try, once in 1024 frames: 17 seconds at
  60 Hz. The same number is the longest a window that had been so slow waits for its shorter latency once its
  frames fit. The first tries come sooner, and cost such a window some four refreshes in its first ten seconds.
- Bad, because two animated windows that fill a refresh together, or a little more, may share what they lose unevenly
  (§4), where two full chains share it in halves.
- Bad, because the rule is as good as the period the system names. A display of a variable rate reports the shortest
  of its periods: while it runs slower a frame looks late, and the window takes the chain's room and makes no try. A
  display that refreshes more often than it reports hides a miss that is shorter than half the reported period, and
  a window whose frames overlap then stays on an empty chain and loses them.
- Neutral, because a click or a key press finds the chain empty either way.

### Confirmation

- `owner::frame_lead::tests`, a model of a display and a chain: frames that fit, frames that do not, on one
  thread and overlapping on two, a long one now and then with the share of frames it costs their refresh, frames
  that fit again, at once after a pause, those that events ask for, a motion that starts late in a refresh, two windows
  on one thread, refreshes told a little off, what says nothing, and a chain that does not run empty.
- `window::windows::frame_tests::a_chains_own_statistics_tell_when_a_refresh_began` and
  `window::linux::x11::presented::tests::the_newest_refresh_is_the_last_present_takens`, where the moment of a
  refresh comes from.
- `owner::frame_hold::tests`, the same rule over the count of the chain's room, with frames sent to another
  thread and the renderer's own ticks: `frames_now_and_then_beside_an_animation_cost_it_no_refresh` runs both over a
  model of the two threads, the GPU and the display, as `a_long_frame_now_and_then_beside_an_animation_is_soon_forgotten`
  does, and `a_tick_tells_whether_the_frame_before_it_missed_its_refresh` holds each word of a tick.
- `a_tick_without_room_is_asked_for_again_within_its_refresh` (`flui-engine`, `tests/tracks.rs`).
- `window::windows::frame_tests::frames_that_fit_a_refresh_start_with_an_empty_chain` and
  `a_frame_on_its_way_to_a_present_keeps_its_room`, on real windows with a semaphore in place of the chain's
  object.
- `window::linux::x11::presented::tests::a_chain_has_room_until_it_holds_its_presents` and
  `x11_presented::a_frame_starts_once_the_swap_chain_has_room_for_it`.

## Pros and cons of the options

### 1. By the chain

- Good, because it is right by construction for whatever makes a frame long: the tree, the encoding, the GPU,
  another program.
- Bad, because it learns that a frame is too long by losing one.
- Bad, because the chain of frames that overlap looks like that of frames that fit: only a try tells them
  apart.

### 2. One present always

- Good, because it is DXGI's own default and needs no rule.
- Bad, because a window whose frame takes a little longer than a refresh runs at half its rate.

### 3. Two, unless the application says one

- Good, because it never loses a frame that two can hide.
- Bad, because every window pays a refresh of latency for the few that need it.

### 4. By the measured time of a frame

Android's library ends its pipelining this way: "Deactivate pipelining for ultra-fast frames".

- Good, because it can change its mind before a frame is lost.
- Bad, because a timestamp of the GPU is read back a frame or more later, WebGPU makes the query optional, and
  neither time says when the compositor takes a present, which is the deadline.

A mix of 1 and 4 would spare the tries of frames that overlap: DXGI's and X11's reports of when a present was
seen, against when its frame started, say how many refreshes ahead the window runs. They say it already: a full
chain runs two ahead for a frame of 3 ms and for one of 3 ms beside 9 of the renderer's alike. What would tell
them apart is the renderer's own time, with the GPU's in it, and that is option 4 with its gaps. The tries cost
one refresh in some 480 to 970 where the rule needs them, and nothing elsewhere (§4).

### 5. As late as the frame's expected time allows

- Good, because a frame of 3 ms would be read 3 ms before the refresh, not a whole one: the most there is to
  gain.
- Bad, because it adds a guess to option 1 or 4, whose errors each lose a frame. Option 1 leaves the way to it
  open: the frames it finds to fit are the ones such a deadline is for.

Android's window system meets the full queue from the other side: where one missed frame leaves a client a
present ahead of the display for good, it holds the client's animation back for one frame ("effectively paused
for one frame longer than originally intended"). §3 is that recovery, tried by the window's own frames and
bounded where it does not hold.

### Rejected inside option 1

- **To refuse a tick once and leave its refresh to the window's frame.** The frame that a window asks for after its
  last one has nothing to draw. On a display of 100 Hz with a spring beside a moving track 69 refreshes of 1570 showed
  nothing, and none without this decision.
- **To judge by the time between two moments the chain was seen empty.** It needs no wait of its own, but the
  window's thread may look late, and the time of another window's frame then passes for a miss of this one.
- **To wait twice as long after every miss.** With one long frame in 300 the window is on the chain's room in 94 %
  of its frames, though each try would have paid.
