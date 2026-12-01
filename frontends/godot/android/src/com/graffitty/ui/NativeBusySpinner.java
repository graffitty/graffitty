package com.graffitty.ui;

import android.animation.ObjectAnimator;
import android.animation.ValueAnimator;
import android.app.Activity;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.view.View;
import android.view.ViewGroup;
import android.view.animation.LinearInterpolator;
import android.widget.FrameLayout;

/**
 * OS adapter only: turns Godot's busy spinner on Android's UI thread.
 *
 * Godot runs its frame loop on its own render thread. Work that blocks that
 * thread, such as building a workspace, would freeze a spinner Godot draws;
 * this view keeps turning until Godot hides it. It never takes touches.
 * All methods may be called from any thread.
 */
public final class NativeBusySpinner {
    private final Activity activity;
    private Arc view;
    private ObjectAnimator spin;
    private boolean disposed;

    public NativeBusySpinner(Activity activity, int tint, float periodSeconds) {
        this.activity = activity;
        activity.runOnUiThread(() -> create(tint, periodSeconds));
    }

    private void create(int tint, float periodSeconds) {
        if (disposed) return;
        view = new Arc(tint);
        view.setClickable(false);
        view.setFocusable(false);
        view.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        view.setVisibility(View.GONE);
        spin = ObjectAnimator.ofFloat(view, View.ROTATION, 0f, 360f);
        spin.setDuration(Math.max(1L, (long) (periodSeconds * 1000f)));
        spin.setRepeatCount(ValueAnimator.INFINITE);
        spin.setInterpolator(new LinearInterpolator());
        View surface = activity.getWindow().getDecorView().findViewById(android.R.id.content);
        ((ViewGroup) surface).addView(view, new FrameLayout.LayoutParams(1, 1));
    }

    /** Show the spinner over a `size`-pixel square at surface pixels (x, y),
     *  starting at `degrees` so it continues the turn Godot was drawing. */
    public void update(int x, int y, int size, float degrees, boolean visible) {
        activity.runOnUiThread(() -> {
            if (disposed || view == null) return;
            if (!visible) {
                spin.cancel();
                view.setVisibility(View.GONE);
                return;
            }
            FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) view.getLayoutParams();
            if (params.width != size || params.height != size) {
                params.width = size;
                params.height = size;
                view.setLayoutParams(params);
            }
            view.setX(x);
            view.setY(y);
            if (view.getVisibility() != View.VISIBLE) {
                spin.setFloatValues(degrees, degrees + 360f);
                view.setVisibility(View.VISIBLE);
                spin.start();
            }
        });
    }

    public void dispose() {
        activity.runOnUiThread(() -> {
            disposed = true;
            if (spin != null) spin.cancel();
            if (view != null && view.getParent() != null) ((ViewGroup) view.getParent()).removeView(view);
        });
    }

    /** Lucide's loader-circle: a 288-degree arc, radius 9 and stroke 2 on a
     *  24-unit square, with round caps. */
    private final class Arc extends View {
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF oval = new RectF();

        Arc(int tint) {
            super(activity);
            paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeCap(Paint.Cap.ROUND);
            paint.setColor(tint);
        }

        @Override protected void onDraw(Canvas canvas) {
            float unit = Math.min(getWidth(), getHeight()) / 24f;
            float cx = getWidth() / 2f;
            float cy = getHeight() / 2f;
            paint.setStrokeWidth(2f * unit);
            oval.set(cx - 9f * unit, cy - 9f * unit, cx + 9f * unit, cy + 9f * unit);
            canvas.drawArc(oval, 0f, 288f, false, paint);
        }
    }
}
