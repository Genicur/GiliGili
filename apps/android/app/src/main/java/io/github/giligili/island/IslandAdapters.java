package io.github.giligili.island;

import android.content.Context;
import java.util.ArrayList;
import java.util.List;
import java.util.ServiceConfigurationError;
import java.util.ServiceLoader;
import java.util.concurrent.CompletableFuture;
import java.util.function.Consumer;
import java.util.function.Supplier;

public final class IslandAdapters {
    record Capabilities(List<IslandAdapter> adapters, Supplier<TaskChannel.Endpoint> task) {}
    private static final Capabilities EMPTY = new Capabilities(List.of(), null);
    private static CompletableFuture<Capabilities> current = CompletableFuture.completedFuture(EMPTY);

    private IslandAdapters() {}

    public static void refresh(Context context) {
        if (!current.isDone()) return;
        Context application = context.getApplicationContext();
        current = CompletableFuture.supplyAsync(() -> discover(application))
                .exceptionally(ignored -> EMPTY);
    }

    static CompletableFuture<Capabilities> current() { return current; }

    private static Capabilities discover(Context app) {
        List<IslandAdapter> result = new ArrayList<>();
        Consumer<IslandAdapter> probe = adapter -> {
            try {
                if (adapter.available(app)) result.add(adapter);
            } catch (RuntimeException | LinkageError ignored) {}
        };
        probe.accept(new XiaomiIsland());
        probe.accept(new XiaomiTransfer());
        load(app, SceneAccess.class, access -> probe.accept(switch (access.provider()) {
            case HUAWEI -> new HuaweiLiveWindow(access);
            case VIVO -> new VivoAtomicIsland(access);
        }));
        load(app, IslandAdapter.class, probe);
        List<TaskChannel.Provider> providers = new ArrayList<>();
        providers.add(OppoFluidCloud::probe);
        load(app, TaskChannel.Provider.class, providers::add);
        for (TaskChannel.Provider provider : providers) {
            try {
                var task = provider.probe(app);
                if (task != null) return new Capabilities(List.copyOf(result), task);
            } catch (RuntimeException | LinkageError unavailable) {}
        }
        return new Capabilities(List.copyOf(result), null);
    }

    private static <T> void load(Context app, Class<T> type, Consumer<T> use) {
        try {
            for (T item : ServiceLoader.load(type, app.getClassLoader())) {
                try {
                    use.accept(item);
                } catch (RuntimeException | LinkageError ignored) {}
            }
        } catch (RuntimeException | LinkageError | ServiceConfigurationError unavailable) {}
    }
}
