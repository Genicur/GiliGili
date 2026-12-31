package io.github.giligili;

import android.net.Uri;
import androidx.media3.common.C;
import androidx.media3.common.util.UnstableApi;
import androidx.media3.datasource.DataSource;
import androidx.media3.datasource.DataSpec;
import androidx.media3.datasource.HttpUtil;
import androidx.media3.datasource.TransferListener;
import java.io.IOException;
import java.io.InterruptedIOException;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.Future;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.SynchronousQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

@UnstableApi
final class StartupRoutes {
    private static final ThreadPoolExecutor connections = new ThreadPoolExecutor(
            0, 8, 5, TimeUnit.SECONDS, new SynchronousQueue<>(),
            job -> new Thread(job, "giligili-connect"));

    private static final class Track {
        final Uri primary;
        final Uri backup;
        final int candidate;
        final AtomicBoolean started = new AtomicBoolean();
        volatile boolean switched;

        Track(Uri primary, Uri backup, int candidate) {
            this.primary = primary;
            this.backup = backup;
            this.candidate = candidate;
        }
    }

    private final List<Track> tracks = new ArrayList<>(3);
    private final int delay;

    StartupRoutes(StartupVideo plan, List<Uri> video, List<Uri> audio) {
        var options = plan == null ? Map.of() : plan.routes();
        delay = options.get("delayMs") instanceof Number n ? n.intValue() : 0;
        if (delay <= 0 || delay > 1000) return;
        add(video, options.get("video"), Math.max(1, audio.size()));
        add(audio, options.get("audio"), 1);
        if (plan.initial() != null && options.get("intro") instanceof String s) {
            Uri backup = Uri.parse(s);
            if ("https".equals(backup.getScheme()) && backup.getHost() != null && backup.getUserInfo() == null) {
                tracks.add(new Track(plan.url(), backup, 0));
            }
        }
    }

    private void add(List<Uri> urls, Object index, int stride) {
        if (index instanceof Number n && n.longValue() > 0 && n.longValue() < urls.size()) {
            tracks.add(new Track(urls.get(0), urls.get(n.intValue()), n.intValue() * stride));
        }
    }

    int candidate() {
        int index = 0;
        for (Track track : tracks) if (track.switched) index += track.candidate;
        return index;
    }

    Connection open(DataSource.Factory factory, List<TransferListener> listeners, DataSpec spec, long total)
            throws IOException {
        if (spec.httpMethod == DataSpec.HTTP_METHOD_GET) {
            for (Track track : tracks) {
                if (!track.primary.equals(spec.uri)) continue;
                if (track.started.compareAndSet(false, true)) {
                    var winner = race(factory, listeners, spec, spec.withUri(track.backup), total, delay);
                    track.switched = winner.backup;
                    android.util.Log.d("GiliGiliMedia", "startup route backup=" + winner.backup);
                    return winner;
                }
                if (track.switched) spec = spec.withUri(track.backup);
                break;
            }
        }
        return new Connection(factory, listeners, spec, total, false, false);
    }

    static final class Connection {
        final DataSource source;
        final boolean backup;
        final long length;
        private byte[] first;
        private int count;
        private int position;

        Connection(DataSource.Factory factory, List<TransferListener> listeners, DataSpec spec, long total,
                boolean prime, boolean backup) throws IOException {
            this.backup = backup;
            source = factory.createDataSource();
            try {
                for (var listener : listeners) source.addTransferListener(listener);
                length = source.open(spec);
                if (backup && (spec.position > 0 || total != C.LENGTH_UNSET || spec.length != C.LENGTH_UNSET)) {
                    String range = source.getResponseHeaders().entrySet().stream()
                            .filter(e -> "Content-Range".equalsIgnoreCase(e.getKey()))
                            .flatMap(e -> e.getValue().stream()).findFirst().orElse(null);
                    long size = HttpUtil.getDocumentSize(range);
                    long end = spec.length == C.LENGTH_UNSET ? size - 1 : spec.position + spec.length - 1;
                    if (size <= end || (total != C.LENGTH_UNSET && size != total)
                            || !("bytes " + spec.position + "-" + end + "/" + size).equals(range)) {
                        throw new IOException("Unexpected media range");
                    }
                }
                if (prime) {
                    int limit = length == C.LENGTH_UNSET ? 32 * 1024 : (int) Math.min(length, 32 * 1024);
                    first = new byte[limit];
                    while (count < limit) {
                        int read = source.read(first, count, limit - count);
                        if (read < 0 && count > 0 && length == C.LENGTH_UNSET) break;
                        if (read <= 0) throw new IOException("Incomplete media response");
                        count += read;
                    }
                    if (count == 0) throw new IOException("Empty media response");
                }
            } catch (IOException | RuntimeException error) {
                discard();
                throw error;
            }
        }

        int read(byte[] data, int offset, int length) throws IOException {
            if (position == count) return source.read(data, offset, length);
            int bytes = Math.min(count - position, length);
            System.arraycopy(first, position, data, offset, bytes);
            position += bytes;
            if (position == count) first = null;
            return bytes;
        }

        void discard() {
            try { source.close(); } catch (IOException ignored) {}
        }
    }

    private static final class Attempt {
        private boolean abandoned;
        private Connection result;
        private IOException failure;
        private Future<?> task;

        void start(ArrayBlockingQueue<Attempt> finished, DataSource.Factory factory,
                List<TransferListener> listeners, DataSpec request, long total, boolean backup) {
            task = connections.submit(() -> {
                Connection opened = null;
                try {
                    opened = new Connection(factory, listeners, request, total, true, backup);
                } catch (IOException error) {
                    failure = error;
                } catch (RuntimeException error) {
                    failure = new IOException("Media connection failed", error);
                }
                synchronized (this) {
                    if (!abandoned) {
                        result = opened;
                        finished.add(this);
                        return;
                    }
                }
                if (opened != null) opened.discard();
            });
        }

        synchronized void cancel() {
            abandoned = true;
            if (task != null) task.cancel(true);
            if (result != null) result.discard();
        }
    }

    static Connection race(DataSource.Factory factory, List<TransferListener> listeners, DataSpec primary,
            DataSpec backup, long total, int delay) throws IOException {
        var finished = new ArrayBlockingQueue<Attempt>(2);
        var main = new Attempt();
        var other = new Attempt();
        Attempt winner = null;
        try {
            try {
                main.start(finished, factory, listeners, primary, total, false);
            } catch (RejectedExecutionException busy) {
                return new Connection(factory, listeners, primary, total, false, false);
            }
            Attempt first = finished.poll(delay, TimeUnit.MILLISECONDS);
            if (first == null || first.failure != null) {
                try {
                    other.start(finished, factory, listeners, backup, total, true);
                } catch (RejectedExecutionException busy) {
                    if (first == null) first = finished.take();
                    if (first.failure != null) throw first.failure;
                }
                if (first == null) first = finished.take();
                if (first.failure != null) first = finished.take();
            }
            if (first.failure != null) throw main.failure;
            winner = first;
            return winner.result;
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
            throw new InterruptedIOException();
        } finally {
            if (winner != main) main.cancel();
            if (winner != other) other.cancel();
        }
    }
}
