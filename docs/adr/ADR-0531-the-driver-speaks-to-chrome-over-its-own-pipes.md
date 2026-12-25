# ADR-0531: The driver speaks the DevTools protocol to Chrome over two pipes it alone holds

- **Status:** Implemented (2026-12-24)
- **Date:** 2026-12-24
- **Supersedes:** [ADR-0238](ADR-0238-flui-driver-protocol.md) §12 only (ChromeDriver as an outside tool, and the one network client its fetch was)
- **Related:** [ADR-0288](ADR-0288-the-development-agent-is-one-sans-io-service.md) (§6: `flui run --agent` reaches a page over the same pipes), [ADR-0239](ADR-0239-every-debug-app-hosts-the-driver-agent.md) (§3: the page's export)

## Context and problem statement

`flui-driver`'s Chrome lane starts a ChromeDriver, which starts Chrome, and speaks WebDriver BiDi to it over a WebSocket. ChromeDriver
listens on a port of the loopback and asks for no secret: `/session` of its WebSocket starts a program that any process of the machine names,
as the user who runs the tests, for as long as they run (seen with ChromeDriver 159). It has no option that closes that. On Windows the
Chrome it starts listens on a second port.

It also has to match the installed Chrome. That costs a table of versions, a fetch over HTTPS, an archive reader and a cache checked by
digest: the only network client the driver has. For this the lane uses a dozen commands.

`flui run --agent` already drives Chrome over the two pipes of `--remote-debugging-pipe`, on Linux and macOS.

How does the driver reach Chrome, on each system it runs on, with nothing else able to?

## Decision drivers

- Nothing of a run listens on a port but the server of the app's own page.
- Input stays trusted: the page sees the events of a person's devices.
- A browser never outlives the driver, however the driver ends.
- A session ends in bounded time, whatever the browser or the page does.
- A host with Chrome needs nothing else, and the driver reaches no network.

## Considered options

1. The DevTools protocol over Chrome's own pipes.
2. ChromeDriver, better hidden.
3. WebDriver BiDi over the pipes, through the `chromium-bidi` mapper in a tab.

## Decision

Chosen option: 1, because it is the only one with no listener and no second program, and the commands it needs are few.

**§1 The start.** `flui_driver::browser` starts Chrome with `--remote-debugging-pipe` and the two pipes. On Unix Chrome reads descriptor 3 and
writes descriptor 4, where a shell that becomes the browser puts them; `flui run --agent` builds its command by the same function. On Windows
`--remote-debugging-io-pipes=<read>,<write>` names the child's two ends as well, which are inheritable for the time of the one call that
starts it. Another process this one starts at that instant takes them too, and that is survived (§2), not excluded. The start owns the rest
of the command line and a new profile directory, removed after the browser ended: the browser joins no profile of the user's, opens nothing
over the network of its own accord, asks for no keychain and slows no timer of a tab nobody sees.

`flui run --agent` keeps its transport, one thread that waits with a deadline, and its port on Windows (`docs/gaps.md`).

**§2 Two threads and one record of the answers awaited.** One thread writes what the callers hand over, one reads, and both block, so a message
is taken the moment it comes. What they share is one value: the commands awaited by number, and the first reason the session broke.

- A command is counted before its first byte goes, and refused past 64 of them or 96 MiB waiting. One whose deadline passed counts no more, and is
  not sent if none of it was.
- The first break answers every caller at once: the browser's end, a refused read or write, or a write that took nothing for 5 s, which the
  next caller to give up notices.
- The session ends the threads, not the end of a pipe alone. It ends the browser, and on Windows cancels the blocked call of each thread until
  the thread is gone, since another process may hold the other ends.
- A message read is at most 96 MiB; a longer one is skipped as it comes. One written is held under the 100 MiB Chrome takes.

**§3 The lane holds the state of its devices.** The DevTools protocol takes each event with the state around it, which ChromeDriver kept. The
lane keeps it as one value: the keys down, the buttons of each pointer and where it is, the count of clicks, the contacts by number, the
composition. That value turns an event into its command and sends nothing, so `Lane::check` refuses what cannot be sent before the first event
of a sequence. It changes once Chrome answered.

- **Keys.** A key has the name, the code, the key code and the place of a US keyboard, and with Shift down the character Shift gives it. A
  capital sent alone carries Shift's bit and no key of its own. A character no key carries is sent with its name and its text. While Control or
  Meta is down a key carries no text, so it is a shortcut and types nothing.
- **A second press** of a held key is a repeat (`autoRepeat`), which a page tells from a press.
- **Text** goes a grapheme cluster at a time. A cluster of one character is a press and a release. Chrome refuses a key with a longer text, so
  that cluster is inserted with `Input.insertText`, as an input method commits it. Text while Control, Alt or Meta is down is refused: half of
  it would be shortcuts.
- **Clicks.** A press counts on from the one before when it is of the same pointer and button, within 2 CSS pixels, in the same sequence and
  with at most 500 ms of its pauses between them; otherwise it is the first. The time is the sequence's, not the clock's, so a slow machine
  counts the same. A release has the count of its press.
- **Positions** and wheel distances are fractions of a CSS pixel, never rounded.

**§4 A release lets go of what is recorded, and of nothing else.** Nothing but the lane drives that browser, so its record is the truth. Every
release is written at once and awaited against one deadline: a key by its own, a button where its pointer is, the contacts by one cancel.
What a command without an answer may have pressed is released with them. What Chrome refuses is `ReleaseFailed` and names what stays held; that
no contact is down is no failure.

While a composition is open, a key, text and a press are refused by name: an input method takes them itself, and sent past it Chrome leaves
the composition open for a key, and for a press ends it or not by where it lands. So the record knows whether one is open, and a composition is
cancelled only while it is: cancelled later, the empty text would delete what the field has selected. One whose answer never came is named as
possibly open and left: the next change of focus commits it.

**§5 A document's end is the end of what it held.** The top document replaced, a renderer that crashed and a closed tab each empty the record, but for a contact,
and answer the commands of that document at once, with that reason. A release into no document succeeds.
A sequence is for the document it began in: once that is gone, what it has left to press is refused with the reason, and never reaches the next
one; a key's release alone succeeds, for the key is up. A contact is Chrome's own and outlives the document: the next one hears of no other until it is
cancelled there, which the lane does at the release or before its next input.

**§6 The page is reached as `flui run --agent` reaches it.** The launch object is a script evaluated in each new document, which installs
nothing in a document of another origin. The app's lines come through a binding, and count only from the main world of the top document of the
app's origin, by its execution context: a page can read the name of a binding, so the name protects nothing. A dialog the page opens
(`alert`) would block it for good; it is dismissed and told in the log. A screenshot is clipped to the canvas in the document, scrolled or not.

**§7 ChromeDriver goes.** With it go `ChromeDriverSource`, `Launch::chromedriver`, `Driver::attach_page` (it took the address of a ChromeDriver's
session), the fetch, its cache, and the crates `ureq`, `zip` and `tungstenite` of `flui-driver`. `FLUI_CHROME` still names another Chrome.
The tests of late, oversized and missing answers run against a scripted browser behind a pair of pipes.

### Consequences

- Good, because no process of a run can be asked for anything by another process of the machine, on Windows too.
- Good, because a host needs Chrome alone, and a new Chrome cannot be ahead of its ChromeDriver.
- Good, because the driver has no network client left.
- Bad, because the key table and the state of the devices are ours to keep right.
- Bad, because the DevTools protocol promises less stability than WebDriver. Puppeteer and
  Playwright rest on the same input commands.
- Neutral, because the lane drives Chrome and the browsers built on it, as before.

### Confirmation

- `chrome_browser::the_web_input_scenario_runs_in_headless_chrome` over the pipes, every night on Linux, on the page `flui build web`
  makes of `examples/scenario_page.rs`; the rest of `chrome_browser::*` there, on Windows and on macOS.
- Each rule of Chrome the lane rests on is held by a real Chrome too: contacts lifted one at a time, a cluster of each length, a double click, a
  key repeated, and the release after each.
- A real Chrome started by the driver, and the system's table of listening sockets with none that its processes own.
- Tables of `chrome_lane::*`: each event as its command in the state before it, and the state after.
- A scripted browser behind a pair of pipes that stops reading, never answers, answers late, or ends: each caller hears of it in bounded time.
- `deny.toml` refuses `ureq`, `tungstenite`, `reqwest` and `hyper` among the driver's dependencies.

## Pros and cons of the options

### 1. The DevTools protocol over Chrome's own pipes

- Good, because only the process that started the browser can speak to it, and the browser ends with it.
- Bad, because the state of the devices moves into the lane.

### 2. ChromeDriver, better hidden

- Good, because it keeps the state of the devices.
- Bad, because its WebSocket ignores `--url-base`, so nothing hides it from a process that scans the ports.
- Bad, because every release of Chrome needs a release of it on the host.

### 3. WebDriver BiDi over the pipes, through the `chromium-bidi` mapper in a tab

- Good, because the protocol is a standard one, and Firefox speaks it.
- Bad, because the mapper is several hundred kilobytes of JavaScript, run in a tab beside the app under test, for a dozen commands.
- Bad, because an input method still needs the DevTools protocol under it.

## More information

- Chrome's end of the pipes: `content/browser/devtools/devtools_pipe_handler.cc` of `chromium/src`; it takes messages up to 100 MiB and shuts the
  browser down when its read end closes.
- The Windows form is in use in [Aspire](https://source.dot.net/Aspire.Hosting.Browsers/BrowserLogsPipeBrowserProcessLauncher.Windows.cs.html):
  read handle first, write handle second.
- Measured on Chrome 159.0.8154.112 on Linux: mouse, pen, two contacts, keys, a repeat, Control and Shift with a key are trusted events with
  user activation; a key event takes at most three UTF-16 units of text (`Invalid 'text' parameter` past that); an empty composition with none open
  deletes the selected text; an input command to a crashed page may never be answered; Chrome is gone 0.15 s after its pipes close.
- Revisit when Chrome speaks BiDi itself over its pipes.
