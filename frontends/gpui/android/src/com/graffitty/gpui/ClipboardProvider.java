package com.graffitty.gpui;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.UUID;

/** Exposes a single rich clipboard file (image/binary) via content:// URI for OSC 5522. */
public final class ClipboardProvider extends ContentProvider {
    // Include the entire URI in the file identity, including the MIME type.
    // An old URI or an already-open descriptor can never switch to newer bytes.
    private static File fileFor(Context context, Uri uri) {
        String name = UUID.nameUUIDFromBytes(uri.toString().getBytes(StandardCharsets.UTF_8)).toString();
        return new File(new File(context.getCacheDir(), "clipboard"), name);
    }

    static Uri stage(Context context, String mime, byte[] bytes) throws IOException {
        Uri uri = new Uri.Builder().scheme("content").authority(context.getPackageName() + ".clipboard")
                .appendPath(UUID.randomUUID().toString()).appendPath(mime).build();
        File file = fileFor(context, uri);
        File dir = file.getParentFile();
        if (!dir.mkdirs() && !dir.isDirectory()) throw new IOException("Cannot create clipboard cache");
        try (FileOutputStream out = new FileOutputStream(file)) {
            out.write(bytes);
        } catch (IOException failure) {
            file.delete();
            throw failure;
        }
        return uri;
    }

    // The activity serializes writes on its UI thread. Retire previous files
    // only after Android accepts the replacement clip.
    static void published(Context context, Uri current) {
        File keep = current == null ? null : fileFor(context, current);
        File[] files = new File(context.getCacheDir(), "clipboard").listFiles();
        if (files != null) for (File file : files) {
            if (!file.equals(keep)) file.delete();
        }
    }

    static void discard(Context context, Uri uri) {
        if (uri != null) fileFor(context, uri).delete();
    }

    @Override public boolean onCreate() { return true; }
    @Override public String getType(Uri uri) {
        return fileFor(getContext(), uri).isFile() ? uri.getLastPathSegment() : null;
    }
    @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        if (!"r".equals(mode)) throw new FileNotFoundException("Clipboard is read-only");
        return ParcelFileDescriptor.open(fileFor(getContext(), uri), ParcelFileDescriptor.MODE_READ_ONLY);
    }
    @Override public Cursor query(Uri uri, String[] p, String s, String[] a, String o) { return null; }
    @Override public Uri insert(Uri uri, ContentValues v) { return null; }
    @Override public int delete(Uri uri, String s, String[] a) { return 0; }
    @Override public int update(Uri uri, ContentValues v, String s, String[] a) { return 0; }
}
