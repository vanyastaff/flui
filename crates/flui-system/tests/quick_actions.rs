//! The handle of the application's quick actions over its scripted icon, on every
//! platform: what it refuses before asking, and where a choice leads.

use flui_platform::UnsupportedReason;
use flui_platform::capability::scripted::Scenario;
use flui_system::quick_actions::{
    MalformedQuickAction, QuickAction, QuickActionCapability, QuickActionError, QuickActions,
};
use flui_system::testing::ScriptedSystem;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_view::navigation::OpenDeclarations;

use crate::{acquire_on, settled};

fn declaring_nothing() -> (HeadlessHost, ScriptedSystem) {
    let scenario = Scenario::new();
    let plugin = ScriptedSystem::on(&scenario);
    let host = HeadlessHost::with_scenario(HeadlessWindow::new(10, 10), &scenario, &plugin);
    (host, plugin)
}

fn declaring_a_scheme() -> (HeadlessHost, ScriptedSystem, QuickActions) {
    let (mut host, plugin) = declaring_nothing();
    host.set_open_declarations(OpenDeclarations::new().url_schemes(&["notes"]));
    let actions = acquire_on::<QuickActionCapability>(&mut host).expect("scripted");
    (host, plugin, actions)
}

/// A choice opens the action's link in the application, and the list set last is the
/// one the user has.
#[test]
fn a_choice_opens_the_link_of_the_action() {
    let (mut host, system, actions) = declaring_a_scheme();
    let icon = system.quick_actions();
    let new = QuickAction::new("New note", "notes:///new").detail("In this folder");
    let last = QuickAction::new("Shopping", "notes:///note/7");
    let set = actions.set(vec![new.clone(), last.clone()]);
    assert_eq!(settled(&mut host, set), Ok(Ok(())));
    assert_eq!(icon.shown(), [new, last.clone()]);
    assert!(icon.choose("New note"));

    let set = actions.set(vec![last]);
    assert_eq!(settled(&mut host, set), Ok(Ok(())));
    assert!(!icon.choose("New note"), "it is not in the list any more");
    assert!(icon.choose("Shopping"));
    assert_eq!(host.opened_app_links(), ["notes:///new", "notes:///note/7"]);

    assert_eq!(settled(&mut host, actions.clear()), Ok(Ok(())));
    assert_eq!(icon.shown(), []);
}

/// Android matches a link as it is written, while a scheme and a host mean the same in
/// any case: the system gets both in lower case, and the rest as the application wrote it.
#[test]
fn a_link_reaches_the_system_with_its_scheme_and_host_in_lower_case() {
    let (mut host, system, actions) = declaring_a_scheme();
    for (written, sent) in [
        ("NOTES:///New", "notes:///New"),
        ("Notes:New", "notes:New"),
        ("Notes://Me@Host?Q=A", "notes://Me@host?Q=A"),
        ("Notes://Host/N@A", "notes://host/N@A"),
    ] {
        let set = actions.set(vec![QuickAction::new("New note", written)]);
        assert_eq!(settled(&mut host, set), Ok(Ok(())), "{written}");
        assert_eq!(system.quick_actions().shown()[0].link, sent);
    }
}

/// An application with no link of its own has nothing a choice could open.
#[test]
fn an_application_without_links_has_no_quick_actions() {
    let (mut host, _) = declaring_nothing();
    let refused = acquire_on::<QuickActionCapability>(&mut host).expect_err("no link is declared");
    assert!(
        matches!(refused.reason, UnsupportedReason::NotDeclared { .. }),
        "{refused}"
    );
}

/// A list with one action that cannot be shown as written, or leads nowhere, is
/// refused whole: the one before it stays.
#[test]
fn a_malformed_list_leaves_the_one_there_is() {
    use MalformedQuickAction::{Link, SameLink, Text, TooMany};
    const LINK: &str = "notes:///new";
    let (mut host, system, actions) = declaring_a_scheme();
    let good = QuickAction::new("New note", LINK);
    let set = actions.set(vec![good.clone()]);
    assert_eq!(settled(&mut host, set), Ok(Ok(())));

    let long = "a".repeat(QuickAction::MAX_TEXT_LEN);
    let far = format!("{LINK}/{}", "a".repeat(QuickAction::MAX_LINK_LEN));
    let list = |length: usize| -> Vec<QuickAction> {
        (0..length)
            .map(|index| QuickAction::new("Note", format!("notes:///note/{index}")))
            .collect()
    };
    let other = |action| vec![QuickAction::new("Other", "notes:///other"), action];
    for (malformed, reason) in [
        (other(QuickAction::new(" ", LINK)), Text),
        (other(QuickAction::new("a\tb", LINK)), Text),
        (other(QuickAction::new(format!("{long}a"), LINK)), Text),
        (other(good.clone().detail("")), Text),
        (other(QuickAction::new("Web", "https://example.com/")), Link),
        (other(QuickAction::new("New", "--new")), Link),
        (other(QuickAction::new("Line", format!("{LINK}\n"))), Link),
        (other(QuickAction::new("Far", far)), Link),
        (other(QuickAction::new("Again", "Notes:///other")), SameLink),
        (list(QuickActions::MAX_ACTIONS + 1), TooMany),
    ] {
        let set = actions.set(malformed.clone());
        assert_eq!(
            settled(&mut host, set),
            Ok(Err(QuickActionError::Invalid(reason))),
            "{malformed:?}"
        );
    }
    assert_eq!(system.quick_actions().shown(), [good]);

    let fits = actions.set(vec![QuickAction::new(long.clone(), LINK).detail(long)]);
    assert_eq!(settled(&mut host, fits), Ok(Ok(())));
    let full = actions.set(list(QuickActions::MAX_ACTIONS));
    assert_eq!(settled(&mut host, full), Ok(Ok(())));
}
