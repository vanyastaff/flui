//! Android clipboard (`ClipboardManager`), reached through JNI.
//!
//! Every call goes through the process's clipboard thread
//! ([`lane::thread`](super::lane::thread)): each is a binder call that carries
//! the whole clip, and a picture is another application's to give. The
//! manager posts to the Java main thread itself, so any thread may call it.
//!
//! - **A read** takes the clip once (`FluiClip`) and answers the first format
//!   asked for that it holds ([`formats`]): the items' text, joined, their
//!   markup and their URIs are in it, and a picture is the bytes behind a
//!   `content:` URI whose provider gives them as that type. A text read asks
//!   no provider: `coerceToText` would open another application's stream and
//!   read all of it before any size is known. From Android 10 a read answers
//!   `Ok(None)` unless the application has input focus, and from Android 13
//!   the system shows its own notice on a read: both are the system's policy,
//!   not a failure.
//! - **A write** puts the text, the markup and the URIs into one clip. A clip
//!   holds no other bytes, so a picture goes into a file of the application's
//!   cache ([`copies`]) and its URI into the clip; `FluiClips` serves it, after
//!   the application was closed too. An APK whose manifest declares no
//!   `FluiClips` writes the rest without it.
//!
//! A failed call is logged; a read answers [`ClipboardError::Unavailable`],
//! and a write writes nothing and answers it too. A write where the activity
//! has no clipboard service answers [`ClipboardError::Gone`]: no retry gives
//! it one.

#[cfg(not(target_arch = "wasm32"))]
mod copies;
mod formats;

#[cfg(target_os = "android")]
use std::{cell::OnceCell, time::Duration};

#[cfg(target_os = "android")]
use android_activity::AndroidApp;
#[cfg(target_os = "android")]
use flui_platform::{
    ClipboardAsk, ClipboardError, ClipboardPayloadRead, ClipboardRead, ClipboardWrite,
    ClipboardWritten, Concealment, ExpiryClearing, capability::Resolver, transfer::Mime,
};
#[cfg(target_os = "android")]
use jni::objects::JObject;

#[cfg(target_os = "android")]
use crate::android_sdk::android::content::{
    ClipData, ClipDescriptionApi24, ClipboardManager, ClipboardManagerApi28, Context,
};
#[cfg(target_os = "android")]
use crate::android_sdk::android::os::{BaseBundle, PersistableBundle};

#[cfg(target_os = "android")]
use self::copies::{Copy, ServedCopies};
#[cfg(target_os = "android")]
use self::formats::{ClipParts, ClipReply, Content, Media, PrimaryClip, Readers, parts_of};
#[cfg(target_os = "android")]
use super::lane::{PayloadRead, ServedClipboard, thread::QueuedClipboard};
#[cfg(target_os = "android")]
use crate::host::{
    ClearDecision, ExpiredClear, ExpiredEntry, ExpiringRecord, MAX_TEXT, NativeClipboard,
    admit_text, host_text,
};
#[cfg(target_os = "android")]
use crate::owner::android::activity::with_activity;
#[cfg(target_os = "android")]
use crate::owner::android::java_clip::{CountedRead, JavaClip, clip_data, served_copies};
#[cfg(target_os = "android")]
use crate::version::gate::android::{AndroidApi, ClearPrimaryClip, ClipExtras};

/// The system clipboard of the Activity the application runs in.
///
/// An expiring write's clip carries, beside `EXTRA_IS_SENSITIVE`, this
/// clipboard's writer mark and the entry's number in its description's
/// extras (ADR-0363). The clear reads the primary clip's description and
/// clears only while both still match: two binder calls, so a copy another
/// application makes between them is cleared with the entry; every other
/// later copy carries other extras. From Android 10 the system hands an
/// application without input focus no description, and the clear answers
/// [`ExpiredClear::Unseen`] rather than guess.
#[cfg(target_os = "android")]
pub(crate) struct AndroidClipboard {
    /// The running system's level: whether a clip carries extras.
    api: AndroidApi,
    requests: QueuedClipboard,
}

#[cfg(target_os = "android")]
impl std::fmt::Debug for AndroidClipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AndroidClipboard").finish_non_exhaustive()
    }
}

#[cfg(target_os = "android")]
impl AndroidClipboard {
    pub(crate) fn new(app: AndroidApp, api: AndroidApi) -> Self {
        Self {
            api,
            requests: QueuedClipboard::new(SystemClipboard {
                app,
                api,
                writer: writer_mark(),
                expiring: ExpiringRecord::default(),
                readers: Readers::default(),
                copies: OnceCell::new(),
            }),
        }
    }
}

#[cfg(target_os = "android")]
impl NativeClipboard for AndroidClipboard {
    fn read_text(&self, answer: Resolver<ClipboardRead>) {
        self.requests.read_text(answer);
    }

    fn read(&self, ask: ClipboardAsk, answer: Resolver<ClipboardPayloadRead>) {
        self.requests.read(ask, answer);
    }

    fn write(&self, write: ClipboardWrite, answer: Resolver<ClipboardWritten>) {
        self.requests.write(write, answer);
    }

    /// A concealed write carries `ClipDescription.EXTRA_IS_SENSITIVE`, which
    /// the system's copy preview and keyboards that read it honour; below
    /// API 24 a clip carries no extras.
    fn concealment(&self) -> Concealment {
        if self.api.since::<ClipExtras>().is_some() {
            Concealment::HintOnly
        } else {
            Concealment::Unavailable
        }
    }

    /// From API 24 a clip carries the marks the clear compares. From Android
    /// 10 only the application with input focus sees the clipboard, so a
    /// time that comes in the background clears when the application is next
    /// in front; Android gives an application no notice of the screen
    /// locking.
    fn expiry_clearing(&self) -> ExpiryClearing {
        if self.api.since::<ClipExtras>().is_some() {
            ExpiryClearing::AtTimeOrInFront
        } else {
            ExpiryClearing::Unavailable
        }
    }

    fn clear_expired(&self, entry: ExpiredEntry, answer: Resolver<ExpiredClear>) {
        self.requests.clear_expired(entry, answer);
    }

    fn clear_expired_before_exit(&self, within: Duration) -> ExpiredClear {
        self.requests.clear_expired_before_exit(within)
    }
}

/// `ClipboardManager` as the clipboard thread works it.
#[cfg(target_os = "android")]
struct SystemClipboard {
    app: AndroidApp,
    /// Whether a clip carries extras, and whether the manager clears its
    /// primary clip.
    api: AndroidApi,
    /// A number this clipboard alone marks its expiring clips with, so an
    /// entry number another process's FLUI application wrote is not ours.
    writer: i64,
    /// The last expiring entry this clipboard landed, with the marks its clip
    /// carries.
    expiring: ExpiringRecord<ClipMarks>,
    /// The threads that read other applications' pictures.
    readers: Readers,
    /// The copies `FluiClips` serves for this application, once a request
    /// asked; `None` where the manifest declares no such provider.
    copies: OnceCell<Option<ServedCopies>>,
}

/// The marks an expiring clip carries in its description's extras: the
/// writer and the entry. A clip without them reads as zeros.
#[cfg(target_os = "android")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClipMarks {
    writer: i64,
    entry: i64,
}

/// A writer mark no other process is likely to draw: the process's random
/// hash seed, never zero (a clip without the mark reads zero).
#[cfg(target_os = "android")]
fn writer_mark() -> i64 {
    use std::hash::{BuildHasher as _, Hasher as _};
    let mut hasher = std::hash::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    i64::from_ne_bytes(hasher.finish().to_ne_bytes()) | 1
}

/// `context.getSystemService("clipboard")`, the `ClipboardManager`.
#[cfg(target_os = "android")]
fn clipboard_manager<'local>(
    env: &mut jni::Env<'local>,
    context: &JObject<'_>,
) -> jni::errors::Result<JObject<'local>> {
    let name = env.new_string("clipboard")?;
    env.as_cast::<Context<'_>>(context)?
        .get_system_service(env, &name)
}

/// What `read` found, or [`ClipboardError::Unavailable`] and a line in the log
/// where the call failed.
#[cfg(target_os = "android")]
fn clip_reply<T>(read: Result<CountedRead<T>, String>, limit: u64) -> ClipReply<T> {
    match read {
        Ok(CountedRead::Whole(whole)) => ClipReply::Whole(whole),
        Ok(CountedRead::Stopped(None)) => ClipReply::Absent,
        Ok(CountedRead::Stopped(Some(len))) if len > limit => ClipReply::Past(len),
        Ok(CountedRead::Stopped(Some(_))) => ClipReply::Failed,
        Err(error) => {
            tracing::warn!(target: "flui_native::android", %error, "a clipboard read failed");
            ClipReply::Failed
        }
    }
}

/// `FluiClip` answers text as UTF-8; anything else is a defect of one side,
/// which no retry changes.
#[cfg(target_os = "android")]
fn utf8(bytes: ClipReply<Vec<u8>>) -> ClipReply<String> {
    match bytes {
        ClipReply::Whole(bytes) => {
            String::from_utf8(bytes).map_or(ClipReply::Failed, ClipReply::Whole)
        }
        ClipReply::Absent => ClipReply::Absent,
        ClipReply::Past(len) => ClipReply::Past(len),
        ClipReply::Failed => ClipReply::Failed,
    }
}

#[cfg(target_os = "android")]
impl PrimaryClip for JavaClip {
    fn text(&self, limit: u64) -> ClipReply<String> {
        utf8(clip_reply(Self::text(self, false, limit), limit))
    }

    fn html(&self, limit: u64) -> ClipReply<String> {
        utf8(clip_reply(Self::text(self, true, limit), limit))
    }

    fn uris(&self, limit: u64) -> ClipReply<Vec<String>> {
        clip_reply(Self::uris(self, limit), limit)
    }

    fn content(&self) -> Content {
        Self::content(self).map_or_else(
            |error| {
                tracing::warn!(target: "flui_native::android", %error, "a clip's URIs were not read");
                Content::None
            },
            Content::of,
        )
    }

    fn bytes(&self, mime: &Mime, limit: u64) -> ClipReply<Vec<u8>> {
        clip_reply(Self::bytes(self, mime.as_str(), limit), limit)
    }

    fn cancel(&self) {
        Self::cancel(self);
    }
}

#[cfg(target_os = "android")]
impl SystemClipboard {
    /// The clipboard's clip now, `None` where it is empty or not shown to
    /// this application. A clip that no longer names this application's copy
    /// lets go of its files.
    fn clip(&mut self) -> Result<Option<JavaClip>, ClipboardError> {
        let clip = JavaClip::primary(&self.app).map_err(|error| {
            tracing::warn!(target: "flui_native::android", %error, "clipboard read failed");
            ClipboardError::Unavailable
        })?;
        if let (Some(clip), Ok(Some(copies))) = (&clip, self.copies())
            && copies.is_curious()
        {
            match PrimaryClip::uris(clip, MAX_TEXT as u64) {
                ClipReply::Whole(uris) => copies.seen(&uris),
                ClipReply::Absent => copies.seen(&[]),
                ClipReply::Past(_) | ClipReply::Failed => {}
            }
        }
        Ok(clip)
    }

    /// The application's copies, `None` where its manifest declares no
    /// provider to serve them; asked until Android answered once.
    fn copies(&mut self) -> Result<Option<&mut ServedCopies>, ClipboardError> {
        if self.copies.get().is_none() {
            let served = with_activity(&self.app, served_copies).map_err(|error| {
                tracing::warn!(target: "flui_native::android", %error, "FluiClips cannot be asked");
                ClipboardError::Unavailable
            })?;
            let served_copies =
                served.map(|(folder, authority)| ServedCopies::new(folder.into(), authority));
            let _ = self.copies.set(served_copies);
        }
        Ok(self.copies.get_mut().and_then(Option::as_mut))
    }

    /// The files of `media`, their URIs and types added to `parts`; `None`
    /// where there are none to serve.
    fn stored(
        &mut self,
        parts: &mut ClipParts,
        media: &[Media],
    ) -> Result<Option<Copy>, ClipboardError> {
        if media.is_empty() {
            return Ok(None);
        }
        let Some(copies) = self.copies()? else {
            tracing::warn!(
                formats = media.len(),
                "a copy went without its pictures: the manifest declares no FluiClips provider"
            );
            return Ok(None);
        };
        let copy = copies.store(media).map_err(|error| {
            tracing::warn!(%error, "a copied picture was not written");
            ClipboardError::Unavailable
        })?;
        if !copy.types.is_empty() {
            // First, so that it stands in the text's item as a form of it.
            parts.uris.insert(0, copy.uri.clone());
            parts.mime_types.extend(copy.types.iter().cloned());
        }
        Ok(Some(copy))
    }
}

#[cfg(target_os = "android")]
impl ServedClipboard for SystemClipboard {
    fn read_text(&mut self) -> ClipboardRead {
        let Some(clip) = self.clip()? else {
            return Ok(None);
        };
        match PrimaryClip::text(&clip, MAX_TEXT as u64) {
            ClipReply::Whole(text) => host_text(text),
            ClipReply::Absent => Ok(None),
            ClipReply::Past(len) => {
                admit_text(usize::try_from(len).unwrap_or(usize::MAX))?;
                Err(ClipboardError::TooLarge)
            }
            ClipReply::Failed => Err(ClipboardError::Unavailable),
        }
    }

    fn read(&mut self, ask: &ClipboardAsk) -> PayloadRead {
        match self.clip() {
            Ok(Some(clip)) => self.readers.read(clip, ask),
            Ok(None) => Ok(None).into(),
            Err(error) => Err(error).into(),
        }
    }

    fn write(&mut self, write: ClipboardWrite) -> ClipboardWritten {
        // Below the gate the write cannot carry the extra: it is an ordinary
        // one, as `concealment` says, and an expiring one is not cleared, as
        // `expiry_clearing` says.
        let extras = self.api.since::<ClipExtras>().is_some();
        let sensitive = write.is_concealed() && extras;
        let entry = write.entry().filter(|_| extras);
        let marks = entry.map(|entry| ClipMarks {
            writer: self.writer,
            entry: i64::from_ne_bytes(entry.get().to_ne_bytes()),
        });
        let (text, beside) = write.into_parts();
        let (mut parts, media) = parts_of(text, beside);
        let copy = self.stored(&mut parts, &media)?;
        if parts.text.is_none() && parts.html.is_none() && parts.uris.is_empty() {
            // Nothing asked for can be served: the clip that is there stays.
            if let (Some(copy), Ok(Some(copies))) = (&copy, self.copies()) {
                copies.refused(copy);
            }
            return Err(ClipboardError::Unavailable);
        }
        let written = with_activity(&self.app, |env, activity| {
            let manager = clipboard_manager(env, activity)?;
            if manager.is_null() {
                // The system has no clipboard service for this activity, and
                // no retry will give it one.
                return Ok(Err(ClipboardError::Gone));
            }
            let clip = clip_data(
                env,
                activity,
                &parts.mime_types,
                parts.text.as_deref(),
                parts.html.as_deref(),
                &parts.uris,
            )?;
            let clip = env.cast_local::<ClipData<'_>>(clip)?;
            if sensitive {
                mark_sensitive(env, &clip, marks)?;
            }
            env.as_cast::<ClipboardManager<'_>>(&manager)?
                .set_primary_clip(env, &clip)?;
            Ok(Ok(()))
        });
        let written = written.unwrap_or_else(|error| {
            tracing::warn!(
                target: "flui_native::android",
                %error,
                "clipboard write failed"
            );
            Err(ClipboardError::Unavailable)
        });
        if written.is_ok() {
            self.expiring
                .landed(entry, marks.unwrap_or(ClipMarks::NONE));
            if let Ok(Some(copies)) = self.copies() {
                copies.landed(copy, entry);
            }
        } else if let (Some(copy), Ok(Some(copies))) = (copy, self.copies()) {
            copies.refused(&copy);
        }
        written
    }

    /// The description is read and the clip cleared in two binder calls (see
    /// the type's docs).
    fn clear_expired(&mut self, entry: ExpiredEntry) -> ExpiredClear {
        if self.api.since::<ClipExtras>().is_none() {
            return ExpiredClear::Unsupported;
        }
        if let Ok(Some(copies)) = self.copies() {
            // Whatever the clipboard holds by now: the secret's time came.
            copies.expired(entry);
        }
        let clears = self.api.since::<ClearPrimaryClip>().is_some();
        let expiring = &mut self.expiring;
        let cleared = with_activity(&self.app, |env, activity| {
            let manager = clipboard_manager(env, activity)?;
            if manager.is_null() {
                return Ok(ExpiredClear::Failed(ClipboardError::Gone));
            }
            let Some(marks) = primary_marks(env, &manager)? else {
                return Ok(ExpiredClear::Unseen);
            };
            let decision = expiring.decide(entry, &marks);
            match decision {
                ClearDecision::NotHeld => return Ok(ExpiredClear::NotHeld),
                ClearDecision::Clear => {}
            }
            if clears {
                env.as_cast::<ClipboardManagerApi28<'_>>(&manager)?
                    .clear_primary_clip(env)?;
            } else {
                // Before API 28 the manager has no clear: an empty clip
                // takes the entry's place.
                let empty = env.new_string("")?;
                let clip = ClipData::new_plain_text(env, &empty, &empty)?;
                env.as_cast::<ClipboardManager<'_>>(&manager)?
                    .set_primary_clip(env, &clip)?;
            }
            // Forgotten once the clear succeeded, so a failed one keeps the
            // entry for its retry. The system tells clip listeners through
            // the main looper, never inside the call, so no write lands here.
            expiring.landed(None, ClipMarks::NONE);
            Ok(ExpiredClear::Cleared)
        });
        cleared.unwrap_or_else(|error| {
            tracing::warn!(
                target: "flui_native::android",
                %error,
                "an expired clipboard entry could not be cleared"
            );
            ExpiredClear::Failed(ClipboardError::Unavailable)
        })
    }
}

#[cfg(target_os = "android")]
impl ClipMarks {
    /// What a clip without the marks reads as.
    const NONE: Self = Self {
        writer: 0,
        entry: 0,
    };
}

/// The marks the primary clip's description carries, zeros for a clip
/// without them or without extras; `None` when the system hands this
/// application no description (none on the clipboard, or no input focus
/// from Android 10), so whether the entry is still there cannot be told.
#[cfg(target_os = "android")]
fn primary_marks(
    env: &mut jni::Env<'_>,
    manager: &JObject<'_>,
) -> jni::errors::Result<Option<ClipMarks>> {
    let description = env
        .as_cast::<ClipboardManager<'_>>(manager)?
        .get_primary_clip_description(env)?;
    if description.is_null() {
        return Ok(None);
    }
    let extras = env
        .as_cast::<ClipDescriptionApi24<'_>>(&description)?
        .get_extras(env)?;
    if extras.is_null() {
        return Ok(Some(ClipMarks::NONE));
    }
    let extras = AsRef::<BaseBundle<'_>>::as_ref(&extras);
    let mut mark = |key: &str| -> jni::errors::Result<i64> {
        let key = env.new_string(key)?;
        extras.get_long(env, &key, 0)
    };
    Ok(Some(ClipMarks {
        writer: mark(WRITER_EXTRA)?,
        entry: mark(ENTRY_EXTRA)?,
    }))
}

/// Mark `clip` sensitive: `ClipDescription.EXTRA_IS_SENSITIVE` in its
/// description's extras (ADR-0152 §6), and, for an expiring write, `marks`
/// beside it (ADR-0363). The sensitive key is the constant's value, which a
/// system before API 33 does not name but keyboards read all the same. A
/// clip that could not be marked is not written: the error ends the write
/// before `setPrimaryClip`.
#[cfg(target_os = "android")]
fn mark_sensitive(
    env: &mut jni::Env<'_>,
    clip: &ClipData<'_>,
    marks: Option<ClipMarks>,
) -> jni::errors::Result<()> {
    let description = clip.get_description(env)?;
    let extras = PersistableBundle::new(env)?;
    let bundle = AsRef::<BaseBundle<'_>>::as_ref(&extras);
    let key = env.new_string(SENSITIVE_EXTRA)?;
    bundle.put_boolean(env, &key, true)?;
    if let Some(marks) = marks {
        for (name, value) in [(WRITER_EXTRA, marks.writer), (ENTRY_EXTRA, marks.entry)] {
            let name = env.new_string(name)?;
            bundle.put_long(env, &name, value)?;
        }
    }
    env.as_cast::<ClipDescriptionApi24<'_>>(&description)?
        .set_extras(env, &extras)?;
    Ok(())
}

/// `ClipDescription.EXTRA_IS_SENSITIVE`.
#[cfg(target_os = "android")]
const SENSITIVE_EXTRA: &str = "android.content.extra.IS_SENSITIVE";

/// The extra naming the clipboard that wrote an expiring clip.
#[cfg(target_os = "android")]
const WRITER_EXTRA: &str = "dev.flui.clipboard.writer";

/// The extra naming an expiring clip's entry.
#[cfg(target_os = "android")]
const ENTRY_EXTRA: &str = "dev.flui.clipboard.entry";

#[cfg(test)]
mod tests {
    use super::formats::Content;
    use crate::host::MAX_TEXT;
    use crate::owner::android::java_host::java_source;

    /// A paste on the Java side takes the same text a read does, within the
    /// same limit: no class coerces an item to text, which reads a URI's
    /// content from its provider on the Java main thread, and the paste's
    /// limit is the read's. A read by format opens no URI but another
    /// application's `content:` one.
    #[test]
    fn a_java_paste_reads_no_provider_and_holds_the_reads_limit() {
        for class in [
            "dev.flui.platform.FluiClip",
            "dev.flui.platform.FluiClips",
            "dev.flui.platform.FluiView",
            "dev.flui.platform.FluiInputConnection",
            "dev.flui.platform.FluiContentReceiver",
            "dev.flui.platform.FluiHost",
            "dev.flui.platform.FluiActivity",
            "dev.flui.platform.FluiKeyboardMotion",
            "dev.flui.platform.FluiReaderFrame",
        ] {
            let source = java_source(class);
            assert!(!source.contains("coerceToText("), "{class} coerces an item");
        }
        let clip = java_source("dev.flui.platform.FluiClip");
        let asked = clip.find("if (!isOpened(uri)) {").expect("a rule");
        let opened = clip.find(".openTypedAssetFileDescriptor(").expect("a read");
        assert!(asked < opened, "a URI is judged before it is opened");
        for stated in [
            "if (uri == null || !\"content\".equals(uri.getScheme()) || uri.getAuthority() == null) {",
            "if (provider.equals(FluiClips.authority())) {",
            &format!("static final int NO_CONTENT = {};", Content::NONE),
            &format!("static final int OWN_CONTENT = {};", Content::OWN),
            "if (info == null || !context.getPackageName().equals(info.packageName)) {",
            "return info.exported && info.readPermission == null && info.pathPermissions == null;",
        ] {
            assert!(clip.contains(stated), "{stated:?} in FluiClip");
        }
        let view = java_source("dev.flui.platform.FluiView");
        let stated = format!("static final int MAX_PASTED_BYTES = {MAX_TEXT};");
        assert!(view.contains(&stated), "{stated:?} in FluiView");
        let receiver = java_source("dev.flui.platform.FluiContentReceiver");
        assert!(receiver.contains("FluiView.clipText(clip)"), "{receiver}");
        let connection = java_source("dev.flui.platform.FluiInputConnection");
        assert!(
            !connection.contains("ClipboardManager"),
            "FluiInputConnection routes context-menu edits through FluiView.editCommand: {connection}"
        );
        assert!(
            connection.contains("view.editCommand("),
            "FluiInputConnection must route context-menu actions through editCommand: {connection}"
        );
    }
}
