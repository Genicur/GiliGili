package io.github.giligili.island;

import android.content.Context;

public interface SceneAccess {
    enum Provider { HUAWEI, VIVO }

    Provider provider();
    String authorizedDownloadScene(Context app);
}
