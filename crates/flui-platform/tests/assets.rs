//! The asset bundle's contract (ADR-0384 §2, §5): what every source answers
//! for a key it holds, one it does not, and one over the read's limit.

use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use flui_platform::assets::{AssetBundle, AssetKey, AssetLoadError, AssetSource, DirectoryAssets};
use flui_platform::testing::MemoryAssets;

/// Polls `future` to its end on this thread: a source needs no runtime.
fn block_on<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    let mut ctx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut ctx) {
            return value;
        }
    }
}

fn key(key: &str) -> AssetKey {
    AssetKey::try_new(key).expect("BUG: the test names a valid key")
}

/// The same answers from every source: the bytes of a key it holds, under
/// any limit at least their length; `NotFound` for a key it does not;
/// `TooLarge` for one over the limit; `NotUtf8` from `load_string` for bytes
/// that are not text. The directory reader adds `NotFound` for a key whose
/// path crosses a file, and `NotAFile` for a directory.
///
/// Red-check: let `DirectoryAssets` answer a missing file with `Io`.
/// ```diff
/// src/assets/directory.rs
/// -        ReadError::NotFound => AssetLoadError::NotFound { key },
/// +        ReadError::NotFound => AssetLoadError::Io { key, source: std::io::ErrorKind::NotFound.into() },
/// ```
/// Red-check: compare the length with the limit with `>=`.
/// ```diff
/// src/file.rs
/// -    if length > limit {
/// +    if length >= limit {
/// ```
#[test]
fn every_asset_source_keeps_the_bundle_contract() {
    let root = std::env::temp_dir().join(format!("flui-assets-contract-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("assets/images")).expect("BUG: the temp dir is writable");
    std::fs::write(root.join("assets/images/logo.png"), b"logo bytes").expect("BUG: writable");
    std::fs::write(root.join("assets/notes.txt"), [0xff, 0xfe]).expect("BUG: writable");

    let memory = MemoryAssets::new()
        .asset(key("assets/images/logo.png"), b"logo bytes".as_slice())
        .asset(key("assets/notes.txt"), [0xff_u8, 0xfe].as_slice());
    let sources: [(&str, Arc<dyn AssetSource>); 2] = [
        ("directory", Arc::new(DirectoryAssets::new(&root))),
        ("memory", Arc::new(memory)),
    ];

    for (name, source) in sources {
        let bundle = AssetBundle::new(source);
        let logo = key("assets/images/logo.png");
        assert_eq!(
            block_on(bundle.load(&logo, 10)).expect("a held key under its length reads"),
            b"logo bytes",
            "{name}"
        );
        assert_eq!(
            block_on(bundle.load_string(&logo, 1024)).expect("UTF-8 reads as text"),
            "logo bytes",
            "{name}"
        );
        assert!(
            matches!(
                block_on(bundle.load(&logo, 9)),
                Err(AssetLoadError::TooLarge { limit: 9, .. })
            ),
            "{name}: one byte over the limit"
        );
        let missing = key("assets/images/missing.png");
        let Err(error) = block_on(bundle.load(&missing, 1024)) else {
            panic!("{name}: a missing key has no bytes");
        };
        assert!(
            matches!(error, AssetLoadError::NotFound { .. }),
            "{name}: {error:?}"
        );
        assert_eq!(error.key(), &missing);
        assert!(
            matches!(
                block_on(bundle.load_string(&key("assets/notes.txt"), 1024)),
                Err(AssetLoadError::NotUtf8 { .. })
            ),
            "{name}"
        );
        assert!(
            matches!(
                block_on(bundle.load(&key("assets/images/logo.png/inner"), 1024)),
                Err(AssetLoadError::NotFound { .. })
            ),
            "{name}: a path through a file holds nothing"
        );
    }

    let directory = AssetBundle::new(Arc::new(DirectoryAssets::new(&root)));
    assert!(matches!(
        block_on(directory.load(&key("assets/images"), 1024)),
        Err(AssetLoadError::NotAFile { .. })
    ));
    let _ = std::fs::remove_dir_all(&root);
}

/// Clones of a bundle share its authority, two sources never do, and a
/// dropped source's authority matches no later one.
///
/// Red-check: compare authorities by `Weak::upgrade`.
/// ```diff
/// src/assets/mod.rs
/// -        std::ptr::addr_eq(self.0.as_ptr(), other.0.as_ptr())
/// +        self.0.upgrade().map(|s| Arc::as_ptr(&s).cast::<()>()) == other.0.upgrade().map(|s| Arc::as_ptr(&s).cast::<()>())
/// ```
/// Red-check: derive an authority from a clone's own allocation.
/// ```diff
/// src/assets/mod.rs
/// -        AssetAuthority(Arc::downgrade(&self.source))
/// +        struct Own(Arc<dyn AssetSource>);
/// +        impl AssetSource for Own {
/// +            fn load(&self, key: &AssetKey, limit: u64) -> AssetFuture<Vec<u8>> {
/// +                self.0.load(key, limit)
/// +            }
/// +        }
/// +        let own: Arc<dyn AssetSource> = Arc::new(Own(Arc::clone(&self.source)));
/// +        AssetAuthority(Arc::downgrade(&own))
/// ```
#[test]
fn a_bundles_authority_is_its_source() {
    let bundle = AssetBundle::new(Arc::new(DirectoryAssets::new("root")));
    let clone = bundle.clone();
    assert_eq!(bundle.authority(), clone.authority());
    drop(clone);
    assert_ne!(
        bundle.authority(),
        AssetBundle::new(Arc::new(DirectoryAssets::new("root"))).authority()
    );
    let dead = bundle.authority();
    drop(bundle);
    assert_eq!(dead, dead.clone(), "a dead authority is still itself");
    let other = AssetBundle::new(Arc::new(DirectoryAssets::new("root"))).authority();
    assert_ne!(dead, other, "two sources that are gone are still two");
    for _ in 0..1024 {
        assert_ne!(
            dead,
            AssetBundle::new(Arc::new(DirectoryAssets::new("root"))).authority()
        );
    }
}

/// A directory read refuses an asset over its limit from the file's length,
/// before it reads a byte; reads a large asset one chunk per poll, so its
/// lane gets turns between them; reads an empty one; and never opens a FIFO
/// for reading, which would hold the lane until a writer came.
///
/// Red-check: drop the length check before the chunk loop.
/// ```diff
/// src/file.rs
/// -    if length > limit {
/// -        return Err(ReadError::TooLarge { limit });
/// -    }
/// ```
/// Red-check: read the file whole in one poll.
/// ```diff
/// src/file.rs
/// -        yield_now().await;
/// ```
/// Red-check: open without `O_NONBLOCK`.
/// ```diff
/// src/file.rs
/// -        options.custom_flags(libc::O_NONBLOCK);
/// ```
#[test]
fn a_directory_read_checks_before_it_reads() {
    let root = std::env::temp_dir().join(format!("flui-assets-read-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("BUG: the temp dir is writable");
    let large = vec![7_u8; 200 * 1024];
    std::fs::write(root.join("large.bin"), &large).expect("BUG: writable");
    std::fs::write(root.join("empty.bin"), b"").expect("BUG: writable");
    let bundle = AssetBundle::new(Arc::new(DirectoryAssets::new(&root)));

    let mut over = bundle.load(&key("large.bin"), 100 * 1024);
    let mut ctx = Context::from_waker(Waker::noop());
    assert!(
        matches!(
            over.as_mut().poll(&mut ctx),
            Poll::Ready(Err(AssetLoadError::TooLarge { .. }))
        ),
        "the length refuses it at the first poll, before any chunk"
    );

    let mut whole = bundle.load(&key("large.bin"), u64::MAX);
    let mut polls = 0_usize;
    let bytes = loop {
        polls += 1;
        if let Poll::Ready(answer) = whole.as_mut().poll(&mut ctx) {
            break answer.expect("a file under the limit reads");
        }
    };
    assert_eq!(bytes, large);
    assert!(
        polls >= 4,
        "200 KiB in 64 KiB chunks yields between them: {polls} polls"
    );

    assert_eq!(
        block_on(bundle.load(&key("empty.bin"), 0)).expect("an empty file is under any limit"),
        Vec::<u8>::new()
    );

    #[cfg(unix)]
    {
        let made = std::process::Command::new("mkfifo")
            .arg(root.join("pipe"))
            .status()
            .expect("BUG: a Unix test host has mkfifo");
        assert!(made.success());
        // On its own thread: an open that waits for a writer fails the test
        // rather than hanging it.
        let (answer, answered) = std::sync::mpsc::channel();
        let reader = bundle.clone();
        std::thread::spawn(move || {
            let _ = answer.send(block_on(reader.load(&key("pipe"), 1024)));
        });
        let refused = answered
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("a FIFO is refused without waiting for a writer");
        assert!(
            matches!(refused, Err(AssetLoadError::NotAFile { .. })),
            "a FIFO is not a regular file: {refused:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// `read_bounded`, the reader `DirectoryAssets` and the image cache share,
/// keeps each refusal apart: a missing file or directory on the path, any
/// other failure of the open, and a file that grows past the limit after
/// its length was read.
///
/// Red-check: map every open failure to `NotFound`.
/// ```diff
/// src/file.rs
/// -    if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) {
/// +    if true {
/// ```
/// Red-check: drop the limit check on each chunk (procfs reports a length of
/// 0 and reads more).
/// ```diff
/// src/file.rs
/// -        if total > limit {
/// -            return Err(ReadError::TooLarge { limit });
/// -        }
/// ```
#[test]
fn a_file_read_keeps_each_refusal_apart() {
    use flui_platform::file::{ReadError, read_bounded};

    let root = std::env::temp_dir().join(format!("flui-file-read-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("BUG: the temp dir is writable");
    std::fs::write(root.join("small.bin"), [1_u8, 2, 3]).expect("BUG: writable");

    assert_eq!(
        block_on(read_bounded(root.join("small.bin"), 3)).expect("a file at the limit reads"),
        vec![1, 2, 3]
    );
    let missing = block_on(read_bounded(root.join("no-dir").join("a.png"), 3));
    assert!(
        matches!(missing, Err(ReadError::NotFound)),
        "got {missing:?}"
    );
    #[cfg(unix)]
    {
        // A name longer than any file system allows fails the open with an error
        // other than a missing file.
        let too_long = block_on(read_bounded(root.join("n".repeat(4096)), 3));
        assert!(
            matches!(too_long, Err(ReadError::Io(_))),
            "got {too_long:?}"
        );
    }
    let directory = block_on(read_bounded(&root, 3));
    assert!(
        matches!(directory, Err(ReadError::NotAFile)),
        "got {directory:?}"
    );

    #[cfg(target_os = "linux")]
    {
        let grown = block_on(read_bounded("/proc/self/status", 16));
        assert!(
            matches!(grown, Err(ReadError::TooLarge { limit: 16 })),
            "a file whose length reads 0 is held to the limit chunk by chunk, got {grown:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}
