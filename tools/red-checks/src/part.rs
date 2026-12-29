//! How several runners share the breaks.

use std::ops::Range;
use std::str::FromStr;

/// One of several equal parts, from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    number: usize,
    of: usize,
}

impl Part {
    /// The places of its share of `count` things. The parts together hold each thing once.
    #[must_use]
    pub const fn of(self, count: usize) -> Range<usize> {
        count * (self.number - 1) / self.of..count * self.number / self.of
    }
}

impl FromStr for Part {
    type Err = String;

    fn from_str(said: &str) -> Result<Self, String> {
        said.split_once('/')
            .and_then(|(number, of)| Some((number.parse().ok()?, of.parse().ok()?)))
            .filter(|&(number, of)| (1..=of).contains(&number) && of <= 100)
            .map(|(number, of)| Self { number, of })
            .ok_or_else(|| format!("a part is written as 2/3, not {said}"))
    }
}
