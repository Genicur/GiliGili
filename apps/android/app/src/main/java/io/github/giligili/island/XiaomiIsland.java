package io.github.giligili.island;

import android.content.Context;
import android.os.Bundle;
import android.provider.Settings;
import org.json.JSONException;
import org.json.JSONObject;
import java.util.regex.Pattern;

public final class XiaomiIsland implements IslandAdapter {
    private static final Pattern VIDEO = Pattern.compile(
            "https://www[.]bilibili[.]com/video/(?:BV[a-zA-Z0-9]{10}|av[0-9]+)/?(?:[?]p=[0-9]+)?");

    @Override public boolean available(Context context) { return supported(context); }

    static boolean supported(Context context) {
        return Settings.System.getInt(context.getContentResolver(), "notification_focus_protocol", 0) >= 3;
    }

    @Override public Bundle extras(Content content, Controls controls) {
        if (!(content instanceof Playback playback)) return null;
        String data = shareData(playback.publicUrl(), playback.title(), playback.artist());
        if (data == null) return null;
        Bundle extras = new Bundle();
        extras.putString("miui.focus.param.media", data);
        return extras;
    }

    public static String shareData(String address, String title, String artist) {
        if (address == null || !VIDEO.matcher(address).matches()) return null;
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
