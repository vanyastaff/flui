//! Making a failing list short: the fewest steps that still fail the same way.
//!
//! The list is only ever replaced by one that was run and failed, so what comes out is a list seen to
//! fail, never a guess. The list handed in is run first too: it was only seen to fail as the steps of a
//! search. It is made in five passes, each on what the one before it left:
//!
//! 1. a likely short list the caller knows of, or the list itself, and what is left of it without the
//!    steps that did nothing;
//! 2. the list's own tail, twice as long each time: most failures need the last step and what is right
//!    before it;
//! 3. runs of steps taken out, from the first step on: at each place as long a run as still fails,
//!    found by doubling and then halving. A step that stays costs one run of the app and a run of `n`
//!    that goes some `2 log n`, where taking out one at a time costs `n`. It ends when every step
//!    left was tried since the last one went, so none of them can go alone;
//! 4. each step replaced by a plainer one of its own, and its text shortened as the list was;
//! 5. steps that only go together, such as those that lead away and back: each run of two, of three and
//!    so on. A list the passes before are done with is short, and this one tries `n²/2` of them.
//!
//! Halving the list into chunks as delta debugging does (Zeller and Hildebrandt, 2002) tries the
//! same chunks at every size and starts over when one goes. Following a run from where it starts, as
//! Hypothesis does, tries each step's surroundings once.

use std::time::Instant;

/// How often the list handed in is run before it counts for one that does not fail again.
const TRIES: u32 = 3;

/// What a list to shorten is made of.
pub(super) trait Shrink: Clone {
    /// What may stand in its place, the plainest first.
    fn plainer(&self) -> Vec<Self>;

    /// The text in it, of which parts may be left out.
    fn text(&self) -> Option<&str>;

    /// The same with `text` for its own.
    fn with_text(&self, text: String) -> Self;
}

/// What a search for a shorter list may take.
#[derive(Debug, Clone, Copy)]
pub(super) struct ShrinkBudget {
    /// Lists run.
    pub(super) runs: u32,
    /// When no further list is begun, by the wall clock.
    pub(super) until: Option<Instant>,
}

impl From<u32> for ShrinkBudget {
    fn from(runs: u32) -> Self {
        Self { runs, until: None }
    }
}

/// How a list ran that failed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Failing {
    /// How many of its steps were run, up to the failure.
    pub(super) length: usize,
    /// Those of them that did nothing, by their places, the first one first.
    pub(super) idle: Vec<usize>,
}

/// What came of shrinking a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Shrunk<T, E> {
    /// The shortest list seen to fail; the one handed in when none was.
    pub(super) list: Vec<T>,
    /// Lists run.
    pub(super) runs: u32,
    /// Whether the search ended by itself: no step of the list can be left out alone. False when
    /// the list did not fail again, and when what was allowed was spent first.
    pub(super) is_minimal: bool,
    /// What kept a list from being run, when that ended the search.
    pub(super) broke: Option<E>,
}

/// The shortest list found that fails as `list` does, by the runs of `fails` that are
/// `shrink_budget`.
///
/// `fails` runs the list it is handed and answers how far, or nothing when it did not fail the same
/// way. One cut off before it came to either answers [`Stop::Spent`], which ends the search. `guess` is a list
/// worth trying first.
pub(super) fn shrink<T: Shrink, E>(
    list: Vec<T>,
    guess: Option<Vec<T>>,
    shrink_budget: impl Into<ShrinkBudget>,
    fails: impl FnMut(&[T]) -> Result<Option<Failing>, Stop<E>>,
) -> Shrunk<T, E> {
    let shrink_budget = shrink_budget.into();
    let mut search = Search {
        list,
        idle: Vec::new(),
        left: shrink_budget,
        fails,
    };
    let (is_minimal, broke) = match search.run(guess) {
        Ok(is_minimal) => (is_minimal, None),
        Err(Stop::Spent) => (false, None),
        Err(Stop::Broke(error)) => (false, Some(error)),
    };
    Shrunk {
        list: search.list,
        runs: shrink_budget.runs - search.left.runs,
        is_minimal,
        broke,
    }
}

/// Why a search ends before it is through, or the run of a list before it says anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Stop<E> {
    /// What was allowed is spent.
    Spent,
    Broke(E),
}

struct Search<T, F> {
    /// The shortest list seen to fail; until one was, the list handed in.
    list: Vec<T>,
    /// The steps of it that did nothing, by their places.
    idle: Vec<usize>,
    /// What is still allowed.
    left: ShrinkBudget,
    fails: F,
}

impl<T: Shrink, E, F: FnMut(&[T]) -> Result<Option<Failing>, Stop<E>>> Search<T, F> {
    /// Run `list` and hold it, less what was not run, if it fails and is no longer than the one
    /// held. Whether it took that one's place.
    fn try_out(&mut self, list: &[T]) -> Result<bool, Stop<E>> {
        if self.left.until.is_some_and(|until| Instant::now() >= until) {
            return Err(Stop::Spent);
        }
        self.left.runs = self.left.runs.checked_sub(1).ok_or(Stop::Spent)?;
        let ran = (self.fails)(list)?.filter(|ran| ran.length <= self.list.len());
        let Some(ran) = ran else {
            return Ok(false);
        };
        self.list = list[..ran.length].to_vec();
        self.idle = ran.idle;
        Ok(true)
    }

    /// The passes in turn. Whether no step of what is left can go alone.
    fn run(&mut self, guess: Option<Vec<T>>) -> Result<bool, Stop<E>> {
        if !self.try_first(guess)? {
            return Ok(false);
        }
        if !self.idle.is_empty() {
            let mut idle = std::mem::take(&mut self.idle).into_iter().peekable();
            let steps = self.list.iter().enumerate();
            let done: Vec<T> = steps
                .filter(|(at, _)| idle.next_if_eq(at).is_none())
                .map(|(_, step)| step.clone())
                .collect();
            self.try_out(&done)?;
        }
        let mut length = 1;
        while length < self.list.len() {
            let tail = self.list[self.list.len() - length..].to_vec();
            if self.try_out(&tail)? {
                break;
            }
            length = length.saturating_mul(2);
        }
        loop {
            take_out(self, |search| search.list.clone(), Self::try_out)?;
            // A plainer step may need less before it.
            if self.make_plain()? {
                continue;
            }
            match self.take_out_together() {
                Ok(true) => {}
                // No step can go alone, whether or not every run of them was tried.
                Ok(false) | Err(Stop::Spent) => return Ok(true),
                Err(broke) => return Err(broke),
            }
        }
    }

    /// See a list fail before anything is made of it: the guess, or the list held. Whether one did.
    fn try_first(&mut self, guess: Option<Vec<T>>) -> Result<bool, Stop<E>> {
        if let Some(guess) = guess.filter(|guess| guess.len() < self.list.len())
            && self.try_out(&guess)?
        {
            return Ok(true);
        }
        let whole = self.list.clone();
        for _ in 0..TRIES {
            if self.try_out(&whole)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Take out the shortest run of steps none of which can go alone: a way off and back again. Whether
    /// there was one.
    fn take_out_together(&mut self) -> Result<bool, Stop<E>> {
        for length in 2..self.list.len() {
            for at in 0..=self.list.len() - length {
                let without = [&self.list[..at], &self.list[at + length..]].concat();
                if self.try_out(&without)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Put a plainer step in the place of each, as often as one still fails, and shorten its text.
    /// Whether any was.
    fn make_plain(&mut self) -> Result<bool, Stop<E>> {
        let (mut at, mut changed) = (0, false);
        while at < self.list.len() {
            let mut is_plainest = true;
            for step in self.list[at].plainer() {
                if self.try_in_place(at, step)? {
                    (is_plainest, changed) = (false, true);
                    break;
                }
            }
            if !is_plainest {
                continue;
            }
            if self.list[at].text().is_some() {
                changed |= take_out(
                    self,
                    |search| search.text_at(at),
                    |search, text| match search.list.get(at) {
                        Some(step) => {
                            let step = step.with_text(text.iter().collect());
                            search.try_in_place(at, step)
                        }
                        None => Ok(false),
                    },
                )?;
            }
            at += 1;
        }
        Ok(changed)
    }

    /// Run the list with `step` at `at`, and hold it if it fails.
    fn try_in_place(&mut self, at: usize, step: T) -> Result<bool, Stop<E>> {
        let mut list = self.list.clone();
        list[at] = step;
        self.try_out(&list)
    }

    fn text_at(&self, at: usize) -> Vec<char> {
        let text = self.list.get(at).and_then(Shrink::text);
        text.unwrap_or_default().chars().collect()
    }
}

/// Take runs out of what `held` answers of `search` until nothing left of it can go alone. `try_out`
/// tries it with a run left out, and answers whether that is what `search` holds now. Whether any
/// went.
fn take_out<S, U: Clone, E>(
    search: &mut S,
    held: impl Fn(&S) -> Vec<U>,
    mut try_out: impl FnMut(&mut S, &[U]) -> Result<bool, Stop<E>>,
) -> Result<bool, Stop<E>> {
    let mut items = held(search);
    let mut changed = false;
    // Where a run is tried, and how many items stayed in a row.
    let (mut at, mut stay) = (0, 0);
    while stay < items.len() {
        if at >= items.len() {
            at = 0;
        }
        let mut gone = false;
        let mut length: usize = 1;
        // Twice as long while it still fails, then half as long until a single item stays.
        let mut grows = true;
        while length > 0 && at < items.len() {
            let end = at.saturating_add(length).min(items.len());
            let without = [&items[..at], &items[end..]].concat();
            if try_out(search, &without)? {
                items = held(search);
                gone = true;
            } else {
                grows = false;
            }
            length = if grows {
                length.saturating_mul(2)
            } else {
                length / 2
            };
        }
        if gone {
            (stay, changed) = (0, true);
        } else {
            at += 1;
            stay += 1;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use super::{Failing, Shrink, Shrunk, Stop, TRIES, shrink};

    /// A step of a number: one of 1000 or more is made plainer by halving it.
    impl Shrink for u32 {
        fn plainer(&self) -> Vec<Self> {
            if *self >= 1000 {
                vec![*self / 2]
            } else {
                Vec::new()
            }
        }

        fn text(&self) -> Option<&str> {
            None
        }

        fn with_text(&self, _: String) -> Self {
            *self
        }
    }

    impl Shrink for String {
        fn plainer(&self) -> Vec<Self> {
            Vec::new()
        }

        fn text(&self) -> Option<&str> {
            Some(self)
        }

        fn with_text(&self, text: String) -> Self {
            text
        }
    }

    /// How `list` ran where it `fails` at its end and each of its steps does something.
    fn whole<T>(list: &[T], fails: bool) -> Option<Failing> {
        fails.then(|| Failing {
            length: list.len(),
            idle: Vec::new(),
        })
    }

    /// Shrink `list`, which fails when `fails` says so of what is left.
    fn shrunk(list: &[u32], runs: u32, fails: impl Fn(&[u32]) -> bool) -> Shrunk<u32, Infallible> {
        shrink(list.to_vec(), None, runs, |list| {
            Ok(whole(list, fails(list)))
        })
    }

    /// Whether `needed` stands in `list` in its order, whatever is between.
    fn holds_in_order(list: &[u32], needed: &[u32]) -> bool {
        let mut rest = list.iter();
        needed.iter().all(|step| rest.any(|other| other == step))
    }

    /// Of a hundred steps the few a failure needs are left, wherever they stood, in the runs it takes to
    /// find their places rather than to try every step.
    #[test]
    fn the_steps_a_failure_needs_are_found_in_few_runs() {
        let list: Vec<u32> = (0..100).collect();
        for (needed, most) in [
            (&[99][..], 3),
            (&[0, 99], 25),
            (&[50, 99], 35),
            (&[3, 40, 41, 99], 60),
            (&[7, 22, 48, 71, 99], 85),
        ] {
            let shrunk = shrunk(&list, 1000, |list| holds_in_order(list, needed));
            assert_eq!(shrunk.list, needed);
            assert!(shrunk.is_minimal);
            assert!(shrunk.runs <= most, "{needed:?} took {} runs", shrunk.runs);
        }
    }

    /// A list where one step undoes another: no single step of what is left can go, though the runs of
    /// steps taken out do not each fail in turn.
    #[test]
    fn a_failure_that_comes_and_goes_with_the_steps_still_ends_minimal() {
        // Fails when an odd number of the multiples of 7 is left, and the last step.
        let fails = |list: &[u32]| {
            list.iter().filter(|step| *step % 7 == 0).count() % 2 == 1 && list.contains(&99)
        };
        let list: Vec<u32> = (0..100).collect();
        assert!(fails(&list));
        let shrunk = shrunk(&list, 1000, fails);
        assert!(fails(&shrunk.list) && shrunk.is_minimal, "{shrunk:?}");
        for at in 0..shrunk.list.len() {
            let mut without = shrunk.list.clone();
            without.remove(at);
            assert!(!fails(&without), "{at} of {:?} can go", shrunk.list);
        }
    }

    /// Steps that lead away and back go together, though without either one the other breaks the way.
    #[test]
    fn a_way_off_and_back_is_taken_out() {
        // 1 leads away, 2 back again, and 9 fails where nothing led away.
        let fails = |list: &[u32]| {
            let place = list.iter().try_fold(0, |place, step| match (step, place) {
                (1, 0) => Some(1),
                (3, 1) => Some(2),
                (2, 2) => Some(0),
                (9, 0) => Some(9),
                (1 | 2 | 3 | 9, _) => None,
                _ => Some(place),
            });
            place == Some(9)
        };
        let shrunk = shrunk(&[4, 1, 5, 3, 2, 6, 1, 3, 2, 9], 200, fails);
        assert_eq!((shrunk.list, shrunk.is_minimal), (vec![9], true));
    }

    /// The runs allowed are not exceeded, and what is held when they end is a list that failed.
    #[test]
    fn a_search_that_ends_early_answers_a_list_that_failed() {
        let list: Vec<u32> = (0..100).collect();
        let needed = [3, 40, 41, 99];
        for runs in 0..40 {
            let shrunk = shrunk(&list, runs, |list| holds_in_order(list, &needed));
            assert!(shrunk.runs <= runs);
            assert!(holds_in_order(&shrunk.list, &needed));
            assert!(!shrunk.is_minimal, "{runs} runs");
        }
    }

    /// A list that was cut off as it ran is not one that did not fail: wherever that comes, the search does
    /// not say that no step can go which it did not see.
    #[test]
    fn a_run_cut_off_tells_nothing_of_the_steps() {
        let needed = [3, 7, 9];
        let list: Vec<u32> = (0..10).collect();
        for whole_runs in 0.. {
            let mut came: Vec<Vec<u32>> = Vec::new();
            let shrunk = shrink(list.clone(), None, 1000, |list: &[u32]| {
                if came.len() == whole_runs {
                    return Err(Stop::<Infallible>::Spent);
                }
                came.push(list.to_vec());
                Ok(whole(list, holds_in_order(list, &needed)))
            });
            assert!(holds_in_order(&shrunk.list, &needed));
            let is_seen = (0..shrunk.list.len()).all(|at| {
                let mut without = shrunk.list.clone();
                without.remove(at);
                came.contains(&without)
            });
            assert!(is_seen || !shrunk.is_minimal, "{whole_runs}: {shrunk:?}");
            if came.len() < whole_runs {
                assert!(shrunk.is_minimal, "nothing cut it off");
                break;
            }
        }
    }

    /// The guess is tried first and taken, and a step made plainer lets go the one it needed before it.
    #[test]
    fn a_plainer_step_lets_go_what_it_needed() {
        // A step of 1000 or more fails only after a 1; 500 fails alone.
        let mut runs = Vec::new();
        let fails = |list: &[u32]| {
            runs.push(list.to_vec());
            let last = list.last().copied().unwrap_or_default();
            let fails = last == 500 || (last >= 1000 && list.contains(&1));
            Ok::<_, Stop<Infallible>>(whole(list, fails))
        };
        let shrunk = shrink(vec![2, 3, 1, 4, 1000], Some(vec![1, 1000]), 100, fails);
        assert_eq!(runs[0], [1, 1000], "the guess comes first");
        assert_eq!((shrunk.list, shrunk.is_minimal), (vec![500], true));
    }

    /// The text of a step is shortened by the character, whatever is around the ones it needs.
    #[test]
    fn a_text_is_shortened_as_a_list_is() {
        let around = "a line of forty characters or thereabouts";
        let list = vec!["first".to_owned(), format!("{around}👨\u{200D}👩{around}")];
        let fails = |list: &[String]| {
            let fails = list.last().is_some_and(|text| text.contains('👩'));
            Ok::<_, Stop<Infallible>>(whole(list, fails))
        };
        let shrunk = shrink(list, None, 200, fails);
        assert_eq!(
            (shrunk.list, shrunk.is_minimal),
            (vec!["👩".to_owned()], true)
        );
        assert!(shrunk.runs < 40, "{} runs", shrunk.runs);
    }

    /// A list that does not fail again is left as it is and not called minimal, and no more runs go into it
    /// than it takes to say so.
    #[test]
    fn a_list_that_never_fails_again_is_left_as_it_is() {
        let list: Vec<u32> = (0..60).collect();
        let once = shrunk(&list, 200, |_| false);
        assert_eq!((once.list, once.runs), (list, TRIES));
        assert!(!once.is_minimal);
    }

    /// The steps that did nothing go at one stroke, and one of them that the failure needs all the same,
    /// for the time it takes, stays.
    #[test]
    fn a_step_that_does_nothing_stays_where_the_failure_needs_it() {
        // An even step does nothing.
        let list: Vec<u32> = (1..=20).chain([99]).collect();
        let mut runs = Vec::new();
        let mut shorten = |needed: &[u32]| {
            runs.clear();
            let shrunk = shrink(list.clone(), None, 1000, |list| {
                runs.push(list.to_vec());
                let idle = |(at, step): (usize, &u32)| (*step % 2 == 0).then_some(at);
                let failing = holds_in_order(list, needed).then(|| Failing {
                    length: list.len(),
                    idle: list.iter().enumerate().filter_map(idle).collect(),
                });
                Ok::<_, Stop<Infallible>>(failing)
            });
            assert!(shrunk.is_minimal, "{shrunk:?}");
            assert!(runs[1].iter().all(|step| step % 2 == 1), "{:?}", runs[1]);
            shrunk.list
        };
        assert_eq!(shorten(&[3, 99]), [3, 99]);
        assert_eq!(shorten(&[3, 8, 99]), [3, 8, 99]);
    }

    /// Where a list cannot be run any more, the shortest one seen to fail is answered beside why.
    #[test]
    fn what_was_found_outlives_what_ends_the_search() {
        let list: Vec<u32> = (0..100).collect();
        let mut left = 20;
        let shrunk = shrink(list, None, 1000, |list| {
            left -= 1;
            if left == 0 {
                return Err(Stop::Broke("the connection broke"));
            }
            Ok(whole(list, holds_in_order(list, &[3, 40, 99])))
        });
        assert_eq!(shrunk.broke, Some("the connection broke"));
        assert!(!shrunk.is_minimal && shrunk.list.len() < 100, "{shrunk:?}");
        assert!(holds_in_order(&shrunk.list, &[3, 40, 99]), "{shrunk:?}");
    }
}
