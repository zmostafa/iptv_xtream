package com.ziadmostafa.xtream;

import android.app.NativeActivity;
import android.view.KeyEvent;

/**
 * Subclasses NativeActivity so Shield TV / Android TV remote hardware media buttons
 * (Play/Pause, Fast Forward, Rewind, Next, Previous, Stop, Captions, Menu/Info) are
 * forwarded directly into Rust via JNI instead of being dropped by NativeActivity.
 */
public class MainActivity extends NativeActivity {
    static {
        System.loadLibrary("xtream");
    }

    private static native boolean isPlayerActive();
    private static native boolean onMediaKey(int keyCode);

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        int code = event.getKeyCode();
        if (isMediaKey(code)) {
            if (event.getAction() == KeyEvent.ACTION_DOWN) {
                if (onMediaKey(code)) {
                    return true;
                }
            } else if (event.getAction() == KeyEvent.ACTION_UP) {
                if (isPlayerActive()) {
                    return true;
                }
            }
        }
        return super.dispatchKeyEvent(event);
    }

    private static boolean isMediaKey(int code) {
        switch (code) {
            case KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE:
            case KeyEvent.KEYCODE_MEDIA_PLAY:
            case KeyEvent.KEYCODE_MEDIA_PAUSE:
            case KeyEvent.KEYCODE_MEDIA_FAST_FORWARD:
            case KeyEvent.KEYCODE_MEDIA_REWIND:
            case KeyEvent.KEYCODE_MEDIA_NEXT:
            case KeyEvent.KEYCODE_MEDIA_PREVIOUS:
            case KeyEvent.KEYCODE_MEDIA_STOP:
            case KeyEvent.KEYCODE_CAPTIONS:
            case KeyEvent.KEYCODE_MENU:
            case KeyEvent.KEYCODE_INFO:
                return true;
            default:
                return false;
        }
    }
}
