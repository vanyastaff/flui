# flui-assets

The decoded-image cache of [FLUI](https://github.com/vanyastaff/flui). `flui-widgets` resolves
`Image::asset`, `Image::network`, `Image::memory` and `Image::file` through the one each UI
runtime keeps (`ImageCacheCapability`); an application reaches it through those widgets.

An `ImageCache` keeps one decoded entry per source within a byte budget, at the largest size the
requests for it asked for (`flui_painting::paint::ImageRequest`), and shares one load among every request for the same
source. It reads an application's asset through the host's asset bundle on the IO lane of the
caller's lanes and decodes it on their compute lane, fetches network images with the host's HTTP
client, reads a file with a size limit and keys bytes held in memory by their content. It starts
no runtime or thread of its own.

```rust
use std::sync::Arc;

use flui_assets::{ImageCache, ImageCacheConfig, ImageSource, LoadServices};
use flui_painting::paint::ImageRequest;
use flui_platform::assets::{AssetBundle, AssetKey, DirectoryAssets};

let cache = ImageCache::new(ImageCacheConfig::default().budget(64 * 1024 * 1024));
let bundle = AssetBundle::new(Arc::new(DirectoryAssets::new("flui_assets")));
let logo = ImageSource::asset(AssetKey::try_new("assets/logo.png").expect("a key"), &bundle);
// Keep a quarter of the source on each axis.
let thumbnail = ImageRequest::new(|(width, height)| (width / 4, height / 4));
assert!(cache.get(&logo, &thumbnail).is_none());
let load = cache.load(&logo, &thumbnail, &LoadServices::new());
drop(load); // the last waiter left: the load is cancelled
```

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) states how entries grow and how loads are shared,
cancelled, bounded and scheduled, and the tests that pin each rule.

## License

MIT OR Apache-2.0
