package dev.gpui.mobile;

import android.app.Activity;
import android.content.ContentResolver;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.OpenableColumns;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.UUID;
import java.util.concurrent.CountDownLatch;

/**
 * GPUI file prompts import SAF documents into cache before releasing URI access.
 * Only content URIs are read. One selection copies at most MAX_BYTES and leaves
 * RESERVE_BYTES free in the cache volume. Each copy lives alone in
 * cache/gpui-import-UUID/; the caller deletes it (and that folder) when done.
 */
public final class GpuiPathPicker extends Activity {
    private static final int PICK_FILES = 9010;
    /** 4 GiB per selection, whether or not the provider reports a size. */
    static final long MAX_BYTES = 4L << 30;
    /** Free space the copy must leave on the cache volume. */
    static final long RESERVE_BYTES = 256L << 20;
    /** Free space is checked again after each step of copied bytes. */
    static final long SPACE_STEP = 16L << 20;
    private static Request pending;
    /** The live Activity for `pending`, so a finished copy can close a recreated one. */
    private static GpuiPathPicker shown;
    private Request request;

    private static final class Request {
        final CountDownLatch done = new CountDownLatch(1);
        final boolean multiple;
        /** Set when the waiter has its answer: a running copy stops. */
        volatile boolean cancelled;
        String[] paths;
        Exception error;

        Request(boolean multiple) { this.multiple = multiple; }

        /** False if an answer was already delivered; the caller then owns `paths`. */
        synchronized boolean complete(String[] paths, Exception error) {
            if (done.getCount() == 0) return false;
            this.paths = paths;
            this.error = error;
            cancelled = true;
            done.countDown();
            return true;
        }
    }

    /** Why an import stopped; the message reaches the Rust caller's log. */
    static final class ImportException extends IOException {
        ImportException(String message) { super(message); }
    }

    /** Called by a Rust worker, never the UI or GPUI event thread. */
    public static String[] openFiles(Activity activity, boolean multiple) throws Exception {
        if (Looper.myLooper() == Looper.getMainLooper()) {
            throw new IllegalStateException("File prompts must run on a worker thread");
        }
        final Request current = new Request(multiple);
        synchronized (GpuiPathPicker.class) {
            if (pending != null) throw new IllegalStateException("A file picker is already open");
            pending = current;
        }
        try {
            activity.runOnUiThread(() -> {
                try {
                    activity.startActivity(new Intent(activity, GpuiPathPicker.class));
                } catch (Exception error) {
                    current.complete(null, error);
                }
            });
            current.done.await();
            if (current.error != null) throw current.error;
            return current.paths;
        } finally {
            synchronized (GpuiPathPicker.class) {
                if (pending == current) pending = null;
            }
        }
    }

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        synchronized (GpuiPathPicker.class) {
            request = pending;
            if (request != null) shown = this;
        }
        // After process death the original GPUI request no longer exists.
        if (request == null || request.done.getCount() == 0) { finish(); return; }
        // Recreated: the result (or the running copy) belongs to this request.
        if (state != null) return;
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("*/*");
        intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, request.multiple);
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        try {
            startActivityForResult(intent, PICK_FILES);
        } catch (Exception error) {
            request.complete(null, error);
            finish();
        }
    }

    @Override protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        if (code != PICK_FILES || request == null) return;
        if (result != RESULT_OK || data == null || request.done.getCount() == 0) {
            request.complete(null, null);
            finish();
            return;
        }
        ArrayList<Uri> uris = new ArrayList<>();
        if (data.getClipData() != null) {
            for (int i = 0; i < data.getClipData().getItemCount(); i++) {
                Uri uri = data.getClipData().getItemAt(i).getUri();
                if (uri != null) uris.add(uri);
            }
        } else if (data.getData() != null) {
            uris.add(data.getData());
        }
        final Request current = request;
        final ContentResolver resolver = getContentResolver();
        final File cache = getCacheDir();
        // Keep this Activity (and its temporary URI grants) alive while reading.
        // Files from remote providers can be large, so copying cannot run on UI.
        new Thread(() -> {
            ArrayList<File> imported = new ArrayList<>();
            try {
                long[] budget = { MAX_BYTES };
                for (Uri uri : uris) imported.add(importFile(resolver, cache, uri, current, budget));
                String[] paths = new String[imported.size()];
                for (int i = 0; i < paths.length; i++) paths[i] = imported.get(i).getAbsolutePath();
                // Cancelled while copying: nobody receives these copies.
                if (!current.complete(paths, null)) discard(imported);
            } catch (Exception error) {
                discard(imported);
                current.complete(null, error);
            } finally {
                finishShown(current);
            }
        }, "gpui-file-import").start();
    }

    private static void discard(ArrayList<File> files) {
        for (File file : files) {
            file.delete();
            file.getParentFile().delete();
        }
    }

    /** Finishes whichever instance now shows `request`, even after recreation. */
    private static void finishShown(Request request) {
        new Handler(Looper.getMainLooper()).post(() -> {
            GpuiPathPicker activity;
            synchronized (GpuiPathPicker.class) { activity = shown; }
            if (activity != null && activity.request == request) activity.finish();
        });
    }

    /**
     * Copies one document into its own cache folder. `budget[0]` is what the
     * selection may still copy; a provider's reported size is checked first,
     * and the stream is cut at the budget whatever it reported.
     */
    static File importFile(ContentResolver resolver, File cache, Uri uri, Request request, long[] budget)
            throws IOException {
        // file:// and other schemes could name this app's private files.
        if (!ContentResolver.SCHEME_CONTENT.equals(uri.getScheme())) {
            throw new ImportException("Only documents from the system picker can be imported");
        }
        String name = null;
        long size = -1;
        try (Cursor cursor = resolver.query(uri,
                new String[] { OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE }, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                int named = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                int sized = cursor.getColumnIndex(OpenableColumns.SIZE);
                if (named >= 0) name = cursor.getString(named);
                if (sized >= 0 && !cursor.isNull(sized)) size = cursor.getLong(sized);
            }
        }
        if (size > budget[0]) throw new ImportException("The selection is larger than 4 GiB");
        if (size >= 0 && cache.getUsableSpace() < size + RESERVE_BYTES) {
            throw new ImportException("Not enough free space to import the selected document");
        }
        // Keep the original extension and Unicode filename for attachment checks,
        // but never allow a provider's display name to escape the import directory.
        if (name == null || name.isEmpty()) name = uri.getLastPathSegment();
        if (name == null) name = "attachment";
        name = name.replace('/', '_').replace('\\', '_').replace('\0', '_');
        if (name.isEmpty() || name.equals(".") || name.equals("..")) name = "attachment";
        File directory = new File(cache, "gpui-import-" + UUID.randomUUID());
        if (!directory.mkdir()) throw new IOException("Could not create import directory");
        File file = new File(directory, name);
        try (InputStream input = resolver.openInputStream(uri);
             FileOutputStream output = new FileOutputStream(file)) {
            if (input == null) throw new IOException("Could not read selected document");
            byte[] buffer = new byte[64 * 1024];
            long copied = 0;
            long checked = 0;
            int count;
            while ((count = input.read(buffer)) != -1) {
                if (request.cancelled) throw new ImportException("Import cancelled");
                if (count > budget[0] - copied) {
                    throw new ImportException("The selection is larger than 4 GiB");
                }
                // Unknown sizes and other writers: keep the reserve as the file grows.
                if (copied + count > checked) {
                    if (cache.getUsableSpace() < SPACE_STEP + RESERVE_BYTES) {
                        throw new ImportException("Not enough free space to import the selected document");
                    }
                    checked = copied + SPACE_STEP;
                }
                output.write(buffer, 0, count);
                copied += count;
            }
            budget[0] -= copied;
        } catch (Exception error) {
            file.delete();
            directory.delete();
            throw error;
        }
        return file;
    }

    @Override protected void onDestroy() {
        synchronized (GpuiPathPicker.class) {
            if (shown == this) shown = null;
        }
        // Back or a system finish answers "cancelled" and stops a running copy.
        if (isFinishing() && request != null) request.complete(null, null);
        super.onDestroy();
    }
}
