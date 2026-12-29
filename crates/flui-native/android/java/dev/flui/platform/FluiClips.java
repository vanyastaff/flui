package dev.flui.platform;

import android.content.ClipDescription;
import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.content.pm.ProviderInfo;
import android.content.res.AssetFileDescriptor;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import android.webkit.MimeTypeMap;

import java.io.File;
import java.io.FileNotFoundException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * The pictures and other media the application copied, served read-only to the applications
 * they are pasted into. A clip carries a content URI where another system's clipboard carries
 * bytes.
 *
 * <p>The library writes each into a file of the application's cache, {@code
 * flui-clips/<copy>/<place>-<media type, percent-encoded>}, and puts {@code
 * content://<authority>/<copy>} into the clip: one URI, since the types are forms of one thing.
 * A reader names the type it wants ({@link #openTypedAssetFile}); one that names none gets the
 * first. The files say everything, so Android may start the application's process anew to serve
 * a paste after the application was closed. The next copy removes them; a reader that opened
 * one reads on.
 *
 * <p>The provider is not exported: the clipboard grants a URI to the application that reads the
 * clip, and nobody else. Android makes it by the class name the manifest states, which comes
 * from {@code flui-native}'s declarations ({@code android.providers}), under the authority the
 * manifest gave it.
 */
public final class FluiClips extends ContentProvider {
    /** The cache's folder of the copies. */
    static final String FOLDER = "flui-clips";

    /** The authority Android attached the provider under; {@code null} until it did. */
    private static volatile String attachedAuthority;

    /** The authority the provider serves under, or null where the manifest declares none. */
    static String authority() {
        return attachedAuthority;
    }

    /** The folder the library keeps the copies in. */
    static String folder(Context context) {
        return new File(context.getCacheDir(), FOLDER).getAbsolutePath();
    }

    @Override
    public void attachInfo(Context context, ProviderInfo info) {
        super.attachInfo(context, info);
        if (info != null && info.authority != null) {
            attachedAuthority = info.authority.split(";")[0];
        }
    }

    @Override
    public boolean onCreate() {
        return true;
    }

    /**
     * The first file of the copy {@code uri} names whose type matches {@code filter}, which may
     * hold wildcards; null for none. The copy is looked up among the names that are there, never
     * made into a path, so none leads out of the folder.
     */
    private File copied(Uri uri, String filter) {
        for (File file : files(uri)) {
            if (ClipDescription.compareMimeTypes(typeOf(file), filter)) {
                return file;
            }
        }
        return null;
    }

    /** The files of the copy {@code uri} names, in the order they were offered. */
    private File[] files(Uri uri) {
        List<String> segments = uri.getPathSegments();
        Context context = getContext();
        File[] copies = context == null || segments.size() != 1 ? null
                : new File(context.getCacheDir(), FOLDER).listFiles();
        if (copies != null) {
            for (File copy : copies) {
                File[] files = copy.getName().equals(segments.get(0)) ? copy.listFiles() : null;
                if (files != null) {
                    // Their names begin with their places, all of one width.
                    Arrays.sort(files);
                    return files;
                }
            }
        }
        return new File[0];
    }

    private static String typeOf(File file) {
        String name = file.getName();
        return Uri.decode(name.substring(name.indexOf('-') + 1));
    }

    @Override
    public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        if (!"r".equals(mode)) {
            throw new FileNotFoundException("a copy is read only");
        }
        return open(uri, "*/*");
    }

    @Override
    public AssetFileDescriptor openTypedAssetFile(Uri uri, String filter, Bundle options)
            throws FileNotFoundException {
        return new AssetFileDescriptor(open(uri, filter), 0, AssetFileDescriptor.UNKNOWN_LENGTH);
    }

    private ParcelFileDescriptor open(Uri uri, String filter) throws FileNotFoundException {
        File file = copied(uri, filter);
        if (file == null) {
            throw new FileNotFoundException("no such copy to read");
        }
        return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY);
    }

    @Override
    public String[] getStreamTypes(Uri uri, String filter) {
        ArrayList<String> types = new ArrayList<String>();
        for (File file : files(uri)) {
            String type = typeOf(file);
            if (ClipDescription.compareMimeTypes(type, filter)) {
                types.add(type);
            }
        }
        return types.isEmpty() ? null : types.toArray(new String[0]);
    }

    @Override
    public String getType(Uri uri) {
        File file = copied(uri, "*/*");
        return file == null ? null : typeOf(file);
    }

    @Override
    public Cursor query(Uri uri, String[] projection, String selection, String[] selectionArgs,
            String sortOrder) {
        File file = copied(uri, "*/*");
        if (file == null) {
            return null;
        }
        String[] columns = projection == null
                ? new String[] {OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE}
                : projection;
        Object[] row = new Object[columns.length];
        for (int index = 0; index < columns.length; index++) {
            if (OpenableColumns.DISPLAY_NAME.equals(columns[index])) {
                String extension =
                        MimeTypeMap.getSingleton().getExtensionFromMimeType(typeOf(file));
                row[index] = extension == null ? "clip" : "clip." + extension;
            } else if (OpenableColumns.SIZE.equals(columns[index])) {
                row[index] = file.length();
            }
        }
        MatrixCursor cursor = new MatrixCursor(columns, 1);
        cursor.addRow(row);
        return cursor;
    }

    @Override
    public Uri insert(Uri uri, ContentValues values) {
        throw new UnsupportedOperationException("a copy is read only");
    }

    @Override
    public int delete(Uri uri, String selection, String[] selectionArgs) {
        throw new UnsupportedOperationException("a copy is read only");
    }

    @Override
    public int update(Uri uri, ContentValues values, String selection, String[] selectionArgs) {
        throw new UnsupportedOperationException("a copy is read only");
    }
}
