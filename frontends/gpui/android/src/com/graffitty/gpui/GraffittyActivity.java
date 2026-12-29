package com.graffitty.gpui;

import android.Manifest;
import android.app.NativeActivity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Matrix;
import android.graphics.drawable.Drawable;
import android.widget.ImageView;
import android.view.accessibility.AccessibilityManager;
import android.view.WindowManager;
import android.view.Gravity;
import android.graphics.PixelFormat;
import android.graphics.drawable.ColorDrawable;
import android.view.SurfaceView;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.inputmethod.CursorAnchorInfo;
import android.view.inputmethod.InputMethodManager;
import android.window.OnBackInvokedCallback;
import android.window.OnBackInvokedDispatcher;
import android.widget.EditText;
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.text.InputType;
import android.util.Log;
import com.graffitty.input.TerminalClipboard;
import com.graffitty.input.TerminalIme;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * The GPUI client's activity: NativeActivity, plus the Graffitty client's terminal editor for the
 * on-screen keyboard. Korean syllables and SwiftKey suggestions reach GPUI as composition; keyboard
 * images and SwiftKey's shared Ctrl/Alt/Shift reach the app (see the "Composing keyboard editor"
 * contract in fork/gpui/src/platform/android.rs).
 */
public final class GraffittyActivity extends NativeActivity {
    private TerminalIme ime;
    private FormField form;
    /** Has the focus while no field does. Otherwise the keyboard app stays attached to the last
     * field and swallows the next key of a hardware keyboard. */
    private android.view.View rest;
    /** The current open/close; results from an older one are dropped. Touched on the UI thread. */
    private int generation;
    /** GPUI asked for the keyboard and the user has not dismissed it. Touched on the UI thread. */
    private boolean shown;
    /** Last measured keyboard height in pixels on API < 30, or -1 before first measurement. */
    private int lastKeyboardHeight = -1;
    /** Counts requests to show or hide the keyboard; a new input target keeps the count. */
    private int openings;
    /** {@link #gpuiKeyboard} kinds. */
    private static final int TEXT = 0, PASSWORD = 1, TERMINAL = 2, ADDRESS = 3, NUMBER = 4;
    private static final int CLIPBOARD_LIMIT = 64 * 1024 * 1024;
    /** In-process rich MIME snapshot for OSC 5522 writes, cleared on external clipboard change. */
    private final Object richLock = new Object();
    private final LinkedHashMap<String, byte[]> richSnapshot = new LinkedHashMap<>();
    private static final String RICH_CLIP_ID = "com.graffitty.gpui.richClipId";
    private String richClipId;

    private boolean matchesRichClip(android.content.ClipDescription description) {
        return richClipId != null && description != null && description.getExtras() != null
                && richClipId.equals(description.getExtras().getString(RICH_CLIP_ID));
    }
    private ClipboardManager.OnPrimaryClipChangedListener clipListener;
    /** The home screen's background (servers.rs BACKGROUND), behind the system bars and on resume. */
    private static final int HOME_BACKGROUND = 0xFF101720;
    /** This process already showed the launch artwork. Touched on the UI thread. */
    private static boolean launched;
    private android.view.View launchOverlay;
    /** API 33+ Back. GPUI's input queue may get the same KEYCODE_BACK, and acts on it only on older Android. */
    private OnBackInvokedCallback backCallback;

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        // Only a cold launch shows the wall: a recreated activity starts on the home color.
        if (launched) showHome();
        else showLaunchArtwork();
        AccessibilityManager accessibilityManager = (AccessibilityManager) getSystemService(Context.ACCESSIBILITY_SERVICE);
        if (accessibilityManager != null) accessibilityManager.addAccessibilityStateChangeListener(accessibility);
        if (Build.VERSION.SDK_INT >= 35) fitNativeContent();
        rest = new android.view.View(this);
        rest.setFocusable(true);
        rest.setFocusableInTouchMode(true);
        rest.setImportantForAccessibility(android.view.View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        addContentView(rest, new ViewGroup.LayoutParams(1, 1));
        rest.requestFocus();
        if (Build.VERSION.SDK_INT >= 33) registerBack();
        ClipboardManager clipboard = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
        if (clipboard != null) {
            clipListener = () -> {
                synchronized (richLock) {
                    if (!matchesRichClip(clipboard.getPrimaryClipDescription())) {
                        richClipId = null;
                        richSnapshot.clear();
                    }
                }
            };
            clipboard.addPrimaryClipChangedListener(clipListener);
        }
        ime = new TerminalIme(this, new TerminalIme.Sink() {
            public void event(int from, String committed, String preview, int key, int modifiers, int unicode,
                    boolean beforeSharedKey) {
                if (from == generation) nativeEvent(from, committed, preview, key, modifiers, unicode, beforeSharedKey);
            }
            public void image(int from, String result) {
                if (from == generation) nativeImage(from, result);
            }
            // The first animation frame can still be zero after layout has
            // already reported the open keyboard. Only close on a real hide.
            public void keyboardHeight(int height) {
                int measured = resolvedKeyboardHeight(height);
                if (measured < 0) return;
                int previous = lastKeyboardHeight;
                if (height < 0) {
                    if (measured == previous) return;
                    lastKeyboardHeight = measured;
                }
                if (measured != 0 || !imeInsetsHidden()) return;
                notifyImeHidden();
                if (!shown || (height < 0 && previous <= 0)) return;
                keyboardDismissed();
            }
            public void modifierCommand(int from, String session, int sequence, String operation, int bit) {
                // Closing the editor says bye after its generation ended. The
                // session token alone tells the app which keyboard left.
                if (from == generation || operation.equals("bye"))
                    nativeModifierCommand(session, sequence, operation, bit);
            }
            public void sharedKey(int from, String session, int sequence, int code, int meta, int unicode, int edge) {
                if (from == generation) nativeSharedKey(session, sequence, code, meta, unicode, edge);
            }
        });
    }

    /** Whether TalkBack or another accessibility client is connected: the app builds its tree only then. */
    private final AccessibilityManager.AccessibilityStateChangeListener accessibility = connected -> {
        // Before GPUI starts there is no native method and no tree.
        try { nativeAccessibility(connected); } catch (UnsatisfiedLinkError early) { }
    };

    /** The view NativeActivity draws into: Rust attaches the accessibility tree to it. */
    public android.view.View gpuiA11yHost() {
        android.view.View view = findViewById(android.R.id.content);
        while (view instanceof ViewGroup && ((ViewGroup) view).getChildCount() > 0) view = ((ViewGroup) view).getChildAt(0);
        // An event queued just before the last screen reader left would throw in
        // Android and close the app, so the parent drops it.
        AccessibilityManager manager = (AccessibilityManager) getSystemService(Context.ACCESSIBILITY_SERVICE);
        if (view.getParent() instanceof ViewGroup) {
            ((ViewGroup) view.getParent()).setAccessibilityDelegate(new android.view.View.AccessibilityDelegate() {
                @Override public boolean onRequestSendAccessibilityEvent(ViewGroup parent, android.view.View child,
                        android.view.accessibility.AccessibilityEvent event) {
                    return manager != null && manager.isEnabled() && super.onRequestSendAccessibilityEvent(parent, child, event);
                }
            });
        }
        return view;
    }

    // Edge-to-edge leaves the native surface full screen. NativeActivity reports
    // its content child's bounds to GPUI for both painting and pointer coordinates.
    // Keep the sibling editor in surface coordinates, without a second inset.
    private void fitNativeContent() {
        ViewGroup host = findViewById(android.R.id.content);
        android.view.View content = host.getChildAt(0);
        content.setOnApplyWindowInsetsListener((view, insets) -> {
            int types = WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout()
                    | WindowInsets.Type.ime();
            android.graphics.Insets safe = insets.getInsets(types);
            ViewGroup.MarginLayoutParams layout = (ViewGroup.MarginLayoutParams)view.getLayoutParams();
            if (layout.leftMargin != safe.left || layout.topMargin != safe.top
                    || layout.rightMargin != safe.right || layout.bottomMargin != safe.bottom) {
                layout.setMargins(safe.left, safe.top, safe.right, safe.bottom);
                view.setLayoutParams(layout);
            }
            return insets;
        });
        content.requestApplyInsets();
    }

    // Target 36 on Android 16: without a callback the Back gesture leaves
    // the app. Default priority keeps the keyboard's own callback,
    // registered when it opens, ahead of this one, so Back hides it first.
    private void registerBack() {
        backCallback = () -> {
            // Back while the keyboard is still on its way only cancels it.
            if (keyboardNeverCame()) {
                keyboardDismissed();
                return;
            }
            // Before GPUI starts there is no screen to go back from.
            try { nativeBack(); } catch (UnsatisfiedLinkError notStarted) { }
        };
        getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT, backCallback);
    }

    // NativeActivity forwards onLowMemory only. Android 14+ uses trim callbacks.
    @Override public void onTrimMemory(int level) {
        super.onTrimMemory(level);
        if (level >= android.content.ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW) {
            try { nativeTrimMemory(level); } catch (UnsatisfiedLinkError notStarted) { }
        }
    }

    private static native void nativeTrimMemory(int level);

    @Override protected void onStop() {
        // Home or screen lock can arrive before GPUI presents its first frame.
        // Retire the native artwork before the activity becomes visible again.
        if (!launched || launchOverlay != null) gpuiLaunchOpacity(0f);
        super.onStop();
    }

    @Override protected void onDestroy() {
        AccessibilityManager accessibilityManager = (AccessibilityManager) getSystemService(Context.ACCESSIBILITY_SERVICE);
        if (accessibilityManager != null) accessibilityManager.removeAccessibilityStateChangeListener(accessibility);
        if (launchOverlay != null) {
            if (!launched) {
                launched = true;
                showHome();
            }
            if (launchOverlay.getParent() != null) {
                try {
                    getWindowManager().removeViewImmediate(launchOverlay);
                } catch (IllegalArgumentException ignored) { }
            }
            launchOverlay = null;
        }
        if (backCallback != null) {
            getOnBackInvokedDispatcher().unregisterOnBackInvokedCallback(backCallback);
            backCallback = null;
        }
        if (clipListener != null) {
            ClipboardManager clipboard = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (clipboard != null) clipboard.removePrimaryClipChangedListener(clipListener);
            clipListener = null;
        }
        synchronized (richLock) { richClipId = null; richSnapshot.clear(); }
        if (form != null) form.remove();
        ime.dispose();
        super.onDestroy();
    }

    /** Soft keyboard height in pixels on API < 30 from the visible display frame, excluding the nav bar. */
    static int legacyKeyboardHeight(int decorBottom, int visibleBottom, int stableBottom) {
        return Math.max(0, decorBottom - visibleBottom - Math.max(0, stableBottom));
    }

    @SuppressWarnings("deprecation")
    private int measureLegacyKeyboardHeight() {
        android.view.View decor = getWindow().getDecorView();
        int height = decor.getHeight();
        WindowInsets root = decor.getRootWindowInsets();
        if (height <= 0 || root == null) return -1;
        int[] location = new int[2];
        decor.getLocationOnScreen(location);
        android.graphics.Rect visible = new android.graphics.Rect();
        decor.getWindowVisibleDisplayFrame(visible);
        return legacyKeyboardHeight(location[1] + height, visible.bottom, root.getStableInsetBottom());
    }

    private int resolvedKeyboardHeight(int reportedHeight) {
        if (reportedHeight >= 0) return reportedHeight;
        if (Build.VERSION.SDK_INT < 30) return measureLegacyKeyboardHeight();
        return -1;
    }

    private boolean isKeyboardHidden() {
        int reported = ime.height();
        int measured = resolvedKeyboardHeight(reported);
        if (reported < 0 && measured >= 0) lastKeyboardHeight = measured;
        return measured == 0 && imeInsetsHidden();
    }

    /** The terminal asked for the keyboard, and none is on the screen. A hardware keyboard may bring none. */
    private boolean keyboardNeverCame() {
        return shown && form == null && isKeyboardHidden()
            && getResources().getConfiguration().keyboard == android.content.res.Configuration.KEYBOARD_NOKEYS;
    }

    /** The user closed the keyboard, or it never came. */
    private void keyboardDismissed() {
        shown = false;
        int dismissed = generation;
        ime.close(dismissed);
        restFocus();
        nativeKeyboardHidden(dismissed);
    }

    private boolean imeInsetsHidden() {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsets root = getWindow().getDecorView().getRootWindowInsets();
            if (root != null && root.isVisible(WindowInsets.Type.ime())) return false;
        }
        return true;
    }

    private void notifyImeHidden() {
        // Before GPUI starts, observeInsets() can report height 0 before native methods register.
        try { nativeImeHidden(); } catch (UnsatisfiedLinkError notStarted) { }
    }

    private void restFocus() {
        if (form == null && !(getCurrentFocus() instanceof EditText)) rest.requestFocus();
    }

    /** Called by GPUI on its own thread: `kind` is TEXT, PASSWORD, TERMINAL, ADDRESS or NUMBER. */
    public void gpuiKeyboard(boolean visible, int kind, int epoch) {
        runOnUiThread(() -> {
            generation = epoch;
            shown = visible;
            int opening = ++openings;
            if (visible && Build.VERSION.SDK_INT < 30) {
                int measured = measureLegacyKeyboardHeight();
                if (measured >= 0) lastKeyboardHeight = measured;
            }
            if (form != null && kind != TERMINAL) {
                // The field's editor owns its keyboard, also under a toast;
                // under a popup it refuses, and nothing else opens.
                if (visible) focusForm(form);
                else {
                    form.keyboard(false);
                    // Hiding also ends a TerminalIme that kept focus meanwhile.
                    ime.close(generation);
                    if (isKeyboardHidden()) notifyImeHidden();
                }
                return;
            }
            if (!visible) {
                // The form may already be gone, leaving no focused editor to hide the IME.
                InputMethodManager manager = (InputMethodManager)getSystemService(INPUT_METHOD_SERVICE);
                manager.hideSoftInputFromWindow(getWindow().getDecorView().getWindowToken(), 0);
                ime.close(generation);
                restFocus();
                if (isKeyboardHidden()) notifyImeHidden();
            } else if (kind == TERMINAL) {
                ime.open(generation);
                // Back before the keyboard's first frame cancels it, and Android
                // reports nothing. With a hardware keyboard none may ever come,
                // and the key strip stays for it.
                if (Build.VERSION.SDK_INT >= 30) rest.postDelayed(() -> {
                    if (opening == openings && hasWindowFocus() && keyboardNeverCame()) keyboardDismissed();
                }, 3000);
            }
            else ime.openField(generation, kind == PASSWORD ? InputType.TYPE_TEXT_VARIATION_PASSWORD
                : kind == ADDRESS ? InputType.TYPE_TEXT_VARIATION_URI
                : kind == NUMBER ? InputType.TYPE_CLASS_NUMBER : InputType.TYPE_TEXT_VARIATION_NORMAL);
        });
    }

    public void gpuiCursorAnchor(int epoch, float x, float top, float height) {
        runOnUiThread(() -> {
            if (!shown || epoch != generation || form != null || !(getCurrentFocus() instanceof EditText)) return;
            EditText editor = (EditText)getCurrentFocus();
            SurfaceView surface = FormField.surface(findViewById(android.R.id.content));
            if (surface == null) return;
            int[] origin = new int[2];
            surface.getLocationOnScreen(origin);
            CursorAnchorInfo anchor = cursorAnchor(origin, x, top, height, editor.getSelectionStart(), editor.getSelectionEnd());
            InputMethodManager manager = (InputMethodManager)getSystemService(INPUT_METHOD_SERVICE);
            if (manager != null) manager.updateCursorAnchorInfo(editor, anchor);
        });
    }

    static CursorAnchorInfo cursorAnchor(int[] surfaceOrigin, float x, float top, float height, int start, int end) {
        Matrix matrix = new Matrix();
        matrix.setTranslate(surfaceOrigin[0], surfaceOrigin[1]);
        return new CursorAnchorInfo.Builder()
            .setMatrix(matrix)
            .setSelectionRange(start, end)
            .setInsertionMarkerLocation(x, top, top + height * 0.8f, top + height, CursorAnchorInfo.FLAG_HAS_VISIBLE_REGION)
            .build();
    }

    private final LinkedHashMap<Long, SelectableReader> readers = new LinkedHashMap<>();

    public void selectableReader(String data) {
        runOnUiThread(() -> {
            if (isDestroyed()) return;
            try {
                org.json.JSONObject state = new org.json.JSONObject(data);
                android.widget.FrameLayout host = findViewById(android.R.id.content);
                if (state.has("remove")) {
                    SelectableReader old = readers.remove(state.getLong("remove"));
                    if (old != null) host.removeView(old);
                    return;
                }
                String kind = state.getString("kind");
                if (state.has("copy")) {
                    SelectableReader active = null;
                    for (SelectableReader view : readers.values()) {
                        if (kind.equals(view.kind)) active = view;
                    }
                    SelectableReader.action(this, active, state);
                    return;
                }
                long owner = state.getLong("owner");
                SelectableReader reader = readers.get(owner);
                if (reader == null) {
                    reader = new SelectableReader(this, kind);
                    readers.put(owner, reader);
                    host.addView(reader);
                }
                reader.update(host, state);
            } catch (org.json.JSONException error) {
                Log.e("graffitty", "Invalid reader state");
            }
        });
    }

    private android.widget.ProgressBar restoreProgress;
    private long restoreOwner;

    static android.widget.FrameLayout.LayoutParams surfaceLayout(
            android.widget.FrameLayout host, int x, int y, int w, int h) {
        int[] origin = new int[2], parent = new int[2];
        host.getLocationInWindow(parent);
        SurfaceView surface = FormField.surface(host);
        if (surface != null) surface.getLocationInWindow(origin);
        android.widget.FrameLayout.LayoutParams layout =
            new android.widget.FrameLayout.LayoutParams(w, h, Gravity.TOP | Gravity.LEFT);
        layout.leftMargin = x + origin[0] - parent[0];
        layout.topMargin = y + origin[1] - parent[1];
        return layout;
    }

    public void restoreSpinner(long owner, int x, int y, int size) {
        runOnUiThread(() -> {
            if (isDestroyed()) return;
            android.widget.FrameLayout host = findViewById(android.R.id.content);
            if (size <= 0) {
                if (restoreProgress != null && restoreOwner == owner) {
                    host.removeView(restoreProgress);
                    restoreProgress = null;
                }
                return;
            }
            restoreOwner = owner;
            if (restoreProgress == null) {
                restoreProgress = new android.widget.ProgressBar(this, null,
                    android.R.attr.progressBarStyleSmall);
                restoreProgress.setIndeterminate(true);
                restoreProgress.setIndeterminateTintList(android.content.res.ColorStateList.valueOf(0xffd8dde6));
                host.addView(restoreProgress);
            }
            restoreProgress.setLayoutParams(surfaceLayout(host, x, y, size, size));
        });
    }

    public void gpuiForm(int fieldGeneration, int acknowledged, String data) {
        runOnUiThread(() -> {
            if (form != null && (data.isEmpty() || form.generation != fieldGeneration)) {
                // completed_frame chooses the next input owner. Hiding here would
                // dismiss the keyboard just before a terminal takes it over.
                form.remove();
                form = null;
                if (!shown) restFocus();
            }
            if (data.isEmpty()) return;
            try {
                org.json.JSONObject state = new org.json.JSONObject(data);
                boolean fresh = form == null;
                if (fresh) form = new FormField(this, fieldGeneration, state);
                form.update(findViewById(android.R.id.content), acknowledged, state);
                if (fresh && shown) focusForm(form);
            } catch (org.json.JSONException error) {
                Log.e("graffitty", "Invalid native field state");
            }
        });
    }

    /** Hands the open keyboard to {@code field} after discarding any active {@link TerminalIme}
     * composition so focus loss on the hidden editor never commits terminal text into the form. */
    private void focusForm(FormField field) {
        if (field == null || field.blocksEdits()) return;
        if (ime != null) ime.deactivate();
        field.keyboard(true);
    }

    /** Called by GPUI on its own thread, after the {@code gpuiForm} that uncovered field
     * {@code fieldGeneration}: a field built covered takes the open keyboard now. The keyboard
     * epoch stays, so keys {@link TerminalIme} sends until the switch still arrive. */
    public void gpuiFocusForm(int fieldGeneration) {
        runOnUiThread(() -> {
            if (form != null && form.generation == fieldGeneration && shown) focusForm(form);
        });
    }

    void showFormKeyboard(FormField field) {
        if (form != field) return;
        if (shown) focusForm(field);
        else nativeOpenFormKeyboard(field.generation);
    }

    static native void nativeOpenFormKeyboard(int fieldGeneration);

    static native void nativeForm(int generation, int sequence, String text, int start, int end, boolean submit);

    /** Called by GPUI on its own thread: drops the open composition (AndroidTerminalIme.reset). */
    public void gpuiResetKeyboard(boolean shortcut, int epoch) {
        runOnUiThread(() -> {
            if (!shown) return;
            generation = epoch;
            if (form == null) ime.reset(generation, shortcut);
        });
    }

    /** Called by GPUI on its own thread: the app's Ctrl/Alt/Shift for the keyboard `session`. */
    public void gpuiModifierState(String session, int acknowledged, int armed, int locked) {
        runOnUiThread(() -> ime.modifierState(generation, session, acknowledged, armed, locked));
    }

    /** Called by GPUI on its own thread: `{"text"}`, `{"image": base64}`, `{"error"}` or `{}`. */
    public String gpuiReadClipboard() {
        return TerminalClipboard.read(this);
    }

    /** Called by GPUI on its own thread. */
    public void gpuiWriteClipboard(String text) {
        runOnUiThread(() -> {
            ClipboardManager clipboard = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            clipboard.setPrimaryClip(ClipData.newPlainText("Graffitty", text));
            synchronized (richLock) { richClipId = null; richSnapshot.clear(); }
            ClipboardProvider.published(this, null);
        });
    }

    /** Called by GPUI on its own thread for OSC 5522 rich MIME reads ("." lists types). */
    public byte[] gpuiReadClipboardMime(String mime) {
        if (mime == null) return null;
        try {
            ClipboardManager clipboard = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            ClipData clip = clipboard != null ? clipboard.getPrimaryClip() : null;
            if (".".equals(mime)) {
                LinkedHashSet<String> types = new LinkedHashSet<>();
                synchronized (richLock) {
                    if (clip != null && matchesRichClip(clip.getDescription())) types.addAll(richSnapshot.keySet());
                }
                if (clip != null && clip.getItemCount() > 0) {
                    ClipData.Item item = clip.getItemAt(0);
                    if (item.getText() != null || clip.getDescription().hasMimeType("text/plain"))
                        types.add("text/plain");
                    if (item.getHtmlText() != null || clip.getDescription().hasMimeType("text/html"))
                        types.add("text/html");
                    Uri uri = item.getUri();
                    if (uri != null) {
                        String resolved = getContentResolver().getType(uri);
                        if (resolved != null && resolved.contains("/")) types.add(resolved);
                    }
                }
                if (types.isEmpty()) return null;
                return String.join(" ", types).getBytes(StandardCharsets.UTF_8);
            }
            synchronized (richLock) {
                byte[] cached = clip != null && matchesRichClip(clip.getDescription()) ? richSnapshot.get(mime) : null;
                if (cached != null) return cached;
            }
            if (clip == null || clip.getItemCount() == 0) return null;
            ClipData.Item item = clip.getItemAt(0);
            if ("text/plain".equals(mime)) {
                CharSequence text = item.getText();
                return text != null ? text.toString().getBytes(StandardCharsets.UTF_8) : null;
            }
            if ("text/html".equals(mime)) {
                String html = item.getHtmlText();
                return html != null ? html.getBytes(StandardCharsets.UTF_8) : null;
            }
            Uri uri = item.getUri();
            if (uri != null && "content".equals(uri.getScheme())) {
                String resolved = getContentResolver().getType(uri);
                if (mime.equals(resolved)) {
                    try (InputStream in = getContentResolver().openInputStream(uri)) {
                        if (in == null) return null;
                        ByteArrayOutputStream out = new ByteArrayOutputStream();
                        byte[] buf = new byte[16384];
                        int n;
                        while ((n = in.read(buf)) != -1) {
                            if (n > CLIPBOARD_LIMIT - out.size()) return null;
                            out.write(buf, 0, n);
                        }
                        return out.toByteArray();
                    }
                }
            }
            return null;
        } catch (Exception ignored) {
            return null;
        }
    }

    /** Called by GPUI on its own thread for OSC 5522 rich MIME writes. */
    public boolean gpuiWriteClipboardRich(String[] mimes, byte[][] payloads) {
        if (mimes == null || payloads == null || mimes.length == 0 || mimes.length != payloads.length) return false;
        LinkedHashMap<String, byte[]> entries = new LinkedHashMap<>();
        for (int i = 0; i < mimes.length; i++) {
            if (mimes[i] != null && payloads[i] != null) entries.put(mimes[i], payloads[i]);
        }
        if (entries.isEmpty()) return false;
        CountDownLatch latch = new CountDownLatch(1);
        AtomicBoolean ok = new AtomicBoolean(false);
        runOnUiThread(() -> {
            Uri staged = null;
            try {
                ClipboardManager clipboard = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (clipboard == null) return;
                ClipData clip = null;
                byte[] html = entries.get("text/html");
                byte[] plain = entries.get("text/plain");
                if (html != null) {
                    String plainText = plain != null ? new String(plain, StandardCharsets.UTF_8) : "";
                    clip = ClipData.newHtmlText("Graffitty", plainText, new String(html, StandardCharsets.UTF_8));
                } else {
                    Map.Entry<String, byte[]> binary = null;
                    for (Map.Entry<String, byte[]> entry : entries.entrySet()) {
                        if (!"text/plain".equals(entry.getKey())) { binary = entry; break; }
                    }
                    if (binary != null && plain == null) {
                        staged = ClipboardProvider.stage(this, binary.getKey(), binary.getValue());
                        clip = ClipData.newUri(getContentResolver(), "Graffitty", staged);
                    } else if (plain != null) {
                        clip = ClipData.newPlainText("Graffitty", new String(plain, StandardCharsets.UTF_8));
                    }
                }
                if (clip != null) {
                    String id = java.util.UUID.randomUUID().toString();
                    android.os.PersistableBundle extras = new android.os.PersistableBundle();
                    extras.putString(RICH_CLIP_ID, id);
                    clip.getDescription().setExtras(extras);
                    synchronized (richLock) {
                        richClipId = id;
                        richSnapshot.clear();
                        richSnapshot.putAll(entries);
                    }
                    try {
                        clipboard.setPrimaryClip(clip);
                    } catch (RuntimeException failure) {
                        synchronized (richLock) { richClipId = null; richSnapshot.clear(); }
                        throw failure;
                    }
                    ok.set(true);
                    ClipboardProvider.published(this, staged);
                }
            } catch (Exception ignored) {
            } finally {
                if (!ok.get()) ClipboardProvider.discard(this, staged);
                latch.countDown();
            }
        });
        try {
            latch.await(1500, TimeUnit.MILLISECONDS);
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        }
        return ok.get();
    }

    /** Called by GPUI on its own thread: a {@link android.view.HapticFeedbackConstants} vibration. */
    public void gpuiHaptic(int constant) {
        runOnUiThread(() -> getWindow().getDecorView().performHapticFeedback(constant));
    }

    /** Called by GPUI on its own thread: true when the microphone is allowed. Otherwise asks Android
     * for it and returns false; the user taps the microphone again. */
    public boolean gpuiRequestMicrophone() {
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) return true;
        runOnUiThread(() -> requestPermissions(new String[] {Manifest.permission.RECORD_AUDIO}, 0));
        return false;
    }

    // Rasterize before drawing. No separate wall view or GPUI texture can
    // appear between the launch frame and the last frame of the fade.
    private void showLaunchArtwork() {
        ViewGroup decor = (ViewGroup) getWindow().getDecorView();
        int id = getResources().getIdentifier("graffitty_launch", "drawable", getPackageName());
        Drawable artwork = getDrawable(id);
        launchOverlay = new ImageView(this) {
            @Override protected void onSizeChanged(int w, int h, int oldW, int oldH) {
                super.onSizeChanged(w, h, oldW, oldH);
                if (w <= 0 || h <= 0) return;
                Bitmap frame = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
                // The wall is square. Fill the screen and cut off the rest, so a
                // narrow screen, such as a folded phone's, does not squash it.
                int side = Math.max(w, h);
                int left = (w - side) / 2, top = (h - side) / 2;
                artwork.setBounds(left, top, left + side, top + side);
                artwork.draw(new Canvas(frame));
                setImageBitmap(frame);
            }
        };
        launchOverlay.setClickable(true);
        launchOverlay.setImportantForAccessibility(android.view.View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
        // NativeActivity owns the main surface. Its decor is laid out but
        // does not paint children. Give the bitmap its own attached surface.
        android.view.View cover = launchOverlay;
        decor.post(() -> {
            if (launchOverlay != cover || !decor.isAttachedToWindow() || isFinishing() || isDestroyed()
                    || decor.getWindowToken() == null) {
                return;
            }
            WindowManager.LayoutParams params = new WindowManager.LayoutParams(
                    WindowManager.LayoutParams.MATCH_PARENT, WindowManager.LayoutParams.MATCH_PARENT,
                    WindowManager.LayoutParams.TYPE_APPLICATION_PANEL,
                    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
                    PixelFormat.TRANSLUCENT);
            params.token = decor.getWindowToken();
            params.gravity = Gravity.FILL;
            params.windowAnimations = 0;
            if (Build.VERSION.SDK_INT >= 30) {
                params.setFitInsetsTypes(0);
                params.layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS;
            }
            try {
                getWindowManager().addView(cover, params);
            } catch (WindowManager.BadTokenException error) {
                Log.w("graffitty", "Launch artwork token unavailable", error);
                if (launchOverlay == cover) {
                    launchOverlay = null;
                    if (!launched) {
                        launched = true;
                        showHome();
                    }
                }
            }
        });
    }

    public void gpuiLaunchOpacity(float opacity) {
        runOnUiThread(() -> {
            if (launchOverlay == null) return;
            if (!launched) {
                launched = true;
                showHome();
            }
            if (opacity > 0f) {
                launchOverlay.setAlpha(opacity);
            } else {
                if (launchOverlay.getParent() != null) {
                    try {
                        if (isFinishing() || isDestroyed()) getWindowManager().removeViewImmediate(launchOverlay);
                        else getWindowManager().removeView(launchOverlay);
                    } catch (IllegalArgumentException ignored) { }
                }
                launchOverlay = null;
            }
        });
    }

    private void showHome() {
        if (Build.VERSION.SDK_INT >= 31) setTranslucent(false);
        getWindow().setBackgroundDrawable(new ColorDrawable(HOME_BACKGROUND));
    }

    /** Called by GPUI on its own thread: the display's current refresh rate in Hz, which paces its
     * frames (90 or 120 Hz screens, which may change rate while in use). */
    public float gpuiRefreshRate() {
        return getWindowManager().getDefaultDisplay().getRefreshRate();
    }

    /** Called by GPUI on its own thread: opens a link in the browser or the app that handles it. */
    public void gpuiOpenUrl(String url) {
        runOnUiThread(() -> {
            try {
                startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
            } catch (ActivityNotFoundException error) {
                Log.w("graffitty", "No app opens " + url);
            }
        });
    }

    /**
     * Called by GPUI on its own thread: probes Android's hardware video decoders (API 29+,
     * non-secure, non-tunneled) for AV1, HEVC, and H.264, returning {@code codec=implName} lines.
     */
    public String gpuiProbeVideoDecoders() {
        return probeVideoDecoders();
    }

    public static String probeVideoDecoders() {
        if (Build.VERSION.SDK_INT < 29) return "";
        try {
            MediaCodecList list = new MediaCodecList(MediaCodecList.REGULAR_CODECS);
            LinkedHashMap<String, String> implementations = new LinkedHashMap<>();
            for (MediaCodecInfo info : list.getCodecInfos()) {
                if (info == null || info.isEncoder() || !info.isHardwareAccelerated()) continue;
                for (String mime : info.getSupportedTypes()) {
                    String codec;
                    if ("video/av01".equalsIgnoreCase(mime)) codec = "av1";
                    else if ("video/hevc".equalsIgnoreCase(mime)) codec = "hevc";
                    else if ("video/avc".equalsIgnoreCase(mime)) codec = "h264";
                    else continue;
                    if (implementations.containsKey(codec)) continue;
                    MediaCodecInfo.CodecCapabilities capabilities = info.getCapabilitiesForType(mime);
                    if (capabilities == null) continue;
                    if (capabilities.isFeatureRequired(MediaCodecInfo.CodecCapabilities.FEATURE_SecurePlayback)
                            || capabilities.isFeatureRequired(MediaCodecInfo.CodecCapabilities.FEATURE_TunneledPlayback)) {
                        continue;
                    }
                    implementations.put(codec, info.getName());
                }
            }
            StringBuilder out = new StringBuilder();
            for (String codec : new String[] {"av1", "hevc", "h264"}) {
                String impl = implementations.get(codec);
                if (impl != null && !impl.isEmpty()) {
                    if (out.length() > 0) out.append('\n');
                    out.append(codec).append('=').append(impl);
                }
            }
            return out.toString();
        } catch (Exception error) {
            Log.w("graffitty", "MediaCodecList probe failed", error);
            return "";
        }
    }

    // Registered by GPUI when it starts.
    private static native void nativeEvent(int generation, String committed, String preview, int key, int modifiers,
        int unicode, boolean beforeSharedKey);
    private static native void nativeImage(int generation, String result);
    private static native void nativeKeyboardHidden(int generation);
    /** Confirmed IME hide (independent of editor generation/shown state) for resume recovery. */
    private static native void nativeImeHidden();
    /** Back on API 33+: GPUI's thread runs it as KEYCODE_BACK (screen::back). */
    private static native void nativeBack();
    private static native void nativeAccessibility(boolean connected);
    private static native void nativeModifierCommand(String session, int sequence, String operation, int bit);
    private static native void nativeSharedKey(String session, int sequence, int code, int meta, int unicode,
        int edge);
}
