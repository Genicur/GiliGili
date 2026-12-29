package io.github.giligili;

import android.app.Notification;
import android.os.Build;
import java.util.Locale;
import org.json.JSONException;
import org.json.JSONObject;

public final class MediaIsland {
    private MediaIsland() {}

    public static String style() {
        return switch (Build.BRAND.toLowerCase(Locale.ROOT)) {
            case "oppo", "oneplus", "realme" -> "coloros";
            case "xiaomi", "redmi", "poco" -> "hyperos";
            case "huawei", "honor" -> "left";
            default -> "standard";
        };
    }

    static void attach(Notification notification, String address, String title, String artist) {
        if (!"hyperos".equals(style())) return;
        String payload = shareData(address, title, artist);
        if (payload != null) notification.extras.putString("miui.focus.param.media", payload);
    }

    static String shareData(String address, String title, String artist) {
        if (!address.matches("https://www[.]bilibili[.]com/video/(?:BV[a-zA-Z0-9]{10}|av[0-9]+)/?(?:[?]p=[0-9]+)?")) return null;
        try {
            JSONObject share = new JSONObject().put("title", title).put("content", artist).put("shareContent", address);
            JSONObject island = new JSONObject().put("shareData", share);
            JSONObject params = new JSONObject().put("param_island", island);
            return new JSONObject().put("param_v2", params).toString();
        } catch (JSONException ignored) {
            return null;
        }
    }
}
