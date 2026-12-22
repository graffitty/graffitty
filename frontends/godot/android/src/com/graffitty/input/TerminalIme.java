package com.graffitty.input;

import android.app.Activity;
import android.graphics.Color;
import android.text.Editable;
import android.text.InputType;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputConnectionWrapper;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import java.lang.reflect.Method;

/** Native composing editor for terminal input. Latin keys stream immediately, Hangul streams each finished
 * syllable, and other composing scripts stay local. Shared by the Godot and GPUI clients; each passes a
 * {@link Sink} for the results.
 *
 * <p>{@link #openField} makes it an ordinary text or password editor instead: the whole composition stays a
 * preview until the keyboard commits it, with no shared modifiers and no image content. */
public final class TerminalIme {
    /** Where the editor's results go. Called on the UI thread. */
    public interface Sink {
        /** Text to send now, the local composition preview, and an optional Android key code to press. */
        void event(int generation, String committed, String preview, int key, int modifiers, int unicode,
            boolean beforeSharedKey);
        /** A pasted or keyboard-inserted image, as {@link TerminalClipboard} JSON. */
        void image(int generation, String result);
        /** The on-screen keyboard's height in pixels, or -1 when only layout can tell. */
        void keyboardHeight(int height);
        /** A SwiftKey shared-modifier command (see {@link ModifierChannel}). */
        void modifierCommand(int generation, String session, int sequence, String operation, int bit);
        /** A SwiftKey shared-modifier key. */
        void sharedKey(int generation, String session, int sequence, int code, int meta, int unicode, int edge);
    }

    private final Activity activity;
    private final Sink sink;
    private final ModifierChannel modifiers;
    private boolean beforeSharedKey;
    private Editor editor;
    private View previousFocus;
    private boolean active, shortcut;
    /** An ordinary text or password field ({@link #openField}), not a terminal. */
    private boolean field;
    private int generation, batch, connectionSerial;
    private String lastPreview = "";
    private int forwarded;
    /** The forwarded text itself: editor text [0, forwarded). */
    private String sent = "";
    private boolean batchDeleteSurrounding, batchShortened;
    private int batchMissing;
    private volatile int keyboardHeight = -1;
    private volatile String surfaceBounds = "[]";

    /** Native content bounds, including system bars; useful for input mapping. */
    public String surfaceBounds() {
        activity.runOnUiThread(() -> {
            android.view.SurfaceView view = findSurface(activity.getWindow().getDecorView());
            if (view == null) { surfaceBounds = "[]"; return; }
            int[] position = new int[2];
            view.getLocationOnScreen(position);
            surfaceBounds = "[" + position[0] + "," + position[1] + ","
                + (position[0] + view.getWidth()) + "," + (position[1] + view.getHeight()) + "]";
        });
        return surfaceBounds;
    }

    private static android.view.SurfaceView findSurface(View view) {
        if (view instanceof android.view.SurfaceView
                && view.getClass().getName().startsWith("org.godotengine.godot."))
            return (android.view.SurfaceView) view;
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int index = 0; index < group.getChildCount(); index++) {
                android.view.SurfaceView result = findSurface(group.getChildAt(index));
                if (result != null) return result;
            }
        }
        return null;
    }

    private View insetObserver;
    private boolean disposed;
    private android.view.ViewTreeObserver.OnGlobalLayoutListener layoutListener;

    public int height() {
        return keyboardHeight;
    }

    /** The Godot client: results go to the object `receiver` through GodotLib.calldeferred. */
    public TerminalIme(Activity activity, long receiver) throws Exception {
        this(activity, godot(receiver));
        RenderSurfaceLifecycle.install(activity);
    }

    public TerminalIme(Activity activity, Sink sink) {
        this.activity = activity;
        this.sink = sink;
        modifiers = new ModifierChannel(new ModifierChannel.Sink() {
            public void state(String session, int sequence, String operation, int bit) {
                if (operation.equals("cycle")) finishBeforeSharedKey();
                sink.modifierCommand(generation, session, sequence, operation, bit);
            }
            public void key(String session, int sequence, int code, int meta, int unicode, int edge) {
                if (edge == 1) finishBeforeSharedKey();
                sink.sharedKey(generation, session, sequence, code, meta, unicode, edge);
            }
        });
        activity.runOnUiThread(this::observeInsets);
    }

    private static Sink godot(long receiver) throws Exception {
        Method callback = Class.forName("org.godotengine.godot.GodotLib")
            .getMethod("calldeferred", long.class, String.class, Object[].class);
        return new Sink() {
            private void call(String method, Object... args) {
                try { callback.invoke(null, receiver, method, args); }
                catch (Exception e) { throw new IllegalStateException("Terminal IME callback " + method, e); }
            }
            public void event(int generation, String committed, String preview, int key, int modifiers, int unicode,
                    boolean beforeSharedKey) {
                call("_native_event", generation, committed, preview, key, modifiers, unicode, beforeSharedKey);
            }
            public void image(int generation, String result) { call("_native_image", generation, result); }
            public void keyboardHeight(int height) { call("_native_keyboard_height", height); }
            public void modifierCommand(int generation, String session, int sequence, String operation, int bit) {
                call("_native_modifier_command", generation, session, sequence, operation, bit);
            }
            public void sharedKey(int generation, String session, int sequence, int code, int meta, int unicode,
                    int edge) {
                call("_native_shared_key", generation, session, sequence, code, meta, unicode, edge);
            }
        };
    }

    private void publishHeight(int value) {
        if (disposed || (value >= 0 && value == keyboardHeight)) return;
        keyboardHeight = value;
        sink.keyboardHeight(value);
    }

    private void observeInsets() {
        if (disposed) return;
        View root = activity.getWindow().getDecorView();
        // A separate observer preserves Godot's own inset/animation listeners.
        insetObserver = new View(activity);
        insetObserver.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        insetObserver.setAlpha(0);
        activity.addContentView(insetObserver, new FrameLayout.LayoutParams(1, 1));
        // A consumed inset can stop child dispatch. The decor's layout observer
        // still receives the final geometry without replacing Godot's listener.
        layoutListener = () -> {
            if (android.os.Build.VERSION.SDK_INT >= 30) readInsets(root.getRootWindowInsets());
            else publishHeight(-1);
        };
        root.getViewTreeObserver().addOnGlobalLayoutListener(layoutListener);
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            insetObserver.setOnApplyWindowInsetsListener((view, insets) -> {
                readInsets(insets);
                return insets;
            });
            insetObserver.setWindowInsetsAnimationCallback(new android.view.WindowInsetsAnimation.Callback(
                    android.view.WindowInsetsAnimation.Callback.DISPATCH_MODE_CONTINUE_ON_SUBTREE) {
                @Override public android.view.WindowInsets onProgress(android.view.WindowInsets insets,
                        java.util.List<android.view.WindowInsetsAnimation> running) {
                    readInsets(insets);
                    return insets;
                }
            });
            readInsets(root.getRootWindowInsets());
            insetObserver.requestApplyInsets();
        } else {
            // Godot measures older Android's keyboard from layout changes. Ask
            // for that measurement only when the native layout actually changes.
            publishHeight(-1);
        }
    }

    private void readInsets(android.view.WindowInsets insets) {
        if (android.os.Build.VERSION.SDK_INT < 30 || insets == null) return;
        View root = activity.getWindow().getDecorView();
        publishHeight(insets.isVisible(android.view.WindowInsets.Type.ime())
            ? Math.max(0, insets.getInsets(android.view.WindowInsets.Type.ime()).bottom - root.getPaddingBottom()) : 0);
    }

    public void dispose() {
        activity.runOnUiThread(() -> {
            modifiers.close();
            disposed = true;
            active = false;
            if (layoutListener != null) activity.getWindow().getDecorView().getViewTreeObserver()
                .removeOnGlobalLayoutListener(layoutListener);
            if (insetObserver != null) {
                insetObserver.setOnApplyWindowInsetsListener(null);
                if (android.os.Build.VERSION.SDK_INT >= 30) insetObserver.setWindowInsetsAnimationCallback(null);
                ((ViewGroup) insetObserver.getParent()).removeView(insetObserver);
                insetObserver = null;
            }
            if (editor != null && editor.getParent() instanceof ViewGroup) {
                imm().hideSoftInputFromWindow(editor.getWindowToken(), 0);
                ((ViewGroup) editor.getParent()).removeView(editor);
            }
        });
    }

    private InputMethodManager imm() {
        return (InputMethodManager) activity.getSystemService(Activity.INPUT_METHOD_SERVICE);
    }

    public void modifierState(int epoch, String session, int acknowledged, int armed, int locked) {
        activity.runOnUiThread(() -> {
            if (active && generation == epoch) modifiers.publish(session, acknowledged, armed, locked);
        });
    }

    private void emit(String committed, String preview, int key) {
        emit(committed, preview, key, 0, 0);
    }

    private void emit(String committed, String preview, int key, int modifiers, int unicode) {
        if (!active) return;
        sink.event(generation, committed, preview, key, modifiers, unicode, beforeSharedKey);
        lastPreview = preview;
    }

    /** Opens the terminal editor. */
    public void open(int epoch) {
        start(epoch, false, InputType.TYPE_TEXT_VARIATION_NORMAL);
    }

    /** Opens an ordinary text editor of {@code variation}: {@link InputType#TYPE_TEXT_VARIATION_NORMAL}, an
     * address ({@link InputType#TYPE_TEXT_VARIATION_URI}, no auto-spacing after a dot), or a password
     * ({@link InputType#TYPE_TEXT_VARIATION_PASSWORD}, without suggestions or learning). */
    public void openField(int epoch, int variation) {
        start(epoch, true, variation);
    }

    /** Keep the IME private even when the user reveals the password text. */
    public static void configureEditor(EditText editor, int flags, int options) {
        boolean secret = (flags & InputType.TYPE_MASK_VARIATION) == InputType.TYPE_TEXT_VARIATION_PASSWORD;
        // Changing the input type can immediately restart a focused keyboard.
        editor.setImeOptions(options | EditorInfo.IME_FLAG_NO_EXTRACT_UI
            | (secret ? EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING : 0));
        editor.setInputType(InputType.TYPE_CLASS_TEXT | flags
            | (secret ? InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS : 0));
    }

    private void start(int epoch, boolean field, int variation) {
        activity.runOnUiThread(() -> {
            generation = epoch;
            connectionSerial++;
            if (editor == null) {
                editor = new Editor();
                editor.setTextColor(Color.TRANSPARENT);
                editor.setBackgroundColor(Color.TRANSPARENT);
                editor.setCursorVisible(false);
                editor.setAlpha(0);
                editor.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
                activity.addContentView(editor, new FrameLayout.LayoutParams(1, 1));
            }
            this.field = field;
            int input = field ? variation : InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_AUTO_CORRECT;
            configureEditor(editor, input, EditorInfo.IME_FLAG_NO_FULLSCREEN);
            previousFocus = activity.getCurrentFocus();
            active = true;
            shortcut = false;
            batch = 0;
            clearBatchState();
            lastPreview = "";
            forwarded = 0;
            sent = "";
            editor.setText("");
            editor.requestFocus();
            imm().restartInput(editor);
            imm().showSoftInput(editor, InputMethodManager.SHOW_IMPLICIT);
            editor.postDelayed(() -> {
                if (active && generation == epoch && editor.hasFocus())
                    imm().showSoftInput(editor, InputMethodManager.SHOW_IMPLICIT);
            }, 250);
        });
    }

    public void close(int epoch) {
        activity.runOnUiThread(() -> {
            modifiers.close();
            generation = epoch;
            connectionSerial++;
            active = false;
            batch = 0;
            clearBatchState();
            lastPreview = "";
            forwarded = 0;
            sent = "";
            if (editor == null) return;
            editor.setText("");
            if (editor.hasFocus()) {
                imm().hideSoftInputFromWindow(editor.getWindowToken(), 0);
                editor.clearFocus();
                if (previousFocus != null && previousFocus != editor) previousFocus.requestFocus();
            }
        });
    }

    /** Releases the editor without hiding the soft keyboard, for handing focus to another view. */
    public void deactivate() {
        activity.runOnUiThread(() -> {
            modifiers.close();
            connectionSerial++;
            active = false;
            batch = 0;
            clearBatchState();
            lastPreview = "";
            forwarded = 0;
            sent = "";
            if (editor != null) {
                BaseInputConnection.removeComposingSpans(editor.getText());
                if (editor.length() > 0) editor.setText("");
            }
        });
    }

    public void reset(int epoch, boolean shortcutMode) {
        activity.runOnUiThread(() -> {
            generation = epoch;
            shortcut = shortcutMode;
            batch = 0;
            clearBatchState();
            lastPreview = "";
            forwarded = 0;
            sent = "";
            if (editor != null && active) {
                // A cleared editor already has no word to discard. Notifying
                // the IME again would reset its selected symbol keyboard.
                if (editor.length() == 0) return;
                connectionSerial++;
                editor.setText("");
                imm().restartInput(editor);
            }
        });
    }

    // Cheonjiin rewrites ㄹ + two dots into 려. Keep the entire candidate
    // editable even when the keyboard marks only the final dot composing.
    private static int vowelStart(String value) {
        int i = value.length();
        while (i > 0) {
            char c = value.charAt(i - 1);
            if (c != 'ㆍ' && c != 'ᆞ' && c != 'ᆢ' && c != '·' && c != '‥') break;
            i--;
        }
        if (i == value.length() || i == 0
                || Character.UnicodeScript.of(value.codePointBefore(i)) != Character.UnicodeScript.HANGUL) return -1;
        return value.offsetByCodePoints(i, -1);
    }

    private void clearBatchState() {
        batchDeleteSurrounding = false;
        batchShortened = false;
        batchMissing = 0;
    }

    private static int commonPrefixLength(String a, String b) {
        int same = 0;
        while (same < a.length() && same < b.length()
                && a.charAt(same) == b.charAt(same)) same++;
        return same;
    }

    private void eraseSentFrom(int keep) {
        int erase = sent.length() - keep;
        if (erase <= 0) return;
        forwarded = keep;
        sent = sent.substring(0, keep);
        for (int i = 0; i < erase; i++) emit("", lastPreview, KeyEvent.KEYCODE_DEL);
    }

    // A keyboard can revise a streamed syllable in either a composing edit
    // or the final commit. Never erase a streamed Latin command for a suggestion.
    private void reconcileHangul(String value) {
        int same = commonPrefixLength(sent, value);
        if (same == sent.length()) return;
        for (int i = same; i < sent.length(); i++) {
            if (Character.UnicodeScript.of(sent.charAt(i)) != Character.UnicodeScript.HANGUL) return;
        }
        eraseSentFrom(same);
    }

    private void flushBatchAndPublish() {
        if (!active || batch > 0) return;
        String value = editor.getText().toString();
        boolean deletedSurrounding = batchDeleteSurrounding;
        boolean shortened = batchShortened;
        int missing = batchMissing;
        clearBatchState();
        if (missing > 0 && !value.isEmpty()) {
            eraseSentFrom(0);
            for (int i = 0; i < missing; i++) emit("", lastPreview, KeyEvent.KEYCODE_DEL);
            publish();
            return;
        }
        if (deletedSurrounding || shortened) {
            eraseSentFrom(commonPrefixLength(sent, value));
        }
        publish();
        for (int i = 0; i < missing; i++) emit("", lastPreview, KeyEvent.KEYCODE_DEL);
    }

    // Called after an InputConnection operation, never from TextWatcher: spans
    // are updated AFTER text mutations, and finishComposingText changes only spans.
    private void publish() {
        if (!active || batch > 0) return;
        Editable text = editor.getText();
        int start = BaseInputConnection.getComposingSpanStart(text);
        int end = BaseInputConnection.getComposingSpanEnd(text);
        if (shortcut) { start = -1; end = -1; }
        String value = text.toString();
        String committed = "", preview = "";
        if (start >= 0 && end > start) {
            // Retain Android's word context for suggestions, but do not wait
            // for Space before sending Latin terminal commands.
            //
            // Hangul sends every syllable but the last, which the next
            // consonant or vowel can still reshape. Other scripts keep the
            // whole composition local.
            //
            // An ordinary field keeps the whole composition local.
            boolean immediate = !field, hangul = !field;
            int vowel = field ? -1 : vowelStart(value);
            if (vowel >= 0) start = Math.min(start, vowel);
            // Samsung 10-key cycles 진ㅅ → 짆 → 진행. Keep the syllable
            // available until the trailing consonant gets its own vowel.
            int tail = value.length() - 1;
            char consonant = value.charAt(tail);
            boolean mayJoin = !field && tail > 0
                && ((consonant >= 'ㄱ' && consonant <= 'ㅎ') || (consonant >= 'ᄀ' && consonant <= 'ᄒ'))
                && value.charAt(tail - 1) >= '가' && value.charAt(tail - 1) <= '힣';
            if (mayJoin) start = Math.min(start, tail - 1);
            int last = start;
            for (int offset = start; offset < value.length();) {
                int cp = value.codePointAt(offset);
                Character.UnicodeScript script = Character.UnicodeScript.of(cp);
                if (script != Character.UnicodeScript.LATIN
                    && script != Character.UnicodeScript.COMMON) {
                    immediate = false;
                    if (script != Character.UnicodeScript.HANGUL) hangul = false;
                }
                last = offset;
                offset += Character.charCount(cp);
            }
            if (!field) reconcileHangul(value);
            int sendThrough = immediate ? value.length() : start;
            if (!immediate && hangul) {
                boolean open = Character.UnicodeScript.of(value.codePointAt(last)) == Character.UnicodeScript.HANGUL;
                sendThrough = mayJoin ? tail - 1 : vowel >= 0 ? vowel : (open ? last : value.length());
            }
            if (sendThrough > forwarded) committed = value.substring(forwarded, sendThrough);
            forwarded = Math.max(forwarded, sendThrough);
            sent += committed;
            if (!immediate) preview = value.substring(Math.max(start, Math.min(forwarded, value.length())));
            // Suggestions can append characters, but must never generate remote
            // Backspaces to rewrite letters which may have executed commands.
            if (start > 0) {
                text.delete(0, start);
                forwarded = Math.max(0, forwarded - start);
                sent = sent.substring(Math.min(start, sent.length()));
            }
        } else {
            if (!field && !shortcut) reconcileHangul(value);
            committed = value.substring(Math.min(forwarded, value.length()));
            forwarded = 0;
            sent = "";
            BaseInputConnection.removeComposingSpans(text);
            text.clear();
        }
        if (!committed.isEmpty() || !preview.equals(lastPreview)) emit(committed, preview, 0);
        imm().updateSelection(editor, editor.getSelectionStart(), editor.getSelectionEnd(),
            BaseInputConnection.getComposingSpanStart(text), BaseInputConnection.getComposingSpanEnd(text));
    }

    private void explicitDeletion(int oldLength) {
        int removed = Math.max(0, oldLength - editor.length());
        int local = Math.max(0, oldLength - forwarded);
        int remote = Math.max(0, removed - local);
        forwarded = Math.max(0, forwarded - remote);
        sent = sent.substring(0, Math.min(forwarded, sent.length()));
        for (int i = 0; i < remote; i++) emit("", lastPreview, KeyEvent.KEYCODE_DEL);
    }

    private void finish() {
        if (editor == null) return;
        BaseInputConnection.removeComposingSpans(editor.getText());
        int saved = batch; batch = 0; flushBatchAndPublish(); batch = saved;
    }

    private void finishBeforeSharedKey() {
        beforeSharedKey = true;
        try { finish(); }
        finally { beforeSharedKey = false; }
    }

    private final class Editor extends EditText {
        Editor() { super(activity); }

        @Override public boolean onTextContextMenuItem(int id) {
            if (active && !field && id == android.R.id.paste) {
                String result = TerminalClipboard.read(activity);
                try {
                    org.json.JSONObject value = new org.json.JSONObject(result);
                    if (value.has("image") || value.has("error")) {
                        finish();
                        sink.image(generation, result);
                        return true;
                    }
                } catch (org.json.JSONException ignored) {}
            }
            return super.onTextContextMenuItem(id);
        }

        @Override public InputConnection onCreateInputConnection(EditorInfo attrs) {
            InputConnection original = super.onCreateInputConnection(attrs);
            if (original == null) return null;
            modifiers.close();
            // Images and the shared Ctrl/Alt/Shift are for terminals only.
            if (!field) {
                attrs.contentMimeTypes = new String[]{"image/png", "image/jpeg", "image/webp", "image/gif", "image/bmp", "image/tiff"};
                if (attrs.extras == null) attrs.extras = new android.os.Bundle();
                attrs.extras.putInt(ModifierChannel.ACTION, 1);
            }
            final int serial = ++connectionSerial;
            return new InputConnectionWrapper(original, false) {
                private boolean valid() { return active && connectionSerial == serial; }
                @Override public boolean commitContent(android.view.inputmethod.InputContentInfo content, int flags, android.os.Bundle opts) {
                    if (!valid() || field || content == null || !content.getDescription().hasMimeType("image/*")) return false;
                    boolean permission = (flags & InputConnection.INPUT_CONTENT_GRANT_READ_URI_PERMISSION) != 0;
                    try {
                        if (permission) content.requestPermission();
                        finish();
                        // Read while the IME's temporary URI grant is held. The
                        // receiver's generation check prevents late delivery.
                        String result = TerminalClipboard.image(activity, content.getContentUri());
                        sink.image(generation, result);
                        return true;
                    } catch (Exception error) {
                        sink.image(generation, TerminalClipboard.failure(error));
                        return true;
                    } finally {
                        if (permission) try { content.releasePermission(); } catch (Exception ignored) {}
                    }
                }
                @Override public boolean performPrivateCommand(String action, android.os.Bundle data) {
                    if (!valid()) return false;
                    if (!ModifierChannel.ACTION.equals(action)) return super.performPrivateCommand(action, data);
                    return !field && modifiers.handle(data);
                }
                @Override public void closeConnection() {
                    if (valid()) { modifiers.close(); connectionSerial++; }
                    super.closeConnection();
                }
                @Override public boolean beginBatchEdit() {
                    if (!valid()) return false;
                    if (batch == 0) clearBatchState();
                    batch++; return super.beginBatchEdit();
                }
                @Override public boolean endBatchEdit() {
                    if (!valid()) return false;
                    boolean result = super.endBatchEdit();
                    batch = Math.max(0, batch - 1); flushBatchAndPublish(); return result;
                }
                @Override public boolean setComposingText(CharSequence text, int cursor) {
                    if (!valid()) return false;
                    int oldLength = editor.length();
                    String oldText = editor.getText().toString();
                    boolean result = super.setComposingText(text, cursor);
                    String newText = editor.getText().toString();
                    // Some keyboards implement Backspace by shortening the
                    // composing span rather than deleteSurroundingText.
                    if (oldText.startsWith(newText) && newText.length() < oldLength) {
                        if (batch > 0) {
                            if (newText.length() < forwarded) batchShortened = true;
                        } else {
                            explicitDeletion(oldLength);
                        }
                    }
                    publish(); return result;
                }
                @Override public boolean commitText(CharSequence text, int cursor) {
                    if (!valid()) return false;
                    boolean result = super.commitText(text, cursor); publish(); return result;
                }
                @Override public boolean finishComposingText() {
                    if (!valid()) return false;
                    boolean result = super.finishComposingText(); publish(); return result;
                }
                @Override public boolean setComposingRegion(int start, int end) {
                    if (!valid()) return false;
                    boolean result = super.setComposingRegion(start, end); publish(); return result;
                }
                @Override public boolean deleteSurroundingText(int before, int after) {
                    if (!valid()) return false;
                    int missing = Math.max(0, before - Math.max(0, editor.getSelectionStart()));
                    int oldLength = editor.length();
                    boolean result = super.deleteSurroundingText(before, after);
                    if (batch > 0) {
                        batchDeleteSurrounding = true;
                        batchMissing += missing;
                        return result;
                    }
                    explicitDeletion(oldLength); publish();
                    for (int i = 0; i < missing; i++) emit("", lastPreview, KeyEvent.KEYCODE_DEL);
                    return result;
                }
                @Override public boolean deleteSurroundingTextInCodePoints(int before, int after) {
                    if (!valid()) return false;
                    int position = Math.max(0, editor.getSelectionStart());
                    int missing = Math.max(0, before - Character.codePointCount(editor.getText(), 0, position));
                    int oldLength = editor.length();
                    boolean result = super.deleteSurroundingTextInCodePoints(before, after);
                    if (batch > 0) {
                        batchDeleteSurrounding = true;
                        batchMissing += missing;
                        return result;
                    }
                    explicitDeletion(oldLength); publish();
                    for (int i = 0; i < missing; i++) emit("", lastPreview, KeyEvent.KEYCODE_DEL);
                    return result;
                }
                @Override public boolean performEditorAction(int action) {
                    if (!valid()) return false;
                    finish(); emit("", "", KeyEvent.KEYCODE_ENTER); return true;
                }
                @Override public boolean sendKeyEvent(KeyEvent event) {
                    if (!valid() || event == null) return false;
                    // Dispatch straight to our Editor instead of bouncing through
                    // ViewRootImpl.dispatchKeyFromIme, which NativeActivity's
                    // NativePostImeInputStage intercepts before Editor.onKeyDown runs.
                    if (event.getAction() == KeyEvent.ACTION_DOWN) {
                        return editor.onKeyDown(event.getKeyCode(), event);
                    }
                    if (event.getAction() == KeyEvent.ACTION_UP) {
                        return editor.onKeyUp(event.getKeyCode(), event);
                    }
                    return super.sendKeyEvent(event);
                }
            };
        }

        @Override public boolean onKeyDown(int code, KeyEvent event) {
            if (!active) return super.onKeyDown(code, event);
            int modifiers = (event.isCtrlPressed() ? 1 : 0) | (event.isAltPressed() ? 2 : 0)
                | (event.isShiftPressed() ? 4 : 0) | (event.isMetaPressed() ? 8 : 0);
            if (!KeyEvent.isModifierKey(code)
                && (event.isCtrlPressed() || event.isAltPressed() || event.isMetaPressed())) {
                finishBeforeSharedKey();
                emit("", "", code, modifiers, event.getUnicodeChar(0));
                return true;
            }
            if (code == KeyEvent.KEYCODE_DEL && length() > 0) {
                int oldLength = length();
                boolean result = super.onKeyDown(code, event); explicitDeletion(oldLength); publish(); return result;
            }
            if (code == KeyEvent.KEYCODE_DEL || code == KeyEvent.KEYCODE_FORWARD_DEL
                || code == KeyEvent.KEYCODE_ENTER || code == KeyEvent.KEYCODE_ESCAPE
                || code == KeyEvent.KEYCODE_TAB || code == KeyEvent.KEYCODE_MOVE_HOME
                || code == KeyEvent.KEYCODE_MOVE_END || code == KeyEvent.KEYCODE_PAGE_UP
                || code == KeyEvent.KEYCODE_PAGE_DOWN || code == KeyEvent.KEYCODE_INSERT
                || (code >= KeyEvent.KEYCODE_DPAD_UP && code <= KeyEvent.KEYCODE_DPAD_RIGHT)
                || (code >= KeyEvent.KEYCODE_F1 && code <= KeyEvent.KEYCODE_F12)) {
                // IMEs such as SwiftKey send Shift+arrows as real key chords.
                // Keep Shift here too; it is not a Ctrl/Alt/Meta shortcut above.
                finishBeforeSharedKey(); emit("", "", code, modifiers, 0); return true;
            }
            int oldLength = length();
            String oldText = getText().toString();
            boolean result = super.onKeyDown(code, event);
            String newText = getText().toString();
            if (!newText.equals(oldText)) {
                if (oldText.startsWith(newText)) explicitDeletion(oldLength);
                publish();
            }
            return result;
        }
    }
}
