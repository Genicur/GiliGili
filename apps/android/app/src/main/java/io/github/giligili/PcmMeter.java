package io.github.giligili;

import android.content.Context;
import androidx.media3.common.C;
import androidx.media3.common.util.UnstableApi;
import androidx.media3.exoplayer.DefaultRenderersFactory;
import androidx.media3.exoplayer.audio.AudioSink;
import androidx.media3.exoplayer.audio.ForwardingAudioSink;
import java.nio.ByteBuffer;

@UnstableApi
final class PcmMeter {
    volatile boolean enabled;
    private double energy;
    private int samples;

    DefaultRenderersFactory renderers(Context context) {
        return new DefaultRenderersFactory(context) {
            @Override protected AudioSink buildAudioSink(Context context, boolean floating, boolean speed) {
                AudioSink output = super.buildAudioSink(context, floating, speed);
                if (output == null) return null;
                return new ForwardingAudioSink(output) {
                    private int encoding;

                    @Override public void configure(AudioSinkConfig config) throws ConfigurationException {
                        super.configure(config);
                        encoding = config.format.pcmEncoding;
                    }

                    @Override public boolean handleBuffer(ByteBuffer buffer, long time, int count)
                            throws InitializationException, WriteException {
                        int start = buffer.position();
                        boolean handled = super.handleBuffer(buffer, time, count);
                        if (enabled) measure(buffer, start, encoding);
                        return handled;
                    }
                };
            }
        };
    }

    private void measure(ByteBuffer data, int start, int encoding) {
        int stride = encoding == C.ENCODING_PCM_16BIT ? 2 : encoding == C.ENCODING_PCM_FLOAT ? 4 : 0;
        if (stride == 0) return;
        int count = (data.position() - start) / stride;
        if (count == 0) return;
        double sum = 0;
        for (int i = 0, offset = start; i < count; i++, offset += stride) {
            double sample = stride == 2 ? data.getShort(offset) / 32768.0 : data.getFloat(offset);
            sum += sample * sample;
        }
        synchronized (this) {
            if (enabled && Double.isFinite(sum)) {
                energy += sum;
                samples += count;
            }
        }
    }

    synchronized double read() {
        double rms = samples == 0 ? 0 : Math.sqrt(energy / samples);
        energy = 0;
        samples = 0;
        return rms;
    }

    synchronized void stop() {
        enabled = false;
        read();
    }
}
