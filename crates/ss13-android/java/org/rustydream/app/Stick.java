package org.rustydream.app;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.view.MotionEvent;
import android.view.View;

/** Walks: a stick for the thumb, in eight directions, that holds down W, A, S and D. */
final class Stick extends View {
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private float x, y;
    private int held;
    private static final String[] KEYS = {"W", "A", "S", "D"};

    Stick(Context c) { super(c); }

    @Override protected void onDraw(Canvas c) {
        float r = getWidth() / 2f, d = getResources().getDisplayMetrics().density;
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(0x50101418);
        c.drawCircle(r, r, r - d, paint);
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(d);
        paint.setColor(0x80aab4c0);
        c.drawCircle(r, r, r - d, paint);
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(held == 0 ? 0x70aab4c0 : 0xc0dde3ea);
        c.drawCircle(r + x, r + y, r * 0.38f, paint);
    }

    @Override public boolean onTouchEvent(MotionEvent e) {
        float r = getWidth() / 2f;
        boolean up = e.getActionMasked() == MotionEvent.ACTION_UP || e.getActionMasked() == MotionEvent.ACTION_CANCEL;
        x = up ? 0 : e.getX() - r;
        y = up ? 0 : e.getY() - r;
        float far = (float) Math.hypot(x, y), most = r * 0.62f;
        int now = 0;
        if (far > r * 0.22f) {
            // Eighths of a turn, from east, clockwise.
            int way = Math.floorMod(Math.round((float) (Math.atan2(y, x) / (Math.PI / 4))), 8);
            now = new int[] {8, 12, 4, 6, 2, 3, 1, 9}[way];
        }
        if (far > most) { x *= most / far; y *= most / far; }
        hold(now);
        invalidate();
        return true;
    }

    void hold(int now) {
        for (int i = 0; i < 4; i++)
            if (((held ^ now) >> i & 1) != 0) Native.say("key", KEYS[i], (now >> i & 1) == 1 ? "1" : "0");
        held = now;
    }
}
