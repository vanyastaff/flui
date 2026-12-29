//! `ImageSource::memory` and `ImageSource::file`: images an application
//! holds as bytes or names by a local path, kept and shared by the cache
//! like an asset.

use std::sync::Arc;

use flui_assets::{EncodedImage, ImageCache, ImageLoadErrorKind, ImageSource, LoadServices};
use flui_painting::paint::{DecodedImage, ImageRequest};

use crate::lanes::{ThreadLanes, block_on};

fn fixture_path() -> &'static str {
    concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tiny.png")
}

fn fixture_bytes() -> Vec<u8> {
    std::fs::read(fixture_path()).expect("the fixture is read")
}

fn assert_fixture(image: &DecodedImage) {
    assert_eq!(
        (
            image.pixels.width(),
            image.pixels.height(),
            image.source_size
        ),
        (4, 2, (4, 2)),
        "the fixture's 4x2"
    );
}

/// Equal bytes in two allocations are one image: the second source finds
/// the first one's decode kept, and bytes that differ do not.
///
/// Red-check: compare `EncodedImage` by allocation only (the copy misses).
/// ```diff
/// src/image_cache/encoded.rs
///          Arc::ptr_eq(&self.bytes, &other.bytes)
/// -            || (self.hash == other.hash
/// +            || (false && self.hash == other.hash
/// ```
fn equal_bytes_in_two_allocations_share_one_decode() {
    let cache = ImageCache::default();
    let first = ImageSource::memory(EncodedImage::new(fixture_bytes()));
    let copy = ImageSource::memory(EncodedImage::new(fixture_bytes()));
    assert!(
        cache.get(&copy, &ImageRequest::full()).is_none(),
        "nothing is kept before a load"
    );

    let loaded = block_on(cache.load(
        &first,
        &ImageRequest::full(),
        &ThreadLanes::new().services(),
    ));
    assert_fixture(&loaded.expect("the bytes decode"));
    assert_fixture(
        &cache
            .get(&copy, &ImageRequest::full())
            .expect("the copy finds the kept image"),
    );

    let mut other = fixture_bytes();
    let last = other.len() - 1;
    other[last] ^= 0xff;
    assert!(
        cache
            .get(
                &ImageSource::memory(EncodedImage::new(other)),
                &ImageRequest::full()
            )
            .is_none(),
        "other bytes are another image"
    );
}

/// Bytes that do not decode fail with `Decode`, and nothing is kept.
fn bytes_that_do_not_decode_fail_with_decode() {
    let cache = ImageCache::default();
    let source = ImageSource::memory(EncodedImage::new(&b"not an image"[..]));
    let failed = block_on(cache.load(&source, &ImageRequest::full(), &LoadServices::new()));
    assert!(
        matches!(&failed, Err(error) if matches!(error.kind(), ImageLoadErrorKind::Decode(_))),
        "got {failed:?}"
    );
    assert!(
        cache.get(&source, &ImageRequest::full()).is_none(),
        "a failure is never kept"
    );
}

/// A file is read and decoded, and kept under its path.
fn a_file_loads_and_is_kept_under_its_path() {
    let cache = ImageCache::default();
    let source = ImageSource::file(std::path::Path::new(fixture_path()));
    assert_eq!(source.path(), Some(std::path::Path::new(fixture_path())));
    let loaded = block_on(cache.load(
        &source,
        &ImageRequest::full(),
        &ThreadLanes::new().services(),
    ));
    assert_fixture(&loaded.expect("the file decodes"));
    let again = ImageSource::file(Arc::<std::path::Path>::from(std::path::Path::new(
        fixture_path(),
    )));
    assert_fixture(
        &cache
            .get(&again, &ImageRequest::full())
            .expect("an equal path finds the image"),
    );
}

/// Each refusal of the file reader keeps its kind: a missing file, a path
/// that is not a regular file, a file over the encoded-image cap.
fn a_file_the_reader_refuses_keeps_its_kind() {
    let directory = std::env::temp_dir().join(format!(
        "flui-assets-local-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("test clock is after the epoch")
            .as_nanos()
    ));
    std::fs::create_dir(&directory).expect("test directory is created");
    let huge = directory.join("huge.png");
    std::fs::File::create(&huge)
        .and_then(|file| file.set_len(256 * 1024 * 1024 + 1))
        .expect("oversized test file is created");

    let cache = ImageCache::default();
    let kind = |path: &std::path::Path| {
        block_on(cache.load(
            &ImageSource::file(path),
            &ImageRequest::full(),
            &LoadServices::new(),
        ))
        .expect_err("the reader refuses")
        .kind()
        .clone()
    };
    let missing = kind(&directory.join("missing.png"));
    let not_a_file = kind(&directory);
    let too_large = kind(&huge);
    let _ = std::fs::remove_dir_all(&directory);

    assert!(
        matches!(missing, ImageLoadErrorKind::NotFound),
        "got {missing:?}"
    );
    assert!(
        matches!(not_a_file, ImageLoadErrorKind::NotAFile),
        "got {not_a_file:?}"
    );
    assert!(
        matches!(too_large, ImageLoadErrorKind::TooLarge { limit } if limit == 256 * 1024 * 1024),
        "got {too_large:?}"
    );
}

/// Each source answers only its own accessor, and names itself by its path
/// or by the length of its bytes.
fn a_local_source_names_itself() {
    let file = ImageSource::file(std::path::Path::new(fixture_path()));
    let memory = ImageSource::memory(EncodedImage::new(vec![0_u8; 5]));
    assert_eq!(file.to_string(), fixture_path());
    assert_eq!(memory.to_string(), "5 encoded bytes");
    assert_eq!((file.asset_key(), file.url()), (None, None));
    assert_eq!(memory.path(), None);
    let key = flui_platform::assets::AssetKey::try_new("a.png").expect("a valid key");
    let bundle = flui_platform::assets::AssetBundle::new(Arc::new(
        flui_platform::testing::MemoryAssets::new(),
    ));
    let asset = ImageSource::asset(key.clone(), &bundle);
    assert_eq!(asset.asset_key(), Some(&key));
    assert_eq!((asset.url(), asset.path()), (None, None));
}

/// A kept image in memory is charged its pixels and the encoded bytes its
/// key keeps alive: a budget one byte short of both keeps nothing.
///
/// Red-check: charge only the pixels (`charged` without the held bytes).
/// ```diff
/// src/image_cache/loads.rs
/// -        SourceKey::Memory(encoded) => encoded.bytes().len(),
/// +        SourceKey::Memory(_) => 0,
/// ```
fn an_image_in_memory_is_charged_its_encoded_bytes() {
    let bytes = fixture_bytes();
    let charge = 4 * 2 * 4 + bytes.len();
    for (budget, kept) in [(charge, true), (charge - 1, false)] {
        let cache = ImageCache::new(flui_assets::ImageCacheConfig::default().budget(budget));
        let source = ImageSource::memory(EncodedImage::new(bytes.clone()));
        assert_fixture(
            &block_on(cache.load(&source, &ImageRequest::full(), &LoadServices::new()))
                .expect("decodes"),
        );
        assert_eq!(
            cache.get(&source, &ImageRequest::full()).is_some(),
            kept,
            "budget {budget} of {charge}"
        );
    }
}

/// A kept gain-mapped image is charged its map's samples beside its base's
/// pixels: a budget one byte short of base, map and encoded bytes keeps nothing.
fn a_gain_mapped_image_is_charged_its_map() {
    use flui_painting::paint::{
        GainMapChannels, GainMapMetadata, GainMapPixels, Image, ImageRange,
    };
    use flui_painting::styling::Color;
    use flui_painting::testing::{GainMapForm, gain_mapped_jpeg};

    let base = Image::solid_color(8, 8, Color::rgba(100, 120, 140, 255));
    let map = GainMapPixels::try_new(8, 8, GainMapChannels::Three, vec![200; 8 * 8 * 4])
        .expect("a sample a pixel");
    let bytes = gain_mapped_jpeg(
        &base,
        &map,
        &GainMapMetadata::new(0.0, 2.0),
        GainMapForm::Iso21496,
    );
    let charge = 8 * 8 * 4 + 8 * 8 * 4 + bytes.len();
    for (budget, kept) in [(charge, true), (charge - 1, false)] {
        let cache = ImageCache::new(flui_assets::ImageCacheConfig::default().budget(budget));
        let source = ImageSource::memory(EncodedImage::new(bytes.clone()));
        let loaded = block_on(cache.load(&source, &ImageRequest::full(), &LoadServices::new()))
            .expect("decodes");
        assert!(
            matches!(loaded.pixels.range(), ImageRange::GainMapped(_)),
            "the map is kept"
        );
        assert_eq!(
            cache.get(&source, &ImageRequest::full()).is_some(),
            kept,
            "budget {budget} of {charge}"
        );
    }
}

/// Images in memory and in local files load through the cache and are
/// shared by every equal source.
#[test]
fn local_sources_load_through_the_cache() {
    crate::cases::run_cases(&[
        (
            "equal bytes share one decode",
            equal_bytes_in_two_allocations_share_one_decode,
        ),
        (
            "bytes that do not decode",
            bytes_that_do_not_decode_fail_with_decode,
        ),
        ("a file", a_file_loads_and_is_kept_under_its_path),
        ("a source names itself", a_local_source_names_itself),
        (
            "memory is charged its encoded bytes",
            an_image_in_memory_is_charged_its_encoded_bytes,
        ),
        (
            "a gain-mapped image is charged its map",
            a_gain_mapped_image_is_charged_its_map,
        ),
        ("refused files", a_file_the_reader_refuses_keeps_its_kind),
    ]);
}
