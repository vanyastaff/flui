//! A `KTX 2.0` asset loads through the cache like any encoded image (ADR-0431): read on the IO
//! lane, parsed on the compute lane, kept at its own size as its blocks for the GPU and no
//! pixels (ADR-0474); with the `ktx2-software-decode` feature its `BC7`, `ETC2` and `ASTC 4x4`
//! levels decode on the CPU when a reader asks.

use std::sync::Arc;
use std::task::Poll;

use flui_assets::{ImageCache, ImageCacheConfig, ImageSource};
use flui_painting::paint::{ImageContent, ImageRequest, Ktx2Format, Ktx2Image};
use flui_platform::assets::{AssetBundle, AssetFuture, AssetKey, AssetSource};

use crate::image_load::poll;
use crate::lanes::QueuedLanes;

/// An asset source answering each key with the container its name holds.
struct Containers;

impl AssetSource for Containers {
    fn load(&self, key: &AssetKey, _limit: u64) -> AssetFuture<Vec<u8>> {
        let (format, block) = match key.as_str() {
            "bc7.ktx2" => (Ktx2Format::Bc7RgbaSrgb, bc7_red_block()),
            "etc2.ktx2" => (Ktx2Format::Etc2Rgba8Unorm, etc2_red_block()),
            _ => (Ktx2Format::Astc4x4RgbaUnorm, astc_red_block()),
        };
        let bytes = Ktx2Image::encode(format, 4, 4, &[block]).expect("a block-sized level encodes");
        Box::pin(std::future::ready(Ok(bytes)))
    }
}

/// A `BC7` mode 6 block whose texels decode `(255, 1, 1, 255)`.
fn bc7_red_block() -> Vec<u8> {
    let bits: u128 =
        (1 << 6) | (127 << 7) | (127 << 14) | (127 << 49) | (127 << 56) | (1 << 63) | (1 << 64);
    bits.to_le_bytes().to_vec()
}

/// An `ETC2` RGBA8 block whose texels decode `(253, 0, 0, 255)`.
fn etc2_red_block() -> Vec<u8> {
    vec![
        255, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00,
    ]
}

/// An `ASTC` void-extent block whose texels decode `(255, 0, 0, 255)`.
fn astc_red_block() -> Vec<u8> {
    let mut block = vec![0xFC, 0xFD, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
    for channel in [0xFFFF_u16, 0, 0, 0xFFFF] {
        block.extend_from_slice(&channel.to_le_bytes());
    }
    block
}

#[test]
fn ktx2_assets_decode_on_the_lanes_at_their_own_size() {
    let bundle = AssetBundle::new(Arc::new(Containers) as Arc<dyn AssetSource>);
    let cache = ImageCache::new(ImageCacheConfig::default());
    let lanes = QueuedLanes::new();
    let cases = [
        ("bc7.ktx2", Ktx2Format::Bc7RgbaSrgb, [255, 1, 1, 255]),
        ("etc2.ktx2", Ktx2Format::Etc2Rgba8Unorm, [253, 0, 0, 255]),
        ("astc.ktx2", Ktx2Format::Astc4x4RgbaUnorm, [255, 0, 0, 255]),
    ];
    for (name, format, texel) in cases {
        let key = AssetKey::try_new(name).expect("the test's asset key is valid");
        let source = ImageSource::asset(key, &bundle);
        // A request smaller than the source: blocks keep the source's size.
        let request = ImageRequest::new(|_source| (1, 1));
        let mut load = cache.load(&source, &request, &lanes.services());
        lanes.run_until_idle();
        let Poll::Ready(answer) = poll(&mut load) else {
            panic!("{name}: the load has not answered");
        };
        let decoded = answer.expect("a KTX2 asset decodes");
        assert_eq!(decoded.source_size, (4, 4), "{name}");
        assert_eq!(
            (decoded.pixels.width(), decoded.pixels.height()),
            (4, 4),
            "{name}"
        );
        let ImageContent::Ktx2(ktx2) = decoded.pixels.content() else {
            panic!("{name}: the image holds its blocks for the GPU, not pixels");
        };
        assert_eq!(ktx2.format(), format, "{name}");
        if cfg!(feature = "ktx2-software-decode") {
            assert_eq!(ktx2.decode_level_rgba8(0), Ok(texel.repeat(16)), "{name}");
        }
        assert!(
            cache.get(&source, &ImageRequest::full()).is_some(),
            "{name}: the entry covers the whole source"
        );
    }
}
