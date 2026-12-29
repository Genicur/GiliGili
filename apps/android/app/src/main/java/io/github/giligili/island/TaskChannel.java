package io.github.giligili.island;

import android.content.Context;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executor;
import java.util.function.Supplier;

public final class TaskChannel {
    public interface Provider {
        Supplier<Endpoint> probe(Context application);
    }

    public interface Endpoint {
        boolean publish(IslandAdapter.Transfer value);
        void close();
    }

    private final Endpoint endpoint;
    private final Executor worker;
    private final Executor main;
    private boolean sending;
    private volatile boolean closed;
    private IslandAdapter.Transfer pending;
    private Runnable fallback;

    private void finish() {
        worker.execute(() -> {
            try {
                endpoint.close();
            } catch (RuntimeException | LinkageError unavailable) {}
        });
    }

    TaskChannel(Endpoint endpoint, Executor worker, Executor main) {
        this.endpoint = endpoint;
        this.worker = worker;
        this.main = main;
    }

    void update(IslandAdapter.Transfer value, Runnable fallback) {
        if (closed) return;
        this.fallback = fallback;
        if (sending) {
            pending = value;
            return;
        }
        sending = true;
        CompletableFuture.supplyAsync(() -> !closed && endpoint.publish(value), worker)
                .whenCompleteAsync((accepted, failure) -> {
                    sending = false;
                    if (closed) {
                        finish();
                    } else if (failure != null || !Boolean.TRUE.equals(accepted)) {
                        Runnable retry = this.fallback;
                        close();
                        retry.run();
                    } else if (pending != null) {
                        var next = pending;
                        pending = null;
                        update(next, this.fallback);
                    }
                }, main);
    }

    void close() {
        if (closed) return;
        closed = true;
        pending = null;
        fallback = null;
        if (!sending) finish();
    }
}
