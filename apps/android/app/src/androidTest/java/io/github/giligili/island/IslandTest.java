package io.github.giligili.island;

import static io.github.giligili.island.Delivery.Route.*;
import static io.github.giligili.island.Delivery.Scene.*;
import io.github.giligili.DownloadService;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import org.json.JSONObject;

public final class IslandTest {
    private IslandTest() {}

    public static void main(String[] args) throws Exception {
        run();
    }

    public static void run() throws Exception {
        taskSession();
        var progress = DownloadService.Snapshot.fromMap(Map.of(
                "phase", "transferring", "remaining", 2L, "title", "video", "percent", 24L));
        check(progress.phase() == DownloadService.Phase.TRANSFERRING && progress.percent() == 24);
        check(DownloadService.Snapshot.fromMap(Map.of("phase", "idle")) == DownloadService.Snapshot.IDLE);
        check(DownloadService.Snapshot.fromMap(Map.of(
                "phase", "transferring", "remaining", 1, "percent", 105)).percent() == -1);
        SceneAccess denied = new SceneAccess() {
            @Override public Provider provider() { return Provider.HUAWEI; }
            @Override public String authorizedDownloadScene(android.content.Context app) { return ""; }
        };
        check(!new HuaweiLiveWindow(denied).available(null));
        check(!new VivoAtomicIsland(denied).available(null));
        Delivery slot = new Delivery();
        List<Delivery.Route> attempts = new ArrayList<>();
        slot.update(TRANSFER, 10, attempts::add);
        slot.update(TRANSFER, 10, attempts::add);
        check(attempts.equals(List.of(VENDOR)));
        attempts.clear();
        slot.update(TRANSFER, 11, route -> {
            attempts.add(route);
            if (route == VENDOR) throw new SecurityException();
            return true;
        });
        check(attempts.equals(List.of(VENDOR, LIVE)));
        attempts.clear();
        slot.update(TRANSFER, 12, route -> {
            attempts.add(route);
            if (route == LIVE) throw new NoSuchMethodError();
            return route == STANDARD;
        });
        check(attempts.equals(List.of(VENDOR, LIVE, STANDARD)));
        attempts.clear();
        slot.update(STATUS, 12, attempts::add);
        check(attempts.equals(List.of(STANDARD)));
        attempts.clear();
        slot.update(PLAYBACK, 1, route -> {
            attempts.add(route);
            return route == MEDIA;
        });
        check(attempts.equals(List.of(VENDOR, MEDIA)));
        attempts.clear();
        slot.clear();
        slot.update(PLAYBACK, 1, route -> {
            attempts.add(route);
            return route == STANDARD;
        });
        check(attempts.equals(List.of(VENDOR, MEDIA, STANDARD)));
        attempts.clear();
        slot.update(TRANSFER, 13, route -> false);
        slot.update(TRANSFER, 13, attempts::add);
        check(attempts.equals(List.of(VENDOR)));
        String payload = XiaomiTransfer.payload(new IslandAdapter.Transfer(23, 4));
        JSONObject focus = new JSONObject(payload).getJSONObject("param_v2");
        check(!focus.getBoolean("filterWhenNoPermission") && !focus.getBoolean("enableFloat"));
        check("23%".equals(focus.getJSONObject("param_island").getJSONObject("bigIslandArea")
                .getJSONObject("imageTextInfoLeft").getJSONObject("textInfo").getString("title")));
        String url = "https://www.bilibili.com/video/BV1B7411m7LV?p=2";
        String data = XiaomiIsland.shareData(url, "Video", "Creator");
        check(data != null && url.equals(new JSONObject(data).getJSONObject("param_v2")
                .getJSONObject("param_island").getJSONObject("shareData").getString("shareContent")));
        check(XiaomiIsland.shareData(url + "&tag=discard", "Video", "Creator") == null);
        check(XiaomiIsland.shareData("https://video.bilivideo.com/video/av1", "", "") == null);
    }

    private static void taskSession() throws Exception {
        var transfer = new IslandAdapter.Transfer(17, 3);
        for (var action : OppoFluidCloud.Action.values()) {
            JSONObject body = new JSONObject(OppoFluidCloud.payload("download", action, transfer));
            JSONObject entity = body.getJSONObject("intentEntity");
            check("TASK".equals(entity.getString("entityName")));
            check("download".equals(entity.getString("entityId")));
            check(entity.getJSONObject("secondaryData").getInt("progress") == 17);
            check(body.getJSONObject("intentAction").getInt("actionStatus") == action.ordinal());
        }
        List<Integer> sent = new ArrayList<>();
        ArrayDeque<Runnable> work = new ArrayDeque<>();
        TaskChannel.Endpoint endpoint = new TaskChannel.Endpoint() {
            @Override public boolean publish(IslandAdapter.Transfer value) {
                sent.add(value.percent());
                if (value.percent() == 19) throw new SecurityException();
                return true;
            }

            @Override public void close() { sent.add(-1); }
        };
        TaskChannel task = new TaskChannel(endpoint, work::add, Runnable::run);
        task.update(transfer, () -> sent.add(-2));
        task.update(new IslandAdapter.Transfer(18, 3), () -> sent.add(-3));
        task.update(new IslandAdapter.Transfer(19, 3), () -> sent.add(-4));
        while (!work.isEmpty()) work.remove().run();
        check(sent.equals(List.of(17, 19, -4, -1)));
        sent.clear();
        task = new TaskChannel(endpoint, work::add, Runnable::run);
        task.update(transfer, () -> sent.add(-2));
        task.update(new IslandAdapter.Transfer(19, 3), () -> sent.add(-3));
        task.close();
        while (!work.isEmpty()) work.remove().run();
        check(sent.equals(List.of(-1)));
    }

    private static void check(boolean passed) {
        if (!passed) throw new AssertionError("island routing");
    }
}
