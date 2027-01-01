# ADR-0645: A window says that it holds unsaved work, and a browser asks before it goes

- **Status:** Implemented (2027-01-01)
- **Date:** 2027-01-01
- **Related:** [ADR-0259](ADR-0259-close-guard-close-reasons-and-flush-registry.md) (the holds this reads; a
  page still refuses no close), [ADR-0260](ADR-0260-session-end-flushes-before-it-tears-down.md) (what is written
  as a page is hidden), [ADR-0254](ADR-0254-window-contract.md) (verbs of a window beside its
  commands)
- **Sources:** `nsh` at `04b94662e8cf`, `exact` at `c92bab5ee7c1`

## Context and problem statement

A user types into a page of FLUI, closes its tab, and what was not written is gone with no word. On a desktop the
close guard holds the window; a page cannot be held: `pagehide` only tells. A browser asks its user when a listener of
`beforeunload` wishes it, but a page that listens may be kept out of the back/forward cache, which is why FLUI used the
event nowhere. Who tells the browser to ask, and when?

## Decision drivers

- An application says once what it holds; the question of each system follows from it.
- A page that holds nothing goes back and forward from the cache as before.
- `beforeunload` is answered at once, in the event; no turn of the owner runs in it.

## Considered options

1. The window is told whether its content holds anything, from the holds of its close guard; each system shows that in
   its own way.
2. The application switches a listener on, as `nsh` does with `quitOnRequest` (`nsh.js:14586`), or writes the listener
   itself, as in `exact` (`web/src/events.rs:198`).
3. The page listens always and decides in the event.
4. Nothing: the flush as the page is hidden is enough.

## Decision

Chosen option: 1, because the fact is there already. A widget holds its window while work runs or waits for a decision
(`CloseGuard::hold`, `CloseGuard::require_decision`), and a `Persisted` document does so by itself while an edit is not
written. A second switch is one an application forgets.

### §1 The window is told, not asked

`PlatformWindow::mark_unsaved_work(held)` tells a window that its presentation came to hold something, or holds nothing
any more. It is no `WindowCommand`: no application gives it, so it has no capability to ask for and no place in a
recording. A change of the holds signals the owner (`LifecycleEvent::HoldsChanged`), its settle answers the change once
(`SettledClose::unsaved_work`), and the runner tells the window on its turn. A hold taken and let go between two turns
tells nothing.

### §2 What each system does with it

- **A browser** asks before the page goes. The listener of `beforeunload` is there only while a window of the page
  holds something, so the cache keeps every other page. The browser asks in its own words, and only a user who touched
  the page.
- **macOS** puts the dot in the close button (`setDocumentEdited:`).
- **Windows, Linux, iOS and Android** have no such mark, and do nothing. Their guard holds or flushes as it did.

`CloseGuard::can_veto` still answers `false` in a browser: the user decides there, and the application hears of a page
that went through `pagehide` alone.

### Consequences

- Good, because an application that holds its window on a desktop is asked for in a browser with no line more.
- Good, because a saved document leaves no listener behind.
- Bad, because a phone that ends a page in the background asks nobody; there only the flush helps.
- Bad, because a page that holds something is asked about whatever sends it away, its own reload included; the one of
  `flui run` waits for the next build when the user stays.
- Bad, because the application cannot put words of its own into the browser's question.

### Confirmation

`a_window_says_whether_its_content_holds_work` (a row of `close_conformance`, run on the kit's host and on the runner),
`a_hold_whose_signal_panics_is_not_left_behind` (`flui-view`),
`a_restart_takes_back_the_kept_windows_mark_of_unsaved_work` (`flui-app`) and
`the_page_asks_before_it_goes_while_it_holds_work` (`flui-native`, in Chrome). The dot of macOS waits for a Mac, as the
parity row says.

## Pros and cons of the options

### 1. From the holds

- Good, because one fact serves the veto of a desktop, the mark of macOS and the question of a browser.
- Bad, because taking a hold and letting it go each wake the owner, and each change told wakes it once more, also where
  the system shows nothing.

### 2. A switch of the application

- Good, because nothing is asked that the application did not name.
- Bad, because it is forgotten on one host while the other is tested, or left on after the work is saved.

### 3. A listener always there

- Good, because there is nothing to switch.
- Bad, because every page of FLUI may lose the back/forward cache for the few that need the question.

### 4. The flush alone

- Good, because nothing is asked.
- Bad, because it writes what was published, not what the user has not finished, and a write to a server may not end.
