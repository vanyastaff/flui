# ADR-0597: A web page is an object the application holds, a widget shows it, and it may do nothing nobody named

- **Status:** Accepted (2026-12-29)
- **Date:** 2026-12-29
- **Related:** ADR-0577 (the native view a page is shown in), ADR-0154 (capability crates), ADR-0360 (what the
  launcher opens), ADR-0280 (the address type `HttpUrl`)

## Context and problem statement

ADR-0577 lets the interface show a view of the system, and nothing in FLUI makes one. The first need is a web page:
help, terms, an article, a report, a map a service draws. The gallery held the code for three systems, 330 lines for Edge alone, and
each application would write it again. A sign-in is not such a need: Google refuses embedded views and RFC 8252 §8.12
forbids them, so it goes to the user's browser by the launcher.

In scope: what an application holds, what the widget is, where the code of each engine lives, what a page may do. Out: files the
application ships as a page, downloads, printing, a page's window without one of ours.

What others learned:

- SwiftUI replaced its wrapped view in 2025 by `WebPage`, an observable object with the address, the title and the progress, and
  `WebView(page)`, which shows it.
- Tauri judged from the address whether a page was the application's own: a remote page on a host whose first label matched the
  application's scheme passed for local and reached its commands (CVE-2026-42184); a frame of another origin did before it (CVE-2024-35222).
- `webview_flutter_windows` opened Edge's menus at an offset, drops events nobody listens to and refuses a call made before
  `initialize()` ends.

The question: what does an application write to show a page, and what keeps the page from the application?

## Decision drivers

- A page is shown by two lines, and its title and address are read as any other state is.
- A page may be a stranger's. What it may do is nothing until the application names what.
- A page that leaves the screen for a tab or a scrolled list keeps its text, its place and its history where the engine can keep them.
- What an engine cannot do is told by a type and not found by a user.
- An application that shows no page links no engine, and a decision is made once and not in each engine.

## Considered options

1. An object in `flui-widgets` over a contract in `flui-platform`, a widget that shows it, the engines in a crate of their own.
2. The same with the engines in `flui-system`.
3. A widget with callbacks (`on_title`, `on_load`) and a controller for commands, as Flutter and Compose have.
4. The crate `wry` as the engine.
5. A page as a program beside the application, with commands on both sides, as Tauri has.

## Decision

Option 1, because the page outlives the widget that shows it and nothing of an engine reaches an application that has no page.

### §1. The object and the widget

```rust
// in `create_state`
let help = WebPage::open(ctx, HttpUrl::try_new("https://flui.rs/help")?, WebPageRules::new());
// in `build`
WebView::new(&help).placeholder(Spinner::new())

help.shown().get(ctx);        // Told<WebContent>: WebContent::{Address(HttpUrl), Text}, of what is shown and not of what was asked for
help.title().get(ctx);        // Told<Rc<str>>
help.can_go_back().get(ctx);  // Told<bool>, as can_go_forward
help.loading().get(ctx);      // Loading::{Idle, Started, Finished, Failed(why), Refused(address)}
help.engine().get(ctx);       // PageEngine::{None, Making, Live, Lost(why), Refused(Unsupported), Unguarded}
help.load(url); help.show_text(html); help.go_back(); help.go_forward(); help.reload(); help.stop();
```

Each fact is a signal of its own, so a widget that shows the title is not built again for the progress. A fact the engine never tells is `EngineValue::Never`, one not told yet `EngineValue::NotYet`.

A command is a change of state and not an entry of a queue: a page has one target, the address or the text asked for last, and an engine that has come takes
that one. Nothing is loaded before the page is first shown. Back, forward and stop reach a live engine and are nothing otherwise. `load`,
`show_text` and `reload` of a page whose engine was lost ask for another, at once where a widget shows the page and at the next showing otherwise. A page lost
while it rested gets one at its next showing with no command, and takes its target, not the address it was at. One lost while it was shown stays `Lost` until a command, so that a page
that kills its engine is not loaded in a loop. A reload of
a text, or of an address that failed, is the target asked for again, since engines reload a text as an empty page. A text the page went back to is not its target: a reload leaves that one as it is, and is no refusal. WebKit keeps no text in its history: back leads past one there, and from one to the page that was shown before it.

### §2. One place at a time, and one owner of it

The engine's page is made as the object is first shown and goes with the object. The `WebView` mounted last has the page. Another one of the same page builds its
placeholder and no `NativeView`; it builds one, with a new key, once it is the last mounted, or once the engine was made anew. Each taking of the page has a key of its own, also where the first widget gets the page back before it was built without it: a native view is mounted once and its end is final (ADR-0577 §5).

A widget follows who has the page by a signal of its own window, so a page that the state of one window opened is shown in any other. The facts are signals of the state that opened the page;
another state reads them by `WebPage::shared_with(ctx)`. A window that makes no view, or loses one, says so to the widget, and the widget to the page (`PageShowing::went`). In a window without native views that widget leaves the page to the others, and the page is refused where there is no other; a view that was lost for another reason is a page lost in sight (§1).

The contract crate has the only `MountedNativeView` of a page, and it carries the number of its placing. A window drops its view a frame after the page has gone
elsewhere, so the drop of an older placing does nothing, and of the present one places the page nowhere. A page placed nowhere rests: hidden, muted and, where the
engine can, suspended.

| Engine | A page that rests |
|---|---|
| WebView2 | under a hidden window of the crate's own, which it goes to before its container goes and as its window closes |
| WKWebView | held with no parent; the system may end its process, which is a page lost while it rests (§1) |
| `iframe` | in a hidden element of the document, where `moveBefore` puts it with its page. A browser without that (Safari) ends the page of a frame that moves, which is one lost while it rests. The old frame goes before a new one comes, so that no address is loaded twice at once. Its sound goes on: a page of another origin cannot be muted |

### §3. Nothing is allowed until named

The rules are plain data (`WebPageRules`), and one function of the contract crate decides by them.

**Where it goes.** The main frame stays in the allowed origins: those the application asked for, those a redirect of the application's own load led to, and those the rules name. The set
grows for as long as the object lives and passes to a new engine, so that back never leads to a page that is refused. An origin is compared by scheme, host and port of an `HttpUrl`; what is no `HttpUrl` (`javascript:`, `data:`,
`blob:`, another program's scheme) goes nowhere, and so does the rest, with one exception: a link the user pressed goes to the user's browser, once a second at most. Only a link:
a form would be sent there without what was typed into it. On WebView2 a pressed navigation may be a script's, and goes as a link does, at the same rate. An engine that cannot tell a pressed link says so, and there it goes nowhere. A window a page asks for
opens none and is asked as that navigation of the main frame, so that a link with `target="_blank"` is a link; a form that asks for one, by whatever name, is sent from the page itself, as WebView2 names no form that asks for a window (one in a shadow root that the page's HTML declares is not seen, and goes as a link does). One that is refused leaves alone what the application asked for. A redirect of a pressed link is that link. The frames inside a page are the page's own matter.

`Loading::Refused` is of the application's own target and its redirects alone. What a page tried later and was refused leaves `loading` as it was and is counted in `WebPage::refusals()`, with the last address.

**What it says.** The application hears a page through `WebPageRules::hears(origin)`, and `WebPage::on_message` is called with each message at a turn of the owner, where it may write the application's state, for as long as the state that opened the page, or had it shared with itself, is mounted. A message names its origin in the contract's own word (`HttpUrl::origin`), the same on every engine, so that the application compares it whole. At most 64 of at most 64 KiB wait for a callback, and those dropped are counted. A page whose rules name no origin has no channel at all, on every engine. Where some origin is named, WebView2 closes the channel for each document whose origin is not; WKWebView and the `iframe` keep it open. Every message is checked for its frame, its origin and its size.
There are no commands a page could name. The page speaks by what each engine gives it (`chrome.webview`, `webkit.messageHandlers.flui`, `parent.postMessage`, all three with a text): FLUI adds no name of its own, since it can put none into the page of an `iframe`.

**Text shown as a page** has an origin of nobody's on every engine, is not heard, and is at most 2 MB, the least of the engines'.

**What an engine does by itself** is off: windows, downloads, printing, files dropped on it, the browser's keys, permissions, developer tools. Script dialogs answer as if dismissed, but for the one by which a page would keep the application from leaving it (`beforeunload`). A server that asks for a name or a certificate is answered with none, and one whose certificate is not to be trusted is a failure without a way around it. An engine without a switch for one of these has it taken from the page's scripts before they run: `print` on both, `showSaveFilePicker` on Edge. The engine's menu keeps what a reader does with a page: back, reload, copy, paste, a word's spelling. A file field still opens the system's chooser where the engine has one, and what the user picks there is the user's to give; the engine of macOS has none, and nothing opens there. WebKit has no public switch for a file dropped on iOS, for a frame that asks for its cookies and for a picture of the screen, and none before 2026 for the location: a script that runs before the page's own refuses them.

**An engine that does not ask where a page goes** says so (`asks_where_a_page_goes`), and it shows a page only under
`WebPageRules::anywhere()`, by which the application says that the page may go to any address; any other page is `PageEngine::Unguarded` there. The browser's `iframe` is such an engine. Its `sandbox` leaves out the top window, popups and downloads. It guards nothing from a page at the application's own address, which is the application's own code there: what others write is shown from another origin. The address, the title, the history and a failure are never told there.

### §4. What an engine implements

```rust
pub trait WebPageEngine: 'static {
    fn asks_where_a_page_goes(&self) -> bool;
    fn open(&self, end: EngineEnd) -> Box<dyn EnginePage>;
}
pub trait EnginePage: 'static {
    fn go(&self, to: &PageTarget);
    fn step(&self, step: PageStep);                   // Back, Forward, Reload, Stop
    fn place(&self, at: Option<NativeViewMounting>);  // `None`: it rests
    fn labelled(&self, label: &str);                  // for a screen reader
    fn resized(&self, size: Size<f64>, scale: f64);
    fn moved(&self, origin: Point<f64>);
    fn focus(&self, from: FocusSide);
    fn message(&self, message: &NativeViewMessage) -> Option<isize>;
}
```

The methods take `&self`: an engine may run a loop of the system's inside `message`, and a turn of the owner in it calls `go`.

`EngineEnd` is the page's end that the engine holds. It is told `made` or `refused` first, and the object calls neither `go` nor `step` before `made`, so that no engine keeps commands of its own. Where the page is, and how large, it is told from the start.

- **A question**, answered in place and by the rules alone, with no code of the application: `may_go(to: GoingTo, by: GoingBy) -> Go(NavigationId, PageChannel) | Stay`. The end gives
  the number, since engines do not say which of their navigations a call of ours began. The application's own is known by its address, which is that of a target the engine was handed and did not ask about yet. It may ask turns later, so the page keeps what it handed over, in order: what the engine asks of a target that was given up since stays. `to` is an address or `Text`: an engine asks `Text` for the start its own text call reports, allowed once
  for each text it was handed, and by `History` once there was one. `by` is `Link { pressed }`, `Form`, `Redirect(of)`, `History`, `Reload` or `Other`, which is a script's and what the engine cannot tell.
- **What became of a navigation:** `began`, `committed` and `ended` (`Finished`, `Failed` or `GivenUp`), with its number. `loading` follows the newest that began: a report of an older one is dropped, one let go before the end of another was told begins after that, and a `Go` that no `began` follows (a link to a place in the same document) changes nothing.
- **Facts**, with no number, since a page changes its address and its history by a script without a navigation: one snapshot, overwritten whole, told once a turn.
- **`heard`, `lost`**, each delivered.

The reports settle at a turn of the owner and never inside the engine's callback, which comes in the middle of a call of ours. So does the opening of the browser.

What each engine proves, which its tests hold:

| | WebView2 | WKWebView | `iframe` |
|---|---|---|---|
| the main frame spoke | the event of the page and not of a frame | `frameInfo.isMainFrame` | `event.source` is the frame's window |
| the origin that spoke | `Source` of the message | `frameInfo.securityOrigin` | `event.origin` |
| a redirect | `IsRedirected` | from macOS 27 and iOS 27, an action of the navigation that is on its way (`mainFrameNavigation`). Before them nothing public tells at the question: the action is let go unasked while a navigation has begun and not committed, and asked about as soon as the engine says what it was. `didReceiveServerRedirectForProvisionalNavigation` is a redirect, `didStartProvisionalNavigation` a navigation of the page's own; one that may not go is stopped there. The engine's own upgrade of an address to `https`, which neither tells ([WebKit 246529](https://bugs.webkit.org/show_bug.cgi?id=246529)), is off (`upgradeKnownHostsToHTTPS`) | nothing |
| a pressed link | `IsUserInitiated`, a script's on a press too | a navigation of the type `linkActivated` | nothing |
| a form | a pressed navigation whose `RequestHeaders` name a `Content-Type`; nothing documents it, so a row holds it ("a form opens no browser") | `formSubmitted` | nothing |

### §5. Where the code lives

The rules, the types, the traits and the state of a page: `flui_platform::web_page`, since a widget names the handle (ADR-0154 §3). `WebPage` and `WebView`: `flui-widgets`. The
engines: a capability crate of their own, `flui-webview`, whose permission is the network's. The facade has it behind the feature `web-page`.

Edge keeps cookies in the application's folder, `%LOCALAPPDATA%\<id>\web-page`; the pages of an application without an identifier are private and leave none, since the folder is every such application's. Windows without Edge's runtime answers `NotOnThisDevice`. A system whose engine is not built answers `NotYetOnThisHost`.

### Consequences

- Good, because a page in a tab, a sheet or a list is the same page when it is shown again.
- Good, because the rules and the life of a page are tested without an engine, and an engine decides nothing.
- Good, because a page nobody named anything for neither leaves its origins nor reaches the application, or is not shown.
- Bad, because a page that needs the camera, a download or a popup needs a further decision, each a permission named in the rules.
- Bad, because in a browser the application has to say `anywhere`, and in one without `moveBefore` a page hidden for a tab loads anew.
- Bad, because an application on Windows needs Edge's runtime, which Windows 10 may lack.
- Bad, because a refused address may have been asked for once: on a WebKit before 2026 a refused redirect is stopped on its way (§4). WebView2 sends a `GET` while it waits for the answer, and the engine answers that one with nothing, so that a link good for one time is left to the user's browser.
- Neutral, because cookies are kept in the application's own directory on Windows and in its container on Apple: a choice of another store waits until one is asked for.

### Confirmation

- `flui-platform`, `tests/web_page.rs`: a table of where a page may go (a redirect, a second load and back, a link pressed and not, a form, a script, another port, a scheme that is no web's, a second opening within a second) and a table of what is heard (an origin not named,
  a frame, a long text, the sixty-fifth message).
- The same file, over a scripted engine: a command before the engine and after its loss, a late report of a navigation that was replaced, a page handed on and back, an engine that refuses, that dies and that panics.
- `flui-widgets`, `tests/web_page.rs`: what a fact builds, a page that outlives its widget, two widgets of one page, a page of one window's state shown in another, a message to the application, a window without native views.
- One table of conformance, `flui_platform::testing::web_page_conformance`, over real pages of two servers of its own, that every engine that asks where a page goes runs through: Edge on the nightly Windows lane, WKWebView on the macOS lane. The `iframe` asks nothing and has tests of its own in Chrome (`crates/flui-webview/src/web/tests.rs`).
- `perf/size.toml`: the facade without `web-page` has no new package.
- Rows in `platform-parity.toml` for each host.

## Pros and cons of the options

### 1. An object, a widget, a crate for the engines

- Good, because what must outlive the widget has an owner that does.
- Good, because the permission and the packages of a web engine are seen in the application's manifest.
- Bad, because an application holds two things for one page.

### 2. The engines in `flui-system`

- Good, because there is no new crate.
- Bad, because `webview2-com` and WebKit would come with a file dialog.

### 3. A widget with callbacks and a controller

- Good, because it is what a Flutter developer expects.
- Bad, because the page goes with the widget, and each of those packages has a workaround that keeps it (`AutomaticKeepAlive`, a cached state).
- Bad, because an event nobody listens to yet is lost, and a command before the engine is refused.

### 4. `wry`

- Good, because it covers five systems.
- Bad, because it makes a child window on Windows, which lies over the interface (refused in ADR-0577 §4), and its Linux page needs a GTK window.
- Bad, because its rule for who may speak is the address compared by the embedder, the place of the defects above.

### 5. A program beside the application

- Good, because the interface can be the page.
- Bad, because the interface is FLUI's, and a page that can name commands is what an attacker looks for.
