//! Decoding a list up to a bound on its count, and on what its elements weigh together: the
//! element past the count is refused before it is decoded, so how many elements a message on the
//! wire sends does not decide how many a value holds.

/// The elements of a sequence, read up to `MAX`: `what` names them in the error that refuses
/// the element past the bound.
pub(crate) fn at_most<'de, D, T, const MAX: usize>(
    deserializer: D,
    what: &'static str,
) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    let nothing = Weight {
        of: |_: &T| 0,
        most: usize::MAX,
        refusal: "",
    };
    at_most_weighing::<D, T, MAX>(deserializer, what, nothing)
}

/// What the elements of a list may weigh together.
pub(crate) struct Weight<T> {
    /// What one weighs.
    pub(crate) of: fn(&T) -> usize,
    /// The most they may together.
    pub(crate) most: usize,
    /// The error that refuses the list once they weigh more.
    pub(crate) refusal: &'static str,
}

/// As [`at_most`], and refused at the element that makes the list heavier than `weight` allows:
/// none after it is decoded.
pub(crate) fn at_most_weighing<'de, D, T, const MAX: usize>(
    deserializer: D,
    what: &'static str,
    weight: Weight<T>,
) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    struct AtMost<T, const MAX: usize> {
        what: &'static str,
        weight: Weight<T>,
    }

    impl<'de, T: serde::Deserialize<'de>, const MAX: usize> serde::de::Visitor<'de> for AtMost<T, MAX> {
        type Value = Vec<T>;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(formatter, "at most {MAX} {}", self.what)
        }

        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            let mut kept = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(MAX));
            let mut left = self.weight.most;
            while kept.len() < MAX {
                let Some(element) = seq.next_element::<T>()? else {
                    return Ok(kept);
                };
                left = left
                    .checked_sub((self.weight.of)(&element))
                    .ok_or_else(|| serde::de::Error::custom(self.weight.refusal))?;
                kept.push(element);
            }
            match seq.next_element::<serde::de::IgnoredAny>()? {
                None => Ok(kept),
                Some(_) => Err(serde::de::Error::custom(format_args!(
                    "more than {MAX} {}",
                    self.what
                ))),
            }
        }
    }

    deserializer.deserialize_seq(AtMost::<T, MAX> { what, weight })
}
