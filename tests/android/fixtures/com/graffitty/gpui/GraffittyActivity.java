package com.graffitty.gpui;

import android.app.Activity;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.widget.EditText;
import android.widget.FrameLayout;
import org.json.JSONObject;
import org.json.JSONException;

/** Host the production GPUI form editor without loading Rust. */
public class GraffittyActivity extends Activity {
    private static int lastSequence, submissions;
    private static String published;

    static void nativeForm(int generation, int sequence, String text, int start, int end, boolean submit) {
        if (generation != 2) throw new AssertionError("Updating a form must not publish an edit");
        if (text != null) published = text;
        lastSequence = sequence;
        if (submit) submissions++;
    }

    void showFormKeyboard(FormField field) {
        throw new AssertionError("The probe never touches the field");
    }

    public void checkCoveredInput() {
        FrameLayout host = new FrameLayout(this);
        addContentView(host, new ViewGroup.LayoutParams(320, 64));
        lastSequence = submissions = 0;
        published = null;
        try {
            JSONObject state = new JSONObject().put("w", 320).put("h", 64)
                .put("covered", true).put("blockEdits", false).put("text", "");
            FormField field = new FormField(this, 2, state);
            field.update(host, 0, state);
            host.setFocusableInTouchMode(true);
            if (!host.requestFocus()) throw new AssertionError("Could not establish initial focus");
            field.update(host, 0, state.put("blockEdits", true));
            field.keyboard(true);
            if (field.hasFocus()) throw new AssertionError("Modal allowed new editor focus");
            field.update(host, 0, state.put("blockEdits", false));
            field.keyboard(true);
            if (!field.hasFocus()) throw new AssertionError("Toast blocked editor focus");
            InputConnection input = field.onCreateInputConnection(new EditorInfo());
            input.setComposingText("하", 1);
            if (!"하".equals(published)) throw new AssertionError("Lost covered composition");
            field.update(host, lastSequence, state.put("covered", false)
                .put("text", published).put("start", 1).put("end", 1));
            input.commitText("한", 1);
            if (!field.hasFocus() || !"한".equals(published))
                throw new AssertionError("Composition changed across toast dismissal");
            field.update(host, lastSequence, state.put("covered", true).put("text", published));
            input.performEditorAction(EditorInfo.IME_ACTION_DONE);
            if (submissions != 1) throw new AssertionError("Return under toast must submit once");
            field.update(host, lastSequence, state.put("blockEdits", true));
            int before = lastSequence;
            input.commitText("x", 1);
            input.performEditorAction(EditorInfo.IME_ACTION_DONE);
            if (lastSequence != before || submissions != 1)
                throw new AssertionError("Modal leaked edits or Return");
            field.update(host, lastSequence, state.put("covered", false).put("blockEdits", false));
            if (!"한".contentEquals(field.getText())) throw new AssertionError("Modal kept late input");
            input.closeConnection();
            field.remove();
        } catch (JSONException error) {
            throw new AssertionError(error);
        } finally {
            ((ViewGroup)host.getParent()).removeView(host);
        }
    }

    public EditText probeField(int kind, boolean masked, EditText previous) {
        try {
            JSONObject state = new JSONObject().put("kind", kind).put("masked", masked)
                .put("w", 320).put("h", 64).put("text", "demo");
            FormField field = previous == null ? new FormField(this, 1, state) : (FormField)previous;
            FrameLayout host = previous == null ? new FrameLayout(this) : (FrameLayout)field.getParent();
            for (boolean covered : new boolean[] {false, true, false}) {
                field.update(host, 0, state.put("covered", covered).put("blockEdits", covered));
                if (field.getAlpha() != (covered ? 0f : 1f) || field.getParent() != host)
                    throw new AssertionError("Popup coverage must retain the editor and restore its visibility");
            }
            return field;
        } catch (JSONException error) {
            throw new AssertionError(error);
        }
    }
}
