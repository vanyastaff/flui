//! How much text the platform wrote into a presentation's fields: what its locks on the focused
//! store left there, and nothing of what the application wrote itself.

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_interaction::testing::InMemoryTextStore;
use flui_interaction::text_input::{
    TextInputBackend, TextInputClient, TextInputOwner, WrittenText,
};
use flui_platform::ImeEvent;
use flui_platform::text::store::{
    Composition, CompositionEnd, DEFERRED_LOCK_CAPACITY, LockGrant, LockTiming, TextChange,
    TextStore, TextStoreEdit, TextStoreHost, TextStoreHostError, TextStoreObserver,
    utf16::{Utf16Offset, Utf16Range},
};

/// A platform that keeps the store it is told to focus, and ends a composition or, where it answers
/// `leaves`, leaves it to the presentation.
#[derive(Default)]
struct Platform {
    focused: RefCell<Option<Rc<dyn TextStore>>>,
    leaves: Cell<Option<Result<CompositionEnd, TextStoreHostError>>>,
    shown: Cell<u32>,
}

impl Platform {
    /// Edits the focused store as the platform does.
    fn edit(&self, edit: fn(&mut dyn TextStoreEdit)) {
        let store = self.focused.borrow().clone();
        let _ = store
            .expect("a field is focused")
            .request_lock(LockGrant::read_write(edit), LockTiming::Sync)
            .expect("nothing else holds the store");
    }

    fn knows(&self, store: &Rc<dyn TextStore>) -> bool {
        let focused = self.focused.borrow();
        focused
            .as_ref()
            .is_some_and(|focused| Rc::ptr_eq(focused, store))
    }
}

impl TextStoreHost for Platform {
    fn focus_store(&self, store: Option<Rc<dyn TextStore>>) {
        self.focused.replace(store);
    }

    fn complete_composition(
        &self,
        store: &Rc<dyn TextStore>,
    ) -> Result<CompositionEnd, TextStoreHostError> {
        if !self.knows(store) {
            return Err(TextStoreHostError::NotFocused);
        }
        if let Some(answer) = self.leaves.get() {
            return answer;
        }
        self.edit(|session| compose(session, None));
        Ok(CompositionEnd::Committed)
    }

    fn show_keyboard(&self, store: &Rc<dyn TextStore>) {
        assert!(self.knows(store), "asked about the store it was told of");
        self.shown.set(self.shown.get() + 1);
    }
}

fn range(start: usize, end: usize) -> Utf16Range {
    Utf16Range::try_new(Utf16Offset::new(start), Utf16Offset::new(end)).expect("ordered")
}

fn compose(session: &mut dyn TextStoreEdit, over: Option<Utf16Range>) {
    let composition = over.map(|range| Composition {
        range,
        hides_caret: false,
    });
    session.set_composition(composition).expect("in range");
}

fn replace(session: &mut dyn TextStoreEdit, over: Utf16Range, text: &str) {
    let _ = session.replace(over, text).expect("in range");
}

fn insert(session: &mut dyn TextStoreEdit, text: &str) {
    let _ = session
        .insert_at_selection(text)
        .expect("the caret is in the text");
}

/// The field holds "ab" with the caret at its end; each row is the locks of one act and how many
/// code units they wrote, as a person would count what they typed.
#[test]
fn what_the_platform_wrote_is_counted_once_it_is_committed() {
    type Lock = fn(&mut dyn TextStoreEdit);
    let rows: [(&str, &[Lock], u64); 15] = [
        (
            "a character, and one outside the basic plane",
            &[|field| insert(field, "x"), |field| insert(field, "😀")],
            3,
        ),
        (
            "a word over a longer one",
            &[|field| replace(field, range(0, 2), "é")],
            1,
        ),
        ("a deletion", &[|field| replace(field, range(0, 2), "")], 0),
        (
            "an edit out of range",
            &[|field| {
                field.replace(range(7, 9), "xy").expect_err("past the end");
            }],
            0,
        ),
        (
            "a composition committed as another text",
            &[
                |field| {
                    replace(field, range(2, 2), "ni");
                    compose(field, Some(range(2, 4)));
                },
                |field| {
                    replace(field, range(2, 4), "nihon");
                    compose(field, Some(range(2, 7)));
                },
                |field| {
                    replace(field, range(2, 7), "日本");
                    compose(field, None);
                },
            ],
            2,
        ),
        (
            "a composition let go as it stands",
            &[
                |field| {
                    replace(field, range(2, 2), "한");
                    compose(field, Some(range(2, 3)));
                },
                |field| compose(field, None),
            ],
            1,
        ),
        (
            "a composition cancelled",
            &[
                |field| {
                    replace(field, range(2, 2), "ni");
                    compose(field, Some(range(2, 4)));
                },
                |field| {
                    replace(field, range(2, 4), "");
                    compose(field, None);
                },
            ],
            0,
        ),
        (
            "one syllable committed as the next is composed",
            &[
                |field| {
                    replace(field, range(2, 2), "한");
                    compose(field, Some(range(2, 3)));
                },
                |field| {
                    replace(field, range(2, 3), "한");
                    replace(field, range(3, 3), "ㄱ");
                    compose(field, Some(range(3, 4)));
                },
            ],
            1,
        ),
        (
            "a word that stood there, composed and grown by a letter",
            &[
                |field| compose(field, Some(range(0, 2))),
                |field| {
                    replace(field, range(0, 2), "abc");
                    compose(field, Some(range(0, 3)));
                },
                |field| compose(field, None),
            ],
            1,
        ),
        (
            "a word that stood there, composed and turned into another",
            &[
                |field| compose(field, Some(range(0, 2))),
                |field| {
                    replace(field, range(0, 2), "日本語");
                    compose(field, None);
                },
            ],
            3,
        ),
        (
            "a selected word typed over with itself",
            &[
                |field| replace(field, range(0, 2), "a"),
                |field| insert(field, "b"),
            ],
            2,
        ),
        (
            "a composition committed in parts by one lock",
            &[
                |field| {
                    replace(field, range(2, 2), "nihon");
                    compose(field, Some(range(2, 7)));
                },
                |field| {
                    replace(field, range(2, 4), "日");
                    replace(field, range(3, 6), "本");
                },
            ],
            2,
        ),
        (
            "a composition of which a lock commits the start",
            &[
                |field| {
                    replace(field, range(2, 2), "きょうは");
                    compose(field, Some(range(2, 6)));
                },
                |field| {
                    replace(field, range(2, 5), "今日");
                    compose(field, Some(range(4, 5)));
                },
            ],
            2,
        ),
        (
            "a word committed as an older one is composed",
            &[|field| {
                insert(field, "xyz");
                compose(field, Some(range(0, 2)));
            }],
            3,
        ),
        (
            "a composition and the letter before it, replaced together",
            &[
                |field| {
                    replace(field, range(2, 2), "ni");
                    compose(field, Some(range(2, 4)));
                },
                |field| {
                    replace(field, range(1, 3), "x");
                    compose(field, Some(range(2, 3)));
                },
                |field| compose(field, None),
            ],
            2,
        ),
    ];
    for (what, locks, wrote) in rows {
        let written = WrittenText::default();
        let platform = Rc::new(Platform::default());
        let host = written.counting(platform.clone());
        let store = InMemoryTextStore::new("ab");
        host.focus_store(Some(store.clone()));
        for lock in locks {
            platform.edit(*lock);
        }
        assert_eq!(written.so_far(), wrote, "{what}: {:?}", store.text());
    }
}

/// A composition the application ended is forgotten: whether its text stayed is the application's
/// doing, and what the platform writes next is counted by itself.
#[test]
fn a_composition_the_application_ended_is_not_counted_later() {
    let written = WrittenText::default();
    let platform = Rc::new(Platform::default());
    let host = written.counting(platform.clone());
    let store = InMemoryTextStore::new("ab");
    host.focus_store(Some(store.clone()));
    platform.edit(|field| {
        replace(field, range(2, 2), "ni");
        compose(field, Some(range(2, 4)));
    });
    store.app_replace(range(2, 4), "");
    assert_eq!(store.composition(), None);
    platform.edit(|field| insert(field, "xyz"));
    assert_eq!(written.so_far(), 3);
}

/// What a platform answers when it does not end its composition, which the presentation commits then.
const LEFT_TO_THE_PRESENTATION: [Result<CompositionEnd, TextStoreHostError>; 2] = [
    Ok(CompositionEnd::Abandoned),
    Err(TextStoreHostError::NotFocused),
];

/// A field that holds "ab" and "ni" after it, composed by a platform that answers `left` when it is
/// asked to end it.
fn composed(
    left: Result<CompositionEnd, TextStoreHostError>,
) -> (
    WrittenText,
    Rc<Platform>,
    Rc<TextInputOwner>,
    Rc<InMemoryTextStore>,
) {
    let written = WrittenText::default();
    let platform = Rc::new(Platform::default());
    platform.leaves.set(Some(left));
    let owner = TextInputOwner::new(TextInputBackend::Pull(written.counting(platform.clone())));
    let store = InMemoryTextStore::new("ab");
    let _token = owner
        .handle()
        .attach(TextInputClient::new(store.clone()))
        .expect("the owner is open");
    platform.edit(|field| {
        replace(field, range(2, 2), "ni");
        compose(field, Some(range(2, 4)));
    });
    (written, platform, owner, store)
}

/// A platform that cannot end its composition leaves it to the presentation, which commits it in
/// the field: it is as typed as one the platform committed, once.
#[test]
fn a_composition_the_presentation_commits_for_the_platform_is_counted() {
    for left in LEFT_TO_THE_PRESENTATION {
        let (written, platform, owner, store) = composed(left);
        owner.complete_composition();
        assert_eq!(
            (store.composition(), written.so_far()),
            (None, 2),
            "{left:?}"
        );

        owner.complete_composition();
        platform.edit(|field| insert(field, "x"));
        assert_eq!(written.so_far(), 3, "{left:?}");
    }
}

/// A platform that puts the end of its composition off holds the store it was served until then. What a close
/// commits in its stead is counted, also where the field gave the input up meanwhile.
#[test]
fn a_composition_the_platform_had_put_off_is_counted_as_the_window_closes() {
    let (written, platform, owner, store) = composed(Ok(CompositionEnd::Deferred));
    let _owed = platform.focused.borrow().clone();
    let _next = owner
        .handle()
        .attach(TextInputClient::new(InMemoryTextStore::new("")))
        .expect("the owner is open");
    assert_eq!(written.so_far(), 0, "the platform still owes it");
    owner.close();
    assert_eq!((store.composition(), written.so_far()), (None, 2));
}

/// The presentation finds nothing to commit of a composition the application ended before it.
#[test]
fn a_composition_the_application_ended_is_not_counted_as_the_presentation_completes_it() {
    for left in LEFT_TO_THE_PRESENTATION {
        let (written, _platform, owner, store) = composed(left);
        store.app_replace(range(2, 4), "");
        owner.complete_composition();
        assert_eq!(
            (store.text().as_str(), written.so_far()),
            ("ab", 0),
            "{left:?}"
        );
    }
}

/// The commit and its count are one request of the store: one asked for from inside a grant that then fails
/// leaves both to the next run, neither done alone.
#[test]
fn a_commit_that_waits_behind_a_failure_is_counted_as_it_runs() {
    for left in LEFT_TO_THE_PRESENTATION {
        let (written, _platform, owner, store) = composed(left);
        let failing = LockGrant::read({
            let owner = Rc::clone(&owner);
            move |_| {
                owner.complete_composition();
                panic!("the grant the commit was asked for in");
            }
        });
        let failed = catch_unwind(AssertUnwindSafe(|| {
            store.request_lock(failing, LockTiming::Sync)
        }));
        assert!(failed.is_err(), "{left:?}");
        assert_eq!(
            (store.composition().is_some(), written.so_far()),
            (true, 0),
            "{left:?}"
        );

        let _ = owner.run_deferred_grants();
        assert_eq!(
            (store.composition(), written.so_far()),
            (None, 2),
            "{left:?}"
        );
    }
}

/// A commit asked for from inside a lock takes one place in the store's queue: with the last one it
/// is made and counted, and with none left neither.
#[test]
fn a_commit_takes_one_place_in_the_queue() {
    for (ahead, committed, units) in [
        (DEFERRED_LOCK_CAPACITY - 1, true, 2),
        (DEFERRED_LOCK_CAPACITY, false, 0),
    ] {
        let (written, _platform, owner, store) = composed(Ok(CompositionEnd::Abandoned));
        let busy = LockGrant::read({
            let store = store.clone();
            move |_| {
                for _ in 0..ahead {
                    let _ = store
                        .request_lock(LockGrant::read(|_| {}), LockTiming::Async)
                        .expect("the queue has room");
                }
                owner.complete_composition();
            }
        });
        let _ = store
            .request_lock(busy, LockTiming::Sync)
            .expect("nothing else holds the store");
        assert_eq!(
            (store.composition().is_none(), written.so_far()),
            (committed, units),
            "{ahead} grants ahead"
        );
    }
}

/// A count kept over another one's host leaves the other its own.
#[test]
fn each_of_two_counts_hears_of_the_commit() {
    let (inner, outer) = (WrittenText::default(), WrittenText::default());
    let platform = Rc::new(Platform::default());
    platform.leaves.set(Some(Ok(CompositionEnd::Abandoned)));
    let host = outer.counting(inner.counting(platform.clone()));
    let owner = TextInputOwner::new(TextInputBackend::Pull(host));
    let _token = owner
        .handle()
        .attach(TextInputClient::new(InMemoryTextStore::new("")))
        .expect("the owner is open");
    platform.edit(|field| {
        replace(field, range(0, 0), "ni");
        compose(field, Some(range(0, 2)));
    });
    owner.complete_composition();
    assert_eq!((inner.so_far(), outer.so_far()), (2, 2));
}

/// A password field says nothing of what it holds and takes a composition as any other does.
#[test]
fn a_composition_in_a_password_field_is_taken_and_counted() {
    let written = WrittenText::default();
    let platform = Rc::new(Platform::default());
    let host = written.counting(platform.clone());
    let store = InMemoryTextStore::new("ab");
    store.set_protected(true);
    host.focus_store(Some(store.clone()));
    platform.edit(|field| {
        replace(field, range(2, 2), "´");
        compose(field, Some(range(2, 3)));
    });
    platform.edit(|field| {
        replace(field, range(2, 3), "é");
        compose(field, None);
    });
    assert_eq!((store.text().as_str(), written.so_far()), ("abé", 1));
}

/// The presentation's requests about a store reach the platform about the one it was told to
/// focus, the same one each time, and what the application or an input event writes into the
/// field is not the platform's writing.
#[test]
fn the_platform_is_asked_about_the_store_it_serves() {
    let written = WrittenText::default();
    let platform = Rc::new(Platform::default());
    let host = written.counting(platform.clone());
    let owner = TextInputOwner::new(TextInputBackend::Pull(host.clone()));
    let store = InMemoryTextStore::new("ab");
    let token = owner
        .handle()
        .attach(TextInputClient::new(store.clone()))
        .expect("the owner is open");
    platform.edit(|field| {
        replace(field, range(2, 2), "ni");
        compose(field, Some(range(2, 4)));
    });
    owner.complete_composition();
    assert_eq!((store.composition(), written.so_far()), (None, 2));
    owner
        .handle()
        .show_keyboard(token)
        .expect("the owner is open");
    assert_eq!(platform.shown.get(), 1);

    store.app_replace(range(0, 4), "typed by the application");
    owner.dispatch(&ImeEvent::Commit("an injected text".into()));
    assert_eq!(written.so_far(), 2);

    let served = platform.focused.borrow().clone().expect("a field");
    host.focus_store(Some(store));
    assert!(
        platform.knows(&served),
        "the same store again is the same one"
    );
    let _ = owner.handle().detach(token);
    assert!(platform.focused.borrow().is_none());
}

/// Dropped with the field it hears of.
struct PanicsAsItGoes;

impl TextStoreObserver for PanicsAsItGoes {
    fn text_changed(&self, _: TextChange) {}
    fn selection_changed(&self) {}
    fn layout_changed(&self) {}
    fn status_changed(&self) {}
}

impl Drop for PanicsAsItGoes {
    fn drop(&mut self) {
        panic!("the field's own code");
    }
}

/// The field let go of is dropped once the platform knows of the next one, and a panic of its
/// code is the caller's.
#[test]
fn a_field_that_panics_as_it_is_let_go_keeps_no_field_from_the_platform() {
    let written = WrittenText::default();
    let platform = Rc::new(Platform::default());
    let host = written.counting(platform.clone());
    let store = InMemoryTextStore::new("ab");
    store.set_observer(Some(Rc::new(PanicsAsItGoes)));
    host.focus_store(Some(store));
    let next = InMemoryTextStore::new("next");
    let failure = catch_unwind(AssertUnwindSafe(|| host.focus_store(Some(next.clone()))))
        .expect_err("the first field's panic");
    assert_eq!(
        failure.downcast_ref::<&str>(),
        Some(&"the field's own code")
    );
    platform.edit(|field| insert(field, "x"));
    assert_eq!((next.text(), written.so_far()), ("nextx".to_owned(), 1));
}
