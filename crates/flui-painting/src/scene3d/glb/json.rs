//! The JSON of a `.glb`: a reader of untrusted text with a bound on its depth.

use super::GlbError;

const MAX_JSON_DEPTH: usize = 32;

#[expect(clippy::disallowed_types, reason = "the file names the keys")]
pub(super) type JsonObject = std::collections::HashMap<String, JsonValue>;

#[derive(Clone)]
pub(super) enum JsonValue {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<JsonValue>),
    Obj(JsonObject),
}

impl JsonValue {
    pub(super) fn as_obj(&self) -> Option<&JsonObject> {
        if let Self::Obj(o) = self {
            Some(o)
        } else {
            None
        }
    }

    pub(super) fn as_arr(&self) -> Option<&[JsonValue]> {
        if let Self::Arr(a) = self {
            Some(a)
        } else {
            None
        }
    }

    pub(super) fn as_str(&self) -> Option<&str> {
        if let Self::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }

    pub(super) fn as_bool(&self) -> Option<bool> {
        if let Self::Bool(b) = self {
            Some(*b)
        } else {
            None
        }
    }

    pub(super) fn as_f64(&self) -> Option<f64> {
        if let Self::Num(n) = self {
            Some(*n)
        } else {
            None
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "glTF material factors use f32"
    )]
    pub(super) fn as_f32(&self) -> Option<f32> {
        self.as_f64().map(|v| v as f32)
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked to be a whole number a `usize` holds"
    )]
    pub(super) fn as_usize(&self) -> Option<usize> {
        let v = self.as_f64()?;
        (v.fract() == 0.0 && v >= 0.0 && v < usize::MAX as f64).then_some(v as usize)
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked u32 range"
    )]
    pub(super) fn as_u32(&self) -> Option<u32> {
        let v = self.as_f64()?;
        (v.fract() == 0.0 && v >= 0.0 && v <= f64::from(u32::MAX)).then_some(v as u32)
    }

    pub(super) fn as_f32_n<const N: usize>(&self) -> Option<[f32; N]> {
        let arr = self.as_arr()?;
        if arr.len() != N {
            return None;
        }
        let mut out = [0.0_f32; N];
        for (slot, item) in out.iter_mut().zip(arr) {
            *slot = item.as_f32()?;
        }
        Some(out)
    }

    pub(super) fn as_f64_n<const N: usize>(&self) -> Option<[f64; N]> {
        let arr = self.as_arr()?;
        if arr.len() != N {
            return None;
        }
        let mut out = [0.0_f64; N];
        for (slot, item) in out.iter_mut().zip(arr) {
            *slot = item.as_f64()?;
        }
        Some(out)
    }
}

pub(super) fn parse_json(src: &str) -> Option<JsonValue> {
    let mut pos = 0usize;
    let val = parse_json_value(src, &mut pos, 0)?;
    skip_ws(src.as_bytes(), &mut pos);
    (pos == src.len()).then_some(val)
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while let Some(&b) = bytes.get(*pos) {
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            *pos += 1;
        } else {
            break;
        }
    }
}

fn parse_json_value(src: &str, pos: &mut usize, depth: usize) -> Option<JsonValue> {
    if depth > MAX_JSON_DEPTH {
        return None;
    }
    let bytes = src.as_bytes();
    skip_ws(bytes, pos);
    match *bytes.get(*pos)? {
        b'{' => {
            *pos += 1;
            skip_ws(bytes, pos);
            let mut map = JsonObject::default();
            if *bytes.get(*pos)? == b'}' {
                *pos += 1;
                return Some(JsonValue::Obj(map));
            }
            loop {
                skip_ws(bytes, pos);
                let key = parse_json_string(src, pos)?;
                skip_ws(bytes, pos);
                if *bytes.get(*pos)? != b':' {
                    return None;
                }
                *pos += 1;
                let val = parse_json_value(src, pos, depth + 1)?;
                map.insert(key, val);
                skip_ws(bytes, pos);
                match *bytes.get(*pos)? {
                    b',' => *pos += 1,
                    b'}' => {
                        *pos += 1;
                        return Some(JsonValue::Obj(map));
                    }
                    _ => return None,
                }
            }
        }
        b'[' => {
            *pos += 1;
            skip_ws(bytes, pos);
            let mut list = Vec::new();
            if *bytes.get(*pos)? == b']' {
                *pos += 1;
                return Some(JsonValue::Arr(list));
            }
            loop {
                let val = parse_json_value(src, pos, depth + 1)?;
                list.push(val);
                skip_ws(bytes, pos);
                match *bytes.get(*pos)? {
                    b',' => *pos += 1,
                    b']' => {
                        *pos += 1;
                        return Some(JsonValue::Arr(list));
                    }
                    _ => return None,
                }
            }
        }
        b'"' => parse_json_string(src, pos).map(JsonValue::Str),
        b't' if bytes.get(*pos..*pos + 4) == Some(b"true") => {
            *pos += 4;
            Some(JsonValue::Bool(true))
        }
        b'f' if bytes.get(*pos..*pos + 5) == Some(b"false") => {
            *pos += 5;
            Some(JsonValue::Bool(false))
        }
        b'n' if bytes.get(*pos..*pos + 4) == Some(b"null") => {
            *pos += 4;
            Some(JsonValue::Null)
        }
        b'-' | b'0'..=b'9' => {
            let start = *pos;
            *pos += 1;
            while let Some(&b) = bytes.get(*pos) {
                if matches!(b, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
                    *pos += 1;
                } else {
                    break;
                }
            }
            let s = src.get(start..*pos)?;
            let n: f64 = s.parse().ok()?;
            n.is_finite().then_some(JsonValue::Num(n))
        }
        _ => None,
    }
}

fn parse_json_string(src: &str, pos: &mut usize) -> Option<String> {
    let bytes = src.as_bytes();
    if *bytes.get(*pos)? != b'"' {
        return None;
    }
    *pos += 1;
    let mut out = String::new();
    while *pos < src.len() {
        let b = bytes[*pos];
        if b < 0x20 {
            return None;
        }
        match b {
            b'"' => {
                *pos += 1;
                return Some(out);
            }
            b'\\' => {
                *pos += 1;
                let esc = *bytes.get(*pos)?;
                *pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = parse_hex4(bytes, pos)?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if bytes.get(*pos..*pos + 2) != Some(b"\\u") {
                                return None;
                            }
                            *pos += 2;
                            let low = parse_hex4(bytes, pos)?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return None;
                            }
                            let scalar = 0x10000
                                + (((u32::from(code) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
                            out.push(char::from_u32(scalar)?);
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return None;
                        } else {
                            out.push(char::from_u32(u32::from(code))?);
                        }
                    }
                    _ => return None,
                }
            }
            _ => {
                // `src` is already valid UTF-8 and `*pos` sits on a char boundary.
                let ch = src[*pos..].chars().next()?;
                *pos += ch.len_utf8();
                out.push(ch);
            }
        }
    }
    None
}

fn parse_hex4(bytes: &[u8], pos: &mut usize) -> Option<u16> {
    let slice = bytes.get(*pos..*pos + 4)?;
    let mut val = 0u16;
    for &b in slice {
        let nibble = match b {
            b'0'..=b'9' => u16::from(b - b'0'),
            b'a'..=b'f' => u16::from(b - b'a' + 10),
            b'A'..=b'F' => u16::from(b - b'A' + 10),
            _ => return None,
        };
        val = (val << 4) | nibble;
    }
    *pos += 4;
    Some(val)
}

/// The extension `name` of `of`.
pub(super) fn extension<'a>(of: &'a JsonObject, name: &str) -> Option<&'a JsonObject> {
    of.get("extensions")?.as_obj()?.get(name)?.as_obj()
}

/// The index, count or offset `object` states as `name`, and `None` where it states none. One that is no
/// whole number, or past what this target can address, refuses the file.
pub(super) fn whole_number(object: &JsonObject, name: &str) -> Result<Option<usize>, GlbError> {
    let stated = object.get(name);
    let number = |value: &JsonValue| value.as_usize().ok_or(GlbError::InvalidAccessor);
    stated.map(number).transpose()
}
