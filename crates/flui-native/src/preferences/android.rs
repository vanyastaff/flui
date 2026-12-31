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
    use flui_platform::{HourCycle, NumberingSystem, Weekday};
    use jni::objects::JObject;

    use super::answers::{Answers, unread};
    use super::text_weight;
    use crate::android_sdk::android::app::UiModeManagerApi34;
    use crate::android_sdk::android::content::Context;
    use crate::android_sdk::android::content::res::{Configuration, ConfigurationApi31};
    use crate::android_sdk::android::os::{LocaleListApi24, PowerManager};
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

    /// The user's preferred languages as comma-separated BCP 47 tags: the
    /// process's `LocaleList` from API 24, the configuration's one `locale`
    /// below.
    ///
    /// The configuration's own list is in another order: Android moves the
    /// first language the resources of the package or the system speak ahead
    /// of one they do not, and an application of FLUI keeps no language in
    /// resources. `getDefault` keeps the user's order.
    fn language_tags(
        env: &mut jni::Env<'_>,
        activity: &JObject<'_>,
        api: AndroidApi,
    ) -> jni::errors::Result<String> {
        let tags = if api.since::<LocaleList>().is_some() {
            LocaleListApi24::get_default(env)?.to_language_tags(env)?
        } else {
            let resources = env.as_cast::<Context<'_>>(activity)?.get_resources(env)?;
            let configuration = resources.get_configuration(env)?;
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

    /// The high-contrast-text setting; one this app may not read is no observation of it.
    fn high_text(
        env: &mut jni::Env<'_>,
        activity: &JObject<'_>,
    ) -> jni::errors::Result<Option<bool>> {
        let resolver = env
            .as_cast::<Context<'_>>(activity)?
            .get_content_resolver(env)?;
        let value = secure_int(env, &resolver, "high_text_contrast_enabled", 0)?;
        Ok(value.map(|value| value != 0))
    }

    /// The system contrast level, which Android has from API 34.
    fn contrast_level(
        env: &mut jni::Env<'_>,
        activity: &JObject<'_>,
        api: AndroidApi,
    ) -> jni::errors::Result<Option<f32>> {
        if api.since::<SystemContrast>().is_none() {
            return Ok(None);
        }
        let context = env.as_cast::<Context<'_>>(activity)?;
        let service = env.new_string("uimode")?;
        let modes = context.get_system_service(env, &service)?;
        if modes.is_null() {
            return Ok(None);
        }
        env.as_cast::<UiModeManagerApi34<'_>>(&modes)?
            .get_contrast(env)
            .map(Some)
    }

    /// The first weekday Android 14's regional preferences set as the default locale's `fw`
    /// keyword, and the calendar's below that (ADR-0278 §3).
    fn first_weekday(
        env: &mut jni::Env<'_>,
        _: &JObject<'_>,
    ) -> jni::errors::Result<Option<Weekday>> {
        let locale = JavaLocale::get_default(env)?;
        let keyword = unicode_keyword(env, &locale, "fw")?
            .as_deref()
            .and_then(Weekday::from_unicode_value);
        if keyword.is_some() {
            return Ok(keyword);
        }
        let calendar = Calendar::get_instance(env)?;
        let day = calendar.get_first_day_of_week(env)?;
        Ok(usize::try_from(day)
            .ok()
            .and_then(regional::sunday_first_weekday))
    }

    /// The 24-hour setting, which `DateFormat` answers with the locale's own clock while the user
    /// has not chosen.
    fn hour_cycle(
        env: &mut jni::Env<'_>,
        activity: &JObject<'_>,
    ) -> jni::errors::Result<HourCycle> {
        Ok(if DateFormat::is24hour_format(env, activity)? {
            HourCycle::H23
        } else {
            HourCycle::H12
        })
    }

    /// The numbering system the default locale's `nu` keyword names, if any.
    fn numbering(
        env: &mut jni::Env<'_>,
        _: &JObject<'_>,
    ) -> jni::errors::Result<Option<NumberingSystem>> {
        let locale = JavaLocale::get_default(env)?;
        Ok(unicode_keyword(env, &locale, "nu")?
            .and_then(|value| NumberingSystem::try_new(&value).ok()))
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

    /// The long-press timeout as the secure setting holds it, `None` while it is unset or
    /// withheld.
    fn long_press_setting(
        env: &mut jni::Env<'_>,
        activity: &JObject<'_>,
    ) -> jni::errors::Result<Option<i32>> {
        const UNSET: i32 = i32::MIN;
        let resolver = env
            .as_cast::<Context<'_>>(activity)?
            .get_content_resolver(env)?;
        let value = secure_int(env, &resolver, "long_press_timeout", UNSET)?;
        Ok(value.filter(|value| *value != UNSET))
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
            long_press_setting: ask(app, long_press_setting),
            long_press_pushed: ask(app, |env, _| ViewConfiguration::get_long_press_timeout(env)),
            text_weight: ask(app, |env, activity| {
                // Asked below the API that has the field too: an Activity out of reach is no answer.
                let resources = env.as_cast::<Context<'_>>(activity)?.get_resources(env)?;
                text_weight::observe(api.since::<TextWeight>(), || {
                    let configuration = resources.get_configuration(env)?;
                    env.as_cast::<ConfigurationApi31<'_>>(&configuration)?
                        .font_weight_adjustment(env)
                })
            }),
            duration_scale: ask(app, duration_scale),
            haptics: ask(app, haptic_feedback),
            language_tags: ask(app, |env, activity| language_tags(env, activity, api)),
            high_text: ask(app, high_text),
            contrast_level: ask(app, |env, activity| contrast_level(env, activity, api)),
            first_weekday: ask(app, first_weekday),
            hour_cycle: ask(app, hour_cycle),
            numbering: ask(app, numbering),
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
        GesturePreferences, HourCycle, MotionPreference, NativeTouchGeometry, NumberingSystem,
        PreferenceParts, SystemPreferences, TextWeightPreference, Weekday,
    };

    use super::contrast::high_contrast;
    use crate::error::PlatformError;
    use crate::preferences::{locales, read::Sample};

    type Answer<T> = Result<T, PlatformError>;

    /// The Activity's answer to each question, `None` inside where the system has no observation.
    pub(super) struct Answers {
        pub(super) touch_geometry: Answer<NativeTouchGeometry>,
        /// Milliseconds, as are both long-press answers.
        pub(super) double_tap: Answer<i32>,
        /// The secure setting, `None` while it is unset or withheld.
        pub(super) long_press_setting: Answer<Option<i32>>,
        /// What `ViewConfiguration` holds: a copy of the setting the system pushes to the app
        /// separately, which can still be old when the setting's observer fires.
        pub(super) long_press_pushed: Answer<i32>,
        pub(super) text_weight: Answer<Option<TextWeightPreference>>,
        pub(super) duration_scale: Answer<f64>,
        pub(super) haptics: Answer<bool>,
        /// BCP 47 tags, comma-separated.
        pub(super) language_tags: Answer<String>,
        pub(super) high_text: Answer<Option<bool>>,
        /// `UiModeManager.getContrast`.
        pub(super) contrast_level: Answer<Option<f32>>,
        pub(super) first_weekday: Answer<Option<Weekday>>,
        pub(super) hour_cycle: Answer<HourCycle>,
        pub(super) numbering: Answer<Option<NumberingSystem>>,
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
            sample.take("touch geometry", self.touch_geometry, |values, geometry| {
                Ok(gestures(values, |held| {
                    held.with_native_touch_geometry(geometry)
                }))
            });
            sample.take("double-tap timeout", self.double_tap, |values, timeout| {
                let timeout = timeout_of(timeout)?;
                Ok(gestures(values, |held| {
                    held.with_double_tap_interval(timeout)
                }))
            });
            let long_press = match self.long_press_setting {
                Ok(Some(set)) => Ok(set),
                Ok(None) => self.long_press_pushed,
                Err(error) => Err(error),
            };
            sample.take("long-press timeout", long_press, |values, timeout| {
                let timeout = timeout_of(timeout)?;
                Ok(gestures(values, |held| {
                    held.with_long_press_timeout(timeout)
                }))
            });
            sample.take("text weight", self.text_weight, |values, weight| {
                amend(values, |parts| parts.text_weight = weight)
            });
            sample.take("motion", self.duration_scale, |values, scale| {
                MotionPreference::from_duration_scale(scale)
                    .map(|motion| values.with_motion(motion))
                    .map_err(unread)
            });
            sample.take("haptics", self.haptics, |values, on| {
                Ok(values.with_haptics(on))
            });
            sample.take("locales", self.language_tags, |values, tags| {
                let locales = locales::from_language_tags(tags.split(','));
                amend(values, |parts| parts.locales = locales.map(Into::into))
            });
            let contrast = decided_contrast(self.contrast_level, self.high_text);
            sample.take("high contrast", contrast, |values, high| {
                amend(values, |parts| parts.high_contrast = high)
            });
            sample.take("first weekday", self.first_weekday, |values, day| {
                amend(values, |parts| parts.regional.first_weekday = day)
            });
            sample.take("hour cycle", self.hour_cycle, |values, cycle| {
                amend(values, |parts| parts.regional.hour_cycle = Some(cycle))
            });
            sample.take("numbering system", self.numbering, |values, numbering| {
                amend(values, |parts| parts.regional.numbering = numbering)
            });
            sample.take("energy saver", self.energy_saver, |values, saves| {
                Ok(values.with_energy_saver(saves))
            });
            sample
        }
    }

    /// High contrast from two answers: one that asks for more decides it alone, whether or not the
    /// other could be read.
    fn decided_contrast(
        level: Answer<Option<f32>>,
        high_text: Answer<Option<bool>>,
    ) -> Answer<Option<bool>> {
        let read = high_contrast(
            level.as_ref().ok().copied().flatten(),
            high_text.as_ref().ok().copied().flatten(),
        );
        if read == Some(true) {
            return Ok(read);
        }
        level?;
        high_text?;
        Ok(read)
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

        use super::*;

        /// Every question answered, with values that differ from none and from each other's
        /// in [`other`].
        fn first() -> Answers {
            Answers {
                touch_geometry: Ok(slop(8)),
                double_tap: Ok(300),
                long_press_setting: Ok(Some(400)),
                long_press_pushed: Err(unread("not asked for while the setting decides")),
                text_weight: Ok(Some(TextWeightPreference::from_adjustment(300))),
                duration_scale: Ok(0.0),
                haptics: Ok(true),
                language_tags: Ok("de-DE,fr-FR".to_owned()),
                high_text: Ok(None),
                contrast_level: Ok(Some(1.0)),
                first_weekday: Ok(Some(Weekday::Monday)),
                hour_cycle: Ok(HourCycle::H23),
                numbering: NumberingSystem::try_new("arab").map(Some).map_err(unread),
                energy_saver: Ok(Some(true)),
            }
        }

        fn other() -> Answers {
            Answers {
                touch_geometry: Ok(slop(16)),
                double_tap: Ok(500),
                long_press_setting: Ok(None),
                long_press_pushed: Ok(1000),
                text_weight: Ok(None),
                duration_scale: Ok(1.0),
                haptics: Ok(false),
                language_tags: Ok(String::new()),
                high_text: Ok(None),
                contrast_level: Ok(None),
                first_weekday: Ok(None),
                hour_cycle: Ok(HourCycle::H12),
                numbering: Ok(None),
                energy_saver: Ok(None),
            }
        }

        fn slop(pixels: i32) -> NativeTouchGeometry {
            let ratio = DevicePixelRatio::try_new(2.0).expect("a ratio");
            NativeTouchGeometry::try_new(pixels, 100, 50, 8000, ratio).expect("a geometry")
        }

        /// The values of `answers` over `before`, and what they left unread.
        fn read(
            answers: Answers,
            before: Option<&SystemPreferences>,
        ) -> (SystemPreferences, Option<String>) {
            answers.over(before).told().expect("some answer was read")
        }

        /// One answer that fails, whichever it is, keeps its own value and no other: the read is
        /// owed again, and an answer that says "no observation" takes the old one back.
        #[test]
        fn an_answer_that_fails_keeps_its_value_and_lets_the_others_change() {
            let (before, unread_first) = read(first(), None);
            assert_eq!(unread_first, None);
            let (after, unread_after) = read(other(), Some(&before));
            assert_eq!(unread_after, None);
            let after = after.into_parts();
            assert_eq!(after.text_weight, None, "withdrawn");
            assert_eq!(after.locales, None, "withdrawn");
            assert_eq!(after.high_contrast, None, "withdrawn");
            assert_eq!(after.energy_saver, None, "withdrawn");
            assert_eq!(after.regional.first_weekday, None, "withdrawn");
            assert_eq!(after.regional.numbering, None, "withdrawn");

            macro_rules! kept {
                ($($answer:ident: $($field:ident).+),+ $(,)?) => {$({
                    let mut answers = other();
                    answers.$answer = Err(unread("asked in vain"));
                    let (values, missed) = read(answers, Some(&before));
                    let missed = missed.expect(stringify!($answer));
                    assert!(missed.contains("asked in vain"), "{missed}");
                    let mut expected = after.clone();
                    let held = before.clone().into_parts().$($field).+;
                    assert_ne!(held, expected.$($field).+, stringify!($answer));
                    expected.$($field).+ = held;
                    assert_eq!(values.into_parts(), expected, stringify!($answer));
                })+};
            }
            kept! {
                touch_geometry: gestures.native_touch_geometry,
                double_tap: gestures.double_tap_interval,
                long_press_setting: gestures.long_press_timeout,
                long_press_pushed: gestures.long_press_timeout,
                text_weight: text_weight,
                duration_scale: motion,
                haptics: haptics,
                language_tags: locales,
                high_text: high_contrast,
                contrast_level: high_contrast,
                first_weekday: regional.first_weekday,
                hour_cycle: regional.hour_cycle,
                numbering: regional.numbering,
                energy_saver: energy_saver,
            }
        }

        /// A setting that asks for more contrast is heard while the other cannot be read, and one
        /// that does not is no answer for both.
        #[test]
        fn one_contrast_answer_that_asks_for_more_decides_alone() {
            let failed = || unread("asked in vain");
            for (level, high_text, decided) in [
                (Err(failed()), Ok(Some(true)), true),
                (Ok(Some(0.5)), Err(failed()), true),
                (Err(failed()), Ok(Some(false)), false),
                (Ok(Some(0.0)), Err(failed()), false),
            ] {
                let answer = decided_contrast(level, high_text);
                assert_eq!(answer.ok(), decided.then_some(Some(true)));
            }
        }

        /// The first read holds what was read, and one that read nothing is a failed read, not a
        /// snapshot of the values before.
        #[test]
        fn a_read_that_told_nothing_is_a_failed_one() {
            let failed = || unread("asked in vain");
            let nothing = || Answers {
                touch_geometry: Err(failed()),
                double_tap: Err(failed()),
                long_press_setting: Err(failed()),
                long_press_pushed: Err(failed()),
                text_weight: Err(failed()),
                duration_scale: Err(failed()),
                haptics: Err(failed()),
                language_tags: Err(failed()),
                high_text: Err(failed()),
                contrast_level: Err(failed()),
                first_weekday: Err(failed()),
                hour_cycle: Err(failed()),
                numbering: Err(failed()),
                energy_saver: Err(failed()),
            };
            let (before, _) = read(first(), None);
            assert!(nothing().over(None).told().is_err());
            assert!(nothing().over(Some(&before)).told().is_err());

            let cold = Answers {
                haptics: Ok(false),
                ..nothing()
            };
            let (values, missed) = read(cold, None);
            assert_eq!(values, SystemPreferences::default().with_haptics(false));
            assert!(missed.is_some_and(|missed| missed.contains("energy saver: ")));
        }

        /// A timeout no duration holds, or a scale that is none, is as unread as one that failed.
        #[test]
        fn an_answer_the_snapshot_refuses_is_unread() {
            let (before, _) = read(first(), None);
            for (refused, value) in [
                (
                    Answers {
                        double_tap: Ok(-1),
                        ..first()
                    },
                    "double-tap timeout",
                ),
                (
                    Answers {
                        long_press_setting: Ok(Some(-1)),
                        ..first()
                    },
                    "long-press timeout",
                ),
                (
                    Answers {
                        duration_scale: Ok(f64::NAN),
                        ..first()
                    },
                    "motion",
                ),
            ] {
                let (values, missed) = read(refused, Some(&before));
                assert_eq!(values, before);
                assert!(missed.is_some_and(|missed| missed.starts_with(value)));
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
