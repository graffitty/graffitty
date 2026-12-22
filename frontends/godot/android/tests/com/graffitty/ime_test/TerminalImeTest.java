package com.graffitty.ime_test;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Intent;
import android.os.Bundle;
import android.os.SystemClock;
import android.text.InputType;
import android.view.InputDevice;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.widget.EditText;
import com.graffitty.input.TerminalIme;
import org.godotengine.godot.GodotLib;

/** Exercise real InputConnection dispatch, including SwiftKey's balanced Shift chords. */
public final class TerminalImeTest extends Instrumentation {
    public static final class EditorActivity extends com.graffitty.gpui.GraffittyActivity {}
    private TerminalIme ime;
    private EditText editor;
    private InputConnection connection;

    @Override public void onCreate(Bundle args) { super.onCreate(args); start(); }

    private void key(int action, int code, int meta) {
        long now = SystemClock.uptimeMillis();
        // BaseInputConnection returns false even after queuing the event.
        connection.sendKeyEvent(new KeyEvent(now, now, action, code, 0, meta,
            KeyCharacterMap.VIRTUAL_KEYBOARD, 0, KeyEvent.FLAG_SOFT_KEYBOARD,
            InputDevice.SOURCE_KEYBOARD));
    }

    private void arrow(int code, boolean shift) {
        int meta = shift ? KeyEvent.META_SHIFT_ON | KeyEvent.META_SHIFT_LEFT_ON : 0;
        if (shift) key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_SHIFT_LEFT, meta);
        key(KeyEvent.ACTION_DOWN, code, meta);
        key(KeyEvent.ACTION_UP, code, meta);
        if (shift) key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_SHIFT_LEFT, 0);
    }

    /** The host's text after replaying every committed string and Backspace. */
    private String remote() {
        StringBuilder text = new StringBuilder();
        for (Object[] event : GodotLib.events) {
            text.append((String) event[1]);
            if (event[3].equals(KeyEvent.KEYCODE_DEL) && text.length() > 0) text.setLength(text.length() - 1);
        }
        return text.toString();
    }

    private String preview() {
        return GodotLib.events.isEmpty() ? "" : (String) GodotLib.events.get(GodotLib.events.size() - 1)[2];
    }

    private int delCount() {
        int count = 0;
        for (Object[] event : GodotLib.events) {
            if (event[3].equals(KeyEvent.KEYCODE_DEL)) count++;
        }
        return count;
    }

    private void checkBatchEdits() {
        // Samsung Keyboard may clear or delete the composing span mid-batch
        // before setting the revised syllable. Only changed streamed syllables
        // should emit KEYCODE_DEL once endBatchEdit finishes.
        InputConnection input = editor.onCreateInputConnection(new EditorInfo());
        GodotLib.events.clear();
        input.setComposingText("안녕하", 1);
        if (!remote().equals("안녕") || !preview().equals("하"))
            throw new AssertionError("Batch Hangul setup failed: " + remote() + "/" + preview());
        GodotLib.events.clear();
        input.beginBatchEdit();
        input.setComposingText("", 1);
        input.setComposingText("안녀", 1);
        input.endBatchEdit();
        if (delCount() != 1 || !preview().equals("녀"))
            throw new AssertionError("Batch Hangul clear+rewrite should emit 1 DEL and preview 녀, got "
                + delCount() + " DELs, preview=" + preview());
        for (Object[] event : GodotLib.events) {
            if (!((String) event[1]).isEmpty())
                throw new AssertionError("Batch Hangul revision must not re-send unchanged prefix: " + event[1]);
        }
        input.commitText("안녀", 1);

        GodotLib.events.clear();
        input.setComposingText("안녕하", 1);
        GodotLib.events.clear();
        input.beginBatchEdit();
        input.deleteSurroundingText(3, 0);
        input.setComposingText("안녀", 1);
        input.endBatchEdit();
        if (delCount() != 1 || !preview().equals("녀"))
            throw new AssertionError("Batch Hangul deleteSurroundingText+rewrite should emit 1 DEL, got "
                + delCount() + " DELs, preview=" + preview());
        input.commitText("안녀", 1);

        // Explicit Latin deletion and replacement inside a batch still emits DEL.
        GodotLib.events.clear();
        input.setComposingText("abc", 1);
        input.beginBatchEdit();
        input.deleteSurroundingText(1, 0);
        input.finishComposingText();
        input.commitText("d", 1);
        input.endBatchEdit();
        if (!remote().equals("abd") || delCount() != 1)
            throw new AssertionError("Batch Latin delete+commit expected abd with 1 DEL, got "
                + remote() + " (" + delCount() + " DELs)");

        // Latin Backspace-via-setComposingText shortening + rewrite inside a batch still emits DEL.
        GodotLib.events.clear();
        input.setComposingText("abc", 1);
        input.beginBatchEdit();
        input.setComposingText("ab", 1);
        input.setComposingText("abd", 1);
        input.endBatchEdit();
        if (!remote().equals("abd") || delCount() != 1)
            throw new AssertionError("Batch Latin shorten+rewrite expected abd with 1 DEL, got "
                + remote() + " (" + delCount() + " DELs)");
        input.finishComposingText();

        // Deleting past editor start inside a batch emits missing DELs before replacement text.
        GodotLib.events.clear();
        input.setComposingText("a", 1);
        GodotLib.events.clear();
        input.beginBatchEdit();
        input.deleteSurroundingText(2, 0);
        input.commitText("ab", 1);
        input.endBatchEdit();
        if (delCount() != 2 || GodotLib.events.size() < 3
                || !GodotLib.events.get(0)[3].equals(KeyEvent.KEYCODE_DEL)
                || !GodotLib.events.get(1)[3].equals(KeyEvent.KEYCODE_DEL)
                || !GodotLib.events.get(2)[1].equals("ab"))
            throw new AssertionError("Batch delete past start must emit missing DELs before replacement text");
    }

    private void checkKey(int index, int code, int modifiers) {
        Object[] event = GodotLib.events.get(index);
        if (!event[3].equals(code) || !event[4].equals(modifiers))
            throw new AssertionError("Expected key " + code + " modifiers " + modifiers
                + ", got " + event[3] + "/" + event[4]);
    }

    private Bundle sharedCommand(int sequence, String operation) {
        Bundle data = new Bundle();
        data.putString("session", "keyboard-test"); data.putInt("seq", sequence);
        data.putString("op", operation); data.putInt("gesture", 1);
        return data;
    }

    private void checkSharedModifiers() {
        String action = "com.graffitty.input.MODIFIERS";
        EditorInfo info = new EditorInfo();
        InputConnection input = editor.onCreateInputConnection(info);
        if (info.extras == null || info.extras.getInt(action) != 1)
            throw new AssertionError("Editor must advertise the protocol");
        java.util.List<Bundle> replies = new java.util.ArrayList<>();
        Bundle hello = sharedCommand(1, "hello");
        hello.putParcelable("reply", new android.os.ResultReceiver(null) {
            @Override protected void onReceiveResult(int result, Bundle data) { replies.add(data); }
        });
        android.os.Parcel parcel = android.os.Parcel.obtain();
        try {
            hello.writeToParcel(parcel, 0);
            parcel.setDataPosition(0);
            Bundle foreign = Bundle.CREATOR.createFromParcel(parcel);
            foreign.setClassLoader(android.os.ResultReceiver.class.getClassLoader());
            int commands = GodotLib.modifierCommands.size();
            if (input.performPrivateCommand(action, foreign))
                throw new AssertionError("A private receiver class must be rejected without crashing");
            if (GodotLib.modifierCommands.size() != commands)
                throw new AssertionError("Invalid handshake must not change the modifier state");
        } finally { parcel.recycle(); }
        if (!input.performPrivateCommand(action, hello)) throw new AssertionError("Handshake rejected");
        ime.modifierState(1, "keyboard-test", 1, 4, 0);
        ime.modifierState(1, "old-keyboard", 1, 0, 0);
        if (replies.size() != 1 || replies.get(0).getInt("armed") != 4)
            throw new AssertionError("Only the current peer receives toolbar state");
        Bundle cycle = sharedCommand(2, "cycle"); cycle.putInt("bit", 4);
        if (!input.performPrivateCommand(action, cycle) || input.performPrivateCommand(action, cycle))
            throw new AssertionError("Duplicate modifier commands must not cycle twice");
        Object[] edit = GodotLib.modifierCommands.get(GodotLib.modifierCommands.size() - 1);
        if (!edit[3].equals("cycle") || !edit[4].equals(4)) throw new AssertionError("Modifier UI command lost");
        ime.modifierState(1, "keyboard-test", 2, 4, 4);
        if (replies.get(1).getInt("locked") != 4 || replies.get(1).getInt("ack") != 2)
            throw new AssertionError("Locked state must include its acknowledged edit");
        GodotLib.sharedKeys.clear();
        input.setComposingText("한", 1);
        GodotLib.events.clear();
        Bundle begin = sharedCommand(3, "begin"); begin.putInt("key", KeyEvent.KEYCODE_DPAD_LEFT);
        if (!input.performPrivateCommand(action, begin)) throw new AssertionError("Gesture rejected");
        if (GodotLib.events.size() != 1 || !GodotLib.events.get(0)[1].equals("한") ||
                !GodotLib.events.get(0)[6].equals(true))
            throw new AssertionError("Shared gesture must finish composition without consuming its modifier");
        for (int index = 0; index < 50; index++)
            if (!input.performPrivateCommand(action, sharedCommand(4 + index, "repeat")))
                throw new AssertionError("Repeat rejected");
        if (!input.performPrivateCommand(action, sharedCommand(54, "end"))) throw new AssertionError("Release rejected");
        if (GodotLib.sharedKeys.size() != 52) throw new AssertionError("Lost or duplicate gesture edges");
        for (int index = 0; index < 52; index++) {
            Object[] key = GodotLib.sharedKeys.get(index);
            int edge = index == 0 ? 1 : index == 51 ? 3 : 2;
            if (!key[3].equals(KeyEvent.KEYCODE_DPAD_LEFT) || !key[6].equals(edge))
                throw new AssertionError("Hold must preserve down/repeat/up edges");
        }
        begin = sharedCommand(55, "begin"); begin.putInt("key", KeyEvent.KEYCODE_DPAD_RIGHT);
        input.performPrivateCommand(action, begin);
        InputConnection replacement = editor.onCreateInputConnection(new EditorInfo());
        input.closeConnection(); // A late close of the old connection must leave the new one usable.
        if (GodotLib.sharedKeys.size() != 54 || !GodotLib.sharedKeys.get(53)[6].equals(3))
            throw new AssertionError("Connection cancellation must release the active gesture once");
        if (input.performPrivateCommand(action, sharedCommand(56, "repeat")))
            throw new AssertionError("Closed connection accepted another repeat");
        if (!replacement.performPrivateCommand(action, hello))
            throw new AssertionError("Replacement connection rejected its handshake");
        replacement.closeConnection();
    }

    private void checkImageContent() {
        EditorInfo info = new EditorInfo();
        InputConnection input = editor.onCreateInputConnection(info);
        if (!java.util.Arrays.asList(info.contentMimeTypes).contains("image/png"))
            throw new AssertionError("Editor must advertise image paste");
        android.view.inputmethod.InputContentInfo image = new android.view.inputmethod.InputContentInfo(
            android.net.Uri.parse("content://com.graffitty.ime_test.images/fixture"),
            new android.content.ClipDescription("fixture", new String[]{"image/png"}), null);
        GodotLib.images.clear();
        if (!input.commitContent(image, 0, null)) throw new AssertionError("Image content rejected");
        try {
            if (GodotLib.images.size() != 1) throw new AssertionError("Image must be delivered exactly once");
            Object[] event = GodotLib.images.get(0);
            if (!event[0].equals(1) || !new org.json.JSONObject((String) event[1]).getString("image").equals(ImageProvider.PNG))
                throw new AssertionError("Image bytes or generation changed");
        } catch (org.json.JSONException error) { throw new AssertionError(error); }
        input.closeConnection();
        if (input.commitContent(image, 0, null) || GodotLib.images.size() != 1)
            throw new AssertionError("Obsolete input connection delivered image content");
    }

    private void checkDeactivateDiscardsComposition() {
        InputConnection input = editor.onCreateInputConnection(new EditorInfo());
        String action = "com.graffitty.input.MODIFIERS";
        Bundle hello = sharedCommand(1, "hello");
        hello.putParcelable("reply", new android.os.ResultReceiver(null));
        if (!input.performPrivateCommand(action, hello))
            throw new AssertionError("Handshake rejected before deactivate");
        input.setComposingText("한", 1);
        GodotLib.events.clear();
        GodotLib.modifierCommands.clear();
        ime.deactivate();
        if (editor.length() != 0)
            throw new AssertionError("Deactivate must clear composing text");
        if (input.finishComposingText() || input.commitText("글", 1))
            throw new AssertionError("Deactivated connection must reject late IME commits");
        input.closeConnection();
        if (!GodotLib.events.isEmpty())
            throw new AssertionError("Deactivate leaked composition events: " + GodotLib.events.size());
        boolean sawBye = false;
        for (Object[] command : GodotLib.modifierCommands) {
            if ("bye".equals(command[3])) sawBye = true;
        }
        if (!sawBye)
            throw new AssertionError("Deactivate must close the shared modifier channel");
        ime.open(1);
    }

    private static void checkFieldPrivacy(EditorActivity activity) {
        for (int variation : new int[] {InputType.TYPE_TEXT_VARIATION_PASSWORD, InputType.TYPE_TEXT_VARIATION_URI,
                InputType.TYPE_TEXT_VARIATION_PASSWORD, InputType.TYPE_TEXT_FLAG_CAP_SENTENCES}) {
            boolean secret = variation == InputType.TYPE_TEXT_VARIATION_PASSWORD;
            int kind = secret ? 1 : variation == InputType.TYPE_TEXT_VARIATION_URI ? 3 : 0;
            EditText field = null;
            for (int pass = 0; pass < 3; pass++) {
                boolean masked = secret && pass != 1;
                field = activity.probeField(kind, masked, field);
                boolean hidden = field.getTransformationMethod() instanceof android.text.method.PasswordTransformationMethod;
                if (hidden != masked || !"demo".contentEquals(field.getText()))
                    throw new AssertionError("Reveal changed text or failed to toggle masking");
                EditorInfo info = new EditorInfo();
                InputConnection input = field.onCreateInputConnection(info);
                if (input == null || ((info.imeOptions & EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING) != 0) != secret
                        || ((info.inputType & InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS) != 0) != secret
                        || (info.inputType & InputType.TYPE_MASK_VARIATION) != (variation & InputType.TYPE_MASK_VARIATION)
                        || (info.imeOptions & EditorInfo.IME_MASK_ACTION) != EditorInfo.IME_ACTION_DONE)
                    throw new AssertionError("Incorrect IME privacy for field " + variation + " pass " + pass);
                input.closeConnection();
            }
        }
    }

    @Override public void onStart() {
        Bundle result = new Bundle();
        Activity activity = null;
        try {
            activity = startActivitySync(new Intent(getTargetContext(), EditorActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            Activity target = activity;
            runOnMainSync(() -> {
                checkFieldPrivacy((EditorActivity)target);
                ((EditorActivity)target).checkCoveredInput();
                try { ime = new TerminalIme(target, 1); }
                catch (Exception e) { throw new AssertionError(e); }
                ime.open(1);
                editor = (EditText) target.getCurrentFocus();
            });
            waitForIdleSync();
            if (android.os.Build.VERSION.SDK_INT >= 30) runOnMainSync(() -> {
                try {
                    java.lang.reflect.Field field = TerminalIme.class.getDeclaredField("insetObserver");
                    field.setAccessible(true);
                    android.view.View observer = (android.view.View) field.get(ime);
                    GodotLib.heights.clear();
                    int padding = target.getWindow().getDecorView().getPaddingBottom();
                    android.view.WindowInsets shown = new android.view.WindowInsets.Builder()
                        .setInsets(android.view.WindowInsets.Type.ime(), android.graphics.Insets.of(0, 0, 0, 420 + padding))
                        .setVisible(android.view.WindowInsets.Type.ime(), true).build();
                    observer.dispatchApplyWindowInsets(shown);
                    observer.dispatchApplyWindowInsets(shown);
                    if (!GodotLib.heights.equals(java.util.Arrays.asList(420)) || ime.height() != 420)
                        throw new AssertionError("Changed inset emits once; getter returns cached height");
                    observer.dispatchApplyWindowInsets(new android.view.WindowInsets.Builder(shown)
                        .setVisible(android.view.WindowInsets.Type.ime(), false).build());
                    if (!GodotLib.heights.equals(java.util.Arrays.asList(420, 0)) || ime.height() != 0)
                        throw new AssertionError("Keyboard dismissal publishes zero inset");
                } catch (ReflectiveOperationException e) { throw new AssertionError(e); }
            });
            int[] codes = {KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT,
                KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_TAB,
                KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_ESCAPE, KeyEvent.KEYCODE_DEL};
            for (int code : codes) {
                runOnMainSync(() -> {
                    // Focus/startup can replace a connection between UI tasks.
                    connection = editor.onCreateInputConnection(new EditorInfo());
                    GodotLib.events.clear(); arrow(code, true);
                });
                waitForIdleSync();
                if (GodotLib.events.size() != 1) throw new AssertionError("Chord must emit once");
                checkKey(0, code, 4);
            }
            runOnMainSync(() -> {
                connection = editor.onCreateInputConnection(new EditorInfo());
                GodotLib.events.clear();
                for (int n = 0; n < 50; n++) arrow(KeyEvent.KEYCODE_DPAD_LEFT, true);
                arrow(KeyEvent.KEYCODE_DPAD_LEFT, false);
            });
            waitForIdleSync();
            if (GodotLib.events.size() != 51) throw new AssertionError("Lost or duplicated repeats");
            for (int n = 0; n < 50; n++) checkKey(n, KeyEvent.KEYCODE_DPAD_LEFT, 4);
            checkKey(50, KeyEvent.KEYCODE_DPAD_LEFT, 0);
            runOnMainSync(() -> {
                connection = editor.onCreateInputConnection(new EditorInfo());
                connection.setComposingText("한", 1);
                GodotLib.events.clear();
                arrow(KeyEvent.KEYCODE_DPAD_LEFT, true);
            });
            waitForIdleSync();
            if (GodotLib.events.size() != 2 || !GodotLib.events.get(0)[1].equals("한"))
                throw new AssertionError("Arrow must commit composition before moving");
            checkKey(1, KeyEvent.KEYCODE_DPAD_LEFT, 4);
            for (String dots : new String[]{"ㆍㆍ", "ᆢ", "‥", "··"}) {
                runOnMainSync(() -> {
                    connection = editor.onCreateInputConnection(new EditorInfo());
                    GodotLib.events.clear();
                    for (String step : new String[]{"입", "입ㄴ", "입ㄹ", "입ㄹㆍ", "입ㄹ" + dots})
                        connection.setComposingText(step, 1);
                });
                waitForIdleSync();
                if (!remote().equals("입") || !preview().equals("ㄹ" + dots))
                    throw new AssertionError("Cheonjiin sent the consonant before its vowel");
                runOnMainSync(() -> {
                    connection.setComposingText("입려", 1);
                    connection.commitText("입력", 1);
                });
                waitForIdleSync();
                if (!remote().equals("입력") || !preview().isEmpty())
                    throw new AssertionError("Cheonjiin expected 입력, got " + remote());
            }
            runOnMainSync(() -> {
                connection = editor.onCreateInputConnection(new EditorInfo());
                GodotLib.events.clear();
                for (String step : new String[]{"ㅈ", "지", "진", "진ㅅ", "짆"})
                    connection.setComposingText(step, 1);
            });
            waitForIdleSync();
            if (!remote().isEmpty() || !preview().equals("짆"))
                throw new AssertionError("Samsung 10-key must keep 진 local during the consonant cycle");
            runOnMainSync(() -> {
                connection.setComposingText("진히", 1);
                connection.commitText("진행", 1);
            });
            waitForIdleSync();
            if (!remote().equals("진행")) throw new AssertionError("Expected 진행");
            // A keyboard that keeps the whole Korean word composing still
            // delivers each syllable as soon as the next one starts.
            runOnMainSync(() -> {
                connection = editor.onCreateInputConnection(new EditorInfo());
                GodotLib.events.clear();
                for (String step : new String[]{"ㅇ", "아", "안", "안ㄴ", "안녀", "안녕", "안녕ㅎ", "안녕하"})
                    connection.setComposingText(step, 1);
            });
            waitForIdleSync();
            if (!remote().equals("안녕") || !preview().equals("하"))
                throw new AssertionError("Finished syllables stream, the open one previews; got " + remote() + "/" + preview());
            runOnMainSync(() -> {
                for (String step : new String[]{"안녕ㅎ", "안녕", "안녀"}) connection.setComposingText(step, 1);
            });
            waitForIdleSync();
            if (!remote().equals("안") || !preview().equals("녀"))
                throw new AssertionError("Backspace into a sent syllable reopens it; got " + remote() + "/" + preview());
            runOnMainSync(() -> connection.commitText("안녀 ", 1));
            waitForIdleSync();
            if (!remote().equals("안녀 ") || !preview().isEmpty())
                throw new AssertionError("Committing the word sends only the remainder; got " + remote() + "/" + preview());
            runOnMainSync(() -> {
                GodotLib.events.clear();
                connection.setComposingText("안녕하", 1);
                connection.commitText("안녀", 1);
            });
            waitForIdleSync();
            if (!remote().equals("안녀") || !preview().isEmpty())
                throw new AssertionError("Final commit must revise the streamed syllable: " + remote());
            runOnMainSync(() -> {
                GodotLib.events.clear();
                connection.setComposingText("안녕하", 1);
                connection.commitText("", 1);
            });
            waitForIdleSync();
            if (!remote().isEmpty() || !preview().isEmpty())
                throw new AssertionError("Empty commit must erase streamed Hangul syllables: " + remote());
            runOnMainSync(() -> {
                GodotLib.events.clear();
                connection.setComposingText("안녕하", 1);
                connection.setComposingText("hello", 1);
                connection.finishComposingText();
            });
            waitForIdleSync();
            if (!remote().equals("hello") || !preview().isEmpty())
                throw new AssertionError("Latin composing replacement must erase streamed Hangul: " + remote());
            runOnMainSync(() -> {
                GodotLib.events.clear();
                connection.setComposingText("안녕하", 1);
                connection.setComposingText("安寧", 1);
            });
            waitForIdleSync();
            if (!remote().isEmpty() || !preview().equals("安寧"))
                throw new AssertionError("Hanja composing replacement must erase streamed Hangul and preview: " + remote() + "/" + preview());
            runOnMainSync(() -> connection.commitText("安寧", 1));
            waitForIdleSync();
            if (!remote().equals("安寧") || !preview().isEmpty())
                throw new AssertionError("Hanja commit after Hangul replacement failed: " + remote());
            runOnMainSync(() -> {
                connection = editor.onCreateInputConnection(new EditorInfo());
                GodotLib.events.clear();
                connection.setComposingText("にほ", 1);
            });
            waitForIdleSync();
            if (!remote().isEmpty() || !preview().equals("にほ"))
                throw new AssertionError("Other composing scripts stay local; got " + remote() + "/" + preview());
            runOnMainSync(() -> connection.commitText("日本", 1));
            waitForIdleSync();
            if (!remote().equals("日本")) throw new AssertionError("Converted text commits whole; got " + remote());
            runOnMainSync(() -> {
                connection = editor.onCreateInputConnection(new EditorInfo());
                GodotLib.events.clear();
                int ctrl = KeyEvent.META_CTRL_ON | KeyEvent.META_CTRL_LEFT_ON;
                key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_CTRL_LEFT, ctrl);
                key(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ENTER, ctrl);
                key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_ENTER, ctrl);
                key(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_CTRL_LEFT, 0);
                arrow(KeyEvent.KEYCODE_ENTER, false);
            });
            waitForIdleSync();
            if (GodotLib.events.size() != 2) throw new AssertionError("Ctrl+Enter and plain Enter must each emit once; got " + GodotLib.events.size());
            checkKey(0, KeyEvent.KEYCODE_ENTER, 1);
            checkKey(1, KeyEvent.KEYCODE_ENTER, 0);
            runOnMainSync(this::checkBatchEdits);
            runOnMainSync(this::checkSharedModifiers);
            runOnMainSync(this::checkImageContent);
            runOnMainSync(this::checkDeactivateDiscardsComposition);
            boolean actualKeyboard = SwiftKeyChannelTest.run(this, editor, ime);
            result.putString("stream", "PASS: toast composition and modal input, Shift navigation, 50 SwiftKey-style repeats, Hangul, Ctrl+Enter; shared modifier handshake, foreign callback rejection, state replies, duplicate rejection, 50 gesture repeats and connection cancellation"
                + (actualKeyboard ? "; actual SwiftKey connector negotiation, two-way state, repeat and stale-reply rejection" : "") + "\n");
            finish(Activity.RESULT_OK, result);
        } catch (Throwable error) {
            result.putString("stream", "FAIL: " + error + "\n");
            finish(Activity.RESULT_CANCELED, result);
        } finally {
            if (ime != null) ime.dispose();
            if (activity != null) {
                Activity target = activity;
                runOnMainSync(() -> { if (ime != null) ime.close(2); target.finish(); });
            }
        }
    }
}
