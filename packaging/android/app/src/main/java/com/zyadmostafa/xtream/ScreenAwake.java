package com.zyadmostafa.xtream;

import android.app.Activity;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowManager;
import android.view.inputmethod.InputMethodManager;

/**
 * Activity helpers called from Rust through JNI on the UI thread: keeping the screen awake during
 * playback and keeping Slint's hidden IME view from auto-focusing and flashing the TV keyboard on
 * app startup.
 */
public final class ScreenAwake {
    private ScreenAwake() {}

    public static void set(final Activity activity, final boolean on) {
        activity.runOnUiThread(() -> {
            if (on) {
                activity.getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else {
                activity.getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
        });
    }

    public static void suppressStartupKeyboard(final Activity activity) {
        activity.runOnUiThread(() -> {
            View content = activity.findViewById(android.R.id.content);
            if (content instanceof ViewGroup) {
                ViewGroup group = (ViewGroup) content;
                group.setDescendantFocusability(ViewGroup.FOCUS_BEFORE_DESCENDANTS);
                group.setFocusable(true);
                group.setFocusableInTouchMode(true);
                group.requestFocus();
            }
            InputMethodManager imm = activity.getSystemService(InputMethodManager.class);
            if (imm != null && content != null) {
                imm.hideSoftInputFromWindow(content.getWindowToken(), 0);
            }
        });
    }
}
