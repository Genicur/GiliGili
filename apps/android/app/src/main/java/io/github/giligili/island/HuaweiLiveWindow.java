package io.github.giligili.island;

import android.os.Bundle;

final class HuaweiLiveWindow extends AuthorizedTransfer {
    HuaweiLiveWindow(SceneAccess access) { super(access, "notification.live.operation"); }

    @Override Bundle transfer(String event, Transfer transfer, Controls controls) {
        if (!"PROGRESS".equals(event)) return null;
        Bundle extras = new Bundle();
        extras.putString("notification.live.event", event);
        extras.putInt("notification.live.type", 1);
        extras.putCharSequence("notification.live.titleOverlay", "GiliGili 下载");
        extras.putCharSequence("notification.live.contentOverlay", transfer.summary());
        extras.putBoolean("notification.live.capsuleRemind", false);
        return extras;
    }
}
