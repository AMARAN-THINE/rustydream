package org.rustydream.app;

import android.view.Surface;
import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

/** The Rust side (src/lib.rs). */
final class Native {
    static { System.loadLibrary("ss13_android"); }

    static native void start(byte[] args);
    static native void send(byte[] message);
    static native byte[] poll();
    static native byte[] file(byte[] what);
    static native void surface(Surface s);

    static void say(String... m) { send(pack(m)); }

    static byte[] pack(String... list) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        for (String s : list) {
            byte[] b = s.getBytes(StandardCharsets.UTF_8);
            out.write(b.length >>> 24); out.write(b.length >>> 16); out.write(b.length >>> 8); out.write(b.length);
            out.write(b, 0, b.length);
        }
        return out.toByteArray();
    }

    static List<String> unpack(byte[] b) {
        List<String> out = new ArrayList<>();
        ByteBuffer in = ByteBuffer.wrap(b);
        while (in.remaining() >= 4) {
            byte[] s = new byte[Math.min(in.getInt(), in.remaining())];
            in.get(s);
            out.add(new String(s, StandardCharsets.UTF_8));
        }
        return out;
    }
}
