//! How much of a model's context a result may take: the elements it holds, or its image.

use serde_json::{Value, json};

use crate::rows::Row;

/// The parameter a model sets it by: the server's own, taken out before the call is sent.
const MAX_TOKENS: &str = "max_tokens";

/// What a token of an outline is taken for. Its lines are short words, handles and brackets, so
/// they come to fewer bytes a token than prose does.
const BYTES_PER_TOKEN: usize = 3;

/// The side of the square of an image that costs a token.
const PATCH: u32 = 28;

/// The image each Claude model reads as it is sent: one larger is scaled down by the API, and a
/// point read off it is then no point of the window
/// (<https://platform.claude.com/docs/en/build-with-claude/vision-coordinates>).
const IMAGE: Limits = Limits {
    edge: 1568,
    tokens: 1568,
};

/// The image the models of the high-resolution tier read as it is sent.
const LARGE_IMAGE: Limits = Limits {
    edge: 2576,
    tokens: 4784,
};

/// What a call may answer with, in tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Budget(u32);

impl Budget {
    /// What a call that sets none may answer with, by what its result holds.
    const fn of(holds: Holds) -> Self {
        match holds {
            Holds::Elements => Self(8000),
            Holds::Image => Self(IMAGE.tokens),
        }
    }

    /// Takes the budget of a call of `row` out of its `arguments`.
    pub(super) fn take(row: &Row, arguments: &mut Value) -> Result<Self, String> {
        let Some(holds) = Holds::of(row) else {
            return Ok(Self::default());
        };
        let written = arguments
            .as_object_mut()
            .and_then(|arguments| arguments.remove(MAX_TOKENS));
        let Some(written) = written else {
            return Ok(Self::of(holds));
        };
        written
            .as_u64()
            .filter(|tokens| *tokens > 0)
            .map(|tokens| Self(u32::try_from(tokens).unwrap_or(u32::MAX)))
            .ok_or_else(|| format!("`{MAX_TOKENS}` is a number of tokens above 0, not {written}"))
    }

    /// The bytes of the elements' lines.
    pub(super) fn bytes(self) -> usize {
        usize::try_from(self.0)
            .unwrap_or(usize::MAX)
            .saturating_mul(BYTES_PER_TOKEN)
    }

    /// The largest size an image of `width` by `height` may be sent at, its proportions kept.
    pub(super) fn image(self, width: u32, height: u32) -> (u32, u32) {
        let most = if self.0 > IMAGE.tokens {
            LARGE_IMAGE
        } else {
            IMAGE
        };
        let limits = Limits {
            tokens: self.0.min(most.tokens),
            ..most
        };
        limits.fit(width, height)
    }
}

/// What the elements of a result may take where its call has no budget to set.
impl Default for Budget {
    fn default() -> Self {
        Self::of(Holds::Elements)
    }
}

/// What a result whose budget the call may set is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holds {
    Elements,
    Image,
}

impl Holds {
    fn of(row: &Row) -> Option<Self> {
        if row.is_image() {
            return Some(Self::Image);
        }
        (row.name == "window.snapshot").then_some(Self::Elements)
    }
}

/// The name and schema of the parameter, for a method that takes it.
pub(super) fn parameter(row: &Row) -> Option<(&'static str, Value)> {
    let holds = Holds::of(row)?;
    let Budget(tokens) = Budget::of(holds);
    let cut = match holds {
        Holds::Elements => "the longest texts are cut first, then the deepest elements",
        Holds::Image => "a larger image is scaled down",
    };
    let said = format!("The most tokens to answer with, {tokens} when left out: {cut}.");
    let schema = json!({ "type": "integer", "minimum": 1, "description": said });
    Some((MAX_TOKENS, schema))
}

/// What an image may be.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// Its longer side, in pixels.
    edge: u32,
    tokens: u32,
}

impl Limits {
    fn takes(self, width: u32, height: u32) -> bool {
        width.max(height).next_multiple_of(PATCH) <= self.edge
            && width.div_ceil(PATCH).saturating_mul(height.div_ceil(PATCH)) <= self.tokens
    }

    /// The largest size of the proportions of `width` by `height` it takes.
    fn fit(self, width: u32, height: u32) -> (u32, u32) {
        if self.takes(width, height) {
            return (width, height);
        }
        let (long, short) = (width.max(height), width.min(height));
        let beside = |edge: u32| {
            let beside = f64::from(edge) * f64::from(short) / f64::from(long);
            // At most `short`, which is a `u32`.
            (beside.round_ties_even() as u32).max(1)
        };
        // One pixel always fits, as a budget is a token at least, and `long` does not.
        let (mut fits, mut over) = (1, long.min(self.edge + 1));
        while fits + 1 < over {
            let edge = u32::midpoint(fits, over);
            if self.takes(edge, beside(edge)) {
                fits = edge;
            } else {
                over = edge;
            }
        }
        if width >= height {
            (fits, beside(fits))
        } else {
            (beside(fits), fits)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sizes the vision documentation gives as what its API scales an image to, so an image
    /// of one of them is not scaled again.
    #[test]
    fn an_image_is_sent_at_the_size_a_model_reads() {
        let table = [
            (IMAGE.tokens, (800, 600), (800, 600)),
            (IMAGE.tokens, (1920, 1080), (1456, 819)),
            (IMAGE.tokens, (1075, 1520), (924, 1307)),
            (LARGE_IMAGE.tokens, (1075, 1520), (1075, 1520)),
            (LARGE_IMAGE.tokens, (1920, 1080), (1920, 1080)),
            (u32::MAX, (8000, 100), (2576, 32)),
            (1, (800, 600), (28, 21)),
        ];
        for (tokens, (width, height), sent) in table {
            assert_eq!(
                Budget(tokens).image(width, height),
                sent,
                "{width} x {height}"
            );
        }
    }
}
