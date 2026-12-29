package com.graffitty.gpui;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.graphics.Typeface;
import android.text.Selection;
import android.text.Spannable;
import android.util.TypedValue;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import org.json.JSONObject;

/** The outer frame clips a scrolling card without reflowing its text. */
final class SelectableReader extends FrameLayout {
    private final ScrollView scroll;
    private final TextView text;
    final String kind;

    SelectableReader(Context context, String kind) {
        super(context);
        this.kind = kind;
        scroll = new ScrollView(context);
        text = new TextView(context);
        text.setTextIsSelectable(true);
        text.setShowSoftInputOnFocus(false);
        text.setTextColor(kind.equals("messages") ? 0xffffd6d6 : 0xffeeeeee);
        scroll.addView(text, LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT);
        addView(scroll);
    }

    void update(FrameLayout host, JSONObject state) {
        int w = state.optInt("w"), h = state.optInt("h");
        setVisibility(w > 0 && h > 0 ? VISIBLE : GONE);
        setLayoutParams(GraffittyActivity.surfaceLayout(host, state.optInt("x"), state.optInt("y"), w, h));
        LayoutParams layout = new LayoutParams(state.optInt("width"), state.optInt("height"));
        layout.leftMargin = state.optInt("left");
        layout.topMargin = state.optInt("top");
        scroll.setLayoutParams(layout);
        boolean log = state.optBoolean("log");
        text.setTypeface(log ? Typeface.MONOSPACE : Typeface.DEFAULT);
        text.setTextSize(TypedValue.COMPLEX_UNIT_PX, (log ? 13 : 14) * (float)state.optDouble("scale", 1));
        String next = state.optString("text");
        if (!next.contentEquals(text.getText())) {
            boolean follow = (log || kind.equals("messages")) && !scroll.canScrollVertically(1);
            text.setText(next, TextView.BufferType.SPANNABLE);
            if (follow) scroll.post(() -> scroll.scrollTo(0, text.getHeight()));
        }
    }

    static void action(Context context, SelectableReader reader, JSONObject state) {
        String value = state.optString("text");
        TextView field = reader == null ? null : reader.text;
        if (field != null && value.contentEquals(field.getText())) {
            if (!state.optBoolean("copy")) {
                field.requestFocus();
                if (field.getText() instanceof Spannable) Selection.selectAll((Spannable)field.getText());
                return;
            }
            int a = field.getSelectionStart(), b = field.getSelectionEnd();
            if (a >= 0 && b >= 0 && a != b) value = value.substring(Math.min(a,b), Math.max(a,b));
        }
        if (state.optBoolean("copy") && !value.isEmpty()) {
            ClipboardManager clipboard = context.getSystemService(ClipboardManager.class);
            if (clipboard != null) clipboard.setPrimaryClip(ClipData.newPlainText(null, value));
        }
    }
}
