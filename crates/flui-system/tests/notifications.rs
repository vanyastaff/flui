//! The handle of the application's notifications over its scripted system, on
//! every platform: what it refuses before asking, and where a press leads.

use flui_platform::UnsupportedReason;
use flui_platform::capability::WaitingLinks;
use flui_platform::capability::scripted::Scenario;
use flui_system::notifications::{
    MalformedNotification, Notification, NotificationCapability, NotificationError, NotificationId,
    NotificationPermission, Notifications,
};
use flui_system::testing::ScriptedSystem;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_view::navigation::OpenDeclarations;

use crate::{acquire_on, settled};

const CHAT: NotificationId = NotificationId::from_static("chat-7");

fn declaring_nothing() -> (HeadlessHost, ScriptedSystem) {
    let scenario = Scenario::new();
    let plugin = ScriptedSystem::on(&scenario);
    let host = HeadlessHost::with_scenario(HeadlessWindow::new(10, 10), &scenario, &plugin);
    (host, plugin)
}

fn declaring_a_scheme() -> (HeadlessHost, ScriptedSystem, Notifications) {
    let (mut host, plugin) = declaring_nothing();
    host.set_open_declarations(
        OpenDeclarations::new()
            .url_schemes(&["myapp"])
            .associated_domains(&["example.com"]),
    );
    let notifications = acquire_on::<NotificationCapability>(&mut host).expect("scripted");
    (host, plugin, notifications)
}

fn message(text: &str) -> Notification {
    Notification::new("Ada", "myapp:///chat/7")
        .body(text)
        .button("Mark as read", "myapp:///chat/7/read")
}

/// One posted under the name of another takes its place, and a press on it or
/// on its button opens its link and takes it down.
#[test]
fn a_press_opens_the_link_of_what_was_pressed() {
    let (mut host, system, notifications) = declaring_a_scheme();
    let system = system.notifications();
    for text in ["one", "two"] {
        let posted = notifications.post(&CHAT, message(text));
        assert_eq!(settled(&mut host, posted), Ok(Ok(())));
    }
    assert_eq!(system.shown(), [(CHAT, message("two"))]);
    assert!(system.press(&CHAT));
    assert!(!system.press(&CHAT), "a pressed one is down");

    let posted = notifications.post(&CHAT, message("three"));
    assert_eq!(settled(&mut host, posted), Ok(Ok(())));
    assert!(system.press_button(&CHAT, 0));
    assert_eq!(
        host.opened_app_links(),
        ["myapp:///chat/7", "myapp:///chat/7/read"]
    );

    let posted = notifications.post(&CHAT, message("four"));
    assert_eq!(settled(&mut host, posted), Ok(Ok(())));
    let withdrawn = notifications.withdraw(&CHAT);
    assert_eq!(settled(&mut host, withdrawn), Ok(Ok(())));
    assert_eq!(system.shown(), []);
}

/// A press the application has no room for loses nothing: the notification
/// stays, and opens its link once the application had its turn.
#[test]
fn a_press_too_many_leaves_the_notification() {
    let (mut host, system, notifications) = declaring_a_scheme();
    let system = system.notifications();
    let ids: Vec<_> = (0..=WaitingLinks::MAX)
        .map(|n| NotificationId::try_new(format!("n{n}")).expect("a name"))
        .collect();
    for id in &ids {
        let posted = notifications.post(id, message("one"));
        assert_eq!(settled(&mut host, posted), Ok(Ok(())));
    }
    let (last, first) = ids.split_last().expect("one more than fit");
    assert!(first.iter().all(|id| system.press(id)));
    assert!(!system.press(last));
    assert_eq!(system.shown(), [(last.clone(), message("one"))]);
    let _ = host.pump(std::time::Duration::ZERO);
    assert!(system.press(last));
    assert_eq!(system.shown(), []);
}

/// An application with no link of its own has nothing a press could open.
#[test]
fn an_application_without_links_has_no_notifications() {
    const DOMAIN: OpenDeclarations = OpenDeclarations::new().associated_domains(&["example.com"]);
    for declared in [None, Some(OpenDeclarations::new()), Some(DOMAIN)] {
        let (mut host, _) = declaring_nothing();
        if let Some(declared) = declared {
            host.set_open_declarations(declared);
        }
        let refused =
            acquire_on::<NotificationCapability>(&mut host).expect_err("no link is declared");
        assert!(
            matches!(refused.reason, UnsupportedReason::NotDeclared { .. }),
            "{refused}"
        );
    }
}

/// What cannot be shown as written, or leads nowhere, never reaches the
/// system.
#[test]
fn a_malformed_notification_is_refused_before_the_system_is_asked() {
    use MalformedNotification::{Link, Text, TooLong, TooManyButtons};

    let (mut host, system, notifications) = declaring_a_scheme();
    let link = "myapp:///";
    let long = "a".repeat(Notification::MAX_LINE_LEN + 1);
    let endless = format!("myapp:///{}", "a".repeat(Notification::MAX_LINK_LEN));
    let full = (0..=Notification::MAX_BUTTONS).fold(Notification::new("a", link), |all, n| {
        all.button(n.to_string(), link)
    });
    for (malformed, reason) in [
        (Notification::new(" ", link), Text),
        (Notification::new("a\nb", link), Text),
        (Notification::new(long, link), Text),
        (Notification::new("a", link).body("a\u{7}"), Text),
        (Notification::new("a\u{ffff}", link), Text),
        (
            Notification::new("a", link).body("\"".repeat(Notification::MAX_BODY_LEN)),
            TooLong,
        ),
        (
            Notification::new("a", link).body("a".repeat(Notification::MAX_BODY_LEN + 1)),
            Text,
        ),
        (Notification::new("a", link).button("", link), Text),
        (full, TooManyButtons),
        (Notification::new("a", "other:///"), Link),
        (Notification::new("a", "chat/7"), Link),
        (Notification::new("a", "https://example.com/"), Link),
        (Notification::new("a", "HTTPS://example.com/"), Link),
        (Notification::new("a", endless), Link),
        (Notification::new("a", "myapp:///a\nb"), Link),
        (Notification::new("a", "myapp:///a\u{ffff}"), Link),
        (Notification::new("a", link).button("b", "other:///"), Link),
    ] {
        let title = malformed.title.clone();
        let refused = notifications.post(&CHAT, malformed);
        assert_eq!(
            settled(&mut host, refused),
            Ok(Err(NotificationError::Invalid(reason))),
            "{title:?}"
        );
    }
    let lines = notifications.post(&CHAT, Notification::new("a", link).body("one\ntwo"));
    assert_eq!(settled(&mut host, lines), Ok(Ok(())));
    assert_eq!(system.notifications().shown().len(), 1);
}

/// Android finds the application by a scheme in the case its manifest has.
#[test]
fn a_press_leads_to_a_link_in_the_case_the_system_looks_for() {
    let (mut host, system, notifications) = declaring_a_scheme();
    let written = Notification::new("a", "MyApp:///Chat").button("b", "MYAPP:///Reply");
    let posted = notifications.post(&CHAT, written);
    assert_eq!(settled(&mut host, posted), Ok(Ok(())));
    let (_, shown) = &system.notifications().shown()[0];
    assert_eq!(shown.link, "myapp:///Chat");
    assert_eq!(shown.buttons[0].link, "myapp:///Reply");
}

/// Nothing is shown before the user said yes, and posting asks them nothing.
#[test]
fn a_notification_waits_for_the_users_word() {
    use NotificationPermission::{Denied, Granted, NotAsked};

    for said in [Granted, Denied] {
        let (mut host, system, notifications) = declaring_a_scheme();
        system.notifications().answer_when_asked(said);
        let early = notifications.post(&CHAT, message("early"));
        assert_eq!(
            settled(&mut host, early),
            Ok(Err(NotificationError::Denied))
        );
        assert_eq!(
            settled(&mut host, notifications.permission()),
            Ok(Ok(NotAsked))
        );
        assert_eq!(settled(&mut host, notifications.ask()), Ok(Ok(said)));
        assert_eq!(settled(&mut host, notifications.permission()), Ok(Ok(said)));
        let posted = notifications.post(&CHAT, message("asked"));
        let shown = settled(&mut host, posted) == Ok(Ok(()));
        assert_eq!(shown, said == Granted);
    }
}
