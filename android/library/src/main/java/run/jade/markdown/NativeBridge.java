package run.jade.markdown;

import android.graphics.Bitmap;

/** RenderWorker is the sole caller. A View owns one render thread and one native session. */
final class NativeBridge {
    static { System.loadLibrary("jade_markdown_android"); }
    private NativeBridge() {}

    static native void open(byte[] content, byte[] root);
    static native int paint(Bitmap bitmap, float density, float textScale, float delta,
                            boolean dark, boolean toolbar);
    static native String hit(float x, float y, boolean longPress);
    static native void suspend();
    static native void close();
}
