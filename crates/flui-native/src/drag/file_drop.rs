//! `CF_HDROP`, the form files take on Windows, in a drag and on the clipboard:
//! a `DROPFILES` header and the paths behind it.
//!
//! What another process wrote is untrusted: the paths are read within the bytes
//! there are.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use flui_platform::transfer::TransferPayload;

use super::offers::{PathStyle, TransferUri};

/// The local files `list`, a `text/uri-list`, names; `None` where it names
/// none.
#[must_use]
pub(crate) fn encode(list: &TransferPayload) -> Option<Vec<u8>> {
    let uris = TransferUri::list_of(list, PathStyle::Windows)?;
    let paths: Vec<&Path> = uris
        .iter()
        .filter_map(|uri| match uri {
            TransferUri::Path(path) => Some(path.as_path()),
            TransferUri::Uri(_) => None,
        })
        .collect();
    (!paths.is_empty()).then(|| encode_paths(&paths))
}

/// The files `bytes` name, as a `text/uri-list`; `None` for bytes that are no
/// `DROPFILES`.
#[must_use]
pub(crate) fn decode(bytes: &[u8]) -> Option<TransferPayload> {
    let paths = decode_paths(bytes)?;
    Some(TransferUri::list_payload(
        paths.into_iter().map(TransferUri::Path),
        PathStyle::Windows,
    ))
}

/// The size of a `DROPFILES` header.
const DROPFILES_LEN: usize = 20;

/// A `DROPFILES` header naming wide paths, then each path with a NUL and a
/// final NUL.
#[must_use]
pub(super) fn encode_paths(paths: &[&Path]) -> Vec<u8> {
    let mut out = Vec::with_capacity(DROPFILES_LEN);
    out.extend_from_slice(&u32::try_from(DROPFILES_LEN).unwrap_or(20).to_le_bytes());
    out.extend_from_slice(&0_i32.to_le_bytes()); // pt.x
    out.extend_from_slice(&0_i32.to_le_bytes()); // pt.y
    out.extend_from_slice(&0_i32.to_le_bytes()); // fNC
    out.extend_from_slice(&1_i32.to_le_bytes()); // fWide
    for path in paths {
        for unit in path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
        {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }
    out.extend_from_slice(&0_u16.to_le_bytes());
    out
}

/// The paths of a `DROPFILES`, wide or ANSI, bounded by its bytes.
fn decode_paths(bytes: &[u8]) -> Option<Vec<PathBuf>> {
    let field = |at: usize| -> Option<u32> {
        bytes
            .get(at..at + 4)
            .map(|raw| u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    };
    let start = usize::try_from(field(0)?).ok()?;
    if start < DROPFILES_LEN {
        return None;
    }
    let wide = field(16)? != 0;
    let list = bytes.get(start..)?;
    let mut paths = Vec::new();
    if wide {
        let units: Vec<u16> = utf16_units(list).collect();
        for name in units.split(|unit| *unit == 0) {
            if name.is_empty() {
                break;
            }
            paths.push(PathBuf::from(String::from_utf16(name).ok()?));
        }
    } else {
        for name in list.split(|byte| *byte == 0) {
            if name.is_empty() {
                break;
            }
            paths.push(PathBuf::from(String::from_utf8_lossy(name).into_owned()));
        }
    }
    Some(paths)
}

/// The units of little-endian UTF-16, an odd byte at its end left out.
fn utf16_units(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
}
