//! Arguments as JSON: a value is a scalar and the values of a call are an object.

use std::fmt;

use serde::de::{Error, MapAccess, Unexpected, Visitor};
use serde::ser::SerializeMap as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{ArgumentValue, ArgumentValues, Finite, Whole};

impl Serialize for Whole {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if let Ok(number) = i64::try_from(self.0) {
            s.serialize_i64(number)
        } else if let Ok(number) = u64::try_from(self.0) {
            s.serialize_u64(number)
        } else {
            Err(serde::ser::Error::custom(
                "whole number exceeds 64-bit integer range",
            ))
        }
    }
}

impl<'de> Deserialize<'de> for Whole {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match ArgumentValue::deserialize(d)? {
            ArgumentValue::Integer(whole) => Ok(whole),
            other => Err(D::Error::custom(format_args!(
                "expected a whole number, found {other}"
            ))),
        }
    }
}

impl Serialize for Finite {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_f64(self.0)
    }
}

impl<'de> Deserialize<'de> for Finite {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let number = f64::deserialize(d)?;
        Self::new(number)
            .ok_or_else(|| D::Error::invalid_value(Unexpected::Float(number), &"a finite number"))
    }
}

impl Serialize for ArgumentValue {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => s.serialize_unit(),
            Self::Flag(flag) => s.serialize_bool(*flag),
            Self::Integer(whole) => whole.serialize(s),
            Self::Number(number) => number.serialize(s),
            Self::Text(text) => s.serialize_str(text),
        }
    }
}

impl<'de> Deserialize<'de> for ArgumentValue {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Scalar;

        impl Visitor<'_> for Scalar {
            type Value = ArgumentValue;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a flag, a number, a text or null")
            }

            fn visit_unit<E>(self) -> Result<ArgumentValue, E> {
                Ok(ArgumentValue::Null)
            }

            fn visit_none<E>(self) -> Result<ArgumentValue, E> {
                Ok(ArgumentValue::Null)
            }

            fn visit_bool<E>(self, flag: bool) -> Result<ArgumentValue, E> {
                Ok(flag.into())
            }

            fn visit_i64<E>(self, number: i64) -> Result<ArgumentValue, E> {
                Ok(number.into())
            }

            fn visit_u64<E>(self, number: u64) -> Result<ArgumentValue, E> {
                Ok(number.into())
            }

            fn visit_f64<E: Error>(self, number: f64) -> Result<ArgumentValue, E> {
                Finite::new(number)
                    .map(ArgumentValue::Number)
                    .ok_or_else(|| E::invalid_value(Unexpected::Float(number), &self))
            }

            fn visit_str<E>(self, text: &str) -> Result<ArgumentValue, E> {
                Ok(text.into())
            }

            fn visit_string<E>(self, text: String) -> Result<ArgumentValue, E> {
                Ok(text.into())
            }
        }

        d.deserialize_any(Scalar)
    }
}

impl Serialize for ArgumentValues {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (name, value) in &self.0 {
            map.serialize_entry(name, value)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for ArgumentValues {
    /// Refuses a name given twice, which most readers of JSON settle by the last one, and stops at the
    /// value that is past [`MAX_BYTES`](Self::MAX_BYTES).
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct ByName;

        impl<'de> Visitor<'de> for ByName {
            type Value = ArgumentValues;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of arguments by their names")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ArgumentValues, A::Error> {
                let mut read = ArgumentValues::new();
                let mut bytes = 0;
                while let Some((name, value)) = map.next_entry::<String, ArgumentValue>()? {
                    bytes += ArgumentValues::bytes_of(&name, &value);
                    if bytes > ArgumentValues::MAX_BYTES {
                        return Err(A::Error::custom(format_args!(
                            "more than {} bytes of arguments",
                            ArgumentValues::MAX_BYTES
                        )));
                    }
                    if read.0.contains_key(&name) {
                        return Err(A::Error::custom(format_args!(
                            "the argument {name:?} is given twice"
                        )));
                    }
                    read.0.insert(name, value);
                }
                Ok(read)
            }
        }

        d.deserialize_map(ByName)
    }
}

#[cfg(feature = "schemars")]
mod schema {
    use std::borrow::Cow;

    use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};

    use super::{ArgumentValue, ArgumentValues, Finite, Whole};

    impl JsonSchema for Whole {
        fn inline_schema() -> bool {
            true
        }

        fn schema_name() -> Cow<'static, str> {
            "Whole".into()
        }

        fn json_schema(_: &mut SchemaGenerator) -> Schema {
            json_schema!({"type": "integer"})
        }
    }

    impl JsonSchema for Finite {
        fn inline_schema() -> bool {
            true
        }

        fn schema_name() -> Cow<'static, str> {
            "Finite".into()
        }

        fn json_schema(_: &mut SchemaGenerator) -> Schema {
            json_schema!({"type": "number"})
        }
    }

    impl JsonSchema for ArgumentValue {
        fn schema_name() -> Cow<'static, str> {
            "ArgumentValue".into()
        }

        fn json_schema(_: &mut SchemaGenerator) -> Schema {
            json_schema!({
                "description": "A flag, a number, a text, the name of a choice, or null.",
                "type": ["boolean", "number", "string", "null"]
            })
        }
    }

    impl JsonSchema for ArgumentValues {
        fn schema_name() -> Cow<'static, str> {
            "ArgumentValues".into()
        }

        fn json_schema(generator: &mut SchemaGenerator) -> Schema {
            json_schema!({
                "description": "A value for each argument to set, by its name. One left out keeps what the application filled in.",
                "type": "object",
                "additionalProperties": generator.subschema_for::<ArgumentValue>()
            })
        }
    }
}
