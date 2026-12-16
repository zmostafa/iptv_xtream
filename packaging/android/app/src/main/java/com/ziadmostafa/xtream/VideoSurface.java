package com.ziadmostafa.xtream;

import android.app.Activity;
import android.content.pm.ActivityInfo;
import android.graphics.PixelFormat;
import android.os.Build;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;

/**
 * Full-screen native SurfaceView attached behind NativeActivity's translucent window so libmpv can
 * render zero-copy MediaCodec HDR10 / HLG / Dolby Vision video via vo=gpu-next while Slint draws
 * the OSD and buffering overlay cleanly on top.
 */
public final class VideoSurface {
    static {
        System.loadLibrary("xtream");
    }

    private static SurfaceView surfaceView;

    private VideoSurface() {}

    private static native void onSurfaceCreated(Surface surface);
    private static native void onSurfaceChanged(int width, int height);
    private static native void onSurfaceDestroyed();

    public static void attach(final Activity activity) {
        activity.runOnUiThread(() -> {
            if (surfaceView != null) {
                return;
            }
            activity.getWindow().setFormat(PixelFormat.TRANSLUCENT);
            View content = activity.findViewById(android.R.id.content);
            if (!(content instanceof ViewGroup)) {
                return;
            }
            SurfaceView view = new SurfaceView(activity);
            view.setFocusable(false);
            view.setFocusableInTouchMode(false);
            view.setClickable(false);
            view.setZOrderOnTop(false);
            view.setZOrderMediaOverlay(false);
            view.setVisibility(View.GONE);
            view.getHolder().addCallback(new SurfaceHolder.Callback() {
                @Override
                public void surfaceCreated(SurfaceHolder holder) {
                    Surface surface = holder.getSurface();
                    if (surface != null && surface.isValid()) {
                        onSurfaceCreated(surface);
                    }
                }

                @Override
                public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
                    onSurfaceChanged(width, height);
                }

                @Override
                public void surfaceDestroyed(SurfaceHolder holder) {
                    onSurfaceDestroyed();
                }
            });
            FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.MATCH_PARENT
            );
            ((ViewGroup) content).addView(view, 0, params);
            surfaceView = view;
        });
    }

    public static void setVisible(final Activity activity, final boolean visible) {
        activity.runOnUiThread(() -> {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                activity.getWindow().setColorMode(
                    visible ? ActivityInfo.COLOR_MODE_HDR : ActivityInfo.COLOR_MODE_DEFAULT
                );
            }
            if (surfaceView != null) {
                surfaceView.setVisibility(visible ? View.VISIBLE : View.GONE);
            }
        });
    }
}
