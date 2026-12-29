package io.github.giligili.island;

import android.app.Notification;
import android.app.NotificationManager;
import android.app.Service;
import android.graphics.Bitmap;
import android.media.session.MediaSession;
import android.os.Bundle;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ForkJoinPool;
import java.util.function.Supplier;

public final class NotificationSlot {
    private Runnable pendingUpgrade;
    private CompletableFuture<IslandAdapters.Capabilities> awaitingProbe;
    private TaskChannel task;
    private boolean rejected;
    private final Delivery delivery = new Delivery();
    private final Service service;
    private final int id;
    private final int type;
    private final String channel;
    private boolean started;
    private IslandAdapter activeAdapter;
    private Notification activeNotification;

    public NotificationSlot(Service service, int id, int type, String channel) {
        this.service = service;
        this.id = id;
        this.type = type;
        this.channel = channel;
    }

    private record MediaKey(IslandAdapter.Playback content, Bitmap artwork, MediaSession.Token token) {}

    public void playback(IslandAdapter.Playback content, Bitmap artwork, MediaSession.Token token,
                         Supplier<Notification.Builder> base) {
        delivery.update(Delivery.Scene.PLAYBACK, new MediaKey(content, artwork, token), route -> {
            Notification.Builder builder = base.get();
            if (route == Delivery.Route.STANDARD) return post(builder.build());
            builder.setStyle(new Notification.MediaStyle().setMediaSession(token).setShowActionsInCompactView(0, 1));
            if (route == Delivery.Route.VENDOR) return vendor(builder, content, null);
            return post(builder.build());
        });
    }

    public void download(Object key, IslandAdapter.Transfer transfer, Supplier<Notification.Builder> base) {
        Delivery.Scene scene = transfer == null ? Delivery.Scene.STATUS : Delivery.Scene.TRANSFER;
        if (scene == Delivery.Scene.STATUS) stopTask();
        delivery.update(scene, key, route -> {
            Notification.Builder builder = base.get();
            if (route == Delivery.Route.VENDOR) return vendor(builder, transfer, () -> {
                rejected = true;
                task = null;
                delivery.clear();
                try {
                    download(key, transfer, base);
                } catch (RuntimeException denied) {}
            });
            if (route == Delivery.Route.LIVE) {
                Notification live = LiveUpdate.progress(service.getSystemService(NotificationManager.class),
                        channel, builder, transfer.percent());
                return live != null && post(live);
            }
            return post(builder.build());
        });
    }

    private boolean vendor(Notification.Builder builder, IslandAdapter.Content content, Runnable fallback) {
        var probe = IslandAdapters.current();
        pendingUpgrade = null;
        if (probe.isDone()) return enhance(builder, content, probe.join(), fallback);
        pendingUpgrade = () -> enhance(builder, content, probe.join(), fallback);
        if (awaitingProbe != probe) {
            awaitingProbe = probe;
            probe.thenRunAsync(() -> {
                if (awaitingProbe != probe) return;
                awaitingProbe = null;
                Runnable upgrade = pendingUpgrade;
                pendingUpgrade = null;
                if (started && upgrade != null && probe == IslandAdapters.current()) upgrade.run();
            }, service.getMainExecutor());
        }
        return false;
    }

    private boolean enhance(Notification.Builder builder, IslandAdapter.Content content,
                            IslandAdapters.Capabilities capabilities, Runnable fallback) {
        if (content instanceof IslandAdapter.Transfer transfer && capabilities.task() != null && !rejected) {
            try {
                NotificationManager manager = service.getSystemService(NotificationManager.class);
                if (manager.areNotificationsEnabled() && manager.getNotificationChannel(channel).getImportance()
                        > NotificationManager.IMPORTANCE_NONE) {
                    if (task == null) task = new TaskChannel(capabilities.task().get(),
                            ForkJoinPool.commonPool(), service.getMainExecutor());
                    post(builder.build());
                    task.update(transfer, fallback);
                    return true;
                }
            } catch (RuntimeException | LinkageError unavailable) {}
            stopTask();
        }
        for (IslandAdapter adapter : capabilities.adapters()) {
            try {
                Notification base = builder.build();
                var controls = new IslandAdapter.Controls(base.getSmallIcon(), base.contentIntent,
                        activeAdapter == adapter);
                Bundle extras = adapter.extras(content, controls);
                if (extras == null || extras.isEmpty()) continue;
                Notification enhanced = base.clone();
                enhanced.extras.putAll(extras);
                post(enhanced, adapter);
                return true;
            } catch (RuntimeException | LinkageError unavailable) {}
        }
        return false;
    }

    private boolean post(Notification notification) {
        return post(notification, null);
    }

    private boolean post(Notification notification, IslandAdapter adapter) {
        if (activeAdapter != adapter) finishAdapter();
        if (started) {
            service.getSystemService(NotificationManager.class).notify(id, notification);
        } else {
            service.startForeground(id, notification, type);
            started = true;
        }
        activeAdapter = adapter;
        activeNotification = adapter == null ? null : notification;
        return true;
    }

    private void finishAdapter() {
        if (activeAdapter == null) return;
        try {
            if (started && activeAdapter.finish(activeNotification.extras)) {
                service.getSystemService(NotificationManager.class).notify(id, activeNotification);
            }
        } catch (RuntimeException | LinkageError unavailable) {}
        activeAdapter = null;
        activeNotification = null;
    }

    private void stopTask() {
        if (task != null) task.close();
        task = null;
        awaitingProbe = null;
        pendingUpgrade = null;
    }

    public void remove() {
        delivery.clear();
        stopTask();
        rejected = false;
        finishAdapter();
        if (started) service.stopForeground(Service.STOP_FOREGROUND_REMOVE);
        started = false;
    }
}
