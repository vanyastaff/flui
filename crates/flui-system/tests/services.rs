//! The handles of autostart, global shortcuts, the launcher entry and the
//! user folders over their scripted systems, on every platform: what each
//! refuses before asking, what it hands back and in which order, and what
//! dropping it ends.

use std::path::PathBuf;
use std::time::Duration;

use flui_platform::capability::AbandonedReason;
use flui_platform::capability::scripted::{Answer, Expect, Scenario};
use flui_platform::sound::{SoundCapability, SystemSound};
use flui_platform::testing::RecordedSounds;
use flui_system::autostart::{
    AutostartCapability, AutostartError, AutostartRequest, AutostartState, MalformedAutostart,
};
use flui_system::shortcuts::{
    BoundShortcut, GlobalShortcutCapability, MalformedShortcut, Shortcut, ShortcutError,
    ShortcutEvent, ShortcutFeed, ShortcutId,
};
use flui_system::taskbar::{EntryState, Fraction, Progress, TaskbarCapability};
use flui_system::testing::ScriptedSystem;
use flui_system::user_dirs::{UserDir, UserDirCapability};
use flui_testing::host::{HeadlessHost, HeadlessWindow};

use crate::{acquire_on, acquire_twice_on, settled};

/// A host whose widgets acquire from a scripted system on `scenario`.
fn scripted(scenario: &Scenario) -> (HeadlessHost, ScriptedSystem) {
    let plugin = ScriptedSystem::on(scenario);
    let host = HeadlessHost::with_scenario(HeadlessWindow::new(10, 10), scenario, &plugin);
    (host, plugin)
}

fn id(name: &str) -> ShortcutId {
    ShortcutId::try_new(name).expect("an id")
}

#[test]
fn an_autostart_request_reaches_its_system_and_a_malformed_one_does_not() {
    let scenario = Scenario::new();
    let (mut host, plugin) = scripted(&scenario);
    let autostart =
        acquire_on::<AutostartCapability>(&mut host).expect("the scripted plugin provides it");
    plugin.autostart().script().expect(
        Expect::exactly(AutostartRequest::enable().reason("Sync")),
        Answer::value(Ok(AutostartState::Enabled)),
    );
    assert_eq!(
        settled(
            &mut host,
            autostart.request(AutostartRequest::enable().reason("Sync"))
        ),
        Ok(Ok(AutostartState::Enabled))
    );
    let long = "x".repeat(AutostartRequest::MAX_REASON_LEN + 1);
    for reason in ["", "two\nlines", long.as_str()] {
        assert_eq!(
            settled(
                &mut host,
                autostart.request(AutostartRequest::enable().reason(reason))
            ),
            Ok(Err(AutostartError::InvalidRequest(
                MalformedAutostart::Reason
            ))),
            "{reason:?}"
        );
    }
    assert_eq!(
        plugin.autostart().script().received(),
        1,
        "only the well-formed request reached the system"
    );
}

#[test]
fn a_folder_lookup_reaches_its_system() {
    let scenario = Scenario::new();
    let (mut host, plugin) = scripted(&scenario);
    let dirs = acquire_on::<UserDirCapability>(&mut host).expect("the scripted plugin provides it");
    plugin.user_dirs().script().expect(
        Expect::exactly(UserDir::Downloads),
        Answer::value(Ok(Some(PathBuf::from("/home/ann/Downloads")))),
    );
    assert_eq!(
        settled(&mut host, dirs.locate(UserDir::Downloads)),
        Ok(Ok(Some(PathBuf::from("/home/ann/Downloads"))))
    );
}

/// Every handle of a runtime sets one entry; a change that changes nothing
/// is not sent again.
#[test]
fn the_launcher_entry_sends_each_change_once_and_its_handles_share_one_state() {
    let scenario = Scenario::new();
    let (mut host, plugin) = scripted(&scenario);
    let [first, second] = acquire_twice_on::<TaskbarCapability>(&mut host)
        .map(|entry| entry.expect("the scripted plugin provides it"));
    let half = Progress::Done(Fraction::try_new(0.5).expect("a fraction"));
    first.set_progress(half);
    second.set_count(Some(2));
    first.set_progress(half);
    second.set_progress(Progress::Hidden);
    assert_eq!(
        plugin.taskbar().shown(),
        [
            EntryState::new(half, None,),
            EntryState::new(half, Some(2),),
            EntryState::new(Progress::Hidden, Some(2),),
        ],
        "each handle keeps what the other set; the repeat is not sent"
    );
    assert_eq!(first.state(), second.state());
    assert!(Fraction::try_new(f64::NAN).is_none());
    assert!(Fraction::try_new(1.5).is_none());
}

/// An icon keeps the count of the process before, so the first call is sent
/// even where it takes away what this process never set.
#[test]
fn the_first_change_of_the_launcher_entry_is_always_sent() {
    let scenario = Scenario::new();
    let (mut host, plugin) = scripted(&scenario);
    let entry =
        acquire_on::<TaskbarCapability>(&mut host).expect("the scripted plugin provides it");
    entry.set_count(None);
    entry.set_count(None);
    assert_eq!(plugin.taskbar().shown(), [EntryState::default()]);
}

#[test]
fn malformed_shortcuts_end_the_binding_before_the_system_is_asked() {
    let scenario = Scenario::new();
    let (mut host, plugin) = scripted(&scenario);
    let shortcuts =
        acquire_on::<GlobalShortcutCapability>(&mut host).expect("the scripted plugin provides it");
    let record = Shortcut::new(id("record"), "Record");
    let too_many = (0..=flui_system::shortcuts::GlobalShortcuts::MAX_PER_BINDING)
        .map(|index| Shortcut::new(id(&format!("s{index}")), "One of many"))
        .collect::<Vec<Shortcut>>();
    let cases = [
        (Vec::new(), MalformedShortcut::Count),
        (too_many, MalformedShortcut::Count),
        (vec![record.clone(), record], MalformedShortcut::DuplicateId),
        (
            vec![Shortcut::new(id("blank"), "  ")],
            MalformedShortcut::Description,
        ),
    ];
    for (asked, malformed) in cases {
        let binding = shortcuts.bind(asked);
        assert_eq!(
            settled(&mut host, binding.next()),
            Ok(ShortcutEvent::Ended(ShortcutError::InvalidRequest(
                malformed
            ))),
            "{malformed:?}"
        );
    }
    assert!(
        plugin.shortcuts().bindings().is_empty(),
        "no system was asked"
    );
}

/// The end answers every `next` still waiting, not only the first: each later
/// `next` answers it too, so a caller waiting when it came hears it as well.
#[test]
fn the_end_answers_every_waiting_next() {
    let scenario = Scenario::new();
    let (mut host, plugin) = scripted(&scenario);
    let shortcuts =
        acquire_on::<GlobalShortcutCapability>(&mut host).expect("the scripted plugin provides it");
    let binding = shortcuts.bind(vec![Shortcut::new(id("record"), "Record")]);
    let system = plugin.shortcuts().bindings().remove(0);

    let first = binding.next();
    let second = binding.next();
    system.send(ShortcutEvent::Ended(ShortcutError::Revoked));
    assert_eq!(
        settled(&mut host, first),
        Ok(ShortcutEvent::Ended(ShortcutError::Revoked))
    );
    assert_eq!(
        settled(&mut host, second),
        Ok(ShortcutEvent::Ended(ShortcutError::Revoked)),
        "the second waiter hears the end too"
    );
}

/// A binding hands out what the system said in order, answers its end again
/// after it, and unbinds when dropped.
#[test]
fn a_binding_hears_the_system_in_order_and_unbinds_when_dropped() {
    let scenario = Scenario::new();
    let (mut host, plugin) = scripted(&scenario);
    let shortcuts =
        acquire_on::<GlobalShortcutCapability>(&mut host).expect("the scripted plugin provides it");
    let binding = shortcuts.bind(vec![Shortcut::new(id("record"), "Record")]);
    let system = plugin.shortcuts().bindings().remove(0);
    assert_eq!(system.shortcuts().len(), 1);

    let bound = ShortcutEvent::Bound(vec![BoundShortcut::new(id("record"), None)]);
    // One waits before the system speaks, the rest are queued.
    let waiting = binding.next();
    system.send(bound.clone());
    system.send(ShortcutEvent::Pressed(id("record")));
    system.send(ShortcutEvent::Released(id("record")));
    assert_eq!(settled(&mut host, waiting), Ok(bound));
    assert_eq!(
        settled(&mut host, binding.next()),
        Ok(ShortcutEvent::Pressed(id("record")))
    );
    assert_eq!(
        settled(&mut host, binding.next()),
        Ok(ShortcutEvent::Released(id("record")))
    );
    system.send(ShortcutEvent::Ended(ShortcutError::Revoked));
    system.send(ShortcutEvent::Pressed(id("record")));
    for _ in 0..2 {
        assert_eq!(
            settled(&mut host, binding.next()),
            Ok(ShortcutEvent::Ended(ShortcutError::Revoked)),
            "the end, and nothing sent after it"
        );
    }

    drop(binding);

    let binding = shortcuts.bind(vec![Shortcut::new(id("record"), "Record")]);
    let system = plugin.shortcuts().bindings().remove(1);
    assert!(system.is_held());
    let pending = binding.next();
    drop(binding);
    assert!(!system.is_held(), "dropping the binding unbinds");
    let _ = host.pump(Duration::ZERO);
    assert_eq!(
        settled(&mut host, pending),
        Err(AbandonedReason::ProviderDropped),
        "what still waited ends"
    );
}

/// A binding whose events nobody takes holds at most its bound: the oldest
/// press goes first, never the binding's answer.
#[test]
fn an_untaken_binding_drops_its_oldest_presses_and_keeps_its_answer() {
    let scenario = Scenario::new();
    let (mut host, plugin) = scripted(&scenario);
    let shortcuts =
        acquire_on::<GlobalShortcutCapability>(&mut host).expect("the scripted plugin provides it");
    let binding = shortcuts.bind(vec![Shortcut::new(id("record"), "Record")]);
    let system = plugin.shortcuts().bindings().remove(0);
    let bound = ShortcutEvent::Bound(vec![BoundShortcut::new(id("record"), None)]);
    system.send(bound.clone());
    // The presses fill their bound beside the answer; the release takes the
    // oldest press's place.
    for _ in 0..ShortcutFeed::MAX_QUEUED {
        system.send(ShortcutEvent::Pressed(id("record")));
    }
    system.send(ShortcutEvent::Released(id("record")));
    assert_eq!(binding.dropped(), 1);
    assert_eq!(settled(&mut host, binding.next()), Ok(bound));
}

/// A caller that stopped waiting does not take the next press: the press goes
/// to the next caller still waiting, or waits for the next `next`.
#[test]
fn a_press_skips_a_caller_that_stopped_waiting() {
    let scenario = Scenario::new();
    let (mut host, plugin) = scripted(&scenario);
    let shortcuts =
        acquire_on::<GlobalShortcutCapability>(&mut host).expect("the scripted plugin provides it");
    let binding = shortcuts.bind(vec![Shortcut::new(id("record"), "Record")]);
    let system = plugin.shortcuts().bindings().remove(0);

    drop(binding.next());
    let waiting = binding.next();
    system.send(ShortcutEvent::Pressed(id("record")));
    assert_eq!(
        settled(&mut host, waiting),
        Ok(ShortcutEvent::Pressed(id("record")))
    );

    drop(binding.next());
    system.send(ShortcutEvent::Released(id("record")));
    assert_eq!(
        settled(&mut host, binding.next()),
        Ok(ShortcutEvent::Released(id("record"))),
        "with nobody left waiting, the release waits for the next call"
    );
    assert_eq!(binding.dropped(), 0);
}

/// At most `MAX_WAITING` calls wait at once: past it the oldest ends, so
/// callers that stop waiting cannot grow the binding without bound.
#[test]
fn past_its_bound_the_oldest_waiting_call_ends() {
    let scenario = Scenario::new();
    let (mut host, plugin) = scripted(&scenario);
    let shortcuts =
        acquire_on::<GlobalShortcutCapability>(&mut host).expect("the scripted plugin provides it");
    let binding = shortcuts.bind(vec![Shortcut::new(id("record"), "Record")]);
    let system = plugin.shortcuts().bindings().remove(0);

    let oldest = binding.next();
    let mut rest = Vec::with_capacity(ShortcutFeed::MAX_WAITING);
    for _ in 0..ShortcutFeed::MAX_WAITING {
        rest.push(binding.next());
    }
    let _ = host.pump(Duration::ZERO);
    assert_eq!(
        settled(&mut host, oldest),
        Err(AbandonedReason::ProviderDropped),
        "the oldest call ends past the bound"
    );
    system.send(ShortcutEvent::Pressed(id("record")));
    assert_eq!(
        settled(&mut host, rest.swap_remove(0)),
        Ok(ShortcutEvent::Pressed(id("record"))),
        "the next oldest takes the press"
    );
}

/// A `Bound` or `Changed` carries the whole binding, so a newer one takes
/// the place of the one queued: an untaken binding holds one, and a `Changed`
/// that follows an untaken `Bound` keeps it a `Bound` with the newer list.
#[test]
fn a_newer_whole_binding_takes_the_place_of_the_queued_one() {
    let scenario = Scenario::new();
    let (mut host, plugin) = scripted(&scenario);
    let shortcuts =
        acquire_on::<GlobalShortcutCapability>(&mut host).expect("the scripted plugin provides it");
    let binding = shortcuts.bind(vec![Shortcut::new(id("record"), "Record")]);
    let system = plugin.shortcuts().bindings().remove(0);
    let triggered =
        |trigger: &str| vec![BoundShortcut::new(id("record"), Some(trigger.to_owned()))];
    system.send(ShortcutEvent::Bound(triggered("Ctrl+R")));
    system.send(ShortcutEvent::Pressed(id("record")));
    for trigger in ["Ctrl+1", "Ctrl+2", "Ctrl+3"] {
        system.send(ShortcutEvent::Changed(triggered(trigger)));
    }
    assert_eq!(
        settled(&mut host, binding.next()),
        Ok(ShortcutEvent::Bound(triggered("Ctrl+3")))
    );
    assert_eq!(
        settled(&mut host, binding.next()),
        Ok(ShortcutEvent::Pressed(id("record")))
    );
    system.send(ShortcutEvent::Changed(triggered("Ctrl+4")));
    system.send(ShortcutEvent::Changed(triggered("Ctrl+5")));
    assert_eq!(
        settled(&mut host, binding.next()),
        Ok(ShortcutEvent::Changed(triggered("Ctrl+5")))
    );
    assert_eq!(binding.dropped(), 0);
}

#[test]
fn a_sound_reaches_its_system() {
    let scenario = Scenario::new();
    let system = RecordedSounds::only(&[SystemSound::Click]);
    let plugin = ScriptedSystem::on(&scenario).with_sounds(system.clone());
    let mut host = HeadlessHost::with_scenario(HeadlessWindow::new(10, 10), &scenario, &plugin);
    let sounds = acquire_on::<SoundCapability>(&mut host).expect("the scripted plugin provides it");
    sounds.play(SystemSound::Alert);
    sounds.play(SystemSound::Click);
    assert_eq!(system.take_played(), [SystemSound::Click]);
}

/// An alert rings the host's bell and no other sound does; a desktop without a
/// bell has no sounds.
#[cfg(target_os = "linux")]
#[test]
fn a_linux_alert_is_the_hosts_bell() {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_platform::UnsupportedReason;
    use flui_platform::capability::Bell;
    use flui_system::SystemPlugin;

    let plugin = SystemPlugin::new();
    let mut host = HeadlessHost::with_plugin(HeadlessWindow::new(10, 10), &plugin);
    let refused = acquire_on::<SoundCapability>(&mut host).expect_err("the host has no bell");
    assert_eq!(refused.reason, UnsupportedReason::NotOnThisDevice);

    let mut host = HeadlessHost::with_plugin(HeadlessWindow::new(10, 10), &plugin);
    let rung = Rc::new(Cell::new(0));
    let ring = Rc::clone(&rung);
    host.install_bell(Bell::new(move || ring.set(ring.get() + 1)));
    let sounds = acquire_on::<SoundCapability>(&mut host).expect("the host has a bell");
    for (sound, rings) in [
        (SystemSound::Click, 0),
        (SystemSound::Tick, 0),
        (SystemSound::Alert, 1),
    ] {
        rung.set(0);
        sounds.play(sound);
        assert_eq!(
            (sounds.has(sound), rung.get()),
            (rings > 0, rings),
            "{sound:?}"
        );
    }
}
