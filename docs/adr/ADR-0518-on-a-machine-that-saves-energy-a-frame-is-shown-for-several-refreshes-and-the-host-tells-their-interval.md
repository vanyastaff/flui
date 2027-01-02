# ADR-0518: On a machine that saves energy a frame is shown for several refreshes, and the host tells their interval

- **Status:** Accepted (2026-12-24)
- **Date:** 2026-12-24
- **Revised:** 2026-12-24: macOS starts its frames itself, so §3 paces an external monitor there, and §4 says how macOS, iOS and
  Android tell that they save energy
- **Supersedes:** [ADR-0236](ADR-0236-display-snapshot-and-refresh-period.md) decision 6 only, for which value the
  runtime's consumers read (the refresh period of the window's display); that it is one value, kept with the
  presentation, stands
- **Superseded-by:** [ADR-0648](ADR-0648-a-finger-is-drawn-where-it-was-five-milliseconds-before-the-frame.md) for the
  window of the pointer resampler in §5 only
- **Related:** [ADR-0514](ADR-0514-a-windows-frame-starts-as-late-before-its-refresh-as-its-frames-allow.md) (when a
  frame starts, here before the refresh it is for and not before the next one),
  [ADR-0347](ADR-0347-a-frame-request-carries-the-hosts-frame-times-and-reports-that-name-their-frame.md) (the request
  that carries the interval), [ADR-0172](ADR-0172-host-owned-system-preferences.md) (whose value says that the machine
  saves energy), [ADR-0212](ADR-0212-system-preferences-for-input.md) decision 4 (a deadline counted in frames)
- **Sources:** Chrome, [What developers need to know about Chrome's Memory and Energy Saver modes](https://developer.chrome.com/en/blog/memory-and-energy-saver-mode/);
  Apple, [Optimize for variable refresh rate displays](https://developer.apple.com/wwdc21/10147);
  Microsoft, [Power Setting GUIDs](https://learn.microsoft.com/en-us/windows/win32/power/power-setting-guids);
  XDG Desktop Portal, [Power Profile Monitor](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.PowerProfileMonitor.html)

## Context and problem statement

A person who turns on the energy saver of a laptop with a 144 Hz display wants it to last longer. An application that
scrolls or animates there still builds, lays out and draws 144 frames a second, though 60 look smooth. Apple's systems
hold their own panel to 60 Hz in Low Power Mode and Android lowers the rate of its own, so the frames an application is
asked for there become fewer by themselves. Windows, the Linux desktops, and macOS on an external monitor leave the
display and the application as they were, and Chrome lowers its own rate there.

How many frames a second does a window show on such a machine, who decides it, and how do the parts that count in frames
hear of it?

## Decision drivers

- While something moves, the frames are the work of a UI framework: half of them is half of that.
- An even pace is seen before a fast one: frames shown for two refreshes and then three look worse than for three each.
- Input is not to be older for it than the slower pace makes it.
- What is counted in frames, as jank, the resampling of a pointer and a haptic's deadline, has to count these.

## Considered options

1. The host that starts the frames shows each for a whole number of refreshes, and says the interval with each request.
2. The runtime reads the preference, and asks for a frame at every second refresh.
3. A cap of 60 or 30 frames a second by a timer.
4. The display is put to a lower rate.
5. The application is told, and decides.

## Decision

Chosen option: 1, because the host knows the refresh a frame is for, and only on some hosts is there anything to decide.

§1. **Each frame is shown for as many refreshes as fit into 17 ms, and for one at least**: every second one of 120, 144
and 165 Hz, every third of 180, every fourth of 240, and each one of 60 to 117 Hz. That is a little more than a refresh of
a display whose mode says 59.94 Hz, so there are 60 frames a second or more, or 59 where that is what the display's rate
halves to. `FramePace::of` counts them. A display of an unknown period gets a frame at each refresh.

§2. **The lead of ADR-0514 is measured in the interval, and the refresh is chosen by the last one**: a frame is for the
refresh an interval after the one its predecessor was due at, or for the next one where that is past.

- Nothing in a chain holds a frame back for a later refresh, so one that is done a whole refresh too early is seen then.
  That is weighed as a refresh without a new frame is (ADR-0514 §2), and the lead that costs least is short enough for the
  window's short frames where there are many of them. One short frame among hundreds is seen a refresh early, and does not
  make the others late.
- A frame seen early moves none of those after it: the next one is for its own refresh. One seen late moves them by as
  much, so it is shown for as long as each, and not for less as it would be if the next one were in time for the old count.
- A frame that starts ahead of its time, as each does during a live resize or a menu, books no refresh further ahead than
  two intervals after the last one seen, less one refresh. So the frames after it do not wait for a time nobody asked for.

§3. **The hosts that start their frames themselves do so: Windows, X11, Wayland and macOS.** The others are asked for
frames by their system, at the rate it chose, and a second rule would halve that once more. The built-in panel of a Mac
is held to 60 Hz by the system, and has a frame at each of those refreshes. The headless host has no display to save
anything on. Nor does a frame count that nothing holds back: it comes at each refresh and tells no interval of its own,
since it would not keep it. The motion tracks of its window do keep the pace, since the renderer draws them by itself.

- The chain says neither what it holds nor when it let go of it: an X server without `Present` events, a driver that numbers
  its presents its own way, a Win32 chain without a waitable object, and an X11 window until its first present completes.
- The frame is not for the chain: the window presents nothing, an X11 window manager waits for that frame of a resize, or
  AppKit draws one for itself, as each does while an edge is dragged.
- A Win32 loop that is not the main one (a menu, a drag) starts a frame at once over an empty chain (ADR-0514 §10).

§4. **`SystemPreferences::energy_saver` is the machine's word.**

- On Windows the owner's broadcast receiver registers for the two power settings, that of the energy saver of Windows 11
  24H2 and that of the battery saver before it, and either makes it on. `SYSTEM_POWER_STATUS` is not asked: it says
  nothing of an energy saver that runs above the mark of a low battery.
- On Linux it is the property `power-saver-enabled` of the portal's power profile monitor, read beside the settings and
  heard of by its change signal. Neither waits for the other, nor does the start of the host for the profile: the portal
  asks another service for it, which may be slow to answer.
- On macOS and iOS it is Low Power Mode (`NSProcessInfo.isLowPowerModeEnabled`), which macOS has since 12, and the
  notification of its change. On Android it is Battery Saver (`PowerManager.isPowerSaveMode`), and its broadcast.
- A machine that runs on its battery alone is not one that saves energy: whoever wants that has a setting for it.

§5. **The host tells the interval with the frame.** `FrameRequest::interval` is the time to the window's next frame where
that is not the period of its display. The runtime keeps it beside the display (`WindowPace`), and `frame_interval` is
the one value its consumers read: the fallback wake, the budget that jank is judged by, the window of the pointer
resampler, and the deadline of a haptic. The raster side's own ticks (ADR-0439 §3) go by it too, or by
`FrameRequest::track_interval` alone where the frame keeps to no pace. Each request tells both anew, and one that tells
none gives the period of the display back, as a display change does.

### Consequences

- Good, because an application saves without a line of its own, and one that wants to put off work reads the preference.
- Good, because a frame that takes longer than a refresh of a fast display is in time on a machine that saves energy.
- Bad, because a pointer that drags something is followed 72 times a second there instead of 144.
- Bad, because a window whose frames take 1 ms and 12 ms in turn on a display of 144 Hz has no lead that serves both: a
  refresh is 7 ms, and either the short ones are seen early or the long ones late. The long ones are, and in the model it
  shows 49 frames a second instead of 72; with one long frame in 20, 69.
- Neutral, because a display of 100 Hz keeps its rate: half of it would be 50 frames a second.

### Confirmation

- `owner::frame_pace` and `owner::frame_lead` in `flui-native`: `a_saving_machine_shows_60_frames_a_second_or_more` for §1,
  and for §2, in a model of the display, the chain and the GPU, `a_frame_is_shown_for_as_many_refreshes_as_the_last` over
  five rates, with a compositor and without one, with short frames among the others;
  `frames_keep_their_pace_on_a_device_that_tells_no_time`, and `frames_that_start_early_book_no_refreshes_ahead`.
- `a_frame_that_keeps_to_no_refresh_is_not_paced_and_teaches_nothing` in `owner::frame_hold` for §3, and
  `a_window_on_a_fast_monitor_keeps_the_pace_of_a_machine_that_saves_energy` for macOS.
- `a_frame_shown_for_several_refreshes_says_when_the_next_one_follows` holds §5 at the hosts' side, and
  `an_interval_the_host_told_stands_before_the_display_period` at the runtime's.
- `the_energy_saver_is_what_the_receiver_heard` on Windows, and the cases `power-saver` and `power-profile-unanswered` of
  the test target `linux_preferences` on a private bus, hold §4. The energy saver of a real laptop and the portals of
  GNOME and KDE are owed ([parity](../platform-parity.md#system-preferences)).

## Pros and cons of the options

### 2. The runtime reads the preference

- Good, because the rule is in one place, above every host.
- Bad, because iOS and Android slow the frames themselves, so it has to know which host it runs on.
- Bad, because the runtime does not know the refresh a frame is for, and every second request is not every second refresh.

### 3. A timer

- Good, because it is a line of code, and any rate can be had.
- Bad, because 60 frames on 144 refreshes are shown for two and for three of them in turn, which is seen as a shake.

### 4. The display's rate

- Good, because the panel saves too.
- Bad, because it is the setting of the person and of all windows, and a change of mode blanks many displays.

### 5. The application decides

- Good, because it knows its content.
- Bad, because nearly none would, and a preference it can read is there for the one that does.

## More information

Thermal state is not part of this: no desktop system tells it, and Apple's and Android's lower the rate by it
themselves. A window rule for content that needs every refresh, as a game, waits for an application that asks for it.
