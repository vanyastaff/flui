# ADR-0566: A field marks the words no language of the user knows, and asks for other spellings as its menu opens

- **Status:** Implemented (2026-12-29)
- **Date:** 2026-12-29
- **Related:** [ADR-0154](ADR-0154-capability-crates.md) (decision 3: a handle framework widgets
  name has its marker in the contract crate),
  [ADR-0352](ADR-0352-a-text-field-asks-the-input-method-in-one-value-and-acts-on-its-enter-key-itself.md)
  (`Correction`, which says whether a field is checked),
  [ADR-0492](ADR-0492-a-long-text-is-laid-out-in-blocks-and-an-edit-lays-out-the-blocks-it-touches.md)
  (an edit costs what it touches),
  [ADR-0310](ADR-0310-a-text-decoration-is-drawn-where-its-font-puts-it.md) (the wavy line)
- **Sources:** Chromium's
  [`windows_spell_checker.cc`](https://chromium.googlesource.com/chromium/src/+/ca82da4b11/components/spellcheck/browser/windows_spell_checker.cc)
  and [`spellcheck_provider.cc`](https://chromium.googlesource.com/chromium/src.git/+/main/components/spellcheck/renderer/spellcheck_provider.cc);
  Flutter's [`FlutterSpellCheckPlugin.mm`](https://api.flutter.dev/ios-embedder/_flutter_spell_check_plugin_8mm_source.html);
  [`NSSpellChecker`](https://developer.apple.com/documentation/appkit/nsspellchecker);
  [`spellbook` 0.4.2, measured against Hunspell and Nuspell](https://docs.rs/crate/spellbook/0.4.2/source/docs/compare.md)

## Context and problem statement

A field of FLUI marks no misspelled word on any system, though `Correction` already speaks of "the
spell check's marks". Windows, macOS, iOS and Android each have a checker with the user's languages and
the words the user taught it; a Linux desktop has only the dictionaries of Hunspell on its disk.
Checkers are slow beside a frame, and a field may hold a megabyte (ADR-0492).

How does a field find and show misspelled words, on every system alike, without costing the frame
that shows a typed letter?

## Decision drivers

- A typed letter costs a check of what it touches, whatever the length of the text.
- One rule for what is a mistake, so that a text is not marked on one system and clean on another for a
  reason of FLUI's.
- The user's words and languages are the system's: a second dictionary of FLUI's would have to be taught again.
- The text of a protected field reaches no checker.

## Considered options

1. **The whole text is checked after each edit, with the other spellings of every mistake.** Flutter's
   way: a request holds the whole text and its answer the guesses for each word.
2. **Paragraphs are checked, one request at a time, and the spellings of one word are asked for as its menu
   opens.**
3. **FLUI's own checker on every system**, `spellbook` with dictionaries the application ships.

## Decision

Option 2.

**§1 The contract.** `flui_platform::text::spelling` has `SpellingCapability`, whose handle `Spelling` answers

- `check(text)`: the byte ranges of the words that are misspelled, in order;
- `suggest(word)`: other spellings, the best first, at most eight;
- `learn(word)`: the word goes to the user's dictionary, where the system has one;
- `ignore(word)`: it is no mistake until the application ends.

A listener of `Spelling` hears that a word learned or ignored is right now, and a field asks again. Each answer is a
`Completion`, so no provider may hold the owner's thread. `flui-system` has the
providers; without one a field marks nothing.

**§2 What is a mistake is decided at the seam.** A word is one where no language of the user takes it: a user who
writes in two languages sees no marks over the second. A word with a digit, an address, a name with
`@` and two words marked as one are none. A provider answers what its system says; `Spelling` applies the rest.

**§3 A field checks paragraphs.** It holds the marks of each paragraph, a line of 1 KiB or more cut after a space or
a stop of Chinese and Japanese. A stretch of 1 KiB with neither is data, not writing: it is cut anywhere, and no word
of it is marked. An edit (`TextEdit::between`) moves the marks behind it and leaves the paragraphs it touched
unchecked. One request is out at a time: from the caret's paragraph to the end, then from the start, up to 4 KiB in
one. Of an answer, the part about a paragraph that changed since is dropped. A request unanswered for ten seconds is
given up, its paragraphs stay clean until their next edit, and a late answer to it is dropped, so a checker that hangs
ends no field's marks for good. A letter costs the check of its paragraph, a comparison of the whole text with the one
before (0.3 ms at 1 MB), and the list of all marks is made anew where the text or a mark changed: 1 µs at a hundred
mistakes, 1.6 ms and 3 MB at 190,000 (release build).

**§4 What is shown.** A wavy line under each mark, painted with the composing underline in one list, of which a frame
reads what is in view. Its red is one for every theme and reads on light and dark, as the systems have it. The word the
last edit left the caret at the end of is clean until the caret or the focus leaves it, and one the input method
composes has the underline of the composition alone. A field is checked where its `Correction` is not `Off`, it can be
edited and it is not protected. Protected is a field that hides its text or ever hid it, so that a password shown for a
moment stays unchecked, and one the system may fill in (`Autofill`): an account's name, a password, a code. This is
settled before a new text reaches the field, so an update that brings a secret and hides it shows it to no checker.

**§5 The menu.** A secondary press on a marked word asks for its spellings and opens the menu with them on top, then
"Add to dictionary" and "Ignore". The menu waits for the answer for 150 ms at most, and opens without the spellings
after that. Another press in the field, a key it gets, or the focus leaving it gives a menu that waits up. It opens
for the press that asked for it, by which a window system lets it take the pointer. A choice replaces the word as one
edit, which undo takes back.

**§6 Where the systems are asked.** A UI runtime has one handle, so a word ignored in one field is right in all.

- Windows and Linux: a thread of the checker's own, from the first request to the end of the runtime. Reading a
  dictionary takes up to a third of a second, which the shared lane of a runtime would spend again each time it
  rested. Windows has an `ISpellChecker` for each of the user's languages; Linux has `spellbook` over the Hunspell
  dictionaries on the disk, in the languages of the messages, and writes a word the user teaches into the list Enchant
  shares between applications.
- macOS: `requestCheckingOfString:range:types:options:inSpellDocumentWithTag:completionHandler:`, which checks in
  the system's process and tells the language of a text by itself.
- iOS: `UITextChecker` on the main thread, which UIKit's classes belong to, once per language.
- Android: a `SpellCheckerSession` in the language of its settings. An answer that finds nothing names no question, so
  a session is asked one at a time, and one that owes an answer for five seconds is closed for another. An application
  may not write the user's dictionary there, so the menu offers "Ignore" alone.
- In a browser the page's own editor is not on the screen, and the platform gives a page no checker: the handle is
  refused.

Where each language has a checker of its own, a language judges only the words written in its letters: an English
checker says nothing of a Russian word, and a word is wrong where no language that has its letters takes it. The
letters are the script of a language on Windows, its exemplar characters on iOS, and those of its dictionary on Linux,
where UAX #29 parts a text into words: Thai, Lao, Burmese and Khmer, which it cannot part, are left alone there.

## Consequences

- Good: a letter typed into a long text asks about one paragraph.
- Good: spellings are found for the one word whose menu opens. A check asks for none, but on Android, where it asks for
  one a word, since what a checker does when asked for none is its own.
- Bad: a menu over a mistake may open up to 150 ms after the press.
- Bad: marks appear a moment after the text is shown.

## Confirmation

Tests of the seam's rules over a scripted checker, of the paragraphs over random edits (the marks equal those of a
check of the whole text), and of each provider where it can run.

## Pros and cons of the options

- **Option 1.** Good: no state. Bad: a letter costs a check of the whole text, and guesses are the dearest part of a
  checker (Chromium has a switch to ask for them on demand).
- **Option 3.** Good: the same words everywhere. Bad: the user's own words are missing, megabytes of dictionaries
  ship with each application, and `spellbook` calls itself alpha.
