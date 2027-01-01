//! The X11 adapter against a real X server.
//!
//! CI runs the crate's tests under `xvfb-run`, which sets `DISPLAY`. The test
//! skips without it, and also skips on any server that is not a bare Xvfb
//! screen: it turns the screen off and on again, which nobody wants done to
//! their desktop.

use crate::hold::hold_for;
use flui_foundation::testing::capability::Capability;
use std::os::fd::AsFd;
use std::sync::Arc;
use std::time::Duration;

use rustix::event::{EventfdFlags, eventfd};
use x11rb::protocol::randr::{self, Rotation};
use x11rb::rust_connection::RustConnection;

use super::*;

/// A watchdog that ends a wait that never returns: it makes `step` report
/// `Stopped`, which the test then fails on.
fn watchdog(stop: &Arc<rustix::fd::OwnedFd>, after: Duration) {
    let stop = Arc::clone(stop);
    std::thread::spawn(move || {
        hold_for(after);
        let _ = rustix::io::write(stop.as_fd(), &1_u64.to_ne_bytes());
    });
}

/// Step until the session reports a change, failing if it stops first.
fn until_changed(session: &mut X11Session, stop: &rustix::fd::OwnedFd) {
    loop {
        match session
            .step(stop.as_fd())
            .expect("the session keeps running")
        {
            Step::Changed => return,
            Step::Idle => {}
            Step::Stopped => panic!("no change was published within the time allowed"),
        }
    }
}

/// A refusal from the server (an output unplugged between the request that
/// named it and its reply) is a read that met a configuration in flux; only a
/// failed connection ends the session.
#[test]
fn a_refused_request_is_a_state_in_flux_not_a_dead_session() {
    use x11rb::errors::{ConnectionError, ReplyError};
    use x11rb::x11_utils::X11Error;

    let refusal = X11Error {
        error_kind: x11rb::protocol::ErrorKind::Value,
        error_code: 2,
        sequence: 7,
        bad_value: 0x42,
        minor_opcode: 9,
        major_opcode: 140,
        extension_name: Some("RANDR".into()),
        request_name: Some("GetOutputInfo"),
    };
    assert!(matches!(
        settle::<u8>(Err(ReplyError::X11Error(refusal))),
        Ok(None)
    ));
    assert!(matches!(settle(Ok(3_u8)), Ok(Some(3))));
    assert!(matches!(
        settle::<u8>(Err(ReplyError::ConnectionError(
            ConnectionError::UnknownError
        ))),
        Err(DisplayError::Connection { .. })
    ));
}

#[test]
fn a_randr_reconfiguration_on_a_real_server_is_published() {
    let present = std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty());
    if Capability::X11.offered(present.then_some(())).is_none() {
        return;
    }
    let mut session = X11Session::connect().expect("the X server answers");
    let before = session.views();
    // The test reconfigures the screen, which is not to be a person's own.
    let bare = before.len() == 1 && before[0].name == "screen";
    if Capability::X11.offered(bare.then_some(())).is_none() {
        return;
    }
    let natives = before[0].natives.clone();
    let [crtc] = natives[..] else {
        panic!("BUG: a bare Xvfb screen is driven by one CRTC");
    };

    let control = RustConnection::connect(None)
        .expect("a second connection")
        .0;
    let root = control.setup().roots[0].root;
    let configure = |mode: u32, x: i16, y: i16, outputs: &[randr::Output]| {
        let config = randr::get_screen_resources_current(&control, root)
            .expect("request")
            .reply()
            .expect("resources")
            .config_timestamp;
        randr::set_crtc_config(
            &control,
            crtc,
            x11rb::CURRENT_TIME,
            config,
            x,
            y,
            mode,
            Rotation::ROTATE0,
            outputs,
        )
        .expect("request")
        .reply()
        .expect("the server applies the configuration");
    };
    let info = randr::get_crtc_info(&control, crtc, x11rb::CURRENT_TIME)
        .expect("request")
        .reply()
        .expect("crtc info");

    let stop = Arc::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).expect("fd"));
    watchdog(&stop, Duration::from_secs(20));

    // A change of the desktop reads the work area again and nothing else: the
    // outputs did not change, and reading them is a request for each. (Part
    // of this test for the same reason as the wake below.)
    let mut probes = 0;
    // The requests the session made so far, these probes aside: each request
    // of a connection takes the next sequence number.
    let mut requests_made = |session: &X11Session| {
        let cookie = xproto::get_input_focus(&session.connection).expect("request");
        let sequence = cookie.sequence_number();
        cookie.reply().expect("the server answers");
        probes += 1;
        sequence - probes
    };
    let desktop = xproto::intern_atom(&control, false, b"_NET_CURRENT_DESKTOP")
        .expect("request")
        .reply()
        .expect("the atom")
        .atom;
    let before_change = requests_made(&session);
    xproto::change_property(
        &control,
        xproto::PropMode::REPLACE,
        root,
        desktop,
        AtomEnum::CARDINAL,
        32,
        1,
        &1_u32.to_ne_bytes(),
    )
    .expect("request")
    .check()
    .expect("the server sets the property");
    // A step that finds no event yet waits for one and reads nothing.
    let read = loop {
        match session
            .step(stop.as_fd())
            .expect("the session keeps running")
        {
            Step::Stopped => panic!("the desktop's change was never read"),
            Step::Changed => panic!("a desktop with no work area changes no display"),
            Step::Idle => {}
        }
        let read = requests_made(&session) - before_change;
        if read > 0 {
            break read;
        }
    };
    xproto::delete_property(&control, root, desktop)
        .expect("request")
        .check()
        .expect("the server deletes the property");
    assert!(
        read <= 2,
        "a change of the desktop made {read} requests: the work area is two properties"
    );
    // The deletion is one more change of the desktop. It is read here: heard
    // with the events below, it would have their work area read at once.
    let before_deletion = requests_made(&session);
    while requests_made(&session) == before_deletion {
        let step = session.step(stop.as_fd());
        assert!(
            !matches!(step.expect("the session keeps running"), Step::Stopped),
            "the desktop's deletion was never read"
        );
    }

    // A step stops hearing at its cap. With more events than that already
    // read off the socket, none of the first ones about the displays, the
    // step comes back for the rest: the socket is quiet, so a step that
    // waited on it would sleep on the work area's change behind them.
    let atom = |name: &[u8]| {
        xproto::intern_atom(&control, false, name)
            .expect("request")
            .reply()
            .expect("the atom")
            .atom
    };
    let set = |property: xproto::Atom, values: &[u32]| {
        let bytes: Vec<u8> = values
            .iter()
            .flat_map(|value| value.to_ne_bytes())
            .collect();
        xproto::change_property(
            &control,
            xproto::PropMode::REPLACE,
            root,
            property,
            AtomEnum::CARDINAL,
            32,
            u32::try_from(values.len()).expect("a few values"),
            &bytes,
        )
        .expect("request");
    };
    // Two round trips: the server has sent the session every event before
    // the session steps.
    let sent = || {
        for _ in 0..2 {
            xproto::get_input_focus(&control)
                .expect("request")
                .reply()
                .expect("the server answers");
        }
    };
    let (unrelated, work_area) = (atom(b"FLUI_TEST_UNRELATED"), atom(b"_NET_WORKAREA"));
    for value in 0..u32::try_from(2 * MAX_STEP_EVENTS).expect("the cap fits") {
        set(unrelated, &[value]);
    }
    set(work_area, &[0, 0, 100, 100]);
    sent();
    until_changed(&mut session, &stop);
    assert_eq!(
        session.views()[0].bounds.usable().size(),
        Size::new(100.0, 100.0),
        "the work area behind the unrelated events was read"
    );
    for property in [unrelated, work_area] {
        xproto::delete_property(&control, root, property).expect("request");
    }
    sent();
    until_changed(&mut session, &stop);
    assert_eq!(session.views(), before, "the work area is gone again");

    // Turning the screen off removes the display.
    configure(0, info.x, info.y, &[]);
    until_changed(&mut session, &stop);
    assert_eq!(session.views(), [], "the screen is off");

    // Turning it back on brings back the same display.
    configure(info.mode, info.x, info.y, &info.outputs);
    until_changed(&mut session, &stop);
    assert_eq!(session.views(), before);

    // Reconfigurations in quick succession: the notifies of the later ones can
    // arrive while an earlier one is being read, and must not be left unseen.
    // However the reads interleave, the session ends on the final state.
    for _ in 0..8 {
        configure(0, info.x, info.y, &[]);
        configure(info.mode, info.x, info.y, &info.outputs);
    }
    while session.views() != before {
        match session
            .step(stop.as_fd())
            .expect("the session keeps running")
        {
            Step::Stopped => panic!("the final state was never read"),
            Step::Changed | Step::Idle => {}
        }
    }

    // A change made while the machine slept sends the process no event, so the
    // snapshot taken after a wake reads the outputs from the server again
    // rather than resolving the list last held. No watcher runs here, as when
    // the display thread has not heard of the change. (Part of this test, not
    // a test of its own: two tests reconfiguring one server would race.)
    use crate::display::linux::protocol::Environment;
    use crate::display::linux::source::LinuxDisplays;
    use crate::owner::notices::StaleOnWake;

    let displays = LinuxDisplays::new(Environment::current());
    let outputs = || displays.snapshot().expect("a snapshot").displays().len();
    assert_eq!(outputs(), 1);
    configure(0, info.x, info.y, &[]);
    assert_eq!(outputs(), 1, "nothing told the source the screen went");
    displays.mark_stale();
    assert_eq!(outputs(), 0, "the wake read the server again");
    configure(info.mode, info.x, info.y, &info.outputs);
}
