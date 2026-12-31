package org.rustydream.app;

import android.content.Context;
import android.view.GestureDetector;
import android.view.HapticFeedbackConstants;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;

/** The map. A tap clicks, a long press lists what is there, and dragging drags. */
final class MapView extends SurfaceView implements SurfaceHolder.Callback {
    /** In pixels of the game's, 32 to a tile. */
    int mapW = 672, mapH = 480;
    private final GestureDetector taps;
    private float fromX, fromY;
    private boolean moved, done;

    MapView(Context c) {
        super(c);
        getHolder().addCallback(this);
        taps = new GestureDetector(c, new GestureDetector.SimpleOnGestureListener() {
            @Override public void onLongPress(MotionEvent e) {
                if (moved) return;
                done = true;
                performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
                touch("long", e.getX(), e.getY(), e.getX(), e.getY());
            }
            @Override public boolean onDoubleTap(MotionEvent e) {
                done = true;
                touch("double", e.getX(), e.getY(), e.getX(), e.getY());
                return true;
            }
        });
    }

    @Override protected void onMeasure(int ws, int hs) {
        int w = MeasureSpec.getSize(ws), h = MeasureSpec.getSize(hs);
        if (w * mapH > h * mapW) w = h * mapW / mapH; else h = w * mapH / mapW;
        setMeasuredDimension(w, h);
    }

    @Override public boolean onTouchEvent(MotionEvent e) {
        switch (e.getActionMasked()) {
            case MotionEvent.ACTION_DOWN: fromX = e.getX(); fromY = e.getY(); moved = done = false; break;
            case MotionEvent.ACTION_MOVE:
                moved |= Math.hypot(e.getX() - fromX, e.getY() - fromY) > 14 * getResources().getDisplayMetrics().density;
                break;
        }
        taps.onTouchEvent(e);
        if (e.getActionMasked() == MotionEvent.ACTION_UP && !done) {
            if (moved) touch("drag", fromX, fromY, e.getX(), e.getY());
            else touch("tap", fromX, fromY, fromX, fromY);
        }
        return true;
    }

    private void touch(String how, float x, float y, float x2, float y2) {
        float w = getWidth(), h = getHeight();
        Native.say("touch", how, "" + x / w, "" + y / h, "" + x2 / w, "" + y2 / h);
    }

    @Override public void surfaceCreated(SurfaceHolder h) { Native.surface(h.getSurface()); }
    @Override public void surfaceChanged(SurfaceHolder h, int f, int w, int t) { }
    @Override public void surfaceDestroyed(SurfaceHolder h) { Native.surface(null); }
}
