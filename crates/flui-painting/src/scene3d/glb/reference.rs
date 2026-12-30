//! What a file names by a URI: bytes in the URI itself, or a file beside it. glTF has these two kinds
//! ([URIs][spec]), and every other one is refused.
//!
//! [spec]: https://github.com/KhronosGroup/glTF/blob/748284ce8a88a147e7369ac404963d561a80b44f/specification/2.0/Specification.adoc#uris

/// Whether `uri` holds its bytes itself.
pub(super) fn is_embedded(uri: &str) -> bool {
    embedded_text(uri).is_some()
}

/// The bytes the `data:` URL `uri` holds as base64, and `None` for one that holds them otherwise.
pub(super) fn embedded_bytes(uri: &str) -> Option<Vec<u8>> {
    let (header, digits) = embedded_text(uri)?.split_once(',')?;
    let encoding = header.rsplit_once(';')?.1;
    if !encoding.eq_ignore_ascii_case("base64") {
        return None;
    }
    base64_bytes(digits)
}

/// What stands after the scheme of a `data:` URL.
fn embedded_text(uri: &str) -> Option<&str> {
    let (scheme, text) = trimmed(uri).split_once(':')?;
    scheme.eq_ignore_ascii_case("data").then_some(text)
}

/// The path of the file `uri` names in a file that stands in `folder`, both from one root: its folders apart by `/`,
/// its escapes read, no `.` or `..` left in it.
///
/// `None` for what is no path under that root: one that leaves it, an absolute one, a URI with a scheme, a query or
/// a fragment. Also for a name one system reads as another: with a `:` or a control character, with a dot or a
/// space at its end, which Windows drops, or that of a [device](is_device) there.
pub(super) fn beside(folder: &str, uri: &str) -> Option<String> {
    let written: String = trimmed(uri)
        .chars()
        .filter(|letter| !matches!(letter, '\t' | '\n' | '\r'))
        .map(|letter| if letter == '\\' { '/' } else { letter })
        .collect();
    if written.contains(['?', '#']) {
        return None;
    }
    // Judged after its escapes are read, since `%2e%2e%2f` leaves the folder as `../` does.
    let path = percent_decoded(&written)?;
    let is_strange = |letter: char| letter.is_control() || matches!(letter, ':' | '\\');
    let is_folder = matches!(path.rsplit('/').next(), Some("" | "." | ".."));
    if path.starts_with('/') || is_folder || path.contains(is_strange) {
        return None;
    }
    let mut names = Vec::new();
    for name in folder.split('/').chain(path.split('/')) {
        match name {
            "" | "." => {}
            ".." => {
                names.pop()?;
            }
            name if name.ends_with(['.', ' ']) || is_device(name) => return None,
            name => names.push(name),
        }
    }
    Some(names.join("/"))
}

/// Whether Windows may open a device under `name` in any folder, whatever stands after its first dot
/// ([names of files][windows]).
///
/// [windows]: https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_ascii_lowercase();
    let port = stem.strip_prefix("com").or(stem.strip_prefix("lpt"));
    // The three superscripts are digits there as well.
    let is_port = port.is_some_and(|number| {
        let mut letters = number.chars();
        let one = letters.next();
        one.is_some_and(|one| matches!(one, '0'..='9' | '¹' | '²' | '³'))
            && letters.next().is_none()
    });
    is_port || matches!(&*stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
}

/// `uri` without the spaces and control characters around it, which the specification has a reader drop.
fn trimmed(uri: &str) -> &str {
    uri.trim_matches(|letter| letter <= ' ')
}

/// `text` with each `%` and two hexadecimal digits as the byte they are. Another `%` stands for itself.
fn percent_decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let escaped = match after {
            [high, low, ..] if *first == b'%' => hexadecimal(*high).zip(hexadecimal(*low)),
            _ => None,
        };
        if let Some((high, low)) = escaped {
            bytes.push(high << 4 | low);
            rest = &after[2..];
        } else {
            bytes.push(*first);
            rest = after;
        }
    }
    String::from_utf8(bytes).ok()
}

fn hexadecimal(digit: u8) -> Option<u8> {
    let digit = char::from(digit).to_digit(16)?;
    u8::try_from(digit).ok()
}

/// The bytes of base64 `digits`, with or without the `=` that fill the last four. The breaks of lines among them
/// are passed over.
fn base64_bytes(digits: &str) -> Option<Vec<u8>> {
    let digits = digits.trim_end_matches('=').as_bytes();
    let mut bytes = Vec::with_capacity(digits.len() / 4 * 3 + 2);
    let (mut held, mut bits) = (0_u32, 0);
    for digit in digits {
        let six = match digit {
            b'A'..=b'Z' => digit - b'A',
            b'a'..=b'z' => digit - b'a' + 26,
            b'0'..=b'9' => digit - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'\t' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        held = held << 6 | u32::from(six);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((held >> bits) as u8);
            held &= (1 << bits) - 1;
        }
    }
    // One digit alone in the last four is less than a byte.
    (bits < 6).then_some(bytes)
}
