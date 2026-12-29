package io.github.giligili.island;

import android.os.Bundle;

final class VivoAtomicIsland extends AuthorizedTransfer {
    VivoAtomicIsland(SceneAccess access) { super(access, "notification.superx.operation"); }

    @Override Bundle transfer(String scene, Transfer transfer, Controls controls) {
        if (controls.icon() == null || controls.open() == null) return null;
        Bundle base = new Bundle();
        base.putParcelable("notification.superx.baseInfos.icon", controls.icon());
        base.putCharSequence("notification.superx.baseInfos.title", "GiliGili 下载");
        base.putCharSequence("notification.superx.baseInfos.content", transfer.summary());
        Bundle extras = new Bundle();
        extras.putBoolean("notification.superx.showNotify", true);
        extras.putInt("notification.superx.template", 1);
        extras.putParcelable("notification.superx.clickResp", controls.open());
        extras.putString("notification.superx.scene", scene);
        extras.putBundle("notification.superx.baseInfos", base);
        return extras;
    }
}
