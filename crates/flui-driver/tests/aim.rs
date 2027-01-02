//! Where a press acts on a desktop with one pointer (`flui_driver::lane::aim`): the pointer is
//! brought back to the point the event names and read there last, a person's own move ends the run,
//! nothing is pressed where the pointer does not stay or in a window that moved, and a release
//! goes out wherever the pointer is.

use crate::hold::hold_for;
use std::time::Duration;

use flui_driver::coordinates::DevicePoint;
use flui_driver::lane::aim::{Desktop, WindowFrame, aim_press, aim_release, arrives, unmoved};
use flui_driver::protocol::error::Retry;
use flui_driver::{Error, Result};

const AT: DevicePoint = DevicePoint::new(40, 30);
const ELSEWHERE: DevicePoint = DevicePoint::new(7, 7);

/// What a lane asked of the desktop, the reads of its pointer left out but the last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesktopCall {
    Person,
    Checks,
    Move(DevicePoint),
}

/// A desktop whose pointer and window do what a row says.
struct Desk {
    pointer: Option<DevicePoint>,
    /// Where a move under way ends, and after how many more reads it shows.
    going: Option<(DevicePoint, u32)>,
    /// How many reads a move takes to show.
    late: u32,
    /// Where something holds the pointer, whatever moves it.
    held: Option<DevicePoint>,
    /// The system takes no move.
    moves_blocked: bool,
    /// How many times the app warps the pointer away as the checks look at the point.
    warps: u32,
    /// The checks refuse from this one on, counted from 1.
    refuses_from: u32,
    /// The guard saw a person's input from this question on, counted from 1.
    person_from: u32,
    desktop_calls: Vec<DesktopCall>,
}

impl Desk {
    fn at(pointer: DevicePoint) -> Self {
        Self {
            pointer: Some(pointer),
            going: None,
            late: 0,
            held: None,
            moves_blocked: false,
            warps: 0,
            refuses_from: u32::MAX,
            person_from: u32::MAX,
            desktop_calls: Vec::new(),
        }
    }

    fn times(&self, what: DesktopCall) -> u32 {
        let count = self
            .desktop_calls
            .iter()
            .filter(|desktop_call| **desktop_call == what)
            .count();
        u32::try_from(count).expect("a handful")
    }
}

/// The refusal a lane's own checks answer.
fn busy(message: &str) -> Error {
    Error::Busy {
        message: message.to_owned(),
        effect: None,
        retry: Retry::Soon,
    }
}

impl Desktop for Desk {
    fn uninterrupted(&mut self) -> Result<()> {
        self.desktop_calls.push(DesktopCall::Person);
        if self.times(DesktopCall::Person) >= self.person_from {
            return Err(Error::InterruptedByUser {
                lane: "test".to_owned(),
                event: "a mouse move".to_owned(),
            });
        }
        Ok(())
    }

    fn admits(&mut self, _: DevicePoint) -> Result<()> {
        self.desktop_calls.push(DesktopCall::Checks);
        if self.times(DesktopCall::Checks) >= self.refuses_from {
            return Err(busy("a window opened over the point"));
        }
        if self.warps > 0 {
            self.warps -= 1;
            self.pointer = Some(ELSEWHERE);
        }
        Ok(())
    }

    fn pointer(&mut self) -> Option<DevicePoint> {
        match self.going {
            Some((to, 0)) => {
                self.pointer = Some(to);
                self.going = None;
            }
            Some((to, left)) => self.going = Some((to, left - 1)),
            None => {}
        }
        self.pointer
    }

    fn move_pointer(&mut self, at: DevicePoint) -> Result<()> {
        self.desktop_calls.push(DesktopCall::Move(at));
        if self.moves_blocked {
            return Err(busy("the move was blocked"));
        }
        self.going = Some((self.held.unwrap_or(at), self.late));
        Ok(())
    }
}

/// The checks are asked again after every move of the pointer, so what a hover opened under it is
/// seen, and the pointer is read at the point after them all.
#[test]
fn a_press_is_aimed_until_the_checks_hold_with_the_pointer_there() {
    use DesktopCall::{Checks, Move, Person};
    let mut there = Desk::at(AT);
    aim_press(&mut there, AT).expect("the pointer is there");
    assert_eq!(there.desktop_calls, [Person, Checks, Person]);
    // Windows shows a move some reads after it confirmed it.
    for late in [0, 3] {
        let mut brought = Desk {
            late,
            ..Desk::at(ELSEWHERE)
        };
        aim_press(&mut brought, AT).expect("the pointer is brought");
        assert_eq!(
            brought.desktop_calls,
            [
                Person,
                Checks,
                Person,
                Person,
                Move(AT),
                Person,
                Checks,
                Person
            ],
            "a move that shows after {late} reads"
        );
    }
    // An app warps the pointer as it is hovered: each of the three moves may stand, and an app that
    // warps it after them all is refused.
    for (warps, moves) in [(1, 1), (2, 2), (3, 3)] {
        let mut warped = Desk {
            warps,
            ..Desk::at(AT)
        };
        aim_press(&mut warped, AT).expect("the last aim stands");
        assert_eq!(warped.times(Move(AT)), moves, "warped {warps} times");
        assert_eq!(warped.pointer, Some(AT));
    }
    let mut warping = Desk {
        warps: u32::MAX,
        ..Desk::at(AT)
    };
    let refused = aim_press(&mut warping, AT);
    assert!(
        matches!(&refused, Err(Error::OutsideTarget { message, .. }) if message.contains("(40, 30)")),
        "{refused:?}"
    );
    // The move opened a window over the point.
    let mut covered = Desk {
        refuses_from: 2,
        ..Desk::at(ELSEWHERE)
    };
    let refused = aim_press(&mut covered, AT);
    assert!(matches!(refused, Err(Error::Busy { .. })), "{refused:?}");
}

/// A thread held past the whole wait between two reads reads the pointer again: the desktop had no
/// time to show the move in.
#[test]
fn a_pointer_is_read_again_after_the_reading_thread_was_held() {
    let mut reads = 0;
    arrives(AT, || {
        reads += 1;
        if reads == 1 {
            hold_for(Duration::from_millis(150));
        }
        (reads == 4).then_some(AT)
    })
    .expect("the pointer shows at the fourth read");
}

#[test]
fn a_pointer_that_is_held_elsewhere_or_cannot_be_read_presses_nothing() {
    let mut locked = Desk {
        held: Some(ELSEWHERE),
        ..Desk::at(ELSEWHERE)
    };
    let refused = aim_press(&mut locked, AT);
    assert!(
        matches!(&refused, Err(Error::OutsideTarget { message, .. })
            if message.contains("is at (7, 7)") && message.contains("to (40, 30)")),
        "{refused:?}"
    );
    assert_eq!(locked.times(DesktopCall::Move(AT)), 1);

    struct Unread(Desk);
    impl Desktop for Unread {
        fn uninterrupted(&mut self) -> Result<()> {
            self.0.uninterrupted()
        }
        fn admits(&mut self, at: DevicePoint) -> Result<()> {
            self.0.admits(at)
        }
        fn pointer(&mut self) -> Option<DevicePoint> {
            None
        }
        fn move_pointer(&mut self, at: DevicePoint) -> Result<()> {
            self.0.move_pointer(at)
        }
    }
    let refused = aim_press(&mut Unread(Desk::at(AT)), AT);
    assert!(
        matches!(&refused, Err(Error::OutsideTarget { message, .. }) if message.contains("cannot be read")),
        "{refused:?}"
    );
}

/// A person who uses the desktop before the checks, during them, or before the move or after it
/// ends the run as theirs: the lane neither presses nor moves the pointer against them.
#[test]
fn a_person_who_uses_the_desktop_ends_the_run() {
    for (pointer, person_from, moves) in [
        (AT, 1, 0),
        (AT, 2, 0),
        (ELSEWHERE, 3, 0),
        (ELSEWHERE, 4, 1),
        (ELSEWHERE, 5, 1),
    ] {
        let mut theirs = Desk {
            person_from,
            ..Desk::at(pointer)
        };
        let ended = aim_press(&mut theirs, AT);
        assert!(
            matches!(ended, Err(Error::InterruptedByUser { .. })),
            "seen at question {person_from}: {ended:?}"
        );
        assert_eq!(
            theirs.times(DesktopCall::Move(AT)),
            moves,
            "seen at question {person_from}"
        );
    }
}

/// A release is brought to its point and sent whatever that came to, with no check of the desktop,
/// and what went wrong is said after it: a person's move first, since the guard may say it once.
#[test]
fn a_release_goes_out_wherever_the_pointer_is() {
    let release = |desk: &mut Desk, answer: Result<()>| {
        let mut sent = 0;
        let ended = aim_release(desk, AT, |_| {
            sent += 1;
            answer
        });
        assert_eq!(sent, 1, "the release went out");
        assert_eq!(desk.times(DesktopCall::Checks), 0, "nothing held it back");
        ended
    };
    let mut brought = Desk::at(ELSEWHERE);
    release(&mut brought, Ok(())).expect("released");
    assert_eq!(brought.pointer, Some(AT), "the drop lands at its point");
    let mut locked = Desk {
        held: Some(ELSEWHERE),
        ..Desk::at(ELSEWHERE)
    };
    release(&mut locked, Ok(())).expect("the app holds the pointer, and hears the release there");
    for answer in [Ok(()), Err(busy("the release was blocked"))] {
        let mut theirs = Desk {
            person_from: 1,
            ..Desk::at(ELSEWHERE)
        };
        let ended = release(&mut theirs, answer);
        assert!(
            matches!(ended, Err(Error::InterruptedByUser { .. })),
            "{ended:?}"
        );
        assert_eq!(theirs.times(DesktopCall::Move(AT)), 0);
    }
    let failed = release(&mut Desk::at(AT), Err(busy("the release was blocked")));
    assert!(matches!(failed, Err(Error::Busy { .. })), "{failed:?}");
    let mut blocked = Desk {
        moves_blocked: true,
        ..Desk::at(ELSEWHERE)
    };
    let failed = release(&mut blocked, Ok(()));
    assert!(
        matches!(&failed, Err(Error::Busy { message, .. }) if message.contains("the move was blocked")),
        "{failed:?}"
    );
}

#[test]
fn a_window_that_moved_or_changed_size_names_both_frames() {
    let located = WindowFrame::new(AT, 800, 600);
    assert!(unmoved(located, located).is_ok());
    for (now, named) in [
        (WindowFrame::new(ELSEWHERE, 800, 600), "800 x 600 at (7, 7)"),
        (WindowFrame::new(AT, 640, 600), "640 x 600 at (40, 30)"),
    ] {
        let moved = unmoved(located, now);
        assert!(
            matches!(&moved, Err(Error::Busy { message, .. })
                if message.contains(named) && message.contains("was 800 x 600 at (40, 30)")),
            "{moved:?}"
        );
    }
}
