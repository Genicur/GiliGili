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
import java.util.List;
import java.util.Map;

record StartupVideo(Uri url, String mime, Track initial, Track target) {
    record Track(int width, int height, int bitrate, int start, int length, long durationMs) {
        static Track parse(Object value, Object bitrate) {
            if (!(value instanceof Map<?, ?> map) || !(bitrate instanceof Number bps)
                    || !(map.get("width") instanceof Number w) || !(map.get("height") instanceof Number h)
                    || !(map.get("start") instanceof Number offset) || !(map.get("length") instanceof Number size)
                    || !(map.get("durationMs") instanceof Number duration)) return null;
            if (w.intValue() <= 0 || h.intValue() <= 0 || bps.intValue() <= 0 || offset.intValue() <= 0
                    || size.intValue() <= 0 || (long) offset.intValue() + size.intValue() > 1048576
                    || duration.longValue() <= 0 || duration.longValue() > Long.MAX_VALUE / 1000) return null;
            return new Track(w.intValue(), h.intValue(), bps.intValue(), offset.intValue(), size.intValue(), duration.longValue());
        }

        Representation representation(Uri uri, String mime) {
            Format format = new Format.Builder().setId(height).setContainerMimeType(MimeTypes.VIDEO_MP4)
                    .setSampleMimeType(mime).setWidth(width).setHeight(height).setAverageBitrate(bitrate).build();
            var index = new SegmentBase.SingleSegmentBase(new RangedUri(null, 0, start), 1, 0, start, length);
            return Representation.newInstance(0, format, List.of(new BaseUrl(uri.toString())), index);
        }
    }

    static StartupVideo parse(Map<?, ?> map, Uri url) {
        String mime = switch (String.valueOf(map.get("codec"))) {
            case "Av1" -> MimeTypes.VIDEO_AV1;
            case "Hevc" -> MimeTypes.VIDEO_H265;
            case "Avc" -> MimeTypes.VIDEO_H264;
            default -> null;
        };
        Track initial = Track.parse(map.get("initial"), map.get("initialBps"));
        Track target = Track.parse(map.get("target"), map.get("targetBps"));
        if (mime == null || !"https".equals(url.getScheme()) || initial == null || target == null
                || initial.bitrate >= target.bitrate || initial.durationMs != target.durationMs) return null;
        return new StartupVideo(url, mime, initial, target);
    }

    boolean fixed() {
        return MimeTypes.VIDEO_AV1.equals(mime) && VideoCodecs.kind("c2.qti.av1.decoder") != null;
    }

    MediaSource source(DataSource.Factory http, Uri video) {
        var full = target.representation(video, mime);
        var videos = new AdaptationSet(0, C.TRACK_TYPE_VIDEO,
                fixed() ? List.of(full) : List.of(initial.representation(url, mime), full),
                List.of(), List.of(), List.of());
        var manifest = new DashManifest(C.TIME_UNSET, target.durationMs, 0, false,
                C.TIME_UNSET, C.TIME_UNSET, C.TIME_UNSET, C.TIME_UNSET, null, null, null, null,
                List.of(new Period("vod", 0, List.of(videos))));
        return new DashMediaSource.Factory(http).createMediaSource(manifest);
    }

    static DefaultTrackSelector selector(Context context) {
        var selector = new DefaultTrackSelector(context, (definitions, meter, id, timeline) -> {
            var tracks = new ExoTrackSelection[definitions.length];
            for (int i = 0; i < definitions.length; i++) {
                var definition = definitions[i];
                if (definition == null) continue;
                if (definition.group.type == C.TRACK_TYPE_VIDEO && definition.group.length == 2) {
                    tracks[i] = definition.tracks.length == 2 ? new Selection(definition)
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

    static boolean enoughBuffer(long bufferedUs, float speed, long elapsedMs, long bytes, int targetBps) {
        double playoutUs = bufferedUs / (double) speed;
        if (playoutUs >= 2_000_000) return true;
        if (playoutUs < 1_100_000 || elapsedMs <= 0 || elapsedMs * 3000.0 > playoutUs) return false;
        return bytes * 8000.0 / elapsedMs >= targetBps * speed;
    }

    private static final class Selection extends BaseTrackSelection {
        private static final int TARGET = 0;
        private static final int INITIAL = 1;
        private int selected = INITIAL;
        private boolean upgraded;
        private float speed = 1;
        private long startedMs = C.TIME_UNSET;

        Selection(ExoTrackSelection.Definition definition) {
            super(definition.group, definition.tracks, definition.type);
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
            if (Math.abs(delta) <= 1000) upgraded = true;
            else selected = INITIAL;
        }
    }
}
