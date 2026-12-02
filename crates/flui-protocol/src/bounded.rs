//! Decoding a list up to a bound on its count: the element past it is refused before it is
//! decoded, so how many elements a message on the wire sends does not decide how many a value
//! holds. The size of each element is bounded only by the line the protocol frames.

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
    struct AtMost<T, const MAX: usize> {
        what: &'static str,
        element: std::marker::PhantomData<T>,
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
            while kept.len() < MAX {
                match seq.next_element::<T>()? {
                    Some(element) => kept.push(element),
                    None => return Ok(kept),
                }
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

    deserializer.deserialize_seq(AtMost::<T, MAX> {
        what,
        element: std::marker::PhantomData,
    })
}
