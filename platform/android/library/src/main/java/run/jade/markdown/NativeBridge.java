package run.jade.markdown;

import android.graphics.Bitmap;

/** RenderWorker is the sole caller. A View owns one render thread and one native session. */
final class NativeBridge {
    static { System.loadLibrary("jade_markdown_android"); }
    private NativeBridge() {}

    static native void open(byte[] content, byte[] root);
    static native int paint(Bitmap bitmap, float density, float textScale, float delta,
                            boolean dark, boolean toolbar, long drag, boolean dragStart,
                            float dragX, float dragY, float[] selection, int pressedCopy, float[] copyTargets,
                            int[] scrollDelta);
    static native String codeCopy(int block);
    static native String hit(float x, float y, boolean longPress);
    static native boolean setSelection(boolean all);
    static native String selectedText();
    static native String setFonts(int[] metadata, byte[][] values, byte[] locale, byte[][] languages);
    static native String accessibilitySnapshot();
    static native String accessibilityReveal(long block, long part, long fragment, boolean forward);
    static native int accessibilitySetSelection(long block, long part, long fragment, int start, int end);
    static native String accessibilityActivate(long block, long part, int action);
    static native void suspend();
    static native void close();
}
