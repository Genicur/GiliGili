package io.github.giligili.island;

import android.app.PendingIntent;
import android.content.Context;
import android.graphics.drawable.Icon;
import android.os.Bundle;

public interface IslandAdapter {
    sealed interface Content permits Playback, Transfer {}
    record Playback(String title, String artist, String publicUrl, boolean playing) implements Content {}
    record Transfer(int percent, int remaining) implements Content {
        public String summary() { return percent + "% · 剩余 " + remaining + " 项"; }
    }
    record Controls(Icon icon, PendingIntent open, boolean updating) {}

    boolean available(Context context);
    Bundle extras(Content content, Controls controls);
    default boolean finish(Bundle extras) { return false; }
}
