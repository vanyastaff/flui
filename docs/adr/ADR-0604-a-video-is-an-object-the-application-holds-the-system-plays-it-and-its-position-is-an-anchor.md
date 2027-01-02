# ADR-0604: A video is an object the application holds, the system plays it, and its position is an anchor and not a tick

- **Status:** Accepted (2026-12-30)
- **Date:** 2026-12-30
- **Related:** [ADR-0577](ADR-0577-a-native-view-lies-under-the-windows-surface-and-shows-through-a-hole-the-frame-cuts-for-it.md)
  (the native view a picture is shown in), [ADR-0597](ADR-0597-a-web-page-is-an-object-the-application-holds-and-does-nothing-nobody-named.md)
  (the web page: who shows an object, and reports that settle at a turn), ADR-0439 (motion tracks), ADR-0444 (a lent
  GPU surface), ADR-0154 (capability crates)

## Context and problem statement

ADR-0577 lets the system's view lie under the interface, and a video is its second user. Drawing it ourselves is possible today
(ADR-0444: a decoder lends a GPU surface), and then each picture costs a composition of ours, never reaches the display's
overlay planes, and the application brings the decoder. Every system has a player that decodes in hardware, streams, keeps
sound and picture together and hands its picture to the compositor.

In scope: one video from an address or a file, shown in the interface, its commands, what is told of it, where the engines live.
Out, each a line of `docs/gaps.md`: protected video, a choice of tracks and captions, picture in picture, AirPlay and casting, the
system's media keys and lock screen, playing on in the background, a picture taken out of a video, Android and Linux.

What others learned (`flutter/flutter`, label `p: video_player`, 222 open issues on 2026-12-30, by votes):

| Issue | What is asked | Here |
|---|---|---|
| #37673 (172), #39091 (57) | Windows and Linux: the first-party package has neither | Windows is one of the first three |
| #56665 (145) | what failed, instead of a text of the platform | §5, a typed reason |
| #25558 (100), #64897 (30), #96370 (25), #62265 (17) | several players: they fail, take gigabytes, no way to make a feed | §4, a video out of the page gives its decoder back |
| #47030 (52) | a browser on iOS plays nothing without a press | §2, `Hold::NeedsPress` |
| #41156 (32) | a black first frame | §6, the placeholder stays until there is a picture, and a handed-on video has no gap |
| #171583 (21), #98482 (15) | seeks that come late or go wrong | §3, one seek on its way, the newest waits |
| #122276 (13) | a turned recording is upside down | §5, the size is told as it is shown |

Apple made `AVPlayer` observable in its systems of the number 26, and says that observation "isn't suitable" for the position, which a
periodic callback tells. Flutter's package asks for the position on a timer. Both make a progress bar that is rebuilt on each
tick and still moves in steps.

## Decision drivers

- A video is shown by two lines, and its state is read as any other state is.
- A video that plays costs the interface no frame; a bar under it costs no build, and at most one frame for each device pixel it moves.
- What the application asked for and what the engine does are two facts, and why they differ is a third.
- A page of a hundred videos holds as many decoders as it shows, and a window hidden and shown loads nothing again.
- A failure names its kind, so that the application can say what to do.
- An application without a video links no engine, and one with it starts on a system that has none.

## Considered options

1. An object in `flui-widgets` over a contract in `flui-platform`, the system's players as engines, the picture in a native view.
2. The same object over the external texture of ADR-0444, with our composition.
3. Option 1 that lends its picture as a texture for as long as the native view can not be placed.
4. A widget with a controller and a listener, as Flutter's package has.
5. An own player: demuxers and decoders in Rust or FFmpeg.

## Decision

Option 1: the compositor of the system shows the picture, and what is told is made for signals. Option 3 adds to it later without a change
to what an application writes, so the trait keeps "at rest" and "not placed now" apart (§5).

### §1. The object and the widget

```rust
// in `create_state`
let film = Video::open(ctx, VideoSource::address(HttpUrl::try_new("https://flui.rs/tour.mp4")?), VideoRules::new());
// in `build`
VideoView::new(&film).fit(BoxFit::Contain).alignment(Alignment::CENTER).placeholder(Poster)
VideoProgress::new(&film)

film.play(); film.pause(); film.seek(Duration::from_secs(30), SeekTo::Exact);
film.set_volume(Volume::FULL); film.set_muted(true); film.set_speed(Speed::FASTEST); film.load(source);

film.playing().get(ctx);   // Playing::{Paused, Running, Held(Hold), Ended}
film.length().get(ctx);    // Told<Length>: Length::{Whole(Duration), Live}
film.size().get(ctx);      // Told<Size<f64>>, as it is shown: turned, with its pixels' aspect
film.position().get(ctx);  // Position, an anchor (§3)
film.buffered().get(ctx);  // Told<Duration>, the end of what is there from the position on
film.engine().get(ctx);    // VideoEngineState::{None, Live, Rested, Lost(why), Refused(Unsupported)}
film.failure().get(ctx);   // Option<VideoFailure> (§5)
```

`Volume` and `Speed` are types that hold no NaN and nothing below zero. What an engine can not set (the volume in Safari on an iPhone) is told
`Told::Is(false)` by `film.has_volume()`.

`VideoRules` is plain data: whether it plays from the start, whether it goes round, whether it is muted, how it is heard (§7) and
whether it goes on while nobody sees it (§4). A new video is paused.

Who shows a video is not as with a web page. The object holds the native view, one for a window, and every `VideoView` of that window draws the same one: a frame shows a view where it is
painted last (ADR-0577 §2), and the others show their placeholder in that frame, which is pressed and read as such. So nobody hands anything over, and the picture is where the reader looks in each frame (§6).
The frame does not say which drawing it took, so the widgets go by which of them came last. Of the windows that are seen the one that began to show the video last has it.
The life of the engine is its own too: a page's engine is made as it is first shown, is never given back, and stays lost until a command. A video's is made as the video is first seen, or
at `play()` where it may play unseen, and by no read; it is given back (§4); and one lost in sight is made again at once, three times in a row at most.

### §2. What was asked, what is, and why they differ

**The wish** is the application's: `plays`, `volume`, `muted`, `speed`, `goes_round`. **The order** is what the engine is told, and is made of the wish, of what is seen (§4) and of an interruption.
Each order has a number, and a report of the engine names the last one it had, so that a report from before an order is told from one after it. An engine that comes takes the order whole; nothing has to be awaited.

`play()` is a command as well as a state: it makes a new order also where the wish was to play already. At the end it means "from the start", on every engine, by a seek of ours, whatever the
engine does by itself. It calls the engine in the call and not at the owner's turn, so that in a browser it comes while a press still permits it; what the browser refuses then is `NotAllowed`.

**A stop of the engine's names its cause,** and the contract crate has one rule for each:

| Cause | What follows |
|---|---|
| `Asked` | what the order it names was made for: `Paused`, or the hold it was given for |
| `Waiting` | `Held(Buffering)`; it goes on by itself |
| `Ended` | `Ended`; the wish is put to paused. A paused video sent to its end is there too. A video that goes round never says so: the engine does the round itself, and tells it as a change of course (§3). Where a seek is on its way from the end, the order is given anew: the engine stands there by itself |
| `NotAllowed` | `Held(NeedsPress)`: the system refused to play without a press, also a muted video on a phone that saves power. Nothing is asked again before the next `play()` |
| `Interrupted` | `Held(Interrupted)`: a call or another player took the sound. The end of it goes to each video it stopped, and says whether to go on; if not, the wish is put to paused. A system may leave the end out, so the hold also ends at `play()` and as the window is seen again |
| `Hidden` | `Held(Unseen)`: the system stopped it as the application or the tab went to the back. The wish stays. For one that plays unseen (§4) it is `Interrupted`, since nobody may ever see it again |
| `BySystem` | the user stopped it by something that is not ours: a media key, headphones pulled out. It is what is left where the engine names no other cause. The wish is put to paused, and nothing asks again |

An engine that runs where its last order was to stand still was started by the system: a media key. The wish is put to playing. Where it was held by us (`Unseen`), it is stopped again.

The other holds are ours: `Opening`, until there is an engine and its first picture, and `Unseen` (§4). Several can hold at once, and all are kept; `Held` names the first of `Unseen`, `Interrupted`, `NeedsPress`,
`Opening`, `Buffering`, and the video goes on when none is left.

### §3. The position

**It is an anchor:** `Position`, a place, the moment it was so, a speed and the end, a signal, told when the course changes: a start, a stop, a seek, another
speed, a stall, a round. Between two of them it is computed: `Position::at(now)`, never past the end. While a video is held, and from the call of a seek to its
answer, the speed is 0 and the place is the one asked for, so that the handle of a bar does not jump back. A live stream has a `Position` from the
start of what can be sought.

The engine reads its clock and ours at one place and reports `(place, age)`; the contract makes the `Instant` of it, so that a late turn of
the owner is not in the anchor. Whether the engine's clock went another way is looked at once a second while a video runs: `Video` waits by the timer of its state (`ctx.timer()`) and calls the contract, which asks the engine for
a report and writes a new anchor where the two are more than 40 ms apart. A look is a wake and not a frame. A machine that slept wakes past the deadline, so the look is the first thing it does.

**The bar.** `VideoProgress` waits by the same timer until its edge has moved one device pixel or its value one percent, from the anchor, the length and its own width, and then repaints with no build: two hours over 800 pixels are a
frame every nine seconds, and a film of ten seconds moves at 80 frames a second at most and never faster than the display. A bar that is not seen (§4) waits for nothing. A
motion track (ADR-0439) is refused for it: such a track asks for every refresh on a host without a raster thread, and a reader without a time sees it at its end. A
text of minutes and seconds has `Position::next_second` for its own deadline.

**A seek:** one is on its way to the engine at a time, and of those asked meanwhile the newest is kept. A finger on the handle asks sixty times a second, and an
engine that gets each of them shows none. `SeekTo::Near` lets the engine take the nearest picture it can show at once, for a drag; `Exact` is for its end. The answer names the place reached.
An engine that goes, or gets another source, answers what was on its way: the slot is empty and the new engine starts at the place asked for last.

### §4. A video nobody sees

**Seen** is what the frame says: some of the widget is in the window's picture (`VisibilityObserver`, which finds nothing of a page behind another one), and its window is seen (`WindowState::is_seen`). The widget tells it to the object
by a call of its own. Less than 300 ms out of the page is a transition and stops nothing, also where the widget itself went and another came. Of two windows, the one
that is seen has it.

A video that is not seen stops: the wish stays, the hold is `Unseen`, and it goes on where it was once it is seen. `VideoRules::plays_unseen()` keeps it playing, for what is
listened to, also with no widget at all.

**Its engine.** Where the window is what is hidden, each video keeps its engine: showing the window again loads nothing. One that no widget shows, or whose widget is out of sight in a
window that is seen, is at rest, unless its rules let it play unseen: that one keeps its engine while its wish is to play. The application's four that rested last keep their engines (a back swipe, a list that turns), older ones give theirs back: `Rested`. Four is a first number, measured with a list as the engines are built, and an application sets
another where it registers them (`VideoPlugin::keeps(n)`). Every fact stays as it was, so a list does not change its height. A new engine starts at the kept position behind the placeholder; one that had ended is
not asked to play; a live stream joins its edge. An address that is good for one time fails there, and the failure says so.

### §5. What an engine implements

```rust
pub trait VideoEngine: 'static {
    fn open(&self, end: VideoEnd, source: &VideoSource, order: &VideoOrder, from: Duration)
        -> Result<Box<dyn EngineVideo>, Unsupported>;
}
pub trait EngineVideo: 'static {
    fn order(&self, order: &VideoOrder);              // the whole of it, with its number
    fn seek(&self, seek: SeekId, to: Duration, how: SeekTo);
    fn look(&self);                                   // report the clock now
    fn place(&self, place: Option<&PicturePlace>);    // a container of the host's, or nowhere
    fn resized(&self, size: Size<f64>, scale: f64);
}
```

Another source is another engine, so a late report of the old one has the old number and is dropped. An engine made under a view that is shown (another source, one that was lost) gives that view a new number, as a page's does, so the placeholder
is back until there is a picture. `VideoEnd` is told `ready` (there is a picture), `running(OrderId, EngineClock)`,
`stopped(OrderId, Stop, EngineClock)`, `interruption_over`, `course(EngineClock)`, `sought(SeekId, EngineClock)`, one snapshot of facts (size, length, buffered, whether the volume can be set), `failed(VideoFailure)` and `lost`. The reports settle at a turn of the
owner. Nowhere says that no view has the picture; whether the engine rests is told by its being dropped, so that a picture may be lent then (option 3).

`VideoFailure { kind, words }`: `NotFound`, `NoNetwork`, `NotAllowed`, `NotPlayable` (no decoder here for this format or stream) and `Other`, with the engine's words.

| | macOS, iOS | Windows | browser |
|---|---|---|---|
| player | `AVQueuePlayer` | Media Foundation's `IMFMediaEngine`, on a graphics device of the crate's own that decodes, or on the processor where no adapter does | `<video playsinline>` |
| picture | `AVPlayerLayer` in a view | the engine's own swap chain (`EnableWindowlessSwapchainMode`), its handle the content of the container's DirectComposition visual | the element |
| reports | key-value observation and notifications, posted to the owner from the thread they come on | `EventNotify` on a thread of its own, posted to the owner | events of the element |
| why it stopped | on iOS `rateDidChangeNotification` with its reason and the session's interruption; on macOS a stop nobody asked for is one of the user's | the events of the engine | a rejected `play()`, `pause` that was not asked for |
| seek | with tolerances | `SetCurrentTimeEx`, near or exact | `fastSeek` where there is one, else `currentTime` |
| round | the film lined up behind itself in the queue, anew each time it goes round | `SetLoop` | `loop` |
| HLS | yes | yes; run on Windows 11 | where `canPlayType` says so |
| turned off | external playback | | the element's own controls, picture in picture, remote playback |
| none there | no | Windows N has no `mfplat.dll` or answers `E_NOTIMPL`: the functions are taken at run time, and the answer is `NotOnThisDevice` | no |
| may be lost | the media services restart | the graphics device | no |

**What Windows' engine does by itself** (Windows 11 26H2, an RTX 3070 Ti, films of two seconds). The first picture of a file is there after 50 ms, with the film paused, and a start is told
after 4. Of ten seeks asked at once it answers two. A round is told as a seek nobody asked for, which is a change of course (§3), and the clock stands for 2 ms at it and counts up to 60 ms past the end before it, with a film of a server up to 300 ms. Five things are the engine's own, and the player here makes of them what the
others tell:

- About one film of a server in ten comes to its end without a word, also one that goes round: the clock of the engine goes on past the length, and nothing is told. The player here reads the clock itself just after the end is to be and tells the end or begins the round where it stands past it, and is not woken for the time before.
- A paused film sent to its end stops five thousandths of a second before it and is not said to have ended.
- A start at another speed is a seek to the engine, whose end it does not tell, so its word that it seeks is not taken for a stop. Its clock goes some tenths of a second after it says that it plays, so the time it tells is read until the clock goes.
- It counts from the first picture, which in a film whose pictures refer to later ones is not at zero. The place an engine reached is the one that is told, here as after a seek.
- Most failures come with one code, `SRC_NOT_SUPPORTED`; the extended one tells a file that is missing from a film no decoder takes. A server that does not answer is told after 16 seconds: how long an engine waits is its own, and the video is `Held(Opening)` until then.

**Apple's round** has no `AVPlayerLooper`: that one raises an exception for a film without a length and says of another by a status of its own when it is ready, while the queue it fills is the player's to fill. A film is lined up behind itself once its length is known, so a live stream never is, and
the player goes from one to the next as it goes through a list. Whether a gap is heard there no run has shown yet.

### §6. The picture

`VideoView` draws a native view (ADR-0577) by a render object of its own, `RenderVideo`. Its own size is that of the picture; before that is told it is what the parent gives, or 16 by 9 of the width. `fit` and
`alignment` are the widget's: it lays the view out as `Image` lays a picture out and cuts what stands over, and an engine stretches its picture to the edges of what it is given. It is ready when the engine has a picture, so the placeholder stays until then and nothing is black.

**Handed on.** A video goes to a page of its own in full screen, and back. Both pages draw the one native view: the first frame that paints the upper page moves the picture there, as a scroll would, and the frame without that page has it below
again. The host and the engine hear of no change but the size. The view stays mounted while any `VideoView` of the window is, and 300 ms longer. Between two windows the placeholder is shown for the frames in between.

The view takes no press and no Tab: `RenderVideo` has no input region, no focus stop and no graft of the view's own accessibility, which a `NativeView` has. A press goes to the widgets over it and around it, and the browser's element has `pointer-events: none`. A screen reader finds an element of
FLUI's with the label the application gives, and the element itself is kept from it.

### §7. The sound

`VideoRules::heard`: `AudioMixing::Alone` stops what other applications play, `AudioMixing::Mixed` plays beside it, and a video that is muted is `Mixed` for as long as it is. On iOS the category of the audio session decides that, not the volume, and it is the whole
application's: `flui-video` holds one counted request over its videos, set before the first one starts and given back after the last, when what it stopped is told to go on. An application that chose a category itself keeps it, since its own sound may be playing in it. The contract says when, the crate how, and an interruption the session tells is a cause of §2.

**The display** stays lit while a video that is not muted plays and is seen. `VideoView` asks for it as `KeepScreenOn` does; `AVPlayer`'s own switch for it is off, so that one place decides. A browser does it
by itself for a video that is heard.

### §8. Where the code lives

The contract, the wish and the order, the anchor and the life: `flui_platform::video`. `Video`, `VideoView`, `VideoProgress`: `flui-widgets`. The engines: the capability crate `flui-video`, behind the facade's feature `video`. ADR-0154 §2
makes a crate of a set of permissions and of packages: a video needs the sound and the network, a file dialog neither, and the packages of a web engine are of no use to it. The few lines that put a visual
into a DirectComposition tree are written in `flui-webview` and here: the crate below both has no system code.

### Consequences

- Good, because a playing video costs the interface nothing, and a bar a frame for each pixel it moves.
- Good, because a feed needs no code of the application to stay within memory.
- Good, because what plays is the system's: hardware decoding comes with it where the machine has it, and so do its formats.
- Bad, because the formats differ by system, and an application that needs one everywhere ships H.264 with AAC.
- Bad, because a picture under the interface can not be blurred, turned in perspective or read back (ADR-0577), until option 3.
- Bad, because there is no engine for Linux and Android, which have no native view yet.

### Confirmation

- `flui-platform`, `tests/video.rs`, over a scripted engine: every cause of a stop against every wish and every hold; a start and a stop of the system's; a report from before an order; `play()` at the end
  and while it needs a press; the fifth video that rests beside one that plays unseen; a window hidden and shown with ten; an engine lost with a seek on its way; the anchor in a stall, a slow seek, a round and after a sleep.
- `flui-widgets`, `tests/video.rs`, over a headless clock: a bar under a playing video builds nothing, and its frames are counted against its pixels, none where it is not seen, also in a hidden window; what is seen in a back tab, past the edge of a list, in a hidden window.
- One table of conformance over real players, `flui_platform::testing::video_conformance`, with a film of two seconds of its own, its picture read from the screen: the nightly Windows and macOS lanes. The browser's was there before and has tests of its own in Chrome, where a press lets a held video go, also one that a double tap delays. Safari is a run by hand.
- `flui-widgets`, headless: a page in full screen that comes and goes, each frame has the picture in one place and none has it nowhere, and the placeholder until the picture, also after `load`. The same on Windows and in Chrome by reading the screen.
- On a PC: frames of ours while a video plays and nothing else moves: none. The binary of an application with `video` does not name `mfplat.dll` among its imports.
- `perf/size.toml`: the facade without `video` has no new package.

## Pros and cons of the options

### 1. The system's player under the interface

- Good, because the compositor shows it, on an overlay plane where the display has one.
- Bad, because what is drawn over or around it is bound by the hole (ADR-0577 §2).

### 2. The system's decoder, our composition

- Good, because every effect works on it, and one path serves all systems with ADR-0444.
- Bad, because each picture is a frame of ours: a full page at 60 Hz where nothing else moves.
- Neutral, because it stays open to an application: `ExternalTexture` takes such a surface today.

### 3. The first, lending its picture where it can not be placed

- Good, because a blur, a perspective and a poster of the present picture work, with the player that is there.
- Bad, because each engine has a second output, on three systems, for effects seldom put on a film. It waits for the first who asks.

### 4. A widget, a controller and a listener

- Good, because it is known.
- Bad, because of the table above: a call before `initialize` ends, a position on a timer, a player for each item of a list.

### 5. An own player

- Good, because the formats are the same everywhere.
- Bad, because of patents, of tens of megabytes, and of a decoder without the hardware on each system.

## More information

- [IMFMediaEngineEx::EnableWindowlessSwapchainMode](https://learn.microsoft.com/en-us/windows/win32/api/mfmediaengine/nf-mfmediaengine-imfmediaengineex-enablewindowlessswapchainmode),
  [SetCurrentTimeEx](https://learn.microsoft.com/en-us/windows/win32/api/mfmediaengine/nf-mfmediaengine-imfmediaengineex-setcurrenttimeex)
- [Observing playback state in SwiftUI](https://developer.apple.com/documentation/avfoundation/observing-playback-state-in-swiftui),
  [the reasons a rate changes](https://developer.apple.com/documentation/avfoundation/avplayer/ratedidchangereason)
- [Autoplay in Chrome](https://developer.chrome.com/blog/autoplay), [video on iOS](https://webkit.org/blog/6784/new-video-policies-for-ios/)
- [Media Foundation on Windows N](https://walbourn.github.io/who-moved-my-windows-media-cheese)
