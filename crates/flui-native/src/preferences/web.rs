//! The web host's system preferences: what the browser's media queries,
//! `navigator.languages`, `Intl` and the page's own text scale report, owned
//! by the host rather than its canvas.
//!
//! - `browser`: the reads and the events that say something changed, and the
//!   source the loop keeps (`WebPreferences`);
//! - [`media`]: which media features the host observes, and what their
//!   matches mean;
//! - `text_scale`: where a page finds the reader's text scale.
//!
//! The rules in the last two read no browser object, so every host checks
//! them.

mod text_scale;

#[cfg(target_arch = "wasm32")]
pub(crate) use browser::WebPreferences;

#[cfg(target_arch = "wasm32")]
mod browser {
    //! Browser accessibility and language observations, owned by the host rather
    //! than its canvas.
    //!
    //! Media queries report motion and contrast, `navigator.languages` the
    //! preferred locales, `Intl` the hour cycle and first weekday the browser
    //! formats with, and the text-scale probe the reader's text scale.
    //!
    //! The source is the one the AppKit and Android hosts are
    //! ([`NoticedPreferences`]): each query's `change`, the window's
    //! `languagechange` and the probe's size say that something changed, and
    //! the owner's next turn reads everything once. A turn with nothing said
    //! asks the browser nothing. The regional formats have no event of their
    //! own; a reader changes them outside the page, so they are read again as
    //! the reader comes back to it (`focus`, `visibilitychange`).
    //!
    //! The CSS system colour `AccentColor` is not read as the accent: a
    //! browser that resists fingerprinting resolves it to a fixed colour,
    //! which a page cannot tell from the user's, so the host reports no
    //! accent until a run in each browser shows which resolve it truthfully
    //! (ADR-0359 §3).

    use std::rc::{Rc, Weak};
    use std::sync::Arc;

    use flui_platform::{HourCycle, RegionalFormats, SystemPreferences, Weekday};
    use js_sys::{Array, Intl, Object, Reflect};
    use wasm_bindgen::{JsCast, JsValue};
    use web_sys::{EventTarget, MediaQueryList, Window};

    use super::media::{MediaFeature, MediaMatches};
    use super::text_scale;
    use crate::{
        PlatformError,
        owner::signal::OwnerSignal,
        owner::sources::SystemPreferenceSource,
        owner::web::listener::Listener,
        preferences::locales as preferred_locales,
        preferences::read::{NoticedPreferences, Retrying, SystemReads},
        preferences::regional,
    };

    /// The browser's side of the source.
    struct BrowserReads {
        window: Window,
        queries: Vec<(MediaFeature, MediaQueryList)>,
        /// `None` in a window without a document.
        text_scale: Option<text_scale::Probe>,
    }

    impl SystemReads for BrowserReads {
        /// Every observation the browser reports now. It has an answer to each
        /// question asked here, so the read does not fail.
        fn read(&self) -> Result<SystemPreferences, PlatformError> {
            let matches = MediaMatches::from_fn(|feature| {
                self.queries
                    .iter()
                    .find(|(observed, _)| *observed == feature)
                    .is_some_and(|(_, query)| query.matches())
            });
            let navigator = self.window.navigator();
            let mut tags: Vec<String> = navigator
                .languages()
                .iter()
                .filter_map(|tag| tag.as_string())
                .collect();
            if tags.is_empty() {
                tags.extend(navigator.language());
            }
            let mut preferences = SystemPreferences::default();
            if let Some(motion) = matches.motion() {
                preferences = preferences.with_motion(motion);
            }
            if let Some(high_contrast) = matches.high_contrast() {
                preferences = preferences.with_high_contrast(high_contrast);
            }
            if let Some(locales) = preferred_locales::from_language_tags(tags) {
                preferences = preferences.with_locales(locales);
            }
            // One outside what a snapshot admits is no observation.
            if let Some(scale) = self.text_scale.as_ref().and_then(text_scale::Probe::scale)
                && let Ok(scaled) = preferences.clone().with_text_scale(scale)
            {
                preferences = scaled;
            }
            Ok(preferences.with_regional(regional_formats()))
        }

        fn now(&self) -> web_time::Instant {
            web_time::Instant::now()
        }

        fn retrying(&self) -> Retrying<'_> {
            Retrying::AtNextNotice
        }
    }

    /// The hour cycle of the browser's default time format and its default
    /// locale's first weekday (ADR-0278 §3). A browser without `Intl.Locale`
    /// week info reports no weekday.
    fn regional_formats() -> RegionalFormats {
        let mut formats = RegionalFormats::default();
        let options = Object::new();
        // Without an hour field the resolved options carry no hour cycle.
        if Reflect::set(&options, &"hour".into(), &"numeric".into()).is_err() {
            return formats;
        }
        let resolved = Intl::DateTimeFormat::new(&Array::new(), &options).resolved_options();
        let field = |name: &str| {
            Reflect::get(&resolved, &JsValue::from_str(name))
                .ok()
                .and_then(|value| value.as_string())
        };
        if let Some(cycle) = field("hourCycle")
            .as_deref()
            .and_then(HourCycle::from_unicode_value)
        {
            formats = formats.with_hour_cycle(cycle);
        }
        if let Some(day) = field("locale").and_then(|tag| first_day(&tag)) {
            formats = formats.with_first_weekday(day);
        }
        formats
    }

    fn first_day(tag: &str) -> Option<Weekday> {
        let locale = Intl::Locale::new(tag).ok()?;
        let info = match locale.get_week_info() {
            Ok(info) => info,
            // Engines that shipped week info before `getWeekInfo` expose it
            // as a getter.
            Err(_) => Reflect::get(&locale, &"weekInfo".into())
                .ok()
                .filter(JsValue::is_object)?
                .unchecked_into::<Intl::WeekInfo>(),
        };
        regional::iso_weekday(info.first_day())
    }

    /// The browser's source, and what it listens to while it lives.
    pub(crate) struct WebPreferences {
        source: Rc<NoticedPreferences<BrowserReads>>,
        _listeners: Vec<Listener>,
    }

    impl WebPreferences {
        /// Observe the page's window, waking the owner behind `signal` when
        /// the browser says that something changed.
        ///
        /// # Errors
        /// [`PlatformError::Preferences`] where there is no window, or the
        /// browser refuses a query or a listener: a source that could not
        /// hear of a change is none.
        pub(crate) fn try_new(signal: &Arc<OwnerSignal>) -> Result<Self, PlatformError> {
            let window = web_sys::window().ok_or_else(|| PlatformError::Preferences {
                message: "browser preference observation requires a Window".into(),
            })?;
            let mut queries = Vec::with_capacity(MediaFeature::ALL.len());
            for feature in MediaFeature::ALL {
                // A browser without a query answers none; that feature then stays
                // unobserved instead of failing the others.
                if let Some(query) = window.match_media(feature.query()).map_err(|error| {
                    PlatformError::Preferences {
                        message: format!("{} failed: {error:?}", feature.query()),
                    }
                })? {
                    queries.push((feature, query));
                }
            }
            let mut targets: Vec<(EventTarget, &'static str)> = vec![
                (window.clone().into(), "languagechange"),
                (window.clone().into(), "focus"),
            ];
            if let Some(document) = window.document() {
                targets.push((document.into(), "visibilitychange"));
            }
            targets.extend(
                queries
                    .iter()
                    .map(|(_, query)| (EventTarget::from(query.clone()), "change")),
            );
            let source = Rc::new_cyclic(|source| {
                let text_scale = text_scale::Probe::attach(&window, notice(source));
                NoticedPreferences::new(
                    BrowserReads {
                        window,
                        queries,
                        text_scale,
                    },
                    signal,
                )
            });
            let listeners = targets
                .into_iter()
                .map(|(target, event)| {
                    let notice = notice(&Rc::downgrade(&source));
                    Listener::add(&target, event, move |_| notice()).map_err(|error| {
                        PlatformError::Preferences {
                            message: format!("{event} observer registration failed: {error:?}"),
                        }
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Self {
                source,
                _listeners: listeners,
            })
        }
    }

    /// What an event says to `source`: something changed. An event that
    /// outlives the source, its listener's removal refused, says it to nobody.
    fn notice(source: &Weak<NoticedPreferences<BrowserReads>>) -> impl Fn() + 'static {
        let source = Weak::clone(source);
        move || {
            if let Some(source) = source.upgrade() {
                source.notice_and_wake();
            }
        }
    }

    impl SystemPreferenceSource for WebPreferences {
        fn sample(&self) -> Result<SystemPreferences, PlatformError> {
            self.source.sample()
        }

        fn delivered(&self, values: &SystemPreferences) {
            self.source.delivered(values);
        }
    }

    impl std::fmt::Debug for WebPreferences {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("WebPreferences").finish_non_exhaustive()
        }
    }
}

#[cfg(any(target_arch = "wasm32", test))]
#[forbid(unsafe_code)]
pub(crate) mod media {
    //! The media features a browser host observes, and what their matches mean.
    //!
    //! Each feature needs one query per value the host distinguishes: a browser
    //! without the feature matches none of them, and that is no observation rather
    //! than "no preference".

    use flui_platform::MotionPreference;

    /// One media query the browser host keeps, and listens to for `change`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum MediaFeature {
        ReducedMotion,
        NoMotionPreference,
        MoreContrast,
        LessContrast,
        NoContrastPreference,
        ForcedColors,
        UnforcedColors,
    }

    impl MediaFeature {
        pub(crate) const ALL: [Self; 7] = [
            Self::ReducedMotion,
            Self::NoMotionPreference,
            Self::MoreContrast,
            Self::LessContrast,
            Self::NoContrastPreference,
            Self::ForcedColors,
            Self::UnforcedColors,
        ];

        pub(crate) const fn query(self) -> &'static str {
            match self {
                Self::ReducedMotion => "(prefers-reduced-motion: reduce)",
                Self::NoMotionPreference => "(prefers-reduced-motion: no-preference)",
                Self::MoreContrast => "(prefers-contrast: more)",
                Self::LessContrast => "(prefers-contrast: less)",
                Self::NoContrastPreference => "(prefers-contrast: no-preference)",
                Self::ForcedColors => "(forced-colors: active)",
                Self::UnforcedColors => "(forced-colors: none)",
            }
        }
    }

    /// Which of [`MediaFeature::ALL`] matched in one sample.
    #[derive(Clone, Copy, Debug, Default)]
    pub(crate) struct MediaMatches([bool; MediaFeature::ALL.len()]);

    impl MediaMatches {
        pub(crate) fn from_fn(matches: impl FnMut(MediaFeature) -> bool) -> Self {
            Self(MediaFeature::ALL.map(matches))
        }

        fn get(self, feature: MediaFeature) -> bool {
            self.0[feature as usize]
        }

        pub(crate) fn motion(self) -> Option<MotionPreference> {
            if self.get(MediaFeature::ReducedMotion) {
                Some(MotionPreference::Reduce)
            } else if self.get(MediaFeature::NoMotionPreference) {
                Some(MotionPreference::NoPreference)
            } else {
                None
            }
        }

        /// More contrast, or colors the user's own palette forces (Windows high
        /// contrast in a browser), is high contrast. Either feature known in
        /// another value is not; a browser that knows neither has no observation.
        pub(crate) fn high_contrast(self) -> Option<bool> {
            if self.get(MediaFeature::MoreContrast) || self.get(MediaFeature::ForcedColors) {
                Some(true)
            } else if self.get(MediaFeature::LessContrast)
                || self.get(MediaFeature::NoContrastPreference)
                || self.get(MediaFeature::UnforcedColors)
            {
                Some(false)
            } else {
                None
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn matching(features: &[MediaFeature]) -> MediaMatches {
            MediaMatches::from_fn(|feature| features.contains(&feature))
        }

        fn queries_follow_the_feature_order() {
            for (index, feature) in MediaFeature::ALL.into_iter().enumerate() {
                assert_eq!(feature as usize, index);
                assert!(
                    MediaFeature::ALL[..index]
                        .iter()
                        .all(|earlier| earlier.query() != feature.query())
                );
            }
        }

        fn unsupported_features_are_unobserved() {
            let none = matching(&[]);
            assert_eq!(none.motion(), None);
            assert_eq!(none.high_contrast(), None);
        }

        fn each_known_value_maps_once() {
            use MediaFeature::*;
            for (features, motion, contrast) in [
                (&[ReducedMotion][..], Some(MotionPreference::Reduce), None),
                (
                    &[NoMotionPreference][..],
                    Some(MotionPreference::NoPreference),
                    None,
                ),
                (&[MoreContrast][..], None, Some(true)),
                (&[ForcedColors, NoContrastPreference][..], None, Some(true)),
                (&[LessContrast][..], None, Some(false)),
                (
                    &[NoContrastPreference, UnforcedColors][..],
                    None,
                    Some(false),
                ),
                // `custom` contrast matches no `prefers-contrast` value here;
                // unforced colors still say it is not high contrast.
                (&[UnforcedColors][..], None, Some(false)),
            ] {
                let matches = matching(features);
                assert_eq!(matches.motion(), motion, "{features:?}");
                assert_eq!(matches.high_contrast(), contrast, "{features:?}");
            }
        }

        #[test]
        fn browser_media_contract() {
            crate::table_test::run_table(
                "browser_media_contract",
                &[
                    (
                        "queries_follow_the_feature_order",
                        queries_follow_the_feature_order as fn(),
                    ),
                    (
                        "unsupported_features_are_unobserved",
                        unsupported_features_are_unobserved,
                    ),
                    ("each_known_value_maps_once", each_known_value_maps_once),
                ],
            );
        }
    }
}
