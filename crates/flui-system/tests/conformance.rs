//! The crate's conformance table (ADR-0154 §10): what every provider of the
//! system services keeps, run against the scripted doubles and against the
//! platform's own providers (the Windows shell, AppKit, the Linux portal).
//!
//! A row asks only what no user has to answer and nothing on the machine
//! changes for: a refusal the seam owes, a window that closed, an entry's
//! shared state, what the system is and where the user's home is. The first row
//! holds the presence of each service to the parity document; the later ones skip
//! a service this host refuses. A row that would show
//! a dialog, launch something, bind a key or write a start-up entry is not
//! here, and its run on a desktop is owed in the parity source.
//!
//! What the table proves of the platform's providers is narrow: its windows
//! are headless, with no native handle, and its requests are refused at the
//! seam, so beyond acquisition no request reaches a provider's OS code. The
//! exceptions read the system's name and the user's home folder, which
//! changes nothing. Each provider's own behaviour is tested beside it,
//! behind its OS seam, with the system's answers as inputs (`win32::*::tests`
//! on Windows, the portal's tests on a private bus on Linux, `macos::*::tests`
//! and `android::*::tests` as models on every host, the Android dialogs over
//! a stand-in Activity).
//!
//! The web providers reach their page through a canvas window, which the
//! headless host does not make, and this harness waits on threads a page
//! does not have: their rows run in a browser instead
//! (`web::tests::the_web_providers_keep_the_system_services_contract`).

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use flui_platform::capability::scripted::Scenario;
use flui_platform::capability::{
    AbandonedReason, Capability, CapabilityRegistrar, Completion, Plugin, RegisteredProvider,
};
use flui_platform::launch::{LaunchError, LauncherCapability};
use flui_platform::sound::SoundCapability;
use flui_platform::text::spelling::SpellingCapability;
use flui_platform::{Unsupported, UnsupportedReason};
use flui_sdk::view::{CloseReason, LifecycleContext};
use flui_system::SystemPlugin;
use flui_system::autostart::{
    AutostartCapability, AutostartError, AutostartRequest, MalformedAutostart,
};
use flui_system::dialog::{
    DialogError, FileDialogCapability, MalformedRequest, MessageBoxCapability, MessageBoxRequest,
    OpenRequest, SaveRequest,
};
use flui_system::grant::{Grant, GrantCapability, GrantError, GrantKind, GrantResult};
use flui_system::notifications::NotificationCapability;
use flui_system::os::{Architecture, OsCapability};
use flui_system::quick_actions::QuickActionCapability;
use flui_system::secrets::SecretCapability;
use flui_system::share::{MalformedShare, ShareCapability, ShareError, ShareRequest};
use flui_system::shortcuts::{
    GlobalShortcutCapability, MalformedShortcut, ShortcutError, ShortcutEvent,
};
use flui_system::status_icon::StatusIconCapability;
use flui_system::taskbar::{EntryState, Progress, TaskbarCapability};
use flui_system::testing::ScriptedSystem;
use flui_system::user_dirs::{UserDir, UserDirCapability};
use flui_testing::host::{HeadlessHost, HeadlessWindow};

use crate::parity_marks::{Mark, Marks};
use crate::{CapabilitySlot, acquire_in, outcome_slot, turn, within};

/// Whose providers a row runs against.
#[derive(Clone, Copy, Debug)]
enum Subject {
    /// The scripted doubles, with nothing scripted: a row that reaches the
    /// system fails the scenario.
    Scripted,
    /// The platform's own providers ([`SystemPlugin`]).
    Platform,
}

/// One subject's host, and the scenario a scripted subject runs on.
struct Bench {
    host: HeadlessHost,
    scenario: Option<Scenario>,
}

impl Bench {
    fn new(subject: Subject) -> Self {
        match subject {
            Subject::Scripted => {
                let scenario = Scenario::new();
                let plugin = ScriptedSystem::on(&scenario);
                let host =
                    HeadlessHost::with_scenario(HeadlessWindow::new(10, 10), &scenario, &plugin);
                Self {
                    host,
                    scenario: Some(scenario),
                }
            }
            Subject::Platform => Self {
                host: HeadlessHost::with_plugin(HeadlessWindow::new(10, 10), &SystemPlugin::new()),
                scenario: None,
            },
        }
    }

    /// The handle of `C`, acquired in a window of its own, or `None` when
    /// the platform's host refuses it for a lasting reason.
    fn handle<C: Capability>(&mut self) -> Option<C::Handle> {
        let window = self.host.open_window(HeadlessWindow::new(10, 10));
        lasting(acquire_in::<C>(&mut self.host, window))
    }

    /// Nothing reached a scripted system that no step answered.
    fn verify(&self) {
        if let Some(scenario) = &self.scenario {
            scenario.verify().expect("no row reaches the system");
        }
    }
}

/// `acquired`, or `None` for a lasting refusal: not on this host yet, not
/// on this platform, or a declaration the headless host does not make (the
/// application's id, which a Linux launcher entry is named by). Any other
/// refusal fails.
fn lasting<H>(acquired: Result<H, Unsupported>) -> Option<H> {
    match acquired {
        Ok(handle) => Some(handle),
        Err(refusal) => {
            assert!(
                matches!(
                    refusal.reason,
                    UnsupportedReason::NotYetOnThisHost
                        | UnsupportedReason::NotOnThisPlatform
                        | UnsupportedReason::NotDeclared { .. }
                ),
                "a provider is there or refused for a lasting reason: {refusal:?}"
            );
            None
        }
    }
}

type Slot<T> = Rc<RefCell<Option<Result<T, AbandonedReason>>>>;

fn land<T: 'static>(completion: Completion<T>) -> Slot<T> {
    let slot = outcome_slot::<Result<T, AbandonedReason>>();
    let into = Rc::clone(&slot);
    completion.on_complete(move |outcome| *into.borrow_mut() = Some(outcome));
    slot
}

fn land_dialog<T: 'static>(dialog: flui_system::dialog::Dialog<T>) -> Slot<T> {
    let slot = outcome_slot::<Result<T, AbandonedReason>>();
    let into = Rc::clone(&slot);
    dialog.on_complete(move |outcome| *into.borrow_mut() = Some(outcome));
    slot
}

/// Turn the owner until `slot` lands, for an answer a provider's thread
/// gives: ten seconds at most.
fn settle<T>(bench: &mut Bench, slot: &Slot<T>) -> Result<T, AbandonedReason> {
    let limit = std::time::Duration::from_secs(10);
    flui_testing::eventually("the answer comes", limit, || {
        turn(&mut bench.host);
        slot.borrow_mut().take()
    })
}

/// What `bench` answers for `C`, and the name it is known by.
fn answer<C: Capability>(bench: &mut Bench) -> (&'static str, Result<(), UnsupportedReason>) {
    let window = bench.host.open_window(HeadlessWindow::new(10, 10));
    let acquired = acquire_in::<C>(&mut bench.host, window);
    (
        C::NAME,
        acquired.map(drop).map_err(|refused| refused.reason),
    )
}

/// The column of `platform-parity.toml` for the system the test runs on. Wayland's stands for
/// Linux: the services are the desktop's, and `offer::tests` holds X11's to the same answers.
#[cfg(not(target_arch = "wasm32"))]
fn this_system() -> &'static str {
    match std::env::consts::OS {
        "linux" => "wayland",
        system => system,
    }
}

/// The services given only to an application that says something of itself, which this host's does
/// not: its id for the secrets and the Linux launcher entry, a link scheme that an action or a
/// notification comes back by.
const ASK_FOR_A_DECLARATION: [&str; 4] = [
    SecretCapability::NAME,
    TaskbarCapability::NAME,
    QuickActionCapability::NAME,
    NotificationCapability::NAME,
];

/// A service the parity document promises on this system answers, or asks for what the headless
/// host's application does not declare; one it does not promise is refused for good or until FLUI
/// has it. The doubles answer for every service.
#[cfg(not(target_arch = "wasm32"))]
fn each_service_is_there_exactly_where_it_is_promised(subject: Subject) {
    let mut bench = Bench::new(subject);
    let answers = [
        answer::<LauncherCapability>(&mut bench),
        answer::<FileDialogCapability>(&mut bench),
        answer::<MessageBoxCapability>(&mut bench),
        answer::<ShareCapability>(&mut bench),
        answer::<AutostartCapability>(&mut bench),
        answer::<GlobalShortcutCapability>(&mut bench),
        answer::<TaskbarCapability>(&mut bench),
        answer::<UserDirCapability>(&mut bench),
        answer::<QuickActionCapability>(&mut bench),
        answer::<OsCapability>(&mut bench),
        answer::<GrantCapability>(&mut bench),
        answer::<SecretCapability>(&mut bench),
        answer::<NotificationCapability>(&mut bench),
        answer::<StatusIconCapability>(&mut bench),
        answer::<SpellingCapability>(&mut bench),
        answer::<SoundCapability>(&mut bench),
    ];
    let mut registrar = CapabilityRegistrar::new();
    SystemPlugin::new().register(&mut registrar);
    let registered: BTreeSet<_> = registrar
        .into_entries()
        .iter()
        .map(RegisteredProvider::name)
        .collect();
    let asked: BTreeSet<_> = answers.iter().map(|(name, _)| *name).collect();
    assert_eq!(asked, registered, "every service of the plugin is asked");

    let marks = Marks::read();
    let wrong: Vec<_> = answers
        .into_iter()
        .filter(|(name, answer)| {
            let scripted = matches!(subject, Subject::Scripted);
            let promised = match subject {
                Subject::Scripted => true,
                Subject::Platform => marks.of(name, this_system()) == Mark::There,
            };
            let fits = match answer {
                // This host names no application, and a system tells the secrets of one from
                // another's by its id.
                Ok(()) => promised && (scripted || *name != SecretCapability::NAME),
                Err(UnsupportedReason::NotDeclared { .. }) => {
                    promised && ASK_FOR_A_DECLARATION.contains(name)
                }
                // The bell of the window server, which the headless host has not.
                Err(UnsupportedReason::NotOnThisDevice) => {
                    promised && *name == SoundCapability::NAME
                }
                Err(UnsupportedReason::NotOnThisPlatform | UnsupportedReason::NotYetOnThisHost) => {
                    !promised
                }
                Err(_) => false,
            };
            !fits
        })
        .collect();
    assert!(wrong.is_empty(), "{subject:?}: {wrong:?}");
    bench.verify();
}

/// A refusal the seam owes settles at an owner turn, never inside the call.
fn a_refusal_settles_at_an_owner_turn_never_inside_the_call(subject: Subject) {
    let mut bench = Bench::new(subject);
    let Some(launcher) = bench.handle::<LauncherCapability>() else {
        return;
    };
    let relative = land(launcher.open_path(std::path::Path::new("relative.pdf")));
    assert!(relative.borrow().is_none(), "never inside the call");
    turn(&mut bench.host);
    assert_eq!(*relative.borrow(), Some(Ok(Err(LaunchError::RelativePath))));
    bench.verify();
}

/// A malformed request is refused without asking the system, for every
/// service that takes one.
fn a_malformed_request_is_refused_without_asking_the_system(subject: Subject) {
    let mut bench = Bench::new(subject);
    let dialog = bench
        .handle::<FileDialogCapability>()
        .map(|dialogs| land_dialog(dialogs.save(SaveRequest::new().suggested_name("dir/name"))));
    let message = bench
        .handle::<MessageBoxCapability>()
        .map(|boxes| land_dialog(boxes.show(MessageBoxRequest::new(""))));
    let share = bench
        .handle::<ShareCapability>()
        .map(|share| land(share.share(ShareRequest::new())));

    let autostart = bench
        .handle::<AutostartCapability>()
        .map(|autostart| land(autostart.request(AutostartRequest::enable().reason(" "))));
    let binding = bench
        .handle::<GlobalShortcutCapability>()
        .map(|shortcuts| shortcuts.bind(Vec::new()));
    let bound = binding.as_ref().map(|binding| land(binding.next()));
    turn(&mut bench.host);
    if let Some(dialog) = dialog {
        assert_eq!(
            *dialog.borrow(),
            Some(Ok(Err(DialogError::InvalidRequest(
                MalformedRequest::SuggestedName
            ))))
        );
    }
    if let Some(message) = message {
        assert_eq!(
            *message.borrow(),
            Some(Ok(Err(DialogError::InvalidRequest(
                MalformedRequest::EmptyMessage
            ))))
        );
    }
    if let Some(share) = share {
        assert_eq!(
            *share.borrow(),
            Some(Ok(Err(ShareError::InvalidRequest(MalformedShare::Empty))))
        );
    }

    if let Some(autostart) = autostart {
        assert_eq!(
            *autostart.borrow(),
            Some(Ok(Err(AutostartError::InvalidRequest(
                MalformedAutostart::Reason
            ))))
        );
    }
    if let Some(bound) = bound {
        assert_eq!(
            *bound.borrow(),
            Some(Ok(ShortcutEvent::Ended(ShortcutError::InvalidRequest(
                MalformedShortcut::Count
            ))))
        );
    }
    bench.verify();
}

/// The handles of a closed window answer that it closed, and never ask the
/// system.
fn a_closed_windows_handles_never_ask_the_system(subject: Subject) {
    let mut bench = Bench::new(subject);
    let window = bench.host.open_window(HeadlessWindow::new(10, 10));
    let slots = (
        CapabilitySlot::<FileDialogCapability>::new(),
        CapabilitySlot::<MessageBoxCapability>::new(),
        CapabilitySlot::<ShareCapability>::new(),
    );
    let into = slots.clone();
    within(
        &mut bench.host,
        Some(window),
        move |ctx: &dyn LifecycleContext| {
            into.0.fill(ctx);
            into.1.fill(ctx);
            into.2.fill(ctx);
        },
    );
    let dialogs = lasting(slots.0.take());
    let boxes = lasting(slots.1.take());
    let share = lasting(slots.2.take());
    assert!(bench.host.request_close(window, CloseReason::User));
    turn(&mut bench.host);

    let opened = dialogs.map(|dialogs| land_dialog(dialogs.open(OpenRequest::files())));
    let shown = boxes.map(|boxes| land_dialog(boxes.show(MessageBoxRequest::new("Saved"))));
    let shared = share.map(|share| land(share.share(ShareRequest::new().text("x"))));
    turn(&mut bench.host);
    if let Some(opened) = opened {
        assert_eq!(*opened.borrow(), Some(Ok(Err(DialogError::WindowClosed))));
    }
    if let Some(shown) = shown {
        assert_eq!(*shown.borrow(), Some(Ok(Err(DialogError::WindowClosed))));
    }
    if let Some(shared) = shared {
        assert_eq!(*shared.borrow(), Some(Ok(Err(ShareError::WindowClosed))));
    }
    bench.verify();
}

/// The launcher entry is the application's: what one handle sets, another
/// handle of the runtime reads, and setting it again changes nothing. On
/// the platform no headless window has a button, so nothing is shown.
fn the_launcher_entry_handles_share_one_state(subject: Subject) {
    let mut bench = Bench::new(subject);
    let (Some(one), Some(other)) = (
        bench.handle::<TaskbarCapability>(),
        bench.handle::<TaskbarCapability>(),
    ) else {
        return;
    };
    one.set_count(Some(3));
    other.set_progress(Progress::Indeterminate);
    let expected = EntryState::new(Progress::Indeterminate, Some(3));
    assert_eq!(one.state(), expected);
    assert_eq!(other.state(), expected);
    bench.verify();
}

/// The OS says what it is, and the user's home folder is an absolute path
/// that exists. A scripted subject answers what its script says, which the
/// services' tests check; here it is asked nothing.
fn the_os_names_itself_and_the_users_home(subject: Subject) {
    if matches!(subject, Subject::Scripted) {
        return;
    }
    let mut bench = Bench::new(subject);
    let os = bench.handle::<OsCapability>();
    let info = os.expect("every desktop says what it is").info();
    assert_ne!(info.name, "");
    assert_ne!(info.architecture, Architecture::Other);
    // A Linux distribution may state no version.
    assert!(
        info.version
            .map_or(cfg!(target_os = "linux"), |version| version.major > 0),
        "{info:?}"
    );
    let Some(dirs) = bench.handle::<UserDirCapability>() else {
        return;
    };
    let home = land(dirs.locate(UserDir::Home));
    let path = settle(&mut bench, &home)
        .expect("not abandoned")
        .expect("the system names folders")
        .expect("the user has a home");
    assert!(path.is_absolute() && path.is_dir(), "{}", path.display());
}

/// A grant another kind of system made is refused without asking the system,
/// at an owner turn: no host the table runs on keeps Android's content URIs.
fn a_foreign_grant_is_refused_without_asking_the_system(subject: Subject) {
    let mut bench = Bench::new(subject);
    let Some(grants) = bench.handle::<GrantCapability>() else {
        return;
    };
    let foreign = Grant::try_new(GrantKind::ContentUri, &b"content://media/1"[..])
        .expect("a payload a grant holds");
    let resolved = land_resolving(grants.resolve(&foreign, 1024));
    assert!(resolved.borrow().is_none(), "never inside the call");
    turn(&mut bench.host);
    let refusal = resolved
        .borrow_mut()
        .take()
        .expect("settled at the turn")
        .expect("not abandoned")
        .expect_err("a foreign grant reaches nothing");
    assert_eq!(refusal, GrantError::Foreign);
    bench.verify();
}

/// A path grant that names no file the layer reaches (a relative path, a
/// share, a pipe) is refused before any file system call: answered by the
/// seam's typed refusal, never by what the file system would have said of
/// it. The scripted subject keeps no path grants.
fn a_path_the_seam_refuses_is_refused_before_the_file_system(subject: Subject) {
    if matches!(subject, Subject::Scripted) {
        return;
    }
    let mut bench = Bench::new(subject);
    let Some(grants) = bench.handle::<GrantCapability>() else {
        return;
    };
    let malformed = GrantError::Failed(flui_platform::SystemFailure::MalformedAnswer);
    let cases: Vec<(&str, Grant, GrantError)> = if cfg!(windows) {
        let wide = |path: &str| {
            let payload = path
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>();
            Grant::try_new(GrantKind::WindowsPath, payload).expect("a payload a grant holds")
        };
        vec![
            (
                "a share",
                wide(r"\\server\share\notes.txt"),
                GrantError::NotLocal,
            ),
            (
                "a verbatim share",
                wide(r"\\?\UNC\server\share\notes.txt"),
                GrantError::NotLocal,
            ),
            ("a pipe", wide(r"\\.\pipe\notes"), GrantError::NotLocal),
            ("a relative path", wide(r"notes.txt"), malformed),
        ]
    } else {
        vec![(
            "a relative path",
            Grant::try_new(GrantKind::UnixPath, &b"notes.txt"[..]).expect("a payload"),
            malformed,
        )]
    };
    for (name, grant, refusal) in cases {
        let resolved = land_resolving(grants.resolve(&grant, 1024));
        let answer = settle(&mut bench, &resolved).expect("not abandoned").err();
        assert_eq!(answer, Some(refusal), "{name}");
    }
    bench.verify();
}

/// The scripted double's grants stand in for this host's kind of grant, the
/// one its provider takes, and carry the double's tag: each platform's
/// provider still answers one `Foreign`, without asking its system.
fn a_scripted_grant_is_foreign_to_every_system(subject: Subject) {
    if matches!(subject, Subject::Scripted) {
        return;
    }
    let mut bench = Bench::new(subject);
    let Some(grants) = bench.handle::<GrantCapability>() else {
        return;
    };
    let scripted =
        flui_system::testing::GrantStore::new().grant(std::env::temp_dir().join("scripted.txt"));
    let resolved = land_resolving(grants.resolve(&scripted, 1024));
    turn(&mut bench.host);
    let refusal = resolved
        .borrow_mut()
        .take()
        .expect("settled at the turn")
        .expect("not abandoned")
        .err();
    assert_eq!(refusal, Some(GrantError::Foreign));
    bench.verify();
}

fn land_resolving(resolving: flui_system::grant::Resolving) -> Slot<GrantResult> {
    let slot = outcome_slot::<Result<GrantResult, AbandonedReason>>();
    let into = Rc::clone(&slot);
    resolving.on_complete(move |outcome| *into.borrow_mut() = Some(outcome));
    slot
}

/// A row of the table: its name and what it checks of a subject.
type Row = (&'static str, fn(Subject));

/// The table: each row, run against each subject.
#[test]
fn every_provider_keeps_the_system_services_contract() {
    let rows: [Row; 9] = [
        (
            "each_service_is_there_exactly_where_it_is_promised",
            each_service_is_there_exactly_where_it_is_promised,
        ),
        (
            "a_refusal_settles_at_an_owner_turn_never_inside_the_call",
            a_refusal_settles_at_an_owner_turn_never_inside_the_call,
        ),
        (
            "a_malformed_request_is_refused_without_asking_the_system",
            a_malformed_request_is_refused_without_asking_the_system,
        ),
        (
            "a_closed_windows_handles_never_ask_the_system",
            a_closed_windows_handles_never_ask_the_system,
        ),
        (
            "the_launcher_entry_handles_share_one_state",
            the_launcher_entry_handles_share_one_state,
        ),
        (
            "the_os_names_itself_and_the_users_home",
            the_os_names_itself_and_the_users_home,
        ),
        (
            "a_foreign_grant_is_refused_without_asking_the_system",
            a_foreign_grant_is_refused_without_asking_the_system,
        ),
        (
            "a_path_the_seam_refuses_is_refused_before_the_file_system",
            a_path_the_seam_refuses_is_refused_before_the_file_system,
        ),
        (
            "a_scripted_grant_is_foreign_to_every_system",
            a_scripted_grant_is_foreign_to_every_system,
        ),
    ];
    for subject in [Subject::Scripted, Subject::Platform] {
        for (name, row) in rows {
            // Named before it runs, so a failing row's panic follows its
            // name in the output.
            eprintln!("row {name} against {subject:?}");
            row(subject);
        }
    }
}
