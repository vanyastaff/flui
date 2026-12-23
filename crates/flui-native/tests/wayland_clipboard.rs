//! The native Wayland host's clipboard between two clients of a real
//! compositor: a Weston on an X server of the harness's own, with the kiosk
//! shell, which gives the keyboard to the window shown last and back to the
//! one before when it closes. A compositor tells a client its seat's
//! selection only as the keyboard enters one of its surfaces, so each
//! client reads what the other wrote once its own window has the keyboard.
//!
//! Its own harness, as `wayland_input`: it starts Xvfb and a Weston before
//! anything connects and names that Weston for the process. A run without
//! Xvfb or Weston is skipped, and fails where `FLUI_REQUIRE_WAYLAND` is set.

fn main() {
    #[cfg(target_os = "linux")]
    cases::main();
}

#[cfg(target_os = "linux")]
#[path = "support/weston_x11.rs"]
mod weston_x11;

#[cfg(target_os = "linux")]
#[path = "support/wayland_clients.rs"]
mod wayland_clients;

#[cfg(target_os = "linux")]
mod cases {
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    use flui_native::testing::clipboard::{
        a_concealed_write_stays_out_of_history, write_unobserved,
    };
    use flui_native::testing::wayland::selection_offers_concealed_hint;
    use flui_native::{ExpiredClear, ExpiredEntry, Platform as _};
    use flui_platform::transfer::data::{Mime, TransferLimits, TransferPayload};
    use flui_platform::{
        ClipboardAsk, ClipboardError, ClipboardExpiry, ClipboardFormat, ClipboardPayloadRead,
        ClipboardWrite,
    };
    use flui_testing::window_commands::AdmitAndApply as _;

    use super::wayland_clients::{Client, STEP};
    use super::weston_x11::Session;

    /// The output's size, which the kiosk shell gives every window.
    const OUTPUT: (u16, u16) = (320, 240);

    /// What the second client copies beside its text: markup, and bytes of a
    /// media type of its own that are no text.
    const MARKUP: &str = "<b>written</b> by the second";
    const CUSTOM: &str = "application/x-flui-clipboard-test";
    const BYTES: [u8; 5] = [0xDE, 0xAD, 0x00, 0xEF, 0x42];

    pub(super) fn main() {
        let arguments = libtest_mimic::Arguments::from_args();
        let session = (!arguments.list)
            .then(|| Session::start("kiosk-shell.so", OUTPUT, "flui-wayland-clipboard"))
            .flatten();
        let trials = vec![libtest_mimic::Trial::test(
            "the_selection_crosses_between_clients",
            move || {
                match &session {
                    Some(session) => the_selection_crosses_between_clients(session),
                    None => eprintln!("skipped: no Xvfb or Weston to run against"),
                }
                Ok(())
            },
        )];
        libtest_mimic::run(&arguments, trials).exit();
    }

    fn write(client: &Client, text: &str) {
        write_unobserved(&*client.platform.clipboard(), ClipboardWrite::text(text));
    }

    fn read(client: &Client) -> Option<std::sync::Arc<str>> {
        client.read(|answer| client.platform.clipboard().read_text(answer))
    }

    /// One client writes twice under one input, reading each back, then
    /// concealed under it; a second, whose window takes the
    /// keyboard, reads the first's selection through the compositor and
    /// writes its own; once the second's window closes and the keyboard is
    /// back, the first reads the second's text and its richer forms, then writes concealed under
    /// that new input and reads it back.
    fn the_selection_crosses_between_clients(session: &Session) {
        // Weston's X11 backend gives its seat's keyboard to a client while its
        // output window has the X focus, which the harness's X connection
        // gives it; the case holds that connection to its end.
        let screen = session.screen();
        let _focus = (screen.connection, screen.root, screen.origin);
        let first = Client::open("first");
        write(&first, "written by the first");
        assert_eq!(
            read(&first).as_deref(),
            Some("written by the first"),
            "a client reads back what it owns"
        );
        // A second write with no input between is under the same serial:
        // Weston up to 14 takes no second selection under it, so the source
        // already set answers the new text.
        write(&first, "written again by the first");
        assert_eq!(
            read(&first).as_deref(),
            Some("written again by the first"),
            "a client reads back its latest write"
        );
        // A concealed write under that serial offers another set of types,
        // which takes a new source. Weston up to 14 keeps the source it
        // holds, which offers no hint and so never answers the concealed
        // text: that write does not reach the clipboard. The first client
        // must follow which source the compositor kept: the one it dropped
        // is never cancelled, and owning it would keep the first reading its
        // own text after the second client copies.
        write_unobserved(
            &*first.platform.clipboard(),
            ClipboardWrite::text("concealed by the first").concealed(),
        );
        first.turn();

        let (said, heard) = mpsc::channel();
        let (stop, stopped) = mpsc::channel::<()>();
        let second = std::thread::spawn(move || {
            let second = Client::open("second");
            let first_text = read(&second);
            let marked = selection_offers_concealed_hint(&second.platform);
            write_unobserved(
                &*second.platform.clipboard(),
                ClipboardWrite::text("written by the second")
                    .with(TransferPayload::Html(MARKUP.into()))
                    .with(TransferPayload::Custom {
                        mime: Mime::new(CUSTOM),
                        bytes: BYTES.into(),
                    }),
            );
            // A turn sends the selection before the window closes.
            second.turn();
            second.window.close_for_cleanup();
            said.send((first_text, marked)).expect("the case listens");
            // The second client answers the first's read until told to stop.
            while stopped.try_recv().is_err() {
                second.turn();
            }
        });
        // The first client keeps turning: the second's read asks it for the
        // text it owns.
        let deadline = Instant::now() + STEP * 2;
        let report = loop {
            first.turn();
            if let Ok(report) = heard.try_recv() {
                break report;
            }
            assert!(
                Instant::now() < deadline && !second.is_finished(),
                "the second client did not report"
            );
        };
        let (report, marked) = report;
        // Weston main and other compositors take the concealed write's
        // source; Weston up to 14 keeps the ordinary one. Either way the
        // concealed text goes out only through an offer marked concealed.
        let concealed_taken = marked == Some(true);
        assert_eq!(
            report.as_deref(),
            Some(if concealed_taken {
                "concealed by the first"
            } else {
                "written again by the first"
            }),
            "the second client reads the first's text through the compositor, \
             concealed only under the hint (marked: {marked:?})"
        );
        first.until("the keyboard to come back", || {
            first.window.state().focus.is_focused()
        });
        assert_eq!(
            read(&first).as_deref(),
            Some("written by the second"),
            "the first client no longer owns the selection and reads the second's"
        );
        // The same selection carries its richer forms, each read under its own
        // type and whole, and the first asked form it offers is the one read.
        let form = |formats: Vec<ClipboardFormat>| -> ClipboardPayloadRead {
            first.answer("the rich read", |answer| {
                first
                    .platform
                    .clipboard()
                    .read(ClipboardAsk::formats_only(formats), answer);
            })
        };
        assert_eq!(
            form(vec![ClipboardFormat::Media(Mime::new(CUSTOM))]),
            Ok(Some(TransferPayload::Custom {
                mime: Mime::new(CUSTOM),
                bytes: BYTES.into(),
            }))
        );
        assert_eq!(
            form(vec![
                ClipboardFormat::Media(Mime::new("image/png")),
                ClipboardFormat::Html,
                ClipboardFormat::Text,
            ]),
            Ok(Some(TransferPayload::Html(MARKUP.into()))),
            "no image is offered, and the markup is asked before the text"
        );
        // Ten reads before the selection's owner answered one are one read
        // of its offer: the four that may wait share its answer, and the
        // rest are refused at once, with no thread waiting on each.
        assert_eq!(
            first.reads_at_once(
                10,
                |text: &Arc<str>| &**text == "written by the second",
                |answer| {
                    first.platform.clipboard().read_text(answer);
                }
            ),
            (4, 6),
            "(answered, refused)"
        );
        // Reads by format share a read the same way, and one held to other
        // limits is another read, answered for itself.
        let ask = |max_bytes| {
            let formats = vec![ClipboardFormat::Text];
            ClipboardAsk::new(formats, TransferLimits::default().with_max_bytes(max_bytes))
        };
        assert_eq!(
            first.reads_at_once(
                10,
                |payload| matches!(payload, TransferPayload::Text(text) if text == "written by the second"),
                |answer| first.platform.clipboard().read(ask(21), answer),
            ),
            (4, 6),
            "(answered, refused) by format"
        );
        assert!(matches!(
            first.answer("the read past its limit", |answer| {
                first.platform.clipboard().read(ask(20), answer);
            }),
            Err(ClipboardError::TooLarge)
        ));
        // The scenario every host runs: a concealed write pastes back and
        // stays out of the history (ADR-0152 §6). It runs under the input
        // the keyboard's return brought: Weston drops a selection set under
        // the serial of the one it replaces.
        let clipboard = first.platform.clipboard();
        assert_eq!(
            a_concealed_write_stays_out_of_history(&*clipboard, |clipboard| {
                first.read(|answer| clipboard.read_text(answer))
            }),
            Ok(())
        );
        // An expiring entry is cleared by destroying its source while it is
        // still the selection, and a second clear finds nothing of the
        // application's (ADR-0363). The compositor stops offering that
        // source: a compositor without a clipboard of its own then offers
        // nothing, while Weston's clipboard module, which copied the first
        // form the source offered, offers its copy, without the hint.
        let write = ClipboardWrite::text("expiring by the first").expires_after(
            ClipboardExpiry::try_new(Duration::from_secs(30)).expect("thirty seconds expire"),
        );
        let entry = write.entry().expect("an expiring write");
        write_unobserved(&*clipboard, write);
        assert_eq!(
            first.read(|answer| clipboard.read_text(answer)).as_deref(),
            Some("expiring by the first")
        );
        first.until("the compositor to offer the expiring source", || {
            selection_offers_concealed_hint(&first.platform) == Some(true)
        });
        let clear = || {
            first.answer("the clear", |answer| {
                clipboard.clear_expired(ExpiredEntry::Entry(entry), answer);
            })
        };
        assert_eq!(clear(), ExpiredClear::Cleared);
        first.until("the compositor to stop offering the cleared source", || {
            selection_offers_concealed_hint(&first.platform) != Some(true)
        });
        assert_eq!(clear(), ExpiredClear::NotHeld);
        stop.send(()).expect("the second client listens");
        second.join().expect("the second client ends");
        first.window.close_for_cleanup();
    }
}
