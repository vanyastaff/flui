//! The Android host's system preferences: what the Activity's configuration,
//! `ViewConfiguration` and the system settings report, read through JNI on the
//! owner thread.
//!
//! - `configuration`: the reads, and the source the loop keeps
//!   (`AndroidPreferences`);
//! - [`contrast`]: what the contrast level and the high-contrast-text setting
//!   mean together;
//! - [`text_weight`]: when the text-weight adjustment is read, and what its
//!   sentinel means.
//! - `answers`: what the answers make of the snapshot before them.
//!
//! The three rule modules make no JNI call, so every host checks them.

#[cfg(target_os = "android")]
pub(crate) use configuration::activity_preferences;

#[cfg(target_os = "android")]
mod configuration {
    //! Activity-context observations through public Android configuration APIs.
    //!
    //! The host reads them again on `ConfigChanged`, after `Start` and when
    //! `FluiView` reports a changed setting, contrast level or Battery Saver, even without a
    //! user surface (ADR-0378).

    use std::sync::Arc;

    use android_activity::AndroidApp;
    use flui_foundation::geometry::DevicePixelRatio;
    use flui_platform::{HourCycle, NumberingSystem, RegionalFormats, Weekday};
    use jni::objects::JObject;

    use super::answers::{Answers, unread};
    use super::text_weight;
    use crate::android_sdk::android::app::UiModeManagerApi34;
    use crate::android_sdk::android::content::Context;
    use crate::android_sdk::android::content::res::{
        Configuration, ConfigurationApi24, ConfigurationApi31, Resources,
    };
    use crate::android_sdk::android::os::PowerManager;
    use crate::android_sdk::android::provider::{SettingsGlobal, SettingsSecure, SettingsSystem};
    use crate::android_sdk::android::text::format::DateFormat;
    use crate::android_sdk::android::view::ViewConfiguration;
    use crate::android_sdk::java::util::{Calendar, Locale as JavaLocale};
    use crate::error::PlatformError;
    use crate::owner::android::ActivityPreferences;
    use crate::owner::android::activity::with_activity;
    use crate::owner::signal::OwnerSignal;
    use crate::preferences::{
        read::{NoticedPreferences, Retrying, Sample, SystemReads},
        regional,
    };
    use crate::version::gate::android::{AndroidApi, LocaleList, SystemContrast, TextWeight};
    use flui_platform::{
        GestureGeometry, NativeTouchGeometry, PreferenceQueryError, SystemPreferences,
    };

    /// The Android host's preference source: the Activity's configuration and
    /// settings, read through the model the AppKit host shares, so a change is
    /// delivered once and a read that failed is retried on a bounded schedule.
    pub(crate) type AndroidPreferences = NoticedPreferences<ActivityReads>;

    /// A source reading `app`'s Activity at `api`, which wakes the owner
    /// behind `signal` when a read outside its turn owes the application a
    /// delivery.
    pub(crate) fn activity_preferences(
        app: &AndroidApp,
        api: AndroidApi,
        signal: &Arc<OwnerSignal>,
    ) -> AndroidPreferences {
        NoticedPreferences::new(
            ActivityReads {
                app: app.clone(),
                api,
            },
            signal,
        )
    }

    /// The Activity's side of the source: its configuration and settings
    /// through JNI. The loop calls it on the owner thread, which it checked.
    pub(crate) struct ActivityReads {
        app: AndroidApp,
        api: AndroidApi,
    }

    impl SystemReads for ActivityReads {
        fn read(&self, previous: Option<&SystemPreferences>) -> Result<Sample, PlatformError> {
            Ok(answers(&self.app, self.api).over(previous))
        }

        fn now(&self) -> web_time::Instant {
            web_time::Instant::now()
        }

        /// The loop blocks no longer than the source's retry deadline and
        /// gates its own reads on the Activity running.
        fn retrying(&self) -> Retrying<'_> {
            Retrying::AtLoopDeadline
        }
    }

    impl ActivityPreferences for AndroidPreferences {
        fn retry_deadline(&self) -> Option<web_time::Instant> {
            NoticedPreferences::retry_deadline(self)
        }

        fn notice(&self) {
            NoticedPreferences::notice(self);
        }

        fn night_mode(&self) -> Result<bool, PreferenceQueryError> {
            night_mode(&self.system().app)
        }

        fn pixel_ratio(&self) -> Result<DevicePixelRatio, PreferenceQueryError> {
            pixel_ratio(&self.system().app)
        }

        fn gesture_geometry(&self) -> Result<GestureGeometry, PreferenceQueryError> {
            geometry(&self.system().app)
        }
    }

    /// Ask the Activity one thing. A Java exception it throws ends with this query, so the next
    /// one starts clean.
    fn ask<T>(
        app: &AndroidApp,
        query: impl FnOnce(&mut jni::Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
    ) -> Result<T, PlatformError> {
        with_activity(app, query).map_err(unread)
    }

    /// The touch slops and fling velocities in physical pixels, and the density they are scaled by.
    fn touch_geometry(app: &AndroidApp) -> Result<NativeTouchGeometry, PreferenceQueryError> {
        let (density, touch_slop, double_tap_slop, min_fling, max_fling) =
            with_activity(app, |env, activity| {
                let resources = env.as_cast::<Context<'_>>(activity)?.get_resources(env)?;
                let metrics = resources.get_display_metrics(env)?;
                let config = ViewConfiguration::get(env, activity)?;
                Ok((
                    f64::from(metrics.density(env)?),
                    config.get_scaled_touch_slop(env)?,
                    config.get_scaled_double_tap_slop(env)?,
                    config.get_scaled_minimum_fling_velocity(env)?,
                    config.get_scaled_maximum_fling_velocity(env)?,
                ))
            })?;
        let ratio = DevicePixelRatio::try_new(density)
            .ok_or(flui_platform::InvalidPreference::PixelRatio)?;
        NativeTouchGeometry::try_new(touch_slop, double_tap_slop, min_fling, max_fling, ratio)
            .map_err(Into::into)
    }

    /// The animator duration scale, 1 where the setting is absent.
    fn duration_scale(env: &mut jni::Env<'_>, activity: &JObject<'_>) -> jni::errors::Result<f64> {
        let context = env.as_cast::<Context<'_>>(activity)?;
        let resolver = context.get_content_resolver(env)?;
        let setting = SettingsGlobal::ANIMATOR_DURATION_SCALE(env)?;
        SettingsGlobal::get_float(env, &resolver, &setting, 1.0).map(f64::from)
    }

    /// `Settings.System.HAPTIC_FEEDBACK_ENABLED`: the user's "touch feedback" switch, 1 when on.
    /// Absent reads as on, the platform default.
    fn haptic_feedback(
        env: &mut jni::Env<'_>,
        activity: &JObject<'_>,
    ) -> jni::errors::Result<bool> {
        let context = env.as_cast::<Context<'_>>(activity)?;
        let resolver = context.get_content_resolver(env)?;
        let setting = SettingsSystem::HAPTIC_FEEDBACK_ENABLED(env)?;
        Ok(SettingsSystem::get_int(env, &resolver, &setting, 1)? != 0)
    }

    /// The configuration's preferred languages as comma-separated BCP 47 tags:
    /// its `LocaleList` from API 24, its one `locale` below.
    fn language_tags(
        env: &mut jni::Env<'_>,
        resources: &Resources<'_>,
        api: AndroidApi,
    ) -> jni::errors::Result<String> {
        let configuration = resources.get_configuration(env)?;
        let tags = if api.since::<LocaleList>().is_some() {
            let locales = env
                .as_cast::<ConfigurationApi24<'_>>(&configuration)?
                .get_locales(env)?;
            locales.to_language_tags(env)?
        } else {
            let locale = env
                .as_cast::<Configuration<'_>>(&configuration)?
                .locale(env)?;
            if locale.is_null() {
                return Ok(String::new());
            }
            locale.to_language_tag(env)?
        };
        if tags.is_null() {
            return Ok(String::new());
        }
        tags.try_to_string(env)
    }

    /// Whether the system's Battery Saver is on; `None` where the context has no power manager.
    fn battery_saver(
        env: &mut jni::Env<'_>,
        activity: &JObject<'_>,
    ) -> jni::errors::Result<Option<bool>> {
        let context = env.as_cast::<Context<'_>>(activity)?;
        let service = env.new_string("power")?;
        let power = context.get_system_service(env, &service)?;
        if power.is_null() {
            return Ok(None);
        }
        let power = env.as_cast::<PowerManager<'_>>(&power)?;
        power.is_power_save_mode(env).map(Some)
    }

    /// High contrast from the system contrast level (API 34) and the
    /// high-contrast-text setting. A setting this app may not read is no
    /// observation of it rather than a failed read.
    fn contrast(
        env: &mut jni::Env<'_>,
        activity: &JObject<'_>,
        api: AndroidApi,
    ) -> jni::errors::Result<Option<bool>> {
        let context = env.as_cast::<Context<'_>>(activity)?;
        let resolver = context.get_content_resolver(env)?;
        let high_text =
            secure_int(env, &resolver, "high_text_contrast_enabled", 0)?.map(|value| value != 0);
        let level = match api.since::<SystemContrast>() {
            Some(_) => {
                let service = env.new_string("uimode")?;
                let modes = context.get_system_service(env, &service)?;
                if modes.is_null() {
                    None
                } else {
                    Some(
                        env.as_cast::<UiModeManagerApi34<'_>>(&modes)?
                            .get_contrast(env)?,
                    )
                }
            }
            None => None,
        };
        Ok(super::contrast::high_contrast(level, high_text))
    }

    /// The user's regional formats (ADR-0278 §3): the first weekday and the
    /// numbering system Android 14's regional preferences set as the default
    /// locale's `fw` and `nu` keywords, the calendar's first weekday below
    /// that, and the 24-hour setting, which `DateFormat` answers with the
    /// locale's own clock while the user has not chosen.
    fn regional_formats(
        env: &mut jni::Env<'_>,
        activity: &JObject<'_>,
    ) -> jni::errors::Result<RegionalFormats> {
        let mut formats = RegionalFormats::default();
        let locale = JavaLocale::get_default(env)?;
        let keyword = unicode_keyword(env, &locale, "fw")?
            .as_deref()
            .and_then(Weekday::from_unicode_value);
        let first_weekday = if keyword.is_some() {
            keyword
        } else {
            let calendar = Calendar::get_instance(env)?;
            let day = calendar.get_first_day_of_week(env)?;
            usize::try_from(day)
                .ok()
                .and_then(regional::sunday_first_weekday)
        };
        if let Some(day) = first_weekday {
            formats = formats.with_first_weekday(day);
        }
        let twenty_four = DateFormat::is24hour_format(env, activity)?;
        formats = formats.with_hour_cycle(if twenty_four {
            HourCycle::H23
        } else {
            HourCycle::H12
        });
        if let Some(numbering) = unicode_keyword(env, &locale, "nu")?
            .and_then(|value| NumberingSystem::try_new(&value).ok())
        {
            formats = formats.with_numbering(numbering);
        }
        Ok(formats)
    }

    /// The value `locale` carries for the Unicode extension key `key`, if any.
    fn unicode_keyword(
        env: &mut jni::Env<'_>,
        locale: &JavaLocale<'_>,
        key: &str,
    ) -> jni::errors::Result<Option<String>> {
        let key = env.new_string(key)?;
        let value = locale.get_unicode_locale_type(env, &key)?;
        if value.is_null() {
            return Ok(None);
        }
        value.try_to_string(env).map(Some)
    }

    /// The long-press timeout as the secure setting holds it, `fallback` while it
    /// is unset or withheld. `ViewConfiguration` reads a copy the system pushes to
    /// the app separately, which can still be old when the setting's observer fires.
    fn long_press_timeout(
        env: &mut jni::Env<'_>,
        activity: &JObject<'_>,
        fallback: i32,
    ) -> jni::errors::Result<i32> {
        let resolver = env
            .as_cast::<Context<'_>>(activity)?
            .get_content_resolver(env)?;
        Ok(secure_int(env, &resolver, "long_press_timeout", fallback)?.unwrap_or(fallback))
    }

    /// The secure setting `key`, `default` while unset. A key Android withholds
    /// from apps throws `SecurityException`, which is no observation of it rather
    /// than a failed read.
    fn secure_int(
        env: &mut jni::Env<'_>,
        resolver: &JObject<'_>,
        key: &str,
        default: i32,
    ) -> jni::errors::Result<Option<i32>> {
        let key = env.new_string(key)?;
        match SettingsSecure::get_int(env, resolver, &key, default) {
            Ok(value) => Ok(Some(value)),
            Err(jni::errors::Error::JavaException) => {
                env.exception_clear();
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn pixel_ratio(app: &AndroidApp) -> Result<DevicePixelRatio, PreferenceQueryError> {
        let density = with_activity(app, |env, activity| {
            let resources = env.as_cast::<Context<'_>>(activity)?.get_resources(env)?;
            let metrics = resources.get_display_metrics(env)?;
            metrics.density(env).map(f64::from)
        })?;
        DevicePixelRatio::try_new(density)
            .ok_or_else(|| flui_platform::InvalidPreference::PixelRatio.into())
    }

    /// Whether the Activity's current `Configuration.uiMode` is night. The native
    /// `AConfiguration` android-activity refreshes on `ConfigChanged` comes from
    /// the asset manager the Activity started with, which still reports the old
    /// night mode after a change handled in place (a Galaxy S21 on Android 15).
    pub(crate) fn night_mode(app: &AndroidApp) -> Result<bool, PreferenceQueryError> {
        // `Configuration.UI_MODE_NIGHT_MASK` and `Configuration.UI_MODE_NIGHT_YES`.
        const NIGHT_MASK: i32 = 0x30;
        const NIGHT_YES: i32 = 0x20;
        let ui_mode = with_activity(app, |env, activity| {
            let resources = env.as_cast::<Context<'_>>(activity)?.get_resources(env)?;
            let configuration = resources.get_configuration(env)?;
            env.as_cast::<Configuration<'_>>(&configuration)?
                .ui_mode(env)
        })?;
        Ok(ui_mode & NIGHT_MASK == NIGHT_YES)
    }

    pub(crate) fn geometry(app: &AndroidApp) -> Result<GestureGeometry, PreferenceQueryError> {
        GestureGeometry::from_native_touch(&touch_geometry(app)?).map_err(Into::into)
    }

    /// Ask the Activity for every preference, each alone.
    fn answers(app: &AndroidApp, api: AndroidApi) -> Answers {
        Answers {
            touch_geometry: touch_geometry(app).map_err(unread),
            double_tap: ask(app, |env, _| ViewConfiguration::get_double_tap_timeout(env)),
            long_press: ask(app, |env, activity| {
                let own = ViewConfiguration::get_long_press_timeout(env)?;
                long_press_timeout(env, activity, own)
            }),
            text_weight: ask(app, |env, activity| {
                text_weight::observe(api.since::<TextWeight>(), || {
                    let resources = env.as_cast::<Context<'_>>(activity)?.get_resources(env)?;
                    let configuration = resources.get_configuration(env)?;
                    env.as_cast::<ConfigurationApi31<'_>>(&configuration)?
                        .font_weight_adjustment(env)
                })
            }),
            duration_scale: ask(app, duration_scale),
            haptics: ask(app, haptic_feedback),
            language_tags: ask(app, |env, activity| {
                let resources = env.as_cast::<Context<'_>>(activity)?.get_resources(env)?;
                language_tags(env, &resources, api)
            }),
            high_contrast: ask(app, |env, activity| contrast(env, activity, api)),
            regional: ask(app, regional_formats),
            energy_saver: ask(app, battery_saver),
        }
    }
}

#[cfg(any(target_os = "android", test))]
#[forbid(unsafe_code)]
mod answers {
    //! What the Activity's answers make of the snapshot before them.

    use std::time::Duration;

    use flui_platform::{
        GesturePreferences, MotionPreference, NativeTouchGeometry, PreferenceParts,
        RegionalFormats, SystemPreferences, TextWeightPreference,
    };

    use crate::error::PlatformError;
    use crate::preferences::{locales, read::Sample};

    type Answer<T> = Result<T, PlatformError>;

    /// The Activity's answer to each question, `None` inside where the system has no observation.
    pub(super) struct Answers {
        pub(super) touch_geometry: Answer<NativeTouchGeometry>,
        /// Milliseconds, as is `long_press`.
        pub(super) double_tap: Answer<i32>,
        pub(super) long_press: Answer<i32>,
        pub(super) text_weight: Answer<Option<TextWeightPreference>>,
        pub(super) duration_scale: Answer<f64>,
        pub(super) haptics: Answer<bool>,
        /// BCP 47 tags, comma-separated.
        pub(super) language_tags: Answer<String>,
        pub(super) high_contrast: Answer<Option<bool>>,
        pub(super) regional: Answer<RegionalFormats>,
        pub(super) energy_saver: Answer<Option<bool>>,
    }

    /// A value that could not be read, or that the snapshot refuses.
    pub(super) fn unread(error: impl std::fmt::Display) -> PlatformError {
        PlatformError::Preferences {
            message: error.to_string(),
        }
    }

    impl Answers {
        /// The snapshot after `previous`: an answer that failed, or that the snapshot refuses,
        /// keeps the value `previous` has and makes the read incomplete, and the others stand
        /// (ADR-0359 §5).
        pub(super) fn over(self, previous: Option<&SystemPreferences>) -> Sample {
            let mut sample = Sample::over(previous);
            sample.take(self.touch_geometry, |values, geometry| {
                Ok(gestures(values, |held| {
                    held.with_native_touch_geometry(geometry)
                }))
            });
            sample.take(self.double_tap, |values, timeout| {
                let timeout = timeout_of(timeout)?;
                Ok(gestures(values, |held| {
                    held.with_double_tap_interval(timeout)
                }))
            });
            sample.take(self.long_press, |values, timeout| {
                let timeout = timeout_of(timeout)?;
                Ok(gestures(values, |held| {
                    held.with_long_press_timeout(timeout)
                }))
            });
            sample.take(self.text_weight, |values, weight| {
                amend(values, |parts| parts.text_weight = weight)
            });
            sample.take(self.duration_scale, |values, scale| {
                MotionPreference::from_duration_scale(scale)
                    .map(|motion| values.with_motion(motion))
                    .map_err(unread)
            });
            sample.take(self.haptics, |values, on| Ok(values.with_haptics(on)));
            sample.take(self.language_tags, |values, tags| {
                let locales = locales::from_language_tags(tags.split(','));
                amend(values, |parts| parts.locales = locales.map(Into::into))
            });
            sample.take(self.high_contrast, |values, high| {
                amend(values, |parts| parts.high_contrast = high)
            });
            sample.take(self.regional, |values, regional| {
                Ok(values.with_regional(regional))
            });
            sample.take(self.energy_saver, |values, saves| {
                Ok(values.with_energy_saver(saves))
            });
            sample
        }
    }

    fn gestures(
        values: SystemPreferences,
        change: impl FnOnce(GesturePreferences) -> GesturePreferences,
    ) -> SystemPreferences {
        let held = values.gestures().clone();
        values.with_gestures(change(held))
    }

    /// `values` changed by `change`, which can take an observation back where the system has none
    /// any more.
    fn amend(
        values: SystemPreferences,
        change: impl FnOnce(&mut PreferenceParts),
    ) -> Answer<SystemPreferences> {
        let mut parts = values.into_parts();
        change(&mut parts);
        parts.try_into_preferences().map_err(unread)
    }

    fn timeout_of(milliseconds: i32) -> Answer<Duration> {
        u64::try_from(milliseconds)
            .map(Duration::from_millis)
            .map_err(|_| unread("Android returned a negative gesture timeout"))
    }

    #[cfg(test)]
    mod tests {
        use flui_foundation::geometry::DevicePixelRatio;
        use flui_platform::HourCycle;

        use super::*;

        /// Every question answered, with values that differ from none and from each other's
        /// in [`other`].
        fn first() -> Answers {
            Answers {
                touch_geometry: Ok(slop(8)),
                double_tap: Ok(300),
                long_press: Ok(400),
                text_weight: Ok(Some(TextWeightPreference::from_adjustment(300))),
                duration_scale: Ok(0.0),
                haptics: Ok(true),
                language_tags: Ok("de-DE,fr-FR".to_owned()),
                high_contrast: Ok(Some(true)),
                regional: Ok(RegionalFormats::default().with_hour_cycle(HourCycle::H23)),
                energy_saver: Ok(Some(true)),
            }
        }

        fn other() -> Answers {
            Answers {
                touch_geometry: Ok(slop(16)),
                double_tap: Ok(500),
                long_press: Ok(1000),
                text_weight: Ok(None),
                duration_scale: Ok(1.0),
                haptics: Ok(false),
                language_tags: Ok(String::new()),
                high_contrast: Ok(None),
                regional: Ok(RegionalFormats::default().with_hour_cycle(HourCycle::H12)),
                energy_saver: Ok(None),
            }
        }

        fn slop(pixels: i32) -> NativeTouchGeometry {
            let ratio = DevicePixelRatio::try_new(2.0).expect("a ratio");
            NativeTouchGeometry::try_new(pixels, 100, 50, 8000, ratio).expect("a geometry")
        }

        /// One answer that fails, whichever it is, keeps its own value and no other: the read is
        /// owed again, and an answer that says "no observation" takes the old one back.
        #[test]
        fn an_answer_that_fails_keeps_its_value_and_lets_the_others_change() {
            let before = first().over(None);
            assert!(before.is_complete());
            let before = before.values().clone();
            let after = other().over(Some(&before));
            assert!(after.is_complete());
            let after = after.values().clone().into_parts();
            assert_eq!(after.text_weight, None, "withdrawn");
            assert_eq!(after.locales, None, "withdrawn");
            assert_eq!(after.high_contrast, None, "withdrawn");
            assert_eq!(after.energy_saver, None, "withdrawn");

            macro_rules! kept {
                ($($answer:ident: $($field:ident).+),+ $(,)?) => {$({
                    let mut answers = other();
                    answers.$answer = Err(unread("asked in vain"));
                    let sample = answers.over(Some(&before));
                    assert!(!sample.is_complete(), stringify!($answer));
                    let mut expected = after.clone();
                    expected.$($field).+ = before.clone().into_parts().$($field).+;
                    assert_eq!(sample.values().clone().into_parts(), expected, stringify!($answer));
                })+};
            }
            kept! {
                touch_geometry: gestures.native_touch_geometry,
                double_tap: gestures.double_tap_interval,
                long_press: gestures.long_press_timeout,
                text_weight: text_weight,
                duration_scale: motion,
                haptics: haptics,
                language_tags: locales,
                high_contrast: high_contrast,
                regional: regional,
                energy_saver: energy_saver,
            }
        }

        /// A timeout no duration holds, or a scale that is none, is as unread as one that failed.
        #[test]
        fn an_answer_the_snapshot_refuses_is_unread() {
            let before = first().over(None).values().clone();
            for refused in [
                Answers {
                    double_tap: Ok(-1),
                    ..first()
                },
                Answers {
                    long_press: Ok(-1),
                    ..first()
                },
                Answers {
                    duration_scale: Ok(f64::NAN),
                    ..first()
                },
            ] {
                let sample = refused.over(Some(&before));
                assert!(!sample.is_complete());
                assert_eq!(*sample.values(), before);
            }
        }
    }
}

#[cfg(any(target_os = "android", test))]
#[forbid(unsafe_code)]
pub(crate) mod contrast {
    //! What Android's two contrast observations mean together.

    /// High contrast from the system contrast level (`UiModeManager.getContrast`,
    /// API 34: `-1` to `1`, above zero asks for more) and the high-contrast-text
    /// setting. Either asking for more is high contrast; neither readable is no
    /// observation.
    pub(crate) fn high_contrast(level: Option<f32>, high_text: Option<bool>) -> Option<bool> {
        match (level, high_text) {
            (None, None) => None,
            (level, high_text) => {
                Some(level.is_some_and(|level| level > 0.0) || high_text == Some(true))
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::high_contrast;

        #[test]
        fn android_contrast_contract() {
            for (level, high_text, expected) in [
                (None, None, None),
                (Some(0.0), None, Some(false)),
                (Some(-1.0), None, Some(false)),
                (Some(0.5), None, Some(true)),
                (Some(1.0), Some(false), Some(true)),
                (None, Some(true), Some(true)),
                (None, Some(false), Some(false)),
                (Some(0.0), Some(true), Some(true)),
                (Some(f32::NAN), Some(false), Some(false)),
            ] {
                assert_eq!(
                    high_contrast(level, high_text),
                    expected,
                    "level {level:?}, high text {high_text:?}"
                );
            }
        }
    }
}

#[cfg(any(target_os = "android", test))]
#[forbid(unsafe_code)]
pub(crate) mod text_weight {
    //! API admission and absence/error handling for Android's native text-weight query.

    use flui_platform::TextWeightPreference;

    use crate::version::gate::{Since, android::TextWeight};

    /// The native field is absent without [`TextWeight`], and is then never queried. A failed
    /// available query remains an error; Android's undefined sentinel remains an unavailable
    /// observation.
    pub(crate) fn observe<E>(
        field: Option<Since<TextWeight>>,
        query: impl FnOnce() -> Result<i32, E>,
    ) -> Result<Option<TextWeightPreference>, E> {
        if field.is_none() {
            return Ok(None);
        }
        let value = query()?;
        Ok((value != i32::MAX).then(|| TextWeightPreference::from_adjustment(value)))
    }

    #[cfg(test)]
    mod tests {
        use std::{cell::Cell, num::NonZeroI32};

        use super::{TextWeightPreference, observe};
        use crate::version::gate::android::{AndroidApi, TextWeight};

        fn field(sdk: u32) -> Option<crate::version::gate::Since<TextWeight>> {
            AndroidApi::from_level(sdk).since::<TextWeight>()
        }

        #[test]
        fn android_text_weight_query_contract() {
            let adjustment = |value| {
                Some(TextWeightPreference::Adjustment(
                    NonZeroI32::new(value).expect("nonzero fixture"),
                ))
            };
            for (sdk, raw, expected) in [
                (30, 237, None),
                (31, i32::MAX, None),
                (31, 0, Some(TextWeightPreference::NoPreference)),
                (31, 237, adjustment(237)),
                (31, -137, adjustment(-137)),
                (35, i32::MIN, adjustment(i32::MIN)),
                (35, i32::MAX - 1, adjustment(i32::MAX - 1)),
            ] {
                let calls = Cell::new(0);
                let result = observe(field(sdk), || {
                    calls.set(calls.get() + 1);
                    Ok::<_, &str>(raw)
                });
                assert_eq!(result, Ok(expected), "SDK {sdk}, native value {raw}");
                assert_eq!(
                    calls.get(),
                    usize::from(sdk >= 31),
                    "native query admission"
                );
            }

            for sdk in [30, 31] {
                let calls = Cell::new(0);
                let failed = observe(field(sdk), || {
                    calls.set(calls.get() + 1);
                    Err::<i32, _>("native field failure")
                });
                let recovered = observe(field(sdk), || {
                    calls.set(calls.get() + 1);
                    Ok::<_, &str>(237)
                });
                if sdk == 30 {
                    assert_eq!(failed, Ok(None));
                    assert_eq!(recovered, Ok(None));
                    assert_eq!(calls.get(), 0, "unsupported field must never be queried");
                } else {
                    assert_eq!(failed, Err("native field failure"));
                    assert_eq!(recovered, Ok(adjustment(237)));
                    assert_eq!(calls.get(), 2, "failure cannot fabricate a preference");
                }
            }
        }
    }
}
