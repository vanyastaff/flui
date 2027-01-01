//! The file of one kept answer.
//!
//! | bytes | content |
//! |---|---|
//! | 8 | [`MARK`], the format and its version |
//! | 8 | the length of the body |
//! | 32 | the SHA-256 of the body |
//! | … | the body |
//! | 4, …, 32 | a head: its length, itself, the SHA-256 of both |
//! | … | newer heads, each written behind the last |
//!
//! Numbers are little-endian. The last whole head counts, so a 304 writes a head and no body, readers
//! are not in its way, and one that is torn leaves the one before it in force.

use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;
use std::time::SystemTime;

use flui_platform::http::{AnswerTimes, HeaderName, HeaderValue, Headers, KeptHead};
use sha2::{Digest as _, Sha256};

use super::{BodyDigest, CachedResponse, LONGEST, UNFINISHED};

const MARK: [u8; 8] = *b"FLUIANS1";

/// The most bytes the heads of a file take together.
const HEADS: usize = 64 * 1024;

const DIGEST: usize = 32;

/// Where the body starts.
const BODY: usize = MARK.len() + 8 + DIGEST;

pub(super) struct OpenedResponse {
    pub(super) found: CachedResponse,
    /// When it was used, or renewed.
    pub(super) used: SystemTime,
}

/// The answer in the file at `path`; `None` where the file holds none that is whole.
pub(super) fn read(path: &Path) -> io::Result<Option<OpenedResponse>> {
    let mut file = File::open(path)?;
    let about = file.metadata()?;
    let longest = BODY + LONGEST + HEADS;
    let Some(length) = usize::try_from(about.len())
        .ok()
        .filter(|length| *length <= longest)
    else {
        return Ok(None);
    };
    let mut bytes = Vec::with_capacity(length);
    // A head that is appended meanwhile is cut, and is not whole then.
    (&mut file).take(about.len()).read_to_end(&mut bytes)?;
    let Some(contents) = Contents::of(&bytes) else {
        return Ok(None);
    };
    let Contents {
        head,
        digest,
        body_ends,
    } = contents;
    bytes.truncate(body_ends);
    bytes.drain(..BODY);
    Ok(Some(OpenedResponse {
        found: CachedResponse {
            head,
            digest,
            body: bytes,
        },
        used: about.modified()?,
    }))
}

/// Notes that the file at `path` is used now.
pub(super) fn touch(path: &Path) -> io::Result<()> {
    let file = OpenOptions::new().append(true).open(path)?;
    file.set_modified(SystemTime::now())
}

/// Writes `head` and `body` to a file of a passing name in `folder`, and how many bytes they took;
/// `None` for one whose head is too long to keep.
pub(super) fn write(
    folder: &Path,
    head: &KeptHead,
    body: &[u8],
) -> io::Result<Option<(tempfile::NamedTempFile, u64)>> {
    let head = record(head);
    if head.len() > HEADS {
        return Ok(None);
    }
    let mut unfinished = match stage(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            make_folder(folder)?;
            stage(folder)?
        }
        staged => staged?,
    };
    let mut start = [0; BODY];
    start[..8].copy_from_slice(&MARK);
    start[8..16].copy_from_slice(&(body.len() as u64).to_le_bytes());
    start[16..].copy_from_slice(&Sha256::digest(body));
    for part in [&start[..], body, &head] {
        unfinished.write_all(part)?;
    }
    let bytes = (start.len() + body.len() + head.len()) as u64;
    Ok(Some((unfinished, bytes)))
}

/// A file of a passing name in `folder`, its owner's alone, which goes with its handle.
fn stage(folder: &Path) -> io::Result<tempfile::NamedTempFile> {
    tempfile::Builder::new()
        .prefix("")
        .suffix(&format!(".{UNFINISHED}"))
        .tempfile_in(folder)
}

/// Makes `folder` and those above it; on Unix what is made is its owner's alone.
fn make_folder(folder: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/// What became of a head that was to go behind the others of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AppendOutcome {
    /// It is there, and took these bytes.
    Behind(u64),
    /// The file holds another body by now.
    ToAnother,
    /// The heads would take too much, or one of them is torn and hides what comes behind it.
    Full,
}

/// Writes `head` behind the others in the file at `path`, whose body is to be the one of `digest`.
pub(super) fn append_head(
    path: &Path,
    head: &KeptHead,
    digest: BodyDigest,
) -> io::Result<AppendOutcome> {
    let record = record(head);
    let mut file = OpenOptions::new().read(true).append(true).open(path)?;
    let length = file.metadata()?.len();
    let mut start = [0; BODY];
    file.read_exact(&mut start)?;
    let Some((body_ends, own)) = start_of(&start) else {
        return Ok(AppendOutcome::Full);
    };
    if own != digest {
        return Ok(AppendOutcome::ToAnother);
    }
    let Some(heads) = (length.checked_sub(body_ends as u64))
        .and_then(|heads| usize::try_from(heads).ok())
        .filter(|heads| heads + record.len() <= HEADS)
    else {
        return Ok(AppendOutcome::Full);
    };
    file.seek(SeekFrom::Start(body_ends as u64))?;
    let mut old = vec![0; heads];
    file.read_exact(&mut old)?;
    if last_head(&old).is_none_or(|(_, end)| end < heads) {
        return Ok(AppendOutcome::Full);
    }
    // One write: another process's lands before it or behind.
    file.write_all(&record)?;
    Ok(AppendOutcome::Behind(record.len() as u64))
}

struct Contents {
    head: KeptHead,
    digest: BodyDigest,
    body_ends: usize,
}

impl Contents {
    fn of(bytes: &[u8]) -> Option<Self> {
        let (body_ends, digest) = start_of(bytes)?;
        let body = bytes.get(BODY..body_ends)?;
        if Sha256::digest(body)[..] != digest.0 {
            return None;
        }
        let (head, _) = last_head(&bytes[body_ends..])?;
        Some(Self {
            head,
            digest,
            body_ends,
        })
    }
}

/// Where the body ends and which one it is, by the start of the file.
fn start_of(bytes: &[u8]) -> Option<(usize, BodyDigest)> {
    let start = bytes.get(..BODY)?;
    let (mark, rest) = start.split_first_chunk::<8>()?;
    let (length, digest) = rest.split_first_chunk::<8>()?;
    let length = usize::try_from(u64::from_le_bytes(*length))
        .ok()
        .filter(|length| *length <= LONGEST)?;
    let digest = BodyDigest(digest.try_into().ok()?);
    (*mark == MARK).then_some((BODY + length, digest))
}

/// The last whole head of `heads`, and where it ends.
fn last_head(heads: &[u8]) -> Option<(KeptHead, usize)> {
    let mut last = None;
    let mut rest = heads;
    while let Some((head, after)) = next_head(rest) {
        last = Some((head, heads.len() - after.len()));
        rest = after;
    }
    last
}

fn next_head(bytes: &[u8]) -> Option<(KeptHead, &[u8])> {
    let length = usize::try_from(u32::from_le_bytes(*bytes.first_chunk::<4>()?)).ok()?;
    let (told, rest) = bytes.split_at_checked(length.checked_add(4)?)?;
    let (digest, rest) = rest.split_at_checked(DIGEST)?;
    if Sha256::digest(told)[..] != *digest {
        return None;
    }
    let mut fields = Fields(&told[4..]);
    let headers = fields.headers()?;
    let varied_by = fields.headers()?;
    let times = AnswerTimes {
        asked: fields.number()?,
        answered: fields.number()?,
    };
    let head = KeptHead::from_parts(headers, varied_by, times);
    Some((head, rest))
}

fn record(head: &KeptHead) -> Vec<u8> {
    let mut bytes = vec![0; 4];
    for headers in [&head.headers, &head.varied_by] {
        put(&mut bytes, headers.len() as u64);
        for (name, value) in headers.iter() {
            for part in [name.as_str().as_bytes(), value.as_bytes()] {
                put(&mut bytes, part.len() as u64);
                bytes.extend_from_slice(part);
            }
        }
    }
    put(&mut bytes, head.times.asked);
    put(&mut bytes, head.times.answered);
    let length = u32::try_from(bytes.len() - 4).unwrap_or(u32::MAX);
    bytes[..4].copy_from_slice(&length.to_le_bytes());
    let digest = Sha256::digest(&bytes);
    bytes.extend_from_slice(&digest);
    bytes
}

fn put(bytes: &mut Vec<u8>, number: u64) {
    bytes.extend_from_slice(&number.to_le_bytes());
}

/// A head's fields, read one after another.
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn number(&mut self) -> Option<u64> {
        let (number, rest) = self.0.split_first_chunk::<8>()?;
        self.0 = rest;
        Some(u64::from_le_bytes(*number))
    }

    fn bytes(&mut self) -> Option<&[u8]> {
        let length = usize::try_from(self.number()?).ok()?;
        let (bytes, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(bytes)
    }

    fn headers(&mut self) -> Option<Headers> {
        let mut headers = Headers::new();
        for _ in 0..self.number()? {
            let name = HeaderName::try_new(std::str::from_utf8(self.bytes()?).ok()?).ok()?;
            headers.append(name, HeaderValue::try_new(self.bytes()?).ok()?);
        }
        Some(headers)
    }
}
