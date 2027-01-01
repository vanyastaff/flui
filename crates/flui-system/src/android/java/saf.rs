//! The Storage Access Framework: filling a picker's `Intent`, reading the
//! documents its answer names, and reading and writing each through the
//! application's content resolver, on a worker.

use std::fs::File;
use std::io::Write as _;
use std::os::fd::FromRawFd as _;
use std::sync::Arc;

use flui_platform::SystemFailure;
use flui_platform::capability::{IntentFrame, JniFrame};
use jni::objects::{Global, JObject, JObjectArray, JString};
use jni::{Env, jni_str};

use super::super::documents::{
    self, DocumentMetadata, DocumentPicker, Interrupt, LetGo, MAX_NAME_UNITS, NotOpened,
    PickedDocuments, PickerIntent,
};
use super::super::grants::DocumentReach;
use super::{
    Java, StringSetter, bounded_string, in_frame, is_a, put_string, string_array, thrown,
    with_string,
};
use crate::android_sdk::android::content::{ContentResolver, Intent, UriPermission};
use crate::android_sdk::android::database::Cursor;
use crate::android_sdk::android::net::Uri;
use crate::android_sdk::android::os::{CancellationSignal, ParcelFileDescriptor};
use crate::android_sdk::android::provider::DocumentsContract;
use crate::android_sdk::java::util::Collection;
use crate::dialog::DialogError;

/// [`DocumentPicker`] over the Storage Access Framework.
pub(crate) struct JavaPicker(pub(crate) Arc<Java>);

/// Fill `target`, the host's empty `Intent`, as `intent`.
fn fill_intent(
    env: &mut Env<'_>,
    target: &Intent<'_>,
    intent: &PickerIntent,
) -> jni::errors::Result<()> {
    let (action, mime_type) = match intent {
        PickerIntent::Open { mime_types, .. } => (
            "android.intent.action.OPEN_DOCUMENT",
            match mime_types.as_slice() {
                [only] => only.as_str(),
                _ => "*/*",
            },
        ),
        PickerIntent::Create { mime_type, .. } => {
            ("android.intent.action.CREATE_DOCUMENT", mime_type.as_str())
        }
    };
    with_string(env, target, StringSetter::Action, action)?;
    with_string(
        env,
        target,
        StringSetter::Category,
        "android.intent.category.OPENABLE",
    )?;
    with_string(env, target, StringSetter::Type, mime_type)?;
    match intent {
        PickerIntent::Open {
            mime_types,
            multiple,
        } => {
            if mime_types.len() > 1 {
                let extra = env.new_string("android.intent.extra.MIME_TYPES")?;
                let types = mime_types.iter().map(String::as_str).collect::<Vec<&str>>();
                let types = string_array(env, &types)?;
                target.put_extra2_string_1d(env, &extra, &types)?;
            }
            let extra = env.new_string("android.intent.extra.ALLOW_MULTIPLE")?;
            target.put_extra2_bool(env, &extra, *multiple)?;
        }
        PickerIntent::Create { name, .. } => {
            put_string(env, target, "android.intent.extra.TITLE", name.as_deref())?;
        }
    }
    Ok(())
}

/// The documents the answer `Intent` names, in the order it gives them: its
/// clip's items, or its data alone; `None` when it names more than `max`,
/// none of which is read.
fn picked_uris<'local>(
    env: &mut Env<'local>,
    answer: &Intent<'_>,
    max: usize,
) -> jni::errors::Result<Option<(JObjectArray<'local, Uri<'local>>, usize)>> {
    let clip = answer.get_clip_data(env)?;
    let items = if AsRef::<JObject<'_>>::as_ref(&clip).is_null() {
        0
    } else {
        clip.get_item_count(env)?
    };
    let Ok(items) = usize::try_from(items) else {
        return Ok(None);
    };
    if items == 0 {
        let uri = answer.get_data(env)?;
        let count = usize::from(!AsRef::<JObject<'_>>::as_ref(&uri).is_null());
        let uris = JObjectArray::<Uri<'_>>::new(env, 1, Uri::null())?;
        uris.set_element(env, 0, &uri)?;
        return Ok(Some((uris, count)));
    }
    if items > max {
        return Ok(None);
    }
    let uris = JObjectArray::<Uri<'_>>::new(env, items, Uri::null())?;
    let mut count = 0;
    for index in 0..items {
        let named = env.with_local_frame(4, |env| -> jni::errors::Result<bool> {
            let item = clip.get_item_at(env, i32::try_from(index).unwrap_or(i32::MAX))?;
            let uri = item.get_uri(env)?;
            if AsRef::<JObject<'_>>::as_ref(&uri).is_null() {
                return Ok(false);
            }
            uris.set_element(env, count, &uri)?;
            Ok(true)
        })?;
        count += usize::from(named);
    }
    Ok(Some((uris, count)))
}

impl DocumentPicker for JavaPicker {
    type Documents = JavaDocuments;

    fn mime_type_of(&self, extension: &str) -> Option<String> {
        self.0.mime_type_of(extension)
    }

    fn fill(&self, frame: IntentFrame, intent: &PickerIntent) -> bool {
        in_frame(frame.activity(), |env, _activity| {
            // SAFETY: the host lends its empty `Intent` with the frame, a
            // reference valid on this thread until its call returns.
            let target = unsafe { JObject::from_raw(env, frame.intent().cast()) };
            let target = env.as_cast::<Intent<'_>>(&target)?;
            fill_intent(env, &target, intent)
        })
        .is_ok()
    }

    fn picked(
        &self,
        frame: JniFrame,
        max: usize,
    ) -> Result<(JavaDocuments, Interrupt), DialogError> {
        let unreadable = DialogError::Failed(SystemFailure::MalformedAnswer);
        let read = in_frame(frame, |env, answer| {
            let answer = env.as_cast::<Intent<'_>>(answer)?;
            let Some((uris, count)) = picked_uris(env, &answer, max)? else {
                return Ok(None);
            };
            let signal = CancellationSignal::new(env)?;
            Ok(Some((
                env.new_global_ref(&uris)?,
                count,
                env.new_global_ref(&signal)?,
            )))
        });
        let (uris, count, signal) = read.ok().flatten().ok_or(unreadable)?;
        let signal = Arc::new(signal);
        let documents = JavaDocuments {
            java: Arc::clone(&self.0),
            uris,
            count,
            signal: Arc::clone(&signal),
        };
        let java = Arc::clone(&self.0);
        let interrupt: Interrupt = Box::new(move || {
            // `CancellationSignal.cancel` tells the provider through a
            // one-way call, so the owner thread never waits for it.
            let _ = java.attached(|env| signal.cancel(env));
        });
        Ok((documents, interrupt))
    }
}

/// The documents a picker answered: their content URIs, read through the
/// application's resolver under one cancellation signal.
pub(crate) struct JavaDocuments {
    java: Arc<Java>,
    uris: Global<JObjectArray<'static, Uri<'static>>>,
    count: usize,
    signal: Arc<Global<CancellationSignal<'static>>>,
}

impl JavaDocuments {
    /// The value of `column` in the one row the provider answers for `uri`
    /// (`ContentResolver.query`), read by `read` from the cursor at column
    /// 0; `None` when the provider answers no row or a `null`. Every exit
    /// leaves no exception pending, so a provider that throws for one column
    /// does not fail the next call made for the document (another column,
    /// its type).
    fn column<R>(
        &self,
        env: &mut Env<'_>,
        uri: &Uri<'_>,
        column: &str,
        read: impl FnOnce(&mut Env<'_>, &Cursor<'_>) -> jni::errors::Result<Option<R>>,
    ) -> jni::errors::Result<Option<R>> {
        let cursor = (|| {
            let projection = string_array(env, &[column])?;
            let no_text = JString::null();
            let no_texts = JObjectArray::<JString<'_>>::null();
            env.as_cast::<ContentResolver<'_>>(self.java.resolver.as_obj())?
                .query(
                    env,
                    uri,
                    &projection,
                    &no_text,
                    &no_texts,
                    &no_text,
                    AsRef::<CancellationSignal<'_>>::as_ref(&**self.signal),
                )
        })();
        let cursor = match cursor {
            Ok(cursor) => cursor,
            Err(error) => {
                env.exception_clear();
                return Err(error);
            }
        };
        if AsRef::<JObject<'_>>::as_ref(&cursor).is_null() {
            return Ok(None);
        }
        let value = (|| {
            let has_row = cursor.move_to_first(env)?;
            let is_null = !has_row || cursor.is_null_at(env, 0)?;
            if is_null {
                Ok(None)
            } else {
                read(env, &cursor)
            }
        })();
        // The cursor is closed on every exit, with nothing pending.
        if value.is_err() {
            env.exception_clear();
        }
        let closed = cursor.close(env);
        if closed.is_err() {
            env.exception_clear();
        }
        value
    }

    /// Document `index` opened in `mode`, as a file this side owns.
    fn open(&self, index: usize, mode: &str) -> Result<File, DialogError> {
        let opened = self.java.attached(|env| {
            env.with_local_frame(8, |env| -> jni::errors::Result<Result<i32, NotOpened>> {
                let uri = self.uris.get_element(env, index)?;
                let mode = env.new_string(mode)?;
                let descriptor = env
                    .as_cast::<ContentResolver<'_>>(self.java.resolver.as_obj())
                    .and_then(|resolver| {
                        resolver.open_file_descriptor(
                            env,
                            &uri,
                            &mode,
                            AsRef::<CancellationSignal<'_>>::as_ref(&**self.signal),
                        )
                    });
                let descriptor: ParcelFileDescriptor<'_> = match descriptor {
                    Ok(descriptor) => descriptor,
                    Err(jni::errors::Error::JavaException) => {
                        let Some(exception) = thrown(env) else {
                            return Ok(Err(NotOpened::Failed));
                        };
                        let reason =
                            if is_a(env, &exception, jni_str!("java/lang/SecurityException")) {
                                NotOpened::GrantEnded
                            } else if is_a(
                                env,
                                &exception,
                                jni_str!("android/os/OperationCanceledException"),
                            ) {
                                NotOpened::Cancelled
                            } else if is_a(
                                env,
                                &exception,
                                jni_str!("java/io/FileNotFoundException"),
                            ) {
                                NotOpened::NotFound
                            } else {
                                NotOpened::Failed
                            };
                        return Ok(Err(reason));
                    }
                    Err(error) => return Err(error),
                };
                if AsRef::<JObject<'_>>::as_ref(&descriptor).is_null() {
                    return Ok(Err(NotOpened::Failed));
                }
                descriptor.detach_fd(env).map(Ok)
            })
        });
        let descriptor = opened
            .unwrap_or(Err(NotOpened::Failed))
            .map_err(documents::open_refusal)?;
        // SAFETY: `ParcelFileDescriptor.detachFd()` hands the descriptor
        // over: no Java object owns or closes it any more, so this is its
        // only owner.
        Ok(unsafe { File::from_raw_fd(descriptor) })
    }
}

impl PickedDocuments for JavaDocuments {
    fn len(&self) -> usize {
        self.count
    }

    fn describe(&mut self, index: usize) -> DocumentMetadata {
        self.java
            .attached(|env| {
                env.with_local_frame(16, |env| -> jni::errors::Result<DocumentMetadata> {
                    let uri = self.uris.get_element(env, index)?;
                    let name = self.column(env, &uri, "_display_name", |env, cursor| {
                        let name = cursor.get_string(env, 0)?;
                        bounded_string(env, name, MAX_NAME_UNITS)
                    });
                    let size = self.column(env, &uri, "_size", |env, cursor| {
                        cursor.get_long(env, 0).map(Some)
                    });
                    let mime_type = env
                        .as_cast::<ContentResolver<'_>>(self.java.resolver.as_obj())
                        .and_then(|resolver| resolver.get_type(env, &uri))
                        .and_then(|mime_type| bounded_string(env, mime_type, MAX_NAME_UNITS));
                    if mime_type.is_err() {
                        env.exception_clear();
                    }
                    Ok(DocumentMetadata {
                        // A provider that fails a query describes nothing.
                        name: name.ok().flatten(),
                        mime_type: mime_type.ok().flatten(),
                        // A negative size is the provider stating none.
                        size: size
                            .ok()
                            .flatten()
                            .and_then(|size| u64::try_from(size).ok()),
                    })
                })
            })
            .unwrap_or_default()
    }

    fn read(&mut self, index: usize, at_most: u64, let_go: &LetGo) -> Result<Vec<u8>, DialogError> {
        let file = self.open(index, "r")?;
        documents::read_bounded(file, at_most, let_go)
    }

    fn write(&mut self, index: usize, contents: &[u8]) -> Result<(), DialogError> {
        // A provider that cannot truncate takes a plain write.
        let mut file = self.open(index, "wt").or_else(|_| self.open(index, "w"))?;
        file.write_all(contents)
            .map_err(|error| documents::io_failure(&error))?;
        match file.sync_all() {
            // A provider that hands over a pipe has nothing to sync.
            Err(error) if error.kind() != std::io::ErrorKind::InvalidInput => {
                Err(documents::io_failure(&error))
            }
            _ => Ok(()),
        }
    }

    fn discard(&mut self, index: usize) {
        // A document that stays is the provider's to show the user.
        let _ = self.java.attached(|env| {
            env.with_local_frame(4, |env| {
                let uri = self.uris.get_element(env, index)?;
                let resolver = env.as_cast::<ContentResolver<'_>>(self.java.resolver.as_obj())?;
                DocumentsContract::delete_document(env, &resolver, &uri).map(drop)
            })
        });
    }

    fn keep(&mut self, index: usize) -> Option<String> {
        let kept = self.java.attached(|env| {
            env.with_local_frame(8, |env| -> jni::errors::Result<Option<String>> {
                let uri = self.uris.get_element(env, index)?;
                // The text first: a URI too long to keep is never persisted,
                // so nothing is taken that no grant could name.
                let text = uri.to_string(env)?;
                let Some(text) = bounded_string(env, text, MAX_URI_UNITS)? else {
                    return Ok(None);
                };
                // A provider that offers no persistable permission throws
                // `SecurityException`: the pick carries no grant. The last
                // call: nothing after it can fail and leave it persisted.
                let taken = env
                    .as_cast::<ContentResolver<'_>>(self.java.resolver.as_obj())
                    .and_then(|resolver| {
                        resolver.take_persistable_uri_permission(
                            env,
                            &uri,
                            FLAG_GRANT_READ_URI_PERMISSION,
                        )
                    });
                if taken.is_err() {
                    // Cleared within the frame: the next document's call
                    // must not find it pending.
                    env.exception_clear();
                    return Ok(None);
                }
                Ok(Some(text))
            })
        });
        kept.ok().flatten()
    }

    fn release(&mut self, index: usize) {
        // A permission Android no longer holds has nothing to release.
        let _ = self.java.attached(|env| {
            env.with_local_frame(4, |env| {
                let uri = self.uris.get_element(env, index)?;
                env.as_cast::<ContentResolver<'_>>(self.java.resolver.as_obj())?
                    .release_persistable_uri_permission(env, &uri, FLAG_GRANT_READ_URI_PERMISSION)
            })
        });
    }

    fn is_kept(&mut self, index: usize) -> bool {
        let held = self.java.attached(|env| {
            env.with_local_frame(16, |env| -> jni::errors::Result<bool> {
                let uri = self.uris.get_element(env, index)?;
                let permissions = env
                    .as_cast::<ContentResolver<'_>>(self.java.resolver.as_obj())?
                    .get_persisted_uri_permissions(env)?;
                let count = AsRef::<Collection<'_>>::as_ref(&permissions).size(env)?;
                for at in 0..count {
                    let found = env.with_local_frame(4, |env| -> jni::errors::Result<bool> {
                        let permission = permissions.get(env, at)?;
                        let permission = env.as_cast::<UriPermission<'_>>(&permission)?;
                        let granted = permission.get_uri(env)?;
                        let same = granted.equals(env, AsRef::<JObject<'_>>::as_ref(&uri))?;
                        Ok(same && permission.is_read_permission(env)?)
                    })?;
                    if found {
                        return Ok(true);
                    }
                }
                Ok(false)
            })
        });
        // A resolver that fails the question answers no permission held;
        // the exception it threw was cleared with the call.
        held.unwrap_or(false)
    }
}

/// `Intent.FLAG_GRANT_READ_URI_PERMISSION`.
const FLAG_GRANT_READ_URI_PERMISSION: i32 = 1;

/// The longest content URI a grant is made of, in UTF-16 units; a longer
/// one is not kept.
const MAX_URI_UNITS: usize = 8 * 1024;

/// [`DocumentReach`] through the application's content resolver: a URI
/// parsed (`Uri.parse`) into one document, read under a cancellation signal
/// of its own.
pub(crate) struct JavaReach(pub(crate) Arc<Java>);

impl DocumentReach for JavaReach {
    type Documents = JavaDocuments;

    fn reach(&self, uri: &str) -> Option<(JavaDocuments, Interrupt)> {
        let reached = self.0.attached(|env| {
            env.with_local_frame(8, |env| -> jni::errors::Result<_> {
                let text = env.new_string(uri)?;
                let parsed = Uri::parse(env, &text)?;
                let uris = JObjectArray::<Uri<'_>>::new(env, 1, Uri::null())?;
                uris.set_element(env, 0, &parsed)?;
                let signal = CancellationSignal::new(env)?;
                Ok((env.new_global_ref(&uris)?, env.new_global_ref(&signal)?))
            })
        });
        let (uris, signal) = reached.ok()?;
        let signal = Arc::new(signal);
        let documents = JavaDocuments {
            java: Arc::clone(&self.0),
            uris,
            count: 1,
            signal: Arc::clone(&signal),
        };
        let java = Arc::clone(&self.0);
        let interrupt: Interrupt = Box::new(move || {
            // `CancellationSignal.cancel` tells the provider through a
            // one-way call, so the owner thread never waits for it.
            let _ = java.attached(|env| signal.cancel(env));
        });
        Some((documents, interrupt))
    }
}
