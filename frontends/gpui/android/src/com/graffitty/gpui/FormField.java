package com.graffitty.gpui;

import android.content.Context;
import android.graphics.Color;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.text.method.PasswordTransformationMethod;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.SurfaceView;
import android.view.View;
import android.view.ViewGroup;
import android.widget.PopupWindow;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import com.graffitty.input.TerminalIme;
import org.json.JSONObject;

/** The system editor occupying the focused GPUI form field. All calls run on the UI thread. */
final class FormField extends EditText {
    final int generation;
    private boolean updating = true;
    private int sequence;
    private String published = "";
    private PopupWindow touches;
    private boolean covered, blockEdits;
    private int start, end;

    FormField(GraffittyActivity activity, int generation, JSONObject state) {
        super(activity);
        this.generation = generation;
        setSingleLine(true);
        setShowSoftInputOnFocus(false);
        int kind = state.optInt("kind");
        int flags = kind == 1 ? InputType.TYPE_TEXT_VARIATION_PASSWORD
            : kind == 3 ? InputType.TYPE_TEXT_VARIATION_URI
            : kind == 4 ? InputType.TYPE_CLASS_NUMBER : InputType.TYPE_TEXT_FLAG_CAP_SENTENCES;
        TerminalIme.configureEditor(this, flags, EditorInfo.IME_ACTION_DONE);
        setTextSize(16);
        setPadding(0, 0, 0, 0);
        setTextColor(Color.WHITE);
        setBackgroundColor(Color.rgb(28,28,28));
        setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
        setOnEditorActionListener((v, action, key) -> {
            if (!blockEdits && (key == null || key.getAction() == KeyEvent.ACTION_DOWN)) publish(true);
            return true;
        });
        addTextChangedListener(new TextWatcher() {
            public void beforeTextChanged(CharSequence s, int at, int count, int after) {}
            public void onTextChanged(CharSequence s, int at, int before, int count) {}
            public void afterTextChanged(Editable text) { publish(false); }
        });
    }

    @Override protected void onSelectionChanged(int from, int to) {
        super.onSelectionChanged(from, to);
        if (generation != 0) publish(false);
    }

    private void publish(boolean submit) {
        // The retained IME can still send edits. GPUI restores the original
        // text and selection when the popup closes.
        if (updating || blockEdits || !isAttachedToWindow()) return;
        String text = getText().toString();
        int a = getSelectionStart(), b = getSelectionEnd();
        if (a < 0 || b < 0) return;
        boolean changed = !text.equals(published);
        if (!changed && start == a && end == b && !submit) return;
        published = text;
        start = a;
        end = b;
        GraffittyActivity.nativeForm(generation, ++sequence, changed ? text : null, a, b, submit);
    }

    static SurfaceView surface(View view) {
        if (view instanceof SurfaceView) return (SurfaceView)view;
        if (view instanceof ViewGroup) {
            ViewGroup parent = (ViewGroup)view;
            for (int i = 0; i < parent.getChildCount(); i++) {
                SurfaceView child = surface(parent.getChildAt(i));
                if (child != null) return child;
            }
        }
        return null;
    }

    void update(FrameLayout host, int ack, JSONObject state) {
        updating = true;
        try {
            boolean cover = state.optBoolean("covered");
            blockEdits = state.optBoolean("blockEdits");
            boolean coverageChanged = covered != cover;
            if (coverageChanged) {
                // Keep focus, selection and IME insets stable while the GPUI
                // popup owns the editor's rectangle.
                covered = cover;
                setAlpha(covered ? 0f : 1f);
                setImportantForAccessibility(covered ? IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
                                                    : IMPORTANT_FOR_ACCESSIBILITY_AUTO);
                if (covered) dismissTouches();
            }
            int width = state.optInt("w"), height = state.optInt("h");
            int[] origin = new int[2], parent = new int[2];
            host.getLocationInWindow(parent);
            SurfaceView surface = surface(host);
            if (surface != null) surface.getLocationInWindow(origin);
            int x = state.optInt("x") + origin[0] - parent[0];
            int y = state.optInt("y") + origin[1] - parent[1];
            FrameLayout.LayoutParams layout = (FrameLayout.LayoutParams)getLayoutParams();
            if (layout == null || layout.width != width || layout.height != height
                    || layout.leftMargin != x || layout.topMargin != y) {
                layout = new FrameLayout.LayoutParams(width, height, Gravity.TOP | Gravity.LEFT);
                layout.leftMargin = x;
                layout.topMargin = y;
                if (getParent() == null) host.addView(this, layout); else setLayoutParams(layout);
                if (!covered) post(this::positionTouches);
            } else if (coverageChanged && !covered) {
                post(this::positionTouches);
            }
            setHint(state.optString("hint"));
            boolean masked = state.optBoolean("masked");
            if ((getTransformationMethod() instanceof PasswordTransformationMethod) != masked)
                setTransformationMethod(masked ? PasswordTransformationMethod.getInstance() : null);
            if (ack < sequence) return;
            String text = state.optString("text");
            if (!text.contentEquals(getText())) setText(text);
            int a = Math.min(text.length(), state.optInt("start"));
            int b = Math.min(text.length(), state.optInt("end"));
            if (getSelectionStart() != a || getSelectionEnd() != b) setSelection(a, b);
            published = text;
            start = a;
            end = b;
        } finally { updating = false; }
    }

    // The Activity routes its window's touch queue directly to Rust. Forward
    // contacts over the editor through a non-focusable, field-sized popup.
    // The EditText stays in the Activity so its IME insets resize the GPUI form.
    private void positionTouches() {
        if (covered || !isAttachedToWindow() || getWidth() <= 0 || getHeight() <= 0) return;
        if (touches == null) {
            View receiver = new View(getContext());
            receiver.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
            receiver.setOnTouchListener((view, event) -> dispatchTouchEvent(event));
            touches = new PopupWindow(receiver, getWidth(), getHeight(), false);
            touches.setInputMethodMode(PopupWindow.INPUT_METHOD_NEEDED);
            touches.showAsDropDown(this, 0, -getHeight(), Gravity.START);
        } else {
            touches.update(this, 0, -getHeight(), getWidth(), getHeight());
        }
    }

    @Override public boolean onTouchEvent(android.view.MotionEvent event) {
        if (covered) return false;
        boolean handled = super.onTouchEvent(event);
        if (handled && event.getActionMasked() == android.view.MotionEvent.ACTION_UP && hasFocus())
            ((GraffittyActivity)getContext()).showFormKeyboard(this);
        return handled;
    }

    boolean blocksEdits() {
        return blockEdits;
    }

    /** Only a popup over the whole field ({@code blockEdits}) keeps the keyboard away. Under a
     * toast the hidden editor still takes it: it stays the field's one input owner until blur. */
    void keyboard(boolean visible) {
        InputMethodManager im = (InputMethodManager)getContext().getSystemService(Context.INPUT_METHOD_SERVICE);
        if (visible && blockEdits) return;
        if (visible) { requestFocus(); im.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT); }
        else im.hideSoftInputFromWindow(getWindowToken(), 0);
    }

    private void dismissTouches() {
        if (touches != null) { touches.dismiss(); touches = null; }
    }

    void remove() {
        updating = true;
        dismissTouches();
        if (getParent() instanceof ViewGroup) ((ViewGroup)getParent()).removeView(this);
        setText("");
        published = "";
    }
}
