package io.github.giligili.island;

import android.content.Context;
import android.os.Bundle;

abstract class AuthorizedTransfer implements IslandAdapter {
    private final SceneAccess access;
    private final String operation;
    private String scene;

    AuthorizedTransfer(SceneAccess access, String operation) {
        this.access = access;
        this.operation = operation;
    }

    @Override public final boolean available(Context context) {
        scene = access.authorizedDownloadScene(context);
        return scene != null && !scene.isBlank();
    }

    @Override public final Bundle extras(Content content, Controls controls) {
        if (scene == null || scene.isBlank() || !(content instanceof Transfer transfer)) return null;
        Bundle extras = transfer(scene, transfer, controls);
        if (extras != null) extras.putInt(operation, controls.updating() ? 1 : 0);
        return extras;
    }

    @Override public final boolean finish(Bundle extras) {
        extras.putInt(operation, 2);
        return true;
    }

    abstract Bundle transfer(String scene, Transfer transfer, Controls controls);
}
