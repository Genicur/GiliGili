package io.github.giligili;

import android.content.Context;
import android.net.ConnectivityManager;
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
import java.io.IOException;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;

@UnstableApi
public final class StartupCache {
    private record Key(Uri uri, String referer, String agent) {}
    private static final int VIDEO_LIMIT = 512 * 1024;
    private record Span(long start, byte[] bytes, long length, long created) {
        boolean contains(long position) {
            return position >= start && position - start < bytes.length;
        }
    }
    private static final LinkedHashMap<Key, Span> headers = new LinkedHashMap<>();
    private static final LinkedHashMap<Key, Span> segments = new LinkedHashMap<>();
    private static final ThreadPoolExecutor worker = new ThreadPoolExecutor(
            0, 1, 5, TimeUnit.SECONDS, new ArrayBlockingQueue<>(2),
            job -> new Thread(job, "giligili-startup"), new ThreadPoolExecutor.DiscardPolicy());
    private static volatile long generation;

    private StartupCache() {}

    public static synchronized void cancel(boolean clear) {
        generation++;
        worker.getQueue().clear();
        if (clear) {
            headers.clear();
            segments.clear();
        }
    }

    public static void request(Context context, Object value) {
        if (!(value instanceof Map<?, ?> message)) return;
        if (message.get("clear") instanceof Boolean clear) {
            cancel(clear);
            return;
        }
        if (!(message.get("media") instanceof Map<?, ?> media)
                || !(message.get("userAgent") instanceof String agent)
                || !(media.get("referer") instanceof String referer)
                || !(media.get("video") instanceof String video)) return;
        if (!(media.get("positionMs") instanceof Number position)
                || !(media.get("startup") instanceof Map<?, ?> startup)
                || !(startup.get("url") instanceof String url)) return;
        StartupVideo plan = StartupVideo.parse(startup, Uri.parse(url));
        if (plan == null) return;
        boolean fixed = plan.fixed();
        Key picture = new Key(fixed ? Uri.parse(video) : plan.url(), referer, agent);
        Key sound = media.get("audio") instanceof String audio ? new Key(Uri.parse(audio), referer, agent) : null;
        long ticket = generation;
        ConnectivityManager network = context.getSystemService(ConnectivityManager.class);
        worker.execute(() -> {
            var track = fixed ? plan.target() : plan.initial();
            long ms = position.longValue();
            int head = track.start() + track.length();
            if (ms < 0 || ms >= track.durationMs() - 6000 || head >= VIDEO_LIMIT) return;
            Span init = fetch(network, ticket, picture, 0, ms == 0 ? VIDEO_LIMIT : head);
            if (sound != null) fetch(network, ticket, sound, 0, 64 * 1024);
            if (init == null || ms == 0 || generation != ticket || init.bytes.length >= VIDEO_LIMIT) return;
            try {
                var index = DashUtil.loadChunkIndex(new ByteArrayDataSource(init.bytes), C.TRACK_TYPE_VIDEO,
                        track.representation(picture.uri, plan.mime()));
                if (index == null || index.length == 0) return;
                int chunk = index.getChunkIndex(ms * 1000);
                long start = index.offsets[chunk];
                if (start < head || start >= init.length) return;
                int count = Math.min(VIDEO_LIMIT - init.bytes.length, index.sizes[chunk]);
                if (count > 0) fetch(network, ticket, picture, start, count);
            } catch (IOException | RuntimeException ignored) {}
        });
    }

    private static synchronized Span lookup(Key key, long position) {
        var cache = position == 0 ? headers : segments;
        Span hit = cache.get(key);
        if (hit != null && SystemClock.elapsedRealtime() - hit.created >= 60000) {
            cache.remove(key);
            return null;
        }
        return hit != null && hit.contains(position) ? hit : null;
    }

    private static Span fetch(ConnectivityManager network, long ticket, Key key, long start, int count) {
        if (generation != ticket || network == null
                || !"https".equals(key.uri.getScheme()) || key.uri.getHost() == null || key.uri.getUserInfo() != null) return null;
        Span cached = lookup(key, start);
        if (cached != null) return cached;
        DefaultHttpDataSource source = http(key.agent, key.referer)
                .setConnectTimeoutMs(1500).setReadTimeoutMs(1500).createDataSource();
        try {
            if (network.isActiveNetworkMetered()) return null;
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
            while (offset < bytes.length) {
                if (generation != ticket) return null;
                int n = source.read(bytes, offset, bytes.length - offset);
                if (n <= 0) return null;
                offset += n;
            }
            synchronized (StartupCache.class) {
                if (generation != ticket) return null;
                var cache = start == 0 ? headers : segments;
                Span span = new Span(start, bytes, total, SystemClock.elapsedRealtime());
                cache.put(key, span);
                if (cache.size() > (start == 0 ? 4 : 2)) cache.remove(cache.keySet().iterator().next());
                return span;
            }
        } catch (IOException | RuntimeException ignored) {
            return null;
        } finally {
            try { source.close(); } catch (IOException ignored) {}
        }
    }

    private static DefaultHttpDataSource.Factory http(String agent, String referer) {
        return new DefaultHttpDataSource.Factory().setUserAgent(agent)
                .setConnectTimeoutMs(10000).setReadTimeoutMs(15000)
                .setDefaultRequestProperties(referer.isEmpty() ? Map.of() : Map.of("Referer", referer));
    }

    static DataSource.Factory playback(String agent, String referer, boolean startup) {
        var http = http(agent, referer);
        if (!startup) return http;
        return () -> new Reader(http.createDataSource(), agent, referer);
    }

    private static final class Reader implements DataSource {
        private final DataSource upstream;
        private final String agent;
        private final String referer;
        private Span span;
        private DataSpec request;
        private int consumed;
        private int available;
        private boolean opened;

        Reader(DataSource upstream, String agent, String referer) {
            this.upstream = upstream;
            this.agent = agent;
            this.referer = referer;
        }

        @Override public void addTransferListener(TransferListener listener) {
            upstream.addTransferListener(listener);
        }

        @Override public long open(DataSpec spec) throws IOException {
            Key key = new Key(spec.uri, referer, agent);
            Span hit = lookup(key, 0);
            if (hit == null || !hit.contains(spec.position)) hit = lookup(key, spec.position);
            if (hit == null || spec.httpMethod != DataSpec.HTTP_METHOD_GET) {
                opened = true;
                return upstream.open(spec);
            }
            span = hit;
            request = spec;
            long length = spec.length == C.LENGTH_UNSET ? hit.length - spec.position : spec.length;
            available = (int) Math.min(length, hit.bytes.length - (spec.position - hit.start));
            consumed = 0;
            android.util.Log.d("GiliGiliMedia", "startup cache bytes=" + available);
            return length;
        }

        @Override public int read(byte[] data, int offset, int length) throws IOException {
            if (length == 0) return 0;
            if (opened) return upstream.read(data, offset, length);
            if (consumed < available) {
                int n = Math.min(length, available - consumed);
                System.arraycopy(span.bytes, (int) (request.position - span.start) + consumed, data, offset, n);
                consumed += n;
                return n;
            }
            if (request.length == consumed || request.position + consumed == span.length) return C.RESULT_END_OF_INPUT;
            opened = true;
            upstream.open(request.subrange(consumed));
            return upstream.read(data, offset, length);
        }

        @Override public Uri getUri() {
            return opened ? upstream.getUri() : request == null ? null : request.uri;
        }

        @Override public Map<String, List<String>> getResponseHeaders() {
            return opened ? upstream.getResponseHeaders() : Map.of();
        }

        @Override public void close() throws IOException {
            request = null;
            span = null;
            if (opened) {
                opened = false;
                upstream.close();
            }
        }
    }
}
