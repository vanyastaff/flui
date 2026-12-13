//! Pointer cursor mapping and native application for mobile hosts:
//! Android `PointerIcon` (API 24+) and iPadOS `UIPointerInteraction` /
//! `UIPointerStyle` (iOS 13.4+).
//!
//! Pure decision and mapping rules compile on every host under `#[cfg(test)]`
//! so CI verifies every `CursorIcon` variant and version/device gate without
//! requiring an Android or iOS device.

/// Android `PointerIcon` (API 24+) mapping and JNI application.
#[cfg(any(target_os = "android", test))]
pub(crate) mod android {
    use cursor_icon::CursorIcon;
    use flui_platform::{Cursor, CursorError, Unsupported, UnsupportedReason};

    use crate::version::gate::android::AndroidApi;
    use crate::window::capabilities::pointer_icon_absence;

    // `android.view.PointerIcon` system type constants (API 24+).
    pub(crate) const TYPE_NULL: i32 = 0;
    pub(crate) const TYPE_ARROW: i32 = 1000;
    pub(crate) const TYPE_CONTEXT_MENU: i32 = 1001;
    pub(crate) const TYPE_HAND: i32 = 1002;
    pub(crate) const TYPE_HELP: i32 = 1003;
    pub(crate) const TYPE_WAIT: i32 = 1004;
    pub(crate) const TYPE_CELL: i32 = 1006;
    pub(crate) const TYPE_CROSSHAIR: i32 = 1007;
    pub(crate) const TYPE_TEXT: i32 = 1008;
    pub(crate) const TYPE_VERTICAL_TEXT: i32 = 1009;
    pub(crate) const TYPE_ALIAS: i32 = 1010;
    pub(crate) const TYPE_COPY: i32 = 1011;
    pub(crate) const TYPE_NO_DROP: i32 = 1012;
    pub(crate) const TYPE_ALL_SCROLL: i32 = 1013;
    pub(crate) const TYPE_HORIZONTAL_DOUBLE_ARROW: i32 = 1014;
    pub(crate) const TYPE_VERTICAL_DOUBLE_ARROW: i32 = 1015;
    pub(crate) const TYPE_TOP_RIGHT_DIAGONAL_DOUBLE_ARROW: i32 = 1016;
    pub(crate) const TYPE_TOP_LEFT_DIAGONAL_DOUBLE_ARROW: i32 = 1017;
    pub(crate) const TYPE_ZOOM_IN: i32 = 1018;
    pub(crate) const TYPE_ZOOM_OUT: i32 = 1019;
    pub(crate) const TYPE_GRAB: i32 = 1020;
    pub(crate) const TYPE_GRABBING: i32 = 1021;

    /// Map a W3C [`CursorIcon`] to its Android `PointerIcon.TYPE_*` constant.
    #[must_use]
    pub(crate) const fn pointer_icon_type(icon: CursorIcon) -> i32 {
        match icon {
            CursorIcon::ContextMenu => TYPE_CONTEXT_MENU,
            CursorIcon::Help => TYPE_HELP,
            CursorIcon::Pointer => TYPE_HAND,
            CursorIcon::Progress | CursorIcon::Wait => TYPE_WAIT,
            CursorIcon::Cell => TYPE_CELL,
            CursorIcon::Crosshair => TYPE_CROSSHAIR,
            CursorIcon::Text => TYPE_TEXT,
            CursorIcon::VerticalText => TYPE_VERTICAL_TEXT,
            CursorIcon::Alias => TYPE_ALIAS,
            CursorIcon::Copy => TYPE_COPY,
            CursorIcon::Move | CursorIcon::AllScroll => TYPE_ALL_SCROLL,
            CursorIcon::NoDrop | CursorIcon::NotAllowed => TYPE_NO_DROP,
            CursorIcon::Grab => TYPE_GRAB,
            CursorIcon::Grabbing => TYPE_GRABBING,
            CursorIcon::EResize
            | CursorIcon::WResize
            | CursorIcon::EwResize
            | CursorIcon::ColResize => TYPE_HORIZONTAL_DOUBLE_ARROW,
            CursorIcon::NResize
            | CursorIcon::SResize
            | CursorIcon::NsResize
            | CursorIcon::RowResize => TYPE_VERTICAL_DOUBLE_ARROW,
            CursorIcon::NeResize | CursorIcon::SwResize | CursorIcon::NeswResize => {
                TYPE_TOP_RIGHT_DIAGONAL_DOUBLE_ARROW
            }
            CursorIcon::NwResize | CursorIcon::SeResize | CursorIcon::NwseResize => {
                TYPE_TOP_LEFT_DIAGONAL_DOUBLE_ARROW
            }
            CursorIcon::ZoomIn => TYPE_ZOOM_IN,
            CursorIcon::ZoomOut => TYPE_ZOOM_OUT,
            _ => TYPE_ARROW,
        }
    }

    /// Decide the Android `PointerIcon.TYPE_*` to apply for `cursor` at `api`,
    /// or return the typed refusal (`NotOnThisDevice` below API 24,
    /// `NotOnThisPlatform` for custom RGBA images).
    pub(crate) fn decide(api: AndroidApi, cursor: &Cursor) -> Result<i32, CursorError> {
        if let Some(absence) = pointer_icon_absence(api) {
            return Err(Unsupported::from(absence).into());
        }
        match cursor {
            Cursor::Hidden => Ok(TYPE_NULL),
            Cursor::Icon(icon) => Ok(pointer_icon_type(*icon)),
            Cursor::Image(_) => Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform).into()),
        }
    }

    /// Apply `PointerIcon.getSystemIcon(activity, icon_type)` to the
    /// Activity's decor view. Must run on Android's Java main thread.
    #[cfg(target_os = "android")]
    pub(crate) fn apply(
        app: &android_activity::AndroidApp,
        icon_type: i32,
    ) -> Result<(), flui_platform::PreferenceQueryError> {
        use jni::objects::JValue;
        use jni::{jni_sig, jni_str};

        use crate::android_sdk::android::app::Activity;
        use crate::android_sdk::android::view::Window;

        crate::owner::android::activity::with_activity(app, |env, activity| {
            let icon = env
                .call_static_method(
                    jni_str!("android/view/PointerIcon"),
                    jni_str!("getSystemIcon"),
                    jni_sig!("(Landroid/content/Context;I)Landroid/view/PointerIcon;"),
                    &[JValue::Object(activity), JValue::Int(icon_type)],
                )?
                .l()?;
            let window = env.as_cast::<Activity<'_>>(activity)?.get_window(env)?;
            let decor = env.as_cast::<Window<'_>>(&window)?.get_decor_view(env)?;
            let _ = env.call_method(
                &decor,
                jni_str!("setPointerIcon"),
                jni_sig!("(Landroid/view/PointerIcon;)V"),
                &[JValue::Object(&icon)],
            )?;
            Ok(())
        })
    }
}

/// iPadOS `UIPointerInteraction` / `UIPointerStyle` (iOS 13.4+) mapping and
/// UIKit delegate bridge.
#[cfg(any(target_os = "ios", test))]
pub(crate) mod ios {
    use cursor_icon::CursorIcon;
    use flui_platform::{CapabilityAbsence, Cursor, CursorError, Unsupported, UnsupportedReason};

    /// The pointer style the UIKit `UIPointerInteractionDelegate` reports.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub(crate) enum IosPointerStyle {
        /// System adaptive pointer (`nil` from `styleForRegion:`).
        #[default]
        SystemDefault,
        /// Vertical I-beam for horizontal text (`CursorIcon::Text`).
        VerticalBeam,
        /// Horizontal I-beam for vertical text (`CursorIcon::VerticalText`).
        HorizontalBeam,
        /// Hidden pointer (`UIPointerStyle.hiddenPointerStyle`).
        Hidden,
    }

    /// Decide the [`IosPointerStyle`] for `cursor` given the device's
    /// `pointer_absence` gate (`None` on iPad >= 13.4, `Some(NotOnThisDevice)`
    /// on iPhone or iOS < 13.4).
    pub(crate) fn decide(
        absence: Option<CapabilityAbsence>,
        cursor: &Cursor,
    ) -> Result<IosPointerStyle, CursorError> {
        if let Some(absence) = absence {
            return Err(Unsupported::from(absence).into());
        }
        match cursor {
            Cursor::Hidden => Ok(IosPointerStyle::Hidden),
            Cursor::Icon(CursorIcon::Text) => Ok(IosPointerStyle::VerticalBeam),
            Cursor::Icon(CursorIcon::VerticalText) => Ok(IosPointerStyle::HorizontalBeam),
            Cursor::Icon(_) => Ok(IosPointerStyle::SystemDefault),
            Cursor::Image(_) => Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform).into()),
        }
    }

    #[cfg(target_os = "ios")]
    pub(crate) mod uikit {
        use std::cell::Cell;

        use objc2::rc::Retained;
        use objc2::runtime::ProtocolObject;
        use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
        use objc2_foundation::{NSObject, NSObjectProtocol};
        use objc2_ui_kit::{
            UIAxis, UIPointerInteraction, UIPointerInteractionDelegate, UIPointerRegion,
            UIPointerShape, UIPointerStyle, UIView,
        };

        use super::IosPointerStyle;
        use crate::owner::panic_boundary::{AfterPanic, os_entry};

        /// Preferred I-beam length in points for `CursorIcon::Text` /
        /// `CursorIcon::VerticalText` on iPadOS.
        const BEAM_LENGTH: f64 = 20.0;

        pub(crate) struct DelegateIvars {
            style: Cell<IosPointerStyle>,
        }

        define_class!(
            #[unsafe(super(NSObject))]
            #[thread_kind = MainThreadOnly]
            #[ivars = DelegateIvars]
            pub(crate) struct FluiPointerDelegate;

            unsafe impl NSObjectProtocol for FluiPointerDelegate {}

            unsafe impl UIPointerInteractionDelegate for FluiPointerDelegate {
                #[unsafe(method_id(pointerInteraction:styleForRegion:))]
                fn pointer_interaction_style_for_region(
                    &self,
                    _interaction: &UIPointerInteraction,
                    _region: &UIPointerRegion,
                ) -> Option<Retained<UIPointerStyle>> {
                    os_entry(
                        "UIPointerInteractionDelegate.styleForRegion",
                        (),
                        AfterPanic::Answer(|()| None),
                        || {
                            let mtm = MainThreadMarker::from(self);
                            match self.ivars().style.get() {
                                IosPointerStyle::SystemDefault => None,
                                IosPointerStyle::Hidden => {
                                    Some(UIPointerStyle::hiddenPointerStyle(mtm))
                                }
                                IosPointerStyle::VerticalBeam => {
                                    let shape = UIPointerShape::beamWithPreferredLength_axis(
                                        BEAM_LENGTH,
                                        UIAxis::Vertical,
                                        mtm,
                                    );
                                    Some(UIPointerStyle::styleWithShape_constrainedAxes(
                                        &shape,
                                        UIAxis::Neither,
                                        mtm,
                                    ))
                                }
                                IosPointerStyle::HorizontalBeam => {
                                    let shape = UIPointerShape::beamWithPreferredLength_axis(
                                        BEAM_LENGTH,
                                        UIAxis::Horizontal,
                                        mtm,
                                    );
                                    Some(UIPointerStyle::styleWithShape_constrainedAxes(
                                        &shape,
                                        UIAxis::Neither,
                                        mtm,
                                    ))
                                }
                            }
                        },
                    )
                }
            }
        );

        impl FluiPointerDelegate {
            fn new(mtm: MainThreadMarker) -> Retained<Self> {
                let this = mtm.alloc().set_ivars(DelegateIvars {
                    style: Cell::new(IosPointerStyle::SystemDefault),
                });
                #[expect(
                    unsafe_code,
                    reason = "NSObject::init on an allocated FluiPointerDelegate subclass"
                )]
                // SAFETY: `this` was freshly allocated on the main thread with initialized ivars.
                unsafe {
                    msg_send![super(this), init]
                }
            }
        }

        /// Owns the `UIPointerInteraction` and its delegate installed on the
        /// window's `UIView`.
        pub(crate) struct PointerCursor {
            delegate: Retained<FluiPointerDelegate>,
            interaction: Retained<UIPointerInteraction>,
        }

        impl PointerCursor {
            /// Install a `UIPointerInteraction` on `view` for iPadOS 13.4+.
            pub(crate) fn install(view: &UIView, mtm: MainThreadMarker) -> Self {
                let delegate = FluiPointerDelegate::new(mtm);
                let interaction = UIPointerInteraction::initWithDelegate(
                    mtm.alloc(),
                    Some(ProtocolObject::from_ref(&*delegate)),
                );
                view.addInteraction(ProtocolObject::from_ref(&*interaction));
                Self {
                    delegate,
                    interaction,
                }
            }

            /// Update the pointer style and invalidate the interaction only
            /// when the style actually changed.
            pub(crate) fn set(&self, style: IosPointerStyle) {
                if self.delegate.ivars().style.replace(style) != style {
                    self.interaction.invalidate();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use cursor_icon::CursorIcon;
    use flui_platform::{Cursor, CursorError, CursorImage, UnsupportedReason};

    use crate::version::gate::android::AndroidApi;
    use crate::version::gate::apple::AppleVersion;
    use crate::window::capabilities::pointer_absence;

    fn sample_image() -> Cursor {
        Cursor::Image(
            CursorImage::try_new(1, 1, (0, 0), vec![255, 0, 0, 255])
                .expect("1x1 RGBA cursor image"),
        )
    }

    #[test]
    fn android_cursor_maps_icons_hidden_and_gates_api_24() {
        let api23 = AndroidApi::from_level(23);
        let api24 = AndroidApi::from_level(24);

        assert!(matches!(
            super::android::decide(api23, &Cursor::Icon(CursorIcon::Pointer)),
            Err(CursorError::Unsupported(u)) if u.reason == UnsupportedReason::NotOnThisDevice
        ));
        assert!(matches!(
            super::android::decide(AndroidApi::UNKNOWN, &Cursor::Icon(CursorIcon::Default)),
            Err(CursorError::Unsupported(u)) if u.reason == UnsupportedReason::NotOnThisDevice
        ));
        assert!(matches!(
            super::android::decide(api24, &sample_image()),
            Err(CursorError::Unsupported(u)) if u.reason == UnsupportedReason::NotOnThisPlatform
        ));

        assert_eq!(
            super::android::decide(api24, &Cursor::Hidden).expect("hidden"),
            super::android::TYPE_NULL
        );
        assert_eq!(
            super::android::decide(api24, &Cursor::Icon(CursorIcon::Default)).expect("default"),
            super::android::TYPE_ARROW
        );
        assert_eq!(
            super::android::decide(api24, &Cursor::Icon(CursorIcon::Pointer)).expect("pointer"),
            super::android::TYPE_HAND
        );
        assert_eq!(
            super::android::decide(api24, &Cursor::Icon(CursorIcon::Text)).expect("text"),
            super::android::TYPE_TEXT
        );
        assert_eq!(
            super::android::decide(api24, &Cursor::Icon(CursorIcon::Grabbing)).expect("grabbing"),
            super::android::TYPE_GRABBING
        );
        assert_eq!(
            super::android::decide(api24, &Cursor::Icon(CursorIcon::EwResize)).expect("ew-resize"),
            super::android::TYPE_HORIZONTAL_DOUBLE_ARROW
        );
        assert_eq!(
            super::android::decide(api24, &Cursor::Icon(CursorIcon::NeswResize))
                .expect("nesw-resize"),
            super::android::TYPE_TOP_RIGHT_DIAGONAL_DOUBLE_ARROW
        );
        assert_eq!(
            super::android::decide(api24, &Cursor::Icon(CursorIcon::ZoomIn)).expect("zoom-in"),
            super::android::TYPE_ZOOM_IN
        );
    }

    #[test]
    fn ios_cursor_maps_styles_and_gates_ipad_13_4() {
        use super::ios::IosPointerStyle;

        let ipad_13_4 = pointer_absence(AppleVersion::new(13, 4, 0), true);
        let ipad_13_3 = pointer_absence(AppleVersion::new(13, 3, 0), true);
        let iphone_17 = pointer_absence(AppleVersion::new(17, 0, 0), false);

        assert!(ipad_13_4.is_none());
        assert!(matches!(
            super::ios::decide(ipad_13_3, &Cursor::Icon(CursorIcon::Text)),
            Err(CursorError::Unsupported(u)) if u.reason == UnsupportedReason::NotOnThisDevice
        ));
        assert!(matches!(
            super::ios::decide(iphone_17, &Cursor::Icon(CursorIcon::Default)),
            Err(CursorError::Unsupported(u)) if u.reason == UnsupportedReason::NotOnThisDevice
        ));
        assert!(matches!(
            super::ios::decide(ipad_13_4, &sample_image()),
            Err(CursorError::Unsupported(u)) if u.reason == UnsupportedReason::NotOnThisPlatform
        ));

        assert_eq!(
            super::ios::decide(ipad_13_4, &Cursor::Hidden).expect("hidden"),
            IosPointerStyle::Hidden
        );
        assert_eq!(
            super::ios::decide(ipad_13_4, &Cursor::Icon(CursorIcon::Text)).expect("text"),
            IosPointerStyle::VerticalBeam
        );
        assert_eq!(
            super::ios::decide(ipad_13_4, &Cursor::Icon(CursorIcon::VerticalText))
                .expect("vertical text"),
            IosPointerStyle::HorizontalBeam
        );
        assert_eq!(
            super::ios::decide(ipad_13_4, &Cursor::Icon(CursorIcon::Pointer)).expect("pointer"),
            IosPointerStyle::SystemDefault
        );
    }
}
