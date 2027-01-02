package io.github.giligili;

import android.app.Activity;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import android.view.OrientationEventListener;
import android.view.Surface;
import java.util.function.IntConsumer;

/** A temporary request for the fullscreen Activity only. Never change the system rotation lock. */
public final class WindowRotation {
    interface Host {
        boolean rotatableDisplay();
        Configuration configuration();
        boolean inMultiWindow();
        boolean inPip();
        int requestedOrientation();
        void setRequestedOrientation(int orientation);
        boolean canDetectOrientation();
        boolean autoRotateEnabled();
        boolean naturalLandscape();
        void setWatcherEnabled(boolean enabled);
    }

    private static final class ActivityHost implements Host {
        private final Activity activity;
        private final boolean rotatableDisplay;
        private final OrientationEventListener orientationListener;
        private boolean watching;

        ActivityHost(Activity activity, IntConsumer onPhysicalOrientation) {
            this.activity = activity;
            PackageManager pm = activity.getPackageManager();
            this.rotatableDisplay = !HostDevice.isTelevision(activity)
                    && pm.hasSystemFeature(PackageManager.FEATURE_SCREEN_PORTRAIT)
                    && pm.hasSystemFeature(PackageManager.FEATURE_SCREEN_LANDSCAPE);
            this.orientationListener = rotatableDisplay
                    ? new OrientationEventListener(activity) {
                        @Override public void onOrientationChanged(int orientation) {
                            onPhysicalOrientation.accept(orientation);
                        }
                    }
                    : null;
        }

        @Override public boolean rotatableDisplay() { return rotatableDisplay; }
        @Override public Configuration configuration() { return activity.getResources().getConfiguration(); }
        @Override public boolean inMultiWindow() { return activity.isInMultiWindowMode(); }
        @Override public boolean inPip() { return activity.isInPictureInPictureMode(); }
        @Override public int requestedOrientation() { return activity.getRequestedOrientation(); }
        @Override public void setRequestedOrientation(int orientation) { activity.setRequestedOrientation(orientation); }
        @Override public boolean canDetectOrientation() {
            return orientationListener != null && orientationListener.canDetectOrientation();
        }
        @Override public boolean autoRotateEnabled() {
            return Settings.System.getInt(activity.getContentResolver(), Settings.System.ACCELEROMETER_ROTATION, 0) != 0;
        }
        @Override public boolean naturalLandscape() {
            int rotation = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
                    ? activity.getDisplay().getRotation()
                    : activity.getWindowManager().getDefaultDisplay().getRotation();
            boolean sideways = rotation == Surface.ROTATION_90 || rotation == Surface.ROTATION_270;
            return (configuration().orientation == Configuration.ORIENTATION_LANDSCAPE) != sideways;
        }
        @Override public void setWatcherEnabled(boolean enabled) {
            if (orientationListener == null || watching == enabled) return;
            watching = enabled;
            if (enabled) orientationListener.enable();
            else orientationListener.disable();
        }
    }

    private enum Hold {
        LANDSCAPE, PORTRAIT, RETURN_PORTRAIT
    }

    private static final String HOLD = "orientationHold";
    private static final String PREVIOUS = "orientationBeforeFullscreen";
    private static final String LOCKED = "orientationLocked";
    private final Host host;
    private Integer previous;
    private boolean locked;
    private Hold hold;
    private boolean active = true;
    private int lastPhysicalDegrees = OrientationEventListener.ORIENTATION_UNKNOWN;

    public WindowRotation(Activity activity, Bundle state) {
        this.host = new ActivityHost(activity, this::onPhysicalOrientationChanged);
        restore(state);
    }

    WindowRotation(Host host, Bundle state) {
        this.host = host;
        restore(state);
    }

    private void restore(Bundle state) {
        if (state != null) {
            if (state.containsKey(PREVIOUS)) previous = state.getInt(PREVIOUS);
            locked = state.getBoolean(LOCKED, false);
            String saved = state.getString(HOLD);
            if (saved != null) hold = Hold.valueOf(saved);
        }
    }

    public boolean available() {
        return host.rotatableDisplay() && eligible(host.configuration(), host.inMultiWindow(), host.inPip());
    }

    public boolean isLocked() {
        return locked;
    }

    public boolean isReturningToPortrait() {
        return hold == Hold.RETURN_PORTRAIT;
    }

    public static boolean isReleaseMode(String mode) {
        return "release".equals(mode) || "unlock".equals(mode);
    }

    public static boolean isAllowedOutsideFullscreen(String mode) {
        return isReleaseMode(mode) || "return_portrait".equals(mode);
    }

    static boolean isUprightPortraitDegrees(int degrees) {
        return degrees >= 0 && (degrees <= 30 || degrees >= 330);
    }

    static boolean eligible(Configuration config, boolean multiWindow, boolean pip) {
        return !multiWindow && !pip && config.smallestScreenWidthDp > 0
                && (config.uiMode & Configuration.UI_MODE_TYPE_MASK) != Configuration.UI_MODE_TYPE_TELEVISION
                && (config.orientation == Configuration.ORIENTATION_PORTRAIT
                    || config.orientation == Configuration.ORIENTATION_LANDSCAPE);
    }

    static int targetOrientation(String mode, int currentOrientation) {
        if (mode == null) return ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED;
        return switch (mode) {
            case "toggle" -> currentOrientation == Configuration.ORIENTATION_PORTRAIT
                    ? ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                    : ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT;
            case "landscape" -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE;
            case "portrait" -> ActivityInfo.SCREEN_ORIENTATION_USER_PORTRAIT;
            case "lock" -> ActivityInfo.SCREEN_ORIENTATION_LOCKED;
            default -> ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED;
        };
    }

    public boolean request(String mode) {
        if ("unlock".equals(mode) && locked && shouldFollowLandscape()) {
            locked = false;
            mode = "landscape";
        } else if (isReleaseMode(mode)) {
            release();
            return true;
        }
        boolean returning = "return_portrait".equals(mode);
        if (!available()) {
            if (returning) release();
            return false;
        }
        int current = host.configuration().orientation;
        int next = targetOrientation(returning ? "portrait" : mode, current);
        if (next == ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED) return false;
        if (returning && (current != Configuration.ORIENTATION_LANDSCAPE || !host.canDetectOrientation())) {
            release();
            return true;
        }
        if (previous == null) previous = host.requestedOrientation();
        locked = !returning && (locked || "lock".equals(mode));
        hold = null;
        if (returning) {
            hold = Hold.RETURN_PORTRAIT;
        } else if (locked && next == ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE) {
            next = ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE;
        } else if (!locked && host.canDetectOrientation() && host.autoRotateEnabled()) {
            hold = next == ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE ? Hold.LANDSCAPE : Hold.PORTRAIT;
        }
        lastPhysicalDegrees = OrientationEventListener.ORIENTATION_UNKNOWN;
        host.setRequestedOrientation(next);
        host.setWatcherEnabled(active && hold != null);
        return true;
    }

    public void onFullscreenChanged(boolean fullscreen) {
        if (fullscreen) {
            if (isReturningToPortrait()) release();
            syncLandscape();
        } else if (!isReturningToPortrait()) {
            release();
        }
    }

    private boolean shouldFollowLandscape() {
        return available() && host.configuration().orientation == Configuration.ORIENTATION_LANDSCAPE
                && !host.autoRotateEnabled();
    }

    public void syncLandscape() {
        if (locked || hold != null) return;
        if (previous == null && shouldFollowLandscape()) {
            request("landscape");
        } else if (previous != null && host.requestedOrientation() == ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                && host.autoRotateEnabled()) {
            release();
        }
    }

    public void setActive(boolean active) {
        this.active = active;
        lastPhysicalDegrees = OrientationEventListener.ORIENTATION_UNKNOWN;
        host.setWatcherEnabled(active && hold != null);
    }

    public void onConfigurationChanged() {
        releaseIfAligned();
    }

    void onPhysicalOrientationChanged(int degrees) {
        if (!active || hold == null) return;
        lastPhysicalDegrees = degrees;
        releaseIfAligned();
    }

    private void releaseIfAligned() {
        if (hold == null || lastPhysicalDegrees == OrientationEventListener.ORIENTATION_UNKNOWN) return;
        boolean landscape = hold == Hold.LANDSCAPE;
        int target = landscape ? Configuration.ORIENTATION_LANDSCAPE : Configuration.ORIENTATION_PORTRAIT;
        if (host.configuration().orientation != target) return;
        int degrees = lastPhysicalDegrees;
        boolean aligned = landscape != host.naturalLandscape()
                ? Math.abs(degrees % 180 - 90) <= 30
                : isUprightPortraitDegrees(degrees) || (landscape && Math.abs(degrees - 180) <= 30);
        if (!aligned) return;
        if (isReturningToPortrait() || host.autoRotateEnabled()) {
            release();
        } else {
            hold = null;
            host.setWatcherEnabled(false);
        }
    }

    public void release() {
        locked = false;
        hold = null;
        lastPhysicalDegrees = OrientationEventListener.ORIENTATION_UNKNOWN;
        host.setWatcherEnabled(false);
        if (previous == null) return;
        int request = previous;
        previous = null;
        host.setRequestedOrientation(request);
    }

    public void save(Bundle state) {
        if (previous != null) state.putInt(PREVIOUS, previous);
        if (locked) state.putBoolean(LOCKED, true);
        if (hold != null) state.putString(HOLD, hold.name());
    }
}
