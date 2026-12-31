package io.github.giligili;

import android.content.Context;
import android.net.Uri;
import android.os.SystemClock;
import androidx.media3.common.C;
import androidx.media3.common.Format;
import androidx.media3.common.MimeTypes;
import androidx.media3.datasource.DataSource;
import androidx.media3.exoplayer.dash.DashMediaSource;
import androidx.media3.exoplayer.dash.manifest.AdaptationSet;
import androidx.media3.exoplayer.dash.manifest.BaseUrl;
import androidx.media3.exoplayer.dash.manifest.DashManifest;
import androidx.media3.exoplayer.dash.manifest.Period;
import androidx.media3.exoplayer.dash.manifest.RangedUri;
import androidx.media3.exoplayer.dash.manifest.Representation;
import androidx.media3.exoplayer.dash.manifest.SegmentBase;
import androidx.media3.exoplayer.source.MediaSource;
import androidx.media3.exoplayer.source.chunk.MediaChunk;
import androidx.media3.exoplayer.source.chunk.MediaChunkIterator;
import androidx.media3.exoplayer.trackselection.BaseTrackSelection;
import androidx.media3.exoplayer.trackselection.DefaultTrackSelector;
import androidx.media3.exoplayer.trackselection.ExoTrackSelection;
import androidx.media3.exoplayer.trackselection.FixedTrackSelection;
import androidx.media3.exoplayer.upstream.BandwidthMeter;
import java.util.List;
import java.util.Map;

record StartupVideo(Uri url, String mime, Track initial, Track target, Index aacIndex, Map<?, ?> routes) {
    record Index(int start, int length) {
        static Index parse(Object value) {
            if (!(value instanceof Map<?, ?> map) || !(map.get("start") instanceof Number offset)
                    || !(map.get("length") instanceof Number size)) return null;
            long start = offset.longValue();
            long length = size.longValue();
            if (start <= 0 || length <= 0 || start > 1048576 - length) return null;
            return new Index((int) start, (int) length);
        }

        int end() { return start + length; }

        Representation representation(Uri uri, Format format) {
            var index = new SegmentBase.SingleSegmentBase(new RangedUri(null, 0, start), 1, 0, start, length);
            return Representation.newInstance(0, format, List.of(new BaseUrl(uri.toString())), index);
        }

        Representation audio(Uri uri) {
            return representation(uri, new Format.Builder().setId("audio").setContainerMimeType(MimeTypes.AUDIO_MP4)
                    .setSampleMimeType(MimeTypes.AUDIO_AAC).setCodecs("mp4a.40.2").build());
        }
    }

    record Track(int width, int height, int bitrate, Index index, long durationMs) {
        static Track parse(Object value, Object bitrate) {
            Index index = Index.parse(value);
            if (!(value instanceof Map<?, ?> map) || !(bitrate instanceof Number bps)
                    || !(map.get("width") instanceof Number w) || !(map.get("height") instanceof Number h)
                    || index == null || !(map.get("durationMs") instanceof Number duration)) return null;
            if (w.intValue() <= 0 || h.intValue() <= 0 || bps.intValue() <= 0
                    || duration.longValue() <= 0 || duration.longValue() > Long.MAX_VALUE / 1000) return null;
            return new Track(w.intValue(), h.intValue(), bps.intValue(), index, duration.longValue());
        }

        Representation representation(Uri uri, String mime) {
            Format format = new Format.Builder().setId(height).setContainerMimeType(MimeTypes.VIDEO_MP4)
                    .setSampleMimeType(mime).setWidth(width).setHeight(height).setAverageBitrate(bitrate).build();
            return index.representation(uri, format);
        }
    }

    static StartupVideo parse(Map<?, ?> map, Uri url) {
        String mime = switch (String.valueOf(map.get("codec"))) {
            case "Av1" -> MimeTypes.VIDEO_AV1;
            case "Hevc" -> MimeTypes.VIDEO_H265;
            case "Avc" -> MimeTypes.VIDEO_H264;
            default -> null;
        };
        Track target = Track.parse(map.get("target"), map.get("targetBps"));
        if (mime == null || !"https".equals(url.getScheme()) || target == null) return null;
        Track initial = null;
        if (map.containsKey("initial") || map.containsKey("initialBps")) {
            initial = Track.parse(map.get("initial"), map.get("initialBps"));
            if (initial == null || initial.bitrate >= target.bitrate || initial.durationMs != target.durationMs) return null;
        }
        return new StartupVideo(url, mime, initial, target, Index.parse(map.get("aacIndex")),
                map.get("routes") instanceof Map<?, ?> routes ? routes : Map.of());
    }

    boolean requiresDash(long positionMs) {
        return initial != null || positionMs > 0;
    }

    boolean fixed() {
        return initial == null || (MimeTypes.VIDEO_AV1.equals(mime) && VideoCodecs.kind("c2.qti.av1.decoder") != null);
    }

    MediaSource source(DataSource.Factory http, Uri video, Uri audio) {
        var full = target.representation(video, mime);
        var videos = new AdaptationSet(0, C.TRACK_TYPE_VIDEO,
                fixed() ? List.of(full) : List.of(initial.representation(url, mime), full),
                List.of(), List.of(), List.of());
        List<AdaptationSet> sets = audio == null ? List.of(videos) : List.of(videos,
                new AdaptationSet(1, C.TRACK_TYPE_AUDIO, List.of(aacIndex.audio(audio)), List.of(), List.of(), List.of()));
        var manifest = new DashManifest(C.TIME_UNSET, target.durationMs, 0, false,
                C.TIME_UNSET, C.TIME_UNSET, C.TIME_UNSET, C.TIME_UNSET, null, null, null, null,
                List.of(new Period("vod", 0, sets)));
        return new DashMediaSource.Factory(http).createMediaSource(manifest);
    }

    static DefaultTrackSelector selector(Context context) {
        var selector = new DefaultTrackSelector(context, (definitions, meter, id, timeline) -> {
            var tracks = new ExoTrackSelection[definitions.length];
            for (int i = 0; i < definitions.length; i++) {
                var definition = definitions[i];
                if (definition == null) continue;
                if (definition.group.type == C.TRACK_TYPE_VIDEO && definition.group.length == 2) {
                    tracks[i] = definition.tracks.length == 2 ? new Selection(definition, meter)
                            : new FixedTrackSelection(definition.group, 1);
                } else {
                    tracks[i] = new FixedTrackSelection(definition.group, definition.tracks[0]);
                }
            }
            return tracks;
        });
        selector.setParameters(selector.buildUponParameters()
                .setViewportSize(Integer.MAX_VALUE, Integer.MAX_VALUE, false)
                .setAllowVideoNonSeamlessAdaptiveness(false));
        return selector;
    }

    private static final long UPGRADE_BUFFER_US = 2_000_000;

    static boolean enoughBuffer(long bufferedUs, float speed, long elapsedMs, long bytes, int targetBps) {
        double playoutUs = bufferedUs / (double) speed;
        if (playoutUs >= UPGRADE_BUFFER_US) return true;
        if (playoutUs < 1_100_000 || elapsedMs <= 0 || elapsedMs * 3000.0 > playoutUs) return false;
        return bytes * 8000.0 / elapsedMs >= targetBps * speed;
    }

    static boolean fitsEarlyUpgrade(long bufferedUs, float speed, long bytes, long estimatedBps, long overheadUs) {
        double playoutUs = bufferedUs / (double) speed;
        if (playoutUs >= UPGRADE_BUFFER_US) return true;
        if (bytes <= 0 || estimatedBps <= 0) return false;
        return overheadUs + bytes * 8_000_000.0 / estimatedBps <= playoutUs * 2 / 3;
    }

    private static final class Selection extends BaseTrackSelection {
        private static final int TARGET = 0;
        private static final int INITIAL = 1;
        private final BandwidthMeter meter;
        private int selected = INITIAL;
        private boolean upgraded;
        private float speed = 1;
        private long startedMs = C.TIME_UNSET;

        Selection(ExoTrackSelection.Definition definition, BandwidthMeter meter) {
            super(definition.group, definition.tracks, definition.type);
            this.meter = meter;
        }

        @Override public boolean excludeTrack(int index, long durationMs) {
            if (index != INITIAL || upgraded || !super.excludeTrack(index, durationMs)) return false;
            upgraded = true;
            selected = TARGET;
            return true;
        }

        @Override public void onPlaybackSpeed(float speed) { this.speed = speed; }
        @Override public int getSelectedIndex() { return selected; }
        @Override public int getSelectionReason() { return C.SELECTION_REASON_ADAPTIVE; }
        @Override public Object getSelectionData() { return null; }

        @Override public void updateSelectedTrack(long position, long buffered, long available,
                List<? extends MediaChunk> queue, MediaChunkIterator[] next) {
            if (upgraded) return;
            if (queue.isEmpty()) {
                if (startedMs == C.TIME_UNSET) startedMs = SystemClock.elapsedRealtime();
                selected = INITIAL;
                return;
            }
            MediaChunk tail = queue.get(queue.size() - 1);
            long elapsedMs = SystemClock.elapsedRealtime() - startedMs;
            if (!enoughBuffer(buffered, speed, elapsedMs, tail.bytesLoaded(), getFormat(TARGET).bitrate)) {
                selected = INITIAL;
                return;
            }
            selected = TARGET;
            if (!next[TARGET].next()) return;
            long delta = next[TARGET].getChunkStartTimeUs() - tail.endTimeUs;
            long overheadUs = Math.max(elapsedMs * 1000, meter.getTimeToFirstByteEstimateUs());
            if (Math.abs(delta) <= 1000 && fitsEarlyUpgrade(buffered, speed,
                    next[TARGET].getDataSpec().length, meter.getBitrateEstimate(), overheadUs)) {
                upgraded = true;
            } else {
                selected = INITIAL;
            }
        }
    }
}
