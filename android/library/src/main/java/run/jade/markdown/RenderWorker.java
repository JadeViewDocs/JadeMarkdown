package run.jade.markdown;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.view.SurfaceHolder;
import java.nio.charset.StandardCharsets;

/** A bounded producer: one frame in flight; no worker loop, periodic timer or idle indexing. */
final class RenderWorker {
    static final class Source {
        final String text;
        final String root;

        Source(String text, String root) {
            this.text = text;
            this.root = root;
        }
    }

    static final class Frame {
        final Source source;
        final int width, height;
        final float density, textScale, delta;
        final boolean dark, toolbar;
        final long epoch;

        Frame(Source source, int width, int height, float density, float textScale, float delta,
              boolean dark, boolean toolbar, long epoch) {
            this.source = source;
            this.width = width;
            this.height = height;
            this.density = density;
            this.textScale = textScale;
            this.delta = delta;
            this.dark = dark;
            this.toolbar = toolbar;
            this.epoch = epoch;
        }
    }

    interface Client {
        void frameFinished(RenderWorker worker, long epoch, int directions, String failure);
        void hitFinished(RenderWorker worker, long epoch, String action, String failure);
    }

    private final HandlerThread thread = new HandlerThread("JadeMarkdown");
    private final Handler worker;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Client client;
    private final SurfaceHolder holder;
    private volatile long epoch;
    private volatile int bitmapBytes;
    private volatile long paints;
    // Fields below belong exclusively to the HandlerThread.
    private Bitmap bitmap;
    private Source opened;

    RenderWorker(Client client, SurfaceHolder holder) {
        this.client = client;
        this.holder = holder;
        thread.start();
        worker = new Handler(thread.getLooper());
    }

    long paints() { return paints; }
    int bitmapBytes() { return bitmapBytes; }
    void invalidate(long nextEpoch) { epoch = nextEpoch; }

    void postFrame(Frame request) {
        worker.post(() -> {
            int directions = -1;
            String error = null;
            try {
                directions = render(request);
            } catch (RuntimeException | LinkageError | OutOfMemoryError ex) {
                releaseBitmap();
                error = ex.toString();
            }
            final int result = directions;
            final String failure = error;
            main.post(() -> client.frameFinished(this, request.epoch, result, failure));
        });
    }

    private int render(Frame r) {
        if (r.epoch != epoch) return -1;
        if (r.width <= 0 || r.height <= 0 || r.width > 8192 || r.height > 8192
                || (long) r.width * r.height > 16L * 1024 * 1024) {
            throw new IllegalArgumentException("Viewport exceeds 16 megapixels");
        }
        if (opened != r.source) {
            // Drop the old native document before allocating a second input buffer.
            if (opened != null) NativeBridge.close();
            opened = null;
            byte[] source = r.source.text.getBytes(StandardCharsets.UTF_8);
            byte[] root = r.source.root == null ? null : r.source.root.getBytes(StandardCharsets.UTF_8);
            if (r.epoch != epoch) return -1;
            NativeBridge.open(source, root);
            opened = r.source;
        }
        if (r.epoch != epoch) return -1;
        if (bitmap == null || bitmap.getWidth() != r.width || bitmap.getHeight() != r.height) {
            releaseBitmap();
            bitmap = Bitmap.createBitmap(r.width, r.height, Bitmap.Config.ARGB_8888);
            bitmap.setDensity(Bitmap.DENSITY_NONE);
            bitmapBytes = bitmap.getAllocationByteCount();
        }
        paints++;
        int directions = NativeBridge.paint(bitmap, r.density, r.textScale, r.delta, r.dark, r.toolbar);
        if (r.epoch != epoch) return -1;
        // lockCanvas serializes the blit with surface replacement. Never hold this lock
        // while parsing, shaping text, allocating the bitmap or waiting for another thread.
        Canvas screen = holder.lockCanvas();
        if (screen == null) return -1;
        try {
            if (r.epoch != epoch || screen.getWidth() != r.width || screen.getHeight() != r.height) {
                return -1;
            }
            screen.drawBitmap(bitmap, 0, 0, null);
        } finally {
            holder.unlockCanvasAndPost(screen);
        }
        return directions;
    }

    void postHit(long id, float x, float y, boolean longPress) {
        worker.post(() -> {
            String action = null, failure = null;
            try {
                if (epoch == id) action = NativeBridge.hit(x, y, longPress);
            } catch (RuntimeException | LinkageError | OutOfMemoryError ex) {
                failure = ex.toString();
            }
            final String result = action, error = failure;
            main.post(() -> client.hitFinished(this, id, result, error));
        });
    }

    private void releaseBitmap() {
        if (bitmap != null) bitmap.recycle();
        bitmap = null;
        bitmapBytes = 0;
    }

    void suspend() {
        worker.post(() -> {
            releaseBitmap();
            if (opened != null) NativeBridge.suspend();
        });
    }

    void close() {
        worker.post(() -> {
            releaseBitmap();
            if (opened != null) NativeBridge.close();
            opened = null;
            thread.quitSafely();
        });
    }
}
