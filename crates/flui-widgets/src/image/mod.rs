//! Image widget and image-provider abstraction.
//!
//! The [`Image`] widget is the entry point for rendering bitmap images.
//! An [`ImageProvider`] describes how to obtain the pixel data: supply an
//! already-decoded handle via [`Image::from_image`], or, with the `images`
//! feature, decode bytes via `Image::memory`, read a file via `Image::file`,
//! or load an asset or a URL via `Image::asset`/`Image::network`.
//!
//! The `images` feature exposes `MemoryImage`, `FileImage`, `AssetImage` and
//! `NetworkImage`, which load through the image cache each UI runtime keeps
//! (`flui-assets`, ADR-0387). The feature is off by default so a build without
//! images does not pull in `flui-assets` or a decoder. (Not doc-linked above:
//! these items only exist when their feature is enabled, and this module's
//! own doc is built unconditionally.)

mod cache_key;
mod display_size;
mod image;
mod provider;
mod texture;

#[cfg(feature = "images")]
mod asset_image;
#[cfg(feature = "images")]
mod local_image;
#[cfg(feature = "images")]
mod network_image;
mod resolve;

pub use cache_key::ImageCacheKey;
pub use image::Image;
pub use image::ImageState;
pub use provider::{
    DecodeJob, DirectImageProvider, ImageProvider, ImageProviderError, ImageServices,
};
pub use texture::Texture;

#[cfg(feature = "images")]
pub use asset_image::AssetImage;
#[cfg(feature = "images")]
pub use local_image::{FileImage, MemoryImage};
#[cfg(feature = "images")]
pub use network_image::NetworkImage;
