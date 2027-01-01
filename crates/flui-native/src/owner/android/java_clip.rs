//! `FluiClip`, the Java side of a clip another application made, and the
//! calls that read one: the clipboard's own clip ([`JavaClip`]), and what the
//! view's reads of a dropped one share with it.

use android_activity::AndroidApp;
use jni::objects::{Global, JByteArray, JClass, JLongArray, JObject, JObjectArray, JString};
use jni::{Env, JValue, jni_sig, jni_str};

use super::activity::with_activity;
use super::java_host::load_class;
use crate::android_sdk::android::content::Context;

/// The binary name of the class that reads a clip.
const CLIP_CLASS: &str = "dev.flui.platform.FluiClip";

/// The binary name of the provider that serves what the application copied.
const CLIPS_CLASS: &str = "dev.flui.platform.FluiClips";

/// What a counted read answered.
#[derive(Debug)]
pub(crate) enum CountedRead<T> {
    /// What was asked for, within the limit.
    Whole(T),
    /// Nothing, and what the read counted: a length past the limit, less than
    /// it where the read failed, and `None` where there was nothing to read
    /// (`FluiClip.ABSENT`).
    Stopped(Option<u64>),
}

/// Run `read` with the limit and the array it counts into, and answer what it
/// returned, or what it counted where it returned null.
pub(crate) fn counted<T>(
    env: &mut Env<'_>,
    limit: u64,
    read: impl FnOnce(&mut Env<'_>, JValue<'_>, JValue<'_>) -> jni::errors::Result<Option<T>>,
) -> jni::errors::Result<CountedRead<T>> {
    let count: JLongArray<'_> = env.new_long_array(1)?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    if let Some(whole) = read(env, JValue::Long(limit), JValue::Object(&count))? {
        return Ok(CountedRead::Whole(whole));
    }
    let mut counted = [0_i64];
    count.get_region(env, 0, &mut counted)?;
    Ok(CountedRead::Stopped(u64::try_from(counted[0]).ok()))
}

/// The bytes of a `byte[]`; `None` for null.
pub(crate) fn bytes_of(
    env: &mut Env<'_>,
    bytes: JObject<'_>,
) -> jni::errors::Result<Option<Vec<u8>>> {
    if bytes.is_null() {
        return Ok(None);
    }
    let bytes = env.cast_local::<JByteArray<'_>>(bytes)?;
    let copied = env.convert_byte_array(&bytes);
    env.delete_local_ref(bytes);
    copied.map(Some)
}

/// The strings of a `String[]`, a null among them left out; `None` for null.
pub(crate) fn strings_of(
    env: &mut Env<'_>,
    strings: JObject<'_>,
) -> jni::errors::Result<Option<Vec<String>>> {
    if strings.is_null() {
        return Ok(None);
    }
    let strings = env.cast_local::<JObjectArray<'_>>(strings)?;
    let len = strings.len(env)?;
    let mut out = Vec::with_capacity(len);
    for index in 0..len {
        let string = strings.get_element(env, index)?;
        let string = env.cast_local::<JString<'_>>(string)?;
        if !string.is_null() {
            out.push(string.try_to_string(env)?);
        }
        // One local reference at a time, however long the list.
        env.delete_local_ref(string);
    }
    Ok(Some(out))
}

/// A `String[]` of `values`.
pub(crate) fn string_array<'local>(
    env: &mut Env<'local>,
    values: &[String],
) -> jni::errors::Result<JObjectArray<'local>> {
    let array = env.new_object_array(
        i32::try_from(values.len()).unwrap_or(i32::MAX),
        jni_str!("java/lang/String"),
        JObject::null(),
    )?;
    for (index, value) in values.iter().enumerate() {
        let value = env.new_string(value)?;
        array.set_element(env, index, &value)?;
        env.delete_local_ref(value);
    }
    Ok(array)
}

/// `value` as a Java string; null for `None`.
pub(crate) fn nullable<'local>(
    env: &mut Env<'local>,
    value: Option<&str>,
) -> jni::errors::Result<JString<'local>> {
    match value {
        Some(value) => env.new_string(value),
        None => Ok(JString::null()),
    }
}

/// One of FLUI's classes, through the Activity's class loader.
fn class<'local>(
    env: &mut Env<'local>,
    activity: &JObject<'_>,
    name: &str,
) -> jni::errors::Result<JClass<'local>> {
    let loader = env
        .as_cast::<Context<'_>>(activity)?
        .get_class_loader(env)?;
    load_class(env, &loader, name)?.ok_or(jni::errors::Error::JavaException)
}

/// The clipboard's clip as it was when it was asked for ([`Self::primary`]),
/// which any thread may read.
pub(crate) struct JavaClip {
    app: AndroidApp,
    clip: Global<JObject<'static>>,
}

impl JavaClip {
    /// `FluiClip.primary`: `None` when the clipboard is empty, or the system
    /// shows this application none.
    ///
    /// # Errors
    ///
    /// Why the clipboard could not be asked.
    pub(crate) fn primary(app: &AndroidApp) -> Result<Option<Self>, String> {
        with_activity(app, |env, activity| {
            let class = class(env, activity, CLIP_CLASS)?;
            let clip = env
                .call_static_method(
                    &class,
                    jni_str!("primary"),
                    jni_sig!("(Landroid/content/Context;)Ldev/flui/platform/FluiClip;"),
                    &[JValue::Object(activity)],
                )?
                .l()?;
            if clip.is_null() {
                return Ok(None);
            }
            Ok(Some(Self {
                app: app.clone(),
                clip: env.new_global_ref(&clip)?,
            }))
        })
        .map_err(|error| error.to_string())
    }

    /// `FluiClip.text`: the items' text as UTF-8, or the first item's markup.
    ///
    /// # Errors
    ///
    /// Why the call failed.
    pub(crate) fn text(&self, html: bool, limit: u64) -> Result<CountedRead<Vec<u8>>, String> {
        self.read(limit, |env, clip, limit, count| {
            let text = env
                .call_method(
                    clip,
                    jni_str!("text"),
                    jni_sig!("(ZJ[J)[B"),
                    &[JValue::Bool(html), limit, count],
                )?
                .l()?;
            bytes_of(env, text)
        })
    }

    /// `FluiClip.uris`.
    ///
    /// # Errors
    ///
    /// Why the call failed.
    pub(crate) fn uris(&self, limit: u64) -> Result<CountedRead<Vec<String>>, String> {
        self.read(limit, |env, clip, limit, count| {
            let uris = env
                .call_method(
                    clip,
                    jni_str!("uris"),
                    jni_sig!("(J[J)[Ljava/lang/String;"),
                    &[limit, count],
                )?
                .l()?;
            strings_of(env, uris)
        })
    }

    /// `FluiClip.content`: whose bytes the clip's URIs name, as one of that
    /// class's constants.
    ///
    /// # Errors
    ///
    /// Why the call failed.
    pub(crate) fn content(&self) -> Result<i32, String> {
        with_activity(&self.app, |env, _| {
            env.call_method(&self.clip, jni_str!("content"), jni_sig!("()I"), &[])?
                .i()
        })
        .map_err(|error| error.to_string())
    }

    /// `FluiClip.bytes`, which another application's provider answers.
    ///
    /// # Errors
    ///
    /// Why the call failed.
    pub(crate) fn bytes(&self, mime: &str, limit: u64) -> Result<CountedRead<Vec<u8>>, String> {
        self.read(limit, |env, clip, limit, count| {
            let mime = env.new_string(mime)?;
            let bytes = env
                .call_method(
                    clip,
                    jni_str!("bytes"),
                    jni_sig!("(Ljava/lang/String;J[J)[B"),
                    &[JValue::Object(&mime), limit, count],
                )?
                .l()?;
            bytes_of(env, bytes)
        })
    }

    /// `FluiClip.cancel`: a [`Self::bytes`] under way on another thread stops.
    pub(crate) fn cancel(&self) {
        let cancelled = with_activity(&self.app, |env, _| {
            env.call_method(&self.clip, jni_str!("cancel"), jni_sig!("()V"), &[])
                .map(drop)
        });
        if let Err(error) = cancelled {
            tracing::warn!(target: "flui_native::android", %error, "a clipboard read was not cancelled");
        }
    }

    fn read<T>(
        &self,
        limit: u64,
        read: impl FnOnce(
            &mut Env<'_>,
            &JObject<'_>,
            JValue<'_>,
            JValue<'_>,
        ) -> jni::errors::Result<Option<T>>,
    ) -> Result<CountedRead<T>, String> {
        with_activity(&self.app, |env, _| {
            counted(env, limit, |env, limit, count| {
                read(env, self.clip.as_ref(), limit, count)
            })
        })
        .map_err(|error| error.to_string())
    }
}

/// `FluiClip.of`: the `ClipData` of what FLUI offers.
pub(crate) fn clip_data<'local>(
    env: &mut Env<'local>,
    activity: &JObject<'_>,
    mime_types: &[String],
    text: Option<&str>,
    html: Option<&str>,
    uris: &[String],
) -> jni::errors::Result<JObject<'local>> {
    let class = class(env, activity, CLIP_CLASS)?;
    let label = env.new_string("")?;
    let mime_types = string_array(env, mime_types)?;
    let text = nullable(env, text)?;
    let html = nullable(env, html)?;
    let uris = string_array(env, uris)?;
    env.call_static_method(
        &class,
        jni_str!("of"),
        jni_sig!(
            "(Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;)Landroid/content/ClipData;"
        ),
        &[
            JValue::Object(&label),
            JValue::Object(&mime_types),
            JValue::Object(&text),
            JValue::Object(&html),
            JValue::Object(&uris),
        ],
    )?
    .l()
}

/// The folder `FluiClips` serves the application's copies from and the
/// authority it does so under; `None` where the APK's manifest declares no
/// such provider.
pub(crate) fn served_copies(
    env: &mut Env<'_>,
    activity: &JObject<'_>,
) -> jni::errors::Result<Option<(String, String)>> {
    let class = class(env, activity, CLIPS_CLASS)?;
    let authority = env
        .call_static_method(
            &class,
            jni_str!("authority"),
            jni_sig!("()Ljava/lang/String;"),
            &[],
        )?
        .l()?;
    let authority = env.cast_local::<JString<'_>>(authority)?;
    if authority.is_null() {
        return Ok(None);
    }
    let folder = env
        .call_static_method(
            &class,
            jni_str!("folder"),
            jni_sig!("(Landroid/content/Context;)Ljava/lang/String;"),
            &[JValue::Object(activity)],
        )?
        .l()?;
    let folder = env.cast_local::<JString<'_>>(folder)?;
    Ok(Some((
        folder.try_to_string(env)?,
        authority.try_to_string(env)?,
    )))
}
