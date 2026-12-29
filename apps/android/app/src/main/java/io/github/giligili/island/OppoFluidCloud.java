package io.github.giligili.island;

import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.os.Bundle;
import io.github.giligili.BuildConfig;
import java.util.UUID;
import java.util.function.Supplier;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

final class OppoFluidCloud implements TaskChannel.Endpoint {
    private static final String AUTHORITY = "IntelligentIntent";
    private final Context app;
    private final String id = UUID.randomUUID().toString();
    private IslandAdapter.Transfer active;

    private OppoFluidCloud(Context app) { this.app = app; }

    static Supplier<TaskChannel.Endpoint> probe(Context app) {
        if (BuildConfig.OPPO_TASK_INTENT.isBlank() || BuildConfig.OPPO_TASK_SERVICE.isBlank()
                || !BuildConfig.OPPO_TASK_ICON.startsWith("https://") || BuildConfig.OPPO_TASK_LINK.isBlank()) return null;
        var provider = app.getPackageManager().resolveContentProvider(AUTHORITY, 0);
        int system = ApplicationInfo.FLAG_SYSTEM | ApplicationInfo.FLAG_UPDATED_SYSTEM_APP;
        if (provider == null || !provider.enabled || !provider.exported
                || (provider.applicationInfo.flags & system) == 0) return null;
        return () -> new OppoFluidCloud(app);
    }

    enum Action {
        START(0, 10, "task_start"), UPDATE(1, 20, "in_progress"), END(2, 41, "finished_immediate");

        final int status;
        final int code;
        final String text;

        Action(int status, int code, String text) {
            this.status = status;
            this.code = code;
            this.text = text;
        }
    }

    static String payload(String id, Action action, IslandAdapter.Transfer progress) throws JSONException {
        String value = progress.percent() + "%";
        JSONObject capsule = new JSONObject().put("leftImg", BuildConfig.OPPO_TASK_ICON)
                .put("rightText", value).put("legacyImg", BuildConfig.OPPO_TASK_ICON).put("legacyText", value);
        JSONObject primary = new JSONObject()
                .put("title", new JSONArray().put(new JSONObject().put("text", "GiliGili 下载")))
                .put("content", progress.summary()).put("rightImg", BuildConfig.OPPO_TASK_ICON)
                .put("clickAction", BuildConfig.OPPO_TASK_LINK);
        JSONObject entity = new JSONObject().put("entityName", "TASK").put("entityId", id)
                .put("milestone", new JSONObject().put("code", action.code).put("text", action.text))
                .put("capsule", capsule).put("primary", primary)
                .put("secondaryData", new JSONObject().put("type", "PROGRESS")
                        .put("style", "inside").put("progress", progress.percent())
                        .put("indicatorImg", BuildConfig.OPPO_TASK_ICON));
        return new JSONObject().put("intentName", BuildConfig.OPPO_TASK_INTENT)
                .put("identifier", UUID.randomUUID().toString()).put("timestamp", System.currentTimeMillis())
                .put("serviceId", new JSONObject().put("fluidCloud", BuildConfig.OPPO_TASK_SERVICE))
                .put("intentAction", new JSONObject().put("actionStatus", action.status))
                .put("intentEntity", entity).toString();
    }

    @Override public boolean publish(IslandAdapter.Transfer value) {
        if (!send(active == null ? Action.START : Action.UPDATE, value)) return false;
        active = value;
        return true;
    }

    @Override public void close() {
        if (active != null) send(Action.END, active);
        active = null;
    }

    private boolean send(Action action, IslandAdapter.Transfer value) {
        try (var client = app.getContentResolver().acquireUnstableContentProviderClient(AUTHORITY)) {
            if (client == null) return false;
            Bundle params = new Bundle();
            params.putString("intentData", payload(id, action, value));
            Bundle reply = client.call("shareIntent", null, params);
            String result = reply == null ? null : reply.getString("result");
            return result != null && new JSONObject(result).getInt("code") == 0;
        } catch (Exception | LinkageError unavailable) {
            return false;
        }
    }
}
