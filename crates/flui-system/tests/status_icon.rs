//! An icon beside the clock over a scripted status area: what the application
//! hears of it, in which order, and what no change of the menu loses
//! (ADR-0534).

use std::task::{Context, Poll, Waker};

use flui_platform::capability::scripted::Scenario;
use flui_platform::menu::{Menu, MenuCommand, MenuEntry};
use flui_platform::{IconImage, WindowIcon};
use flui_system::status_icon::{
    Presence, StatusError, StatusEvent, StatusFeed, StatusIcon, StatusIconCapability, StatusIconId,
    StatusIcons, StatusItem, StatusPicture,
};
use flui_system::testing::{ScriptedStatusArea, ScriptedSystem};
use flui_testing::host::{HeadlessHost, HeadlessWindow};

use crate::acquire_on;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Do {
    Open,
    Pause,
    Resume,
    File(u32),
}

const ID: StatusIconId = StatusIconId::from_static("sync");

fn system() -> (HeadlessHost, ScriptedStatusArea, StatusIcons) {
    let scenario = Scenario::new();
    let plugin = ScriptedSystem::on(&scenario);
    let area = plugin.status_icons().clone();
    let mut host = HeadlessHost::with_scenario(HeadlessWindow::new(10, 10), &scenario, &plugin);
    let icons = acquire_on::<StatusIconCapability>(&mut host).expect("scripted");
    (host, area, icons)
}

fn icon(entries: impl IntoIterator<Item = MenuEntry<Do>>) -> StatusIcon<Do> {
    let image = IconImage::try_new(1, vec![0; 4]).expect("one pixel");
    StatusIcon::new(
        ID,
        StatusPicture::stencil(WindowIcon::try_new([image]).expect("an image")),
        "Synchronised",
        Menu::try_new(entries).expect("a menu well formed"),
    )
}

fn pause() -> MenuEntry<Do> {
    MenuCommand::new("Pause", Do::Pause).into()
}

fn resume() -> MenuEntry<Do> {
    MenuCommand::new("Resume", Do::Resume).into()
}

fn poll(item: &mut StatusItem<Do>) -> Poll<StatusEvent<Do>> {
    let next = std::pin::pin!(item.next_event());
    next.poll(&mut Context::from_waker(Waker::noop()))
}

fn heard(item: &mut StatusItem<Do>) -> Vec<StatusEvent<Do>> {
    let mut heard = Vec::new();
    while let Poll::Ready(event) = poll(item) {
        heard.push(event);
        assert!(heard.len() < 100, "without an end: {heard:?}");
    }
    heard
}

#[test]
fn a_choice_is_the_command_the_user_read() {
    let (_host, area, icons) = system();
    let mut item = icons.show(icon([pause()])).expect("shown");
    assert_eq!(heard(&mut item), [StatusEvent::Presence(Presence::Shown)]);

    area.open(&ID);
    item.update(icon([resume()])).expect("shown");
    assert!(area.choose(&ID, "Pause"), "the open menu still reads so");
    area.close(&ID);
    assert!(area.choose(&ID, "Resume"));
    assert_eq!(
        heard(&mut item),
        [
            StatusEvent::Chosen(Do::Pause),
            StatusEvent::Chosen(Do::Resume)
        ]
    );
}

/// The user reads an open menu while the application replaces its list again and
/// again, and never asks what happened.
#[test]
fn an_open_menu_answers_for_what_it_shows_after_any_number_of_changes() {
    let (_host, area, icons) = system();
    let mut item = icons.show(icon([pause()])).expect("shown");
    area.open(&ID);
    let list = |round: u32| {
        icon((0..400).map(|at| {
            let number = round * 1000 + at;
            MenuCommand::new(format!("File {number}"), Do::File(number)).into()
        }))
    };
    for round in 0..4 {
        item.update(list(round)).expect("shown");
    }
    assert!(area.choose(&ID, "Pause"));
    area.close(&ID);
    // Heard only after one more change.
    item.update(list(9)).expect("shown");
    assert_eq!(
        heard(&mut item),
        [
            StatusEvent::Presence(Presence::Shown),
            StatusEvent::Chosen(Do::Pause)
        ]
    );
}

/// A menu that opened with the picture before the last change, and closed before the
/// application asked, was chosen from as the user saw it.
#[test]
fn a_menu_closed_before_the_application_asks_answers_for_what_it_showed() {
    let (_host, area, icons) = system();
    let mut item = icons.show(icon([pause()])).expect("shown");
    let before = area.drawing(&ID).expect("shown").menu;
    let disabled = MenuCommand::new("Pause", Do::Pause).enabled(false);
    item.update(icon([disabled.into()])).expect("shown");
    heard(&mut item);
    let id = before.entries()[0].id;
    let feed = area.feed(&ID).expect("shown");
    feed.opened(before);
    feed.chosen(id, None);
    feed.closed();
    feed.chosen(id, None);
    assert_eq!(heard(&mut item), [StatusEvent::Chosen(Do::Pause)]);
}

#[test]
fn a_dropped_next_loses_no_choice() {
    let (_host, area, icons) = system();
    let mut item = icons.show(icon([pause()])).expect("shown");
    heard(&mut item);
    // Polled once with nothing there, as in a `select!` another branch wins, and
    // then never again.
    assert!(poll(&mut item).is_pending());
    drop(item.next_event());
    assert!(area.choose(&ID, "Pause"));
    drop(item.next_event());
    assert_eq!(heard(&mut item), [StatusEvent::Chosen(Do::Pause)]);
}

#[test]
fn whoever_waits_is_woken_by_a_choice() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Woken(AtomicU32);
    impl std::task::Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    let (_host, area, icons) = system();
    let mut item = icons.show(icon([pause()])).expect("shown");
    heard(&mut item);
    let woken = Arc::new(Woken(AtomicU32::new(0)));
    let waker = Waker::from(Arc::clone(&woken));
    {
        let next = std::pin::pin!(item.next_event());
        assert!(next.poll(&mut Context::from_waker(&waker)).is_pending());
    }
    assert!(area.choose(&ID, "Pause"));
    assert_eq!(woken.0.load(Ordering::Relaxed), 1);
}

#[test]
fn the_newest_presence_goes_first() {
    let (_host, area, icons) = system();
    let mut item = icons.show(icon([pause()])).expect("shown");
    assert!(area.choose(&ID, "Pause"));
    area.set_present(false);
    area.set_present(true);
    area.set_present(false);
    assert_eq!(
        heard(&mut item),
        [
            StatusEvent::Presence(Presence::Absent),
            StatusEvent::Chosen(Do::Pause)
        ]
    );
}

#[test]
fn choices_past_the_bound_are_counted() {
    let (_host, area, icons) = system();
    let mut item = icons.show(icon([pause()])).expect("shown");
    heard(&mut item);
    for _ in 0..StatusFeed::MAX_WAITING + 3 {
        assert!(area.choose(&ID, "Pause"));
    }
    let mut events = heard(&mut item);
    assert_eq!(events.pop(), Some(StatusEvent::Missed(3)));
    assert_eq!(events.len(), StatusFeed::MAX_WAITING);
}

/// An application that only changes its icon and never asks keeps no more than
/// the bound either.
#[test]
fn an_application_that_never_asks_keeps_a_bounded_queue() {
    let (_host, area, icons) = system();
    let mut item = icons.show(icon([pause()])).expect("shown");
    heard(&mut item);
    for round in 0..200 {
        assert!(area.choose(&ID, "Pause"));
        let more = MenuCommand::new("File", Do::File(round)).into();
        item.update(icon([pause(), more])).expect("shown");
    }
    let mut events = heard(&mut item);
    let missed = u32::try_from(200 - StatusFeed::MAX_WAITING).expect("a small number");
    assert_eq!(events.pop(), Some(StatusEvent::Missed(missed)));
    assert_eq!(events.len(), StatusFeed::MAX_WAITING);
}

#[test]
fn the_end_comes_last_and_is_answered_again() {
    let (_host, area, icons) = system();
    let mut item = icons.show(icon([pause()])).expect("shown");
    heard(&mut item);
    assert!(area.choose(&ID, "Pause"));
    let feed = area.feed(&ID).expect("shown");
    feed.end(StatusError::AlreadyShown);
    feed.presence(Presence::Shown);
    let ended = Poll::Ready(StatusEvent::Ended(StatusError::AlreadyShown));
    assert_eq!(poll(&mut item), Poll::Ready(StatusEvent::Chosen(Do::Pause)));
    assert_eq!(poll(&mut item), ended);
    assert_eq!(poll(&mut item), ended);
}

/// Taken away and shown again under its name, the icon hears nothing of a choice
/// made in the one before.
#[test]
fn a_late_choice_of_an_icon_taken_away_reaches_no_other() {
    let (_host, area, icons) = system();
    let first = icons.show(icon([pause()])).expect("shown");
    let menu = area.drawing(&ID).expect("shown").menu;
    drop(first);
    assert_eq!(area.shown(), Vec::<String>::new());
    let mut second = icons.show(icon([resume()])).expect("its name is free");
    heard(&mut second);
    let feed = area.feed(&ID).expect("shown");
    feed.chosen(menu.entries()[0].id, None);
    assert_eq!(heard(&mut second), []);
}

#[test]
fn an_icon_is_refused_before_it_is_shown() {
    let (_host, area, icons) = system();
    let kept = icons.show(icon([pause()])).expect("shown");
    let refused = |icon| icons.show(icon).err();
    assert_eq!(refused(icon([])), Some(StatusError::AlreadyShown));
    drop(kept);
    let image = IconImage::try_new(1, vec![0; 4]).expect("one pixel");
    let picture = StatusPicture::colored(WindowIcon::try_new([image]).expect("an image"));
    let says = |text: &str| {
        let menu = Menu::<Do>::try_new([]).expect("a menu well formed");
        StatusIcon::new(ID, picture.clone(), text, menu)
    };
    assert_eq!(refused(says(" ")), Some(StatusError::EmptyText));
    assert_eq!(refused(says("a\0b")), Some(StatusError::ControlInText));
    area.refuse(Some(StatusError::AlreadyShown));
    assert_eq!(refused(icon([])), Some(StatusError::AlreadyShown));
    area.refuse(None);
    assert!(icons.show(icon([])).is_ok(), "a refused name is free again");
}

/// A press on the icon is its default command.
#[test]
fn a_press_performs_the_default_command() {
    let (_host, area, icons) = system();
    let open = MenuCommand::new("Open", Do::Open).default_command();
    let mut item = icons.show(icon([pause(), open.into()])).expect("shown");
    heard(&mut item);
    assert!(area.press(&ID, None));
    assert_eq!(heard(&mut item), [StatusEvent::Chosen(Do::Open)]);
}
