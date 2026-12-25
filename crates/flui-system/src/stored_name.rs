//! The rule for a name the application gives something the system keeps for
//! it: a secret, a notification.

/// The longest name, in bytes.
pub(crate) const MAX_LEN: usize = 64;

/// Whether `name` is lower-case ASCII letters, digits, `.`, `_` and `-`,
/// starting with a letter or a digit, at most [`MAX_LEN`] bytes; else the
/// first rule it breaks.
pub(crate) const fn check(name: &[u8]) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("a name must not be empty");
    }
    if name.len() > MAX_LEN {
        return Err("a name must be at most 64 bytes");
    }
    if !matches!(name[0], b'a'..=b'z' | b'0'..=b'9') {
        return Err("a name must start with a lower-case ASCII letter or a digit");
    }
    let mut index = 1;
    while index < name.len() {
        if !matches!(name[index], b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-') {
            return Err("a name may hold only lower-case ASCII letters, digits, `.`, `_` and `-`");
        }
        index += 1;
    }
    Ok(())
}
