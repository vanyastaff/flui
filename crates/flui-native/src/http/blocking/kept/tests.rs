//! The files of the kept answers: what is whole, what room they take, what is taken away.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use flui_platform::http::{AnswerTimes, HeaderName, HeaderValue, Headers, HttpUrl, KeptHead};
use sha2::{Digest as _, Sha256};

use super::{BodyDigest, CachedResponse, Era, FolderUsage, KeptAnswers, LONGEST, Name};

fn answers(folder: &Path, limit: u64) -> KeptAnswers {
    let folder = folder.join("deeper").join("kept");
    KeptAnswers::new(limit, move || Some(folder.clone()))
}

fn name(of: usize) -> Name {
    let url = format!("https://tiles.test/{of}?token=secret");
    Name::of(&HttpUrl::try_new(&url).expect("an address"))
}

fn digest(body: &[u8]) -> BodyDigest {
    BodyDigest(Sha256::digest(body).into())
}

fn head(answered: u64) -> KeptHead {
    let mut headers = Headers::new();
    for value in ["max-age=60", "public"] {
        headers.append(
            HeaderName::try_new("cache-control").expect("a name"),
            HeaderValue::try_new(value).expect("a value"),
        );
    }
    let mut varied_by = Headers::new();
    varied_by.append(
        HeaderName::try_new("accept").expect("a name"),
        HeaderValue::try_new([0xe9, b'/', b'*']).expect("opaque bytes"),
    );
    let times = AnswerTimes {
        asked: answered,
        answered,
    };
    KeptHead::from_parts(headers, varied_by, times)
}

fn files(answers: &KeptAnswers) -> Vec<PathBuf> {
    let folder = answers.folder().expect("a folder");
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .map(|file| file.expect("a file").path())
        .collect();
    files.sort();
    files
}

fn set_used(path: &Path, ago: Duration) {
    let file = std::fs::File::options()
        .append(true)
        .open(path)
        .expect("the file");
    file.set_modified(SystemTime::now() - ago)
        .expect("its time is set");
}

#[test]
fn an_answer_is_found_as_it_was_kept_and_its_address_is_not_written() {
    let folder = tempfile::tempdir().expect("a folder");
    let answers = answers(folder.path(), 1 << 20);
    assert_eq!(answers.look(name(1)), None);
    answers.keep(name(1), &head(7), b"a tile", Era::default());
    answers.keep(name(2), &head(8), b"", Era::default());
    let found = |head, body: &[u8]| {
        Some(CachedResponse {
            head,
            body: body.to_vec(),
            digest: digest(body),
        })
    };
    assert_eq!(answers.look(name(1)), found(head(7), b"a tile"));
    assert_eq!(answers.look(name(2)), found(head(8), b""));
    assert_eq!(answers.look(name(3)), None);

    let files = files(&answers);
    assert_eq!(files.len(), 2);
    for path in &files {
        let bytes = std::fs::read(path).expect("the file");
        let is_told = |text: &[u8]| bytes.windows(text.len()).any(|part| part == text);
        assert!(!is_told(b"secret") && !is_told(b"tiles.test"), "{path:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;

            let mode = |path: &Path| {
                let about = std::fs::metadata(path).expect("its metadata");
                about.permissions().mode() & 0o777
            };
            assert_eq!(mode(path), 0o600);
            assert_eq!(mode(path.parent().expect("the folder")), 0o700);
        }
    }

    answers.keep(name(1), &head(9), b"another", Era::default());
    assert_eq!(answers.look(name(1)), found(head(9), b"another"));
    answers.remove(name(1));
    answers.remove(name(1));
    assert_eq!(answers.look(name(1)), None);
}

/// Red-check: believe the body without its hash.
/// ```diff
/// src/http/blocking/kept/file.rs
/// -        if Sha256::digest(body)[..] != digest.0 {
/// +        if false {
/// ```
#[test]
fn a_file_that_is_cut_or_altered_anywhere_is_no_answer() {
    let folder = tempfile::tempdir().expect("a folder");
    let answers = answers(folder.path(), 1 << 20);
    answers.keep(name(1), &head(7), b"a tile", Era::default());
    let path = files(&answers).remove(0);
    let whole = std::fs::read(&path).expect("the file");
    for at in 0..whole.len() {
        let mut altered = whole.clone();
        altered[at] ^= 1;
        for broken in [&whole[..at], &altered] {
            std::fs::write(&path, broken).expect("written");
            assert_eq!(answers.look(name(1)), None, "at {at}");
            assert!(!path.exists(), "a broken one is taken away, at {at}");
        }
    }
    std::fs::write(&path, &whole).expect("written");
    assert!(answers.look(name(1)).is_some());
}

#[test]
fn a_renewed_head_counts_and_a_torn_one_leaves_the_one_before() {
    let folder = tempfile::tempdir().expect("a folder");
    let answers = answers(folder.path(), 1 << 20);
    let answered =
        |answers: &KeptAnswers| answers.look(name(1)).map(|found| found.head.times.answered);
    answers.renew(name(1), &head(8), digest(b"a tile"));
    assert_eq!(answered(&answers), None, "nothing is there to renew");
    answers.keep(name(1), &head(7), b"a tile", Era::default());
    answers.renew(name(1), &head(8), digest(b"a tile"));
    assert_eq!(answered(&answers), Some(8));

    let path = files(&answers).remove(0);
    let whole = std::fs::read(&path).expect("the file");
    std::fs::write(&path, &whole[..whole.len() - 1]).expect("written");
    assert_eq!(answered(&answers), Some(7));
    answers.renew(name(1), &head(9), digest(b"a tile"));
    assert_eq!(
        answered(&answers),
        None,
        "nothing is found behind a torn one"
    );

    // Its heads end before they take more than the body is worth.
    answers.keep(name(1), &head(7), b"a tile", Era::default());
    let mut renewals = 0;
    while answered(&answers).is_some() {
        answers.renew(name(1), &head(10), digest(b"a tile"));
        renewals += 1;
        assert!(renewals < 1000, "the file grows without an end");
    }
    assert!(renewals > 100, "{renewals}");
}

/// A 304 that was slow says nothing of the body that took its place meanwhile.
///
/// Red-check: write the head behind whatever lies there.
/// ```diff
/// src/http/blocking/kept/file.rs
/// -    if own != digest {
/// +    if false {
/// ```
#[test]
fn a_head_goes_behind_its_own_body_alone() {
    let folder = tempfile::tempdir().expect("a folder");
    let answers = answers(folder.path(), 1 << 20);
    answers.keep(name(1), &head(7), b"a tile", Era::default());
    answers.keep(name(1), &head(8), b"a new tile", Era::default());
    answers.renew(name(1), &head(9), digest(b"a tile"));
    let found = answers.look(name(1)).expect("the new one stays");
    assert_eq!(
        (found.head.times.answered, &*found.body),
        (8, &b"a new tile"[..])
    );
}

/// A run that is given nothing but 304s keeps the bound too.
#[test]
fn the_bytes_of_a_renewal_count() {
    let folder = tempfile::tempdir().expect("a folder");
    let answers = answers(folder.path(), 1 << 20);
    let known = || {
        let folder_usage = answers.state.lock().folder_usage;
        match folder_usage {
            FolderUsage::Known(taken) => taken,
            FolderUsage::Unknown | FolderUsage::BeingListed(_) => 0,
        }
    };
    answers.keep(name(1), &head(7), b"a tile", Era::default());
    let before = known();
    let grown = answers.renew(name(1), &head(8), digest(b"a tile"));
    answers.grew_by(grown.expect("a head behind its body"));
    let length = std::fs::metadata(&files(&answers)[0])
        .expect("the file")
        .len();
    assert!(
        before < known() && known() == length,
        "{before} of {length}"
    );
}

#[test]
fn the_ones_used_longest_ago_make_room() {
    let folder = tempfile::tempdir().expect("a folder");
    let answers = answers(folder.path(), 100 * 1024);
    let body = vec![7; 10 * 1024];
    let keep = |of: usize| answers.keep(name(of), &head(7), &body, Era::default());
    for of in 0..9 {
        keep(of);
        let path = name(of).in_folder(answers.folder().expect("a folder"));
        set_used(&path, Duration::from_hours(10 - of as u64));
    }
    // Using one makes it the newest.
    assert!(answers.look(name(0)).is_some());
    let unfinished = answers.folder().expect("a folder").join("x.part");
    let young = unfinished.with_file_name("y.part");
    for part in [&unfinished, &young] {
        std::fs::write(part, b"half").expect("written");
    }
    set_used(&unfinished, Duration::from_hours(2));
    keep(9);
    let left: Vec<usize> = (0..10)
        .filter(|of| answers.look(name(*of)).is_some())
        .collect();
    assert_eq!(left, [0, 3, 4, 5, 6, 7, 8, 9]);
    assert!(!unfinished.exists() && young.exists());
}

/// Red-check: keep what was on its way when all was forgotten.
/// ```diff
/// src/http/blocking/kept.rs
/// -            if self.era() != era {
/// +            if false {
/// ```
#[test]
fn what_is_too_long_or_not_wanted_any_more_is_not_kept() {
    let folder = tempfile::tempdir().expect("a folder");
    // An eighth of the limit, and never more than the longest.
    for (limit, longest) in [(8000, 1000), (1 << 30, LONGEST)] {
        let answers = answers(folder.path(), limit);
        answers.keep(name(1), &head(7), &vec![0; longest + 1], Era::default());
        assert_eq!(files(&answers).len(), 0);
        answers.keep(name(1), &head(7), &vec![0; longest], Era::default());
        assert_eq!(files(&answers).len(), 1);
        answers.remove(name(1));
    }
    let answers = answers(folder.path(), 1 << 30);
    let before = answers.era();
    answers.keep(name(1), &head(7), b"a tile", before);
    answers.forget().expect("all is gone");
    answers.keep(name(2), &head(7), b"a tile", before);
    assert_eq!(files(&answers).len(), 0, "it was on its way");
    answers.keep(name(2), &head(7), b"a tile", answers.era());
    assert_eq!(files(&answers).len(), 1);
}
