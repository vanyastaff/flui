//! The paint vocabulary: how a canvas command fills, strokes, blends, clips
//! and samples (`Paint`, `Shader`, `BlendMode`, `Path`, `Image`, filters).

mod blend_mode;
mod blur;
mod blur_kernel;
mod canvas;
mod clipping;
mod device_kernel;
mod digest;
mod effect_parameter;
mod effects;
mod image;
#[cfg(feature = "decode")]
mod image_channels;
#[cfg(feature = "decode")]
mod image_decode;
#[cfg(feature = "decode")]
mod image_downscale;
#[cfg(feature = "decode")]
mod image_gain_map;
#[cfg(feature = "decode")]
mod image_hdr;
#[cfg(feature = "decode")]
mod image_jpeg;
#[cfg(feature = "decode")]
mod image_orientation;
#[cfg(feature = "decode")]
mod image_png;
#[cfg(feature = "decode")]
mod image_profile;
mod image_range;
mod image_request;
pub(crate) mod ktx2;
mod lens;
mod local_reach;
mod path;
mod shader;
mod shapes;
mod style;

pub use blend_mode::{BlendMode, CoverageClass};
pub use blur::BlurAxis;
pub use blur_kernel::{BlurKernel, BlurLine, LineStep};
pub use canvas::{
    FilterQuality, PathFillType, PointMode, StrokeCap, StrokeJoin, TextureId, TileMode,
    VertexBlendMode, VertexMode,
};
pub use clipping::{Clip, ClipOp};
pub use device_kernel::DeviceKernel;
pub use effect_parameter::{FilterAmount, FilterLength, NonFiniteParameter, UnitAmount};
pub use effects::{
    ColorAdjustment, ColorLut, ColorLutKind, ColorMatrix, CubicResampler, ImageFilter,
    ImageSampling, ImageTransform, InvalidColorLut, InvalidCubicResampler, InvalidImageTransform,
    MAX_MORPHOLOGY_RADIUS, MAX_PROGRAM_FILTER_REACH, Reach,
};
pub use image::{
    ColorFilter, Image, ImageContent, ImageDataError, ImagePixels, ImageRepeat,
    MAX_ENCODED_IMAGE_BYTES,
};
#[cfg(feature = "decode")]
pub use image_decode::{ImageDecodeError, MAX_DECODED_IMAGE_BYTES};
pub use image_range::{
    GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, ImageRange, InvalidGainMap,
};
pub use image_request::{DecodedImage, ImageRequest, decode_step};
pub use ktx2::{
    KTX2_MAGIC, Ktx2DecodeError, Ktx2Error, Ktx2Format, Ktx2Image, Ktx2MipLevel,
    MAX_KTX2_DIMENSION, MAX_KTX2_UNCOMPRESSED_BYTES,
};
pub use lens::{CornerCurve, GlassLens, LensParts, RimLight};
pub use local_reach::{LocalReach, ReachStep};
pub(crate) use path::read_curves;
pub use path::{
    ContourMeasure, Path, PathCommand, PathMeasure, PathOp, SvgPathError, rrect_perimeter,
};
pub use shader::{
    FragmentProgram, FragmentShader, FragmentShaderError, ImageShader, ImageSlot,
    MAX_FRAGMENT_IMAGE_SLOTS, MAX_FRAGMENT_UNIFORM_BYTES, Shader,
};
pub use shapes::{CornerRounding, Morph, RoundedPolygon, ShapeError, material_shapes};
pub use style::{BlurStyle, DashPattern, MaskFilter, Paint, PaintBuilder, PaintStyle};
