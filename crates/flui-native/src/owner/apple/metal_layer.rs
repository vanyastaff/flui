//! The `CAMetalLayer` the AppKit window's view is backed by, which tells the
//! window when each of its frames reached the screen.
//!
//! wgpu keeps the drawables it presents to itself, but it takes the view's
//! root layer when that is a `CAMetalLayer` and gets every drawable from its
//! `nextDrawable`. So the window's view is backed by [`FluiMetalLayer`], whose
//! `nextDrawable` hands each drawable a presented handler before wgpu sees it:
//! Metal calls it on a thread of its own with the time the drawable went on
//! screen, on the `CACurrentMediaTime` clock, and the handler tells the
//! window's [`LayerFrames`].

use std::ptr::NonNull;
use std::sync::Arc;

use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{DefinedClass, define_class, msg_send};
use objc2_foundation::{NSObject, NSUInteger};
use objc2_metal::MTLDrawable;
use objc2_quartz_core::{CACurrentMediaTime, CALayer, CAMetalDrawable, CAMetalLayer};
use web_time::Instant;

use crate::owner::apple::layer_frames::{LayerFrames, MediaNow};
use crate::owner::panic_boundary::{AfterPanic, ContainedIvars, os_entry};

/// The presented handler holds the frames on a Metal thread.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<LayerFrames>();
};

define_class!(
    // SAFETY:
    // - `CAMetalLayer` has no subclassing requirements beyond its
    //   superclasses'; Core Animation subclasses it the same way.
    // - The class does not implement `Drop`; its ivars are destroyed
    //   inside the panic boundary.
    // - Every instance has its ivars set before `CALayer`'s initializer
    //   runs: `new` sets the window's, `init` fresh ones, and `initWithLayer:`
    //   shares the `Arc` of the layer Core Animation copies, so a presentation
    //   copy reports to the same window as its model layer.
    /// The layer an AppKit window's view is backed by: a `CAMetalLayer`
    /// whose drawables report when they reached the screen.
    #[unsafe(super(CAMetalLayer, CALayer, NSObject))]
    #[name = "FLUIMetalLayer"]
    #[ivars = ContainedIvars<Arc<LayerFrames>>]
    pub(crate) struct FluiMetalLayer;

    // Every method runs its body in the panic boundary.
    impl FluiMetalLayer {
        /// A layer that somebody else makes tells no window. A panic there
        /// leaves a half-made layer, so the process ends.
        #[unsafe(method_id(init))]
        fn init(this: Allocated<Self>) -> Option<Retained<Self>> {
            os_entry("-[FLUIMetalLayer init]", (), AfterPanic::Abort, || {
                let this = this.set_ivars(ContainedIvars::new(Arc::default()));
                // SAFETY: `init` is `CALayer`'s designated initializer;
                // the receiver has its ivars set above.
                unsafe { msg_send![super(this), init] }
            })
        }

        /// Core Animation copies a layer for its presentation tree with
        /// `initWithLayer:`; the copy shares what the original reports to.
        #[unsafe(method_id(initWithLayer:))]
        fn init_with_layer(this: Allocated<Self>, layer: &AnyObject) -> Option<Retained<Self>> {
            os_entry("-[FLUIMetalLayer initWithLayer:]", (), AfterPanic::Abort, || {
                let frames = layer
                    .downcast_ref::<FluiMetalLayer>()
                    .map_or_else(Arc::default, |layer| Arc::clone(layer.ivars()));
                let this = this.set_ivars(ContainedIvars::new(frames));
                // SAFETY: `initWithLayer:` is `CALayer`'s initializer for
                // a copy; `layer` is the live layer Core Animation copies.
                unsafe { msg_send![super(this), initWithLayer: layer] }
            })
        }

        /// Core Animation displays the layer: an AppKit view's display
        /// pass. It does what `CAMetalLayer`'s `display` does, then what
        /// AppKit's own backing layers add: they forward it to the view's
        /// `updateLayer`; `CAMetalLayer`'s `display` does not, and the
        /// view answers no `displayLayer:`, so a view backed by this
        /// layer would never be asked for a frame. This one asks the
        /// view, which answers `updateLayer`.
        #[unsafe(method(display))]
        fn display(&self) {
            os_entry(
                "-[FLUIMetalLayer display]",
                (),
                AfterPanic::Answer(|()| ()),
                || {
                    // SAFETY: `display` is `CAMetalLayer`'s, sent to this live
                    // layer; `delegate` answers the layer's delegate or nil;
                    // `updateLayer` takes no argument.
                    unsafe {
                        let _: () = msg_send![super(self), display];
                        let delegate: Option<Retained<AnyObject>> = msg_send![self, delegate];
                        if let Some(delegate) = delegate {
                            let updates: bool = msg_send![
                                &*delegate,
                                respondsToSelector: objc2::sel!(updateLayer)
                            ];
                            if updates {
                                let _: () = msg_send![&*delegate, updateLayer];
                            }
                        }
                    }
                },
            );
        }

        /// Three drawables, the most a layer has, for any `_count` of the
        /// renderer. Its setting says how many presents wait in the layer,
        /// which the window sees to ([`LayerFrames`]) and no pool can: with
        /// two drawables a frame started for a present that the window
        /// server does not take after all, as another window just covered
        /// this one, would hold the main thread for up to a second.
        #[unsafe(method(setMaximumDrawableCount:))]
        fn set_maximum_drawable_count(&self, _count: NSUInteger) {
            os_entry(
                "-[FLUIMetalLayer setMaximumDrawableCount:]",
                (),
                AfterPanic::Answer(|()| ()),
                || {
                    // SAFETY: `setMaximumDrawableCount:` is
                    // `CAMetalLayer`'s, which takes two or three; the
                    // receiver is this live layer.
                    unsafe { msg_send![super(self), setMaximumDrawableCount: 3 as NSUInteger] }
                },
            );
        }

        /// The next drawable, with a handler that reports when it is
        /// shown. A panic hands out no drawable, which wgpu takes as a
        /// timed-out acquire.
        #[unsafe(method_id(nextDrawable))]
        fn next_drawable(&self) -> Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> {
            os_entry(
                "-[FLUIMetalLayer nextDrawable]",
                (),
                AfterPanic::Answer(|()| None),
                || {
                    // SAFETY: `nextDrawable` is `CAMetalLayer`'s; the
                    // receiver is this live layer.
                    let drawable: Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> =
                        unsafe { msg_send![super(self), nextDrawable] };
                    if let Some(drawable) = &drawable {
                        watch(drawable, Arc::clone(self.ivars()));
                    }
                    drawable
                },
            )
        }
    }
);

impl FluiMetalLayer {
    /// The layer of the window whose frames are `frames`.
    pub(crate) fn new(frames: Arc<LayerFrames>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(ContainedIvars::new(frames));
        // SAFETY: `init` is `CALayer`'s designated initializer, sent once to
        // the instance just allocated with its ivars set.
        unsafe { msg_send![super(this), init] }
    }
}

/// Hand `drawable` a handler that tells `frames` when Metal shows it, naming
/// the frame its present writes in the slot armed for it. Metal calls the
/// handler once, on a thread of its own; the block holds `frames` and the
/// slot until then.
fn watch(drawable: &ProtocolObject<dyn CAMetalDrawable>, frames: Arc<LayerFrames>) {
    let slot = frames.arm();
    let handler = RcBlock::new(move |drawable: NonNull<ProtocolObject<dyn MTLDrawable>>| {
        os_entry(
            "a drawable's presented handler",
            (),
            AfterPanic::Answer(|()| ()),
            || {
                // SAFETY: Metal hands the handler the live drawable it was
                // added to, for the duration of the call.
                let shown_at = unsafe { drawable.as_ref() }.presentedTime();
                let now = MediaNow {
                    media_secs: CACurrentMediaTime(),
                    event: flui_platform::EventTime::now().as_nanos(),
                    instant: Instant::now(),
                };
                frames.shown(&slot, shown_at, now);
            },
        );
    });
    // SAFETY: the block is a valid presented handler; Metal copies it.
    unsafe { drawable.addPresentedHandler(RcBlock::as_ptr(&handler)) };
}
