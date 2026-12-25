//! Khronos `KTX 2.0` GPU texture container parser, mip-pyramid carrier, and
//! software block-decompression fallback (`BC1`, `BC3`, `BC5`, and `BC7`, `ETC2` and `ASTC 4x4`
//! with the `ktx2-software-decode` feature).
//!
//! Validates untrusted `KTX2` headers, level indices, and `ZLIB` supercompressed
//! payloads before allocating, exposing raw compressed blocks for zero-copy GPU
//! upload where the adapter advertises `TEXTURE_COMPRESSION_BC`, `ETC2`, or
//! `ASTC`, alongside an `RGBA8` software fallback for adapters without hardware
//! block compression.

use std::sync::Arc;

mod astc;
mod opacity;

/// Khronos `KTX 2.0` 12-byte file identifier (`«KTX 20»\r\n\x1A\n`).
pub const KTX2_MAGIC: [u8; 12] = [
    0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
];

/// Maximum texture dimension admitted from a `KTX2` container.
pub const MAX_KTX2_DIMENSION: u32 = 8192;

/// Maximum uncompressed mip payload bytes admitted across a `KTX2` container (256 MiB).
pub const MAX_KTX2_UNCOMPRESSED_BYTES: usize = 256 * 1024 * 1024;

// Vulkan VkFormat constants carried in KTX2 headers.
const VK_FORMAT_R8G8B8A8_UNORM: u32 = 37;
const VK_FORMAT_R8G8B8A8_SRGB: u32 = 43;
const VK_FORMAT_BC1_RGB_UNORM_BLOCK: u32 = 131;
const VK_FORMAT_BC1_RGB_SRGB_BLOCK: u32 = 132;
const VK_FORMAT_BC1_RGBA_UNORM_BLOCK: u32 = 133;
const VK_FORMAT_BC1_RGBA_SRGB_BLOCK: u32 = 134;
const VK_FORMAT_BC3_UNORM_BLOCK: u32 = 137;
const VK_FORMAT_BC3_SRGB_BLOCK: u32 = 138;
const VK_FORMAT_BC5_UNORM_BLOCK: u32 = 141;
const VK_FORMAT_BC7_UNORM_BLOCK: u32 = 145;
const VK_FORMAT_BC7_SRGB_BLOCK: u32 = 146;
const VK_FORMAT_ETC2_R8G8B8A8_UNORM_BLOCK: u32 = 151;
const VK_FORMAT_ETC2_R8G8B8A8_SRGB_BLOCK: u32 = 152;
const VK_FORMAT_ASTC_4X4_UNORM_BLOCK: u32 = 157;
const VK_FORMAT_ASTC_4X4_SRGB_BLOCK: u32 = 158;

/// GPU texture format carried inside a [`Ktx2Image`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Ktx2Format {
    /// Uncompressed 8-bit linear RGBA (`4` bytes per texel).
    Rgba8Unorm,
    /// Uncompressed 8-bit sRGB RGBA (`4` bytes per texel).
    Rgba8Srgb,
    /// Block-compressed linear `BC1` / `DXT1` RGB with opaque alpha (`alpha = 1`, `8` bytes per `4x4` block).
    Bc1RgbUnorm,
    /// Block-compressed sRGB `BC1` / `DXT1` RGB with opaque alpha (`alpha = 1`, `8` bytes per `4x4` block).
    Bc1RgbSrgb,
    /// Block-compressed linear `BC1` / `DXT1` RGBA with 1-bit punch-through alpha (`8` bytes per `4x4` block).
    Bc1RgbaUnorm,
    /// Block-compressed sRGB `BC1` / `DXT1` (`8` bytes per `4x4` block).
    Bc1RgbaSrgb,
    /// Block-compressed linear `BC3` / `DXT5` (`16` bytes per `4x4` block).
    Bc3RgbaUnorm,
    /// Block-compressed sRGB `BC3` / `DXT5` (`16` bytes per `4x4` block).
    Bc3RgbaSrgb,
    /// Block-compressed `BC5` two-channel normal/data (`16` bytes per `4x4` block).
    Bc5RgUnorm,
    /// Block-compressed linear `BC7` high-quality RGBA (`16` bytes per `4x4` block).
    Bc7RgbaUnorm,
    /// Block-compressed sRGB `BC7` high-quality RGBA (`16` bytes per `4x4` block).
    Bc7RgbaSrgb,
    /// Block-compressed linear `ETC2` RGBA8 (`16` bytes per `4x4` block).
    Etc2Rgba8Unorm,
    /// Block-compressed sRGB `ETC2` RGBA8 (`16` bytes per `4x4` block).
    Etc2Rgba8Srgb,
    /// Block-compressed linear `ASTC 4x4` RGBA (`16` bytes per `4x4` block).
    Astc4x4RgbaUnorm,
    /// Block-compressed sRGB `ASTC 4x4` RGBA (`16` bytes per `4x4` block).
    Astc4x4RgbaSrgb,
}

impl Ktx2Format {
    /// Block dimensions `(block_width, block_height)` in texels.
    #[must_use]
    pub const fn block_dimensions(self) -> (u32, u32) {
        match self {
            Self::Rgba8Unorm | Self::Rgba8Srgb => (1, 1),
            Self::Bc1RgbUnorm
            | Self::Bc1RgbSrgb
            | Self::Bc1RgbaUnorm
            | Self::Bc1RgbaSrgb
            | Self::Bc3RgbaUnorm
            | Self::Bc3RgbaSrgb
            | Self::Bc5RgUnorm
            | Self::Bc7RgbaUnorm
            | Self::Bc7RgbaSrgb
            | Self::Etc2Rgba8Unorm
            | Self::Etc2Rgba8Srgb
            | Self::Astc4x4RgbaUnorm
            | Self::Astc4x4RgbaSrgb => (4, 4),
        }
    }

    /// Byte size of one block (`4` for `Rgba8*`, `8` or `16` for `4x4` blocks).
    #[must_use]
    pub const fn block_bytes(self) -> u32 {
        match self {
            Self::Rgba8Unorm | Self::Rgba8Srgb => 4,
            Self::Bc1RgbUnorm | Self::Bc1RgbSrgb | Self::Bc1RgbaUnorm | Self::Bc1RgbaSrgb => 8,
            Self::Bc3RgbaUnorm
            | Self::Bc3RgbaSrgb
            | Self::Bc5RgUnorm
            | Self::Bc7RgbaUnorm
            | Self::Bc7RgbaSrgb
            | Self::Etc2Rgba8Unorm
            | Self::Etc2Rgba8Srgb
            | Self::Astc4x4RgbaUnorm
            | Self::Astc4x4RgbaSrgb => 16,
        }
    }

    /// Whether this format carries an sRGB transfer function.
    #[must_use]
    pub const fn is_srgb(self) -> bool {
        matches!(
            self,
            Self::Rgba8Srgb
                | Self::Bc1RgbSrgb
                | Self::Bc1RgbaSrgb
                | Self::Bc3RgbaSrgb
                | Self::Bc7RgbaSrgb
                | Self::Etc2Rgba8Srgb
                | Self::Astc4x4RgbaSrgb
        )
    }

    /// Whether [`Ktx2Image::decode_level_rgba8`] can software-decode this format on CPU: every
    /// format with the `ktx2-software-decode` feature, all but `BC7`, `ETC2` and `ASTC 4x4`
    /// without it.
    #[must_use]
    pub const fn supports_cpu_decode(self) -> bool {
        match self {
            Self::Bc7RgbaUnorm
            | Self::Bc7RgbaSrgb
            | Self::Etc2Rgba8Unorm
            | Self::Etc2Rgba8Srgb
            | Self::Astc4x4RgbaUnorm
            | Self::Astc4x4RgbaSrgb => cfg!(feature = "ktx2-software-decode"),
            Self::Rgba8Unorm
            | Self::Rgba8Srgb
            | Self::Bc1RgbUnorm
            | Self::Bc1RgbSrgb
            | Self::Bc1RgbaUnorm
            | Self::Bc1RgbaSrgb
            | Self::Bc3RgbaUnorm
            | Self::Bc3RgbaSrgb
            | Self::Bc5RgUnorm => true,
        }
    }

    /// Expected byte length of a single 2D mip level of `(width, height)` texels.
    #[must_use]
    pub fn expected_level_bytes(self, width: u32, height: u32) -> Option<usize> {
        if width == 0 || height == 0 {
            return None;
        }
        let (bw, bh) = self.block_dimensions();
        let blocks_x = usize::try_from(width.div_ceil(bw)).ok()?;
        let blocks_y = usize::try_from(height.div_ceil(bh)).ok()?;
        blocks_x
            .checked_mul(blocks_y)?
            .checked_mul(self.block_bytes() as usize)
    }

    /// Vulkan `VkFormat` code written into KTX2 headers.
    #[must_use]
    pub const fn vk_format(self) -> u32 {
        match self {
            Self::Rgba8Unorm => VK_FORMAT_R8G8B8A8_UNORM,
            Self::Rgba8Srgb => VK_FORMAT_R8G8B8A8_SRGB,
            Self::Bc1RgbUnorm => VK_FORMAT_BC1_RGB_UNORM_BLOCK,
            Self::Bc1RgbSrgb => VK_FORMAT_BC1_RGB_SRGB_BLOCK,
            Self::Bc1RgbaUnorm => VK_FORMAT_BC1_RGBA_UNORM_BLOCK,
            Self::Bc1RgbaSrgb => VK_FORMAT_BC1_RGBA_SRGB_BLOCK,
            Self::Bc3RgbaUnorm => VK_FORMAT_BC3_UNORM_BLOCK,
            Self::Bc3RgbaSrgb => VK_FORMAT_BC3_SRGB_BLOCK,
            Self::Bc5RgUnorm => VK_FORMAT_BC5_UNORM_BLOCK,
            Self::Bc7RgbaUnorm => VK_FORMAT_BC7_UNORM_BLOCK,
            Self::Bc7RgbaSrgb => VK_FORMAT_BC7_SRGB_BLOCK,
            Self::Etc2Rgba8Unorm => VK_FORMAT_ETC2_R8G8B8A8_UNORM_BLOCK,
            Self::Etc2Rgba8Srgb => VK_FORMAT_ETC2_R8G8B8A8_SRGB_BLOCK,
            Self::Astc4x4RgbaUnorm => VK_FORMAT_ASTC_4X4_UNORM_BLOCK,
            Self::Astc4x4RgbaSrgb => VK_FORMAT_ASTC_4X4_SRGB_BLOCK,
        }
    }

    const fn from_vk_format(vk: u32) -> Option<Self> {
        match vk {
            VK_FORMAT_R8G8B8A8_UNORM => Some(Self::Rgba8Unorm),
            VK_FORMAT_R8G8B8A8_SRGB => Some(Self::Rgba8Srgb),
            VK_FORMAT_BC1_RGB_UNORM_BLOCK => Some(Self::Bc1RgbUnorm),
            VK_FORMAT_BC1_RGBA_UNORM_BLOCK => Some(Self::Bc1RgbaUnorm),
            VK_FORMAT_BC1_RGB_SRGB_BLOCK => Some(Self::Bc1RgbSrgb),
            VK_FORMAT_BC1_RGBA_SRGB_BLOCK => Some(Self::Bc1RgbaSrgb),
            VK_FORMAT_BC3_UNORM_BLOCK => Some(Self::Bc3RgbaUnorm),
            VK_FORMAT_BC3_SRGB_BLOCK => Some(Self::Bc3RgbaSrgb),
            VK_FORMAT_BC5_UNORM_BLOCK => Some(Self::Bc5RgUnorm),
            VK_FORMAT_BC7_UNORM_BLOCK => Some(Self::Bc7RgbaUnorm),
            VK_FORMAT_BC7_SRGB_BLOCK => Some(Self::Bc7RgbaSrgb),
            VK_FORMAT_ETC2_R8G8B8A8_UNORM_BLOCK => Some(Self::Etc2Rgba8Unorm),
            VK_FORMAT_ETC2_R8G8B8A8_SRGB_BLOCK => Some(Self::Etc2Rgba8Srgb),
            VK_FORMAT_ASTC_4X4_UNORM_BLOCK => Some(Self::Astc4x4RgbaUnorm),
            VK_FORMAT_ASTC_4X4_SRGB_BLOCK => Some(Self::Astc4x4RgbaSrgb),
            _ => None,
        }
    }
}

/// Why a `KTX 2.0` container was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Ktx2Error {
    /// Missing or truncated header or magic signature.
    #[error("invalid or truncated KTX2 header")]
    InvalidHeader,
    /// Unsupported Vulkan `VkFormat` identifier.
    #[error("unsupported KTX2 VkFormat {vk_format}")]
    UnsupportedFormat {
        /// Raw `vkFormat` field from the KTX2 header.
        vk_format: u32,
    },
    /// Unsupported supercompression scheme (`0` None and `3` ZLIB are supported).
    #[error("unsupported KTX2 supercompression scheme {scheme}")]
    UnsupportedSupercompression {
        /// Raw `supercompressionScheme` field from the KTX2 header.
        scheme: u32,
    },
    /// Dimensions, layer count, or total byte size exceed engine limits.
    #[error("KTX2 dimensions {width}x{height} or payload exceed bounds")]
    DimensionsOutOfBounds {
        /// Base mip width.
        width: u32,
        /// Base mip height.
        height: u32,
    },
    /// Level index points outside the container or mismatches block size.
    #[error("corrupt KTX2 mip level {level}")]
    CorruptLevel {
        /// Zero-based mip index.
        level: u32,
    },
}

/// Why [`Ktx2Image::decode_level_rgba8`] gave no pixels. The load error of an
/// encoded image is [`ImageDecodeError`](crate::paint::ImageDecodeError); this
/// one comes later, from a reader of blocks a load already accepted (ADR-0474).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Ktx2DecodeError {
    /// The format has no CPU decoder in this build: `BC7`, `ETC2` and
    /// `ASTC 4x4` decode only with the `ktx2-software-decode` feature
    /// ([`Ktx2Format::supports_cpu_decode`]).
    #[error("{format:?} has no CPU decoder in this build (`ktx2-software-decode`)")]
    NoDecoder {
        /// The image's format.
        format: Ktx2Format,
    },
    /// The decoder refused the level's blocks.
    #[error("KTX2 level {level} does not decode")]
    Blocks {
        /// Zero-based mip index.
        level: usize,
    },
    /// The image has no such level.
    #[error("KTX2 level {level} is past the image's {levels} levels")]
    NoLevel {
        /// The level asked for.
        level: usize,
        /// The levels the image carries.
        levels: usize,
    },
}

/// One validated 2D mip level inside a [`Ktx2Image`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ktx2MipLevel {
    width: u32,
    height: u32,
    bytes: Arc<[u8]>,
}

impl Ktx2MipLevel {
    /// Width of this mip level in texels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Height of this mip level in texels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Raw uncompressed block or texel bytes for this mip level.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Validated `KTX 2.0` 2D GPU texture with optional mipmap pyramid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ktx2Image {
    format: Ktx2Format,
    width: u32,
    height: u32,
    levels: Vec<Ktx2MipLevel>,
    is_opaque: bool,
}

impl Ktx2Image {
    /// Parses and validates a `KTX 2.0` byte buffer.
    ///
    /// # Errors
    /// Returns [`Ktx2Error`] if the magic, header, format, supercompression, or
    /// any mip level's byte range or block byte count is invalid.
    pub fn parse(bytes: &[u8]) -> Result<Self, Ktx2Error> {
        // KTX2 header is 80 bytes.
        if bytes.len() < 80 || bytes[..12] != KTX2_MAGIC {
            return Err(Ktx2Error::InvalidHeader);
        }
        let vk_format = read_u32_le(bytes, 12)?;
        let format = Ktx2Format::from_vk_format(vk_format)
            .ok_or(Ktx2Error::UnsupportedFormat { vk_format })?;
        let width = read_u32_le(bytes, 20)?;
        let height = read_u32_le(bytes, 24)?;
        let depth = read_u32_le(bytes, 28)?;
        let layer_count = read_u32_le(bytes, 32)?;
        let face_count = read_u32_le(bytes, 36)?;
        let raw_level_count = read_u32_le(bytes, 40)?;
        let supercompression = read_u32_le(bytes, 44)?;

        if width == 0
            || height == 0
            || width > MAX_KTX2_DIMENSION
            || height > MAX_KTX2_DIMENSION
            || depth > 1
            || layer_count > 1
            || face_count != 1
        {
            return Err(Ktx2Error::DimensionsOutOfBounds { width, height });
        }
        // Khronos KTX 2.0 §3.10: 0 = None, 1 = BasisLZ, 2 = Zstandard, 3 = ZLIB.
        if !matches!(supercompression, 0 | 3) {
            return Err(Ktx2Error::UnsupportedSupercompression {
                scheme: supercompression,
            });
        }

        let max_mips = width.max(height).ilog2() + 1;
        let level_count = raw_level_count.max(1);
        if level_count > max_mips {
            return Err(Ktx2Error::DimensionsOutOfBounds { width, height });
        }

        let level_index_end = 80usize
            .checked_add((level_count as usize) * 24)
            .ok_or(Ktx2Error::InvalidHeader)?;
        if bytes.len() < level_index_end {
            return Err(Ktx2Error::InvalidHeader);
        }

        let mut total_uncompressed = 0usize;
        let mut levels = Vec::with_capacity(level_count as usize);

        for level in 0..level_count {
            let entry_off = 80 + (level as usize) * 24;
            let byte_offset = usize::try_from(read_u64_le(bytes, entry_off)?)
                .map_err(|_| Ktx2Error::CorruptLevel { level })?;
            let byte_length = usize::try_from(read_u64_le(bytes, entry_off + 8)?)
                .map_err(|_| Ktx2Error::CorruptLevel { level })?;
            let uncompressed_len = usize::try_from(read_u64_le(bytes, entry_off + 16)?)
                .map_err(|_| Ktx2Error::CorruptLevel { level })?;

            let mip_w = (width >> level).max(1);
            let mip_h = (height >> level).max(1);
            let expected = format
                .expected_level_bytes(mip_w, mip_h)
                .ok_or(Ktx2Error::CorruptLevel { level })?;
            if uncompressed_len != expected {
                return Err(Ktx2Error::CorruptLevel { level });
            }
            total_uncompressed = total_uncompressed
                .checked_add(expected)
                .ok_or(Ktx2Error::DimensionsOutOfBounds { width, height })?;
            if total_uncompressed > MAX_KTX2_UNCOMPRESSED_BYTES {
                return Err(Ktx2Error::DimensionsOutOfBounds { width, height });
            }

            let slice_end = byte_offset
                .checked_add(byte_length)
                .ok_or(Ktx2Error::CorruptLevel { level })?;
            let raw_slice = bytes
                .get(byte_offset..slice_end)
                .ok_or(Ktx2Error::CorruptLevel { level })?;

            let level_bytes: Arc<[u8]> = if supercompression == 0 {
                if byte_length != expected {
                    return Err(Ktx2Error::CorruptLevel { level });
                }
                Arc::from(raw_slice)
            } else {
                let inflated = decompress_zlib_exact(raw_slice, expected)
                    .ok_or(Ktx2Error::CorruptLevel { level })?;
                Arc::from(inflated)
            };

            levels.push(Ktx2MipLevel {
                width: mip_w,
                height: mip_h,
                bytes: level_bytes,
            });
        }

        let is_opaque = levels
            .iter()
            .all(|level| opacity::is_opaque(format, &level.bytes));
        Ok(Self {
            format,
            width,
            height,
            levels,
            is_opaque,
        })
    }

    /// Serializes a validated `KTX 2.0` binary container from `format`, base
    /// `(width, height)` and raw mip-level payloads (ordered `mip 0 .. mip N-1`), copied once
    /// into the container.
    ///
    /// # Errors
    /// Returns [`Ktx2Error`] when dimensions or level byte lengths do not match `format`.
    pub fn encode<P: AsRef<[u8]>>(
        format: Ktx2Format,
        width: u32,
        height: u32,
        mip_payloads: &[P],
    ) -> Result<Vec<u8>, Ktx2Error> {
        if width == 0
            || height == 0
            || width > MAX_KTX2_DIMENSION
            || height > MAX_KTX2_DIMENSION
            || mip_payloads.is_empty()
        {
            return Err(Ktx2Error::DimensionsOutOfBounds { width, height });
        }
        let level_count =
            u32::try_from(mip_payloads.len()).map_err(|_| Ktx2Error::InvalidHeader)?;
        for (idx, payload) in mip_payloads.iter().enumerate() {
            let level = idx as u32;
            let mw = (width >> level).max(1);
            let mh = (height >> level).max(1);
            let expected = format
                .expected_level_bytes(mw, mh)
                .ok_or(Ktx2Error::CorruptLevel { level })?;
            if payload.as_ref().len() != expected {
                return Err(Ktx2Error::CorruptLevel { level });
            }
        }

        let header_and_index = 80 + mip_payloads.len() * 24;
        // KTX2 stores mip levels smallest-to-largest or largest-to-smallest as
        // indexed by `byteOffset`; align each level to 16 bytes.
        let mut index_entries = Vec::with_capacity(mip_payloads.len());
        let mut end = header_and_index;
        for payload in mip_payloads {
            let offset = end.next_multiple_of(16);
            let len = payload.as_ref().len();
            end = offset + len;
            index_entries.push((offset, len));
        }

        let mut out = Vec::with_capacity(end);
        out.extend_from_slice(&KTX2_MAGIC);
        out.extend_from_slice(&format.vk_format().to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes()); // typeSize = 1 for block/UNORM8
        out.extend_from_slice(&width.to_le_bytes());
        out.extend_from_slice(&height.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // pixelDepth = 0 (2D)
        out.extend_from_slice(&0u32.to_le_bytes()); // layerCount = 0 (non-array)
        out.extend_from_slice(&1u32.to_le_bytes()); // faceCount = 1
        out.extend_from_slice(&level_count.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // supercompressionScheme = 0 (None)
        // dfdByteOffset, dfdByteLength, kvdByteOffset, kvdByteLength (4 * u32) + sgd (2 * u64) = 32 zero bytes
        out.extend_from_slice(&[0u8; 32]);
        debug_assert_eq!(out.len(), 80);

        for &(offset, len) in &index_entries {
            let (offset, len) = (offset as u64, len as u64);
            out.extend_from_slice(&offset.to_le_bytes());
            // byteLength and uncompressedByteLength: no supercompression.
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&len.to_le_bytes());
        }
        for (payload, (offset, _)) in mip_payloads.iter().zip(index_entries) {
            out.resize(offset, 0);
            out.extend_from_slice(payload.as_ref());
        }
        Ok(out)
    }

    /// Encodes an RGBA8 image into `BC1` (`DXT1`) `4x4` blocks (`8` bytes/block)
    /// for testing and offline/runtime texture compression.
    ///
    /// Returns an empty `Vec` if `width == 0`, `height == 0`, or `rgba` is shorter
    /// than `width * height * 4`.
    #[must_use]
    pub fn compress_rgba8_to_bc1(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
        let w = width as usize;
        let h = height as usize;
        let Some(min_rgba) = w.checked_mul(h).and_then(|n| n.checked_mul(4)) else {
            return Vec::new();
        };
        if width == 0 || height == 0 || rgba.len() < min_rgba {
            return Vec::new();
        }
        let blocks_x = w.div_ceil(4);
        let blocks_y = h.div_ceil(4);
        let Some(out_cap) = blocks_x
            .checked_mul(blocks_y)
            .and_then(|n| n.checked_mul(8))
        else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(out_cap);

        for by in 0..blocks_y {
            for bx in 0..blocks_x {
                let mut block = [[0u8; 4]; 16];
                let mut min_rgb = [255u8; 3];
                let mut max_rgb = [0u8; 3];
                for py in 0..4usize {
                    for px in 0..4usize {
                        let sx = (bx * 4 + px).min(w - 1);
                        let sy = (by * 4 + py).min(h - 1);
                        let idx = (sy * w + sx) * 4;
                        let p = [rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]];
                        block[py * 4 + px] = p;
                        for c in 0..3 {
                            min_rgb[c] = min_rgb[c].min(p[c]);
                            max_rgb[c] = max_rgb[c].max(p[c]);
                        }
                    }
                }
                let mut c0 = pack_rgb565(max_rgb);
                let mut c1 = pack_rgb565(min_rgb);
                if c0 < c1 {
                    std::mem::swap(&mut c0, &mut c1);
                }
                if c0 == c1 && c0 < 0xFFFF {
                    c0 += 1;
                }
                let p0 = unpack_rgb565(c0);
                let p1 = unpack_rgb565(c1);
                let palette = [
                    p0,
                    p1,
                    [
                        ((2 * u16::from(p0[0]) + u16::from(p1[0]) + 1) / 3) as u8,
                        ((2 * u16::from(p0[1]) + u16::from(p1[1]) + 1) / 3) as u8,
                        ((2 * u16::from(p0[2]) + u16::from(p1[2]) + 1) / 3) as u8,
                    ],
                    [
                        ((u16::from(p0[0]) + 2 * u16::from(p1[0]) + 1) / 3) as u8,
                        ((u16::from(p0[1]) + 2 * u16::from(p1[1]) + 1) / 3) as u8,
                        ((u16::from(p0[2]) + 2 * u16::from(p1[2]) + 1) / 3) as u8,
                    ],
                ];
                let mut indices = 0u32;
                for (i, px) in block.iter().enumerate() {
                    let mut best = 0u32;
                    let mut best_err = u32::MAX;
                    for (cand_idx, cand) in palette.iter().enumerate() {
                        let dr = i32::from(px[0]) - i32::from(cand[0]);
                        let dg = i32::from(px[1]) - i32::from(cand[1]);
                        let db = i32::from(px[2]) - i32::from(cand[2]);
                        let err = (dr * dr + dg * dg + db * db) as u32;
                        if err < best_err {
                            best_err = err;
                            best = cand_idx as u32;
                        }
                    }
                    indices |= best << (i * 2);
                }
                out.extend_from_slice(&c0.to_le_bytes());
                out.extend_from_slice(&c1.to_le_bytes());
                out.extend_from_slice(&indices.to_le_bytes());
            }
        }
        out
    }

    /// Texture format of the mip levels.
    #[must_use]
    pub const fn format(&self) -> Ktx2Format {
        self.format
    }

    /// Base mip width in texels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// Base mip height in texels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// Mip levels ordered from level `0` (`width x height`) to smallest mip.
    #[must_use]
    pub fn levels(&self) -> &[Ktx2MipLevel] {
        &self.levels
    }

    /// Whether every texel of every level is opaque, as far as its blocks tell without being
    /// decoded: `true` is certain to eight bits, and `false` may stand for a block whose translucent colour no
    /// texel of the image shows. It is read once, as the image is parsed.
    #[must_use]
    pub const fn is_opaque(&self) -> bool {
        self.is_opaque
    }

    /// Decodes mip `level` into tightly packed straight `RGBA8` (`width * height * 4` bytes)
    /// when [`Ktx2Format::supports_cpu_decode`] is `true`. Each call decodes anew: the image
    /// keeps no decoded copy.
    ///
    /// # Errors
    ///
    /// [`Ktx2DecodeError::NoDecoder`] for `Bc7*`, `Etc2*` and `Astc4x4*` without the
    /// `ktx2-software-decode` feature, which leaves them to the GPU's block decompression;
    /// [`Ktx2DecodeError::Blocks`] for blocks the decoder refuses;
    /// [`Ktx2DecodeError::NoLevel`] for a `level` the image does not carry.
    pub fn decode_level_rgba8(&self, level: usize) -> Result<Vec<u8>, Ktx2DecodeError> {
        let mip = self.levels.get(level).ok_or(Ktx2DecodeError::NoLevel {
            level,
            levels: self.levels.len(),
        })?;
        let (w, h) = (mip.width, mip.height);
        let src = mip.bytes();
        match self.format {
            Ktx2Format::Rgba8Unorm | Ktx2Format::Rgba8Srgb => Ok(src.to_vec()),
            Ktx2Format::Bc1RgbUnorm | Ktx2Format::Bc1RgbSrgb => Ok(decode_bc1(w, h, src, true)),
            Ktx2Format::Bc1RgbaUnorm | Ktx2Format::Bc1RgbaSrgb => Ok(decode_bc1(w, h, src, false)),
            Ktx2Format::Bc3RgbaUnorm | Ktx2Format::Bc3RgbaSrgb => Ok(decode_bc3(w, h, src)),
            Ktx2Format::Bc5RgUnorm => Ok(decode_bc5(w, h, src)),
            #[cfg(feature = "ktx2-software-decode")]
            Ktx2Format::Bc7RgbaUnorm
            | Ktx2Format::Bc7RgbaSrgb
            | Ktx2Format::Etc2Rgba8Unorm
            | Ktx2Format::Etc2Rgba8Srgb
            | Ktx2Format::Astc4x4RgbaUnorm
            | Ktx2Format::Astc4x4RgbaSrgb => decode_with_texture2ddecoder(self.format, w, h, src)
                .ok_or(Ktx2DecodeError::Blocks { level }),
            #[cfg(not(feature = "ktx2-software-decode"))]
            Ktx2Format::Bc7RgbaUnorm
            | Ktx2Format::Bc7RgbaSrgb
            | Ktx2Format::Etc2Rgba8Unorm
            | Ktx2Format::Etc2Rgba8Srgb
            | Ktx2Format::Astc4x4RgbaUnorm
            | Ktx2Format::Astc4x4RgbaSrgb => Err(Ktx2DecodeError::NoDecoder {
                format: self.format,
            }),
        }
    }
}

/// `BC7`, `ETC2` RGBA8 or `ASTC 4x4` blocks of a `width` by `height` level decoded to straight
/// `RGBA8`; `None` for another format, or blocks the decoder refuses. The parser has checked the
/// blocks' byte length against the level's size, and `texture2ddecoder` 0.1.2 refuses nothing
/// else. A corrupt block decodes to some colour, and an `ASTC` one that breaks the format, on which the
/// decoder can panic, to magenta ([`astc::with_errors_shown`]).
#[cfg(feature = "ktx2-software-decode")]
fn decode_with_texture2ddecoder(
    format: Ktx2Format,
    width: u32,
    height: u32,
    blocks: &[u8],
) -> Option<Vec<u8>> {
    let width = usize::try_from(width).ok()?;
    let height = usize::try_from(height).ok()?;
    let mut texels = vec![0_u32; width.checked_mul(height)?];
    let decoded = match format {
        Ktx2Format::Bc7RgbaUnorm | Ktx2Format::Bc7RgbaSrgb => {
            texture2ddecoder::decode_bc7(blocks, width, height, &mut texels)
        }
        Ktx2Format::Etc2Rgba8Unorm | Ktx2Format::Etc2Rgba8Srgb => {
            texture2ddecoder::decode_etc2_rgba8(blocks, width, height, &mut texels)
        }
        Ktx2Format::Astc4x4RgbaUnorm | Ktx2Format::Astc4x4RgbaSrgb => {
            let blocks = astc::with_errors_shown(blocks);
            texture2ddecoder::decode_astc(&blocks, width, height, 4, 4, &mut texels)
        }
        _ => return None,
    };
    decoded.ok()?;
    // The decoder packs a texel as the little-endian bytes `[b, g, r, a]`.
    Some(
        texels
            .iter()
            .flat_map(|texel| {
                let [b, g, r, a] = texel.to_le_bytes();
                [r, g, b, a]
            })
            .collect::<Vec<u8>>(),
    )
}

#[inline]
fn pack_rgb565(rgb: [u8; 3]) -> u16 {
    let r = (u16::from(rgb[0]) * 31 + 127) / 255;
    let g = (u16::from(rgb[1]) * 63 + 127) / 255;
    let b = (u16::from(rgb[2]) * 31 + 127) / 255;
    (r << 11) | (g << 5) | b
}

#[inline]
fn unpack_rgb565(v: u16) -> [u8; 3] {
    let r5 = ((v >> 11) & 0x1F) as u8;
    let g6 = ((v >> 5) & 0x3F) as u8;
    let b5 = (v & 0x1F) as u8;
    [
        (r5 << 3) | (r5 >> 2),
        (g6 << 2) | (g6 >> 4),
        (b5 << 3) | (b5 >> 2),
    ]
}

fn decode_bc1(width: u32, height: u32, blocks: &[u8], opaque_alpha: bool) -> Vec<u8> {
    let blocks_x = width.div_ceil(4);
    let blocks_y = height.div_ceil(4);
    let mut out = vec![0u8; (width * height * 4) as usize];
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let off = ((by * blocks_x + bx) * 8) as usize;
            let c0 = u16::from_le_bytes([blocks[off], blocks[off + 1]]);
            let c1 = u16::from_le_bytes([blocks[off + 2], blocks[off + 3]]);
            let bits = u32::from_le_bytes([
                blocks[off + 4],
                blocks[off + 5],
                blocks[off + 6],
                blocks[off + 7],
            ]);
            let p0 = unpack_rgb565(c0);
            let p1 = unpack_rgb565(c1);
            let colors: [[u8; 4]; 4] = if c0 > c1 {
                [
                    [p0[0], p0[1], p0[2], 255],
                    [p1[0], p1[1], p1[2], 255],
                    [
                        ((2 * u16::from(p0[0]) + u16::from(p1[0]) + 1) / 3) as u8,
                        ((2 * u16::from(p0[1]) + u16::from(p1[1]) + 1) / 3) as u8,
                        ((2 * u16::from(p0[2]) + u16::from(p1[2]) + 1) / 3) as u8,
                        255,
                    ],
                    [
                        ((u16::from(p0[0]) + 2 * u16::from(p1[0]) + 1) / 3) as u8,
                        ((u16::from(p0[1]) + 2 * u16::from(p1[1]) + 1) / 3) as u8,
                        ((u16::from(p0[2]) + 2 * u16::from(p1[2]) + 1) / 3) as u8,
                        255,
                    ],
                ]
            } else {
                [
                    [p0[0], p0[1], p0[2], 255],
                    [p1[0], p1[1], p1[2], 255],
                    [
                        u16::midpoint(u16::from(p0[0]), u16::from(p1[0])) as u8,
                        u16::midpoint(u16::from(p0[1]), u16::from(p1[1])) as u8,
                        u16::midpoint(u16::from(p0[2]), u16::from(p1[2])) as u8,
                        255,
                    ],
                    [0, 0, 0, if opaque_alpha { 255 } else { 0 }],
                ]
            };
            for py in 0..4 {
                let dy = by * 4 + py;
                if dy >= height {
                    continue;
                }
                for px in 0..4 {
                    let dx = bx * 4 + px;
                    if dx >= width {
                        continue;
                    }
                    let idx = ((bits >> ((py * 4 + px) * 2)) & 0x3) as usize;
                    let dst = ((dy * width + dx) * 4) as usize;
                    out[dst..dst + 4].copy_from_slice(&colors[idx]);
                }
            }
        }
    }
    out
}

fn decode_bc4_channel(block8: &[u8]) -> [u8; 16] {
    let a0 = block8[0];
    let a1 = block8[1];
    let mut table = [0u8; 8];
    table[0] = a0;
    table[1] = a1;
    if a0 > a1 {
        for i in 1..7u16 {
            table[(i + 1) as usize] = (((7 - i) * u16::from(a0) + i * u16::from(a1) + 3) / 7) as u8;
        }
    } else {
        for i in 1..5u16 {
            table[(i + 1) as usize] = (((5 - i) * u16::from(a0) + i * u16::from(a1) + 2) / 5) as u8;
        }
        table[6] = 0;
        table[7] = 255;
    }
    let mut bits = 0u64;
    for i in 0..6 {
        bits |= u64::from(block8[2 + i]) << (i * 8);
    }
    let mut out = [0u8; 16];
    for (i, slot) in out.iter_mut().enumerate() {
        let code = ((bits >> (i * 3)) & 0x7) as usize;
        *slot = table[code];
    }
    out
}

fn decode_bc3(width: u32, height: u32, blocks: &[u8]) -> Vec<u8> {
    let blocks_x = width.div_ceil(4);
    let blocks_y = height.div_ceil(4);
    let mut out = vec![0u8; (width * height * 4) as usize];
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let off = ((by * blocks_x + bx) * 16) as usize;
            let alphas = decode_bc4_channel(&blocks[off..off + 8]);
            let color_tile = decode_bc1(4, 4, &blocks[off + 8..off + 16], true);
            for py in 0..4 {
                let dy = by * 4 + py;
                if dy >= height {
                    continue;
                }
                for px in 0..4 {
                    let dx = bx * 4 + px;
                    if dx >= width {
                        continue;
                    }
                    let sub = (py * 4 + px) as usize;
                    let dst = ((dy * width + dx) * 4) as usize;
                    out[dst] = color_tile[sub * 4];
                    out[dst + 1] = color_tile[sub * 4 + 1];
                    out[dst + 2] = color_tile[sub * 4 + 2];
                    out[dst + 3] = alphas[sub];
                }
            }
        }
    }
    out
}

fn decode_bc5(width: u32, height: u32, blocks: &[u8]) -> Vec<u8> {
    let blocks_x = width.div_ceil(4);
    let blocks_y = height.div_ceil(4);
    let mut out = vec![0u8; (width * height * 4) as usize];
    for by in 0..blocks_y {
        for bx in 0..blocks_x {
            let off = ((by * blocks_x + bx) * 16) as usize;
            let reds = decode_bc4_channel(&blocks[off..off + 8]);
            let greens = decode_bc4_channel(&blocks[off + 8..off + 16]);
            for py in 0..4 {
                let dy = by * 4 + py;
                if dy >= height {
                    continue;
                }
                for px in 0..4 {
                    let dx = bx * 4 + px;
                    if dx >= width {
                        continue;
                    }
                    let sub = (py * 4 + px) as usize;
                    let dst = ((dy * width + dx) * 4) as usize;
                    out[dst] = reds[sub];
                    out[dst + 1] = greens[sub];
                    out[dst + 2] = 0;
                    out[dst + 3] = 255;
                }
            }
        }
    }
    out
}

/// Why [`inflate_within`] returned no bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InflateFailure {
    /// The stream inflates past the limit; the inflate stopped there.
    PastLimit,
    /// The stream is not one of its format, or ends early.
    Malformed,
}

/// `compressed`, a `format` stream, inflated into a writer that refuses the
/// write that would take it past `limit` bytes, which stops the inflate
/// there: the inflated bytes and the stream's checksum (zlib's Adler-32).
pub(crate) fn inflate_within(
    compressed: &[u8],
    format: yazi::Format,
    limit: usize,
) -> Result<(Vec<u8>, Option<u32>), InflateFailure> {
    struct BoundedVecWriter<'a> {
        out: &'a mut Vec<u8>,
        limit: usize,
        past_limit: bool,
    }
    impl std::io::Write for BoundedVecWriter<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.out.len().saturating_add(buf.len()) > self.limit {
                self.past_limit = true;
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "the stream inflates past its byte limit",
                ));
            }
            self.out.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut out = Vec::with_capacity(limit.min(65_536));
    let mut decoder = yazi::Decoder::new();
    decoder.set_format(format);
    let mut writer = BoundedVecWriter {
        out: &mut out,
        limit,
        past_limit: false,
    };
    let mut stream = decoder.stream(&mut writer);
    let inflated = match stream.write(compressed) {
        Ok(()) => stream.finish(),
        Err(error) => {
            drop(stream);
            Err(error)
        }
    };
    let checksum = match inflated {
        Ok((_, checksum)) => checksum,
        Err(_) if writer.past_limit => return Err(InflateFailure::PastLimit),
        Err(_) => return Err(InflateFailure::Malformed),
    };
    Ok((out, checksum))
}

pub(crate) fn decompress_zlib_exact(compressed: &[u8], expected: usize) -> Option<Vec<u8>> {
    let (out, checksum) = inflate_within(compressed, yazi::Format::Zlib, expected).ok()?;
    if out.len() != expected {
        return None;
    }
    if let Some(expected_adler) = checksum
        && yazi::Adler32::from_buf(&out).finish() != expected_adler
    {
        return None;
    }
    Some(out)
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, Ktx2Error> {
    let s = bytes
        .get(offset..offset + 4)
        .ok_or(Ktx2Error::InvalidHeader)?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u64_le(bytes: &[u8], offset: usize) -> Result<u64, Ktx2Error> {
    let s = bytes
        .get(offset..offset + 8)
        .ok_or(Ktx2Error::InvalidHeader)?;
    Ok(u64::from_le_bytes([
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ]))
}
