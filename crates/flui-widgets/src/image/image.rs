//! [`Image`] widget — displays a bitmap image.

use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_foundation::geometry::{Rect, Size};
use flui_objects::{DisplayDemand, RenderImage};
use flui_painting::paint::{BlendMode, FilterQuality, ImageRepeat};
use flui_painting::paint::{DecodedImage, Image as PixelImage};
use flui_painting::styling::Color;
use flui_painting::{Alignment, AlignmentGeometry, BoxFit, ImagePlacement};
use flui_rendering::protocol::BoxProtocol;
use flui_view::environment::MediaQuery;
use flui_view::prelude::{LifecycleContext, StatefulView, ViewState};
use flui_view::{BoxedView, BuildContext, IntoView, RenderView, ViewExt, impl_render_view};

use crate::Directionality;
use crate::image::provider::{DirectImageProvider, ImageProvider};

/// Where an image is placed, by an alignment that may follow the text direction.
pub(super) type Placement = ImagePlacement<AlignmentGeometry>;

/// The widget's placement before any builder call.
const DEFAULT_PLACEMENT: Placement = ImagePlacement::fitted(
    BoxFit::Contain,
    AlignmentGeometry::Absolute(Alignment::CENTER),
);

/// Displays a bitmap image.
///
/// Resolves the image source synchronously or asynchronously — see
/// [`ImageProvider::cache_key`] — and displays it via a private `RawImage`
/// leaf render view (`Image` is the resolver; `RawImage` is the dumb leaf that
/// just paints an already-decoded image).
///
/// On resolution failure the widget renders an empty zero-sized box — no
/// panic; a `WARN`-level trace event is emitted so the failure is visible.
///
/// # Constructors
///
/// | Constructor | Source | Path |
/// |-------------|--------|------|
/// | [`from_image`] | Already-decoded [`PixelImage`] | Sync, O(1) Arc clone |
/// | `memory` | Encoded bytes in memory | Async: decoded on the compute lane, once per bytes in the UI runtime |
/// | `file` | Local file read + decode | Async: read on the IO lane, decoded on the compute lane, once per path in the UI runtime |
/// | `asset` | The application's asset, by key, through the host's bundle | Async: cached, coalesced, off-thread |
/// | `network` | HTTP/HTTPS URL | Async: cached, coalesced, off-thread |
/// | [`new`] | Any [`ImageProvider`] impl | Provider-dependent |
///
/// `memory`, `file`, `asset` and `network` require the `images` feature
/// (hence the plain, non-linked names above: they do not exist in this doc
/// build); it is off by default so a build without images does not pull in
/// `flui-assets` or a decoder.
///
/// # Async dispatch
///
/// When [`ImageProvider::cache_key`] returns `Some(key)`, `Image` subscribes
/// to that key for as long as it stays mounted. Subscribing first probes
/// [`ImageProvider::cached`] synchronously: a hit (e.g. after
/// unmount+remount, or a second widget mounted with the same key) renders
/// immediately with **no placeholder frame**. A miss shows the same empty-box
/// placeholder a sync failure would. The load starts after the first layout,
/// once the widget knows the size it shows, and the render updates in place
/// once it answers: the provider's [`DecodeJob`](super::DecodeJob), run on
/// the UI runtime's background lanes, or else its
/// [`ImageProvider::resolve_async`]. On a host without background lanes a
/// decode job runs on the owner thread, so the image still shows, a frame
/// late. For `memory`, `file`, `asset` and `network` the UI runtime's image
/// cache keeps the decoded images, one entry per source, and two widgets
/// mounted with the same source while a load is in flight share ONE load
/// rather than starting two; unmounting the last of them cancels it.
///
/// The subscription is keyed on [`cache_key`](ImageProvider::cache_key), not
/// on provider instance identity: rebuilding with a freshly constructed
/// provider for the same path resolves nothing again. A rebuild that *does*
/// change the key cancels the in-flight load and retires the generation it
/// was issued under, so a result that settles afterwards can no longer reach
/// this widget: an out-of-order pair of loads cannot show the loser.
///
/// # The size decoded
///
/// A keyed provider is asked for the pixels the laid-out box draws at the
/// device pixel ratio (`MediaQuery::device_pixel_ratio_of`, else the
/// pipeline's), from the box `RenderImage` takes under the constraints of
/// its last layout and the [`fit`](Image::fit): each axis keeps the smallest
/// step `source × 2^(-k/4)` at least as large as it is drawn (ADR-0422). A
/// layout that grows past the pixels shown loads once more and keeps showing
/// them until the answer; one that shrinks, or grows within a step, loads
/// nothing. `BoxFit::None`, a [`center_slice`](Image::center_slice) and
/// [`full_resolution`](Image::full_resolution) keep the whole source. The
/// layout and the intrinsic sizes read the source's size, never the decoded
/// one, so the widget takes the same box at every decode size. A failed
/// upgrade keeps the pixels shown and is not asked again until the source
/// changes or the widget remounts.
///
/// # Gapless playback
///
/// Changing the provider key clears the displayed frame to the placeholder in
/// the same frame the change lands — a stale image under a changed caption is
/// the failure that default exists to prevent.
/// [`gapless_playback(true)`](Image::gapless_playback) keeps the last decoded
/// frame on screen until the new one is ready instead.
///
/// # Layout
///
/// Under unconstrained (loose) layout the widget takes the image's intrinsic
/// size. [`width`] and [`height`] fold into the constraints via
/// `BoxConstraints::tighten`; omitting one lets the image's aspect ratio
/// determine the other axis.
///
/// # Colour and opacity
///
/// [`color`] blends a colour into each pixel with [`color_blend_mode`]
/// (source-in by default), [`invert_colors`] then inverts it, and [`opacity`]
/// fades the result. Each only repaints; none changes the layout.
///
/// # Scope
///
/// `Image` is a one-shot resolver, not an image stream: no chunk/progress
/// events, no multi-frame (animated-image) support — the view is
/// single-frame. Revisit when animated images land.
///
/// Deferred (tracked, not silently missing): frame, loading and error
/// builders (an error renders the same empty box as no data, with a
/// `tracing::warn!`) and font unification.
///
/// [`from_image`]: Image::from_image
/// [`new`]: Image::new
/// [`width`]: Image::width
/// [`height`]: Image::height
/// [`color`]: Image::color
/// [`color_blend_mode`]: Image::color_blend_mode
/// [`invert_colors`]: Image::invert_colors
/// [`opacity`]: Image::opacity
#[derive(Clone, Debug, StatefulView)]
pub struct Image {
    provider: Rc<dyn ImageProvider>,
    placement: Placement,
    width: Option<f64>,
    height: Option<f64>,
    color: Option<Color>,
    color_blend_mode: BlendMode,
    invert_colors: bool,
    opacity: f64,
    filter_quality: FilterQuality,
    gapless_playback: bool,
    full_resolution: bool,
    #[view(site)]
    site: CreationSite,
}

impl Image {
    /// Creates an `Image` widget backed by the given provider.
    ///
    /// Defaults: [`BoxFit::Contain`] at [`Alignment::CENTER`], not repeated,
    /// no forced width or height, no colour, not inverted, fully opaque.
    ///
    /// `provider` must be `'static` because the widget is stored in the
    /// element tree. It carries no thread bound: the owner thread alone holds
    /// and calls it, and its reads run as jobs that own what they read
    /// (ADR-0323 §4).
    #[track_caller]
    pub fn new(provider: impl ImageProvider + 'static) -> Self {
        Self {
            provider: Rc::new(provider),
            placement: DEFAULT_PLACEMENT,
            width: None,
            height: None,
            color: None,
            color_blend_mode: BlendMode::SrcIn,
            invert_colors: false,
            opacity: 1.0,
            filter_quality: FilterQuality::Low,
            gapless_playback: false,
            full_resolution: false,
            site: CreationSite::here(),
        }
    }

    /// Creates an `Image` from an already-decoded [`PixelImage`].
    ///
    /// The most efficient path: `resolve()` is O(1) on every rebuild (the
    /// pixel buffer is `Arc`-backed). Prefer this when the image is decoded
    /// outside the widget tree or constructed procedurally.
    #[track_caller]
    pub fn from_image(decoded: PixelImage) -> Self {
        Self::new(DirectImageProvider::new(decoded))
    }

    /// Creates an `Image` that decodes `bytes` (PNG, JPEG, GIF, …) on the
    /// compute lane through the UI runtime's image cache: every `Image` of
    /// equal bytes in that runtime shares one decode, and a rebuild that
    /// passes equal bytes decodes nothing again. Each call copies and hashes
    /// the bytes, and the cache keeps them alive while it keeps the image.
    ///
    /// Shows the placeholder until the decode answers. Requires the
    /// `flui-widgets/images` feature.
    #[cfg(feature = "images")]
    #[track_caller]
    pub fn memory(bytes: impl Into<Vec<u8>>) -> Self {
        Self::new(super::MemoryImage::new(bytes))
    }

    /// Creates an `Image` that reads a local file on the IO lane and decodes
    /// it on the compute lane through the UI runtime's image cache: every
    /// `Image` of one path in that runtime shares one decode, and a file that
    /// changes on disk keeps the image decoded first while the cache keeps it.
    ///
    /// Shows the placeholder until the decode answers. Requires the
    /// `flui-widgets/images` feature.
    #[cfg(feature = "images")]
    #[track_caller]
    pub fn file(path: impl AsRef<std::path::Path>) -> Self {
        Self::new(super::FileImage::new(path))
    }

    /// Creates an `Image` that reads the application's asset `key`
    /// (`assets/logo.png`, its path from the project root as `[assets]
    /// directories` in `flui.toml` declares it) through the host's asset
    /// bundle (`flui_platform::assets::AssetBundleCapability`, ADR-0384), and
    /// decodes it asynchronously through the image cache of the UI runtime
    /// it mounts in (`flui_assets::ImageCacheCapability`), so every image of
    /// one key in that runtime shares a decode.
    ///
    /// See the [async dispatch](#async-dispatch) section above.
    ///
    /// Requires the `flui-widgets/images` feature.
    #[cfg(feature = "images")]
    #[track_caller]
    pub fn asset(key: impl Into<String>) -> Self {
        Self::new(super::AssetImage::new(key))
    }

    /// Creates an `Image` that fetches and decodes `url` asynchronously,
    /// through the same image cache as [`asset`](Image::asset).
    ///
    /// Requires the `flui-widgets/images` feature. The URL is fetched with
    /// the host's HTTP capability (`flui_platform::http::HttpCapability`), and
    /// the encoded picture may lie on the user's disk for the next start:
    /// [`NetworkImage`](super::NetworkImage) says how, and how one is not kept.
    #[cfg(feature = "images")]
    #[track_caller]
    pub fn network(url: impl Into<String>) -> Self {
        Self::new(super::NetworkImage::new(url))
    }

    /// Sets how the image is scaled into the laid-out box.
    ///
    /// Defaults to [`BoxFit::Contain`]. Replaces a centre slice, which always
    /// fills the box.
    #[must_use]
    pub fn fit(self, fit: BoxFit) -> Self {
        self.fitted(|placed, _, _| *placed = fit)
    }

    /// Sets where the fitted image sits in the box; on a cropping fit, also
    /// which part of the image stays visible.
    ///
    /// An [`AlignmentDirectional`](flui_painting::AlignmentDirectional) follows the direction of
    /// the [`Directionality`] around the image. The image itself is not turned over.
    ///
    /// Defaults to [`Alignment::CENTER`]. Replaces a centre slice.
    #[must_use]
    pub fn alignment(self, alignment: impl Into<AlignmentGeometry>) -> Self {
        let alignment = alignment.into();
        self.fitted(|_, aligned, _| *aligned = alignment)
    }

    /// Repeats the fitted image to cover the rest of the box.
    ///
    /// Defaults to [`ImageRepeat::NoRepeat`]. Replaces a centre slice.
    #[must_use]
    pub fn repeat(self, repeat: ImageRepeat) -> Self {
        self.fitted(|_, _, repeated| *repeated = repeat)
    }

    /// Paints the image as a nine-slice that fills the box: `center`, in
    /// the source's pixels, stretches; the corners keep their size. Pixels
    /// decoded below the source draw it scaled by their share of the source.
    ///
    /// Replaces any fit, alignment or repetition.
    #[must_use]
    pub fn center_slice(mut self, center: Rect) -> Self {
        self.placement = ImagePlacement::sliced(center).into();
        self
    }

    /// Sets the complete placement at once.
    #[must_use]
    pub fn placement(mut self, placement: impl Into<ImagePlacement<AlignmentGeometry>>) -> Self {
        self.placement = placement.into();
        self
    }

    /// Edits the fitted placement, starting from the default when the image
    /// was sliced.
    fn fitted(
        mut self,
        edit: impl FnOnce(&mut BoxFit, &mut AlignmentGeometry, &mut ImageRepeat),
    ) -> Self {
        if !matches!(self.placement, ImagePlacement::Fitted { .. }) {
            self.placement = DEFAULT_PLACEMENT;
        }
        if let ImagePlacement::Fitted {
            fit,
            alignment,
            repeat,
        } = &mut self.placement
        {
            edit(fit, alignment, repeat);
        }
        self
    }

    /// Forces a specific logical width in pixels.
    ///
    /// Folded into the layout constraints (`tighten`). If height is not also
    /// forced, the image's aspect ratio determines the height axis.
    #[must_use]
    pub fn width(mut self, width_px: f64) -> Self {
        self.width = Some(width_px);
        self
    }

    /// Forces a specific logical height in pixels.
    ///
    /// Folded into the layout constraints (`tighten`). If width is not also
    /// forced, the image's aspect ratio determines the width axis.
    #[must_use]
    pub fn height(mut self, height_px: f64) -> Self {
        self.height = Some(height_px);
        self
    }

    /// Blends `color` into each pixel of the image with
    /// [`color_blend_mode`](Image::color_blend_mode), before the inversion of
    /// [`invert_colors`](Image::invert_colors) and the [`opacity`](Image::opacity).
    ///
    /// With the default source-in mode the colour takes the image's alpha: an
    /// opaque colour paints the image's silhouette in that colour, and a fully
    /// transparent colour hides the image. Without a colour the image paints
    /// its own colours; in source-in mode no colour value reproduces them,
    /// while `Dst`, or `Modulate` with opaque white, does.
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Sets how [`color`](Image::color) combines with each pixel: the colour
    /// is the source and the pixel the destination.
    ///
    /// Defaults to [`BlendMode::SrcIn`], which keeps the image's transparent
    /// pixels transparent. Most other modes fill them with a visible colour,
    /// `Src`, `SrcOver` and `Multiply` among them: the image draws through
    /// [`ColorFilter::Mode`] with this colour and mode, and
    /// [`ColorFilter::modifies_transparent_black`] says which modes fill. Has
    /// no effect without a colour.
    ///
    /// [`ColorFilter::Mode`]: flui_painting::paint::ColorFilter::Mode
    /// [`ColorFilter::modifies_transparent_black`]: flui_painting::paint::ColorFilter::modifies_transparent_black
    #[must_use]
    pub fn color_blend_mode(mut self, color_blend_mode: BlendMode) -> Self {
        self.color_blend_mode = color_blend_mode;
        self
    }

    /// Replaces the red, green and blue of each pixel by their complements,
    /// after [`color`](Image::color) is blended and before the
    /// [`opacity`](Image::opacity) applies, the order Flutter applies a
    /// colour filter and `invertColors` in. Alpha is kept. Defaults to
    /// `false`.
    ///
    /// Flutter's `Image` takes the value from the platform's colour
    /// inversion setting; FLUI's `MediaQuery` does not carry that setting,
    /// so the application states it here.
    #[must_use]
    pub fn invert_colors(mut self, invert_colors: bool) -> Self {
        self.invert_colors = invert_colors;
        self
    }

    /// Multiplies the alpha of each pixel by `opacity` after the colour is
    /// blended and the pixel inverted: `0.0` paints nothing, `1.0` (the default)
    /// paints the image as
    /// it is. Values outside `0.0..=1.0` are clamped, and NaN is `0.0`.
    ///
    /// The fade is applied to each pixel as the image is drawn; it pushes no
    /// layer.
    #[must_use]
    pub fn opacity(mut self, opacity: f64) -> Self {
        self.opacity = opacity;
        self
    }

    /// Sets the sampling quality used when scaling the image.
    ///
    /// Defaults to [`FilterQuality::Low`]. Paint-only: changing it repaints
    /// without laying out or decoding again.
    #[must_use]
    pub fn filter_quality(mut self, filter_quality: FilterQuality) -> Self {
        self.filter_quality = filter_quality;
        self
    }

    /// Keeps the previously decoded frame on screen while a new provider
    /// loads, instead of clearing to the placeholder the moment the provider
    /// key changes.
    ///
    /// Defaults to `false`, because when the image is coupled to other content that has
    /// already changed (an avatar beside a name), holding the old frame shows
    /// a combination that was never true. Turn it on for a sequence of frames
    /// that are all views of the same thing, where a placeholder flash is the
    /// worse artifact.
    ///
    /// Applies to every provider with a [`cache_key`](ImageProvider::cache_key),
    /// `memory`, `file`, `asset` and `network` among them. A
    /// provider with no key resolves inline on every build and has no frame
    /// to hold on to.
    #[must_use]
    pub fn gapless_playback(mut self, gapless: bool) -> Self {
        self.gapless_playback = gapless;
        self
    }

    /// Decodes the source at its own size whatever the layout shows, for
    /// content shown under a zoom past its layout.
    ///
    /// By default a keyed provider (`memory`, `file`, `asset`, `network`, or
    /// any provider with a [`cache_key`](ImageProvider::cache_key)) is asked
    /// for the pixels the laid-out box draws at the device pixel ratio, a
    /// step of `2^(-1/4)` at most above them on each axis, and asked again
    /// when the layout grows past them (ADR-0422).
    #[must_use]
    pub fn full_resolution(mut self) -> Self {
        self.full_resolution = true;
        self
    }

    /// Resolves the provider synchronously, warns and clears on failure,
    /// and builds the leaf [`RawImage`] view directly — no subscription.
    fn build_sync(&self) -> BoxedView {
        let image = match self.provider.resolve() {
            Ok(decoded) => Some(decoded),
            Err(err) => {
                // Neither `?provider` nor `%err`: the provider's `Debug` holds
                // the file path or URL, and the error's `Display` interpolates
                // it. For a user-picked photo that is their data.
                tracing::warn!(
                    error_kind = err.kind(),
                    "image provider failed to resolve; showing empty placeholder box"
                );
                None
            }
        };
        self.raw(image.map(DecodedImage::full), None)
    }

    /// Builds the leaf [`RawImage`] view carrying `image` (or the empty
    /// placeholder when `None`) with this widget's current layout config and
    /// the display demand its render object writes, if a state sizes the
    /// decode.
    fn raw(&self, image: Option<DecodedImage>, demand: Option<DisplayDemand>) -> BoxedView {
        RawImage {
            image,
            demand,
            placement: self.placement,
            width: self.width,
            height: self.height,
            color: self.color,
            color_blend_mode: self.color_blend_mode,
            invert_colors: self.invert_colors,
            opacity: self.opacity,
            filter_quality: self.filter_quality,
        }
        .boxed()
    }
}

/// Async resolution is a subscription with a lifecycle (start, cancel,
/// retire), held in the state.
impl StatefulView for Image {
    type State = ImageState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        // `ViewState::init_state` is handed a `LifecycleContext` but NOT the
        // view, so what the first resolve needs is copied here. Later
        // rebuilds reach the fresh view through `did_update_view` and
        // `apply_view`.
        ImageState {
            resolver: super::resolve::ImageResolver::new(
                super::resolve::ResolverView {
                    provider: Rc::clone(&self.provider),
                    gapless_playback: self.gapless_playback,
                    placement: self.placement,
                    full_resolution: self.full_resolution,
                },
                ctx,
            ),
        }
    }
}

/// Persistent state for [`Image`]: **opaque**.
///
/// `pub` only because it is the `State` associated type of a public
/// [`StatefulView`] impl and Rust forbids a crate-private type there. It has
/// no public fields and no public methods; construct it only through
/// `Image::create_state`.
#[derive(Debug)]
pub struct ImageState {
    resolver: super::resolve::ImageResolver,
}

impl ViewState<Image> for ImageState {
    /// Resolve the provider the widget mounted with.
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.resolver.init();
    }

    /// Take the placement, `full_resolution` and the device pixel ratio
    /// (`MediaQuery::device_pixel_ratio_of`, a tracked dependency, so a move
    /// to a screen of another ratio rebuilds and checks the size again).
    fn apply_view(&mut self, view: &Image, ctx: &dyn BuildContext) {
        self.resolver.apply(
            view.placement,
            view.full_resolution,
            MediaQuery::device_pixel_ratio_of(ctx),
        );
    }

    /// Paint whatever frame the resolver has published.
    ///
    /// A provider that opted out of async resolution (no cache key) never
    /// publishes anything, and resolves inline here instead.
    fn build(&self, view: &Image, _ctx: &dyn BuildContext) -> impl IntoView {
        if !self.resolver.is_subscribed() {
            return view.build_sync();
        }
        view.raw(self.resolver.frame(), Some(self.resolver.demand().clone()))
    }

    /// Re-resolve when the cache key changed.
    fn did_update_view(&mut self, _old_view: &Image, new_view: &Image) {
        self.resolver
            .did_update(Rc::clone(&new_view.provider), new_view.gapless_playback);
    }

    /// Cancel the load this widget owns.
    fn dispose(&mut self) {
        self.resolver.dispose();
    }
}

/// The leaf render view [`Image`] builds into once its provider has been
/// resolved (or has failed): a dumb view over an
/// already-decoded (or absent) image, with no provider, no resolution logic.
///
/// Private: [`Image`] is the only public entry point.
#[derive(Clone, Debug)]
struct RawImage {
    image: Option<DecodedImage>,
    /// Where the render object writes its layout's constraints, for the
    /// state that sizes the decode; `None` for a provider resolved inline.
    demand: Option<DisplayDemand>,
    placement: Placement,
    width: Option<f64>,
    height: Option<f64>,
    color: Option<Color>,
    color_blend_mode: BlendMode,
    invert_colors: bool,
    opacity: f64,
    filter_quality: FilterQuality,
}

impl RawImage {
    /// The placement in the direction around the image, which only an alignment that follows it
    /// reads.
    fn placed(&self, ctx: &flui_view::RenderObjectContext<'_>) -> ImagePlacement {
        self.placement
            .map_alignment(|alignment| Directionality::resolve_alignment(ctx, alignment))
    }

    /// Hands the paint-only properties to `render`; the impact of each
    /// change is at most a repaint.
    fn update_paint(
        &self,
        placement: ImagePlacement,
        render: &mut RenderImage,
    ) -> flui_rendering::RenderUpdateImpact {
        render.set_placement(placement)
            | render.set_color(self.color)
            | render.set_color_blend_mode(self.color_blend_mode)
            | render.set_invert_colors(self.invert_colors)
            | render.set_opacity(self.opacity)
            | render.set_filter_quality(self.filter_quality)
    }

    /// The size of the source shown: the box is sized by it (the smallest
    /// constraints while there is no image). `RenderImage` itself *retains*
    /// the last source size across `set_image(None)`, a deliberate superset
    /// so a caller can reserve space for a not-yet-loaded image, so the
    /// widget drives that dimension explicitly rather than inheriting a size
    /// from an image it is no longer showing.
    fn source_size(&self) -> Size {
        self.image.as_ref().map_or(Size::ZERO, |decoded| {
            Size::new(
                f64::from(decoded.source_size.0),
                f64::from(decoded.source_size.1),
            )
        })
    }
}

impl RenderView for RawImage {
    type Protocol = BoxProtocol;
    type RenderObject = RenderImage;

    fn create_render_object(&self, ctx: &flui_view::RenderObjectContext<'_>) -> RenderImage {
        // A source size of zero gives `constraints.smallest()` under loose
        // layout, so an absent image occupies no space and does not panic.
        let placement = self.placed(ctx);
        let mut render = RenderImage::new(self.source_size(), placement);
        // A new render object is laid out and painted whatever these mark.
        let _born_dirty = render
            .set_image(self.image.as_ref().map(|decoded| decoded.pixels.clone()))
            | render.set_display_demand(self.demand.clone())
            | render.set_width(self.width)
            | render.set_height(self.height)
            | self.update_paint(placement, &mut render);
        render
    }

    fn update_render_object(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        render: &mut RenderImage,
    ) -> flui_rendering::RenderUpdateImpact {
        self.update_paint(self.placed(ctx), render)
            | render.set_width(self.width)
            | render.set_height(self.height)
            | render.set_display_demand(self.demand.clone())
            | render.set_source_size(self.source_size())
            | render.set_image(self.image.as_ref().map(|decoded| decoded.pixels.clone()))
    }

    fn has_children(&self) -> bool {
        false
    }

    fn visit_child_views(&self, _visitor: &mut dyn FnMut(&BoxedView)) {}
}

impl_render_view!(RawImage);
