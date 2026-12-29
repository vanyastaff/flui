//! The order in which one spell checker session of Android's is asked.
//!
//! A session answers its questions in turn, but an answer need not say which question it is
//! to: one that finds nothing names none. So a session is asked one question at a time, and one
//! that owes an answer for longer than [`PATIENCE`] is closed for another, since what it says
//! later would be taken for the answer to the next question.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long a session owes an answer before another one is opened, and how long after a refusal
/// the next is asked for.
const PATIENCE: Duration = Duration::from_secs(5);

/// The most questions that wait: a field asks one at a time.
const MOST_WAITING: usize = 64;

/// A session `S`, or the way to one, and who waits for an answer `A` of it to a question `Q`.
pub(super) struct Questions<S, Q, A> {
    session: Session<S>,
    waiting: VecDeque<(Q, A)>,
    asked: Option<(A, Instant)>,
    /// Tells the session asked now from every one closed before.
    turn: u64,
}

enum Session<S> {
    None,
    /// The user turned the spell checker off, or none is installed; asked again
    /// [`PATIENCE`] after this.
    Refused(Instant),
    Opening,
    Open(S),
}

/// What the caller does next, with the questions let go: opening, closing and asking a session
/// and dropping an answer all call out.
#[must_use]
pub(super) struct Step<S, Q, A> {
    /// Open a session, and say so by [`Questions::opened`] with this turn.
    pub(super) open: Option<u64>,
    pub(super) close: Option<S>,
    /// Ask the session this, of the turn, and say [`Questions::heard`] or fail.
    pub(super) ask: Option<(S, u64, Q)>,
    /// Those who get no answer.
    pub(super) unanswered: Vec<A>,
}

impl<S, Q, A> Step<S, Q, A> {
    fn nothing() -> Self {
        Self {
            open: None,
            close: None,
            ask: None,
            unanswered: Vec::new(),
        }
    }
}

impl<S: Clone, Q, A> Questions<S, Q, A> {
    pub(super) fn new() -> Self {
        Self {
            session: Session::None,
            waiting: VecDeque::new(),
            asked: None,
            turn: 0,
        }
    }

    /// Asks `question` for `answer`, once the questions before it are answered.
    pub(super) fn ask(&mut self, question: Q, answer: A, now: Instant) -> Step<S, Q, A> {
        let mut step = Step::nothing();
        if self
            .asked
            .as_ref()
            .is_some_and(|&(_, since)| now.duration_since(since) > PATIENCE)
        {
            step = self.give_up();
        }
        match self.session {
            Session::Refused(since) if now.duration_since(since) <= PATIENCE => {
                step.unanswered.push(answer);
                return step;
            }
            Session::None | Session::Refused(_) => {
                self.session = Session::Opening;
                step.open = Some(self.turn);
            }
            Session::Opening | Session::Open(_) => {}
        }
        if self.waiting.len() == MOST_WAITING {
            step.unanswered.push(answer);
        } else {
            self.waiting.push_back((question, answer));
        }
        step.ask = self.next(now);
        step
    }

    /// The session of `turn` is open, or is refused.
    pub(super) fn opened(&mut self, turn: u64, session: Option<S>, now: Instant) -> Step<S, Q, A> {
        let mut step = Step::nothing();
        if turn != self.turn || !matches!(self.session, Session::Opening) {
            step.close = session;
            return step;
        }
        if let Some(session) = session {
            self.session = Session::Open(session);
            step.ask = self.next(now);
        } else {
            self.session = Session::Refused(now);
            step.unanswered = self.waiting.drain(..).map(|(_, answer)| answer).collect();
        }
        step
    }

    /// The session of `turn` answered, or could not be asked: who asked, unless it was given up.
    pub(super) fn heard(&mut self, turn: u64, now: Instant) -> Option<(A, Step<S, Q, A>)> {
        if turn != self.turn {
            return None;
        }
        let (answer, _) = self.asked.take()?;
        let mut step = Step::nothing();
        step.ask = self.next(now);
        Some((answer, step))
    }

    /// Leaves the session and everyone who waits, for good or until the next question.
    pub(super) fn close(&mut self) -> Step<S, Q, A> {
        let mut step = self.give_up();
        let waiting = self.waiting.drain(..).map(|(_, answer)| answer);
        step.unanswered.extend(waiting);
        step
    }

    fn give_up(&mut self) -> Step<S, Q, A> {
        let mut step = Step::nothing();
        self.turn += 1;
        if let Session::Open(session) = std::mem::replace(&mut self.session, Session::None) {
            step.close = Some(session);
        }
        step.unanswered
            .extend(self.asked.take().map(|(answer, _)| answer));
        step
    }

    fn next(&mut self, now: Instant) -> Option<(S, u64, Q)> {
        let Session::Open(session) = &self.session else {
            return None;
        };
        if self.asked.is_some() {
            return None;
        }
        let (question, answer) = self.waiting.pop_front()?;
        self.asked = Some((answer, now));
        Some((session.clone(), self.turn, question))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Asked = (&'static str, u64, String);

    fn asked(session: &'static str, turn: u64, text: &str) -> Asked {
        (session, turn, text.to_owned())
    }

    #[test]
    fn a_session_is_opened_once_and_asked_one_question_at_a_time() {
        let now = Instant::now();
        let mut questions = Questions::new();
        let first = questions.ask("one".into(), 1, now);
        assert_eq!((first.open, first.ask), (Some(0), None));
        let second = questions.ask("two".into(), 2, now);
        assert_eq!((second.open, second.ask), (None, None));

        assert_eq!(
            questions.opened(0, Some("a"), now).ask,
            Some(asked("a", 0, "one"))
        );
        assert_eq!(questions.ask("three".into(), 3, now).ask, None);
        for (answer, next) in [
            (1, Some(asked("a", 0, "two"))),
            (2, Some(asked("a", 0, "three"))),
            (3, None),
        ] {
            let (heard, step) = questions.heard(0, now).expect("a question is out");
            assert_eq!((heard, step.ask), (answer, next));
        }
        assert!(questions.heard(0, now).is_none(), "nobody waits");
    }

    #[test]
    fn a_session_that_does_not_answer_is_left_for_another() {
        let now = Instant::now();
        let late = now + PATIENCE + Duration::from_millis(1);
        let mut questions = Questions::new();
        let _ = questions.ask("one".into(), 1, now);
        let _ = questions.opened(0, Some("a"), now);
        let _ = questions.ask("two".into(), 2, now + PATIENCE);
        let step = questions.ask("three".into(), 3, late);
        assert_eq!(
            (step.close, step.open, step.unanswered),
            (Some("a"), Some(1), vec![1])
        );
        assert!(
            questions.heard(0, late).is_none(),
            "an answer of the one before"
        );
        assert_eq!(questions.opened(0, Some("a"), late).close, Some("a"));
        assert_eq!(
            questions.opened(1, Some("b"), late).ask,
            Some(asked("b", 1, "two"))
        );
        assert!(questions.heard(0, late).is_none(), "a late one still");
        assert!(questions.heard(1, late).is_some());
    }

    #[test]
    fn a_refusal_answers_nobody_and_is_not_asked_about_again_at_once() {
        let now = Instant::now();
        let mut questions = Questions::<&str, String, _>::new();
        let _ = questions.ask("one".into(), 1, now);
        assert_eq!(questions.opened(0, None, now).unanswered, [1]);
        let step = questions.ask("two".into(), 2, now + PATIENCE);
        assert_eq!((step.open, step.unanswered), (None, vec![2]));
        let step = questions.ask("three".into(), 3, now + PATIENCE + Duration::from_millis(1));
        assert_eq!((step.open, step.unanswered), (Some(0), vec![]));
    }

    #[test]
    fn a_closed_line_takes_everyone_with_it() {
        let now = Instant::now();
        let mut questions = Questions::new();
        let _ = questions.ask("one".into(), 0, now);
        let _ = questions.opened(0, Some("a"), now);
        for answer in 1..=MOST_WAITING {
            assert_eq!(questions.ask(String::new(), answer, now).unanswered, [0; 0]);
        }
        assert_eq!(
            questions.ask(String::new(), 100, now).unanswered,
            [100],
            "no more fit"
        );
        let step = questions.close();
        assert_eq!(
            (step.close, step.unanswered.len()),
            (Some("a"), MOST_WAITING + 1)
        );

        // One that was still opening is closed as it comes.
        let _ = questions.ask("one".into(), 1, now);
        let _ = questions.close();
        assert_eq!(questions.opened(1, Some("b"), now).close, Some("b"));
    }
}
