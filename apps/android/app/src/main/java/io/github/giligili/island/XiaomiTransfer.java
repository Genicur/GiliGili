package io.github.giligili.island;

import android.content.Context;
import android.net.Uri;
import android.os.Bundle;
import org.json.JSONException;
import org.json.JSONObject;

final class XiaomiTransfer implements IslandAdapter {
    private static final String MARK = "miui.focus.pic_imageText";

    @Override public boolean available(Context context) {
        if (!XiaomiIsland.supported(context)) return false;
        Bundle query = new Bundle();
        query.putString("package", context.getPackageName());
        Bundle permission = context.getContentResolver().call(
                Uri.parse("content://miui.statusbar.notification.public"), "canShowFocus", null, query);
        return permission != null && permission.getBoolean("canShowFocus", false);
    }

    @Override public Bundle extras(Content content, Controls controls) {
        if (!(content instanceof Transfer transfer) || controls.icon() == null) return null;
        try {
            Bundle pictures = new Bundle();
            pictures.putParcelable(MARK, controls.icon());
            Bundle extras = new Bundle();
            extras.putBundle("miui.focus.pics", pictures);
            extras.putString("miui.focus.param", payload(transfer));
            return extras;
        } catch (JSONException invalid) {
            return null;
        }
    }

    static String payload(Transfer transfer) throws JSONException {
        JSONObject icon = new JSONObject().put("type", 1).put("pic", MARK);
        JSONObject text = new JSONObject().put("frontTitle", "下载中").put("title", transfer.percent() + "%")
                .put("content", "剩余 " + transfer.remaining() + " 项");
        JSONObject left = new JSONObject().put("type", 1).put("picInfo", icon).put("textInfo", text);
        JSONObject island = new JSONObject().put("islandProperty", 1)
                .put("bigIslandArea", new JSONObject().put("imageTextInfoLeft", left).put("picInfo", icon))
                .put("smallIslandArea", new JSONObject().put("picInfo", icon));
        JSONObject base = new JSONObject().put("type", 2).put("title", "GiliGili 下载").put("content", transfer.summary());
        JSONObject params = new JSONObject().put("protocol", 1).put("business", "download")
                .put("updatable", true).put("enableFloat", false).put("islandFirstFloat", false)
                .put("filterWhenNoPermission", false).put("baseInfo", base).put("param_island", island);
        return new JSONObject().put("param_v2", params).toString();
    }
}
