package dev.flui.platform;

import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.pm.ProviderInfo;
import android.content.res.AssetFileDescriptor;
import android.net.Uri;
import android.os.CancellationSignal;

import java.io.ByteArrayOutputStream;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayList;

/**
 * A clip another application made, the clipboard's or a drop's, as FLUI reads it: its text,
 * its HTML, its URIs, and the bytes behind them.
 *
 * <p>A read is told the most bytes it may return. It counts before it copies, and one past the
 * limit returns null with what it counted in {@code read[0]}. The text, the HTML and the URIs
 * are in this process. The bytes behind a URI come from another application's content provider,
 * which may take as long as it likes, so {@link #bytes} runs on a thread of FLUI's own and a
 * {@link Read} stops it.
 */
final class FluiClip {
    /** What {@code read[0]} holds when the clip has nothing of what was asked for. */
    static final long ABSENT = -1;

    /** What {@link #content} answers. The library states the first two too. */
    static final int NO_CONTENT = 0;
    static final int OWN_CONTENT = 1;
    static final int FOREIGN_CONTENT = 2;

    /** The type every provider gives its bytes as. */
    private static final String ANY = "*/*";

    /** The most URIs asked for bytes of a type: each asks another application. */
    static final int MAX_ASKED = 16;

    /** The most a read of a URI's bytes reserves at once for a stated size. */
    private static final int INITIAL_READ_CAPACITY = 16 * 1024 * 1024;

    private final Context context;
    private final ClipData clip;
    /** What stops this clip's own read, where the caller has no {@link Read} of its own. */
    private final Read own = new Read();

    FluiClip(Context context, ClipData clip) {
        this.context = context;
        this.clip = clip;
    }

    /**
     * The clipboard's clip, or null when it holds none or the system shows this application
     * none: from Android 10 only the one with the input focus sees it.
     */
    static FluiClip primary(Context context) {
        ClipboardManager manager =
                (ClipboardManager) context.getSystemService(Context.CLIPBOARD_SERVICE);
        ClipData clip = manager == null ? null : manager.getPrimaryClip();
        return clip == null ? null : new FluiClip(context, clip);
    }

    /**
     * A clip of what FLUI offers: {@code text}, {@code html} and the first of {@code uris} in one
     * item, then an item for each further URI, described by {@code mimeTypes}. Items are several
     * things and what one item holds are forms of one thing: an application that pastes text
     * joins every item's. With none of them its one item is an empty text.
     */
    static ClipData of(String label, String[] mimeTypes, String text, String html,
            String[] uris) {
        ClipDescription description = new ClipDescription(label, mimeTypes);
        Uri first = uris.length > 0 ? Uri.parse(uris[0]) : null;
        // HTML stands only beside a text.
        String plain = text == null && (html != null || first == null) ? "" : text;
        ClipData clip = new ClipData(description, new ClipData.Item(plain, html, null, first));
        for (int index = 1; index < uris.length; index++) {
            clip.addItem(new ClipData.Item(Uri.parse(uris[index])));
        }
        return clip;
    }

    /**
     * Every item's text, joined, or with {@code html} the first item's HTML, as UTF-8 of at
     * most {@code limit} bytes. An item that is a URI or an intent holds none:
     * {@code coerceToText} would read a URI's content from another application here, all of it,
     * before its size is known.
     */
    byte[] text(boolean html, long limit, long[] read) {
        ArrayList<CharSequence> parts = new ArrayList<CharSequence>();
        long length = 0;
        for (int index = 0; index < clip.getItemCount(); index++) {
            ClipData.Item item = clip.getItemAt(index);
            CharSequence part = html ? item.getHtmlText() : textOf(item);
            if (part == null) {
                continue;
            }
            parts.add(part);
            length = FluiView.saturatingAdd(length, FluiView.utf8Length(part));
            if (html) {
                break;
            }
        }
        if (parts.isEmpty()) {
            read[0] = ABSENT;
            return null;
        }
        if (length > limit || length > Integer.MAX_VALUE) {
            read[0] = length;
            return null;
        }
        byte[] out = new byte[(int) length];
        int at = 0;
        for (CharSequence part : parts) {
            at = FluiView.encodeUtf8(part, out, at);
        }
        return out;
    }

    /**
     * Every item's URI, while their {@code text/uri-list}, a CRLF after each, is at most
     * {@code limit} bytes.
     */
    String[] uris(long limit, long[] read) {
        ArrayList<String> uris = new ArrayList<String>();
        long length = 0;
        for (int index = 0; index < clip.getItemCount(); index++) {
            Uri uri = clip.getItemAt(index).getUri();
            if (uri == null) {
                continue;
            }
            String text = uri.toString();
            length = FluiView.saturatingAdd(length,
                    FluiView.saturatingAdd(FluiView.utf8Length(text), 2));
            if (length > limit) {
                read[0] = length;
                return null;
            }
            uris.add(text);
        }
        if (uris.isEmpty()) {
            read[0] = ABSENT;
            return null;
        }
        return uris.toArray(new String[0]);
    }

    /**
     * Whose bytes {@link #bytes} has to open: {@link #NO_CONTENT}, {@link #OWN_CONTENT} where
     * {@link FluiClips} serves all of them, or {@link #FOREIGN_CONTENT}.
     */
    int content() {
        int content = NO_CONTENT;
        for (int index = 0; index < clip.getItemCount(); index++) {
            Uri uri = clip.getItemAt(index).getUri();
            if (!isOpened(uri)) {
                continue;
            }
            if (!providerOf(uri).equals(FluiClips.authority())) {
                return FOREIGN_CONTENT;
            }
            content = OWN_CONTENT;
        }
        return content;
    }

    /** {@link #bytes(String, Read, long, long[])}, which {@link #cancel} stops. */
    byte[] bytes(String mime, long limit, long[] read) {
        return bytes(mime, own, limit, read);
    }

    /** Stop {@link #bytes(String, long, long[])}. Any thread; it may block. */
    void cancel() {
        own.cancel();
    }

    /**
     * The bytes behind the first URI whose provider gives them as {@code mime}, at most
     * {@code limit} of them. Each of the first {@link #MAX_ASKED} URIs is asked for that type,
     * so a provider that converts does, and one without the type says so before it opens
     * anything; a clip of one URI that names the type itself is believed over a provider that
     * does not. One that refuses the request is passed over, and the read failed only where no
     * other URI answers. The size a provider states is asked before a byte is read, and one past
     * {@code limit} is refused then; a stream longer than it stated stops at {@code limit} all
     * the same. {@code read[0]} is the stated size it refused, or how many bytes it read, past
     * {@code limit} when it stopped there. While it reads it holds one buffer of the bytes (two
     * while the buffer grows, and while the answer is copied out of it).
     */
    byte[] bytes(String mime, Read running, long limit, long[] read) {
        int asked = 0;
        boolean refused = false;
        for (int index = 0; index < clip.getItemCount() && asked < MAX_ASKED; index++) {
            Uri uri = clip.getItemAt(index).getUri();
            if (!isOpened(uri)) {
                continue;
            }
            asked++;
            AssetFileDescriptor file;
            try {
                if (running.isCancelled()) {
                    return null;
                }
                file = context.getContentResolver()
                        .openTypedAssetFileDescriptor(uri, mime, null, running.signal);
            } catch (FileNotFoundException absent) {
                // Not of this type, or gone: another URI may have it.
                continue;
            } catch (RuntimeException error) {
                // Its grant is gone, or its provider threw.
                if (running.isCancelled()) {
                    return null;
                }
                refused = true;
                continue;
            }
            if (file != null) {
                return drain(file, running, limit, read);
            }
        }
        if (asked == 1 && !ANY.equals(mime) && clip.getDescription().hasMimeType(mime)) {
            // The clip says its one URI is of this type; the provider may not
            // know the type of what it serves.
            return bytes(ANY, running, limit, read);
        }
        read[0] = refused ? 0 : ABSENT;
        return null;
    }

    private static byte[] drain(AssetFileDescriptor file, Read running, long limit, long[] read) {
        InputStream stream = null;
        // An array holds no more, whatever the caller would take.
        limit = Math.min(limit, Integer.MAX_VALUE - 8);
        try {
            // The size the provider states is asked first: one past the limit
            // is refused before a byte is read. The read below still stops at
            // the limit, whatever was stated.
            long declared = file.getLength();
            if (declared > limit) {
                read[0] = declared;
                return null;
            }
            stream = file.createInputStream();
            if (!running.attach(stream)) {
                return null;
            }
            ByteArrayOutputStream out = new ByteArrayOutputStream(
                    declared > 0 ? (int) Math.min(declared, INITIAL_READ_CAPACITY) : 16384);
            byte[] chunk = new byte[16384];
            int count;
            while ((count = stream.read(chunk)) > 0) {
                read[0] += count;
                if (read[0] > limit) {
                    return null;
                }
                out.write(chunk, 0, count);
            }
            return running.isCancelled() ? null : out.toByteArray();
        } catch (IOException | RuntimeException error) {
            return null;
        } finally {
            closeQuietly(stream);
            if (stream == null) {
                try {
                    file.close();
                } catch (IOException ignored) {
                    // Nothing to recover: no stream was opened on it.
                }
            }
        }
    }

    /**
     * Whether FLUI opens {@code uri}: a content URI, and not one of a provider this application
     * keeps to itself or guards by a permission. The clip is another application's, and this
     * process may open what that application may not: a {@code file:} URI of the application's
     * private files, or its provider. The one exception is {@link FluiClips}, which holds what
     * the application itself copied.
     */
    private boolean isOpened(Uri uri) {
        if (uri == null || !"content".equals(uri.getScheme()) || uri.getAuthority() == null) {
            return false;
        }
        String provider = providerOf(uri);
        if (provider.equals(FluiClips.authority())) {
            return true;
        }
        ProviderInfo info = context.getPackageManager().resolveContentProvider(provider, 0);
        if (info == null || !context.getPackageName().equals(info.packageName)) {
            return true;
        }
        return info.exported && info.readPermission == null && info.pathPermissions == null;
    }

    /** The authority of {@code uri}; another user's provider is named {@code 10@authority}. */
    private static String providerOf(Uri uri) {
        String authority = uri.getAuthority();
        return authority.substring(authority.lastIndexOf('@') + 1);
    }

    /**
     * The text {@code item} holds; null for none. An empty text beside HTML is one Android asks
     * for, not one the item holds.
     */
    static CharSequence textOf(ClipData.Item item) {
        CharSequence text = item.getText();
        return text != null && text.length() == 0 && item.getHtmlText() != null ? null : text;
    }

    static void closeQuietly(InputStream stream) {
        if (stream != null) {
            try {
                stream.close();
            } catch (IOException ignored) {
                // Nothing to recover: the bytes were read or the read failed.
            }
        }
    }

    /** One read of a URI's bytes, which another thread may stop. */
    static final class Read {
        final CancellationSignal signal = new CancellationSignal();
        private InputStream stream;
        private boolean cancelled;

        /** Hold {@code opened} to close on cancellation; false when already stopped. */
        synchronized boolean attach(InputStream opened) {
            if (cancelled) {
                return false;
            }
            stream = opened;
            return true;
        }

        synchronized boolean isCancelled() {
            return cancelled;
        }

        void cancel() {
            InputStream opened;
            synchronized (this) {
                if (cancelled) {
                    return;
                }
                cancelled = true;
                opened = stream;
            }
            // Outside the lock: the provider's cancellation and the close
            // may block, and the reading thread takes the lock to attach.
            signal.cancel();
            closeQuietly(opened);
        }
    }
}
