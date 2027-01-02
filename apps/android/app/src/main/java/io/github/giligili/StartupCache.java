package io.github.giligili;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.NetworkCapabilities;
import android.net.Uri;
import android.os.SystemClock;
import androidx.media3.common.C;
import androidx.media3.common.util.UnstableApi;
import androidx.media3.datasource.ByteArrayDataSource;
import androidx.media3.datasource.DataSource;
import androidx.media3.datasource.DataSpec;
import androidx.media3.datasource.DefaultHttpDataSource;
import androidx.media3.datasource.HttpUtil;
import androidx.media3.datasource.TransferListener;
import androidx.media3.exoplayer.dash.DashUtil;
import androidx.media3.exoplayer.dash.manifest.Representation;
import androidx.media3.extractor.ChunkIndex;
import java.io.IOException;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.BitSet;
import java.util.HashSet;
import java.util.Set;
import java.util.concurrent.LinkedBlockingDeque;
import java.util.function.Consumer;
import java.util.function.LongPredicate;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

@UnstableApi
public final class StartupCache {
    private record Key(Uri uri, String referer, String agent) {}
    private static final int VIDEO_LIMIT = 1024 * 1024;
    private static final int RESUME_LIMIT = 2 * 1024 * 1024;
    private static final int AUDIO_LIMIT = 160 * 1024;
    private static final int CELLULAR_VIDEO_LIMIT = 128 * 1024;
    private static final int CELLULAR_AUDIO_LIMIT = 32 * 1024;
    private static final class Usage {
        final long id;
        final BitSet consumed = new BitSet();
        int downloaded;
        int readers;
        boolean retired;
        boolean finished;

        Usage(long id) { this.id = id; }

        void report() {
            if (!retired || !finished || readers != 0 || downloaded == 0) return;
            int used = consumed.cardinality();
            android.util.Log.i("GiliGiliMedia", "preload ticket=" + id + " downloaded=" + downloaded
                    + " used=" + used + " wasted=" + (downloaded - used));
            downloaded = 0;
        }
    }

    private record Span(long start, byte[] bytes, int valid, long length, long created, boolean cellular, Usage usage) {
        boolean contains(long position) {
            return position >= start && position - start < valid;
        }
    }
    private static final LinkedHashMap<Key, Span> headers = new LinkedHashMap<>();
    private static final LinkedHashMap<Key, Span> segments = new LinkedHashMap<>();
    private static final LinkedBlockingDeque<Runnable> queue = new LinkedBlockingDeque<>(48);
    private static final ThreadPoolExecutor worker = new ThreadPoolExecutor(
            4, 4, 5, TimeUnit.SECONDS, queue, job -> new Thread(job, "giligili-startup"));
    static {
        worker.allowCoreThreadTimeOut(true);
    }
    private static final Set<Work> active = new HashSet<>();
    private static long promoted;

    private StartupCache() {}

    private static final class Work implements Runnable {
        final long id;
        final Consumer<Work> action;
        volatile boolean cancelled;

        Work(long id, Consumer<Work> action) {
            this.id = id;
            this.action = action;
        }

        @Override public void run() {
            try {
                if (!cancelled) action.accept(this);
            } finally {
                synchronized (StartupCache.class) { active.remove(this); }
            }
        }
    }

    private static void schedule(long id, Consumer<Work> action) {
        Work job = new Work(id, action);
        if (queue.remainingCapacity() == 0) return;
        active.add(job);
        worker.execute(job);
        if (id != 0 && promoted == id && queue.remove(job)) queue.addFirst(job);
    }

    private static void cancelWhere(LongPredicate remove) {
        active.removeIf(job -> {
            if (!remove.test(job.id)) return false;
            job.cancelled = true;
            queue.remove(job);
            return true;
        });
    }

    private static void retire(Span span) {
        if (span == null) return;
        span.usage.retired = true;
        span.usage.report();
    }

    public static synchronized void cancel(boolean clear) {
        promoted = 0;
        cancelWhere(id -> true);
        if (clear) {
            headers.values().forEach(StartupCache::retire);
            segments.values().forEach(StartupCache::retire);
            headers.clear();
            segments.clear();
        }
    }

    public static synchronized void request(Context context, Object value) {
        if (!(value instanceof Map<?, ?> message)) return;
        if (message.get("clear") instanceof Boolean clear) {
            cancel(clear);
            return;
        }
        if (message.get("keep") instanceof Number keep) {
            promoted = 0;
            cancelWhere(id -> id != keep.longValue() || id == 0);
            return;
        }
        if (message.get("cancel") instanceof Number cancel) {
            cancelWhere(id -> id == cancel.longValue());
            return;
        }
        if (message.get("retain") instanceof List<?> retain) {
            Set<Long> visible = new HashSet<>();
            for (Object item : retain) if (item instanceof Number n) visible.add(n.longValue());
            cancelWhere(id -> id != 0 && !visible.contains(id));
            return;
        }
        if (message.get("promote") instanceof Number next) {
            promoted = next.longValue();
            if (promoted != 0) {
                for (Work job : active) if (job.id == promoted && queue.remove(job)) queue.addFirst(job);
            }
            return;
        }
        if (!(message.get("media") instanceof Map<?, ?> media)
                || !(message.get("userAgent") instanceof String agent)
                || !(media.get("referer") instanceof String referer)
                || !(media.get("video") instanceof String video)) return;
        if (!(media.get("positionMs") instanceof Number position)) return;
        boolean cellularNext = Boolean.TRUE.equals(message.get("cellularNext"));
        Key sound = media.get("audio") instanceof String audio ? new Key(Uri.parse(audio), referer, agent) : null;
        long id = message.get("ticket") instanceof Number n ? n.longValue() : 0;
        ConnectivityManager network = context.getSystemService(ConnectivityManager.class);
        long ms = position.longValue();
        int seconds = media.get("readAheadSeconds") instanceof Number duration ? duration.intValue() : 0;
        if (cellularNext && ms != 0) return;
        if (cellularNext && !media.containsKey("startup")) {
            Key picture = new Key(Uri.parse(video), referer, agent);
            schedule(id, ticket -> fetchCellularStart(network, ticket, picture, sound));
            return;
        }
        if (!(media.get("startup") instanceof Map<?, ?> startup) || !(startup.get("url") instanceof String url)) return;
        StartupVideo plan = StartupVideo.parse(startup, Uri.parse(url));
        if (plan == null) return;
        boolean fixed = plan.fixed();
        Key picture = new Key(fixed ? Uri.parse(video) : plan.url(), referer, agent);
        var track = fixed ? plan.target() : plan.initial();
        int head = track.index().end();
        if (ms < 0 || ms >= track.durationMs() - 6000 || head >= VIDEO_LIMIT) return;
        if (cellularNext) {
            if (head <= CELLULAR_VIDEO_LIMIT) schedule(id, ticket -> fetchCellularStart(network, ticket, picture, sound));
            return;
        }
        Map<?, ?> budget = message.get("budget") instanceof Map<?, ?> limits ? limits : Map.of();
        int videoBytes = limit(budget.get("videoBytes"), VIDEO_LIMIT);
        int audioBytes = limit(budget.get("audioBytes"), 64 * 1024);
        int resumeVideoBytes = budget.isEmpty() ? (fixed ? VIDEO_LIMIT : RESUME_LIMIT) : videoBytes;
        int resumeAudioBytes = budget.isEmpty() ? AUDIO_LIMIT : audioBytes;
        if (head >= videoBytes) return;
        schedule(id, ticket -> {
            int bytes = ms == 0 ? Math.min(videoBytes, prefixBytes(head, track.bitrate(), seconds)) : head;
            Span init = fetch(network, ticket, picture, 0, bytes);
            if (ms > 0 && init != null && !ticket.cancelled) {
                fetchSegment(network, ticket, picture, init, ms, track.representation(picture.uri, plan.mime()),
                        C.TRACK_TYPE_VIDEO, resumeVideoBytes);
            }
        });
        if (sound != null) schedule(id, ticket -> {
            StartupVideo.Index audio = plan.aacIndex();
            boolean seek = ms > 0 && audio != null && audio.end() < resumeAudioBytes;
            Span init = fetch(network, ticket, sound, 0, seek ? audio.end() : audioBytes);
            if (seek) fetchSegment(network, ticket, sound, init, ms, audio.audio(sound.uri), C.TRACK_TYPE_AUDIO, resumeAudioBytes);
        });
    }

    private static int limit(Object value, int maximum) {
        return value instanceof Number n ? (int) Math.max(0, Math.min(maximum, n.longValue())) : maximum;
    }

    private static void fetchCellularStart(ConnectivityManager network, Work ticket, Key picture, Key sound) {
        if (fetch(network, ticket, picture, 0, CELLULAR_VIDEO_LIMIT, true) != null && sound != null) {
            fetch(network, ticket, sound, 0, CELLULAR_AUDIO_LIMIT, true);
        }
    }

    private static void fetchSegment(ConnectivityManager network, Work ticket, Key key, Span init, long ms,
            Representation representation, int type, int limit) {
        if (init == null || ticket.cancelled || init.bytes.length >= limit) return;
        try {
            ChunkIndex index = DashUtil.loadChunkIndex(new ByteArrayDataSource(init.bytes), type, representation);
            if (index == null || index.length == 0) return;
            int chunk = index.getChunkIndex(ms * 1000);
            long start = index.offsets[chunk];
            var range = representation.getIndexUri();
            if (range == null || start < range.start + range.length || start >= init.length) return;
            int count = resumeBytes(index, chunk, ms * 1000, limit - init.bytes.length);
            if (count > 0 && !init.contains(start + count - 1)) fetch(network, ticket, key, start, count);
        } catch (IOException | RuntimeException ignored) {}
    }

    static int prefixBytes(int header, int bitrate, int seconds) {
        if (seconds <= 0) return VIDEO_LIMIT;
        return (int) Math.min(VIDEO_LIMIT, header + ((long) bitrate * seconds + 7) / 8);
    }

    static int resumeBytes(ChunkIndex index, int chunk, long positionUs, int budget) {
        int size = index.sizes[chunk];
        long remainingUs = index.durationsUs[chunk] - (positionUs - index.timesUs[chunk]);
        if (size >= budget) return budget;
        int next = chunk + 1;
        if (remainingUs >= 2_000_000 || next == index.length
                || index.offsets[next] - index.offsets[chunk] != size) return size;
        return size + Math.min(budget - size, Math.min(512 * 1024, index.sizes[next]));
    }

    private static synchronized Span lookup(Key key, long position) {
        var cache = position == 0 ? headers : segments;
        Span hit = cache.get(key);
        if (hit != null && SystemClock.elapsedRealtime() - hit.created >= 60000) {
            retire(cache.remove(key));
            return null;
        }
        return hit != null && hit.contains(position) ? hit : null;
    }

    static boolean hasCellularStart(Uri video, String referer, String agent) {
        Span span = lookup(new Key(video, referer, agent), 0);
        return span != null && span.cellular;
    }

    private static Span fetch(ConnectivityManager network, Work ticket, Key key, long start, int count) {
        return fetch(network, ticket, key, start, count, false);
    }

    private static Span fetch(ConnectivityManager network, Work ticket, Key key, long start, int count,
            boolean cellularNext) {
        if (count <= 0 || ticket.cancelled || network == null
                || !"https".equals(key.uri.getScheme()) || key.uri.getHost() == null || key.uri.getUserInfo() != null) return null;
        Span cached = lookup(key, start);
        if (cached != null && cached.valid == cached.bytes.length && cached.contains(start + count - 1)) return cached;
        Usage usage = new Usage(ticket.id);
        DefaultHttpDataSource source = http(key.agent, key.referer)
                .setConnectTimeoutMs(1500).setReadTimeoutMs(1500).createDataSource();
        try {
            if (cellularNext) {
                var caps = network.getNetworkCapabilities(network.getActiveNetwork());
                if (caps == null || !caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)
                        || network.getRestrictBackgroundStatus() == ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED) return null;
            } else if (network.isActiveNetworkMetered()) return null;
            source.open(new DataSpec.Builder().setUri(key.uri).setPosition(start).setLength(count).build());
            if (source.getResponseCode() != 206) return null;
            String range = source.getResponseHeaders().entrySet().stream()
                    .filter(e -> "Content-Range".equalsIgnoreCase(e.getKey()))
                    .flatMap(e -> e.getValue().stream()).findFirst().orElse(null);
            if (range == null) return null;
            long total = HttpUtil.getDocumentSize(range);
            if (total <= start) return null;
            int size = (int) Math.min(count, total - start);
            if (!range.equals("bytes " + start + "-" + (start + size - 1) + "/" + total)) return null;
            byte[] bytes = new byte[size];
            int offset = 0;
            int nextPrefix = 64 * 1024;
            while (offset < bytes.length) {
                if (ticket.cancelled) return null;
                int n = source.read(bytes, offset, bytes.length - offset);
                if (n <= 0) return null;
                offset += n;
                usage.downloaded = offset;
                if (start == 0 && !cellularNext && offset < size && offset >= nextPrefix) {
                    nextPrefix = offset + 192 * 1024;
                    store(ticket, key, new Span(start, bytes, offset, total, SystemClock.elapsedRealtime(), false, usage));
                }
            }
            return store(ticket, key, new Span(start, bytes, size, total, SystemClock.elapsedRealtime(), cellularNext, usage));
        } catch (IOException | RuntimeException ignored) {
            return null;
        } finally {
            synchronized (StartupCache.class) {
                Span current = (start == 0 ? headers : segments).get(key);
                usage.finished = true;
                usage.retired = current == null || current.usage != usage;
                usage.report();
            }
            try { source.close(); } catch (IOException ignored) {}
        }
    }

    private static synchronized Span store(Work ticket, Key key, Span span) {
        if (ticket.cancelled) return null;
        var cache = span.start == 0 ? headers : segments;
        var previous = cache.get(key);
        if (previous != null && previous.start == span.start && previous.valid > span.valid
                && previous.length == span.length && span.created - previous.created < 60000) return span;
        if (previous != null && previous.usage != span.usage) retire(previous);
        cache.remove(key);
        cache.put(key, span);
        int totalBytes = 0;
        for (Span entry : cache.values()) totalBytes += entry.bytes.length;
        int capacity = cache == headers ? 8 * 1024 * 1024 : 2 * (RESUME_LIMIT + AUDIO_LIMIT);
        while (cache.size() > 48 || totalBytes > capacity) {
            Span victim = cache.remove(cache.keySet().iterator().next());
            totalBytes -= victim.bytes.length;
            retire(victim);
        }
        return span;
    }

    private static DefaultHttpDataSource.Factory http(String agent, String referer) {
        return new DefaultHttpDataSource.Factory().setUserAgent(agent)
                .setConnectTimeoutMs(10000).setReadTimeoutMs(15000)
                .setDefaultRequestProperties(referer.isEmpty() ? Map.of() : Map.of("Referer", referer));
    }

    static DataSource.Factory playback(String agent, String referer, boolean startup, StartupRoutes routes) {
        var http = http(agent, referer);
        if (!startup) return http;
        http.setConnectTimeoutMs(2500).setReadTimeoutMs(4500);
        return () -> new Reader(http, agent, referer, routes);
    }

    private static final class Reader implements DataSource {
        private final DataSource.Factory factory;
        private final String agent;
        private final String referer;
        private final StartupRoutes routes;
        private final List<TransferListener> listeners = new ArrayList<>();
        private Span span;
        private DataSpec request;
        private int consumed;
        private int available;
        private StartupRoutes.Connection upstream;

        Reader(DataSource.Factory factory, String agent, String referer, StartupRoutes routes) {
            this.factory = factory;
            this.agent = agent;
            this.referer = referer;
            this.routes = routes;
        }

        @Override public void addTransferListener(TransferListener listener) {
            listeners.add(listener);
        }

        private long connect(DataSpec spec) throws IOException {
            upstream = routes.open(factory, listeners, spec, span == null ? C.LENGTH_UNSET : span.length);
            return upstream.length;
        }

        @Override public long open(DataSpec spec) throws IOException {
            request = spec;
            Key key = new Key(spec.uri, referer, agent);
            Span hit;
            if (spec.httpMethod != DataSpec.HTTP_METHOD_GET) return connect(spec);
            synchronized (StartupCache.class) {
                hit = lookup(key, spec.position);
                if (hit == null && spec.position != 0) {
                    hit = lookup(key, 0);
                    if (hit != null && !hit.contains(spec.position)) hit = null;
                }
                if (hit != null) hit.usage.readers++;
            }
            if (hit == null) return connect(spec);
            span = hit;
            long length = spec.length == C.LENGTH_UNSET ? hit.length - spec.position : spec.length;
            available = (int) Math.min(length, hit.valid - (spec.position - hit.start));
            consumed = 0;
            android.util.Log.d("GiliGiliMedia", "startup cache bytes=" + available);
            return length;
        }

        @Override public int read(byte[] data, int offset, int length) throws IOException {
            if (length == 0) return 0;
            if (upstream != null) return upstream.read(data, offset, length);
            if (consumed == available && span.valid < span.bytes.length) {
                Span newer = lookup(new Key(request.uri, referer, agent), span.start);
                if (newer != null && newer.usage == span.usage && newer.valid > span.valid) {
                    span = newer;
                    long requested = request.length == C.LENGTH_UNSET ? span.length - request.position : request.length;
                    available = (int) Math.min(requested, span.valid - (request.position - span.start));
                }
            }
            if (consumed < available) {
                int n = Math.min(length, available - consumed);
                System.arraycopy(span.bytes, (int) (request.position - span.start) + consumed, data, offset, n);
                consumed += n;
                return n;
            }
            if (request.length == consumed || request.position + consumed == span.length) return C.RESULT_END_OF_INPUT;
            connect(request.subrange(consumed));
            return upstream.read(data, offset, length);
        }

        @Override public Uri getUri() {
            return upstream != null ? upstream.source.getUri() : request == null ? null : request.uri;
        }

        @Override public Map<String, List<String>> getResponseHeaders() {
            return upstream != null ? upstream.source.getResponseHeaders() : Map.of();
        }

        @Override public void close() throws IOException {
            if (span != null) {
                int first = (int) (request.position - span.start);
                synchronized (StartupCache.class) {
                    span.usage.consumed.set(first, first + consumed);
                    span.usage.readers--;
                    span.usage.report();
                }
                android.util.Log.i("GiliGiliMedia", "preload ticket=" + span.usage.id + " served=" + consumed);
            }
            request = null;
            span = null;
            if (upstream != null) {
                var previous = upstream;
                upstream = null;
                previous.source.close();
            }
        }
    }
}
